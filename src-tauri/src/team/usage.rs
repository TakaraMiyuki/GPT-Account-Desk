use super::{http_client, sync::Session, TeamView};
use crate::AppState;
use std::time::Duration;
use tauri::State;
use uuid::Uuid;

impl super::TeamSync {
    pub(crate) fn identity_conflict(&self, account: &crate::model::Account) -> bool {
        if self.team_key().is_none() || self.automatic_usage_id(account).is_some() {
            return false;
        }
        let id = account.info.id;
        let legacy = super::secrets::remote_id(&self.config().team_id, id);
        self.links().contains_key(&id.to_string())
            || self.accounts.lock().is_ok_and(|rows| {
                rows.iter()
                    .any(|r| r.remote_id == legacy || r.previous_ids.contains(&legacy))
            })
    }

    pub(crate) fn automatic_usage_id(&self, account: &crate::model::Account) -> Option<String> {
        let id = account.info.id;
        let linked = {
            let saved = self.state.lock().ok()?;
            let link = saved.links.get(&id.to_string());
            if link.is_some_and(|l| saved.deleted.contains(&l.remote_id)) {
                return None;
            }
            link.map(|l| l.remote_id.clone())
        };
        let key = self.team_key();
        let aliases = key
            .as_ref()
            .map(|k| k.identity_candidates(account))
            .unwrap_or_default();
        let local_remote = super::secrets::remote_id(&self.config().team_id, id);
        let known = self.accounts.lock().ok()?;
        let compatible = |row: &super::AccountView| {
            key.as_ref().is_none_or(|k| {
                row.key_version.is_some_and(|v| v != k.version)
                    || row
                        .identity_key
                        .as_ref()
                        .is_none_or(|identity| aliases.contains(identity))
            })
        };
        if let Some(remote) = linked {
            return known
                .iter()
                .find(|row| row.remote_id == remote && compatible(row))
                .map(|row| row.remote_id.clone());
        }
        aliases
            .iter()
            .find_map(|alias| {
                known
                    .iter()
                    .find(|a| a.identity_key.as_ref() == Some(alias))
                    .map(|a| a.remote_id.clone())
            })
            .or_else(|| {
                known
                    .iter()
                    .find(|row| {
                        compatible(row)
                            && (row.remote_id == local_remote
                                || row.previous_ids.contains(&local_remote))
                    })
                    .map(|row| row.remote_id.clone())
            })
    }
}

// Manual mappings coordinate usage only. They must never authorize importing
// or overwriting a credential, even when two masked addresses look alike.
#[tauri::command]
pub fn set_team_usage_link(
    state: State<AppState>,
    id: Uuid,
    remote_id: Option<String>,
) -> Result<TeamView, String> {
    let session = Session::start(&state)?;
    let mut inner = session.guard(&state)?;
    if !inner.vault()?.book.accounts.iter().any(|a| a.info.id == id)
        || session.config.excluded.contains(&id)
    {
        return Err("账号不存在或已排除。".into());
    }
    if remote_id.as_ref().is_some_and(|id| {
        !state
            .team
            .accounts_snapshot()
            .iter()
            .any(|row| &row.remote_id == id)
    }) {
        return Err("团队账号不存在，请重新同步。".into());
    }
    {
        let mut saved = state.team.state.lock().map_err(|_| "同步状态不可用。")?;
        if let Some(remote) = remote_id {
            saved.usage_links.insert(id, remote);
        } else {
            saved.usage_links.remove(&id);
        }
    }
    state.team.persist_state();
    state.team.check_storage()?;
    state.team.invalidate();
    Ok(state.team.view())
}

#[tauri::command]
pub async fn mark_team_usage(state: State<'_, AppState>, id: Uuid) -> Result<(), String> {
    publish(&state, id).await
}

pub(super) async fn publish(state: &AppState, id: Uuid) -> Result<(), String> {
    let session = Session::start(state)?;
    if !session.config.share_usage {
        return Ok(());
    }
    let _queue = state.team.usage_lock.lock().await;
    let remote = {
        let mut inner = session.guard(state)?;
        let vault = inner.vault()?;
        let account = vault
            .book
            .accounts
            .iter()
            .find(|row| row.info.id == id)
            .ok_or("本地账号不存在。")?;
        if session.config.excluded.contains(&id) {
            String::new()
        } else {
            let manual = state
                .team
                .state
                .lock()
                .map_err(|_| "同步状态不可用。")?
                .usage_links
                .get(&id)
                .cloned();
            manual
                .or_else(|| state.team.automatic_usage_id(account))
                .unwrap_or_default()
        }
    };
    let info = tokio::time::timeout(Duration::from_secs(4), session.verify())
        .await
        .map_err(|_| "团队服务连接超时。")??;
    if !info.capabilities.iter().any(|v| v == "memberUsageV1") || info.role == "viewer" {
        return Ok(());
    }
    session.check(state)?;
    let response = http_client()?
        .put(format!(
            "{}/v1/me/usage",
            session.config.server_url.trim_end_matches('/')
        ))
        .bearer_auth(session.token.as_str())
        .timeout(Duration::from_secs(4))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(serde_json::json!({"accountId":remote}).to_string())
        .send()
        .await
        .map_err(|_| "无法连接团队服务。")?;
    let _guard = session.guard(state)?;
    if !response.status().is_success() {
        return Err(format!("团队标记未更新（{}）。", response.status()));
    }
    if remote.is_empty() && !session.config.excluded.contains(&id) {
        return Err("账号尚未关联团队记录，已清除之前的标记。".into());
    }
    Ok(())
}
