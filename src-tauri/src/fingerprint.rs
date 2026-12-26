use crate::{get_account, AppState};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};
use tauri::{State, WebviewWindow};
use uuid::Uuid;

#[path = "fingerprint_runtime.rs"]
mod runtime;
pub(crate) use runtime::Runtime;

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
    pub fingerprint_history: Vec<FingerprintRecord>,
}

struct ProfileConfigGuard {
    path: PathBuf,
    original: Option<Vec<u8>>,
    written: Option<String>,
}

impl ProfileConfigGuard {
    fn apply(home: &Path, system_proxy: bool) -> Result<Self, String> {
        let path = home.join("config.toml");
        let original = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err("无法读取 Codex profile 配置。".into()),
        };
        let invalid = || "无法解析 Codex profile 配置。".to_string();
        let text =
            std::str::from_utf8(original.as_deref().unwrap_or_default()).map_err(|_| invalid())?;
        let mut config: toml::Table = toml::from_str(text).map_err(|_| invalid())?;
        let mut changed = false;
        if !config.contains_key("cli_auth_credentials_store") {
            config.insert("cli_auth_credentials_store".into(), "keyring".into());
            changed = true;
        }
        if system_proxy {
            let features = config
                .entry("features")
                .or_insert_with(|| toml::Value::Table(toml::Table::new()))
                .as_table_mut()
                .ok_or_else(invalid)?;
            if !features.contains_key("respect_system_proxy") {
                features.insert("respect_system_proxy".into(), true.into());
                changed = true;
            }
        }
        if !changed {
            return Ok(Self {
                path,
                original,
                written: None,
            });
        }
        let content = toml::to_string(&config).map_err(|_| invalid())?;
        std::fs::write(&path, &content).map_err(|_| "无法准备 Codex profile 配置。".to_string())?;
        Ok(Self {
            path,
            original,
            written: Some(content),
        })
    }
}

impl Drop for ProfileConfigGuard {
    fn drop(&mut self) {
        let Some(written) = self.written.as_ref() else {
            return;
        };
        // Preserve edits made by another process while the test was running.
        if std::fs::read(&self.path).as_deref().ok() != Some(written.as_bytes()) {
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

fn sample_command(
    runtime: &Runtime,
    executable: &Path,
    home: &Path,
    proxy: crate::codex_proxy::Mode,
    model: &str,
    effort: &str,
) -> Result<tokio::process::Command, String> {
    let mut command = runtime.command(home, proxy)?;
    command
        .args(["--codex-cli", "--codex-cli-path"])
        .arg(executable)
        .args([
            "-m",
            model,
            "-e",
            effort,
            "--timeout",
            SAMPLE_TIMEOUT_SECONDS,
            "--retries",
            "0",
            "--json",
            "--no-update-check",
        ]);
    Ok(command)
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
    state: &State<'_, AppState>,
    id: Uuid,
    generation: u64,
    profile: Option<Uuid>,
    email: &str,
    record: &FingerprintRecord,
) -> Result<Vec<FingerprintRecord>, String> {
    let mut inner = state.guard()?;
    if inner.generation != generation {
        return Err(crate::LOCKED.into());
    }
    let vault = inner.vault()?;
    crate::device_book::guard_desktop(vault, &state.path, id)?;
    let mut book = vault.book.clone();
    let row = crate::get_account_mut(&mut book.accounts, id)?;
    if !row.info.email.eq_ignore_ascii_case(email)
        || row.link.as_ref().map(|link| link.profile) != profile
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

// Keep the original link for change detection even when sampling a desktop snapshot.
// The snapshot is independently checked against email, user and workspace in fingerprint_home.
fn use_desktop(row: &crate::model::Account, current: bool, saved: bool) -> Result<bool, String> {
    use crate::model::ConnectionState;
    let Some(link) = &row.link else {
        return if current || saved {
            Ok(true)
        } else {
            Err("请先授权 Codex，或核验本机当前登录。".into())
        };
    };
    if row.desktop_over_stale_cli(current, saved).is_some() {
        return Ok(true);
    }
    if !link.email.eq_ignore_ascii_case(&row.info.email)
        || matches!(link.observation.state, ConnectionState::IdentityMismatch)
    {
        return Err(
            "登录信息与账号不一致。请核验当前桌面登录，或用本账号的邮箱重新授权 Codex。".into(),
        );
    }
    if matches!(link.observation.state, ConnectionState::Reauth) {
        return Err(LOGIN_REQUIRED.into());
    }
    Ok(false)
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
    let (executable, profile, email, proxy, version) = {
        let mut inner = state.guard()?;
        inner.expire();
        let executable = inner
            .codex_exe
            .clone()
            .filter(|path| path.is_file())
            .ok_or("请先在设置中选择可用的 Codex CLI。")?;
        if generation != inner.generation {
            return Err(crate::LOCKED.into());
        }
        let vault = inner.vault()?;
        vault.activity();
        let row = get_account(&vault.book.accounts, id)?;
        row.require_stable_link()?;
        if let Some(link) = &row.link {
            crate::disconnect::ensure_exclusive(&vault.book.accounts, id, link.profile)?;
        }
        if row.archived_at.is_some() || row.is_manually_unavailable() {
            return Err("账号已归档、冻结或停用，无法运行指纹测试。".into());
        }
        crate::device_book::guard_desktop(vault, &state.path, id)?;
        (
            executable,
            row.link.as_ref().map(|link| link.profile),
            row.info.email.clone(),
            vault.book.settings.codex_proxy,
            vault.edit_version(row)?,
        )
    };
    let cancelled = async {
        let _ = cancel.wait_for(|value| *value).await;
    };
    tokio::pin!(cancelled);
    let select_desktop = || -> Result<bool, String> {
        let mut inner = state.guard()?;
        inner.expire();
        if generation != inner.generation {
            return Err(crate::LOCKED.into());
        }
        let current = inner
            .verified_desktop
            .as_ref()
            .and_then(|v| v.account(generation))
            == Some(id);
        let row = get_account(&inner.vault()?.book.accounts, id)?;
        if !row.info.email.eq_ignore_ascii_case(&email)
            || row.link.as_ref().map(|link| link.profile) != profile
            || row.is_manually_unavailable()
            || row.archived_at.is_some()
        {
            return Err("账号或 Codex 连接已变化，未启动指纹测试。".into());
        }
        row.require_stable_link()?;
        use_desktop(
            row,
            current,
            crate::quick_switch::has_saved(&state, id)
                || crate::quick_switch::has_instance(&state, id),
        )
    };
    // Reject missing or stale credentials before installing the test runtime.
    // Recheck after installation in case a login changed while waiting.
    select_desktop()?;
    let runtime = tokio::select! {
        biased;
        _ = &mut cancelled => return Ok(None),
        runtime = state.fingerprint_runtime.get_or_try_init(|| Runtime::install(proxy)) => runtime?,
    };
    let desktop = select_desktop()?;
    let managed;
    let temporary;
    let home = match profile.filter(|_| !desktop) {
        Some(profile) => {
            managed = state.profile(profile);
            if !managed.is_dir() {
                return Err("此账号的 Codex profile 不存在，请重新连接后再试。".into());
            }
            managed.as_path()
        }
        None => {
            temporary = tokio::select! {
                biased;
                _ = &mut cancelled => return Ok(None),
                result = crate::quick_switch::fingerprint_home(&state,id,generation,version) => result?,
            };
            temporary.path()
        }
    };
    let _config = ProfileConfigGuard::apply(home, proxy.uses_system_proxy())?;
    let command = sample_command(runtime, &executable, home, proxy, &model, &effort)?;
    let record = tokio::select! {
        biased;
        _ = &mut cancelled => return Ok(None),
        result = tokio::time::timeout(TEST_TIMEOUT, runtime::run(command)) => match result {
            Err(_) => failure_record(&model, &effort, "overloaded", "疑似满载：未在等待期限内收到完整回复。"),
            Ok(Err(_)) => return Err("无法启动隔离的 Dubias CLI，请检查 Node.js 安装。".into()),
            Ok(Ok(output)) => evaluate_output(&output,&model,&effort),
        }
    };
    let fingerprint_history = save_record(&state, id, generation, profile, &email, &record)?;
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

    #[test]
    fn fingerprint_uses_verified_desktop_without_replacing_the_link() {
        use crate::model::{ConnectionState, Link};
        let mut row =
            crate::import::plan("new@example.com----example----", &[], &Default::default())
                .unwrap()
                .0
                .remove(0);
        assert!(use_desktop(&row, false, false).is_err());
        assert!(use_desktop(&row, false, true).unwrap());
        let mut local = crate::codex::initial_observation(&crate::codex::Identity {
            email: row.info.email.clone(),
            user_id: Some("verified".into()),
            workspace_id: Some("personal".into()),
            plan: None,
        });
        local.online_verified_at = Some(20);
        local.checked_at = 20;
        crate::ownership::pin(&mut row, &local);
        row.desktop = Some(local.clone());
        let profile = Uuid::new_v4();
        local.checked_at = 10;
        local.online_verified_at = Some(10);
        row.link = Some(Link {
            profile,
            email: row.info.email.clone(),
            pending_disconnect: None,
            observation: local,
            usage: None,
            quota_history: vec![],
        });
        assert!(!use_desktop(&row, false, true).unwrap());
        row.link.as_mut().unwrap().observation.state = ConnectionState::Reauth;
        assert!(use_desktop(&row, false, true).unwrap());
        assert!(use_desktop(&row, false, false).is_err());
        row.info.previous_email = "old@example.com".into();
        let link = row.link.as_mut().unwrap();
        link.email = row.info.previous_email.clone();
        link.observation.email = Some(link.email.clone());
        link.observation.state = ConnectionState::Connected;
        assert!(use_desktop(&row, true, false).unwrap());
        assert_eq!(row.link.as_ref().unwrap().profile, profile);
        assert!(use_desktop(&row, false, false).is_err());
        row.desktop.as_mut().unwrap().workspace_id = Some("other".into());
        assert!(use_desktop(&row, true, false).is_err());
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
    fn temporary_profile_config_keeps_existing_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "model = \"example\"\n").unwrap();
        {
            let _guard = ProfileConfigGuard::apply(dir.path(), false).unwrap();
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
            let _guard = ProfileConfigGuard::apply(dir.path(), false).unwrap();
            assert!(path.is_file());
        }
        assert!(!path.exists());
    }

    #[test]
    fn proxy_feature_is_temporary_and_respects_explicit_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for store in ["file", "keyring"] {
            for (system, setting, expected) in [
                (true, "", Some(true)),
                (false, "", None),
                (true, "respect_system_proxy=false", Some(false)),
            ] {
                let original = format!("cli_auth_credentials_store='{store}'\r\n[features] # keep\r\nother=true\r\n{setting}");
                std::fs::write(&path, &original).unwrap();
                {
                    let _guard = ProfileConfigGuard::apply(dir.path(), system).unwrap();
                    let config: toml::Table =
                        toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                    assert_eq!(config["cli_auth_credentials_store"].as_str(), Some(store));
                    assert_eq!(config["features"]["other"].as_bool(), Some(true));
                    assert_eq!(
                        config["features"]
                            .get("respect_system_proxy")
                            .and_then(toml::Value::as_bool),
                        expected
                    );
                }
                assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
            }
        }
    }

    #[test]
    fn guard_keeps_external_edits_even_if_the_profile_started_empty() {
        for original in [None, Some("model='before'")] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            if let Some(text) = original {
                std::fs::write(&path, text).unwrap();
            }
            let guard = ProfileConfigGuard::apply(dir.path(), true).unwrap();
            std::fs::write(&path, "model='after'").unwrap();
            drop(guard);
            assert_eq!(std::fs::read_to_string(path).unwrap(), "model='after'");
        }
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
