use super::{http_client, secrets, sync::Session, TeamInfo, TeamView};
use crate::{model, AppState};
use data_encoding::HEXLOWER;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State};

fn identity(team: &str, email: &str) -> String {
    HEXLOWER.encode(&Sha256::digest(format!(
        "account-desk-directory-v1\0{team}\0{}",
        email.trim().to_lowercase()
    )))
}

// Keep the previous local number and the original account untouched. Matching
// an email alone is never sufficient to mark a personal row as published.
pub(super) fn local_source(team: &str, row: &model::Account) -> String {
    secrets::remote_id(team, row.info.id)
}

pub(super) fn apply(state: &AppState, info: &TeamInfo) {
    state.team.replace_accounts(Vec::new());
    if let Ok(mut events) = state.team.events.lock() {
        events.clear()
    }
    state.team.set_team_info(info);
    state.team.mark_connected();
}

async fn post(session: &Session, payload: Value) -> Result<(), String> {
    let result = http_client()?
        .post(format!(
            "{}/v1/grades",
            session.config.server_url.trim_end_matches('/')
        ))
        .bearer_auth(session.token.as_str())
        .header("Content-Type", "application/json")
        .body(payload.to_string())
        .send()
        .await
        .map_err(|_| "团队服务不可用，操作尚未确认。")?;
    if !result.status().is_success() {
        let status = result.status();
        let body = result.text().await.unwrap_or_default();
        let response: Value = serde_json::from_str(&body).unwrap_or_default();
        return Err(response["error"]["message"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| format!("团队操作失败（{status}）")));
    }
    Ok(())
}

#[tauri::command]
pub async fn grade_action(
    app: AppHandle,
    state: State<'_, AppState>,
    action: Value,
) -> Result<TeamView, String> {
    let session = Session::start(&state)?;
    let _lock = state.team.snapshot_lock.lock().await;
    let info = session.verify().await?;
    session.check(&state)?;
    let kind = action["kind"].as_str().ok_or("缺少操作")?;
    if action["device"] != info.workspace["device"]
        || action["device"].as_str().is_none()
        || action["team"] != info.team_id
    {
        return Err("团队或设备已变化，请重新确认。".into());
    }
    if kind == "activate" {
        if info.workspace["gradesAvailable"] != true || info.role != "owner" {
            return Err("请先升级服务端，并由组长启用。".into());
        }
    } else if info.workspace["grades"] != 1 {
        return Err("当前团队尚未启用新版管理。".into());
    }
    let payload = match kind {
        "publish" => {
            let mut inner = session.guard(&state)?;
            let vault = inner.vault()?;
            let id = action["local"]
                .as_str()
                .and_then(|v| v.parse().ok())
                .ok_or("请选择个人账号")?;
            let row = crate::get_account(&vault.book.accounts, id)?;
            vault.check_edit_version(row, action["editVersion"].as_str())?;
            if session.config.excluded.contains(&id) {
                return Err("此账号已排除。".into());
            }
            let number = row
                .info
                .number
                .trim_start_matches("GPT-")
                .parse::<i64>()
                .ok();
            json!({"kind":kind,"source":local_source(&info.team_id,row),"label":secrets::mask_email(&row.info.email),
       "fingerprint":identity(&info.team_id,&row.info.email),"plan":row.info.plan,"value":number})
        }
        "activate" | "grade" | "contract" | "requestGrade" | "requestResource" | "declineGrade"
        | "declineResource" | "withdrawOwn" | "withdraw" | "remove" | "leave" | "issue"
        | "archive" | "assign" | "claim" | "number" | "availability" => {
            let mut data = json!({"kind":kind});
            for key in ["resource", "target", "version", "value", "source"] {
                if let Some(v) = action.get(key) {
                    data[key] = v.clone()
                }
            }
            data
        }
        _ => return Err("未知操作。".into()),
    };
    session.check(&state)?;
    let response = post(&session, payload).await;
    state.team.request_sync();
    response?;
    if kind == "leave" {
        let mut guard = session.guard(&state)?;
        state.team.detach(guard.vault()?)?;
    } else {
        let fresh = session.verify().await?;
        let _guard = session.guard(&state)?;
        apply(&state, &fresh);
    }
    let _ = app.emit("team-changed", ());
    Ok(state.team.view())
}

pub(crate) struct Check {
    session: Session,
    resource: Option<String>,
    joined: i64,
    pub(crate) number: Option<i64>,
}
impl Check {
    pub(crate) fn start(state: &AppState, email: &str) -> Option<Self> {
        let session = Session::start(state).ok()?;
        let status = state.team.status.lock().ok()?;
        let ws = &status.workspace;
        if !status.connected || ws["grades"] != 1 || ws["active"] != true {
            return None;
        }
        let fingerprint = identity(&session.config.team_id, email);
        let resource = ws["resources"]
            .as_array()?
            .iter()
            .find(|r| r["fingerprint"] == fingerprint && r["unavailable"] == false);
        Some(Self {
            session,
            resource: resource.and_then(|r| r["id"].as_str()).map(String::from),
            number: resource.and_then(|r| r["number"].as_i64()),
            joined: ws["me"]["joined"].as_i64()?,
        })
    }
    pub(crate) fn is_shared(&self) -> bool {
        self.resource.is_some()
    }
    pub(crate) async fn submit(
        self,
        state: &AppState,
        app: AppHandle,
        quota: Option<crate::quota::Quota>,
    ) -> Result<bool, String> {
        self.session.check(state)?;
        let micros = crate::usage_commands::team_total(app, self.joined).await?;
        let mut body = json!({"kind":"check","micros":micros});
        let shared = self.is_shared();
        if let Some(id) = self.resource {
            let quota = quota.ok_or("未取得额度，未同步团队状态。")?;
            body["resource"] = json!(id);
            body["quota"] = json!(quota);
        }
        self.session.check(state)?;
        post(&self.session, body).await?;
        state.team.request_sync();
        Ok(shared)
    }
}
