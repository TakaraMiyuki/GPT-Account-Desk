use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;
use zeroize::Zeroizing;

const SECRETS_MAGIC: &[u8] = b"ACCOUNT-DESK-TEAM-SECRETS\x01";
const STATE_MAGIC: &[u8] = b"ACCOUNT-DESK-TEAM-STATE\x01";
const MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamSecrets {
    pub token: Zeroizing<String>,
    // Older sidecars did not record the destination.
    #[serde(default)]
    pub endpoint: Option<(String, String)>,
    #[serde(default)]
    pub team_key: Zeroizing<String>,
    #[serde(default = "default_key_version")]
    pub key_version: u32,
}

impl Default for TeamSecrets {
    fn default() -> Self {
        Self {
            token: Zeroizing::new(String::new()),
            endpoint: None,
            team_key: Zeroizing::new(String::new()),
            key_version: 1,
        }
    }
}

fn default_key_version() -> u32 {
    1
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLinkState {
    pub remote_id: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default = "default_key_version")]
    pub key_version: u32,
    #[serde(default)]
    pub identity_key: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub restore_pending: bool,
    #[serde(default)]
    pub synced_at: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamState {
    #[serde(default)]
    pub approved: std::collections::HashMap<Uuid, String>,
    #[serde(default)]
    pub last_event_id: i64,
    #[serde(default)]
    pub usage_links: std::collections::HashMap<Uuid, String>,
    #[serde(default)]
    pub last_sync_at: Option<u64>,
    #[serde(default)]
    pub links: std::collections::HashMap<String, RemoteLinkState>,
    #[serde(default)]
    pub deleted: std::collections::HashSet<String>,
}

const BATCH_MAGIC: &[u8] = b"ACCOUNT-DESK-TEAM-BATCH\x01";

#[derive(Serialize, Deserialize)]
pub(super) struct SaveBatch {
    pub config: super::TeamConfig,
    pub secrets: TeamSecrets,
    pub state: TeamState,
}

impl SaveBatch {
    pub fn save(&self, team: &super::TeamSync, vault: &crate::vault::Vault) -> Result<(), String> {
        let key = vault.subkey(b"account-desk-team-batch-v1")?;
        write(&team.batch_path(), BATCH_MAGIC, &key, self)?;
        self.finish(team, vault)
    }

    pub fn recover(team: &super::TeamSync, vault: &crate::vault::Vault) -> Result<(), String> {
        if !team
            .batch_path()
            .try_exists()
            .map_err(|_| "无法检查团队同步缓存状态。".to_string())?
        {
            return Ok(());
        }
        let key = vault.subkey(b"account-desk-team-batch-v1")?;
        let batch: Self = read(&team.batch_path(), BATCH_MAGIC, &key)
            .ok_or("无法恢复上次保存的团队设置，请检查账号库和同步文件。")?;
        batch.finish(team, vault)?;
        *team.config.lock().map_err(|_| "团队设置不可用。")? = batch.config;
        Ok(())
    }

    fn finish(&self, team: &super::TeamSync, vault: &crate::vault::Vault) -> Result<(), String> {
        let secrets_key = vault.subkey(b"account-desk-team-secrets-v1")?;
        let state_key = vault.subkey(b"account-desk-team-state-v1")?;
        let config = serde_json::to_vec_pretty(&self.config)
            .map_err(|_| "无法编码团队设置。".to_string())?;
        write_state(&team.state_path(), &state_key, &self.state)?;
        write_secrets(&team.secrets_path(), &secrets_key, &self.secrets)?;
        crate::vault::write_atomic(&team.config_path(), &config)?;
        crate::vault::remove_file_retry(&team.batch_path())
            .map_err(|_| "无法完成团队设置保存，请重试。".to_string())
    }
}

pub fn read_secrets(path: &Path, key: &[u8; 32]) -> Option<TeamSecrets> {
    read(path, SECRETS_MAGIC, key)
}

pub fn write_secrets(path: &Path, key: &[u8; 32], value: &TeamSecrets) -> Result<(), String> {
    write(path, SECRETS_MAGIC, key, value)
}

pub fn read_state(path: &Path, key: &[u8; 32]) -> Option<TeamState> {
    read(path, STATE_MAGIC, key)
}

pub fn write_state(path: &Path, key: &[u8; 32], value: &TeamState) -> Result<(), String> {
    write(path, STATE_MAGIC, key, value)
}

fn read<T: serde::de::DeserializeOwned>(path: &Path, magic: &[u8], key: &[u8; 32]) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < magic.len() + 12 + 16 || bytes.len() > MAX_BYTES || !bytes.starts_with(magic) {
        return None;
    }
    let nonce_start = magic.len();
    let nonce_end = nonce_start + 12;
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let clear = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(&bytes[nonce_start..nonce_end]),
                Payload {
                    msg: &bytes[nonce_end..],
                    aad: &bytes[..nonce_end],
                },
            )
            .ok()?,
    );
    serde_json::from_slice(&clear).ok()
}

fn write<T: serde::Serialize>(
    path: &Path,
    magic: &[u8],
    key: &[u8; 32],
    value: &T,
) -> Result<(), String> {
    let clear = Zeroizing::new(
        serde_json::to_vec(value).map_err(|_| "无法编码团队同步数据。".to_string())?,
    );
    if clear.len() + magic.len() + 12 + 16 > MAX_BYTES {
        return Err("团队同步数据超过大小上限。".into());
    }
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let mut bytes = Vec::with_capacity(magic.len() + 12 + clear.len() + 16);
    bytes.extend_from_slice(magic);
    bytes.extend_from_slice(&nonce);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "无法初始化团队同步密钥。")?;
    let encrypted = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &clear,
                aad: &bytes,
            },
        )
        .map_err(|_| "无法加密团队同步数据。")?;
    bytes.extend_from_slice(&encrypted);
    crate::vault::write_atomic(path, &bytes)
}

pub fn mask_email(email: &str) -> String {
    let Some((local, domain)) = email.split_once('@') else {
        return "***".into();
    };
    if domain.is_empty() {
        return "***".into();
    }
    let mut masked = String::new();
    if let Some(first) = local.chars().next() {
        masked.push(first);
    }
    masked.push_str("***@");
    masked.push_str(domain);
    masked.chars().take(80).collect()
}

pub fn remote_id(team_id: &str, local_id: Uuid) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("account-desk:{team_id}:{local_id}").as_bytes(),
    )
    .to_string()
}

pub fn remote_id_for_identity(team_id: &str, identity_key: &str) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("account-desk:{team_id}:{identity_key}").as_bytes(),
    )
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_email_without_leaving_the_local_part() {
        assert_eq!(mask_email("alice@example.com"), "a***@example.com");
        assert_eq!(mask_email("x@example.com"), "x***@example.com");
        assert_eq!(mask_email("not-an-email"), "***");
        assert_eq!(mask_email("@example.com"), "***@example.com");
    }

    #[test]
    fn remote_ids_are_stable_and_team_scoped() {
        let local = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
        let first = remote_id("00000000-0000-4000-8000-0000000000aa", local);
        let again = remote_id("00000000-0000-4000-8000-0000000000aa", local);
        let other_team = remote_id("00000000-0000-4000-8000-0000000000bb", local);
        assert_eq!(first, again);
        assert_ne!(first, other_team);
        assert!(Uuid::parse_str(&first).is_ok());
    }

    #[test]
    fn interrupted_save_is_replayed_only_by_its_vault() {
        let dir = tempfile::tempdir().unwrap();
        let team = crate::team::TeamSync::new(dir.path());
        let vault = crate::vault::Vault::new("test-passphrase").unwrap();
        let other = crate::vault::Vault::new("different-passphrase").unwrap();
        let batch = SaveBatch {
            config: crate::team::TeamConfig {
                team_id: "qa".into(),
                ..Default::default()
            },
            secrets: TeamSecrets {
                token: Zeroizing::new("qa-marker".into()),
                ..Default::default()
            },
            state: TeamState {
                last_event_id: 42,
                ..Default::default()
            },
        };
        let key = vault.subkey(b"account-desk-team-batch-v1").unwrap();
        write(&team.batch_path(), BATCH_MAGIC, &key, &batch).unwrap();
        assert!(SaveBatch::recover(&team, &other).is_err());
        assert!(team.batch_path().exists());
        SaveBatch::recover(&team, &vault).unwrap();
        assert!(!team.batch_path().exists());
        team.load(&vault, 1);
        assert_eq!(team.config().team_id, "qa");
        assert_eq!(team.token().unwrap().as_str(), "qa-marker");
        assert_eq!(team.last_event_id(), 42);
    }

    #[test]
    fn sealed_sidecars_roundtrip_and_reject_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team-secrets.cache");
        let key = [7u8; 32];
        let other = [8u8; 32];
        let secrets = TeamSecrets {
            token: Zeroizing::new("acb_test".into()),
            ..TeamSecrets::default()
        };
        write_secrets(&path, &key, &secrets).unwrap();
        let loaded = read_secrets(&path, &key).unwrap();
        assert_eq!(loaded.token.as_str(), "acb_test");
        assert!(read_secrets(&path, &other).is_none());
        assert!(read_state(&dir.path().join("missing.cache"), &key).is_none());

        let state_path = dir.path().join("team-state.cache");
        let state = TeamState {
            approved: Default::default(),
            usage_links: Default::default(),
            last_event_id: 42,
            last_sync_at: Some(100),
            links: std::collections::HashMap::new(),
            deleted: std::collections::HashSet::new(),
        };
        write_state(&state_path, &key, &state).unwrap();
        let loaded = read_state(&state_path, &key).unwrap();
        assert_eq!(loaded.last_event_id, 42);
        assert_eq!(loaded.last_sync_at, Some(100));
    }
}
