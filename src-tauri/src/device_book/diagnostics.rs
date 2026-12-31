//! Session-only, allowlisted diagnostics. No request/response bodies, raw error
//! strings, account/device IDs, server addresses or credentials.
use super::*;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Instant;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

pub(super) fn stage(name: &'static str) {
    let _ = ROUND.try_with(|r| r.borrow_mut().stage = name);
}

// These measurements describe the same request as lastHttpStatus, even
// when one sync makes several attempts. Never retain a header or body.
#[derive(Default)]
pub(super) struct Transfer {
    pub headers_ms: Option<u64>,
    pub first_byte_ms: Option<u64>,
    pub content_length: Option<u64>,
    pub bytes: usize,
    pub download_ms: Option<u64>,
    sent: Option<Instant>,
}

pub(super) struct Download(Instant);
impl Download {
    pub fn start(sent: Instant, res: &reqwest::Response) -> Self {
        let headers = Instant::now();
        let _ = ROUND.try_with(|r| {
            let mut stats = r.borrow_mut();
            stats.http = Some(res.status().as_u16());
            stats.transfer.sent = Some(sent);
            stats.transfer.headers_ms = Some(headers.duration_since(sent).as_millis() as u64);
            stats.transfer.content_length = res.content_length();
        });
        Self(headers)
    }
}

pub(super) fn received(len: usize) {
    let _ = ROUND.try_with(|r| {
        let transfer = &mut r.borrow_mut().transfer;
        if let Some(sent) = transfer.sent {
            if transfer.bytes == 0 && len > 0 {
                transfer.first_byte_ms = Some(sent.elapsed().as_millis() as u64);
            }
            transfer.bytes += len;
        }
    });
}

// The heartbeat deadline drops the future while chunk() is pending. Record
// the entire wait, including time since the last byte, on this path too.
impl Drop for Download {
    fn drop(&mut self) {
        let _ = ROUND.try_with(|r| {
            let transfer = &mut r.borrow_mut().transfer;
            transfer.download_ms = Some(self.0.elapsed().as_millis() as u64);
            transfer.sent = None;
        });
    }
}

// Keep only known outcome counts, never the account keys or arbitrary values.
pub(super) fn decisions(reply: &Value) -> Option<BTreeMap<&'static str, usize>> {
    let decisions = reply.get("decisions")?.as_object()?;
    let mut counts = BTreeMap::new();
    for category in [
        "alreadyShared",
        "receiving",
        "missing",
        "localChanged",
        "teamEmail",
        "batchEmail",
        "identity",
        "peerChanged",
        "independent",
        "published",
    ] {
        let count = decisions
            .values()
            .filter(|v| v.as_str() == Some(category))
            .count();
        if count > 0 {
            counts.insert(category, count);
        }
    }
    Some(counts)
}

pub(super) fn operation(action: &Action) -> &'static str {
    match action {
        Action::Sync { background: true } => "scheduledSync",
        Action::Create { .. } => "create",
        Action::Join { .. } => "join",
        Action::ChangeServer { .. } => "changeServer",
        Action::Heartbeat { .. } => "heartbeat",
        Action::Sync { .. } => "sync",
        Action::Distribute { .. } => "distribute",
        Action::Publish { .. } => "publish",
        Action::Withdraw { .. } => "withdraw",
        Action::Pair { .. } => "pair",
        Action::Suspend { .. } => "suspend",
        Action::Access { .. } => "access",
        Action::Claim { .. } => "claim",
        Action::SubmitApproval { .. } => "submitApproval",
        Action::Retract { .. } => "retract",
        Action::Resolve { .. } => "resolve",
        Action::Review { .. } => "review",
        Action::Renumber { .. } => "renumber",
        Action::Cancel => "cancel",
        Action::Rename { .. } => "rename",
        Action::RenameDevice { .. } => "renameDevice",
        Action::Color { .. } => "color",
        Action::LocalNumber { .. } => "localNumber",
        Action::ScanDuplicates => "scanDuplicates",
        Action::MergeDuplicates { .. } => "mergeDuplicates",
        Action::AdoptTeam { .. } => "adoptTeam",
        Action::ClearClaims { .. } => "clearClaims",
        Action::Remove { .. } => "remove",
        Action::KeepEmail { .. } => "keepEmail",
        Action::AcceptEmail { .. } => "acceptEmail",
        Action::Detach => "detach",
    }
}
pub(super) fn outcome(reason: Option<&str>) -> &'static str {
    match reason {
        None => "ok",
        Some(CHANGED) => "changed",
        Some(LOCAL_EDIT) => "local_edit",
        Some(OFFLINE) => "offline",
        Some(CONNECT_FAILED) => "connect_failed",
        Some(PUSH_TIMEOUT) => "upload_timeout",
        Some(PULL_TIMEOUT) => "pull_timeout",
        Some(INTERRUPTED) => "interrupted",
        Some(GATEWAY_FAILED) => "gateway_unavailable",
        Some(BAD) => "validation",
        Some(CONFLICT_LIMIT | REVISION_CONFLICT | PREPARE_STALE) => "revision_conflict",
        Some(BUSY | SERVICE_BUSY) => "throttled",
        Some(EXPIRED) => "expired",
        Some(REMOVED) => "removed",
        Some(SUSPENDED) => "suspended",
        Some(DISTRIBUTION_REQUIRED) => "upgrade_required",
        Some(e) if e.starts_with("同步入口本月流量已用尽") => "traffic_limit",
        Some(e) if e.starts_with("服务端身份校验失败") => "server_auth",
        Some(e) if e.starts_with("服务未开通设备同步") => "request_rejected",
        Some(e) if e.starts_with("团队账号编号重复") => "duplicate_number",
        Some(e) if e.starts_with("团队中已有同名账号") => "duplicate_account",
        Some(e) if e.starts_with("团队中已有同名设备") => "duplicate_device",
        Some(e) if e.contains("权限") || e.contains("主设备") => "permission",
        Some(e) if e.contains("校验") => "validation",
        Some(e) if e.contains("升级") || e.contains("兼容") => "version",
        Some(e) if e.contains("容量") => "capacity",
        Some(e) if e.contains("变化") || e.contains("冲突") => "conflict",
        _ => "other_error",
    }
}

#[derive(Default)]
pub(crate) struct History(Mutex<VecDeque<(u64, Value)>>);
impl History {
    pub(super) fn record(&self, generation: u64, event: Value) {
        if let Ok(mut rows) = self.0.lock() {
            if rows.len() >= 100 {
                rows.pop_front();
            }
            rows.push_back((generation, event));
        }
    }
    fn report(&self, generation: u64, build: Option<String>) -> Result<Value> {
        let rows = self.0.lock().map_err(|_| "无法读取同步记录。")?;
        let events: Vec<_> = rows
            .iter()
            .filter(|(g, _)| *g == generation)
            .map(|(_, e)| e)
            .collect();
        Ok(
            json!({"schema":1,"appVersion":env!("CARGO_PKG_VERSION"),"build":build,"exportedAt":now(),"events":events}),
        )
    }
}

#[tauri::command]
pub(crate) async fn export_sync_log(app: AppHandle) -> Result<bool> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let generation = {
            let mut inner = state.guard()?;
            inner.vault()?;
            inner.generation
        };
        let report = state
            .sync_history
            .report(generation, crate::updater::running_build(app.state()))?;
        let selection = crate::selected_path(
            app.dialog()
                .file()
                .add_filter("同步诊断日志", &["json"])
                .set_file_name(format!("Account-Desk-sync-{}.json", now()))
                .blocking_save_file(),
        )?;
        let Some(path) = selection else {
            return Ok(false);
        };
        if path
            .extension()
            .is_none_or(|e| !e.eq_ignore_ascii_case("json"))
        {
            return Err("请将日志保存为 .json 文件。".into());
        }
        unlocked(&state, generation, |_| Ok(()))?;
        let bytes = serde_json::to_vec_pretty(&report).map_err(|_| "无法生成同步日志。")?;
        crate::vault::write_atomic(&path, &bytes).map_err(|_| "无法写入日志，请选择其他目录。")?;
        Ok(true)
    })
    .await
    .map_err(|_| "无法导出同步日志。")?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_export_never_contains_input_or_other_sessions() {
        let log = History::default();
        for i in 0..102 {
            log.record(1, json!(i));
        }
        log.record(2, json!("another session"));
        let private = json!({"decisions":{"secret":"localChanged","account":"secret"}});
        assert_eq!(json!(decisions(&private)), json!({"localChanged":1}));
        let action = Action::Rename {
            name: "private".into(),
        };
        log.record(
            1,
            json!({"operation":operation(&action),"outcome":outcome(Some("private"))}),
        );
        let report = log.report(1, None).unwrap();
        assert_eq!(report["events"].as_array().unwrap().len(), 99);
        assert_eq!(report["events"][0], 4);
        assert!(!report.to_string().contains("private"));
        assert!(!report.to_string().contains("another session"));
    }
}
