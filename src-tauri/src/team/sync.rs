use super::{
    crypto::{SecretBundle, TeamKey},
    http_client, normalize_server_url,
    protocol::{
        AccountView, CreateAccountRequest, EventView, ObservationBatch, TeamInfo,
        UpdateAccountRequest,
    },
    stream::{Hint, Subscription},
    TeamConfig,
};
use crate::{model, vault::Vault, AppState, Inner};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    sync::{atomic::Ordering, MutexGuard},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(super) struct Session {
    pub(super) config: TeamConfig,
    pub(super) token: Zeroizing<String>,
    generation: u64,
    epoch: u64,
}

impl Session {
    pub(super) fn start(state: &AppState) -> Result<Self, String> {
        let mut inner = state.guard()?;
        inner.expire();
        let generation = inner.generation;
        state.team.load(inner.vault()?, generation);
        state.team.check_storage()?;
        let config = state.team.config();
        if !config.enabled {
            return Err("团队同步未启用。".into());
        }
        if config.server_url.is_empty()
            || config.team_id.is_empty()
            || normalize_server_url(&config.server_url)? != config.server_url
        {
            return Err("团队服务器地址或团队 ID 无效，请重新保存设置。".into());
        }
        let token = state.team.token().ok_or("未配置团队访问令牌。")?;
        Ok(Self {
            config,
            token,
            generation,
            epoch: *state.team.epoch.borrow(),
        })
    }

    // Hold the vault lock only for local checks and commits, never across HTTP.
    pub(super) fn guard<'a>(&self, state: &'a AppState) -> Result<MutexGuard<'a, Inner>, String> {
        let mut inner = state.guard()?;
        inner.expire();
        if inner.current.is_none() || inner.generation != self.generation {
            return Err(crate::LOCKED.into());
        }
        state.team.check_storage()?;
        if self.epoch != *state.team.epoch.borrow() {
            return Err("团队设置或账号已变更，本次同步已停止。".into());
        }
        Ok(inner)
    }

    pub(super) fn check(&self, state: &AppState) -> Result<(), String> {
        self.guard(state).map(drop)
    }

    pub(super) async fn verify(&self) -> Result<TeamInfo, String> {
        super::TeamSync::test_connection(super::TeamTestInput {
            server_url: self.config.server_url.clone(),
            team_id: self.config.team_id.clone(),
            token: self.token.clone(),
        })
        .await
    }
}

const RECONCILE: Duration = Duration::from_secs(60);
const FALLBACK_POLL: Duration = Duration::from_secs(5);
const FALLBACK_UPLOAD: Duration = Duration::from_secs(20);
const EDIT_DELAY: Duration = Duration::from_millis(1100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cycle {
    Usage,
    Pull,
    Snapshot,
    Upload,
}

struct Schedule {
    last_pull: Instant,
    last_upload: Instant,
    dirty_at: Option<Instant>,
    retry_at: Instant,
    failures: u32,
    pending: Option<Hint>,
}

impl Schedule {
    fn new(now: Instant) -> Self {
        Self {
            last_pull: now,
            last_upload: now,
            dirty_at: None,
            retry_at: now,
            failures: 0,
            pending: None,
        }
    }

    fn due(
        &mut self,
        now: Instant,
        streaming: bool,
        requested: bool,
        dirty: bool,
    ) -> Option<Cycle> {
        if dirty {
            // Bound the delay even if a long import keeps changing the vault.
            self.dirty_at.get_or_insert(now);
        }
        if !requested && now < self.retry_at {
            return None;
        }
        if requested
            || self.failures > 0
            || self
                .dirty_at
                .is_some_and(|t| now.duration_since(t) >= EDIT_DELAY)
            || now.duration_since(self.last_upload)
                >= if streaming {
                    RECONCILE
                } else {
                    FALLBACK_UPLOAD
                }
        {
            self.dirty_at = None;
            self.pending = None;
            self.last_upload = now;
            self.last_pull = now;
            return Some(Cycle::Upload);
        }
        let elapsed = now.duration_since(self.last_pull);
        if !streaming && elapsed >= FALLBACK_POLL {
            self.pending = self.pending.max(Some(Hint::Events));
        }
        let hint = self.pending?;
        // Bound HTTP traffic during event bursts, including our own writes.
        let gap = if hint == Hint::Usage {
            Duration::from_millis(650)
        } else {
            Duration::from_secs(2)
        };
        if elapsed < gap {
            return None;
        }
        self.pending = None;
        self.last_pull = now;
        Some(match hint {
            Hint::Usage => Cycle::Usage,
            Hint::Events => Cycle::Pull,
            Hint::Snapshot => Cycle::Snapshot,
        })
    }
}

pub async fn run(app: AppHandle) {
    let state = app.state::<AppState>();
    let mut epoch = state.team.epoch.subscribe();
    let mut schedule = Schedule::new(Instant::now());
    let mut stream: Option<Subscription> = None;
    let mut reconnect = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let now = Instant::now();
        let reset = epoch.has_changed().unwrap_or(false);
        if reset {
            epoch.borrow_and_update();
            stream = None;
            reconnect = now;
            schedule = Schedule::new(now);
        }
        // Only requests queued before this cycle can be completed by it.
        let mut manual = state
            .team
            .manual_sync
            .lock()
            .map(|mut pending| std::mem::take(&mut *pending))
            .unwrap_or_default();
        manual.retain(|sender| !sender.is_closed());
        let requested = state.team.take_request() || !manual.is_empty();
        let dirty = state.team.dirty.swap(false, Ordering::AcqRel);
        if reset && !requested && !state.team.config().enabled {
            continue;
        }
        if stream.as_ref().is_some_and(Subscription::finished) {
            stream = None;
            reconnect = now + Duration::from_secs(10);
            schedule.pending = Some(Hint::Snapshot);
        }
        let (streaming, hint) = stream.as_ref().map(Subscription::take).unwrap_or_default();
        schedule.pending = schedule.pending.max(hint);
        let Some(cycle) = schedule.due(now, streaming, requested || reset, dirty) else {
            continue;
        };
        let session = match Session::start(&state) {
            Ok(session) => session,
            Err(error) => {
                for sender in manual {
                    let _ = sender.send(Err(error.clone()));
                }
                stream = None;
                if let Ok(inner) = state.guard() {
                    if inner.current.is_none() || !state.team.config().enabled {
                        continue;
                    }
                    // Preserve the specific disk error until the next unlock.
                    if state.team.check_storage().is_ok() {
                        state.team.set_error(error);
                    }
                }
                let _ = app.emit("team-changed", ());
                continue;
            }
        };
        let result = sync_once(&state, &session, cycle).await;
        let completion = result.as_ref().map(|_| ()).map_err(Clone::clone);
        {
            let _guard = match session.guard(&state) {
                Ok(guard) => guard,
                Err(error) => {
                    for sender in manual {
                        let _ = sender.send(Err(error.clone()));
                    }
                    let _ = app.emit("team-changed", ());
                    continue;
                }
            };
            let retry_at = match result {
                Err(error) => {
                    stream = None;
                    state.team.set_error(error);
                    schedule.failures = schedule.failures.saturating_add(1);
                    let delay = (5u64 << (schedule.failures - 1).min(4)).min(60);
                    schedule.retry_at = Instant::now() + Duration::from_secs(delay);
                    Some(model::now() + delay)
                }
                Ok(supported) => {
                    schedule.failures = 0;
                    schedule.retry_at = Instant::now();
                    if !supported {
                        stream = None;
                    } else if stream.is_none() && (requested || now >= reconnect) {
                        stream = Subscription::start(
                            &session.config.server_url,
                            session.token.as_str(),
                            state.team.last_event_id(),
                            state.team.epoch.subscribe(),
                        );
                    }
                    None
                }
            };
            if let Ok(mut status) = state.team.status.lock() {
                status.streaming = streaming && stream.is_some();
                status.retry_at = retry_at;
                status.sync_ms = Some(now.elapsed().as_millis() as u64);
            }
        }
        for sender in manual {
            let _ = sender.send(completion.clone());
        }
        let _ = app.emit("team-changed", ());
    }
}

async fn sync_once(state: &AppState, session: &Session, cycle: Cycle) -> Result<bool, String> {
    let _snapshot = state.team.snapshot_lock.lock().await;
    // Verify the destination and reconcile remote revisions before preparing writes.
    session.check(state)?;
    let info = match session.verify().await {
        Err(e) if e.contains("401") => {
            let mut guard = session.guard(state)?;
            state.team.detach(guard.vault()?)?;
            state.team.set_error("设备授权已失效，已清除本机团队访问。");
            return Err(e);
        }
        other => other?,
    };
    let supported = info.capabilities.iter().any(|c| c == "teamStreamV1");
    state.team.metrics.syncs.fetch_add(1, Ordering::Relaxed);
    let role = info.role.clone();
    let modern = info.workspace.is_object();
    let unchanged = modern
        && state.team.status.lock().is_ok_and(|s| {
            s.connected
                && s.workspace["device"] == info.workspace["device"]
                && s.workspace["directory"] == info.workspace["directory"]
                && s.workspace["members"].as_array().map(|m| {
                    m.iter()
                        .map(|v| (&v["id"], &v["name"], &v["role"]))
                        .collect::<Vec<_>>()
                }) == info.workspace["members"].as_array().map(|m| {
                    m.iter()
                        .map(|v| (&v["id"], &v["name"], &v["role"]))
                        .collect::<Vec<_>>()
                })
                && s.workspace["cursor"] == info.workspace["cursor"]
        });
    let workspace = info.workspace.clone();
    let current = unchanged
        && state.team.last_event_id() >= workspace["cursor"].as_i64().unwrap_or(i64::MAX)
        && state.team.accounts.lock().is_ok_and(|rows| {
            workspace["directory"].as_object().is_some_and(|d| {
                rows.len() == d.len() && rows.iter().all(|a| d.contains_key(&a.remote_id))
            })
        });
    if current || (cycle == Cycle::Usage && supported && !modern) {
        let _guard = session.guard(state)?;
        state.team.set_team_info(&info);
        if current {
            // Repeated observations refresh the timestamp without a new event.
            if let Ok(mut rows) = state.team.accounts.lock() {
                for row in rows.iter_mut() {
                    let Some(v) = workspace["verified"][&row.remote_id].as_i64() else {
                        continue;
                    };
                    if let Some(latest) = row.latest.as_mut().filter(|o| {
                        o.quota.is_some()
                            && o.state == "connected"
                            && Some(v) > o.online_verified_at
                    }) {
                        latest.online_verified_at = Some(v);
                        latest.observed_at = latest.observed_at.max(v);
                    }
                }
            }
        }
        state.team.mark_connected();
        if cycle != Cycle::Upload {
            return Ok(supported);
        }
    } else {
        poll(
            state,
            session,
            info,
            modern || matches!(cycle, Cycle::Upload | Cycle::Snapshot),
        )
        .await?;
    }
    if cycle == Cycle::Upload && role != "viewer" {
        let shares = {
            let mut inner = session.guard(state)?;
            let mut shares = state.team.shares(&inner.vault()?.book.accounts);
            if modern {
                state.team.review_shares(
                    &mut shares,
                    &inner.vault()?.book.accounts,
                    &workspace,
                    &role,
                );
            } else {
                let known = state.team.accounts_snapshot();
                // Older servers have no account-level ACL or directory preview.
                shares.retain_mut(|s| {
                    let Some(row) = known.iter().find(|r| r.remote_id == s.remote_id) else {
                        return false;
                    };
                    s.secret = None;
                    s.identity_key = None;
                    s.label.clone_from(&row.label);
                    s.plan.clone_from(&row.plan);
                    s.observation = None;
                    true
                });
            }
            if role == "operator" {
                let known = state.team.accounts_snapshot();
                shares.retain_mut(|share| {
                    let Some(row) = known.iter().find(|a| a.remote_id == share.remote_id) else {
                        return false;
                    };
                    share.label.clone_from(&row.label);
                    share.plan.clone_from(&row.plan);
                    share.secret = None;
                    share.identity_key = None;
                    true
                });
            }
            shares
        };
        upload(state, session, shares).await?;
    }
    Ok(supported)
}

pub(super) async fn send_observations(
    state: &AppState,
    session: &Session,
    observations: &[super::ObservationUpload],
) -> Result<(), String> {
    if observations.is_empty() {
        return Ok(());
    }
    let client = http_client()?;
    let base = session.config.server_url.trim_end_matches('/');
    let token = session.token.as_str();
    // The server accepts at most 500 observations and 256 KiB per request.
    for chunk in observations.chunks(100) {
        state
            .team
            .metrics
            .reports
            .fetch_add(chunk.len() as u64, Ordering::Relaxed);
        session.check(state)?;
        let batch = ObservationBatch {
            observations: chunk.to_vec(),
        };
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
        let _guard = session.guard(state)?;
        let mut sent = state
            .team
            .sent_observations
            .lock()
            .map_err(|_| "无法保存上报记录。")?;
        for row in chunk {
            sent.insert(row.account_id.clone(), body(row)?);
        }
    }
    Ok(())
}

async fn upload(
    state: &AppState,
    session: &Session,
    shares: Vec<super::Share>,
) -> Result<(), String> {
    let config = &session.config;
    let token = session.token.as_str();
    session.check(state)?;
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
        session.check(state)?;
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
                let _guard = session.guard(state)?;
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
                let _guard = session.guard(state)?;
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
                    let _guard = session.guard(state)?;
                    if share.secret.is_some() {
                        state.team.unforce_local(share.local_id);
                    }
                    notices.push("账号凭据已被其他成员更新，本地版本未覆盖团队版本。".to_string());
                } else if status == reqwest::StatusCode::NOT_FOUND {
                    let _guard = session.guard(state)?;
                    state.team.unforce_local(share.local_id);
                    notices.push("共享账号已被删除，等待下一次同步。".to_string());
                    ready = false;
                } else if !status.is_success() {
                    return Err(format!("更新共享账号失败: HTTP {status}"));
                } else {
                    let view = read_account(response).await?;
                    let _guard = session.guard(state)?;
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
            } else if !account.has_secret && !links.contains_key(&share.local_id.to_string()) {
                // A metadata-only account may already match without needing a PATCH.
                let _guard = session.guard(state)?;
                state.team.record_link(
                    share.local_id,
                    account.remote_id.clone(),
                    account.revision,
                    0,
                    account.identity_key.clone().unwrap_or_default(),
                    String::new(),
                );
            }
        }
        if let Some(observation) = share.observation.filter(|_| ready) {
            let bytes = body(&observation)?;
            let sent = state
                .team
                .sent_observations
                .lock()
                .map_err(|_| "无法读取上报记录。")?;
            if sent.get(&observation.account_id) != Some(&bytes) {
                observations.push(observation);
            }
        }
    }
    send_observations(state, session, &observations).await?;
    if !notices.is_empty() {
        let _guard = session.guard(state)?;
        notices.sort();
        notices.dedup();
        state.team.set_notice(notices.join(" "));
    }
    Ok(())
}

async fn poll(
    state: &AppState,
    session: &Session,
    info: TeamInfo,
    refresh_accounts: bool,
) -> Result<(), String> {
    let config = &session.config;
    let token = session.token.as_str();
    session.check(state)?;
    let client = http_client()?;
    let base = config.server_url.trim_end_matches('/');
    let mut since = state.team.last_event_id();
    let expired = since < info.event_floor;
    let mut events = Vec::new();
    // Limit work per cycle, resuming at the last committed id if a busy team has more.
    for _ in 0..10 {
        session.check(state)?;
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
        let page: Vec<EventView> =
            serde_json::from_str(&events_body).map_err(|_| "团队事件格式无法识别。".to_string())?;

        let more = page.len() >= 200;
        for event in page {
            if event.id > since {
                since = event.id;
                events.push(event);
            }
        }
        if !more {
            break;
        }
    }
    // More than ten full pages: resume promptly, but advance only after the
    // snapshot and durable cursor have both been accepted.
    let more_pages = events.len() >= 2000;
    let batch = info.capabilities.iter().any(|v| v == "secretBatchV1");
    let receive = {
        let _guard = session.guard(state)?;
        let need_accounts = refresh_accounts
            || expired
            || !events.is_empty()
            || state.team.accounts_snapshot().is_empty();
        if !need_accounts {
            state.team.set_team_info(&info);
            state.team.mark_connected();
            return Ok(());
        }
        !info.workspace.is_object()
            && config.auto_import
            && !matches!(info.role.as_str(), "viewer" | "operator")
            && state.team.team_key().is_some()
    };
    let accounts_url = if receive && !batch {
        format!("{base}/v1/accounts?include=secret")
    } else {
        format!("{base}/v1/accounts")
    };
    state.team.metrics.snapshots.fetch_add(1, Ordering::Relaxed);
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
    let mut accounts: Vec<AccountView> =
        serde_json::from_str(&accounts_body).map_err(|_| "共享账号格式无法识别。".to_string())?;
    if receive && batch {
        // Reuse a still-pending encrypted conflict until its server revision changes.
        {
            let _guard = session.guard(state)?;
            let conflicts = state
                .team
                .conflicts
                .lock()
                .map_err(|_| "无法读取团队冲突。")?;
            for conflict in conflicts.values() {
                let cached = &conflict.remote;
                if let Some(row) = accounts.iter_mut().find(|row| {
                    row.remote_id == cached.remote_id
                        && row.revision == cached.revision
                        && row.identity_key == cached.identity_key
                        && row.key_version == cached.key_version
                }) {
                    row.secret.clone_from(&cached.secret);
                }
            }
        }
        let ids: Vec<_> = {
            let guard = session.guard(state)?;
            let links = state.team.links();
            let synced: HashMap<_, _> = links
                .values()
                .filter(|link| !link.restore_pending)
                .map(|l| (l.remote_id.as_str(), l.revision))
                .collect();
            let deleted = state.team.deleted_remotes();
            let mut skip = HashSet::new();
            if let Some(vault) = &guard.current {
                for (id, link) in &links {
                    if !vault.book.accounts.iter().any(|a| {
                        a.info.id.to_string() == *id && !config.excluded.contains(&a.info.id)
                    }) {
                        skip.insert(link.remote_id.clone());
                    }
                }
                if let Some(key) = state.team.team_key() {
                    let private: HashSet<_> = vault
                        .book
                        .accounts
                        .iter()
                        .filter(|a| config.excluded.contains(&a.info.id))
                        .flat_map(|a| key.identity_candidates(a))
                        .collect();
                    for a in &accounts {
                        if a.identity_key
                            .as_ref()
                            .is_some_and(|alias| private.contains(alias))
                        {
                            skip.insert(a.remote_id.clone());
                        }
                    }
                }
            }
            accounts
                .iter()
                .filter(|row| {
                    row.has_secret
                        && row.secret.is_none()
                        && row.identity_key.is_some()
                        && !deleted.contains(&row.remote_id)
                        && !skip.contains(&row.remote_id)
                        && synced
                            .get(row.remote_id.as_str())
                            .is_none_or(|&revision| revision < row.revision)
                })
                .map(|row| row.remote_id.clone())
                .collect()
        };
        for chunk in ids.chunks(100) {
            session.check(state)?;
            let response = client
                .post(format!("{base}/v1/accounts/secrets"))
                .bearer_auth(token)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body(&chunk)?)
                .send()
                .await
                .map_err(|_| "读取更新的团队凭据失败。")?;
            if !response.status().is_success() {
                return Err(format!("读取团队凭据失败: HTTP {}", response.status()));
            }
            let bytes = response.bytes().await.map_err(|_| "无法读取凭据批次。")?;
            let changed: Vec<AccountView> =
                serde_json::from_slice(&bytes).map_err(|_| "凭据批次格式无效。")?;
            for id in chunk {
                let target = accounts
                    .iter_mut()
                    .find(|a| &a.remote_id == id)
                    .ok_or("团队账号不存在。")?;
                let row = changed
                    .iter()
                    .find(|a| {
                        &a.remote_id == id
                            && a.revision == target.revision
                            && a.identity_key == target.identity_key
                    })
                    .ok_or("下载期间团队账号已变更，将重新同步。")?;
                target.secret = Some(row.secret.clone().ok_or("团队凭据缺失。")?);
            }
        }
    }
    let mut inner = session.guard(state)?;
    let mut full_accounts = accounts;
    let metadata = full_accounts
        .iter_mut()
        .map(|row| {
            let secret = row.secret.take();
            let metadata = row.clone();
            row.secret = secret;
            metadata
        })
        .collect();
    state.team.apply_poll(events, metadata, Some(info));
    state.team.check_storage()?;
    if more_pages {
        state.team.request_sync();
    }
    if receive {
        let (_, notice) = auto_import(state, config, &full_accounts, inner.vault()?);
        if let Some(notice) = notice {
            state.team.set_notice(notice);
        }
        let remote_ids: HashSet<String> = full_accounts
            .iter()
            .map(|account| account.remote_id.clone())
            .collect();
        state.team.prune_conflicts(&remote_ids);
    } else if config.sends_secrets() && config.share_all {
        // An upload-only client must not download secrets to resolve a restore.
        // Bind the decision to the current metadata revision instead.
        let links = state.team.links();
        for local in &inner.vault()?.book.accounts {
            let id = local.info.id;
            if config.excluded.contains(&id) {
                continue;
            }
            if let Some(link) = links.get(&id.to_string()).filter(|l| l.restore_pending) {
                if let Some(row) = full_accounts
                    .iter()
                    .find(|a| a.remote_id == link.remote_id && a.has_secret)
                {
                    state.team.record_conflict(id, row.clone(), "restored");
                }
            }
        }
        state
            .team
            .prune_conflicts(&full_accounts.iter().map(|a| a.remote_id.clone()).collect());
    }
    Ok(())
}

// Only compare existing personal accounts. A team record never becomes
// a personal account or silently changes one during reconciliation.
fn auto_import(
    state: &AppState,
    config: &TeamConfig,
    remote: &[AccountView],
    vault: &mut Vault,
) -> (bool, Option<String>) {
    let Some(key) = state.team.team_key() else {
        return (false, Some("自动导入需要有效的团队密钥。".into()));
    };
    let local = &vault.book.accounts;
    let links = state.team.links();
    let deleted = state.team.deleted_remotes();
    let mut local_by_identity: HashMap<String, Uuid> = HashMap::new();
    for account in local {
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
            continue;
        }
        if deleted.contains(&account.remote_id) {
            if let Some(local_id) = local_id {
                state.team.clear_conflict(local_id);
            }
            continue;
        }
        let local_account = local_id.and_then(|id| local.iter().find(|row| row.info.id == id));
        let link = local_id
            .and_then(|id| links.get(&id.to_string()))
            .filter(|l| l.remote_id == account.remote_id);
        match (local_account, link) {
            (Some(local_account), Some(link)) => {
                if !account.has_secret {
                    state.team.clear_conflict(local_account.info.id);
                    continue;
                }
                let local_bundle = SecretBundle::from_account(local_account);
                let Ok(local_fingerprint) = local_bundle.fingerprint() else {
                    notices.push("无法比对团队凭据。".into());
                    continue;
                };
                let clean = local_bundle.matches_baseline(&local_fingerprint, &link.fingerprint);
                if !link.restore_pending && account.revision <= link.revision {
                    if clean {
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
                if link.restore_pending || !clean {
                    state.team.record_conflict(
                        local_account.info.id,
                        account.clone(),
                        if link.restore_pending {
                            "restored"
                        } else {
                            "local_changed"
                        },
                    );
                    notices.push(
                        "团队账号凭据已更新，但本地账号也有修改，请在团队页选择保留哪一份。"
                            .to_string(),
                    );
                    continue;
                }
                state
                    .team
                    .record_conflict(local_account.info.id, account.clone(), "team_changed");
            }
            (Some(local_account), None) => {
                if account.has_secret {
                    let mut bundle = match decrypt_remote(&key, config, account) {
                        Ok(bundle) => bundle,
                        Err(error) => {
                            notices.push(error);
                            continue;
                        }
                    };
                    // A first link keeps the local number and review timestamps.
                    // Never make those differences alone require a credential replacement.
                    bundle.number.clone_from(&local_account.info.number);
                    bundle.updated_at = local_account.info.updated_at;
                    bundle.verified_at = local_account.info.verified_at;
                    if bundle.review_confirmed.is_none() {
                        bundle.review_confirmed = Some(local_account.info.review_confirmed);
                        bundle.unavailable_since = bundle
                            .unavailable_since
                            .or(local_account.info.unavailable_since);
                    }
                    let local_fingerprint = SecretBundle::from_account(local_account).fingerprint();
                    let remote_fingerprint = bundle.fingerprint();
                    let (Ok(local_fingerprint), Ok(remote_fingerprint)) =
                        (local_fingerprint, remote_fingerprint)
                    else {
                        notices.push("无法比对团队凭据。".into());
                        continue;
                    };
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
            (None, _) => {}
        }
    }
    (false, (!notices.is_empty()).then(|| notices.join(" ")))
}

pub(super) fn decrypt_remote(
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

    const TEAM: &str = "00000000-0000-4000-8000-0000000000aa";
    const KEY_BYTES: [u8; 32] = [7u8; 32];

    #[test]
    fn schedule_coalesces_edits_and_keeps_a_bounded_reconciliation_interval() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut s = Schedule::new(start);
        assert_eq!(s.due(at(0), true, false, true), None);
        assert_eq!(s.due(at(950), true, false, true), None);
        assert_eq!(s.due(at(1100), true, false, false), Some(Cycle::Upload));
        assert_eq!(s.due(at(21100), true, false, false), None);
        s.pending = Some(Hint::Usage);
        assert_eq!(s.due(at(60100), true, false, false), Some(Cycle::Usage));
        assert_eq!(s.due(at(61100), true, false, false), Some(Cycle::Upload));
        assert_eq!(s.due(at(66100), false, false, false), Some(Cycle::Pull));
        assert_eq!(s.due(at(81100), false, false, false), Some(Cycle::Upload));
        s.retry_at = at(90000);
        assert_eq!(s.due(at(82100), false, false, true), None);
        assert_eq!(s.due(at(83100), false, true, false), Some(Cycle::Upload));
    }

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
            upload_secrets: Some(false),
            ..Default::default()
        }
    }

    fn test_session(state: &AppState, addr: std::net::SocketAddr) -> Session {
        enable_team(state, false);
        *state.team.config.lock().unwrap() = config(addr);
        Session::start(state).unwrap()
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
            state.team.load(&vault, inner.generation);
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
                endpoint: None,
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
                upload_secrets: Some(auto_import),
                ..Default::default()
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
            previous_ids: Vec::new(),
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
    async fn team_desktop_login_rechecks_access_and_revision_without_importing() {
        use crate::team::desktop::Login;
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![]);
        let key = enable_team(&state, true);
        let source = sample_account("101", "demo@example.com", "example-only");
        let mut row = remote_account(&key, &source, "test-field", 3);
        let id = row.remote_id.clone();
        let info = |level| {
            json!({"teamId":TEAM,"teamName":"QA","userId":"qa","userName":"Test","protocolVersion":2,
            "role":"member","workspace":{"device":"pc","directory":{(id.clone()):{"level":level}}}})
        };
        let verify = || ("/v1/team", 200, info(3).to_string());
        let response = serde_json::to_string(&[&row]).unwrap();
        let next = remote_account(&key, &source, "new-version", 4);
        let (addr, requests) = mock_server(vec![
            verify(),
            ("/v1/accounts/secrets", 200, response.clone()),
            verify(),
            ("/v1/accounts/secrets", 200, response),
            verify(),
            (
                "/v1/accounts/secrets",
                200,
                serde_json::to_string(&[next]).unwrap(),
            ),
            ("/v1/team", 200, info(2).to_string()),
        ]);
        state.team.config.lock().unwrap().server_url = format!("http://{addr}");
        row.secret = None;
        state.team.apply_poll(
            vec![],
            vec![row],
            Some(serde_json::from_value(info(3)).unwrap()),
        );
        let start =
            |device: &str, revision| Login::start(&state, device.into(), id.clone(), revision);
        assert!(start("other", 3).is_err());
        assert!(start("pc", 2).is_err());
        let login = start("pc", 3).unwrap();
        let email = &source.info.email;
        assert!(login.field(&state, email, true).await.unwrap().as_str() == "test-field");
        assert_eq!(login.field(&state, email, false).await.unwrap().len(), 6);
        login.bind(&state, email).unwrap();
        assert_eq!(state.team.desktop_remote(email), Some(id.clone()));
        assert_eq!(state.team.desktop_remote("other@example.com"), None);
        assert!(login
            .field(&state, email, true)
            .await
            .err()
            .unwrap()
            .contains("更新"));
        assert!(login
            .field(&state, email, true)
            .await
            .err()
            .unwrap()
            .contains("未授权"));
        state.team.status.lock().unwrap().workspace = info(2)["workspace"].clone();
        assert_eq!(state.team.desktop_remote(email), None);
        assert!(login.check(&state).is_err());
        assert!(state
            .guard()
            .unwrap()
            .vault()
            .unwrap()
            .book
            .accounts
            .is_empty());
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 7);
        assert!(requests
            .iter()
            .all(|r| !r.contains("test-field") && !r.contains(email)));
        state.team.stop();
        assert!(login.check(&state).is_err());
    }

    #[tokio::test]
    async fn queued_poll_rechecks_its_session_after_a_workspace_edit() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![]);
        let session = test_session(&state, "127.0.0.1:1".parse().unwrap());
        let editing = state.team.snapshot_lock.lock().await;
        let poll = sync_once(&state, &session, Cycle::Usage);
        tokio::pin!(poll);
        assert!(tokio::time::timeout(Duration::from_millis(30), &mut poll)
            .await
            .is_err());
        state.team.invalidate();
        drop(editing);
        assert!(poll.await.unwrap_err().contains("已变更"));
    }

    #[tokio::test]
    async fn usage_hint_refreshes_only_team_info_and_preserves_event_cursor() {
        let info = serde_json::json!({
            "teamId": TEAM, "teamName": "QA", "userId": "qa", "userName": "Alice",
            "protocolVersion": 2, "capabilities": ["teamStreamV1", "memberUsageV1"]
        });
        let (addr, requests) = mock_server(vec![("/v1/team", 200, info.to_string())]);
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![]);
        let session = test_session(&state, addr);
        let before = state.team.last_event_id();
        assert!(sync_once(&state, &session, Cycle::Usage).await.unwrap());
        assert_eq!(state.team.last_event_id(), before);
        assert!(state.team.view().usage_supported);
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].starts_with("GET /v1/team "));
    }

    #[tokio::test]
    async fn rejects_wrong_team_and_protocol_before_any_account_request() {
        for (team_id, version) in [("wrong-team", 2), (TEAM, 1)] {
            let info = serde_json::json!({
                "teamId": team_id, "teamName": "QA", "userId": "qa",
                "userName": "Alice", "protocolVersion": version
            });
            let (addr, requests) = mock_server(vec![("/v1/team", 200, info.to_string())]);
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(
                dir.path(),
                vec![sample_account("001", "alice@example.com", "test")],
            );
            let session = test_session(&state, addr);
            let error = sync_once(&state, &session, Cycle::Upload)
                .await
                .unwrap_err();
            assert!(error.contains("不匹配"));
            let requests = requests.lock().unwrap();
            assert_eq!(requests.len(), 1);
            assert!(requests[0].starts_with("GET /v1/team "));
        }
    }

    #[test]
    fn a_pending_sync_cannot_commit_after_exclusion_or_lock() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![]);
        let addr = "127.0.0.1:1".parse().unwrap();
        let session = test_session(&state, addr);
        state.team.set_exclusion(Uuid::new_v4(), true).unwrap();
        assert!(session.guard(&state).is_err());
        let new_session = Session::start(&state).unwrap();
        state.guard().unwrap().lock();
        assert!(new_session.guard(&state).is_err());
    }

    #[tokio::test]
    async fn restored_credentials_stay_on_hold_through_reload_and_manual_sync() {
        for auto_import in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let local = sample_account("001", "alice@example.com", "revision-five");
            let state = test_state(dir.path(), vec![local.clone()]);
            let key = enable_team(&state, auto_import);
            let remote = remote_account(&key, &local, "revision-five", 5);
            let team = serde_json::json!({
                "teamId": TEAM, "teamName": "QA", "userId": "qa",
                "userName": "QA", "protocolVersion": 2, "capabilities": ["secretBatchV1"]
            });
            let mut responses = vec![
                ("/v1/team", 200, team.to_string()),
                ("/v1/events", 200, "[]".into()),
                ("/v1/accounts", 200, format!("[{}]", account_json(&remote))),
            ];
            if auto_import {
                responses.push((
                    "/v1/accounts/secrets",
                    200,
                    serde_json::to_string(std::slice::from_ref(&remote)).unwrap(),
                ));
            }
            let (addr, requests) = mock_server(responses);
            {
                let mut config = state.team.config.lock().unwrap();
                config.server_url = format!("http://{addr}");
                config.upload_secrets = Some(true);
            }
            {
                let mut inner = state.guard().unwrap();
                let generation = inner.generation;
                let vault = inner.vault().unwrap();
                state.team.save_config(saved_config(&state), vault).unwrap();
                state.team.record_link(
                    local.info.id,
                    remote.remote_id.clone(),
                    5,
                    1,
                    key.identity_key(&local),
                    SecretBundle::from_account(&local).fingerprint().unwrap(),
                );
                let mut old = vault.book.clone();
                old.accounts[0].password = Zeroizing::new("revision-three".into());
                let backup = dir.path().join("old.vault");
                vault.write(&backup, &old).unwrap();
                let mut incoming = Vault::from_file(&backup, "test-password-123").unwrap();
                incoming.prepare_restore(Some(vault)).unwrap();
                state
                    .team
                    .guard_restore(vault, &incoming.book.accounts, generation)
                    .unwrap();
                vault
                    .commit(&state.path, std::mem::take(&mut incoming.book))
                    .unwrap();
                inner.generation += 1;
            }
            let session = Session::start(&state).unwrap();
            assert!(state.team.links()[&local.info.id.to_string()].restore_pending);
            sync_once(&state, &session, Cycle::Upload).await.unwrap();
            let seen = requests.lock().unwrap();
            assert_eq!(seen.len(), if auto_import { 4 } else { 3 });
            assert!(seen
                .iter()
                .all(|r| r.starts_with("GET ") || r.starts_with("POST /v1/accounts/secrets ")));
            let pending = state.team.conflict_remote(local.info.id).unwrap();
            assert_eq!(pending.revision, 5);
            if auto_import {
                let current = decrypt_remote(&key, &session.config, &pending).unwrap();
                assert_eq!(current.password.as_str(), "revision-five");
            }
            let mut inner = state.guard().unwrap();
            let accounts = &inner.vault().unwrap().book.accounts;
            assert_eq!(accounts[0].password.as_str(), "revision-three");
            assert!(state.team.shares(accounts).is_empty());
            state.team.force_local(local.info.id, key.version).unwrap();
            assert_eq!(
                state.team.shares(accounts)[0]
                    .secret
                    .as_ref()
                    .unwrap()
                    .base_revision,
                Some(5)
            );
        }
    }

    #[test]
    fn upload_only_restore_does_not_queue_an_upload_with_an_outdated_key() {
        let dir = tempfile::tempdir().unwrap();
        let local = sample_account("001", "alice@example.com", "restored");
        let id = local.info.id;
        let state = test_state(dir.path(), vec![local.clone()]);
        let key = enable_team(&state, false);
        state.team.config.lock().unwrap().upload_secrets = Some(true);
        let mut remote = remote_account(&key, &local, "team", 6);
        remote.key_version = Some(2);
        remote.secret = None;
        state.team.cache_account(remote.clone());
        state.team.record_conflict(id, remote.clone(), "restored");
        let error = state.team.force_local(id, key.version).unwrap_err();
        assert!(error.contains("v2") && error.contains("v1"));
        state.team.record_conflict(id, remote, "restored");
        let view = state.team.view();
        assert_eq!(view.conflicts[0].remote_key_version, Some(2));
        assert!(view.conflicts[0].resolution.is_none());
        assert!(state.team.shares(std::slice::from_ref(&local)).is_empty());

        // Updating the key still requires the user's explicit choice.
        state
            .team
            .secrets
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .key_version = 2;
        assert!(state.team.shares(std::slice::from_ref(&local)).is_empty());
        state.team.force_local(id, 2).unwrap();
        let shares = state.team.shares(&[local]);
        let secret = shares[0].secret.as_ref().unwrap();
        assert_eq!(secret.key_version, 2);
        assert_eq!(secret.base_revision, Some(6));
    }

    #[test]
    fn stale_editor_rejects_same_second_credential_changes() {
        let vault = Vault::new("same-second-edit").unwrap();
        let mut row = sample_account("001", "alice@example.com", "before");
        let original = vault.edit_version(&row).unwrap();
        assert!(vault.check_edit_version(&row, Some(&original)).is_ok());
        assert!(vault.check_edit_version(&row, None).is_err());
        row.password = Zeroizing::new("after".into());
        assert!(vault.check_edit_version(&row, Some(&original)).is_err());
    }

    #[tokio::test]
    async fn manual_refresh_updates_metadata_without_events_or_reuploading() {
        let dir = tempfile::tempdir().unwrap();
        let local = sample_account("001", "alice@example.com", "test");
        let state = test_state(dir.path(), vec![local.clone()]);
        let key = enable_team(&state, false);
        let mut remote = remote_account(&key, &local, "test", 0);
        remote.has_secret = false;
        remote.key_version = None;
        remote.secret = None;
        state.team.cache_account(remote.clone());
        remote.owner = "Updated name".into();
        let team = serde_json::json!({
            "teamId": TEAM, "teamName": "QA", "userId": "qa",
            "userName": "Updated name", "protocolVersion": 2
        });
        let (addr, requests) = mock_server(vec![
            ("/v1/team", 200, team.to_string()),
            ("/v1/events", 200, "[]".into()),
            (
                "/v1/accounts",
                200,
                serde_json::to_string(&[remote]).unwrap(),
            ),
        ]);
        let session = test_session(&state, addr);
        sync_once(&state, &session, Cycle::Upload).await.unwrap();
        assert_eq!(
            state.team.link_for(local.info.id).unwrap().owner,
            "Updated name"
        );
        assert_eq!(requests.lock().unwrap().len(), 3);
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
            ("/v1/team", 200, team.to_string()),
            (
                "/v1/events",
                200,
                serde_json::to_string(&vec![event]).unwrap(),
            ),
            (
                "/v1/accounts",
                200,
                serde_json::to_string(&vec![account]).unwrap(),
            ),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let session = test_session(&state, addr);
        sync_once(&state, &session, Cycle::Pull).await.unwrap();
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
            previous_ids: Vec::new(),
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
            observation: Some(super::super::protocol::ObservationUpload {
                account_id: remote_id.clone(),
                observed_at: 100,
                plan: "plus".into(),
                availability: "available".into(),
                state: "connected".into(),
                quota: None,
                online_verified_at: None,
            }),
        };
        let session = test_session(&state, addr);
        upload(&state, &session, vec![share]).await.unwrap();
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
    fn directory_entries_never_enter_personal_storage() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let key = enable_team(&state, true);
        let source = sample_account("001", "alice@example.com", "secret-password");
        let remote = remote_account(&key, &source, "secret-password", 1);
        let (changed, notice) = auto_import(
            &state,
            &state.team.config(),
            &[remote],
            state.guard().unwrap().vault().unwrap(),
        );
        assert!(!changed && notice.is_none());
        assert!(state
            .guard()
            .unwrap()
            .vault()
            .unwrap()
            .book
            .accounts
            .is_empty());
        assert!(state.team.links().is_empty());
    }

    fn saved_config(state: &AppState) -> crate::team::TeamConfigInput {
        serde_json::from_value(serde_json::to_value(state.team.config()).unwrap()).unwrap()
    }

    #[test]
    fn sharing_preferences_wait_for_a_key_and_explicit_consent() {
        let dir = tempfile::tempdir().unwrap();
        let local = sample_account("001", "sample@example.com", "test");
        let state = test_state(dir.path(), vec![local.clone()]);
        let mut inner = state.guard().unwrap();
        let vault = inner.vault().unwrap();
        let mut input = saved_config(&state);
        input.enabled = true;
        input.server_url = "https://team.example.com".into();
        input.team_id = TEAM.into();
        input.token = Some(Zeroizing::new("mock-device".into()));
        let view = state.team.save_config(input, vault).unwrap();
        assert!(view.auto_import && view.upload_secrets && view.share_all && view.share_usage);
        assert!(!view.credentials_configured);
        assert!(state.team.shares(&[local])[0].secret.is_none());
        let mut input = saved_config(&state);
        input.team_key = Some(Zeroizing::new(BASE64.encode(&KEY_BYTES)));
        assert!(matches!(state.team.save_config(input, vault),Err(e) if e.contains("确认")));
        assert!(state.team.team_key().is_none());
    }

    #[test]
    fn switching_servers_requires_new_credentials_even_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![]);
        enable_team(&state, true);
        let mut inner = state.guard().unwrap();
        let vault = inner.vault().unwrap();
        state.team.save_config(saved_config(&state), vault).unwrap();
        let mut input = saved_config(&state);
        input.server_url = "https://other.example.com".into();
        assert!(state.team.save_config(input, vault).is_err());
        let mut input = saved_config(&state);
        input.team_id = Uuid::new_v4().to_string();
        input.token = Some(Zeroizing::new("new-token".into()));
        assert!(state.team.save_config(input, vault).is_err());

        state.team.stop();
        state.team.load(vault, 1);
        assert!(state.team.view().configured);
        state.team.config.lock().unwrap().server_url = "https://other.example.com".into();
        state.team.load(vault, 2);
        assert!(state.team.token().is_none());
        assert!(state.team.team_key().is_none());
    }

    #[test]
    fn rekey_does_not_overwrite_a_conflicting_team_secret() {
        let local = sample_account("001", "alice@example.com", "local-password");
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![local.clone()]);
        let key = enable_team(&state, true);
        let remote = remote_account(&key, &local, "remote-password", 2);
        state.team.cache_account(remote.clone());
        let mut input = saved_config(&state);
        input.key_version = Some(2);
        state
            .team
            .save_config(input, state.guard().unwrap().vault().unwrap())
            .unwrap();
        let (changed, _) = auto_import(
            &state,
            &state.team.config(),
            &[remote],
            state.guard().unwrap().vault().unwrap(),
        );
        assert!(!changed);
        let shares = state.team.shares(&[local]);
        assert!(shares.is_empty());
        assert_eq!(state.team.view().conflicts.len(), 1);
    }

    #[test]
    fn replacing_alias_key_keeps_the_same_link_and_revision() {
        let dir = tempfile::tempdir().unwrap();
        let local = sample_account("001", "qa@example.com", "test");
        let state = test_state(dir.path(), vec![local.clone()]);
        let old = enable_team(&state, true);
        let mut row = remote_account(&old, &local, "test", 3);
        let remote = row.remote_id.clone();
        row.secret = None;
        let fingerprint = SecretBundle::from_account(&local).fingerprint().unwrap();
        state.team.record_link(
            local.info.id,
            remote.clone(),
            3,
            1,
            old.identity_key(&local),
            fingerprint,
        );
        let mut input = saved_config(&state);
        input.team_key = Some(Zeroizing::new(BASE64.encode(&[11; 32])));
        input.credential_consent = true;
        assert!(state
            .team
            .save_config(input, state.guard().unwrap().vault().unwrap())
            .is_err());
        let mut input = saved_config(&state);
        input.team_key = Some(Zeroizing::new(BASE64.encode(&[11; 32])));
        input.credential_consent = true;
        input.key_version = Some(2);
        state
            .team
            .save_config(input, state.guard().unwrap().vault().unwrap())
            .unwrap();
        state.team.cache_account(row);
        let key = state.team.team_key().unwrap();
        let shares = state.team.shares(std::slice::from_ref(&local));
        assert_eq!(shares[0].remote_id, remote);
        assert_eq!(shares[0].identity_key, Some(key.identity_key(&local)));
        let secret = shares[0].secret.as_ref().unwrap();
        assert_eq!(secret.base_revision, Some(3));
        key.decrypt(TEAM, &remote, 4, 2, &secret.envelope).unwrap();
    }

    #[test]
    fn shares_reencrypt_when_the_server_key_version_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let key = enable_team(&state, true);
        let source = sample_account("001", "alice@example.com", "secret-password");
        let identity = key.identity_key(&source);
        let remote_id = crate::team::secrets::remote_id_for_identity(TEAM, &identity);
        state.team.record_link(
            source.info.id,
            remote_id.clone(),
            3,
            1,
            identity.clone(),
            SecretBundle::from_account(&source).fingerprint().unwrap(),
        );
        state.team.cache_account(AccountView {
            remote_id: remote_id.clone(),
            label: "a***@example.com".into(),
            plan: "plus".into(),
            owner: "Alice".into(),
            previous_ids: Vec::new(),
            can_delete: false,
            created_at: 1,
            updated_at: 1,
            revision: 3,
            key_version: Some(1),
            identity_key: Some(identity),
            has_secret: true,
            secret: None,
            latest: None,
        });
        let mut input = saved_config(&state);
        input.key_version = Some(2);
        state
            .team
            .save_config(input, state.guard().unwrap().vault().unwrap())
            .unwrap();
        let key = state.team.team_key().unwrap();
        let shares = state.team.shares(std::slice::from_ref(&source));
        assert_eq!(shares.len(), 1);
        let secret = shares[0].secret.as_ref().unwrap();
        assert_eq!(secret.base_revision, Some(3));
        assert_eq!(secret.key_version, 2);
        key.decrypt(TEAM, &remote_id, 4, 2, &secret.envelope)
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
        let (changed, notice) = auto_import(
            &state,
            &state.team.config(),
            &[remote],
            state.guard().unwrap().vault().unwrap(),
        );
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
            previous_ids: Vec::new(),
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
    fn old_exports_use_verified_aliases_without_creating_credential_links() {
        let local = sample_account("001", "alice@example.com", "secret");
        let old = crate::team::secrets::remote_id(TEAM, local.info.id);
        for previous_member in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let state = test_state(dir.path(), vec![local.clone()]);
            let key = enable_team(&state, false);
            let mut remote = remote_account(&key, &local, "new", 1);
            remote.previous_ids.push(old.clone());
            *state.team.secrets.lock().unwrap() = None;
            if previous_member {
                state.team.record_link(
                    local.info.id,
                    old.clone(),
                    0,
                    0,
                    String::new(),
                    String::new(),
                );
                state
                    .team
                    .state
                    .lock()
                    .unwrap()
                    .usage_links
                    .insert(local.info.id, old.clone());
            }
            state.team.apply_poll(vec![], vec![remote.clone()], None);
            assert!(state.team.links().is_empty());
            if previous_member {
                assert_eq!(
                    state.team.state.lock().unwrap().usage_links[&local.info.id],
                    remote.remote_id
                );
            }
            assert_eq!(
                state.team.automatic_usage_id(&local),
                Some(remote.remote_id.clone())
            );
            let shares = state.team.shares(std::slice::from_ref(&local));
            assert_eq!(shares.len(), 1);
            assert_eq!(shares[0].remote_id, remote.remote_id);
            assert_eq!(shares[0].plan, remote.plan);
            assert!(shares[0].secret.is_none() && shares[0].identity_key.is_none());
            let unrelated = sample_account("002", "adam@example.com", "other");
            assert!(state.team.automatic_usage_id(&unrelated).is_none());
        }
    }

    #[test]
    fn new_exported_accounts_share_a_stable_id_with_and_without_a_team_key() {
        let local = sample_account("001", "alice@example.com", "secret");
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![local.clone()]);
        enable_team(&state, true);
        let encrypted = state.team.shares(std::slice::from_ref(&local));
        assert!(encrypted[0].secret.is_some());
        *state.team.secrets.lock().unwrap() = None;
        let public = state.team.shares(&[local]);
        assert_eq!(encrypted[0].remote_id, public[0].remote_id);
        assert!(public[0].secret.is_none());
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
        let (changed, _) = auto_import(
            &state,
            &state.team.config(),
            &[remote],
            state.guard().unwrap().vault().unwrap(),
        );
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
        let (changed, _) = auto_import(
            &state,
            &state.team.config(),
            &[remote],
            state.guard().unwrap().vault().unwrap(),
        );
        assert!(!changed);
        let book = {
            let inner = state.guard().unwrap();
            inner.current.as_ref().unwrap().book.clone()
        };
        assert!(book.accounts.is_empty());
    }

    #[test]
    fn credential_directions_and_old_config_are_independent() {
        let local = sample_account("001", "qa@example.com", "test");
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![local.clone()]);
        enable_team(&state, true);
        let mut cfg = state.team.config();
        assert!(cfg.sends_secrets());
        cfg.upload_secrets = Some(false);
        *state.team.config.lock().unwrap() = cfg.clone();
        assert!(state.team.shares(std::slice::from_ref(&local))[0]
            .secret
            .is_none());
        cfg.auto_import = false;
        cfg.upload_secrets = Some(true);
        *state.team.config.lock().unwrap() = cfg;
        assert!(state.team.shares(&[local])[0].secret.is_some());
    }

    #[tokio::test]
    async fn marking_an_excluded_account_clears_without_identifying_it() {
        let local = sample_account("001", "qa@example.com", "mock-login-password");
        let id = local.info.id;
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![local]);
        let info = serde_json::json!({"teamId":TEAM,"teamName":"QA","userId":"member","userName":"QA","protocolVersion":2,"capabilities":["memberUsageV1"]});
        let (addr, requests) = mock_server(vec![
            ("/v1/team", 200, info.to_string()),
            ("/v1/me/usage", 204, String::new()),
        ]);
        test_session(&state, addr);
        state.team.set_exclusion(id, true).unwrap();
        crate::team::usage::publish(&state, id).await.unwrap();
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].starts_with("PUT /v1/me/usage "));
        assert_eq!(
            requests[1].split_once("\r\n\r\n").unwrap().1,
            r#"{"accountId":""}"#
        );
    }

    #[test]
    fn first_link_ignores_local_number_and_timestamps_but_not_content() {
        let local = sample_account("001", "alice@example.com", "test");
        let mut peer = local.clone();
        peer.info.number = "009".into();
        peer.info.updated_at = 100;
        peer.info.verified_at = Some(99);
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![local.clone()]);
        let key = enable_team(&state, true);
        let remote = remote_account(&key, &peer, "test", 1);
        let (changed, error) = auto_import(
            &state,
            &state.team.config(),
            &[remote],
            state.guard().unwrap().vault().unwrap(),
        );
        assert!(!changed && error.is_none());
        assert_eq!(
            state.team.links()[&local.info.id.to_string()].fingerprint,
            SecretBundle::from_account(&local).fingerprint().unwrap()
        );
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
        let (changed, notice) = auto_import(
            &state,
            &state.team.config(),
            &[remote.clone()],
            state.guard().unwrap().vault().unwrap(),
        );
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
        assert!(state.team.shares(&book.accounts).is_empty());
        state.team.force_local(local_id, key.version).unwrap();
        let shares = state.team.shares(&book.accounts);
        assert_eq!(shares.len(), 1);
        let secret = shares[0].secret.as_ref().unwrap();
        assert_eq!(secret.base_revision, Some(1));
        assert_eq!(
            state.team.view().conflicts[0].resolution.as_deref(),
            Some("local")
        );
        let newer = remote_account(&key, &source, "another-change", 2);
        state.team.cache_account(newer.clone());
        auto_import(
            &state,
            &state.team.config(),
            &[newer],
            state.guard().unwrap().vault().unwrap(),
        );
        assert!(state.team.view().conflicts[0].resolution.is_none());
        assert!(state.team.shares(&book.accounts).is_empty());
    }
}
