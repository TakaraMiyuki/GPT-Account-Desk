use super::{
    crypto::{SecretBundle, TeamKey},
    http_client, normalize_server_url,
    protocol::{AccountView, CreateAccountRequest, EventView, TeamInfo, UpdateAccountRequest},
    stream::{Hint, Subscription},
    TeamConfig,
};
use crate::{model, AppState, Inner};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    sync::{atomic::Ordering, MutexGuard},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
#[cfg(test)]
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
const FALLBACK_RECONCILE: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cycle {
    Usage,
    Pull,
    Snapshot,
}

struct Schedule {
    last_pull: Instant,
    last_reconcile: Instant,
    retry_at: Instant,
    failures: u32,
    pending: Option<Hint>,
}

impl Schedule {
    fn new(now: Instant) -> Self {
        Self {
            last_pull: now,
            last_reconcile: now,
            retry_at: now,
            failures: 0,
            pending: None,
        }
    }

    fn due(&mut self, now: Instant, streaming: bool, requested: bool) -> Option<Cycle> {
        if !requested && now < self.retry_at {
            return None;
        }
        if requested
            || self.failures > 0
            || now.duration_since(self.last_reconcile)
                >= if streaming {
                    RECONCILE
                } else {
                    FALLBACK_RECONCILE
                }
        {
            self.pending = None;
            self.last_reconcile = now;
            self.last_pull = now;
            return Some(Cycle::Snapshot);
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
        let Some(cycle) = schedule.due(now, streaming, requested || reset) else {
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
    // Background and manual reconciliation only read the team directory.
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
    if info.workspace["grades"] == 1 {
        let _guard = session.guard(state)?;
        super::grades::apply(state, &info);
        return Ok(supported);
    }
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
    } else {
        poll(
            state,
            session,
            info,
            modern || matches!(cycle, Cycle::Snapshot),
        )
        .await?;
    }
    Ok(supported)
}

pub(super) async fn upload(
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
    let mut notices = Vec::new();
    let mut seen = HashSet::new();
    for share in shares {
        if !seen.insert(share.remote_id.clone()) {
            continue;
        }
        session.check(state)?;
        let current = existing.get(&share.remote_id);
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
            } else if status == reqwest::StatusCode::CONFLICT {
                let _guard = session.guard(state)?;
                // Another member created this identity first; the next poll
                // refreshes the directory without retrying the write.

                notices.push("共享账号已存在或已删除，等待下一次同步。".to_string());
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

                    notices.push("账号凭据已被其他成员更新，本地版本未覆盖团队版本。".to_string());
                } else if status == reqwest::StatusCode::NOT_FOUND {
                    let _guard = session.guard(state)?;

                    notices.push("共享账号已被删除，等待下一次同步。".to_string());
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
    }
    if !notices.is_empty() {
        let _guard = session.guard(state)?;
        notices.sort();
        notices.dedup();
        return Err(notices.join(" "));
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
    {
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
    }
    let accounts_url = format!("{base}/v1/accounts");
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
    let _guard = session.guard(state)?;
    // Team reconciliation never reads personal accounts or requests secrets.
    for row in &mut accounts {
        row.secret = None;
    }
    state.team.apply_poll(events, accounts, Some(info));
    state.team.check_storage()?;
    if more_pages {
        state.team.request_sync();
    }
    Ok(())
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
    fn schedule_reconciles_periodically_and_on_request() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut s = Schedule::new(start);
        assert_eq!(s.due(at(0), true, false), None);
        assert_eq!(s.due(at(950), true, false), None);
        assert_eq!(s.due(at(1100), true, true), Some(Cycle::Snapshot));
        assert_eq!(s.due(at(21100), true, false), None);
        s.pending = Some(Hint::Usage);
        assert_eq!(s.due(at(60100), true, false), Some(Cycle::Usage));
        assert_eq!(s.due(at(61100), true, false), Some(Cycle::Snapshot));
        assert_eq!(s.due(at(66100), false, false), Some(Cycle::Pull));
        assert_eq!(s.due(at(81100), false, false), Some(Cycle::Snapshot));
        s.retry_at = at(90000);
        assert_eq!(s.due(at(82100), false, false), None);
        assert_eq!(s.due(at(83100), false, true), Some(Cycle::Snapshot));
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
            let error = sync_once(&state, &session, Cycle::Snapshot)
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
            let responses = vec![
                ("/v1/team", 200, team.to_string()),
                ("/v1/events", 200, "[]".into()),
                ("/v1/accounts", 200, format!("[{}]", account_json(&remote))),
            ];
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
            sync_once(&state, &session, Cycle::Snapshot).await.unwrap();
            let seen = requests.lock().unwrap();
            assert_eq!(seen.len(), 3);
            assert!(seen
                .iter()
                .all(|r| r.starts_with("GET ") && !r.contains("include=secret")));
            assert!(state
                .team
                .accounts_snapshot()
                .iter()
                .all(|row| row.secret.is_none()));
            assert!(state.team.links()[&local.info.id.to_string()].restore_pending);
            let mut inner = state.guard().unwrap();
            let accounts = &inner.vault().unwrap().book.accounts;
            assert_eq!(accounts[0].password.as_str(), "revision-three");
            assert!(state.team.shares(accounts).is_empty());
        }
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
        sync_once(&state, &session, Cycle::Snapshot).await.unwrap();
        assert_eq!(state.team.accounts_snapshot()[0].owner, "Updated name");
        assert!(state.team.links().is_empty());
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
        let (addr, requests) = mock_server(vec![("/v1/accounts", 201, account_json(&remote))]);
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
        state.team.apply_poll(vec![], vec![remote], None);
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
        assert!(!input.enabled && !input.auto_import && !input.share_all);
        input.enabled = true;
        input.auto_import = true;
        input.share_all = true;
        input.upload_secrets = Some(true);
        input.share_usage = true;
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
        state.team.apply_poll(vec![], vec![remote], None);
        assert!(state.team.links().is_empty());
        assert!(state
            .team
            .shares(&[local])
            .iter()
            .all(|share| share.secret.is_none()));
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
    fn polling_an_updated_team_record_does_not_advance_local_publication_baseline() {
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
        state.team.apply_poll(vec![], vec![remote], None);
        let link = state.team.links();
        assert_eq!(link.get(&local_id.to_string()).unwrap().revision, 1);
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
                state.team.publication_target(&local),
                Some(remote.remote_id.clone())
            );
            let shares = state.team.shares(std::slice::from_ref(&local));
            assert_eq!(shares.len(), 1);
            assert_eq!(shares[0].remote_id, remote.remote_id);
            assert_eq!(shares[0].plan, remote.plan);
            assert!(shares[0].secret.is_none() && shares[0].identity_key.is_none());
            let unrelated = sample_account("002", "adam@example.com", "other");
            assert!(state.team.publication_target(&unrelated).is_none());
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
    fn deleted_remote_ids_are_not_shared_again() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), Vec::new());
        let key = enable_team(&state, true);
        let source = sample_account("001", "alice@example.com", "secret-password");
        let identity = key.identity_key(&source);
        let remote_id = crate::team::secrets::remote_id_for_identity(TEAM, &identity);
        state.team.forget_remote(&remote_id);
        let shares = state.team.shares(std::slice::from_ref(&source));
        assert!(shares.is_empty());
    }

    #[test]
    fn team_directory_does_not_resurrect_a_deleted_local_account() {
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
        state.team.apply_poll(vec![], vec![remote], None);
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

    #[test]
    fn polling_never_replaces_credentials_or_creates_a_link_for_matching_email() {
        let local = sample_account("001", "alice@example.com", "local-password");
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![local.clone()]);
        let key = enable_team(&state, true);
        for password in ["local-password", "remote-password"] {
            let remote = remote_account(&key, &local, password, 1);
            state.team.apply_poll(vec![], vec![remote], None);
            assert!(state.team.links().is_empty());
            assert_eq!(
                state.guard().unwrap().vault().unwrap().book.accounts[0]
                    .password
                    .as_str(),
                "local-password"
            );
        }
    }
    #[test]
    fn publication_omits_personal_status_and_history_even_in_ciphertext() {
        let mut local = sample_account("001", "alice@example.com", "password");
        local.info.previous_email = "old@example.com".into();
        local.info.availability = Availability::Unavailable;
        local.info.unavailable_since = Some(12);
        local.info.verified_at = Some(123);
        local.info.subscription_purchase_date = "2026-01-01".into();
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path(), vec![]);
        let key = enable_team(&state, true);
        let share = state.team.shares(&[local]).pop().unwrap();
        let bundle = key
            .decrypt(
                TEAM,
                &share.remote_id,
                1,
                1,
                &share.secret.unwrap().envelope,
            )
            .unwrap();
        assert!(bundle.previous_email.is_empty() && bundle.number.is_empty());
        assert!(matches!(bundle.availability, Availability::Unchecked));
        assert!(
            bundle.verified_at.is_none()
                && bundle.review_confirmed.is_none()
                && bundle.unavailable_since.is_none()
        );
        assert!(bundle.subscription_purchase_date.is_empty());
        assert_eq!(bundle.email, "alice@example.com");
        assert_eq!(bundle.password.as_str(), "password");
    }
}
