mod crypto;
pub mod desktop;
pub mod invites;
mod protocol;
mod secrets;
mod stream;
mod sync;
pub mod usage;
pub mod workspace;

use crate::{model, vault::Vault, AppState};
use crypto::{SecretBundle, TeamKey};
use protocol::{
    AccountView, EventView, ObservationUpload, Quota, SecretEnvelope, TeamInfo,
    UpdateProfileRequest, PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::State;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

const TEAM_EVENT_LIMIT: usize = 100;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TeamConfig {
    pub enabled: bool,
    pub server_url: String,
    pub team_id: String,
    pub device_label: String,
    pub share_all: bool,
    // Missing fields in saved legacy files must keep their original defaults.
    #[serde(default)]
    pub auto_import: bool,
    #[serde(default)]
    pub upload_secrets: Option<bool>,
    pub share_usage: bool,
    pub excluded: Vec<Uuid>,
}

impl TeamConfig {
    // Legacy configurations used autoImport for both directions.
    pub fn sends_secrets(&self) -> bool {
        self.upload_secrets.unwrap_or(self.auto_import)
    }
}

impl Default for TeamConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server_url: String::new(),
            team_id: String::new(),
            device_label: "Windows".into(),
            share_all: true,
            auto_import: true,
            upload_secrets: Some(true),
            share_usage: true,
            excluded: Vec::new(),
        }
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamStatus {
    pub workspace: serde_json::Value,
    pub connected: bool,
    pub last_sync_at: Option<u64>,
    pub last_error: Option<String>,
    pub team_name: Option<String>,
    pub user_name: Option<String>,
    pub user_id: Option<String>,
    pub role: String,
    pub usage: Vec<protocol::UsageMark>,
    pub usage_supported: bool,
    pub invites_supported: bool,
    pub retry_at: Option<u64>,
    pub sync_ms: Option<u64>,
    pub streaming: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamLinkView {
    pub remote_id: String,
    pub label: String,
    pub plan: String,
    pub owner: String,
    pub revision: u64,
    pub has_secret: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamConflict {
    pub local_id: Uuid,
    pub remote_id: String,
    pub label: String,
    pub reason: String,
    pub remote_revision: u64,
    pub remote_key_version: Option<u32>,
    pub resolution: Option<String>,
}

struct ConflictState {
    view: TeamConflict,
    remote: AccountView,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamView {
    pub workspace: serde_json::Value,
    pub diagnostics: serde_json::Value,
    pub enabled: bool,
    pub configured: bool,
    pub server_url: String,
    pub team_id: String,
    pub device_label: String,
    pub share_all: bool,
    pub auto_import: bool,
    pub upload_secrets: bool,
    pub share_usage: bool,
    pub excluded: Vec<Uuid>,
    pub credentials_configured: bool,
    pub key_version: u32,
    pub connected: bool,
    pub last_sync_at: Option<u64>,
    pub last_error: Option<String>,
    pub team_name: Option<String>,
    pub user_name: Option<String>,
    pub user_id: Option<String>,
    pub role: String,
    pub usage: Vec<protocol::UsageMark>,
    pub usage_supported: bool,
    pub invites_supported: bool,
    pub usage_links: HashMap<Uuid, String>,
    pub retry_at: Option<u64>,
    pub sync_ms: Option<u64>,
    pub streaming: bool,
    pub accounts: Vec<AccountView>,
    pub events: Vec<EventView>,
    pub conflicts: Vec<TeamConflict>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamConfigInput {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub team_id: String,
    #[serde(default)]
    pub device_label: String,
    #[serde(default = "default_on")]
    pub share_all: bool,
    #[serde(default = "default_on")]
    pub auto_import: bool,
    #[serde(default)]
    pub upload_secrets: Option<bool>,
    #[serde(default = "default_on")]
    pub share_usage: bool,
    #[serde(default)]
    pub excluded: Vec<Uuid>,
    #[serde(default)]
    pub token: Option<Zeroizing<String>>,
    #[serde(default)]
    pub credential_consent: bool,
    #[serde(default)]
    pub team_key: Option<Zeroizing<String>>,
    #[serde(default)]
    pub key_version: Option<u32>,
}

fn default_on() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamTestInput {
    pub server_url: String,
    pub team_id: String,
    pub token: Zeroizing<String>,
}

pub(crate) struct Share {
    pub local_id: Uuid,
    pub remote_id: String,
    pub label: String,
    pub plan: String,
    pub identity_key: Option<String>,
    pub secret: Option<ShareSecret>,
    pub observation: Option<ObservationUpload>,
}

pub(crate) struct ShareSecret {
    pub envelope: SecretEnvelope,
    pub base_revision: Option<u64>,
    pub key_version: u32,
    pub fingerprint: String,
}

pub struct TeamSync {
    pub metrics: workspace::Metrics,
    pub desktop_id: Mutex<Option<Uuid>>,
    remote_desktop: Mutex<Option<desktop::Binding>>,
    data_dir: PathBuf,
    config: Mutex<TeamConfig>,
    status: Mutex<TeamStatus>,
    state: Mutex<secrets::TeamState>,
    secrets: Mutex<Option<secrets::TeamSecrets>>,
    state_key: Mutex<Option<Zeroizing<[u8; 32]>>>,
    accounts: Mutex<Vec<AccountView>>,
    events: Mutex<VecDeque<EventView>>,
    conflicts: Mutex<HashMap<Uuid, ConflictState>>,
    epoch: tokio::sync::watch::Sender<u64>,
    dirty: AtomicBool,
    generation: Mutex<Option<u64>>,
    request: AtomicBool,
    manual_sync: Mutex<Vec<tokio::sync::oneshot::Sender<Result<(), String>>>>,
    storage_failed: AtomicBool,
    // Keep a poll's snapshot read and cache commit on the same side of a workspace edit.
    snapshot_lock: tokio::sync::Mutex<()>,
    usage_lock: tokio::sync::Mutex<()>,
    sent_observations: Mutex<HashMap<String, Vec<u8>>>,
}

impl TeamSync {
    pub fn new(directory: &Path) -> Self {
        let config = std::fs::read_to_string(directory.join("team-config.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<TeamConfig>(&text).ok())
            .unwrap_or_default();
        Self {
            metrics: Default::default(),
            desktop_id: Default::default(),
            remote_desktop: Default::default(),
            data_dir: directory.to_owned(),
            config: Mutex::new(config),
            status: Mutex::new(TeamStatus::default()),
            state: Mutex::new(secrets::TeamState::default()),
            secrets: Mutex::new(None),
            state_key: Mutex::new(None),
            accounts: Mutex::new(Vec::new()),
            events: Mutex::new(VecDeque::new()),
            conflicts: Mutex::new(HashMap::new()),
            epoch: tokio::sync::watch::channel(0).0,
            dirty: AtomicBool::new(false),
            generation: Mutex::new(None),
            request: AtomicBool::new(false),
            manual_sync: Mutex::default(),
            storage_failed: AtomicBool::new(false),
            snapshot_lock: tokio::sync::Mutex::new(()),
            usage_lock: tokio::sync::Mutex::new(()),
            sent_observations: Mutex::default(),
        }
    }

    fn config_path(&self) -> PathBuf {
        self.data_dir.join("team-config.json")
    }

    fn secrets_path(&self) -> PathBuf {
        self.data_dir.join("team-secrets.cache")
    }

    fn batch_path(&self) -> PathBuf {
        self.data_dir.join("team-save.pending")
    }

    fn check_storage(&self) -> Result<(), String> {
        if self.storage_failed.load(Ordering::Relaxed) {
            return Err(
                "团队同步文件保存或恢复失败，已暂停同步。请检查磁盘后锁定并重新解锁。".into(),
            );
        }
        Ok(())
    }

    fn storage_error(&self, error: String) -> String {
        self.storage_failed.store(true, Ordering::Relaxed);
        self.invalidate();
        self.set_error(format!("团队同步已暂停，请检查磁盘后重新解锁。{error}"));
        error
    }

    fn state_path(&self) -> PathBuf {
        self.data_dir.join("team-state.cache")
    }

    pub fn config(&self) -> TeamConfig {
        self.config
            .lock()
            .map(|config| config.clone())
            .unwrap_or_default()
    }

    // Mutations under AppState::guard invalidate pending network responses.
    pub(crate) fn invalidate(&self) {
        self.epoch.send_modify(|n| *n = n.wrapping_add(1));
        if let Ok(mut pending) = self.manual_sync.lock() {
            pending.clear();
        }
        if let Ok(mut status) = self.status.lock() {
            status.streaming = false;
        }
    }

    pub fn account_changed(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    pub fn request_sync(&self) {
        self.request.store(true, Ordering::Relaxed);
    }

    pub(crate) fn take_request(&self) -> bool {
        self.request.swap(false, Ordering::Relaxed)
    }

    pub fn view(&self) -> TeamView {
        let config = self.config();
        let status = self
            .status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default();
        let configured = self.configured(&config);
        let credentials_configured = self.team_key().is_some();
        let key_version = self
            .secrets
            .lock()
            .ok()
            .and_then(|secrets| secrets.as_ref().map(|secrets| secrets.key_version))
            .unwrap_or(1);
        let accounts = self
            .accounts
            .lock()
            .map(|accounts| accounts.clone())
            .unwrap_or_default();
        let events = self
            .events
            .lock()
            .map(|events| events.iter().cloned().collect())
            .unwrap_or_default();
        let mut conflicts: Vec<TeamConflict> = self
            .conflicts
            .lock()
            .map(|conflicts| conflicts.values().map(|state| state.view.clone()).collect())
            .unwrap_or_default();
        conflicts.sort_by(|left, right| left.label.cmp(&right.label));
        TeamView {
            workspace: status.workspace,
            diagnostics: self.metrics.snapshot(),
            upload_secrets: config.sends_secrets(),
            share_usage: config.share_usage,
            user_id: status.user_id,
            role: status.role,
            retry_at: status.retry_at,
            sync_ms: status.sync_ms,
            streaming: status.streaming,
            usage: status.usage,
            usage_supported: status.usage_supported,
            invites_supported: status.invites_supported,
            usage_links: self
                .state
                .lock()
                .map(|s| s.usage_links.clone())
                .unwrap_or_default(),
            enabled: config.enabled,
            configured,
            server_url: config.server_url,
            team_id: config.team_id,
            device_label: config.device_label,
            share_all: config.share_all,
            auto_import: config.auto_import,
            excluded: config.excluded,
            credentials_configured,
            key_version,
            connected: status.connected,
            last_sync_at: status.last_sync_at,
            last_error: status.last_error,
            team_name: status.team_name,
            user_name: status.user_name,
            accounts,
            events,
            conflicts,
        }
    }

    fn configured(&self, config: &TeamConfig) -> bool {
        !config.server_url.is_empty()
            && !config.team_id.is_empty()
            && self
                .secrets
                .lock()
                .ok()
                .and_then(|secrets| secrets.as_ref().map(|secrets| !secrets.token.is_empty()))
                .unwrap_or(false)
    }

    pub fn link_for(&self, local_id: Uuid) -> Option<TeamLinkView> {
        let config = self.config();
        if !config.enabled || config.excluded.contains(&local_id) || config.team_id.is_empty() {
            return None;
        }
        let remote_id = {
            let state = self.state.lock().ok()?;
            state.links.get(&local_id.to_string())?.remote_id.clone()
        };
        let accounts = self.accounts.lock().ok()?;
        let account = accounts.iter().find(|row| row.remote_id == remote_id)?;
        Some(TeamLinkView {
            remote_id: account.remote_id.clone(),
            label: account.label.clone(),
            plan: account.plan.clone(),
            owner: account.owner.clone(),
            revision: account.revision,
            has_secret: account.has_secret,
        })
    }

    pub fn load(&self, vault: &Vault, generation: u64) {
        let Ok(mut current) = self.generation.lock() else {
            return;
        };
        if *current == Some(generation) {
            return;
        }
        *current = Some(generation);
        drop(current);
        self.invalidate();

        self.storage_failed.store(false, Ordering::Relaxed);
        self.sent_observations
            .lock()
            .map(|mut map| map.clear())
            .ok();
        if let Err(error) = secrets::SaveBatch::recover(self, vault) {
            self.storage_error(error);
            return;
        }
        let Ok(secrets_key) = vault.subkey(b"account-desk-team-secrets-v1") else {
            return;
        };
        let Ok(state_key) = vault.subkey(b"account-desk-team-state-v1") else {
            return;
        };
        let config = self.config();
        if config.enabled {
            self.request_sync();
        }
        let secrets = secrets::read_secrets(&self.secrets_path(), &secrets_key).filter(|saved| {
            saved
                .endpoint
                .as_ref()
                .is_none_or(|(url, team)| url == &config.server_url && team == &config.team_id)
        });
        let state = secrets::read_state(&self.state_path(), &state_key);
        if state.is_none() && self.state_path().exists() && secrets.is_some() {
            self.storage_error("同步基线无法解密，请从备份恢复。".into());
            return;
        }
        let state = state.unwrap_or_default();
        if let Ok(mut slot) = self.secrets.lock() {
            *slot = secrets;
        }
        if let Ok(mut slot) = self.state.lock() {
            *slot = state;
        }
        if let Ok(mut slot) = self.state_key.lock() {
            *slot = Some(state_key);
        }
        if let Ok(mut status) = self.status.lock() {
            *status = TeamStatus::default();
        }
        if let Ok(mut accounts) = self.accounts.lock() {
            accounts.clear();
        }
        if let Ok(mut events) = self.events.lock() {
            events.clear();
        }
        if let Ok(mut conflicts) = self.conflicts.lock() {
            conflicts.clear();
        }
    }

    pub fn stop(&self) {
        if let Ok(mut remote) = self.remote_desktop.lock() {
            *remote = None;
        }
        if let Ok(mut id) = self.desktop_id.lock() {
            *id = None;
        }
        self.invalidate();
        self.dirty.store(false, Ordering::Release);
        if let Ok(mut generation) = self.generation.lock() {
            *generation = None;
        }
        if let Ok(mut secrets) = self.secrets.lock() {
            *secrets = None;
        }
        if let Ok(mut key) = self.state_key.lock() {
            *key = None;
        }
        if let Ok(mut state) = self.state.lock() {
            *state = secrets::TeamState::default();
        }
        if let Ok(mut status) = self.status.lock() {
            *status = TeamStatus::default();
        }
        if let Ok(mut accounts) = self.accounts.lock() {
            accounts.clear();
        }
        if let Ok(mut events) = self.events.lock() {
            events.clear();
        }
        if let Ok(mut conflicts) = self.conflicts.lock() {
            conflicts.clear();
        }
        self.sent_observations
            .lock()
            .map(|mut map| map.clear())
            .ok();
        self.request.store(false, Ordering::Relaxed);
    }

    pub(crate) fn token(&self) -> Option<Zeroizing<String>> {
        self.secrets
            .lock()
            .ok()
            .and_then(|secrets| secrets.as_ref().map(|secrets| secrets.token.clone()))
            .filter(|token| !token.is_empty())
    }

    pub(crate) fn team_key(&self) -> Option<TeamKey> {
        let secrets = self.secrets.lock().ok()?;
        let secrets = secrets.as_ref()?;
        if secrets.team_key.is_empty() {
            return None;
        }
        TeamKey::parse(&secrets.team_key, secrets.key_version).ok()
    }

    pub(crate) fn links(&self) -> std::collections::HashMap<String, secrets::RemoteLinkState> {
        self.state
            .lock()
            .map(|state| state.links.clone())
            .unwrap_or_default()
    }

    /// Persist the hold before replacing the vault. A crash between writes can
    /// require an extra comparison, but can never authorize a restored secret.
    pub(crate) fn guard_restore(
        &self,
        vault: &Vault,
        incoming: &[model::Account],
        generation: u64,
    ) -> Result<(), String> {
        self.load(vault, generation);
        self.check_storage()?;
        let mut state = self.state.lock().map_err(|_| "同步状态不可用。")?;
        let mut next = state.clone();
        let mut changed = !next.approved.is_empty();
        next.approved.clear();
        for account in incoming {
            let Some(link) = next.links.get_mut(&account.info.id.to_string()) else {
                continue;
            };
            if link.revision == 0 || link.restore_pending {
                continue;
            }
            let bundle = SecretBundle::from_account(account);
            if !bundle.matches_baseline(&bundle.fingerprint()?, &link.fingerprint) {
                link.restore_pending = true;
                changed = true;
            }
        }
        if changed {
            let key = self.state_key().ok_or("同步状态不可用，已取消恢复。")?;
            secrets::write_state(&self.state_path(), &key, &next)?;
            *state = next;
            self.invalidate();
        }
        Ok(())
    }

    pub(crate) fn record_link(
        &self,
        local_id: Uuid,
        remote_id: String,
        revision: u64,
        key_version: u32,
        identity_key: String,
        fingerprint: String,
    ) {
        if let Ok(mut state) = self.state.lock() {
            state.deleted.remove(&remote_id);
            state.links.insert(
                local_id.to_string(),
                secrets::RemoteLinkState {
                    remote_id,
                    revision,
                    key_version,
                    identity_key,
                    fingerprint,
                    restore_pending: false,
                    synced_at: model::now(),
                },
            );
        }
        self.persist_state();
    }

    pub(crate) fn deleted_remotes(&self) -> HashSet<String> {
        self.state
            .lock()
            .map(|state| state.deleted.clone())
            .unwrap_or_default()
    }

    pub(crate) fn mark_deleted(&self, remote_id: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.deleted.insert(remote_id.to_owned());
        }
        self.persist_state();
    }

    pub(crate) fn forget_remote(&self, remote_id: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.deleted.insert(remote_id.to_owned());
            state.usage_links.retain(|_, remote| remote != remote_id);
        }
        if let Ok(mut cache) = self.accounts.lock() {
            cache.retain(|account| account.remote_id != remote_id);
        }
        if let Ok(mut conflicts) = self.conflicts.lock() {
            conflicts.retain(|_, state| state.remote.remote_id != remote_id);
        }
        self.persist_state();
    }

    pub(crate) fn state_key(&self) -> Option<Zeroizing<[u8; 32]>> {
        self.state_key.lock().ok().and_then(|key| key.clone())
    }

    pub(crate) fn last_event_id(&self) -> i64 {
        self.state
            .lock()
            .map(|state| state.last_event_id)
            .unwrap_or(0)
    }

    pub(crate) fn accounts_snapshot(&self) -> Vec<AccountView> {
        self.accounts
            .lock()
            .map(|accounts| accounts.clone())
            .unwrap_or_default()
    }

    pub(crate) fn record_conflict(&self, local_id: Uuid, remote: AccountView, reason: &str) {
        if let Ok(mut conflicts) = self.conflicts.lock() {
            let resolution = conflicts
                .get(&local_id)
                .filter(|prior| {
                    prior.remote.remote_id == remote.remote_id
                        && prior.remote.revision == remote.revision
                        && prior.remote.key_version == remote.key_version
                })
                .and_then(|prior| prior.view.resolution.clone());
            conflicts.insert(
                local_id,
                ConflictState {
                    view: TeamConflict {
                        local_id,
                        remote_id: remote.remote_id.clone(),
                        label: remote.label.clone(),
                        reason: reason.to_owned(),
                        remote_revision: remote.revision,
                        remote_key_version: remote.key_version,
                        resolution,
                    },
                    remote,
                },
            );
        }
    }

    pub(crate) fn clear_conflict(&self, local_id: Uuid) {
        if let Ok(mut conflicts) = self.conflicts.lock() {
            conflicts.remove(&local_id);
        }
    }

    pub(crate) fn clear_conflicts(&self) {
        if let Ok(mut conflicts) = self.conflicts.lock() {
            conflicts.clear();
        }
    }

    pub(crate) fn prune_conflicts(&self, remote_ids: &HashSet<String>) {
        if let Ok(mut conflicts) = self.conflicts.lock() {
            conflicts.retain(|_, state| remote_ids.contains(&state.remote.remote_id));
        }
    }

    pub(crate) fn conflict_remote(&self, local_id: Uuid) -> Option<AccountView> {
        self.conflicts
            .lock()
            .ok()?
            .get(&local_id)
            .map(|state| state.remote.clone())
    }

    fn force_local(&self, local_id: Uuid, key_version: u32) -> Result<(), String> {
        let mut conflicts = self.conflicts.lock().map_err(|_| "无法读取团队冲突。")?;
        let conflict = conflicts
            .get_mut(&local_id)
            .ok_or("冲突已不存在，请重新同步。")?;
        // Upload-only clients know the remote key version without downloading the bundle.
        if let Some(remote) = conflict.remote.key_version.filter(|v| *v > key_version) {
            return Err(format!(
                "团队密钥已更新至 v{remote}，本机为 v{key_version}。请在设置中更新团队密钥和版本后重试。"
            ));
        }
        conflict.view.resolution = Some("local".into());
        Ok(())
    }

    pub(crate) fn unforce_local(&self, local_id: Uuid) {
        if let Ok(mut conflicts) = self.conflicts.lock() {
            if let Some(conflict) = conflicts.get_mut(&local_id) {
                conflict.view.resolution = None;
            }
        }
    }

    pub(crate) fn cache_account(&self, mut account: AccountView) {
        account.secret = None;
        if let Ok(mut cache) = self.accounts.lock() {
            if let Some(existing) = cache
                .iter_mut()
                .find(|row| row.remote_id == account.remote_id)
            {
                *existing = account;
            } else {
                cache.push(account);
            }
        }
    }

    pub(crate) fn replace_accounts(&self, mut rows: Vec<AccountView>) {
        for row in &mut rows {
            row.secret = None;
        }
        if let Ok(mut cache) = self.accounts.lock() {
            *cache = rows;
        }
    }

    pub(crate) fn apply_poll(
        &self,
        events: Vec<EventView>,
        accounts: Vec<AccountView>,
        info: Option<TeamInfo>,
    ) {
        let floor = info.as_ref().map_or(0, |i| i.event_floor);
        let modern = info.as_ref().is_some_and(|i| i.workspace.is_object());
        if let Some(info) = info {
            self.set_team_info(&info);
        }
        if let Ok(mut ring) = self.events.lock() {
            for event in events.iter().cloned() {
                ring.push_back(event);
            }
            while ring.len() > TEAM_EVENT_LIMIT {
                ring.pop_front();
            }
        }
        let live: HashSet<String> = accounts
            .iter()
            .map(|account| account.remote_id.clone())
            .collect();
        if modern {
            if let Ok(mut ring) = self.events.lock() {
                ring.retain(|event| event.account_id.as_ref().is_none_or(|id| live.contains(id)));
            }
        }
        let redirects: HashMap<String, String> = accounts
            .iter()
            .flat_map(|row| {
                row.previous_ids
                    .iter()
                    .map(|old| (old.clone(), row.remote_id.clone()))
            })
            .collect();
        let deleted_events: Vec<String> = events
            .iter()
            .filter(|event| event.kind == "account.deleted")
            .filter_map(|event| event.account_id.clone())
            .collect();
        if let Ok(mut cache) = self.accounts.lock() {
            *cache = accounts
                .into_iter()
                .map(|mut account| {
                    account.secret = None;
                    account
                })
                .collect();
        }
        let last_event_id = events.iter().map(|event| event.id).max();
        let now = model::now();
        if let Ok(mut state) = self.state.lock() {
            state.last_event_id = state.last_event_id.max(floor);
            if let Some(id) = last_event_id {
                state.last_event_id = state.last_event_id.max(id);
            }
            // An ACL can temporarily hide a row. Restore the association
            // when a later authorized snapshot contains the same remote ID.
            state.deleted.retain(|remote| !live.contains(remote));
            state.deleted.extend(
                deleted_events
                    .into_iter()
                    .filter(|remote| !live.contains(remote)),
            );
            for remote in state.usage_links.values_mut() {
                if let Some(target) = redirects.get(remote) {
                    remote.clone_from(target);
                }
            }
            // A status alias must never become a credential baseline.
            state.links.retain(|_, link| {
                link.revision != 0
                    || !link.fingerprint.is_empty()
                    || link.restore_pending
                    || !redirects.contains_key(&link.remote_id)
            });
            let missing: Vec<String> = state
                .links
                .values()
                .filter(|link| !live.contains(&link.remote_id))
                .map(|link| link.remote_id.clone())
                .collect();
            state.deleted.extend(missing);
            state.usage_links.retain(|_, remote| live.contains(remote));
            state.last_sync_at = Some(now);
        }
        if let Ok(mut status) = self.status.lock() {
            status.connected = true;
            status.last_sync_at = Some(now);
            status.last_error = None;
        }
        self.persist_state();
    }

    pub(crate) fn set_error(&self, error: impl Into<String>) {
        if let Ok(mut status) = self.status.lock() {
            status.connected = false;
            status.retry_at = None;
            status.last_error = Some(error.into());
        }
    }

    pub(crate) fn set_notice(&self, notice: impl Into<String>) {
        if let Ok(mut status) = self.status.lock() {
            status.last_error = Some(notice.into());
        }
    }

    pub(crate) fn set_team_info(&self, info: &TeamInfo) {
        if matches!(info.role.as_str(), "viewer" | "operator") {
            self.clear_conflicts();
        }
        if let Ok(mut status) = self.status.lock() {
            status.workspace = info.workspace.clone();
            status.team_name = Some(info.team_name.clone());
            status.user_name = Some(info.user_name.clone());
            status.user_id = Some(info.user_id.clone());
            status.role = info.role.clone();
            status.usage_supported = info.capabilities.iter().any(|v| v == "memberUsageV1");
            status.invites_supported = info.capabilities.iter().any(|v| v == "teamInvitesV1");
            status.usage = info.usage.clone();
        }
    }

    pub(crate) fn mark_connected(&self) {
        if let Ok(mut status) = self.status.lock() {
            status.connected = true;
            status.last_sync_at = Some(model::now());
            status.last_error = None;
        }
    }

    fn persist_state(&self) {
        let Some(key) = self.state_key() else {
            return;
        };
        let state = match self.state.lock() {
            Ok(state) => state.clone(),
            Err(_) => return,
        };
        if let Err(error) = secrets::write_state(&self.state_path(), &key, &state) {
            self.storage_error(error);
        }
    }

    pub fn save_config(&self, input: TeamConfigInput, vault: &Vault) -> Result<TeamView, String> {
        self.check_storage()?;
        let server_url = normalize_server_url(&input.server_url)?;
        let team_id_input = input.team_id.trim();
        let team_id = if team_id_input.is_empty() {
            String::new()
        } else {
            Uuid::parse_str(team_id_input)
                .map_err(|_| "团队 ID 必须是 UUID。".to_string())?
                .to_string()
        };
        let device_label = {
            let value = input.device_label.trim();
            if value.is_empty() {
                "Windows".into()
            } else if value.chars().count() > 80 || value.chars().any(char::is_control) {
                return Err("设备名称最多 80 个字符。".into());
            } else {
                value.to_owned()
            }
        };
        let excluded: Vec<Uuid> = input
            .excluded
            .into_iter()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let current = self.config();
        let current_secrets = self.secrets.lock().ok().and_then(|secrets| secrets.clone());
        let endpoint_changed = current.server_url != server_url || current.team_id != team_id;
        let existing_token = if endpoint_changed { None } else { self.token() };
        let token = match input.token {
            Some(value) if value.is_empty() => None,
            Some(value) => Some(Zeroizing::new(value.trim().to_owned())),
            None => existing_token,
        };
        let existing_team_key = current_secrets
            .as_ref()
            .map(|secrets| secrets.team_key.clone())
            .unwrap_or_default();
        let team_key = match input.team_key {
            Some(value) if value.trim().is_empty() => None,
            Some(value) => Some(Zeroizing::new(value.trim().to_owned())),
            None if !endpoint_changed && !existing_team_key.is_empty() => {
                Some(existing_team_key.clone())
            }
            None => None,
        };
        let key_version = input.key_version.unwrap_or_else(|| {
            current_secrets
                .as_ref()
                .map(|secrets| secrets.key_version)
                .unwrap_or(1)
        });
        if !(1..=1_000_000).contains(&key_version) {
            return Err("团队密钥版本必须在 1 到 1000000 之间。".into());
        }
        if let Some(encoded) = &team_key {
            TeamKey::parse(encoded, key_version)?;
        }
        let next_key = team_key.as_ref().map(|value| value.as_str()).unwrap_or("");
        let key_bytes_changed = existing_team_key.as_str() != next_key;
        let key_version_changed = current_secrets
            .as_ref()
            .map_or(1, |secrets| secrets.key_version)
            != key_version;
        if input.enabled {
            if server_url.is_empty() {
                return Err("请填写团队服务器地址。".into());
            }
            if team_id.is_empty() {
                return Err("请填写团队 ID。".into());
            }
            if token.as_ref().is_none_or(|value| value.is_empty()) {
                return Err("请填写团队访问令牌。".into());
            }
        }
        // Preferences can be saved without a key. A newly active direction requires consent.
        let upload_secrets = input.upload_secrets.unwrap_or(false);
        let send = input.share_all && upload_secrets;
        let new_scope = !current.enabled || endpoint_changed || key_bytes_changed;
        if input.enabled
            && team_key.is_some()
            && !input.credential_consent
            && ((send && (new_scope || !current.share_all || !current.sends_secrets()))
                || (input.auto_import && (new_scope || !current.auto_import)))
        {
            return Err("请先确认本次凭据共享范围。".into());
        }
        if endpoint_changed
            && input.enabled
            && team_key.is_none()
            && !existing_team_key.is_empty()
            && (send || input.auto_import)
        {
            return Err("更换团队后请填写新团队密钥，或先关闭凭据发送和自动导入。".into());
        }
        let token_changed = self.token().as_deref() != token.as_deref();
        let next = TeamConfig {
            enabled: input.enabled,
            server_url: server_url.clone(),
            team_id: team_id.clone(),
            device_label,
            share_all: input.share_all,
            auto_import: input.auto_import,
            upload_secrets: Some(upload_secrets),
            share_usage: input.share_usage,
            excluded,
        };
        let secrets = secrets::TeamSecrets {
            token: token.unwrap_or_default(),
            endpoint: Some((server_url, team_id)),
            team_key: team_key.unwrap_or_default(),
            key_version,
        };
        let reset_state = endpoint_changed || key_bytes_changed;
        let mut baseline = self.state.lock().map_err(|_| "同步状态不可用。")?.clone();
        if endpoint_changed || token_changed {
            baseline = secrets::TeamState::default();
        } else if key_bytes_changed {
            baseline.approved.clear();
            // Preserve stable resource IDs, revision baselines and tombstones.
            // New aliases are published only after the normal CAS checks.
            if !existing_team_key.is_empty()
                && !secrets.team_key.is_empty()
                && baseline
                    .links
                    .values()
                    .any(|link| link.revision > 0 && link.key_version >= key_version)
            {
                return Err("更换已同步的团队密钥时，请使用高于原密钥的版本号。".into());
            }
            if !secrets.team_key.is_empty() {
                for link in baseline.links.values_mut() {
                    link.identity_key.clear();
                }
            }
        }
        if token_changed || current.sends_secrets() != upload_secrets {
            baseline.approved.clear();
        }
        let batch = secrets::SaveBatch {
            config: next.clone(),
            secrets: secrets.clone(),
            state: baseline,
        };
        batch
            .save(self, vault)
            .map_err(|error| self.storage_error(error))?;
        self.sent_observations
            .lock()
            .map(|mut map| map.clear())
            .ok();
        self.invalidate();
        if let Ok(mut slot) = self.secrets.lock() {
            *slot = Some(secrets);
        }
        if let Ok(mut config) = self.config.lock() {
            *config = next;
        }
        if reset_state || token_changed || current.sends_secrets() != upload_secrets {
            if let Ok(mut slot) = self.state.lock() {
                *slot = batch.state;
            }
        }
        if !input.enabled || reset_state || token_changed {
            if let Ok(mut accounts) = self.accounts.lock() {
                accounts.clear();
            }
            if let Ok(mut events) = self.events.lock() {
                events.clear();
            }
            if let Ok(mut status) = self.status.lock() {
                *status = TeamStatus::default();
            }
        }
        // A version-only change preserves identity, deletion markers and the
        // last synchronized revision needed for optimistic concurrency.
        if !input.auto_import
            || !input.share_all
            || reset_state
            || key_version_changed
            || token_changed
            || !upload_secrets
        {
            self.clear_conflicts();
        }
        self.request_sync();
        Ok(self.view())
    }

    pub fn set_exclusion(&self, id: Uuid, excluded: bool) -> Result<TeamView, String> {
        self.check_storage()?;
        let mut config = self.config();
        if excluded {
            if !config.excluded.contains(&id) {
                config.excluded.push(id);
            }
        } else {
            config.excluded.retain(|value| *value != id);
        }
        let bytes =
            serde_json::to_vec_pretty(&config).map_err(|_| "无法保存团队设置。".to_string())?;
        crate::vault::write_atomic(&self.config_path(), &bytes)?;
        if let Ok(mut slot) = self.config.lock() {
            *slot = config;
        }
        self.invalidate();
        if excluded {
            if let Ok(mut saved) = self.state.lock() {
                saved.approved.remove(&id);
            }
            self.persist_state();
            self.clear_conflict(id);
        }
        self.request_sync();
        Ok(self.view())
    }

    pub(crate) fn shares(&self, accounts: &[model::Account]) -> Vec<Share> {
        let config = self.config();
        if !config.enabled || !config.share_all || config.team_id.is_empty() {
            return Vec::new();
        }
        let team_key = self.team_key();
        let existing: std::collections::HashMap<String, AccountView> = self
            .accounts_snapshot()
            .into_iter()
            .map(|account| (account.remote_id.clone(), account))
            .collect();
        let links = self.links();
        let deleted = self.deleted_remotes();
        let mut seen = HashSet::new();
        let mut shares = Vec::new();
        for account in accounts {
            if config.excluded.contains(&account.info.id) {
                continue;
            }
            let link = links.get(&account.info.id.to_string());
            let conflict = self.conflicts.lock().ok().and_then(|conflicts| {
                conflicts
                    .get(&account.info.id)
                    .map(|entry| (entry.view.clone(), entry.remote.identity_key.clone()))
            });
            let identity_key = conflict
                .as_ref()
                .and_then(|(_, identity)| identity.clone())
                .filter(|identity| !identity.is_empty())
                .or_else(|| {
                    link.map(|link| link.identity_key.clone())
                        .filter(|v| !v.is_empty())
                })
                .or_else(|| team_key.as_ref().map(|key| key.identity_key(account)));
            let matched = identity_key.as_ref().and_then(|key| {
                existing
                    .values()
                    .find(|a| a.identity_key.as_ref() == Some(key))
            });
            let local_remote = secrets::remote_id(&config.team_id, account.info.id);
            let legacy = existing.get(&local_remote).or_else(|| {
                existing
                    .values()
                    .find(|a| a.previous_ids.contains(&local_remote))
            });
            let remote_id = conflict
                .as_ref()
                .map(|(view, _)| view.remote_id.clone())
                .or_else(|| link.map(|link| link.remote_id.clone()))
                .filter(|remote_id| !remote_id.is_empty())
                .or_else(|| matched.map(|a| a.remote_id.clone()))
                .or_else(|| legacy.map(|a| a.remote_id.clone()))
                // New shares from the same export must converge even without a team key.
                .unwrap_or_else(|| local_remote.clone());
            let deleted_identity = || {
                identity_key.as_ref().is_some_and(|identity| {
                    deleted.contains(&secrets::remote_id_for_identity(&config.team_id, identity))
                })
            };
            if deleted.contains(&remote_id)
                || (!existing.contains_key(&remote_id) && deleted_identity())
                || !seen.insert(remote_id.clone())
            {
                continue;
            }
            let server = existing.get(&remote_id);
            // A restore hold survives restarts, lost responses and disabled imports.
            if link.is_some_and(|l| l.restore_pending) && conflict.is_none() {
                continue;
            }
            // Do not patch labels or plans from a version awaiting a decision.
            if let Some((view, _)) = &conflict {
                if view.resolution.as_deref() != Some("local")
                    || server.is_none_or(|row| row.revision != view.remote_revision)
                {
                    continue;
                }
            }
            let label = secrets::mask_email(&account.info.email);
            let account_plan = enum_key(&account.info.plan);
            // Only a real check for this email can supersede a teammate's quota.
            let observation = account
                .observation()
                .filter(|_| {
                    account
                        .link
                        .as_ref()
                        .is_none_or(|link| link.email.eq_ignore_ascii_case(&account.info.email))
                })
                .filter(|value| {
                    value.checked_at > 0
                        && !value.identity_unverified
                        && !matches!(value.state, model::ConnectionState::IdentityMismatch)
                })
                .map(|value| ObservationUpload {
                    account_id: remote_id.clone(),
                    observed_at: value.checked_at as i64,
                    plan: share_plan(account),
                    availability: enum_key(&account.info.availability),
                    state: enum_key(&value.state),
                    quota: value.quota.as_ref().and_then(convert_quota),
                    online_verified_at: value.online_verified_at.map(|value| value as i64),
                });
            // A UUID from an old export is enough to coordinate activity, not
            // to modify somebody else's encrypted account or its metadata.
            if conflict.is_none() && link.is_none() && matched.is_none() {
                if let Some(row) = legacy.filter(|row| {
                    row.has_secret || row.identity_key.is_some() || row.remote_id != local_remote
                }) {
                    shares.push(Share {
                        local_id: account.info.id,
                        remote_id,
                        label: row.label.clone(),
                        plan: row.plan.clone(),
                        identity_key: None,
                        secret: None,
                        observation,
                    });
                    continue;
                }
            }
            let secret = if config.sends_secrets() {
                match &team_key {
                    Some(key) => {
                        let bundle = SecretBundle::from_account(account);
                        let fingerprint = bundle.fingerprint().ok();
                        let action = match server {
                            None => Some((1u64, None)),
                            Some(row) if row.key_version.unwrap_or(0) > key.version => None,
                            Some(row) => {
                                let changed = link.is_some_and(|link| {
                                    row.revision == link.revision
                                        && (row.key_version.unwrap_or(0) < key.version
                                            || fingerprint.as_ref().is_some_and(|fp| {
                                                !bundle.matches_baseline(fp, &link.fingerprint)
                                            }))
                                });
                                (!row.has_secret || conflict.is_some() || changed)
                                    .then_some((row.revision + 1, Some(row.revision)))
                            }
                        };
                        match (action, fingerprint) {
                            (Some((next_revision, base_revision)), Some(fingerprint)) => key
                                .encrypt(&config.team_id, &remote_id, next_revision, &bundle)
                                .ok()
                                .map(|envelope| ShareSecret {
                                    envelope,
                                    base_revision,
                                    key_version: key.version,
                                    fingerprint,
                                }),
                            _ => None,
                        }
                    }
                    None => None,
                }
            } else {
                None
            };
            shares.push(Share {
                local_id: account.info.id,
                remote_id,
                label,
                plan: account_plan,
                identity_key,
                secret,
                observation,
            });
        }
        shares
    }

    pub async fn test_connection(input: TeamTestInput) -> Result<TeamInfo, String> {
        let server_url = normalize_server_url(&input.server_url)?;
        let team_id = Uuid::parse_str(input.team_id.trim())
            .map_err(|_| "团队 ID 必须是 UUID。".to_string())?
            .to_string();
        if input.token.is_empty() {
            return Err("请填写团队访问令牌。".into());
        }
        let client = http_client()?;
        let response = client
            .get(format!("{}/v1/team", server_url.trim_end_matches('/')))
            .bearer_auth(input.token.as_str())
            .send()
            .await
            .map_err(|error| format!("无法连接团队服务器: {error}"))?;
        if !response.status().is_success() {
            return Err(format!("团队服务器返回 {}", response.status()));
        }
        let body = response
            .text()
            .await
            .map_err(|_| "无法读取团队服务器响应。".to_string())?;
        let info: TeamInfo = serde_json::from_str(&body)
            .map_err(|_| "团队服务器返回了无法识别的数据。".to_string())?;
        if info.protocol_version != PROTOCOL_VERSION {
            return Err(format!(
                "协议版本不匹配：服务器 {}，客户端 {}。",
                info.protocol_version, PROTOCOL_VERSION
            ));
        }
        if info.team_id != team_id {
            return Err("访问令牌与团队 ID 不匹配。".into());
        }
        Ok(info)
    }
}

fn enum_key<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

fn share_plan(account: &model::Account) -> String {
    if let Some(observation) = account.observation() {
        if let Some(plan) = observation
            .plan
            .as_deref()
            .filter(|plan| !plan.is_empty() && !plan.eq_ignore_ascii_case("unknown"))
        {
            return plan.to_owned();
        }
    }
    enum_key(&account.info.plan)
}

fn convert_quota(quota: &crate::quota::Quota) -> Option<Quota> {
    serde_json::to_value(quota)
        .ok()
        .and_then(|value| serde_json::from_value(value).ok())
}

pub(crate) fn http_client() -> Result<reqwest::Client, String> {
    client_builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| "无法初始化团队同步网络。".to_string())
}

fn client_builder() -> reqwest::ClientBuilder {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "x-account-desk-workspace",
        reqwest::header::HeaderValue::from_static("1"),
    );
    headers.insert(
        "x-account-desk-aliases",
        reqwest::header::HeaderValue::from_static("1"),
    );
    #[allow(unused_mut)]
    let mut builder = reqwest::Client::builder()
        .default_headers(headers)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .user_agent(format!("AccountDesk/{}", env!("CARGO_PKG_VERSION")));
    #[cfg(test)]
    {
        builder = builder.no_proxy();
    }
    builder
}

fn normalize_server_url(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    let url = Url::parse(value).map_err(|_| "团队服务器地址无效。".to_string())?;
    if url.fragment().is_some()
        || url.query().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("团队服务器地址不能包含账号、查询参数或片段。".into());
    }
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err("团队服务器必须使用 HTTPS（本机测试可用 http://127.0.0.1）。".into());
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

pub async fn run(app: tauri::AppHandle) {
    sync::run(app).await;
}

#[tauri::command]
pub fn read_team(state: State<AppState>) -> Result<TeamView, String> {
    let mut inner = state.guard()?;
    inner.vault()?;
    Ok(state.team.view())
}

#[tauri::command]
pub fn save_team_config(
    state: State<AppState>,
    input: TeamConfigInput,
) -> Result<TeamView, String> {
    let mut inner = state.guard()?;
    inner.expire();
    let generation = inner.generation;
    let vault = inner.vault()?;
    state.team.load(vault, generation);
    let view = state.team.save_config(input, vault)?;
    vault.activity();
    Ok(view)
}

#[tauri::command]
pub async fn test_team_connection(input: TeamTestInput) -> Result<TeamInfo, String> {
    TeamSync::test_connection(input).await
}

#[tauri::command]
pub async fn sync_team_now(
    state: State<'_, AppState>,
    wait: Option<bool>,
) -> Result<TeamView, String> {
    if !wait.unwrap_or(false) {
        let mut inner = state.guard()?;
        inner.expire();
        inner.vault()?;
        state.team.request_sync();
        return Ok(state.team.view());
    }
    let session = sync::Session::start(&state)?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    {
        let _guard = session.guard(&state)?;
        state
            .team
            .manual_sync
            .lock()
            .map_err(|_| "无法请求团队同步。")?
            .push(sender);
    }
    let result = tokio::time::timeout(Duration::from_secs(60), receiver)
        .await
        .map_err(|_| "等待团队同步超时，请检查团队状态。")?
        .map_err(|_| "团队同步已中止，请检查登录和团队设置。")?;
    result?;
    let _guard = session.guard(&state)?;
    Ok(state.team.view())
}

#[tauri::command]
pub async fn update_team_display_name(
    state: State<'_, AppState>,
    name: String,
) -> Result<TeamView, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err("团队显示名需为 1-40 个字符且不能包含控制字符。".into());
    }
    let session = sync::Session::start(&state)?;
    session.verify().await?;
    session.check(&state)?;
    let base = &session.config.server_url;
    let request = UpdateProfileRequest {
        name: name.to_owned(),
    };
    let response = http_client()?
        .patch(format!("{base}/v1/me"))
        .bearer_auth(session.token.as_str())
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(serde_json::to_vec(&request).map_err(|_| "无法编码团队显示名请求。".to_string())?)
        .send()
        .await
        .map_err(|error| format!("更新团队显示名失败: {error}"))?;
    match response.status() {
        reqwest::StatusCode::OK => {}
        reqwest::StatusCode::UNAUTHORIZED => {
            return Err("团队访问令牌已失效，请在设置中重新填写。".into())
        }
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::METHOD_NOT_ALLOWED => {
            return Err("团队服务器不支持修改显示名，请先升级服务器。".into())
        }
        reqwest::StatusCode::BAD_REQUEST => {
            return Err("显示名不符合服务器要求，请检查长度和字符。".into())
        }
        status => return Err(format!("更新团队显示名失败: HTTP {status}")),
    }
    let body = response
        .text()
        .await
        .map_err(|_| "无法读取团队服务器响应。".to_string())?;
    let info: TeamInfo = serde_json::from_str(&body)
        .map_err(|_| "团队服务器返回了无法识别的成员信息。".to_string())?;
    if info.team_id != session.config.team_id || info.protocol_version != PROTOCOL_VERSION {
        return Err("访问令牌与团队 ID 不匹配。".into());
    }
    let _guard = session.guard(&state)?;
    state.team.invalidate();
    state.team.set_team_info(&info);
    state.team.mark_connected();
    state.team.request_sync();
    Ok(state.team.view())
}

#[tauri::command]
pub async fn delete_team_account(
    state: State<'_, AppState>,
    remote_id: String,
) -> Result<TeamView, String> {
    let remote_id = Uuid::parse_str(remote_id.trim())
        .map_err(|_| "共享账号 ID 无效。".to_string())?
        .to_string();
    let session = sync::Session::start(&state)?;
    session.verify().await?;
    session.check(&state)?;
    let base = &session.config.server_url;
    let response = http_client()?
        .delete(format!("{base}/v1/accounts/{remote_id}"))
        .bearer_auth(session.token.as_str())
        .send()
        .await
        .map_err(|error| format!("删除团队账号失败: {error}"))?;
    match response.status() {
        reqwest::StatusCode::NO_CONTENT | reqwest::StatusCode::OK => {}
        reqwest::StatusCode::NOT_FOUND => {}
        reqwest::StatusCode::UNAUTHORIZED => {
            return Err("团队访问令牌已失效，请在设置中重新填写。".into())
        }
        reqwest::StatusCode::FORBIDDEN => return Err("当前成员没有删除该共享账号的权限。".into()),
        status => return Err(format!("删除团队账号失败: HTTP {status}")),
    }
    let _guard = session.guard(&state)?;
    state.team.invalidate();
    state.team.forget_remote(&remote_id);
    state.team.request_sync();
    Ok(state.team.view())
}

#[tauri::command]
pub fn copy_team_key(app: tauri::AppHandle, value: String) -> Result<(), String> {
    let key = value.trim();
    TeamKey::parse(key, 1)?;
    crate::copy_and_clear(app, key)
}

#[tauri::command]
pub fn resolve_team_conflict(
    state: State<AppState>,
    id: Uuid,
    remote_id: String,
    remote_revision: u64,
    choice: String,
) -> Result<TeamView, String> {
    let mut inner = state.guard()?;
    inner.expire();
    let generation = inner.generation;
    let vault = inner.vault()?;
    state.team.load(vault, generation);
    let config = state.team.config();
    if !config.enabled || (!config.auto_import && choice != "local") {
        return Err("请先启用团队同步和自动导入完整账号。".into());
    }
    let remote = state
        .team
        .conflict_remote(id)
        .ok_or_else(|| "冲突已不存在，请先立即同步。".to_string())?;
    if remote.remote_id != remote_id || remote.revision != remote_revision {
        return Err("团队版本已更新，请核对最新冲突后重新选择。".into());
    }
    let key = state
        .team
        .team_key()
        .ok_or_else(|| "未配置团队密钥。".to_string())?;
    match choice.as_str() {
        "team" => {
            let envelope = remote
                .secret
                .as_ref()
                .ok_or_else(|| "团队账号缺少加密凭据。".to_string())?;
            let key_version = remote
                .key_version
                .ok_or_else(|| "团队账号缺少密钥版本。".to_string())?;
            let bundle = key.decrypt(
                &config.team_id,
                &remote.remote_id,
                remote.revision,
                key_version,
                envelope,
            )?;
            let mut book = vault.book.clone();
            let local = book
                .accounts
                .iter()
                .find(|account| account.info.id == id)
                .ok_or_else(|| "本地账号不存在。".to_string())?;
            let updated = bundle.to_account(local.info.number.clone(), Some(local))?;
            let fingerprint = SecretBundle::from_account(&updated)
                .fingerprint()
                .unwrap_or_default();
            let identity = remote
                .identity_key
                .clone()
                .unwrap_or_else(|| key.identity_key(&updated));
            if let Some(row) = book
                .accounts
                .iter_mut()
                .find(|account| account.info.id == id)
            {
                *row = updated;
            }
            vault.commit(&state.path, book)?;
            vault.activity();
            state.team.record_link(
                id,
                remote.remote_id,
                remote.revision,
                key_version,
                identity,
                fingerprint,
            );
            state.team.clear_conflict(id);
        }
        "local" => {
            if !config.share_all || !config.sends_secrets() {
                return Err("请先启用共享和凭据发送，再上传本地版本。".into());
            }
            state.team.force_local(id, key.version)?;
            state.team.request_sync();
        }
        _ => return Err("未知的冲突处理方式。".into()),
    }
    state.team.invalidate();
    Ok(state.team.view())
}

#[tauri::command]
pub fn set_team_exclusion(
    state: State<AppState>,
    id: Uuid,
    excluded: bool,
) -> Result<TeamView, String> {
    let mut inner = state.guard()?;
    inner.expire();
    let generation = inner.generation;
    let vault = inner.vault()?;
    state.team.load(vault, generation);
    let view = state.team.set_exclusion(id, excluded)?;
    vault.activity();
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_server_urls_and_rejects_insecure_remote_hosts() {
        assert_eq!(
            normalize_server_url("https://team.example.com/").unwrap(),
            "https://team.example.com"
        );
        assert_eq!(
            normalize_server_url("https://team.example.com/base/").unwrap(),
            "https://team.example.com/base"
        );
        assert_eq!(
            normalize_server_url("http://127.0.0.1:8787").unwrap(),
            "http://127.0.0.1:8787"
        );
        assert!(normalize_server_url("http://team.example.com").is_err());
        assert!(normalize_server_url("https://user:pass@team.example.com").is_err());
        assert!(normalize_server_url("https://team.example.com?x=1").is_err());
        assert!(normalize_server_url("not a url").is_err());
    }

    #[test]
    fn new_team_preferences_are_on_but_sync_stays_disabled() {
        let config = TeamConfig::default();
        assert!(!config.enabled);
        assert!(config.share_all && config.share_usage && config.auto_import);
        assert!(config.sends_secrets());
        assert!(config.excluded.is_empty());
        let input: TeamConfigInput = serde_json::from_str("{}").unwrap();
        assert!(input.share_all && input.share_usage && input.auto_import);
        assert!(!input.credential_consent);
    }

    #[test]
    fn saved_sharing_choices_survive_new_defaults() {
        let empty: TeamConfig = serde_json::from_str("{}").unwrap();
        assert!(!empty.auto_import && !empty.sends_secrets());
        let legacy: TeamConfig = serde_json::from_str(r#"{"autoImport":true}"#).unwrap();
        assert!(legacy.auto_import && legacy.sends_secrets());
        let saved: TeamConfig = serde_json::from_str(
            r#"{"shareAll":false,"shareUsage":false,"autoImport":false,"uploadSecrets":false}"#,
        )
        .unwrap();
        assert!(
            !saved.share_all && !saved.share_usage && !saved.auto_import && !saved.sends_secrets()
        );
    }
}
