use super::{
    crypto::{SecretBundle, TeamKey},
    http_client, normalize_server_url,
    protocol::PROTOCOL_VERSION,
    protocol::{
        AccountView, CreateAccountRequest, EventView, ObservationBatch, TeamInfo,
        UpdateAccountRequest,
    },
    TeamConfig,
};
use crate::{model, AppState};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

const UPLOAD_INTERVAL: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_secs(5);

pub async fn run(app: AppHandle) {
    let started = Instant::now();
    let mut last_upload = started.checked_sub(UPLOAD_INTERVAL).unwrap_or(started);
    let mut last_poll = started.checked_sub(POLL_INTERVAL).unwrap_or(started);
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let state = app.state::<AppState>();
        let generation = {
            let mut inner = match state.guard() {
                Ok(inner) => inner,
                Err(_) => {
                    state.team.stop();
                    continue;
                }
            };
            inner.expire();
            inner.current.as_ref().map(|_| inner.generation)
        };
        let Some(generation) = generation else {
            state.team.stop();
            continue;
        };
        if let Ok(mut inner) = state.guard() {
            inner.expire();
            if let Some(vault) = inner.current.as_mut() {
                state.team.load(vault, generation);
            }
        }
        if !state.team.enabled() {
            continue;
        }
        let config = state.team.config();
        if normalize_server_url(&config.server_url).ok().as_deref()
            != Some(config.server_url.as_str())
        {
            state
                .team
                .set_error("团队服务器地址不安全，请重新保存设置。");
            continue;
        }
        let Some(token) = state.team.token() else {
            state.team.set_error("未配置团队访问令牌。");
            continue;
        };
        if config.server_url.is_empty() || config.team_id.is_empty() {
            continue;
        }
        let requested = state.team.take_request();
        if requested || last_upload.elapsed() >= UPLOAD_INTERVAL {
            last_upload = Instant::now();
            let shares = {
                let mut inner = match state.guard() {
                    Ok(inner) => inner,
                    Err(_) => {
                        state.team.set_error("账号库暂时无法读取。");
                        continue;
                    }
                };
                inner.expire();
                let Some(vault) = inner.current.as_ref() else {
                    continue;
                };
                state.team.shares(&vault.book.accounts)
            };
            let latest = state.team.config();
            if !latest.enabled
                || latest.server_url != config.server_url
                || latest.team_id != config.team_id
            {
                continue;
            }
            if let Err(error) = upload(&state, &config, token.as_str(), shares).await {
                state.team.set_error(error);
            }
        }
        if requested || last_poll.elapsed() >= POLL_INTERVAL {
            last_poll = Instant::now();
            match poll(&state, &config, token.as_str(), generation).await {
                Ok(true) => {
                    let _ = app.emit("team-changed", ());
                }
                Ok(false) => {}
                Err(error) => state.team.set_error(error),
            }
        }
    }
}

async fn upload(
    state: &AppState,
    config: &TeamConfig,
    token: &str,
    shares: Vec<super::Share>,
) -> Result<(), String> {
    if shares.is_empty() {
        return Ok(());
    }
    let client = http_client()?;
    let base = config.server_url.trim_end_matches('/');
    let existing: HashMap<String, AccountView> = state
        .team
        .accounts_snapshot()
        .into_iter()
        .map(|account| (account.remote_id.clone(), account))
        .collect();
    let links = state.team.links();
    let mut observations = Vec::with_capacity(shares.len());
    let mut notices = Vec::new();
    let mut seen = HashSet::new();
    for share in shares {
        if !seen.insert(share.remote_id.clone()) {
            continue;
        }
        let current = existing.get(&share.remote_id);
        let mut ready = current.is_some();
        if current.is_none() {
            let request = CreateAccountRequest {
                remote_id: share.remote_id.clone(),
                label: share.label.clone(),
                plan: share.plan.clone(),
                identity_key: share.identity_key.clone(),
                key_version: share.secret.as_ref().map(|secret| secret.key_version),
                secret: share.secret.as_ref().map(|secret| secret.envelope.clone()),
            };
            let response = client
                .post(format!("{base}/v1/accounts"))
                .bearer_auth(token)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body(&request)?)
                .send()
                .await
                .map_err(|error| format!("创建共享账号失败: {error}"))?;
            let status = response.status();
            if status.is_success() {
                let view = read_account(response).await?;
                state.team.cache_account(view.clone());
                let identity = view
                    .identity_key
                    .clone()
                    .or_else(|| share.identity_key.clone())
                    .unwrap_or_default();
                if let Some(secret) = &share.secret {
                    state.team.record_link(
                        share.local_id,
                        view.remote_id.clone(),
                        view.revision,
                        view.key_version.unwrap_or(secret.key_version),
                        identity,
                        secret.fingerprint.clone(),
                    );
                    state.team.unforce_local(share.local_id);
                    state.team.clear_conflict(share.local_id);
                } else if !view.has_secret {
                    state.team.record_link(
                        share.local_id,
                        view.remote_id.clone(),
                        view.revision,
                        0,
                        identity,
                        String::new(),
                    );
                }
                ready = true;
            } else if status == reqwest::StatusCode::CONFLICT {
                // Another member created this identity first; the next poll
                // fetches it and links/imports it without overwriting anything.
                state.team.unforce_local(share.local_id);
                notices.push("共享账号已存在或已删除，等待下一次同步。".to_string());
                ready = false;
            } else {
                return Err(format!("创建共享账号失败: HTTP {status}"));
            }
        } else if let Some(account) = current {
            let metadata_changed = account.label != share.label || account.plan != share.plan;
            let identity_key = if account.identity_key.is_none() || share.secret.is_some() {
                share.identity_key.clone()
            } else {
                None
            };
            if metadata_changed || identity_key.is_some() || share.secret.is_some() {
                let secret = share.secret.as_ref();
                let request = UpdateAccountRequest {
                    label: metadata_changed.then(|| share.label.clone()),
                    plan: metadata_changed.then(|| share.plan.clone()),
                    base_revision: secret.and_then(|secret| secret.base_revision),
                    identity_key,
                    key_version: secret.map(|secret| secret.key_version),
                    secret: secret.map(|secret| secret.envelope.clone()),
                };
                let response = client
                    .patch(format!("{base}/v1/accounts/{}", share.remote_id))
                    .bearer_auth(token)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body(&request)?)
                    .send()
                    .await
                    .map_err(|error| format!("更新共享账号失败: {error}"))?;
                let status = response.status();
                if status == reqwest::StatusCode::CONFLICT {
                    if share.secret.is_some() {
                        state.team.unforce_local(share.local_id);
                    }
                    notices.push("账号凭据已被其他成员更新，本地版本未覆盖团队版本。".to_string());
                } else if status == reqwest::StatusCode::NOT_FOUND {
                    state.team.unforce_local(share.local_id);
                    notices.push("共享账号已被删除，等待下一次同步。".to_string());
                    ready = false;
                } else if !status.is_success() {
                    return Err(format!("更新共享账号失败: HTTP {status}"));
                } else {
                    let view = read_account(response).await?;
                    state.team.cache_account(view.clone());
                    let identity = view
                        .identity_key
                        .clone()
                        .or_else(|| share.identity_key.clone())
                        .unwrap_or_default();
                    if let Some(secret) = &share.secret {
                        state.team.record_link(
                            share.local_id,
                            view.remote_id.clone(),
                            view.revision,
                            view.key_version.unwrap_or(secret.key_version),
                            identity,
                            secret.fingerprint.clone(),
                        );
                        state.team.unforce_local(share.local_id);
                        state.team.clear_conflict(share.local_id);
                    } else if !view.has_secret && !links.contains_key(&share.local_id.to_string()) {
                        state.team.record_link(
                            share.local_id,
                            view.remote_id.clone(),
                            view.revision,
                            0,
                            identity,
                            String::new(),
                        );
                    }
                }
            }
        }
        if ready {
            observations.push(share.observation);
        }
    }
    if !observations.is_empty() {
        let batch = ObservationBatch { observations };
        let response = client
            .post(format!("{base}/v1/observations"))
            .bearer_auth(token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body(&batch)?)
            .send()
            .await
            .map_err(|error| format!("上传团队状态失败: {error}"))?;
        if !response.status().is_success() {
            return Err(format!("上传团队状态失败: HTTP {}", response.status()));
        }
    }
    state.team.mark_connected();
    if !notices.is_empty() {
        notices.sort();
        notices.dedup();
        state.team.set_notice(notices.join(" "));
    }
    Ok(())
}

async fn poll(
    state: &AppState,
    config: &TeamConfig,
    token: &str,
    generation: u64,
) -> Result<bool, String> {
    let client = http_client()?;
    let base = config.server_url.trim_end_matches('/');
    let since = state.team.last_event_id();
    let events_response = client
        .get(format!("{base}/v1/events?since={since}"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| format!("读取团队事件失败: {error}"))?;
    if events_response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("团队访问令牌已失效，请在设置中重新填写。".into());
    }
    if !events_response.status().is_success() {
        return Err(format!(
            "读取团队事件失败: HTTP {}",
            events_response.status()
        ));
    }
    let events_body = events_response
        .text()
        .await
        .map_err(|_| "无法读取团队事件。".to_string())?;
    let events: Vec<EventView> =
        serde_json::from_str(&events_body).map_err(|_| "团队事件格式无法识别。".to_string())?;

    let info_response = client
        .get(format!("{base}/v1/team"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| format!("读取团队信息失败: {error}"))?;
    if !info_response.status().is_success() {
        return Err(format!("读取团队信息失败: HTTP {}", info_response.status()));
    }
    let info_body = info_response
        .text()
        .await
        .map_err(|_| "无法读取团队信息。".to_string())?;
    let info: TeamInfo =
        serde_json::from_str(&info_body).map_err(|_| "团队信息格式无法识别。".to_string())?;
    if info.protocol_version != PROTOCOL_VERSION {
        return Err(format!(
            "协议版本不匹配：服务器 {}，客户端 {}。",
            info.protocol_version, PROTOCOL_VERSION
        ));
    }
    if info.team_id != config.team_id {
        return Err("访问令牌与团队 ID 不匹配。".into());
    }

    let need_accounts =
        config.auto_import || !events.is_empty() || state.team.accounts_snapshot().is_empty();
    if !need_accounts {
        state.team.set_team_info(&info);
        state.team.mark_connected();
        return Ok(false);
    }
    let include_secret = config.auto_import && state.team.team_key().is_some();
    let accounts_url = if include_secret {
        format!("{base}/v1/accounts?include=secret")
    } else {
        format!("{base}/v1/accounts")
    };
    let accounts_response = client
        .get(accounts_url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| format!("读取共享账号失败: {error}"))?;
    if !accounts_response.status().is_success() {
        return Err(format!(
            "读取共享账号失败: HTTP {}",
            accounts_response.status()
        ));
    }
    let accounts_body = accounts_response
        .text()
        .await
        .map_err(|_| "无法读取共享账号。".to_string())?;
    let accounts: Vec<AccountView> =
        serde_json::from_str(&accounts_body).map_err(|_| "共享账号格式无法识别。".to_string())?;
    let full_accounts = accounts.clone();
    state.team.apply_poll(events, accounts, Some(info));
    if config.auto_import {
        let (_, notice) = auto_import(state, config, &full_accounts, generation);
        if let Some(notice) = notice {
            state.team.set_notice(notice);
        }
        let remote_ids: HashSet<String> = full_accounts
            .iter()
            .map(|account| account.remote_id.clone())
            .collect();
        state.team.prune_conflicts(&remote_ids);
    }
    Ok(true)
}

struct PendingUpdate {
    local_id: Uuid,
    remote_id: String,
    identity_key: String,
    account: model::Account,
    expected_fingerprint: String,
    revision: u64,
    key_version: u32,
    fingerprint: String,
}

struct PendingCreate {
    remote_id: String,
    identity_key: String,
    account: model::Account,
    revision: u64,
    key_version: u32,
    fingerprint: String,
}

fn auto_import(
    state: &AppState,
    config: &TeamConfig,
    remote: &[AccountView],
    generation: u64,
) -> (bool, Option<String>) {
    let Some(key) = state.team.team_key() else {
        return (false, Some("自动导入需要有效的团队密钥。".into()));
    };
    let (local_generation, local) = {
        let mut inner = match state.guard() {
            Ok(inner) => inner,
            Err(_) => return (false, None),
        };
        inner.expire();
        match inner.current.as_ref() {
            Some(vault) => (inner.generation, vault.book.accounts.clone()),
            None => return (false, None),
        }
    };
    if local_generation != generation {
        return (false, None);
    }
    let links = state.team.links();
    let deleted = state.team.deleted_remotes();
    let mut local_by_identity: HashMap<String, Uuid> = HashMap::new();
    for account in &local {
        for identity in key.identity_candidates(account) {
            local_by_identity.entry(identity).or_insert(account.info.id);
        }
    }
    let linked_remote: HashMap<String, Uuid> = links
        .iter()
        .filter_map(|(local_id, link)| {
            Some((link.remote_id.clone(), local_id.parse::<Uuid>().ok()?))
        })
        .collect();
    let mut updates = Vec::new();
    let mut creates: Vec<PendingCreate> = Vec::new();
    let mut notices: Vec<String> = Vec::new();
    for account in remote {
        let Some(identity_key) = account.identity_key.clone() else {
            continue;
        };
        let local_id = linked_remote
            .get(&account.remote_id)
            .copied()
            .or_else(|| local_by_identity.get(&identity_key).copied());
        if let Some(excluded) = local_id.filter(|id| config.excluded.contains(id)) {
            state.team.clear_conflict(excluded);
            state.team.unforce_local(excluded);
            continue;
        }
        if deleted.contains(&account.remote_id) {
            if let Some(local_id) = local_id {
                state.team.clear_conflict(local_id);
                state.team.unforce_local(local_id);
            }
            continue;
        }
        let local_account = local_id.and_then(|id| local.iter().find(|row| row.info.id == id));
        let link = local_id.and_then(|id| links.get(&id.to_string()));
        match (local_account, link) {
            (Some(local_account), Some(link)) => {
                if !account.has_secret {
                    state.team.clear_conflict(local_account.info.id);
                    continue;
                }
                let local_fingerprint = SecretBundle::from_account(local_account)
                    .fingerprint()
                    .unwrap_or_default();
                if account.revision <= link.revision {
                    if local_fingerprint == link.fingerprint {
                        state.team.clear_conflict(local_account.info.id);
                    }
                    continue;
                }
                let bundle = match decrypt_remote(&key, config, account) {
                    Ok(bundle) => bundle,
                    Err(error) => {
                        notices.push(error);
                        continue;
                    }
                };
                let remote_fingerprint = bundle.fingerprint().unwrap_or_default();
                if local_fingerprint == remote_fingerprint {
                    // The server already has exactly this account; this can
                    // happen when a PATCH response was lost after a commit.
                    let identity = if link.identity_key.is_empty() {
                        identity_key.clone()
                    } else {
                        link.identity_key.clone()
                    };
                    state.team.record_link(
                        local_account.info.id,
                        account.remote_id.clone(),
                        account.revision,
                        account.key_version.unwrap_or(key.version),
                        identity,
                        local_fingerprint,
                    );
                    state.team.clear_conflict(local_account.info.id);
                    continue;
                }
                if local_fingerprint != link.fingerprint {
                    state.team.record_conflict(
                        local_account.info.id,
                        account.clone(),
                        "local_changed",
                    );
                    notices.push(
                        "团队账号凭据已更新，但本地账号也有修改，请在团队页选择保留哪一份。"
                            .to_string(),
                    );
                    continue;
                }
                let mut input = bundle.to_input();
                input.number = local_account.info.number.clone();
                match input.into_account(Some(local_account)) {
                    Ok(updated) => {
                        let fingerprint = SecretBundle::from_account(&updated)
                            .fingerprint()
                            .unwrap_or_default();
                        state.team.clear_conflict(local_account.info.id);
                        updates.push(PendingUpdate {
                            local_id: local_account.info.id,
                            remote_id: account.remote_id.clone(),
                            identity_key: link.identity_key.clone(),
                            account: updated,
                            expected_fingerprint: local_fingerprint,
                            revision: account.revision,
                            key_version: account.key_version.unwrap_or(key.version),
                            fingerprint,
                        });
                    }
                    Err(error) => notices.push(error),
                }
            }
            (Some(local_account), None) => {
                if account.has_secret {
                    let bundle = match decrypt_remote(&key, config, account) {
                        Ok(bundle) => bundle,
                        Err(error) => {
                            notices.push(error);
                            continue;
                        }
                    };
                    let local_fingerprint = SecretBundle::from_account(local_account)
                        .fingerprint()
                        .unwrap_or_default();
                    let remote_fingerprint = bundle.fingerprint().unwrap_or_default();
                    if local_fingerprint != remote_fingerprint {
                        state.team.record_conflict(
                            local_account.info.id,
                            account.clone(),
                            "different_credentials",
                        );
                        notices.push(
                            "本地账号与团队账号凭据不一致，请在团队页选择保留哪一份。".to_string(),
                        );
                        continue;
                    }
                    state.team.record_link(
                        local_account.info.id,
                        account.remote_id.clone(),
                        account.revision,
                        account.key_version.unwrap_or(key.version),
                        identity_key,
                        remote_fingerprint,
                    );
                    state.team.clear_conflict(local_account.info.id);
                } else {
                    state.team.record_link(
                        local_account.info.id,
                        account.remote_id.clone(),
                        account.revision,
                        0,
                        identity_key,
                        String::new(),
                    );
                    state.team.clear_conflict(local_account.info.id);
                }
            }
            (None, _) => {
                // A link without a local account means the user deleted it;
                // do not resurrect deleted accounts from the team snapshot.
                if let Some(deleted) = local_id {
                    state.team.clear_conflict(deleted);
                    state.team.unforce_local(deleted);
                }
                if local_id.is_some() || !account.has_secret {
                    continue;
                }
                let bundle = match decrypt_remote(&key, config, account) {
                    Ok(bundle) => bundle,
                    Err(error) => {
                        notices.push(error);
                        continue;
                    }
                };
                let mut input = bundle.to_input();
                input.number = next_number(&local, &creates);
                match input.into_account(None) {
                    Ok(created) => {
                        let fingerprint = SecretBundle::from_account(&created)
                            .fingerprint()
                            .unwrap_or_default();
                        creates.push(PendingCreate {
                            remote_id: account.remote_id.clone(),
                            identity_key,
                            account: created,
                            revision: account.revision,
                            key_version: account.key_version.unwrap_or(key.version),
                            fingerprint,
                        });
                    }
                    Err(error) => notices.push(error),
                }
            }
        }
    }
    if updates.is_empty() && creates.is_empty() {
        let notice = if notices.is_empty() {
            None
        } else {
            Some(notices.join(" "))
        };
        return (false, notice);
    }
    let mut inner = match state.guard() {
        Ok(inner) => inner,
        Err(_) => return (false, notices.first().cloned()),
    };
    inner.expire();
    if inner.generation != generation {
        return (false, None);
    }
    let Some(vault) = inner.current.as_mut() else {
        return (false, None);
    };
    let mut book = vault.book.clone();
    let mut applied_updates = Vec::new();
    for update in updates {
        let Some(current) = book
            .accounts
            .iter()
            .find(|row| row.info.id == update.local_id)
        else {
            notices.push("本地账号已被删除，跳过团队凭据更新。".to_string());
            continue;
        };
        let current_fingerprint = SecretBundle::from_account(current)
            .fingerprint()
            .unwrap_or_default();
        if current_fingerprint != update.expected_fingerprint {
            notices.push("本地账号在导入前被修改，未自动覆盖。".to_string());
            continue;
        }
        if let Some(row) = book
            .accounts
            .iter_mut()
            .find(|row| row.info.id == update.local_id)
        {
            *row = update.account.clone();
        }
        applied_updates.push(update);
    }
    let mut applied_creates = Vec::new();
    for create in creates {
        let mut create = create;
        create.account.info.number = next_number(&book.accounts, &[]);
        book.accounts.push(create.account.clone());
        applied_creates.push(create);
    }
    if applied_updates.is_empty() && applied_creates.is_empty() {
        let notice = if notices.is_empty() {
            None
        } else {
            Some(notices.join(" "))
        };
        return (false, notice);
    }
    if let Err(error) = vault.commit(&state.path, book) {
        return (false, Some(error));
    }
    vault.activity();
    for update in applied_updates {
        state.team.record_link(
            update.local_id,
            update.remote_id,
            update.revision,
            update.key_version,
            update.identity_key,
            update.fingerprint,
        );
    }
    for create in applied_creates {
        state.team.record_link(
            create.account.info.id,
            create.remote_id,
            create.revision,
            create.key_version,
            create.identity_key,
            create.fingerprint,
        );
    }
    let notice = if notices.is_empty() {
        None
    } else {
        Some(notices.join(" "))
    };
    (true, notice)
}

fn decrypt_remote(
    key: &TeamKey,
    config: &TeamConfig,
    account: &AccountView,
) -> Result<SecretBundle, String> {
    let envelope = account
        .secret
        .as_ref()
        .ok_or_else(|| "团队账号缺少加密凭据。".to_string())?;
    let version = account
        .key_version
        .ok_or_else(|| "团队账号缺少密钥版本。".to_string())?;
    key.decrypt(
        &config.team_id,
        &account.remote_id,
        account.revision,
        version,
        envelope,
    )
}

fn next_number(accounts: &[model::Account], pending: &[PendingCreate]) -> String {
    let mut used: HashSet<String> = accounts
        .iter()
        .map(|account| account.info.number.to_ascii_lowercase())
        .collect();
    used.extend(
        pending
            .iter()
            .map(|create| create.account.info.number.to_ascii_lowercase()),
    );
    let max = accounts
        .iter()
        .map(|account| &account.info.number)
        .chain(pending.iter().map(|create| &create.account.info.number))
        .filter_map(|number| number.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    let mut next = max.saturating_add(1).max(1);
    for _ in 0..10_000 {
        let candidate = format!("{next:03}");
        if !used.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
        next = next.saturating_add(1);
    }
    format!("T{}", model::now())
}

async fn read_account(response: reqwest::Response) -> Result<AccountView, String> {
    let body = response
        .text()
        .await
        .map_err(|_| "无法读取团队账号响应。".to_string())?;
    serde_json::from_str(&body).map_err(|_| "团队账号响应格式无法识别。".to_string())
}

fn body<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|_| "无法编码团队同步请求。".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::{Account, AccountInput, Availability, Book, Plan, Rebind, TwoFactor},
        vault::Vault,
    };
    use data_encoding::BASE64;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use zeroize::Zeroizing;

    const TEAM: &str = "00000000-0000-4000-8000-0000000000aa";
    const KEY_BYTES: [u8; 32] = [7u8; 32];

    fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn mock_server(
        responses: Vec<(&'static str, u16, String)>,
    ) -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for (prefix, status, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    let Ok(count) = stream.read(&mut chunk) else {
                        return;
                    };
                    if count == 0 {
                        return;
                    }
                    raw.extend_from_slice(&chunk[..count]);
                    if let Some(index) = find(&raw, b"\r\n\r\n") {
                        break index + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&raw[..header_end]).to_string();
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while raw.len() < header_end + content_length {
                    let Ok(count) = stream.read(&mut chunk) else {
                        return;
                    };
                    if count == 0 {
                        break;
                    }
                    raw.extend_from_slice(&chunk[..count]);
                }
                let request = String::from_utf8_lossy(&raw).to_string();
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("")
                    .to_owned();
                seen.lock().unwrap().push(request);
                if !path.starts_with(prefix) {
                    let fallback = format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(fallback.as_bytes());
                    continue;
                }
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (addr, requests)
    }

    fn config(addr: std::net::SocketAddr) -> TeamConfig {
        TeamConfig {
            enabled: true,
            server_url: format!("http://{addr}"),
            team_id: TEAM.into(),
            device_label: "qa".into(),
            share_all: true,
            auto_import: false,
            excluded: Vec::new(),
        }
    }

    fn sample_account(number: &str, email: &str, password: &str) -> Account {
        AccountInput {
            id: None,
            number: number.into(),
            email: email.into(),
            previous_email: String::new(),
            plan: Plan::Plus,
            availability: Availability::Available,
            rebind: Rebind::Unchanged,
            rebind_date: String::new(),
            subscription_purchase_date: String::new(),
            subscription_purchase_time: String::new(),
            two_factor: TwoFactor::Authenticator,
            notes: "团队备注".into(),
            tags: vec!["team".into()],
            verified_at: None,
            password: Some(Zeroizing::new(password.into())),
            totp: Some(Zeroizing::new("GEZDGNBVGY3TQOJQ".into())),
        }
        .into_account(None)
        .unwrap()
    }

    fn test_state(dir: &std::path::Path, accounts: Vec<Account>) -> crate::AppState {
        let state = crate::AppState::new(dir).unwrap();
        let mut vault = Vault::new("test-password-123").unwrap();
        let book = Book {
            accounts,
            ..Book::default()
        };
        vault.commit(&state.path, book).unwrap();
        {
            let mut inner = state.guard().unwrap();
            inner.current = Some(vault);
        }
        state
    }

    fn enable_team(state: &crate::AppState, auto_import: bool) -> TeamKey {
        let encoded = BASE64.encode(&KEY_BYTES);
        let key = TeamKey::parse(&encoded, 1).unwrap();
        if let Ok(mut secrets) = state.team.secrets.lock() {
            *secrets = Some(crate::team::secrets::TeamSecrets {
                token: Zeroizing::new("acb_test".into()),
                team_key: Zeroizing::new(encoded),
                key_version: 1,
            });
        }
        if let Ok(mut config) = state.team.config.lock() {
            *config = TeamConfig {
                enabled: true,
                server_url: "http://127.0.0.1:1".into(),
                team_id: TEAM.into(),
                device_label: "qa".into(),
                share_all: true,
                auto_import,
                excluded: Vec::new(),
            };
        }
        key
    }

    fn remote_account(
        key: &TeamKey,
        source: &Account,
        password: &str,
        revision: u64,
    ) -> AccountView {
        let identity = key.identity_key(source);
        let remote_id = crate::team::secrets::remote_id_for_identity(TEAM, &identity);
        let mut bundle = SecretBundle::from_account(source);
        bundle.password = Zeroizing::new(password.into());
        let envelope = key.encrypt(TEAM, &remote_id, revision, &bundle).unwrap();
        AccountView {
            remote_id,
            label: "a***@example.com".into(),
            plan: "plus".into(),
            owner: "Alice".into(),
            can_delete: false,
            created_at: 1,
            updated_at: 1,
            revision,
            key_version: Some(1),
            identity_key: Some(identity),
            has_secret: true,
            secret: Some(envelope),
            latest: None,
        }
    }

    fn account_json(account: &AccountView) -> String {
        serde_json::json!({
            "remoteId": account.remote_id,
            "label": account.label,
            "plan": account.plan,
            "owner": account.owner,
            "createdAt": account.created_at,
            "updatedAt": account.updated_at,
            "revision": account.revision,
            "keyVersion": account.key_version,
            "identityKey": account.identity_key,
            "hasSecret": account.has_secret,
            "latest": null
        })
        .to_string()
    }

    #[tokio::test]
    async fn poll_caches_accounts_and_events() {
        let remote_id = "00000000-0000-4000-8000-0000000000bb";
        let event = serde_json::json!({
            "id": 1,
            "kind": "account.created",
            "accountId": remote_id,
            "payload": { "remoteId": remote_id, "label": "a***@example.com", "plan": "plus" },
            "createdAt": 1
        });
        let account = serde_json::json!({
            "remoteId": remote_id,
            "label": "a***@example.com",
            "plan": "plus",
            "owner": "Alice",
            "createdAt": 1,
            "updatedAt": 1,
            "latest": null
        });
        let team = serde_json::json!({
            "teamId": TEAM,
            "teamName": "QA",
            "userId": "00000000-0000-4000-8000-0000000000cc",
            "userName": "Alice",
            "protocolVersion": 2
        });
        let (addr, requests) = mock_server(vec![
            (
                "/v1/events",
                200,
                serde_json::to_string(&vec![event]).unwrap(),
            ),
            ("/v1/team", 200, serde_json::to_string(&team).unwrap()),
            (
                "/v1/accounts",
                200,
                serde_json::to_string(&vec![account]).unwrap(),
            ),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let state = crate::AppState::new(dir.path()).unwrap();
        let changed = poll(&state, &config(addr), "acb_test", 0).await.unwrap();
        assert!(changed);
        let accounts = state.team.accounts_snapshot();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].remote_id, remote_id);
        assert_eq!(state.team.last_event_id(), 1);
        let view = state.team.view();
        assert!(view.connected);
        assert_eq!(view.team_name.as_deref(), Some("QA"));
        assert_eq!(view.user_name.as_deref(), Some("Alice"));
        assert_eq!(view.accounts.len(), 1);
        let requests = requests.lock().unwrap();
        assert!(requests
            .iter()
            .any(|request| request.contains("/v1/events?since=0")));
        assert!(requests
            .iter()
            .all(|request| request.to_ascii_lowercase().contains("bearer acb_test")));
    }

    #[tokio::test]
    async fn upload_sends_only_an_encrypted_secret_and_records_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let key = enable_team(&state, true);
        let source = sample_account("001", "alice@example.com", "secret-password");
        let identity = key.identity_key(&source);
        let remote_id = crate::team::secrets::remote_id_for_identity(TEAM, &identity);
        let mut bundle = SecretBundle::from_account(&source);
        bundle.password = Zeroizing::new("secret-password".into());
        let fingerprint = bundle.fingerprint().unwrap();
        let envelope = key.encrypt(TEAM, &remote_id, 1, &bundle).unwrap();
        let remote = AccountView {
            remote_id: remote_id.clone(),
            label: "a***@example.com".into(),
            plan: "plus".into(),
            owner: "Alice".into(),
            can_delete: false,
            created_at: 1,
            updated_at: 1,
            revision: 1,
            key_version: Some(1),
            identity_key: Some(identity.clone()),
            has_secret: true,
            secret: None,
            latest: None,
        };
        let (addr, requests) = mock_server(vec![
            ("/v1/accounts", 201, account_json(&remote)),
            ("/v1/observations", 200, "{\"accepted\":1}".into()),
        ]);
        let share = super::super::Share {
            local_id: source.info.id,
            remote_id: remote_id.clone(),
            label: "a***@example.com".into(),
            plan: "plus".into(),
            identity_key: Some(identity),
            secret: Some(super::super::ShareSecret {
                envelope,
                base_revision: None,
                key_version: 1,
                fingerprint: fingerprint.clone(),
            }),
            observation: super::super::protocol::ObservationUpload {
                account_id: remote_id.clone(),
                observed_at: 100,
                plan: "plus".into(),
                availability: "available".into(),
                state: "connected".into(),
                quota: None,
                online_verified_at: None,
            },
        };
        upload(&state, &config(addr), "acb_test", vec![share])
            .await
            .unwrap();
        let requests = requests.lock().unwrap();
        let create = requests
            .iter()
            .find(|request| request.starts_with("POST /v1/accounts "))
            .unwrap();
        assert!(create.contains("\"secret\""));
        assert!(create.contains("\"ciphertext\""));
        assert!(!create.contains("secret-password"));
        assert!(!create.contains("GEZDGNBVGY3TQOJQ"));
        assert!(!create.contains("团队备注"));
        assert!(!create.contains("alice@example.com"));
        drop(requests);
        let link = state.team.links();
        let saved = link.get(&source.info.id.to_string()).unwrap();
        assert_eq!(saved.remote_id, remote_id);
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.fingerprint, fingerprint);
        assert_eq!(state.team.accounts_snapshot().len(), 1);
    }

    #[test]
    fn auto_import_creates_a_linked_account_from_the_encrypted_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let key = enable_team(&state, true);
        let source = sample_account("001", "alice@example.com", "secret-password");
        let remote = remote_account(&key, &source, "secret-password", 1);
        let (changed, notice) = auto_import(&state, &state.team.config(), &[remote.clone()], 0);
        assert!(changed);
        assert!(notice.is_none());
        let book = {
            let inner = state.guard().unwrap();
            inner.current.as_ref().unwrap().book.clone()
        };
        assert_eq!(book.accounts.len(), 1);
        let imported = &book.accounts[0];
        assert_eq!(imported.info.email, "alice@example.com");
        assert_eq!(imported.password.as_str(), "secret-password");
        assert_eq!(imported.totp.as_str(), "GEZDGNBVGY3TQOJQ");
        assert_eq!(imported.info.notes, "团队备注");
        assert!(imported.link.is_none());
        let link = state.team.links();
        let saved = link.get(&imported.info.id.to_string()).unwrap();
        assert_eq!(saved.remote_id, remote.remote_id);
        assert_eq!(saved.revision, 1);
        assert!(!saved.fingerprint.is_empty());
        let mut metadata = remote.clone();
        metadata.secret = None;
        state.team.cache_account(metadata);
        let shares = state.team.shares(&book.accounts);
        assert_eq!(shares.len(), 1);
        assert!(shares[0].secret.is_none());
    }

    #[test]
    fn shares_reencrypt_when_the_server_key_version_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let key = enable_team(&state, true);
        let source = sample_account("001", "alice@example.com", "secret-password");
        let identity = key.identity_key(&source);
        let remote_id = crate::team::secrets::remote_id_for_identity(TEAM, &identity);
        state.team.cache_account(AccountView {
            remote_id: remote_id.clone(),
            label: "a***@example.com".into(),
            plan: "plus".into(),
            owner: "Alice".into(),
            can_delete: false,
            created_at: 1,
            updated_at: 1,
            revision: 3,
            key_version: Some(0),
            identity_key: Some(identity),
            has_secret: true,
            secret: None,
            latest: None,
        });
        let shares = state.team.shares(std::slice::from_ref(&source));
        assert_eq!(shares.len(), 1);
        let secret = shares[0].secret.as_ref().unwrap();
        assert_eq!(secret.base_revision, Some(3));
        assert_eq!(secret.key_version, 1);
        key.decrypt(TEAM, &remote_id, 4, 1, &secret.envelope)
            .unwrap();
    }

    #[test]
    fn auto_import_links_an_already_uploaded_remote_secret_without_conflict() {
        let local = sample_account("001", "alice@example.com", "same-password");
        let local_id = local.info.id;
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![local.clone()]);
        let key = enable_team(&state, true);
        let identity = key.identity_key(&local);
        let remote_id = crate::team::secrets::remote_id_for_identity(TEAM, &identity);
        let fingerprint = SecretBundle::from_account(&local).fingerprint().unwrap();
        state
            .team
            .record_link(local_id, remote_id.clone(), 1, 1, identity, fingerprint);
        let remote = remote_account(&key, &local, "same-password", 2);
        let (changed, notice) = auto_import(&state, &state.team.config(), &[remote], 0);
        assert!(!changed);
        assert!(notice.is_none());
        let link = state.team.links();
        assert_eq!(link.get(&local_id.to_string()).unwrap().revision, 2);
    }

    #[test]
    fn shares_do_not_fight_a_newer_server_key_version() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let key = enable_team(&state, true);
        let source = sample_account("001", "alice@example.com", "secret-password");
        let identity = key.identity_key(&source);
        let remote_id = crate::team::secrets::remote_id_for_identity(TEAM, &identity);
        state.team.cache_account(AccountView {
            remote_id,
            label: "a***@example.com".into(),
            plan: "plus".into(),
            owner: "Alice".into(),
            can_delete: false,
            created_at: 1,
            updated_at: 1,
            revision: 3,
            key_version: Some(2),
            identity_key: Some(identity),
            has_secret: true,
            secret: None,
            latest: None,
        });
        let shares = state.team.shares(std::slice::from_ref(&source));
        assert_eq!(shares.len(), 1);
        assert!(shares[0].secret.is_none());
    }

    #[test]
    fn deleted_remote_ids_are_not_shared_or_imported_again() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let key = enable_team(&state, true);
        let source = sample_account("001", "alice@example.com", "secret-password");
        let identity = key.identity_key(&source);
        let remote_id = crate::team::secrets::remote_id_for_identity(TEAM, &identity);
        state.team.mark_deleted(&remote_id);
        let shares = state.team.shares(std::slice::from_ref(&source));
        assert!(shares.is_empty());
        let remote = remote_account(&key, &source, "secret-password", 1);
        let (changed, _) = auto_import(&state, &state.team.config(), &[remote], 0);
        assert!(!changed);
    }

    #[test]
    fn auto_import_does_not_resurrect_a_deleted_local_account() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let key = enable_team(&state, true);
        let source = sample_account("001", "alice@example.com", "secret-password");
        let remote = remote_account(&key, &source, "secret-password", 1);
        let deleted_local = uuid::Uuid::new_v4();
        state.team.record_link(
            deleted_local,
            remote.remote_id.clone(),
            1,
            1,
            key.identity_key(&source),
            "deleted".into(),
        );
        let (changed, _) = auto_import(&state, &state.team.config(), &[remote], 0);
        assert!(!changed);
        let book = {
            let inner = state.guard().unwrap();
            inner.current.as_ref().unwrap().book.clone()
        };
        assert!(book.accounts.is_empty());
    }

    #[test]
    fn auto_import_does_not_overwrite_a_different_local_account() {
        let local = sample_account("001", "alice@example.com", "local-password");
        let local_id = local.info.id;
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![local]);
        let key = enable_team(&state, true);
        let source = sample_account("009", "alice@example.com", "remote-password");
        let remote = remote_account(&key, &source, "remote-password", 1);
        let (changed, notice) = auto_import(&state, &state.team.config(), &[remote.clone()], 0);
        assert!(!changed);
        assert!(notice.is_some_and(|notice| notice.contains("不一致")));
        let view = state.team.view();
        assert_eq!(view.conflicts.len(), 1);
        assert_eq!(view.conflicts[0].local_id, local_id);
        assert_eq!(view.conflicts[0].reason, "different_credentials");
        let conflict = state.team.conflict_remote(local_id).unwrap();
        assert!(conflict.secret.is_some());
        let book = {
            let inner = state.guard().unwrap();
            inner.current.as_ref().unwrap().book.clone()
        };
        assert_eq!(book.accounts.len(), 1);
        assert_eq!(book.accounts[0].info.id, local_id);
        assert_eq!(book.accounts[0].password.as_str(), "local-password");
        let mut metadata = remote;
        metadata.secret = None;
        state.team.cache_account(metadata);
        let shares = state.team.shares(&book.accounts);
        assert_eq!(shares.len(), 1);
        assert!(shares[0].secret.is_none());
        state.team.force_local(local_id);
        let shares = state.team.shares(&book.accounts);
        assert_eq!(shares.len(), 1);
        let secret = shares[0].secret.as_ref().unwrap();
        assert_eq!(secret.base_revision, Some(1));
        assert_eq!(
            state.team.view().conflicts[0].resolution.as_deref(),
            Some("local")
        );
    }
}
