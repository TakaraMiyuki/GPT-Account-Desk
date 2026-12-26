use super::{http_client, model, secrets, sync::Session, SecretBundle, Share, TeamSync, TeamView};
use crate::AppState;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Default)]
pub struct Metrics {
    pub syncs: AtomicU64,
    pub snapshots: AtomicU64,
}
impl Metrics {
    pub fn snapshot(&self) -> Value {
        json!({
            "syncs": self.syncs.load(Ordering::Relaxed),
            "snapshots": self.snapshots.load(Ordering::Relaxed),
        })
    }
}

impl TeamSync {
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
        .timeout(std::time::Duration::from_secs(15))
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

// A local preview only. Do not embed personal data in TeamView or team data in Account.
#[tauri::command]
pub fn team_candidates(state: State<AppState>) -> Result<Vec<Value>, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    vault
        .book
        .accounts
        .iter()
        .map(|account| {
            let remote = state.team.publication_target(account);
            Ok(json!({
                "id": account.info.id,
                "number": account.info.number,
                "email": account.info.email,
                "source":super::grades::local_source(&state.team.config().team_id,account),
                "editVersion": vault.edit_version(account)?,
                "remoteId": remote,
                "conflict": state.team.identity_conflict(account),
            }))
        })
        .collect()
}

fn publication(
    state: &AppState,
    session: &Session,
    info: &super::TeamInfo,
    action: &Value,
) -> Result<Vec<Share>, String> {
    let mut inner = session.guard(state)?;
    let vault = inner.vault()?;
    let ids: Vec<Uuid> = serde_json::from_value(action["ids"].clone()).map_err(|_| "请选择账号")?;
    let include_secrets = session.config.sends_secrets() && state.team.team_key().is_some();
    if ids.is_empty()
        || !session.config.share_all
        || !matches!(info.role.as_str(), "owner" | "admin" | "member")
        || action["device"].as_str().is_none()
        || action["device"] != info.workspace["device"]
        || action["includeSecrets"].as_bool() != Some(include_secrets)
    {
        return Err("发布范围、设备或权限已变化，请重新确认。".into());
    }
    let mut selected = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in ids {
        let account = crate::get_account(&vault.book.accounts, id)?;
        let key = id.to_string();
        if session.config.excluded.contains(&id)
            || action["versions"][&key].as_str() != Some(vault.edit_version(account)?.as_str())
            || state.team.identity_conflict(account)
        {
            return Err("账号或共享范围已变化，请重新核对。".into());
        }
        let mut share = state
            .team
            .shares(std::slice::from_ref(account))
            .pop()
            .ok_or("账号关联待核实，无法发布。")?;
        let remote = state.team.publication_target(account);
        let entry = &info.workspace["directory"][&share.remote_id];
        if !seen.insert(share.remote_id.clone())
            || action["targets"][&key] != json!(remote)
            || (remote.is_some()
                && (remote.as_ref() != Some(&share.remote_id)
                    || entry["level"].as_i64().unwrap_or(0) < 4))
            || (remote.is_none() && (!entry.is_null() || state.team.links().contains_key(&key)))
        {
            return Err("团队记录或权限已变化，请刷新后重新确认。".into());
        }
        // A suppressed credential change (stale revision, no trusted baseline
        // or newer team key) must not appear to be a successful publication.
        if include_secrets && share.secret.is_none() {
            let links = state.team.links();
            let link = links
                .get(&key)
                .ok_or("无法核实团队凭据版本，请先核对关联。")?;
            let bundle = SecretBundle::from_account(account);
            if !bundle.matches_baseline(&bundle.fingerprint()?, &link.fingerprint)
                || !state.team.accounts_snapshot().iter().any(|row| {
                    row.remote_id == share.remote_id
                        && row.has_secret
                        && row.revision == link.revision
                        && row.key_version == Some(link.key_version)
                })
            {
                return Err("团队凭据版本已变化，未发布本机资料。".into());
            }
        }
        if !include_secrets {
            share.identity_key = None;
        }
        selected.push(share);
    }
    Ok(selected)
}

#[tauri::command]
pub async fn workspace_action(
    app: AppHandle,
    state: State<'_, AppState>,
    action: Value,
) -> Result<TeamView, String> {
    let kind = action["kind"].as_str().ok_or("缺少操作类型")?;
    if kind == "detach" {
        let mut inner = state.guard()?;
        state.team.detach(inner.vault()?)?;
        let _ = app.emit("team-changed", ());
        return Ok(state.team.view());
    }
    let session = Session::start(&state)?;
    // Capture the session before queueing. Locking or changing teams cancels queued work.
    let _snapshot = state.team.snapshot_lock.lock().await;
    session.check(&state)?;
    let info = session.verify().await?;
    session.check(&state)?;
    if info.workspace["grades"] == 1 {
        return Err("请使用新版团队管理。".into());
    }
    if !info.workspace.is_object() {
        return Err("团队服务端尚未支持目录管理。".into());
    }
    let mut refreshed_account: Option<super::AccountView> = None;
    let mut refresh_accounts_list = false;
    if kind == "approve" {
        // Only this user action can construct an upload. Never queue or replay it.
        let shares = publication(&state, &session, &info, &action)?;
        let result = super::sync::upload(&state, &session, shares).await;
        state.team.request_sync();
        result?;
        refresh_accounts_list = true;
    } else if kind == "tag" {
        let raw_id = action["accountId"].as_str().ok_or("缺少团队账号编号。")?;
        let account_id = Uuid::parse_str(raw_id.trim())
            .map_err(|_| "团队账号编号格式无效。")?
            .to_string();
        let value = action["value"].as_str().map(str::trim).unwrap_or("");
        if value.chars().count() > 5 || value.chars().any(char::is_control) {
            return Err("团队标记最多 5 个字，且不能包含控制字符。".into());
        }
        let mut payload = action.clone();
        payload["accountId"] = json!(account_id);
        payload["value"] = json!(value);
        post(&session, &payload).await.map_err(|err| {
            if err.contains("未接受操作") {
                "团队标记需要升级团队服务端后生效。".into()
            } else {
                err
            }
        })?;
        let _guard = session.guard(&state)?;
    } else if kind == "plan" || kind == "status" {
        if !matches!(info.role.as_str(), "owner" | "admin") {
            return Err("当前成员没有该操作权限。".into());
        }
        let raw_id = action["accountId"].as_str().ok_or("缺少团队账号编号。")?;
        let account_id = Uuid::parse_str(raw_id.trim())
            .map_err(|_| "团队账号编号格式无效。")?
            .to_string();
        let value = action["value"]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or("缺少目标状态。")?;
        let base = session.config.server_url.trim_end_matches('/');
        if kind == "plan" {
            if value.chars().count() > 60 || value.chars().any(char::is_control) {
                return Err("套餐名称格式无效。".into());
            }
            let response = http_client()?
                .patch(format!("{base}/v1/accounts/{account_id}"))
                .bearer_auth(session.token.as_str())
                .header("Content-Type", "application/json")
                .timeout(std::time::Duration::from_secs(15))
                .body(json!({ "plan": value }).to_string())
                .send()
                .await
                .map_err(|_| "团队服务不可用，操作尚未确认。")?;
            match response.status().as_u16() {
                200..=299 => {
                    if let Ok(bytes) = response.bytes().await {
                        if let Ok(view) = serde_json::from_slice::<super::AccountView>(&bytes) {
                            refreshed_account = Some(view);
                        }
                    }
                }
                401 => return Err("设备授权已失效。".into()),
                403 => return Err("当前成员没有该操作权限。".into()),
                404 => return Err("该团队账号不存在或已被删除。".into()),
                409 => return Err("账号记录已被其他成员更新，请刷新后重试。".into()),
                _ => return Err("团队服务未接受套餐变更。".into()),
            }
        } else {
            if action["version"].as_i64().is_none() {
                return Err("缺少记录版本，请刷新后重试。".into());
            }
            let mut payload = action.clone();
            payload["accountId"] = json!(account_id);
            payload["value"] = json!(value);
            // Prefer /v1/workspace so upgraded servers record the edit in team audit log.
            let ws_response = http_client()?
                .post(format!("{base}/v1/workspace"))
                .bearer_auth(session.token.as_str())
                .header("Content-Type", "application/json")
                .timeout(std::time::Duration::from_secs(15))
                .body(payload.to_string())
                .send()
                .await
                .map_err(|_| "团队服务不可用，操作尚未确认。")?;
            match ws_response.status().as_u16() {
                200..=299 => {
                    refresh_accounts_list = true;
                }
                401 => return Err("设备授权已失效。".into()),
                403 => return Err("当前成员没有该操作权限。".into()),
                409 => return Err("记录已变更，请刷新后重试。".into()),
                400 => {
                    let body = ws_response.text().await.unwrap_or_default();
                    if !body.contains("未知操作") {
                        return Err("团队服务未接受状态变更。".into());
                    }
                    // Fallback for older servers without workspace status action.
                    let existing = state
                        .team
                        .accounts_snapshot()
                        .into_iter()
                        .find(|row| row.remote_id == account_id);
                    let plan = existing
                        .as_ref()
                        .map(|row| row.plan.clone())
                        .filter(|p| !p.trim().is_empty())
                        .unwrap_or_else(|| "unknown".into());
                    let prev_obs = existing.as_ref().and_then(|row| row.latest.as_ref());
                    let prev_state = prev_obs
                        .map(|o| o.state.as_str())
                        .filter(|s| {
                            matches!(
                                *s,
                                "connected" | "reauth" | "unreachable" | "identityMismatch"
                            )
                        })
                        .unwrap_or("connected");
                    let (availability, obs_state) = match value {
                        "available" => ("available", "connected"),
                        "reauth" => ("available", "reauth"),
                        "unavailable" => ("unavailable", prev_state),
                        "unchecked" => ("unchecked", "connected"),
                        _ => return Err("不支持的团队状态。".into()),
                    };
                    let obs = json!({
                        "observations": [{
                            "accountId": account_id,
                            "observedAt": model::now() as i64,
                            "plan": plan,
                            "availability": availability,
                            "state": obs_state,
                            "quota": prev_obs.and_then(|o| o.quota.as_ref()),
                            "onlineVerifiedAt": prev_obs.and_then(|o| o.online_verified_at),
                        }]
                    });
                    let response = http_client()?
                        .post(format!("{base}/v1/observations"))
                        .bearer_auth(session.token.as_str())
                        .header("Content-Type", "application/json")
                        .timeout(std::time::Duration::from_secs(15))
                        .body(obs.to_string())
                        .send()
                        .await
                        .map_err(|_| "团队服务不可用，操作尚未确认。")?;
                    match response.status().as_u16() {
                        200..=299 => {
                            refresh_accounts_list = true;
                        }
                        401 => return Err("设备授权已失效。".into()),
                        403 => return Err("当前成员没有该操作权限。".into()),
                        _ => return Err("团队服务未接受状态变更。".into()),
                    }
                }
                _ => return Err("团队服务未接受状态变更。".into()),
            }
        }
        let _guard = session.guard(&state)?;
    } else if matches!(
        kind,
        "claim"
            | "withdraw"
            | "assign"
            | "access"
            | "maintenance"
            | "role"
            | "remove"
            | "leave"
            | "revoke"
    ) {
        let mut payload = action.clone();
        if matches!(
            kind,
            "claim" | "withdraw" | "assign" | "access" | "maintenance"
        ) {
            let raw_id = action["accountId"].as_str().ok_or("缺少团队账号编号。")?;
            let account_id = Uuid::parse_str(raw_id.trim())
                .map_err(|_| "团队账号编号格式无效。")?
                .to_string();
            payload["accountId"] = json!(account_id);
        }
        post(&session, &payload).await?;
        let mut inner = session.guard(&state)?;
        if kind == "leave" {
            state.team.detach(inner.vault()?)?;
            let _ = app.emit("team-changed", ());
            return Ok(state.team.view());
        }
    } else if matches!(kind, "intent" | "login" | "logout" | "uncertain" | "cancel") {
        return Err("请通过团队页登录团队账号。".into());
    } else {
        return Err("未知的团队操作类型。".into());
    }
    // Publish the fresh snapshot before releasing the shared poll/edit lock.
    {
        let fetched_accounts = if refresh_accounts_list {
            let base = session.config.server_url.trim_end_matches('/');
            match http_client() {
                Ok(client) => match client
                    .get(format!("{base}/v1/accounts"))
                    .bearer_auth(session.token.as_str())
                    .timeout(std::time::Duration::from_secs(15))
                    .send()
                    .await
                {
                    Ok(resp) if resp.status().is_success() => {
                        resp.bytes().await.ok().and_then(|bytes| {
                            serde_json::from_slice::<Vec<super::AccountView>>(&bytes).ok()
                        })
                    }
                    _ => None,
                },
                Err(_) => None,
            }
        } else {
            None
        };
        let fresh_info = session.verify().await.ok();
        {
            let _guard = session.guard(&state)?;
            if let Some(view) = refreshed_account {
                state.team.cache_account(view);
            }
            if let Some(rows) = fetched_accounts {
                state.team.replace_accounts(rows);
            }
            if let Some(fresh) = fresh_info {
                state.team.set_team_info(&fresh);
            }
        }
        let _ = app.emit("team-changed", ());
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
    let mut attempts = 0;
    let response = loop {
        let resp = http_client()?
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
        let code = resp.status().as_u16();
        if matches!(code, 502..=504) && attempts == 0 {
            attempts += 1;
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            continue;
        }
        break resp;
    };
    match response.status().as_u16() {
        200..=299 => {}
        401 => return Err("设备授权已失效。".into()),
        403 => return Err("未授权按需访问团队凭据。".into()),
        429 => return Err("操作过于频繁，请稍后重试。".into()),
        500..=599 => return Err("团队服务暂时不可用，请稍后重试。".into()),
        _ => return Err("团队授权已失效。".into()),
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
