use crate::{model::Book, usage::Ledger};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::{rngs::OsRng, RngCore};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAGIC: &[u8] = b"ACCOUNT-DESK\x01";
const BACKUP_MAGIC: &[u8] = b"ACCOUNT-DESK\x02";
const MAX_BACKUP_BYTES: u64 = MAX_BYTES + MAX_USAGE_BYTES;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const HEADER: usize = MAGIC.len() + 16 + 12;
const USAGE_MAGIC: &[u8] = b"ACCOUNT-DESK-USAGE\x01";
const USAGE_HEADER: usize = USAGE_MAGIC.len() + 12;
const MAX_USAGE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const EDIT_CONFLICT: &str =
    "编辑期间账号已更新。请保留需要的修改，关闭编辑器后重新打开并核对。";

pub struct UsageCacheKey(Zeroizing<[u8; 32]>);

impl UsageCacheKey {
    pub fn read<T: serde::de::DeserializeOwned>(&self, path: &Path) -> Option<T> {
        let bytes = read_limited_raw(path, MAX_USAGE_BYTES).ok()?;
        if bytes.len() < USAGE_HEADER + 16
            || bytes.len() as u64 > MAX_USAGE_BYTES
            || !bytes.starts_with(USAGE_MAGIC)
        {
            return None;
        }
        let cipher = Aes256Gcm::new_from_slice(self.0.as_ref()).ok()?;
        let clear = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&bytes[USAGE_MAGIC.len()..USAGE_HEADER]),
                    Payload {
                        msg: &bytes[USAGE_HEADER..],
                        aad: &bytes[..USAGE_HEADER],
                    },
                )
                .ok()?,
        );
        serde_json::from_slice(&clear).ok()
    }

    pub fn write(&self, path: &Path, value: &impl serde::Serialize) -> Result<(), String> {
        let clear = Zeroizing::new(serde_json::to_vec(value).map_err(|_| "无法编码用量缓存。")?);
        if (USAGE_HEADER + clear.len() + 16) as u64 > MAX_USAGE_BYTES {
            return Err("用量缓存超过大小上限。".into());
        }
        let mut nonce = [0; 12];
        OsRng.fill_bytes(&mut nonce);
        let mut bytes = Vec::with_capacity(USAGE_HEADER + clear.len() + 16);
        bytes.extend_from_slice(USAGE_MAGIC);
        bytes.extend_from_slice(&nonce);
        let cipher =
            Aes256Gcm::new_from_slice(self.0.as_ref()).map_err(|_| "无法初始化用量缓存。")?;
        let encrypted = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &clear,
                    aad: &bytes,
                },
            )
            .map_err(|_| "无法加密用量缓存。")?;
        bytes.extend_from_slice(&encrypted);
        write_atomic(path, &bytes)
    }
}

pub struct Vault {
    pub book: Book,
    key: Zeroizing<[u8; 32]>,
    salt: [u8; 16],
    last_activity: Instant,
}

impl Vault {
    pub(crate) fn device_store(
        &self,
        path: &Path,
    ) -> Result<(UsageCacheKey, std::path::PathBuf), String> {
        let id = data_encoding::HEXLOWER.encode(&self.salt);
        Ok((
            UsageCacheKey(self.subkey(b"personal-devices-v1")?),
            path.with_file_name(format!("devices-{id}.cache")),
        ))
    }
    pub(crate) fn health_store(
        &self,
        path: &Path,
    ) -> Result<(UsageCacheKey, std::path::PathBuf), String> {
        let id = data_encoding::HEXLOWER.encode(&self.salt);
        Ok((
            UsageCacheKey(self.subkey(b"account-desk-health-v1")?),
            path.with_file_name(format!("health-{id}.cache")),
        ))
    }

    // Keep history separate from the disposable index, including when another
    // vault is opened in the same directory.
    pub fn ledger_store(&self, book: &Path) -> Result<(UsageCacheKey, std::path::PathBuf), String> {
        self.ledger_file(book, self.book.ledger_revision)
    }

    fn ledger_file(
        &self,
        book: &Path,
        revision: Option<uuid::Uuid>,
    ) -> Result<(UsageCacheKey, std::path::PathBuf), String> {
        let mut id = data_encoding::HEXLOWER.encode(&self.salt);
        if let Some(revision) = revision {
            id.push('-');
            id.push_str(&revision.simple().to_string());
        }
        let key = self.subkey(b"account-desk-consumption-ledger-v1")?;
        Ok((
            UsageCacheKey(key),
            book.with_file_name(format!("consumption-{id}.ledger")),
        ))
    }

    pub fn usage_cache_key(&self) -> UsageCacheKey {
        UsageCacheKey(self.key.clone())
    }

    /// Derive a purpose-specific subkey from the vault master key.
    pub fn subkey(&self, info: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
        let hkdf =
            hkdf::Hkdf::<sha2::Sha256>::new(Some(&b"account-desk-team"[..]), self.key.as_ref());
        let mut key = Zeroizing::new([0u8; 32]);
        hkdf.expand(info, &mut key[..])
            .map_err(|_| "无法派生团队子密钥。".to_string())?;
        Ok(key)
    }

    // A keyed token detects same-second edits (including password-only edits)
    // without exposing a reusable password hash or background-derived sync/Codex state.
    pub fn edit_version(&self, account: &crate::model::Account) -> Result<String, String> {
        use hmac::{Hmac, Mac};
        let key = self.subkey(b"account-desk-editor-v1")?;
        let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(key.as_ref())
            .map_err(|_| "无法生成编辑版本。")?;
        let mut info = account.info.clone();
        info.tracked_quota = None;
        info.team_fingerprint = None;
        info.team_subscription = None;
        let bytes = Zeroizing::new(
            serde_json::to_vec(&(info, &account.password, &account.totp))
                .map_err(|_| "无法读取账号版本。")?,
        );
        mac.update(&bytes);
        Ok(data_encoding::HEXLOWER.encode(&mac.finalize().into_bytes()))
    }

    // Core credential & identity token for long-running workflows (desktop switch,
    // quick switch, rebind) that should not abort when background sync updates notes/tags/plan.
    pub fn switch_version(&self, account: &crate::model::Account) -> Result<String, String> {
        use hmac::{Hmac, Mac};
        let key = self.subkey(b"account-desk-switch-v1")?;
        let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(key.as_ref())
            .map_err(|_| "无法生成编辑版本。")?;
        let bytes = Zeroizing::new(
            serde_json::to_vec(&(
                &account.info.email,
                &account.info.previous_email,
                account.info.availability,
                account.archived_at,
                &account.password,
                &account.totp,
            ))
            .map_err(|_| "无法读取账号版本。")?,
        );
        mac.update(&bytes);
        Ok(data_encoding::HEXLOWER.encode(&mac.finalize().into_bytes()))
    }

    pub fn check_edit_version(
        &self,
        account: &crate::model::Account,
        expected: Option<&str>,
    ) -> Result<(), String> {
        if Some(self.edit_version(account)?.as_str()) != expected {
            return Err(EDIT_CONFLICT.into());
        }
        Ok(())
    }

    pub fn new(password: &str) -> Result<Self, String> {
        if password.chars().count() < 12 || password.len() > 1024 {
            return Err("主密码至少需要 12 个字符，且不能超过 1024 字节。".into());
        }
        let mut salt = [0; 16];
        OsRng.fill_bytes(&mut salt);
        Ok(Self {
            book: Book::default(),
            key: derive_key(password, &salt)?,
            salt,
            last_activity: Instant::now(),
        })
    }

    pub fn from_file(path: &Path, password: &str) -> Result<Self, String> {
        let contents = read_file(path)?;
        if contents.len() < HEADER + 16 || !contents.starts_with(MAGIC) {
            return Err("文件格式无效，或版本暂不支持。".into());
        }
        let salt = contents[MAGIC.len()..MAGIC.len() + 16].try_into().unwrap();
        let key = derive_key(password, &salt)?;
        Self::decrypt(&contents, key)
    }

    // A portable v2 backup is a single authenticated (book, ledger) payload.
    // A v1 export is still an ordinary encrypted book with no bundled history.
    pub fn open_backup(path: &Path, password: &str) -> Result<(Self, Ledger), String> {
        let contents = read_limited(path, MAX_BACKUP_BYTES)?;
        if contents.len() < HEADER + 16
            || !(contents.starts_with(BACKUP_MAGIC)
                || (contents.starts_with(MAGIC) && contents.len() as u64 <= MAX_BYTES))
        {
            return Err("备份格式无效，或版本暂不支持。".into());
        }
        let salt = contents[MAGIC.len()..MAGIC.len() + 16].try_into().unwrap();
        let key = derive_key(password, &salt)?;
        let (mut vault, ledger) = Self::decode(&contents, key)?;
        vault.book.ledger_revision = None;
        Ok((vault, ledger))
    }

    pub fn from_device(path: &Path, token: &Path) -> Result<Self, String> {
        Self::decrypt(&read_file(path)?, crate::device::load(token)?)
    }

    pub fn remember_device(&self, path: &Path) -> Result<(), String> {
        crate::device::remember(path, &self.key)
    }

    fn decrypt(contents: &[u8], key: Zeroizing<[u8; 32]>) -> Result<Self, String> {
        if contents.len() < HEADER + 16 || !contents.starts_with(MAGIC) {
            return Err("文件格式无效，或版本暂不支持。".into());
        }
        Self::decode(contents, key).map(|(vault, _)| vault)
    }

    fn decode(contents: &[u8], key: Zeroizing<[u8; 32]>) -> Result<(Self, Ledger), String> {
        let salt = contents[MAGIC.len()..MAGIC.len() + 16].try_into().unwrap();
        let cipher = Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| "无法初始化加密库。")?;
        let clear = Zeroizing::new(
            cipher
                .decrypt(
                    Nonce::from_slice(&contents[HEADER - 12..HEADER]),
                    Payload {
                        msg: &contents[HEADER..],
                        aad: &contents[..HEADER],
                    },
                )
                .map_err(|_| "主密码不正确，或文件已损坏。")?,
        );
        let (mut book, ledger): (Book, Ledger) = if contents.starts_with(BACKUP_MAGIC) {
            serde_json::from_slice(&clear).map_err(|_| "备份内的账号或账本无法读取。")?
        } else {
            (
                serde_json::from_slice(&clear).map_err(|_| "加密库内的资料无法读取。")?,
                Ledger::default(),
            )
        };
        book.settings.normalize_for_load();
        for account in &mut book.accounts {
            crate::ownership::migrate(account);
            crate::ownership::retain_usage_windows(account);
            let info = &mut account.info;
            let legacy_date = std::mem::take(&mut info.renewal_date);
            if info.subscription_purchase_date.is_empty() {
                info.subscription_purchase_date = legacy_date;
            }
        }
        Ok((
            Self {
                book,
                key,
                salt,
                last_activity: Instant::now(),
            },
            ledger,
        ))
    }

    fn encrypt(&self, book: &Book) -> Result<Vec<u8>, String> {
        self.seal(book, MAGIC, MAX_BYTES)
    }

    fn seal(
        &self,
        payload: &impl serde::Serialize,
        magic: &[u8],
        limit: u64,
    ) -> Result<Vec<u8>, String> {
        let clear = Zeroizing::new(serde_json::to_vec(payload).map_err(|_| "无法编码账号资料。")?);
        if (HEADER + clear.len() + 16) as u64 > limit {
            return Err("加密文件超过大小上限。".into());
        }
        let mut nonce = [0; 12];
        OsRng.fill_bytes(&mut nonce);
        let mut output = Vec::with_capacity(HEADER + clear.len() + 16);
        output.extend_from_slice(magic);
        output.extend_from_slice(&self.salt);
        output.extend_from_slice(&nonce);
        let cipher =
            Aes256Gcm::new_from_slice(self.key.as_ref()).map_err(|_| "无法初始化加密库。")?;
        let encrypted = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &clear,
                    aad: &output,
                },
            )
            .map_err(|_| "无法加密账号资料。")?;
        output.extend_from_slice(&encrypted);
        Ok(output)
    }

    pub fn write(&self, path: &Path, book: &Book) -> Result<(), String> {
        write_atomic(path, &self.encrypt(book)?)
    }

    pub fn export_backup(&self, live: &Path, path: &Path) -> Result<(), String> {
        let (key, file) = self.ledger_store(live)?;
        for protected in [live, file.as_path()] {
            if path
                .to_string_lossy()
                .eq_ignore_ascii_case(&protected.to_string_lossy())
                || fs::canonicalize(path)
                    .ok()
                    .zip(fs::canonicalize(protected).ok())
                    .is_some_and(|(a, b)| {
                        a.to_string_lossy()
                            .eq_ignore_ascii_case(&b.to_string_lossy())
                    })
            {
                return Err("请选择与当前账号库及消费账本不同的保存位置。".into());
            }
        }
        let ledger = Ledger::load(&key, &file)?;
        let mut backup = self.book.clone();
        backup.ledger_revision = None;
        for row in &mut backup.accounts {
            row.owner = None;
            row.link = None;
            row.desktop = None;
            row.desktop_windows.clear();
        }
        let bytes = self.seal(&(&backup, &ledger), BACKUP_MAGIC, MAX_BACKUP_BYTES)?;
        drop(backup);

        // Verify each account before replacing an existing backup, even if totals match.
        let (decoded, history) = Self::decode(&bytes, self.key.clone())?;
        if history != ledger {
            return Err("消费账本校验失败，未写入备份文件。".into());
        }
        let manual_state = |row: &crate::model::Account| {
            let info = &row.info;
            (
                info.id,
                info.availability,
                info.unavailable_since,
                info.freeze_until,
                info.plan,
                info.review_confirmed,
                info.verified_at,
                info.updated_at,
                row.archived_at,
                row.archive_reason.clone(),
            )
        };
        if decoded
            .book
            .accounts
            .iter()
            .any(|row| row.link.is_some() || row.desktop.is_some() || row.owner.is_some())
            || self.book.accounts.iter().map(manual_state).ne(decoded
                .book
                .accounts
                .iter()
                .map(manual_state))
        {
            return Err("账号备份校验失败，未写入备份文件。".into());
        }
        write_atomic(path, &bytes)
    }

    // Stage history first. Only the atomic replacement of the vault switches
    // readers to the new ledger. An interrupted restore keeps the old pair valid.
    pub fn restore_book(
        &mut self,
        path: &Path,
        mut book: Book,
        history: Ledger,
    ) -> Result<(), String> {
        book.ledger_revision = self.book.ledger_revision;
        if history.is_empty() {
            return self.commit(path, book);
        }
        let (key, original) = self.ledger_store(path)?;
        let mut merged = Ledger::load(&key, &original)?;
        if !merged.merge_backup(history) {
            return self.commit(path, book);
        }
        book.ledger_revision = Some(uuid::Uuid::new_v4());
        let (_, next) = self.ledger_file(path, book.ledger_revision)?;
        let bytes = self.encrypt(&book)?;
        key.write(&next, &merged)
            .map_err(|_| "合并后的消费账本无法保存，未替换本机账号库。")?;
        if let Err(error) = write_atomic(path, &bytes) {
            let _ = fs::remove_file(&next);
            return Err(error);
        }
        self.book = book;
        let _ = fs::remove_file(original);
        Ok(())
    }

    pub fn prepare_restore(&mut self, current: Option<&Self>) -> Result<(), String> {
        // Only local authorizations may come from the destination. Keep all manual fields from the backup.
        let mut linked: std::collections::HashMap<_, _> = current
            .into_iter()
            .flat_map(|vault| &vault.book.accounts)
            .filter_map(|old| {
                old.link
                    .as_ref()
                    .map(|link| (old.info.id, (&old.info.email, link)))
            })
            .collect();
        for row in &mut self.book.accounts {
            row.owner = current.and_then(|vault| {
                vault
                    .book
                    .accounts
                    .iter()
                    .find(|old| {
                        old.info.id == row.info.id
                            && old.info.email.eq_ignore_ascii_case(&row.info.email)
                    })
                    .and_then(|old| old.owner.clone())
            });
            row.link = None;
            row.desktop = None;
            row.desktop_windows.clear();
            if let Some((email, link)) = linked.get(&row.info.id) {
                if email.eq_ignore_ascii_case(&row.info.email) {
                    row.link = Some((*link).clone());
                    linked.remove(&row.info.id);
                }
            }
        }
        if !linked.is_empty() {
            return Err("该备份会覆盖已连接的账号。请先断开这些账号的 Codex 连接。".into());
        }
        Ok(())
    }

    pub fn commit(&mut self, path: &Path, book: Book) -> Result<(), String> {
        self.write(path, &book)?;
        self.book = book;
        Ok(())
    }

    pub fn activity(&mut self) {
        self.last_activity = Instant::now();
    }

    pub fn expired(&self) -> bool {
        let minutes = self.book.settings.lock_minutes;
        minutes != 0 && self.last_activity.elapsed() >= Duration::from_secs(u64::from(minutes) * 60)
    }
}

fn derive_key(password: &str, salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>, String> {
    if password.len() > 1024 {
        return Err("主密码不能超过 1024 字节。".into());
    }
    let params = Params::new(65_536, 3, 1, Some(32)).map_err(|_| "无法初始化密钥参数。")?;
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, key.as_mut())
        .map_err(|_| "无法派生加密密钥。")?;
    Ok(key)
}

pub fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    read_limited(path, MAX_BYTES)
}

pub(crate) fn is_windows_sharing_error(error: &std::io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33 | 145))
}

pub(crate) fn retry_windows_io<T, F: FnMut() -> std::io::Result<T>>(
    mut op: F,
) -> std::io::Result<T> {
    let mut delays = [10u64, 25, 50, 100].into_iter();
    loop {
        match op() {
            Ok(value) => return Ok(value),
            Err(error) if is_windows_sharing_error(&error) => {
                if let Some(ms) = delays.next() {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    continue;
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn remove_file_retry(path: &Path) -> std::io::Result<()> {
    retry_windows_io(|| match fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    })
}

pub(crate) fn remove_dir_all_retry(path: &Path) -> std::io::Result<()> {
    retry_windows_io(|| match fs::remove_dir_all(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    })
}

fn read_limited_raw(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    retry_windows_io(|| {
        let mut file = File::open(path)?;
        let mut bytes = Vec::new();
        (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let bytes = read_limited_raw(path, limit).map_err(|_| "无法读取加密文件。")?;
    if bytes.len() as u64 > limit {
        return Err("加密文件超过大小上限。".into());
    }
    Ok(bytes)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("无法确认保存目录。")?;
    fs::create_dir_all(parent).map_err(|_| "无法创建保存目录。")?;
    let mut temp =
        tempfile::NamedTempFile::new_in(parent).map_err(|_| "无法在目标目录创建文件。")?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|_| "无法写入加密文件。")?;
    // A Windows reader may briefly hold the destination without FILE_SHARE_DELETE.
    // Retry the same flushed file, preserving atomic replacement and the old data.
    let mut delays = [10, 25, 50, 100].into_iter();
    loop {
        match temp.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) => {
                if cfg!(windows) && matches!(error.error.raw_os_error(), Some(5 | 32 | 33)) {
                    if let Some(ms) = delays.next() {
                        temp = error.file;
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                        continue;
                    }
                }
                return Err("无法替换目标文件，请确认文件未被占用。".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AccountInput, Availability, Plan, Rebind, TwoFactor};

    #[cfg(windows)]
    #[test]
    fn atomic_save_tolerates_a_brief_windows_reader() {
        use std::os::windows::fs::OpenOptionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("team-state.cache");
        write_atomic(&path, b"old").unwrap();
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            drop(reader);
        });
        write_atomic(&path, b"new").unwrap();
        release.join().unwrap();
        assert_eq!(fs::read(path).unwrap(), b"new");
    }

    #[test]
    fn refresh_modes_migrate_and_round_trip_in_the_encrypted_vault() {
        let mut vault = Vault::new("Refresh settings regression test").unwrap();
        assert_eq!(vault.book.settings.auto_refresh_minutes, 0);
        for (old, new) in [(0, 5), (15, 10), (30, 10), (60, 10)] {
            let book: Book = serde_json::from_value(serde_json::json!({
                "accounts": [],
                "settings": {"autoRefreshMinutes": old, "lockMinutes": 5, "reviewDays": 30}
            }))
            .unwrap();
            assert_eq!(book.settings.auto_refresh_minutes, new);
            assert!(book.settings.refresh_selected(uuid::Uuid::new_v4()));
            assert_eq!(book.settings.codex_proxy, crate::codex_proxy::Mode::Auto);
            book.settings.validate().unwrap();
        }
        for minutes in [0, 5, 10] {
            vault.book.settings.auto_refresh_minutes = minutes;
            let bytes = vault.encrypt(&vault.book).unwrap();
            let reopened = Vault::decrypt(&bytes, vault.key.clone()).unwrap();
            assert_eq!(reopened.book.settings.auto_refresh_minutes, minutes);
            let legacy = serde_json::to_value(&reopened.book).unwrap();
            let fallback = legacy["settings"]["autoRefreshMinutes"].as_u64().unwrap();
            assert!([0, 15, 30, 60].contains(&fallback));
        }
        for invalid in [1, 15, 30, 60] {
            vault.book.settings.auto_refresh_minutes = invalid;
            assert!(vault.book.settings.validate().is_err());
        }
    }

    #[test]
    fn selected_refresh_preserves_empty_and_never_expands_on_reopen() {
        let mut vault = Vault::new("synthetic-refresh-scope").unwrap();
        let id = uuid::Uuid::new_v4();
        for active in [true, false] {
            for chosen in [true, false] {
                let settings = &mut vault.book.settings;
                settings.auto_refresh_minutes = if active { 5 } else { 0 };
                settings.auto_refresh_accounts = Some(chosen.then_some(id).into_iter().collect());
                settings.codex_proxy = crate::codex_proxy::Mode::Off;
                let bytes = vault.encrypt(&vault.book).unwrap();
                let settings = Vault::decrypt(&bytes, vault.key.clone())
                    .unwrap()
                    .book
                    .settings;
                assert_eq!(settings.refresh_selected(id), active && chosen);
                assert!(!settings.refresh_selected(uuid::Uuid::new_v4()));
                assert_eq!(settings.codex_proxy, crate::codex_proxy::Mode::Off);
            }
        }
    }

    #[test]
    fn idle_lock_can_be_disabled() {
        let mut vault = Vault::new("Never lock regression test!").unwrap();
        vault.last_activity = Instant::now() - Duration::from_secs(360);
        assert!(vault.expired());
        vault.book.settings.lock_minutes = 0;
        assert!(!vault.expired());
        assert!(vault.book.settings.validate().is_ok());
    }

    #[test]
    fn usage_cache_can_only_be_read_with_the_same_vault_key() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("usage-index.cache");
        let vault = Vault::new("Synthetic usage cache password").unwrap();
        let other = Vault::new("Synthetic usage cache password").unwrap();
        let value = vec!["synthetic-model-name"];
        let key = vault.usage_cache_key();
        key.write(&path, &value).unwrap();
        assert_eq!(key.read::<Vec<String>>(&path).unwrap(), value);
        assert!(other.usage_cache_key().read::<Vec<String>>(&path).is_none());
        let mut contents = fs::read(&path).unwrap();
        *contents.last_mut().unwrap() ^= 1;
        fs::write(&path, contents).unwrap();
        assert!(key.read::<Vec<String>>(&path).is_none());
    }

    #[test]
    fn encrypted_backup_restores_three_disabled_accounts_and_manual_reviews() {
        use Availability::{Available, Unavailable, Unchecked};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("backup.vault");
        let path = dir.path().join("accounts.vault");
        let password = "Synthetic backup test!";
        let mut source = Vault::new(password).unwrap();
        let statuses = [Unavailable, Available, Unavailable, Unchecked, Unavailable];
        for (index, status) in statuses.iter().copied().enumerate() {
            let (mut rows, _) = crate::import::plan(
                &format!("test{index}@example.com----mock----"),
                &source.book.accounts,
                &Default::default(),
            )
            .unwrap();
            let mut row = rows.pop().unwrap();
            let time = 100 + index as u64;
            row.info.availability = status;
            row.info.review_confirmed = status == Available;
            row.info.verified_at = (status != Unchecked).then_some(time);
            // The last disabled account predates the dedicated disable timestamp.
            row.info.unavailable_since = (status == Unavailable && index != 4).then_some(time - 10);
            source.book.accounts.push(row);
        }
        let profile = uuid::Uuid::new_v4();
        source.book.accounts[0].link = Some(
            serde_json::from_value(serde_json::json!({
                "profile": profile, "email": "test0@example.com",
                "observation": {"state":"connected", "checkedAt":120}
            }))
            .unwrap(),
        );
        let expected: Vec<_> = source
            .book
            .accounts
            .iter()
            .map(|row| serde_json::to_value(&row.info).unwrap())
            .collect();
        let check = |vault: &Vault| {
            assert_eq!(
                vault
                    .book
                    .accounts
                    .iter()
                    .filter(|row| row.is_manually_unavailable())
                    .count(),
                3
            );
            assert_eq!(
                vault
                    .book
                    .accounts
                    .iter()
                    .map(|row| serde_json::to_value(&row.info).unwrap())
                    .collect::<Vec<_>>(),
                expected
            );
        };
        source.export_backup(&path, &file).unwrap();
        let mut incoming = Vault::open_backup(&file, password).unwrap().0;
        assert!(incoming.book.accounts.iter().all(|row| row.link.is_none()));
        incoming.prepare_restore(None).unwrap();
        incoming.write(&path, &incoming.book).unwrap();
        check(&Vault::from_file(&path, password).unwrap());

        // A newer local edit must not overwrite any backed-up manual state.
        source.book.accounts[0].info.availability = Available;
        source.book.accounts[0].info.unavailable_since = None;
        source.book.accounts[0].info.review_confirmed = true;
        incoming.prepare_restore(Some(&source)).unwrap();
        source.commit(&path, incoming.book).unwrap();
        let restored = Vault::from_file(&path, password).unwrap();
        check(&restored);
        assert_eq!(
            restored.book.accounts[0].link.as_ref().unwrap().profile,
            profile
        );
        let mut conflict = Vault::open_backup(&file, password).unwrap().0;
        conflict.book.accounts[0].info.email = "different@example.com".into();
        assert!(conflict.prepare_restore(Some(&restored)).is_err());
    }

    #[test]
    fn vault_roundtrip_and_tamper_detection() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("accounts.vault");
        let backup = directory.path().join("backup.vault");
        let password = "Test password for the encrypted library";
        let mut vault = Vault::new(password).unwrap();
        let mut book = Book::default();
        book.accounts.push(
            AccountInput {
                id: None,
                number: "GPT-100".into(),
                email: "private@example.com".into(),
                previous_email: "prior@example.com".into(),
                plan: Plan::Plus,
                availability: Availability::Available,
                freeze_until: None,
                rebind: Rebind::Changed,
                rebind_date: "2024-02-29".into(),
                subscription_purchase_date: "2026-12-01".into(),
                subscription_purchase_time: "15:30".into(),
                two_factor: TwoFactor::Authenticator,
                notes: "Synthetic personal note".into(),
                tags: vec!["personal".into()],
                verified_at: None,
                password: Some(Zeroizing::new("account-secret".into())),
                totp: Some(Zeroizing::new("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into())),
            }
            .into_account(None)
            .unwrap(),
        );
        let mut legacy = book.accounts[0].clone();
        legacy.info.id = uuid::Uuid::new_v4();
        legacy.info.renewal_date = "2026-11-26".into();
        legacy.info.subscription_purchase_date.clear();
        legacy.info.subscription_purchase_time.clear();
        book.accounts[0].info.renewal_date = "2026-11-27".into();
        book.accounts.push(legacy);
        vault.commit(&path, book).unwrap();

        let restored = Vault::from_file(&path, password).unwrap();
        assert_eq!(restored.book.accounts.len(), 2);
        assert_eq!(
            restored.book.accounts[1].info.subscription_purchase_date,
            "2026-11-26"
        );
        assert!(restored
            .book
            .accounts
            .iter()
            .all(|account| account.info.renewal_date.is_empty()));
        assert_eq!(
            restored.book.accounts[0].info.subscription_purchase_date,
            "2026-12-01"
        );
        assert_eq!(
            restored.book.accounts[0].password.as_str(),
            "account-secret"
        );
        assert!(Vault::from_file(&path, "incorrect").is_err());

        restored.write(&backup, &restored.book).unwrap();
        let encrypted = fs::read(&path).unwrap();
        assert_ne!(encrypted, fs::read(&backup).unwrap());
        for text in [
            "private@example.com",
            "account-secret",
            "Synthetic personal note",
        ] {
            assert!(!encrypted
                .windows(text.len())
                .any(|window| window == text.as_bytes()));
        }
        let mut corrupted = encrypted;
        corrupted[HEADER] ^= 1;
        fs::write(&path, corrupted).unwrap();
        assert!(Vault::from_file(&path, password).is_err());
        let recovered = Vault::from_file(&backup, password).unwrap();
        assert_eq!(recovered.book.accounts[0].info.email, "private@example.com");
    }
}
