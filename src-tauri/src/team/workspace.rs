use super::{http_client, model, secrets, sync::Session, SecretBundle, Share, TeamSync, TeamView};
use crate::AppState;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Default)]
pub struct Metrics {
    pub sequence: AtomicU64,
    pub syncs: AtomicU64,
    pub snapshots: AtomicU64,
    pub reports: AtomicU64,
    pub desktop: AtomicU64,
    pub profiles: AtomicU64,
    pub failures: AtomicU64,
    quota_errors: AtomicU64,
    authorization: AtomicU64,
    connectivity: AtomicU64,
    days: std::sync::Mutex<(u64, u64)>,
}
impl Metrics {
    pub fn failure(&self, reason: &crate::codex::Failure, quota: bool) {
        use crate::codex::Failure;
        self.failures.fetch_add(1, Ordering::Relaxed);
        if quota {
            self.quota_errors.fetch_add(1, Ordering::Relaxed);
        }
        match reason {
            Failure::Auth | Failure::SignedOut => {
                self.authorization.fetch_add(1, Ordering::Relaxed);
            }
            Failure::Network | Failure::WorkspaceTimeout => {
                self.connectivity.fetch_add(1, Ordering::Relaxed);
            }
            Failure::Unsupported | Failure::Request(_) | Failure::IdentityChanged => {}
        }
        if let Ok(mut days) = self.days.lock() {
            let today = model::now() / 86400;
            if days.0 != today {
                *days = (today, 0);
            }
            days.1 += 1;
        }
    }
    pub fn snapshot(&self) -> Value {
        let today = self
            .days
            .lock()
            .ok()
            .filter(|d| d.0 == model::now() / 86400)
            .map_or(0, |d| d.1);
        json!({
        "syncs":self.syncs.load(Ordering::Relaxed),"snapshots":self.snapshots.load(Ordering::Relaxed),
        "reports":self.reports.load(Ordering::Relaxed),"desktop":self.desktop.load(Ordering::Relaxed),
        "today":today, "quotaErrors":self.quota_errors.load(Ordering::Relaxed),
        "authorization":self.authorization.load(Ordering::Relaxed),"connectivity":self.connectivity.load(Ordering::Relaxed),
        "profiles":self.profiles.load(Ordering::Relaxed),"failures":self.failures.load(Ordering::Relaxed)
        })
    }
}

impl TeamSync {
    pub(crate) fn reviewed(&self, account: &model::Account) -> bool {
        let Ok(fp) = SecretBundle::from_account(account).fingerprint() else {
            return false;
        };
        self.state
            .lock()
            .is_ok_and(|s| s.approved.get(&account.info.id) == Some(&fp))
    }
    pub(super) fn review_shares(
        &self,
        shares: &mut Vec<Share>,
        local: &[model::Account],
        ws: &Value,
        role: &str,
    ) {
        let rows = self.accounts_snapshot();
        let current = self.desktop_id.lock().ok().and_then(|id| *id);
        shares.retain_mut(|share| {
            let Some(account) = local.iter().find(|a| a.info.id == share.local_id) else {
                return false;
            };
            // Never republish the last independent profile scan as a desktop check.
            share.observation = account
                .desktop
                .as_ref()
                .filter(|v| {
                    current == Some(share.local_id)
                        && matches!(v.state, model::ConnectionState::Connected)
                        && v.online_verified_at.is_some()
                        && v.email
                            .as_ref()
                            .is_some_and(|email| email.eq_ignore_ascii_case(&account.info.email))
                })
                .and_then(|v| {
                    Some(super::ObservationUpload {
                        account_id: share.remote_id.clone(),
                        observed_at: v.checked_at as i64,
                        plan: super::share_plan(account),
                        availability: super::enum_key(&account.info.availability),
                        state: super::enum_key(&v.state),
                        quota: Some(super::convert_quota(v.quota.as_ref()?)?),
                        online_verified_at: v.online_verified_at.map(|t| t as i64),
                    })
                });
            let approved = self.reviewed(account);
            let row = rows.iter().find(|row| row.remote_id == share.remote_id);
            let access = ws["directory"][&share.remote_id]["level"]
                .as_i64()
                .unwrap_or(0);
            if row.is_none() {
                return approved
                    && !matches!(role, "operator" | "viewer")
                    && !self.links().contains_key(&share.local_id.to_string());
            }
            let row = row.unwrap();
            if access < 2 || self.automatic_usage_id(account).as_ref() != Some(&share.remote_id) {
                return false;
            }
            if !approved || access < 4 {
                share.label.clone_from(&row.label);
                share.plan.clone_from(&row.plan);
                share.secret = None;
                share.identity_key = None;
            }
            true
        });
    }

    pub(super) fn detach(&self, vault: &crate::vault::Vault) -> Result<(), String> {
        let batch = secrets::SaveBatch {
            config: Default::default(),
            state: Default::default(),
            secrets: Default::default(),
        };
        batch
            .save(self, vault)
            .map_err(|error| self.storage_error(error))?;
        self.stop();
        *self.config.lock().map_err(|_| "团队配置不可用")? = batch.config;
        Ok(())
    }
}

pub(super) async fn post(session: &Session, action: &Value) -> Result<(), String> {
    let response = http_client()?
        .post(format!(
            "{}/v1/workspace",
            session.config.server_url.trim_end_matches('/')
        ))
        .bearer_auth(session.token.as_str())
        .header("Content-Type", "application/json")
        .timeout(std::time::Duration::from_secs(6))
        .body(action.to_string())
        .send()
        .await
        .map_err(|_| "团队服务不可用，操作尚未确认。")?;
    match response.status().as_u16() {
        200..=299 => Ok(()),
        401 => Err("设备授权已失效。".into()),
        403 => Err("当前成员没有该操作权限。".into()),
        409 => Err("记录已变更或仍需移交所有者权限，请刷新确认。".into()),
        _ => Err("团队服务未接受操作，请核对客户端与服务端版本。".into()),
    }
}

#[tauri::command]
pub async fn workspace_action(
    state: State<'_, AppState>,
    action: Value,
) -> Result<TeamView, String> {
    let kind = action["kind"].as_str().ok_or("缺少操作类型")?;
    if kind == "detach" {
        let mut inner = state.guard()?;
        state.team.detach(inner.vault()?)?;
        return Ok(state.team.view());
    }
    let session = Session::start(&state)?;
    let info = session.verify().await?;
    session.check(&state)?;
    if !info.workspace.is_object() {
        return Err("团队服务端尚未支持目录管理。".into());
    }
    if kind == "approve" || kind == "unpublish" {
        let mut inner = session.guard(&state)?;
        let vault = inner.vault()?;
        let ids: Vec<Uuid> =
            serde_json::from_value(action["ids"].clone()).map_err(|_| "请选择账号")?;
        let mut next = state
            .team
            .state
            .lock()
            .map_err(|_| "团队记录不可用")?
            .clone();
        if kind == "approve"
            && (!session.config.share_all || matches!(info.role.as_str(), "viewer" | "operator"))
        {
            return Err("请检查共享设置和成员权限。".into());
        }
        for id in ids {
            if kind == "unpublish" {
                next.approved.remove(&id);
                continue;
            }
            let a = crate::get_account(&vault.book.accounts, id)?;
            if session.config.excluded.contains(&id)
                || action["versions"][id.to_string()].as_str()
                    != Some(vault.edit_version(a)?.as_str())
            {
                return Err("账号或共享范围已变化，请重新核对。".into());
            }
            next.approved
                .insert(id, SecretBundle::from_account(a).fingerprint()?);
        }
        secrets::write_state(
            &state.team.state_path(),
            &*state.team.state_key().ok_or("团队状态不可用")?,
            &next,
        )?;
        *state.team.state.lock().map_err(|_| "团队记录不可用")? = next;
        state.team.invalidate();
    } else {
        if matches!(kind, "intent" | "login" | "logout" | "uncertain" | "cancel") {
            return Err("请通过本机登录核验更新状态。".into());
        }
        post(&session, &action).await?;
        let mut inner = session.guard(&state)?;
        if kind == "leave" {
            state.team.detach(inner.vault()?)?;
            return Ok(state.team.view());
        }
    }
    state.team.request_sync();
    Ok(state.team.view())
}

// Retrieve a single authorized record for an explicit user operation. Never
// serialize its envelope or seed to the WebView, save it or add it to Book.
#[tauri::command]
pub async fn workspace_copy(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    field: String,
) -> Result<(), String> {
    let session = Session::start(&state)?;
    let bundle = authorized_bundle(&state, &session, &id, None).await?;
    let mut guard = session.guard(&state)?;
    let code;
    let text = match field.as_str() {
        "email" => bundle.email.as_str(),
        "password" => bundle.password.as_str(),
        "code" => {
            code = Zeroizing::new(model::totp_code(&bundle.totp, model::now())?);
            code.as_str()
        }
        _ => return Err("不支持该操作。".into()),
    };
    if text.is_empty() {
        return Err("该字段为空。".into());
    }
    guard.vault()?.activity();
    crate::copy_and_clear(app, text)
}

// The server checks the device and effective access again on the secret endpoint.
// A login must keep using exactly the record that was shown for confirmation.
pub(super) async fn authorized_bundle(
    state: &AppState,
    session: &Session,
    id: &str,
    selection: Option<(&str, u64)>,
) -> Result<SecretBundle, String> {
    session.check(state)?;
    let info = session.verify().await?;
    session.check(state)?;
    if selection.is_some_and(|(device, _)| info.workspace["device"].as_str() != Some(device)) {
        return Err("团队设备已变化，请重新选择账号。".into());
    }
    if info.workspace["directory"][id]["level"]
        .as_i64()
        .unwrap_or(0)
        < 3
        || !session.config.auto_import
        || matches!(info.role.as_str(), "operator" | "viewer")
    {
        return Err("未授权按需访问团队凭据。".into());
    }
    let key = state.team.team_key().ok_or("请先配置团队密钥。")?;
    let response = http_client()?
        .post(format!(
            "{}/v1/accounts/secrets",
            session.config.server_url.trim_end_matches('/')
        ))
        .bearer_auth(session.token.as_str())
        .header("Content-Type", "application/json")
        .body(json!([id]).to_string())
        .send()
        .await
        .map_err(|_| "无法访问团队凭据。")?;
    if !response.status().is_success() {
        return Err("团队授权已失效。".into());
    }
    let rows: Vec<super::AccountView> =
        serde_json::from_slice(&response.bytes().await.map_err(|_| "获取团队凭据失败")?)
            .map_err(|_| "团队响应无效")?;
    let row = rows
        .iter()
        .find(|row| row.remote_id == id)
        .ok_or("该账号不可用。")?;
    if selection.is_some_and(|(_, revision)| row.revision != revision) {
        return Err("团队凭据已更新，请刷新后重新确认。".into());
    }
    session.check(state)?;
    super::sync::decrypt_remote(&key, &session.config, row)
}

pub fn schedule(app: &AppHandle, state: &AppState, kind: &'static str, id: Option<Uuid>) {
    if kind != "uncertain" {
        if let Ok(mut remote) = state.team.remote_desktop.lock() {
            *remote = None;
        }
    }
    // An uncertain read preserves the server's last mark but blocks fresh uploads.
    if let Ok(mut active) = state.team.desktop_id.lock() {
        *active = id;
    }
    if !state.team.config().enabled {
        return;
    }
    let stamp = state.team.metrics.sequence.fetch_add(1, Ordering::SeqCst) + 1;
    let epoch = *state.team.epoch.borrow();
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<AppState>();
        if stamp != state.team.metrics.sequence.load(Ordering::SeqCst)
            || epoch != *state.team.epoch.borrow()
        {
            return;
        }
        if activity(&state, kind, id, "").await.is_err() {
            state.team.request_sync();
        }
    });
}

pub async fn activity(
    state: &AppState,
    kind: &str,
    id: Option<Uuid>,
    attempt: &str,
) -> Result<(), String> {
    let _serial = state.team.usage_lock.lock().await;
    let session = Session::start(state)?;
    if !session.config.share_usage {
        return Ok(());
    }
    let (remote, modern) = {
        let mut guard = session.guard(state)?;
        let view = state.team.view();
        if view.role == "viewer" {
            return Ok(());
        }
        let remote = id
            .filter(|id| !session.config.excluded.contains(id))
            .and_then(|id| {
                let account = crate::get_account(&guard.vault().ok()?.book.accounts, id).ok()?;
                view.usage_links
                    .get(&id)
                    .cloned()
                    .or_else(|| state.team.automatic_usage_id(account))
            })
            .filter(|id| {
                view.workspace["directory"][id]["level"]
                    .as_i64()
                    .unwrap_or(0)
                    >= 2
            });
        (remote, view.workspace.is_object())
    };
    if !modern {
        return Ok(());
    }
    let kind = match (kind, &remote) {
        ("login", None) => "logout",
        ("intent", None) => return Ok(()),
        _ => kind,
    };
    post(
        &session,
        &json!({"kind":kind,"accountId":remote.unwrap_or_default(),"attempt":attempt}),
    )
    .await?;
    session.check(state)?;
    Ok(())
}

#[tauri::command]
pub async fn team_attempt(
    state: State<'_, AppState>,
    id: Uuid,
    attempt: Uuid,
    finished: bool,
) -> Result<(), String> {
    if !state
        .team
        .status
        .lock()
        .is_ok_and(|s| s.workspace.is_object())
    {
        if !finished {
            return super::usage::publish(&state, id).await;
        }
        return Ok(());
    }
    activity(
        &state,
        if finished { "cancel" } else { "intent" },
        Some(id),
        &attempt.to_string(),
    )
    .await
}
