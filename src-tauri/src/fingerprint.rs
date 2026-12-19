use crate::{get_account, AppState};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tauri::{State, WebviewWindow};
use tokio::process::Command;
use uuid::Uuid;

const DEFAULT_MODEL: &str = "gpt-6.3-astra";
const DEFAULT_EFFORT: &str = "low";
const TEST_TIMEOUT: Duration = Duration::from_secs(270);
const SAMPLE_TIMEOUT_SECONDS: &str = "240";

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
    pub snapshot: Value,
}

struct ProfileConfigGuard {
    path: PathBuf,
    original: Option<Vec<u8>>,
    changed: bool,
}

impl ProfileConfigGuard {
    fn apply(home: &Path) -> Result<Self, String> {
        let path = home.join("config.toml");
        let original = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err("无法读取 Codex profile 配置。".into()),
        };
        let already_configured = original
            .as_deref()
            .map(|bytes| {
                String::from_utf8_lossy(bytes)
                    .lines()
                    .any(|line| line.trim_start().starts_with("cli_auth_credentials_store"))
            })
            .unwrap_or(false);
        if already_configured {
            return Ok(Self {
                path,
                original,
                changed: false,
            });
        }
        let mut content = b"cli_auth_credentials_store = \"keyring\"\n".to_vec();
        if let Some(bytes) = &original {
            content.extend_from_slice(bytes);
        }
        std::fs::write(&path, content).map_err(|_| "无法准备 Codex profile 配置。".to_string())?;
        Ok(Self {
            path,
            original,
            changed: true,
        })
    }
}

impl Drop for ProfileConfigGuard {
    fn drop(&mut self) {
        if !self.changed {
            return;
        }
        match &self.original {
            Some(bytes) => {
                let _ = std::fs::write(&self.path, bytes);
            }
            None => {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

enum NpxRunner {
    Node { node: PathBuf, cli: PathBuf },
    Cmd { npx: PathBuf },
}

fn find_npx_runner() -> Result<NpxRunner, String> {
    let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        directories.push(PathBuf::from(local).join("Programs/nodejs"));
    }
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        directories.push(PathBuf::from(program_files).join("nodejs"));
    }
    for directory in &directories {
        let node = directory.join("node.exe");
        let cli = directory.join("node_modules/npm/bin/npx-cli.js");
        if node.is_file() && cli.is_file() {
            return Ok(NpxRunner::Node { node, cli });
        }
    }
    for directory in &directories {
        for name in ["npx.cmd", "npx.exe"] {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Ok(NpxRunner::Cmd { npx: candidate });
            }
        }
    }
    Err("未找到 Node.js / npx。请安装 Node.js 22+ 并加入 PATH 后重试。".into())
}

fn quote_windows_arg(value: &str) -> String {
    if value.is_empty() {
        return "\"\"".into();
    }
    if !value.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        return value.to_owned();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0usize;
    for ch in value.chars() {
        if ch == '\\' {
            backslashes += 1;
            quoted.push(ch);
        } else if ch == '"' {
            quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
            quoted.push('"');
            backslashes = 0;
        } else {
            backslashes = 0;
            quoted.push(ch);
        }
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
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
    let mut text = line.chars().take(360).collect::<String>();
    if text.is_empty() {
        text = "Dubias 指纹测试失败。".into();
    }
    text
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

fn truncate_message(value: &str) -> String {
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
        .map(|value| truncate_message(&value))
        .unwrap_or(fallback);
    let status = classify_failure(&reason);
    failure_record(model, effort, status, &reason)
}

fn save_record(
    state: &State<'_, AppState>,
    id: Uuid,
    generation: u64,
    record: &FingerprintRecord,
) -> Result<Value, String> {
    let mut inner = state.guard()?;
    if inner.generation != generation {
        return Err(crate::LOCKED.into());
    }
    let vault = inner.vault()?;
    let mut book = vault.book.clone();
    let row = crate::get_account_mut(&mut book.accounts, id)?;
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
    row.fingerprint_history = history;
    row.fingerprint = Some(record.clone());
    vault.commit(&state.path, book)?;
    vault.activity();
    Ok(state.view(&inner))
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
    model: Option<String>,
    effort: Option<String>,
) -> Result<Option<FingerprintSaveResult>, String> {
    if window.label() != "main" {
        return Err("请在账号簿主窗口运行指纹测试。".into());
    }
    let model = validate_token(model.as_deref().unwrap_or(DEFAULT_MODEL), "模型名称")?;
    let effort = validate_token(effort.as_deref().unwrap_or(DEFAULT_EFFORT), "推理强度")?;
    let _job = state
        .codex_jobs
        .try_read()
        .map_err(|_| "已有 Codex 操作，请稍候。")?;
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
    let (executable, profile_home, proxy, generation) = {
        let mut inner = state.guard()?;
        inner.expire();
        let executable = inner
            .codex_exe
            .clone()
            .filter(|path| path.is_file())
            .ok_or("请先在设置中选择可用的 Codex CLI。")?;
        let generation = inner.generation;
        let vault = inner.vault()?;
        vault.activity();
        let row = get_account(&vault.book.accounts, id)?;
        row.require_stable_link()?;
        let link = row
            .link
            .as_ref()
            .ok_or("请先连接此账号的 Codex CLI，再运行指纹测试。")?;
        (
            executable,
            state.profile(link.profile),
            vault.book.settings.codex_proxy,
            generation,
        )
    };
    if !profile_home.is_dir() {
        return Err("此账号的 Codex profile 不存在，请重新连接后再试。".into());
    }
    let runner = find_npx_runner()?;
    let _config_guard = ProfileConfigGuard::apply(&profile_home)?;
    let args = vec![
        "--yes".to_string(),
        "lmfpd@latest".to_string(),
        "--codex-cli".to_string(),
        "--codex-cli-path".to_string(),
        executable.to_string_lossy().into_owned(),
        "-m".to_string(),
        model.clone(),
        "-e".to_string(),
        effort.clone(),
        "--timeout".to_string(),
        SAMPLE_TIMEOUT_SECONDS.to_string(),
        "--retries".to_string(),
        "0".to_string(),
        "--json".to_string(),
        "--no-update-check".to_string(),
    ];
    let mut command = match &runner {
        NpxRunner::Node { node, cli } => {
            let mut command = Command::new(node);
            command.arg(cli);
            for arg in &args {
                command.arg(arg);
            }
            command
        }
        NpxRunner::Cmd { npx } => {
            let line = std::iter::once(quote_windows_arg(&npx.to_string_lossy()))
                .chain(args.iter().map(|arg| quote_windows_arg(arg)))
                .collect::<Vec<_>>()
                .join(" ");
            let mut command = Command::new("cmd.exe");
            command.args(["/D", "/S", "/C"]).arg(line);
            command
        }
    };
    command
        .env("CODEX_HOME", &profile_home)
        .env("FPD_NO_UPDATE_CHECK", "1")
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY")
        .env_remove("CODEX_ACCESS_TOKEN")
        .env_remove("OPENAI_BASE_URL")
        .env_remove("CODEX_HOME_OVERRIDE")
        .current_dir(&profile_home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    proxy
        .apply(&mut command)
        .map_err(|reason| reason.to_string())?;
    if *cancel.borrow() {
        return Ok(None);
    }
    let child = command
        .spawn()
        .map_err(|_| "无法启动 Dubias CLI，请检查 Node.js / npx 安装。".to_string())?;
    let pid = child.id();
    let output_future = child.wait_with_output();
    tokio::pin!(output_future);
    let cancel_future = async {
        loop {
            if *cancel.borrow() {
                return;
            }
            if cancel.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::pin!(cancel_future);
    let timed = tokio::time::timeout(TEST_TIMEOUT, &mut output_future);
    tokio::pin!(timed);
    let record = tokio::select! {
        _ = &mut cancel_future => {
            #[cfg(windows)]
            if let Some(pid) = pid {
                let _ = std::process::Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            return Ok(None);
        }
        result = &mut timed => match result {
            Err(_) => failure_record(&model, &effort, "overloaded", "疑似满载：超过 4 分钟未收到完整回复。"),
            Ok(Err(_)) => return Err("无法启动 Dubias CLI，请检查 Node.js / npx 安装。".into()),
            Ok(Ok(output)) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                let parsed = parse_json_output(&stdout).ok();
                if output.status.success() {
                    match parsed {
                        Some(value) => match parse_result(&value, &model, &effort) {
                            Ok(record) => record,
                            Err(fallback) => failure_from_json(&value, &model, &effort, fallback),
                        },
                        None => {
                            let reason = "Dubias 未返回可解析的结果。".to_string();
                            failure_record(&model, &effort, "failed", &reason)
                        }
                    }
                } else if let Some(value) = parsed {
                    match parse_result(&value, &model, &effort) {
                        Ok(record) => record,
                        Err(fallback) => failure_from_json(&value, &model, &effort, fallback),
                    }
                } else {
                    let message = extract_error(&stderr);
                    let status = classify_failure(&message);
                    failure_record(&model, &effort, status, &message)
                }
            }
        }
    };
    let snapshot = save_record(&state, id, generation, &record)?;
    Ok(Some(FingerprintSaveResult {
        fingerprint: record,
        snapshot,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_profile_config_keeps_existing_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "model = \"example\"\n").unwrap();
        {
            let _guard = ProfileConfigGuard::apply(dir.path()).unwrap();
            let content = std::fs::read_to_string(&path).unwrap();
            assert!(content.starts_with("cli_auth_credentials_store = \"keyring\"\n"));
            assert!(content.contains("model = \"example\""));
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "model = \"example\"\n"
        );
        std::fs::remove_file(&path).unwrap();
        {
            let _guard = ProfileConfigGuard::apply(dir.path()).unwrap();
            assert!(path.is_file());
        }
        assert!(!path.exists());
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
