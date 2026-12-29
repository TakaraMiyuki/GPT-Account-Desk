use crate::{get_account, AppState};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, time::Duration};
use tauri::{Emitter, State, WebviewWindow};
use uuid::Uuid;

#[path = "fingerprint_runtime.rs"]
mod runtime;
pub(crate) use runtime::Runtime;

const DEFAULT_MODEL: &str = "gpt-6.3-astra";
const DEFAULT_EFFORT: &str = "low";
const TEST_TIMEOUT: Duration = Duration::from_secs(270);

pub struct FingerprintJob {
    id: Uuid,
    cancel: tokio::sync::watch::Sender<bool>,
}

impl FingerprintJob {
    fn new() -> (Self, tokio::sync::watch::Receiver<bool>) {
        let (cancel, receiver) = tokio::sync::watch::channel(false);
        (
            Self {
                id: Uuid::new_v4(),
                cancel,
            },
            receiver,
        )
    }

    pub fn cancel(&self) -> bool {
        self.cancel.send(true).is_ok()
    }
}

struct FingerprintJobGuard<'a> {
    slot: &'a std::sync::Mutex<HashMap<Uuid, FingerprintJob>>,
    account: Uuid,
    id: Uuid,
}

impl Drop for FingerprintJobGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut jobs) = self.slot.lock() {
            if jobs.get(&self.account).is_some_and(|job| job.id == self.id) {
                jobs.remove(&self.account);
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FingerprintCandidate {
    pub model: String,
    pub display_name: String,
    pub probability: Option<f64>,
    pub score: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FingerprintRecord {
    pub model: String,
    pub effort: String,
    pub status: String,
    pub prediction: String,
    pub prediction_name: String,
    pub probability: Option<f64>,
    pub used_outputs: u32,
    pub decision: Option<String>,
    pub reason: Option<String>,
    pub results: Vec<FingerprintCandidate>,
    pub detected_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FingerprintSaveResult {
    pub fingerprint: FingerprintRecord,
    pub fingerprint_history: Vec<FingerprintRecord>,
}

fn validate_token(value: &str, label: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 80
        || !value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':' | '/'))
    {
        return Err(format!("{label}格式无效。"));
    }
    Ok(value.to_owned())
}

fn parse_result(value: &Value, model: &str, effort: &str) -> Result<FingerprintRecord, String> {
    let analysis = value
        .get("analysis")
        .filter(|item| item.is_object())
        .or_else(|| {
            value
                .get("rounds")
                .and_then(|rounds| rounds.as_array())
                .and_then(|rounds| {
                    rounds
                        .iter()
                        .rev()
                        .find_map(|round| round.get("analysis").filter(|item| item.is_object()))
                })
        })
        .ok_or_else(|| "Dubias 未返回可用的分析结果。".to_string())?;
    let prediction = analysis
        .get("prediction")
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_owned();
    let prediction_name = analysis
        .get("prediction_name")
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_owned();
    let probability = analysis.get("probability").and_then(|item| item.as_f64());
    let used_outputs = analysis
        .get("used_outputs")
        .and_then(|item| item.as_u64())
        .unwrap_or_default() as u32;
    let decision = analysis
        .get("decision")
        .and_then(|item| item.as_str())
        .map(str::to_owned);
    let reason = analysis
        .pointer("/evidence/reason")
        .and_then(|item| item.as_str())
        .map(str::to_owned);
    let results = analysis
        .get("results")
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let model = item.get("model").and_then(|value| value.as_str())?;
                    Some(FingerprintCandidate {
                        model: model.to_owned(),
                        display_name: item
                            .get("display_name")
                            .and_then(|value| value.as_str())
                            .unwrap_or(model)
                            .to_owned(),
                        probability: item.get("probability").and_then(|value| value.as_f64()),
                        score: item.get("score").and_then(|value| value.as_f64()),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if prediction.is_empty() && results.is_empty() {
        return Err(reason.unwrap_or_else(|| "未获得有效的指纹结果。".into()));
    }
    Ok(FingerprintRecord {
        model: model.to_owned(),
        effort: effort.to_owned(),
        status: "ok".into(),
        prediction,
        prediction_name,
        probability,
        used_outputs,
        decision,
        reason,
        results,
        detected_at: crate::model::now(),
    })
}

fn classify_failure(message: &str) -> &'static str {
    let lower = message.to_ascii_lowercase();
    if lower.contains("capacity")
        || lower.contains("overload")
        || lower.contains("server_overloaded")
        || lower.contains("rate limit")
        || lower.contains("timeout")
        || lower.contains("timed out")
        || message.contains("满载")
        || message.contains("容量")
        || message.contains("超时")
    {
        "overloaded"
    } else {
        "failed"
    }
}

fn failure_record(model: &str, effort: &str, status: &str, reason: &str) -> FingerprintRecord {
    FingerprintRecord {
        model: model.to_owned(),
        effort: effort.to_owned(),
        status: status.to_owned(),
        prediction: String::new(),
        prediction_name: String::new(),
        probability: None,
        used_outputs: 0,
        decision: None,
        reason: Some(reason.to_owned()),
        results: Vec::new(),
        detected_at: crate::model::now(),
    }
}

fn extract_error(stderr: &str) -> String {
    let line = stderr
        .lines()
        .rev()
        .find(|line| line.trim_start().starts_with("Error:"))
        .or_else(|| stderr.lines().rev().find(|line| !line.trim().is_empty()))
        .unwrap_or("Dubias 指纹测试失败。")
        .trim();
    diagnostic(line)
}

fn parse_json_output(stdout: &str) -> Result<Value, String> {
    let trimmed = stdout.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Ok(value);
    }
    let start = trimmed
        .find('{')
        .ok_or_else(|| "无法解析 Dubias 返回结果。".to_string())?;
    let end = trimmed
        .rfind('}')
        .filter(|end| *end > start)
        .ok_or_else(|| "无法解析 Dubias 返回结果。".to_string())?;
    serde_json::from_str(&trimmed[start..=end])
        .map_err(|_| "无法解析 Dubias 返回结果。".to_string())
}

const LOGIN_REQUIRED: &str = "本次指纹测试使用的登录已失效。请为这个账号重新授权 Codex 后再试。";

fn diagnostic(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower.contains("not logged in")
        || lower.contains("login did not make it")
        || lower.contains("401 unauthorized")
        || lower.contains("refresh token was revoked")
        || lower.contains("token_revoked")
        || lower.contains("refresh_token_reused")
    {
        return LOGIN_REQUIRED.into();
    }
    if lower.contains("access_token")
        || lower.contains("refresh_token")
        || lower.contains("bearer ")
        || lower.contains("eyj")
    {
        return "指纹测试失败，已隐藏可能包含凭据的错误详情。".into();
    }
    value.chars().take(360).collect()
}

fn json_error_reason(value: &Value) -> Option<String> {
    if let Some(reason) = value
        .pointer("/analysis/evidence/reason")
        .and_then(|item| item.as_str())
        .filter(|item| !item.trim().is_empty())
    {
        return Some(reason.to_owned());
    }
    let rounds = value.get("rounds")?.as_array()?;
    for round in rounds.iter().rev() {
        if let Some(samples) = round.get("samples").and_then(|item| item.as_array()) {
            let mut errors: Vec<&str> = Vec::new();
            for sample in samples {
                if let Some(error) = sample
                    .get("error")
                    .and_then(|item| item.as_str())
                    .filter(|item| !item.trim().is_empty())
                {
                    if !errors.contains(&error) {
                        errors.push(error);
                    }
                }
            }
            if !errors.is_empty() {
                return Some(errors.join("; "));
            }
        }
        if let Some(reason) = round
            .get("error")
            .and_then(|item| item.as_str())
            .filter(|item| !item.trim().is_empty())
        {
            return Some(reason.to_owned());
        }
    }
    None
}

fn failure_from_json(
    value: &Value,
    model: &str,
    effort: &str,
    fallback: String,
) -> FingerprintRecord {
    let reason = json_error_reason(value)
        .map(|value| diagnostic(&value))
        .unwrap_or(fallback);
    let status = classify_failure(&reason);
    failure_record(model, effort, status, &reason)
}

const ENDPOINT: &str = "https://chatgpt.com/backend-api/codex/responses";
const INCOMPLETE: &str = "指纹响应不完整。";
fn final_text(item: &Value) -> Option<String> {
    if item["type"] != "message" || item["role"] != "assistant" || item["phase"] == "commentary" {
        return None;
    }
    let text = item["content"]
        .as_array()?
        .iter()
        .filter(|v| v["type"] == "output_text")
        .filter_map(|v| v["text"].as_str())
        .collect::<String>();
    (!text.is_empty()).then_some(text)
}

fn parse_stream(bytes: &[u8]) -> Result<String, &'static str> {
    let mut message = None;
    let mut delta = String::new();
    for line in std::str::from_utf8(bytes)
        .map_err(|_| INCOMPLETE)?
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
    {
        if line.trim() == "[DONE]" {
            continue;
        }
        let event: Value = serde_json::from_str(line).map_err(|_| INCOMPLETE)?;
        match event["type"].as_str() {
            Some("response.output_text.delta") => {
                delta.push_str(event["delta"].as_str().ok_or(INCOMPLETE)?)
            }
            Some("response.output_item.done") => {
                if let Some(text) = final_text(&event["item"]) {
                    message = Some(text);
                }
            }
            Some("response.completed") => {
                if event["response"]["status"]
                    .as_str()
                    .is_some_and(|s| s != "completed")
                {
                    return Err(INCOMPLETE);
                }
                let output = event["response"]["output"]
                    .as_array()
                    .and_then(|items| items.iter().rev().find_map(final_text));
                return output
                    .or(message)
                    .or_else(|| (!delta.is_empty()).then_some(delta))
                    .ok_or(INCOMPLETE);
            }
            Some("response.failed" | "response.incomplete" | "error") => return Err(INCOMPLETE),
            _ => {}
        }
    }
    Err(INCOMPLETE)
}

#[derive(Deserialize)]
struct Access {
    access_token: zeroize::Zeroizing<String>,
    account_id: String,
}
#[derive(Deserialize)]
struct Credential {
    tokens: Access,
}

struct Probe<'a> {
    net: crate::upstream::AccountClient<'a>,
    client: reqwest::Client,
    access: Access,
    model: &'a str,
    effort: &'a str,
    #[cfg(test)]
    endpoint: &'a str,
}
impl Probe<'_> {
    async fn response(&self, prompt: &str) -> Result<String, &'static str> {
        let body = serde_json::json!({"model":self.model,"reasoning":{"effort":self.effort},
            "instructions":"Follow the requested numeric output format exactly.",
            "input":[{"type":"message","role":"user","content":[{"type":"input_text","text":prompt}]}],
            "tools":[],"store":false,"stream":true});
        #[cfg(not(test))]
        let endpoint = ENDPOINT;
        #[cfg(test)]
        let endpoint = self.endpoint;
        let request = self
            .client
            .post(endpoint)
            .bearer_auth(self.access.access_token.as_str())
            .header("ChatGPT-Account-Id", &self.access.account_id)
            .header("Accept", "text/event-stream")
            .header("Content-Type", "application/json")
            .body(body.to_string());
        let mut response = self
            .net
            .send(request, |e| {
                if e.is_timeout() {
                    "指纹请求超时。"
                } else {
                    "无法连接指纹服务。"
                }
            })
            .await?;
        match response.status().as_u16() {
            200 => {}
            401 => return Err("401 Unauthorized"),
            403 => return Err("此账号无权访问所选模型。"),
            429 | 503 => return Err("请求受限或服务满载，请稍后重试。"),
            400 | 404 => return Err("请核对模型名称及推理强度。"),
            _ => return Err("指纹请求失败，请稍后重试。"),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| INCOMPLETE)? {
            if bytes.len() + chunk.len() > 1024 * 1024 {
                return Err(INCOMPLETE);
            }
            bytes.extend_from_slice(&chunk);
        }
        parse_stream(&bytes)
    }
    async fn samples(&self, prompts: [String; 3]) -> Vec<Value> {
        let mut samples = Vec::with_capacity(prompts.len());
        for prompt in prompts {
            match self.response(&prompt).await {
                Ok(text) => samples.push(serde_json::json!({"text":text})),
                Err(error) => {
                    // The scorer expects three entries. Do not spend more quota after failure.
                    samples.push(serde_json::json!({"text":"","error":error}));
                    samples.resize(
                        3,
                        serde_json::json!({"text":"","error":"前一项失败，未发送此请求。"}),
                    );
                    break;
                }
            }
        }
        samples
    }
}
async fn detect(
    runtime: &Runtime,
    net: crate::upstream::AccountClient<'_>,
    raw: &[u8],
    model: &str,
    effort: &str,
    #[cfg(test)] endpoint: &str,
) -> Result<std::process::Output, String> {
    let access = serde_json::from_slice::<Credential>(raw)
        .map_err(|_| "无法读取测试授权。")?
        .tokens;
    let client = net
        .proxy
        .client(reqwest::Client::builder())?
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(240))
        .build()
        .map_err(|_| "无法创建指纹请求。")?;
    let probe = Probe {
        net,
        client,
        access,
        model,
        effort,
        #[cfg(test)]
        endpoint,
    };
    runtime
        .score(model, effort, |prompts| async move {
            probe.samples(prompts).await
        })
        .await
}

fn evaluate_output(output: &std::process::Output, model: &str, effort: &str) -> FingerprintRecord {
    if let Ok(value) = parse_json_output(&String::from_utf8_lossy(&output.stdout)) {
        return parse_result(&value, model, effort)
            .unwrap_or_else(|reason| failure_from_json(&value, model, effort, reason));
    }
    let reason = if output.status.success() {
        "Dubias 未返回可解析的结果。".into()
    } else {
        extract_error(&String::from_utf8_lossy(&output.stderr))
    };
    failure_record(model, effort, classify_failure(&reason), &reason)
}

fn save_record(
    state: &AppState,
    id: Uuid,
    generation: u64,
    version: &str,
    proxy: &crate::codex_proxy::ProxyPlan,
    email: &str,
    record: &FingerprintRecord,
) -> Result<Vec<FingerprintRecord>, String> {
    let mut inner = state.guard()?;
    if inner.generation != generation {
        return Err(crate::LOCKED.into());
    }
    let vault = inner.vault()?;
    crate::device_book::guard_desktop(vault, &state.path, id)?;
    proxy.check_current(&vault.book, id)?;
    let mut book = vault.book.clone();
    let row = crate::get_account_mut(&mut book.accounts, id)?;
    if vault.probe_version(row)? != version {
        return Err("账号已更改，未保存本次指纹。".into());
    }
    if !row.info.email.eq_ignore_ascii_case(email)
        || row.is_manually_unavailable()
        || row.archived_at.is_some()
    {
        return Err("账号或 Codex 连接已变化，未保存本次指纹。".into());
    }
    row.require_stable_link()?;
    let mut history = row.fingerprint_history.clone();
    // One result per test timestamp/model/effort; syncing the same result
    // repeatedly must never create extra history entries.
    history.retain(|item| {
        (item.detected_at, item.model.as_str(), item.effort.as_str())
            != (
                record.detected_at,
                record.model.as_str(),
                record.effort.as_str(),
            )
    });
    if let Some(previous) = row.fingerprint.clone() {
        if history.last() != Some(&previous) {
            history.push(previous);
        }
    }
    history.push(record.clone());
    if history.len() > 50 {
        let excess = history.len() - 50;
        history.drain(0..excess);
    }
    row.fingerprint_history = history.clone();
    row.fingerprint = Some(record.clone());
    book.log_change(
        vault,
        &state.path,
        id,
        &[crate::account_activity::Kind::Fingerprint],
        record.detected_at,
    );
    vault.commit(&state.path, book)?;
    vault.activity();
    Ok(history)
}

#[tauri::command]
pub fn cancel_fingerprint_test(state: State<'_, AppState>, id: Uuid) -> bool {
    state.cancel_fingerprint(Some(&[id]))
}

#[tauri::command]
pub async fn run_fingerprint_test(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
    generation: u64,
    model: Option<String>,
    effort: Option<String>,
) -> Result<Option<FingerprintSaveResult>, String> {
    if window.label() != "main" {
        return Err("请在账号簿主窗口运行指纹测试。".into());
    }
    let model = validate_token(model.as_deref().unwrap_or(DEFAULT_MODEL), "模型名称")?;
    let effort = validate_token(effort.as_deref().unwrap_or(DEFAULT_EFFORT), "推理强度")?;
    let _job = state.codex_jobs.start(crate::CodexJob::Fingerprint(id))?;
    let (job, mut cancel) = FingerprintJob::new();
    let job_id = job.id;
    {
        let mut jobs = state
            .fingerprint_jobs
            .lock()
            .map_err(|_| "无法登记指纹测试任务。".to_string())?;
        if jobs.contains_key(&id) {
            return Err("此账号正在运行指纹测试，请稍候。".into());
        }
        jobs.insert(id, job);
    }
    let _job_guard = FingerprintJobGuard {
        slot: &state.fingerprint_jobs,
        account: id,
        id: job_id,
    };
    let (email, version) = {
        let mut inner = state.guard()?;
        inner.expire();
        if generation != inner.generation {
            return Err(crate::LOCKED.into());
        }
        let vault = inner.vault()?;
        vault.activity();
        let row = get_account(&vault.book.accounts, id)?;
        row.require_stable_link()?;
        if row.archived_at.is_some() || row.is_manually_unavailable() {
            return Err("账号已归档、冻结或停用，无法运行指纹测试。".into());
        }
        crate::device_book::guard_desktop(vault, &state.path, id)?;
        (row.info.email.clone(), vault.probe_version(row)?)
    };
    let cancelled = async {
        let _ = cancel.wait_for(|value| *value).await;
    };
    tokio::pin!(cancelled);
    let auth = || crate::quick_switch::fingerprint_auth(&state, id, generation, &version);
    let initial = auth()?;
    let recheck = || -> Result<(), String> {
        if auth()? != initial {
            return Err("授权、出口或设备身份已更改，已停止本次指纹测试。".into());
        }
        Ok(())
    };
    let (raw, proxy) = &initial;
    let net = state.upstream_limits.account(id, proxy);
    net.check()?;
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
    let _slot = tokio::select! {
        biased;
        _=&mut cancelled=>return Ok(None),
        permit=SLOTS.acquire()=>permit.map_err(|_|"测试队列已关闭。")?,
    };
    recheck()?;
    net.check()?;
    let runtime = tokio::select! {
        biased;
        _ = &mut cancelled => return Ok(None),
        runtime = state.fingerprint_runtime.get_or_try_init(|| Runtime::install(proxy)) => runtime?,
    };
    recheck()?;
    let detection = detect(
        runtime,
        net,
        raw,
        &model,
        &effort,
        #[cfg(test)]
        ENDPOINT,
    );
    let record = tokio::select! {
        biased;
        _ = &mut cancelled => return Ok(None),
        result = tokio::time::timeout(TEST_TIMEOUT, detection) => match result {
            Err(_) => failure_record(&model, &effort, "overloaded", "疑似满载：未在等待期限内收到完整回复。"),
            Ok(Err(reason)) => return Err(reason),
            Ok(Ok(output)) => evaluate_output(&output,&model,&effort),
        }
    };
    if net.check().is_err() {
        let _ = window.emit("personal-changed", ());
    }
    recheck()?;
    let fingerprint_history =
        save_record(&state, id, generation, &version, proxy, &email, &record)?;
    Ok(Some(FingerprintSaveResult {
        fingerprint: record,
        fingerprint_history,
    }))
}

#[cfg(test)]
#[path = "fingerprint_exec_test.rs"]
mod exec_test;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_refused_probe_stops_after_one_request_and_a_wait_blocks_further_dispatch() {
        for status in [401, 403, 429] {
            let (addr, requests) =
                crate::test_http::mock_server(vec![("/test", status, "{}".into())]);
            let limits = crate::upstream::Limits::default();
            let proxy =
                crate::codex_proxy::ProxyPlan::from_mode(crate::codex_proxy::Mode::Off).unwrap();
            let net = limits.account(Uuid::new_v4(), &proxy);
            let url = format!("http://{addr}/test");
            let probe = Probe {
                net,
                client: reqwest::Client::builder().no_proxy().build().unwrap(),
                access: Access {
                    access_token: zeroize::Zeroizing::new("fake".to_owned()),
                    account_id: "test".into(),
                },
                model: "test",
                effort: "low",
                endpoint: &url,
            };
            let samples = probe.samples(["a".into(), "b".into(), "c".into()]).await;
            assert_eq!(samples.len(), 3);
            assert!(samples[1..]
                .iter()
                .all(|s| s["error"] == "前一项失败，未发送此请求。"));
            if status == 429 {
                assert_eq!(samples[0]["error"], crate::upstream::WAIT);
                assert_eq!(
                    probe.response("again").await.unwrap_err(),
                    crate::upstream::WAIT
                );
            } else {
                assert!(net.check().is_ok());
            }
            assert_eq!(requests.lock().unwrap().len(), 1);
        }
    }

    #[test]
    fn revoked_session_has_one_actionable_message() {
        for error in [
            "401 Unauthorized",
            "refresh_token_reused",
            "Your refresh token was revoked. Please log out and sign in again.",
        ] {
            assert_eq!(diagnostic(error), LOGIN_REQUIRED);
        }
    }

    #[test]
    fn mixed_sample_errors_report_auth_before_noise() {
        let error="codex exec exited with status 1. Codex CLI returned no final agent message. Error: Not logged in. Run codex login";
        let item = serde_json::json!({"rounds":[{"samples":[{"error":error},{"error":error}]}]});
        let outcome = failure_from_json(&item, "fixture", "low", "fallback".into());
        assert_eq!(outcome.status, "failed");
        assert_eq!(outcome.reason.unwrap(), LOGIN_REQUIRED);
        assert!(!diagnostic("Bearer secret").contains("secret"));
    }

    #[test]
    fn incomplete_streams_are_never_scored() {
        let partial = br#"data: {"type":"response.output_text.delta","delta":"1,2,3"}
"#;
        assert!(parse_stream(partial).is_err());
        let mut completed = partial.to_vec();
        completed.extend_from_slice(br#"data: {"type":"response.completed"}"#);
        assert_eq!(parse_stream(&completed).unwrap(), "1,2,3");
    }
    #[test]
    fn fingerprint_job_cancel_notifies_receiver() {
        let (job, receiver) = FingerprintJob::new();
        assert!(!*receiver.borrow());
        assert!(job.cancel());
        assert!(*receiver.borrow());
    }

    #[test]
    fn validates_model_and_effort_tokens() {
        assert_eq!(
            validate_token("gpt-6.3-astra", "模型").unwrap(),
            "gpt-6.3-astra"
        );
        assert_eq!(validate_token(" low ", "推理强度").unwrap(), "low");
        assert!(validate_token("gpt; rm -rf", "模型").is_err());
        assert!(validate_token("", "模型").is_err());
    }

    #[test]
    fn parses_detection_json_summary() {
        let value = serde_json::json!({
            "schema": "fpd-detection-v1",
            "created_at": "2026-12-18T08:00:00.000Z",
            "rounds": [{
                "analysis": {
                    "prediction": "gpt-6.3-astra",
                    "prediction_name": "GPT-6.3 Astra",
                    "probability": 0.8123,
                    "used_outputs": 3,
                    "decision": "model",
                    "evidence": { "reason": "matched reference bank" },
                    "results": [
                        { "model": "gpt-6.3-astra", "display_name": "GPT-6.3 Astra", "probability": 0.8123, "score": 0.91 },
                        { "model": "gpt-6.2-sol", "display_name": "GPT-6.2 Sol", "probability": 0.12, "score": 0.42 }
                    ]
                }
            }]
        });
        let result = parse_result(&value, "gpt-6.3-astra", "low").unwrap();
        assert_eq!(result.prediction, "gpt-6.3-astra");
        assert_eq!(result.prediction_name, "GPT-6.3 Astra");
        assert_eq!(result.probability, Some(0.8123));
        assert_eq!(result.used_outputs, 3);
        assert_eq!(result.results.len(), 2);
        assert_eq!(result.results[1].model, "gpt-6.2-sol");
        assert_eq!(result.status, "ok");
        assert!(result.detected_at > 0);
    }

    #[test]
    fn classifies_overloaded_and_timeout_failures() {
        assert_eq!(
            classify_failure("Selected model is at capacity. Please try a different model."),
            "overloaded"
        );
        assert_eq!(classify_failure("timed out after 240s"), "overloaded");
        assert_eq!(classify_failure("invalid JSON output"), "failed");
    }

    #[test]
    fn prefers_sample_timeout_error_over_generic_round_error() {
        let value = serde_json::json!({
            "rounds": [{
                "error": "No valid samples. This round cannot be scored.",
                "samples": [
                    { "error": "Timed out after 240s waiting for codex exec." },
                    { "error": "Timed out after 240s waiting for codex exec." },
                    { "error": "Codex CLI returned no final agent message." }
                ]
            }]
        });
        let reason = json_error_reason(&value).unwrap();
        assert!(reason.contains("Timed out after 240s"));
        let record = failure_from_json(&value, "gpt-6.3-astra", "low", "fallback".into());
        assert_eq!(record.status, "overloaded");
        assert!(record.reason.unwrap().contains("Timed out after 240s"));
    }

    #[test]
    fn rejects_unscorable_output_with_reason() {
        let value = serde_json::json!({
            "rounds": [{
                "analysis": {
                    "prediction": "",
                    "prediction_name": "",
                    "probability": null,
                    "used_outputs": 0,
                    "decision": "unscorable",
                    "evidence": { "reason": "received 0 valid samples" },
                    "results": []
                }
            }]
        });
        let error = parse_result(&value, "gpt-6.3-astra", "low").unwrap_err();
        assert_eq!(error, "received 0 valid samples");
    }
}
