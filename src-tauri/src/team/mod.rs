mod crypto;
mod protocol;
mod secrets;
mod sync;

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
    pub auto_import: bool,
    pub excluded: Vec<Uuid>,
}

impl Default for TeamConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server_url: String::new(),
            team_id: String::new(),
            device_label: "Windows".into(),
            share_all: true,
            auto_import: false,
            excluded: Vec::new(),
        }
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamStatus {
    pub connected: bool,
    pub last_sync_at: Option<u64>,
    pub last_error: Option<String>,
    pub team_name: Option<String>,
    pub user_name: Option<String>,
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
    pub resolution: Option<String>,
}

struct ConflictState {
    view: TeamConflict,
    remote: AccountView,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamView {
    pub enabled: bool,
    pub configured: bool,
    pub server_url: String,
    pub team_id: String,
    pub device_label: String,
    pub share_all: bool,
    pub auto_import: bool,
    pub excluded: Vec<Uuid>,
    pub credentials_configured: bool,
    pub key_version: u32,
    pub connected: bool,
    pub last_sync_at: Option<u64>,
    pub last_error: Option<String>,
    pub team_name: Option<String>,
    pub user_name: Option<String>,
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
    #[serde(default = "default_share_all")]
    pub share_all: bool,
    #[serde(default)]
    pub auto_import: bool,
    #[serde(default)]
    pub excluded: Vec<Uuid>,
    #[serde(default)]
    pub token: Option<Zeroizing<String>>,
    #[serde(default)]
    pub team_key: Option<Zeroizing<String>>,
    #[serde(default)]
    pub key_version: Option<u32>,
}

fn default_share_all() -> bool {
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
    pub observation: ObservationUpload,
}

pub(crate) struct ShareSecret {
    pub envelope: SecretEnvelope,
    pub base_revision: Option<u64>,
    pub key_version: u32,
    pub fingerprint: String,
}

pub struct TeamSync {
    data_dir: PathBuf,
    config: Mutex<TeamConfig>,
    status: Mutex<TeamStatus>,
    state: Mutex<secrets::TeamState>,
    secrets: Mutex<Option<secrets::TeamSecrets>>,
    state_key: Mutex<Option<Zeroizing<[u8; 32]>>>,
    accounts: Mutex<Vec<AccountView>>,
    events: Mutex<VecDeque<EventView>>,
    conflicts: Mutex<HashMap<Uuid, ConflictState>>,
    forced: Mutex<HashSet<Uuid>>,
    generation: Mutex<Option<u64>>,
    request: AtomicBool,
}

impl TeamSync {
    pub fn new(directory: &Path) -> Self {
        let config = std::fs::read_to_string(directory.join("team-config.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<TeamConfig>(&text).ok())
            .unwrap_or_default();
        Self {
            data_dir: directory.to_owned(),
            config: Mutex::new(config),
            status: Mutex::new(TeamStatus::default()),
            state: Mutex::new(secrets::TeamState::default()),
            secrets: Mutex::new(None),
            state_key: Mutex::new(None),
            accounts: Mutex::new(Vec::new()),
            events: Mutex::new(VecDeque::new()),
            conflicts: Mutex::new(HashMap::new()),
            forced: Mutex::new(HashSet::new()),
            generation: Mutex::new(None),
            request: AtomicBool::new(false),
        }
    }

    fn config_path(&self) -> PathBuf {
        self.data_dir.join("team-config.json")
    }

    fn secrets_path(&self) -> PathBuf {
        self.data_dir.join("team-secrets.cache")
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

    pub fn enabled(&self) -> bool {
        self.config().enabled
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
        let forced = self.forced_snapshot();
        let mut conflicts: Vec<TeamConflict> = self
            .conflicts
            .lock()
            .map(|conflicts| {
                conflicts
                    .values()
                    .map(|state| {
                        let mut view = state.view.clone();
                        if forced.contains(&view.local_id) {
                            view.resolution = Some("local".into());
                        }
                        view
                    })
                    .collect()
            })
            .unwrap_or_default();
        conflicts.sort_by(|left, right| left.label.cmp(&right.label));
        TeamView {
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

        let Ok(secrets_key) = vault.subkey(b"account-desk-team-secrets-v1") else {
            return;
        };
        let Ok(state_key) = vault.subkey(b"account-desk-team-state-v1") else {
            return;
        };
        let secrets = secrets::read_secrets(&self.secrets_path(), &secrets_key);
        let state = secrets::read_state(&self.state_path(), &state_key).unwrap_or_default();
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
        if let Ok(mut forced) = self.forced.lock() {
            forced.clear();
        }
    }

    pub fn stop(&self) {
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
        if let Ok(mut forced) = self.forced.lock() {
            forced.clear();
        }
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
            conflicts.insert(
                local_id,
                ConflictState {
                    view: TeamConflict {
                        local_id,
                        remote_id: remote.remote_id.clone(),
                        label: remote.label.clone(),
                        reason: reason.to_owned(),
                        remote_revision: remote.revision,
                        resolution: None,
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
        if let Ok(mut forced) = self.forced.lock() {
            forced.clear();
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

    pub(crate) fn force_local(&self, local_id: Uuid) {
        if let Ok(mut forced) = self.forced.lock() {
            forced.insert(local_id);
        }
    }

    pub(crate) fn unforce_local(&self, local_id: Uuid) {
        if let Ok(mut forced) = self.forced.lock() {
            forced.remove(&local_id);
        }
    }

    fn forced_snapshot(&self) -> HashSet<Uuid> {
        self.forced
            .lock()
            .map(|forced| forced.clone())
            .unwrap_or_default()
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

    pub(crate) fn apply_poll(
        &self,
        events: Vec<EventView>,
        accounts: Vec<AccountView>,
        info: Option<TeamInfo>,
    ) {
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
            if let Some(id) = last_event_id {
                state.last_event_id = state.last_event_id.max(id);
            }
            state.deleted.extend(deleted_events);
            let missing: Vec<String> = state
                .links
                .values()
                .filter(|link| !live.contains(&link.remote_id))
                .map(|link| link.remote_id.clone())
                .collect();
            state.deleted.extend(missing);
            state.last_sync_at = Some(now);
        }
        if let Ok(mut status) = self.status.lock() {
            status.connected = true;
            status.last_sync_at = Some(now);
            status.last_error = None;
            if let Some(info) = info {
                status.team_name = Some(info.team_name);
                status.user_name = Some(info.user_name);
            }
        }
        self.persist_state();
    }

    pub(crate) fn set_error(&self, error: impl Into<String>) {
        if let Ok(mut status) = self.status.lock() {
            status.connected = false;
            status.last_error = Some(error.into());
        }
    }

    pub(crate) fn set_notice(&self, notice: impl Into<String>) {
        if let Ok(mut status) = self.status.lock() {
            status.last_error = Some(notice.into());
        }
    }

    pub(crate) fn set_team_info(&self, info: &TeamInfo) {
        if let Ok(mut status) = self.status.lock() {
            status.team_name = Some(info.team_name.clone());
            status.user_name = Some(info.user_name.clone());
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
            eprintln!("团队同步状态写入失败: {error}");
        }
    }

    pub fn save_config(&self, input: TeamConfigInput, vault: &Vault) -> Result<TeamView, String> {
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
        let existing_token = self.token();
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
            None if !existing_team_key.is_empty() => Some(existing_team_key.clone()),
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
        if input.auto_import && !input.enabled {
            return Err("自动导入完整账号需要先启用团队同步。".into());
        }
        if input.auto_import && team_key.is_none() {
            return Err("启用自动导入完整账号需要团队密钥。".into());
        }
        let endpoint_changed = current.server_url != server_url || current.team_id != team_id;
        let next = TeamConfig {
            enabled: input.enabled,
            server_url: server_url.clone(),
            team_id: team_id.clone(),
            device_label,
            share_all: input.share_all,
            auto_import: input.auto_import,
            excluded: excluded.clone(),
        };
        let bytes =
            serde_json::to_vec_pretty(&next).map_err(|_| "无法保存团队设置。".to_string())?;
        crate::vault::write_atomic(&self.config_path(), &bytes)?;

        let secrets_key = vault.subkey(b"account-desk-team-secrets-v1")?;
        let secrets = secrets::TeamSecrets {
            token: token.unwrap_or_default(),
            team_key: team_key.unwrap_or_default(),
            key_version,
        };
        if secrets.token.is_empty() && secrets.team_key.is_empty() {
            let _ = std::fs::remove_file(self.secrets_path());
            if let Ok(mut slot) = self.secrets.lock() {
                *slot = None;
            }
        } else {
            secrets::write_secrets(&self.secrets_path(), &secrets_key, &secrets)?;
            if let Ok(mut slot) = self.secrets.lock() {
                *slot = Some(secrets);
            }
        }
        if let Ok(mut config) = self.config.lock() {
            *config = next;
        }
        if endpoint_changed || key_bytes_changed {
            let state = secrets::TeamState::default();
            let state_key = vault.subkey(b"account-desk-team-state-v1")?;
            secrets::write_state(&self.state_path(), &state_key, &state)?;
            if let Ok(mut slot) = self.state.lock() {
                *slot = state;
            }
            if let Ok(mut accounts) = self.accounts.lock() {
                accounts.clear();
            }
            if let Ok(mut events) = self.events.lock() {
                events.clear();
            }
            if let Ok(mut status) = self.status.lock() {
                *status = TeamStatus::default();
            }
        } else if key_version_changed {
            // Keep the account snapshot so the next upload can re-encrypt at
            // the server's current revision; old links used the old version.
            if let Ok(mut slot) = self.state.lock() {
                slot.links.clear();
            }
            self.persist_state();
        }
        if !self.config().auto_import
            || endpoint_changed
            || key_bytes_changed
            || key_version_changed
        {
            self.clear_conflicts();
        }
        if endpoint_changed || key_bytes_changed {
            if let Ok(mut generation) = self.generation.lock() {
                *generation = None;
            }
        }
        self.request_sync();
        Ok(self.view())
    }

    pub fn set_exclusion(&self, id: Uuid, excluded: bool) -> Result<TeamView, String> {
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
        if excluded {
            self.clear_conflict(id);
            self.unforce_local(id);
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
        let forced = self.forced_snapshot();
        let mut seen = HashSet::new();
        let mut shares = Vec::new();
        for account in accounts {
            if config.excluded.contains(&account.info.id) {
                continue;
            }
            let link = links.get(&account.info.id.to_string());
            let identity_key = link
                .map(|link| link.identity_key.clone())
                .filter(|identity| !identity.is_empty())
                .or_else(|| team_key.as_ref().map(|key| key.identity_key(account)));
            let remote_id = link
                .map(|link| link.remote_id.clone())
                .filter(|remote_id| !remote_id.is_empty())
                .or_else(|| {
                    identity_key
                        .as_ref()
                        .map(|identity| secrets::remote_id_for_identity(&config.team_id, identity))
                })
                .unwrap_or_else(|| secrets::remote_id(&config.team_id, account.info.id));
            if deleted.contains(&remote_id) || !seen.insert(remote_id.clone()) {
                continue;
            }
            let label = secrets::mask_email(&account.info.email);
            let availability = enum_key(&account.info.availability);
            let account_plan = enum_key(&account.info.plan);
            let (state, observed_at, quota, online_verified_at) = match &account.link {
                Some(link) => {
                    let observation = &link.observation;
                    (
                        enum_key(&observation.state),
                        observation.checked_at as i64,
                        observation.quota.as_ref().and_then(convert_quota),
                        observation.online_verified_at.map(|value| value as i64),
                    )
                }
                None => ("unreachable".into(), model::now() as i64, None, None),
            };
            let observed_at = if observed_at > 0 {
                observed_at
            } else {
                model::now() as i64
            };
            let secret = if config.auto_import {
                match &team_key {
                    Some(key) => {
                        let bundle = SecretBundle::from_account(account);
                        let fingerprint = bundle.fingerprint().ok();
                        let server = existing.get(&remote_id);
                        let action = if forced.contains(&account.info.id) {
                            match server {
                                Some(server) => Some((server.revision + 1, Some(server.revision))),
                                None => Some((1u64, None)),
                            }
                        } else {
                            match (server, link) {
                                (Some(server), _) if !server.has_secret => {
                                    Some((server.revision + 1, Some(server.revision)))
                                }
                                (Some(server), _)
                                    if server.key_version.unwrap_or(0) < key.version =>
                                {
                                    Some((server.revision + 1, Some(server.revision)))
                                }
                                (None, _) => Some((1u64, None)),
                                (Some(server), Some(link)) if server.revision == link.revision => {
                                    if fingerprint
                                        .as_deref()
                                        .is_some_and(|fingerprint| fingerprint != link.fingerprint)
                                    {
                                        Some((link.revision + 1, Some(link.revision)))
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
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
                remote_id: remote_id.clone(),
                label,
                plan: account_plan,
                identity_key,
                secret,
                observation: ObservationUpload {
                    account_id: remote_id,
                    observed_at,
                    plan: share_plan(account),
                    availability,
                    state,
                    quota,
                    online_verified_at,
                },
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
    if let Some(link) = &account.link {
        if let Some(plan) = link
            .observation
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
    #[allow(unused_mut)]
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .user_agent(format!("AccountDesk/{}", env!("CARGO_PKG_VERSION")));
    #[cfg(test)]
    {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|_| "无法初始化团队同步网络。".to_string())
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
pub fn read_team(state: State<AppState>) -> TeamView {
    state.team.view()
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
pub fn sync_team_now(state: State<AppState>) -> Result<TeamView, String> {
    let mut inner = state.guard()?;
    inner.expire();
    inner.vault()?;
    state.team.request_sync();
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
    let (config, token) = {
        let mut inner = state.guard()?;
        inner.expire();
        let generation = inner.generation;
        let vault = inner.vault()?;
        state.team.load(vault, generation);
        let config = state.team.config();
        if !config.enabled {
            return Err("团队同步未启用。".into());
        }
        let token = state
            .team
            .token()
            .ok_or_else(|| "未配置团队访问令牌。".to_string())?;
        (config, token)
    };
    let base = normalize_server_url(&config.server_url)?;
    let request = UpdateProfileRequest {
        name: name.to_owned(),
    };
    let response = http_client()?
        .patch(format!("{base}/v1/me"))
        .bearer_auth(token.as_str())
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
    if info.team_id != config.team_id {
        return Err("访问令牌与团队 ID 不匹配。".into());
    }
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
    let (config, token) = {
        let mut inner = state.guard()?;
        inner.expire();
        let generation = inner.generation;
        let vault = inner.vault()?;
        state.team.load(vault, generation);
        let config = state.team.config();
        if !config.enabled {
            return Err("团队同步未启用。".into());
        }
        let token = state
            .team
            .token()
            .ok_or_else(|| "未配置团队访问令牌。".to_string())?;
        (config, token)
    };
    let base = normalize_server_url(&config.server_url)?;
    let response = http_client()?
        .delete(format!("{base}/v1/accounts/{remote_id}"))
        .bearer_auth(token.as_str())
        .send()
        .await
        .map_err(|error| format!("删除团队账号失败: {error}"))?;
    match response.status() {
        reqwest::StatusCode::NO_CONTENT | reqwest::StatusCode::OK => {}
        reqwest::StatusCode::NOT_FOUND => {}
        reqwest::StatusCode::UNAUTHORIZED => {
            return Err("团队访问令牌已失效，请在设置中重新填写。".into())
        }
        reqwest::StatusCode::FORBIDDEN => return Err("只有共享账号的创建者可以从团队删除。".into()),
        status => return Err(format!("删除团队账号失败: HTTP {status}")),
    }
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
    choice: String,
) -> Result<TeamView, String> {
    let mut inner = state.guard()?;
    inner.expire();
    let generation = inner.generation;
    let vault = inner.vault()?;
    state.team.load(vault, generation);
    let config = state.team.config();
    if !config.enabled || !config.auto_import {
        return Err("请先启用团队同步和自动导入完整账号。".into());
    }
    let remote = state
        .team
        .conflict_remote(id)
        .ok_or_else(|| "冲突已不存在，请先立即同步。".to_string())?;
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
            let mut input = bundle.to_input();
            input.number = local.info.number.clone();
            let updated = input.into_account(Some(local))?;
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
            state.team.unforce_local(id);
        }
        "local" => {
            state.team.force_local(id);
            state.team.request_sync();
        }
        _ => return Err("未知的冲突处理方式。".into()),
    }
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
    fn default_config_is_disabled_and_share_all() {
        let config = TeamConfig::default();
        assert!(!config.enabled);
        assert!(config.share_all);
        assert!(!config.auto_import);
        assert!(config.excluded.is_empty());
    }
}
