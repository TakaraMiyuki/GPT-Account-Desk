//! Local installation identity for isolated Codex instances.
//!
//! Codex reads its installation identifier from `$CODEX_HOME/installation_id` and
//! accepts any valid UUID there. Everything in this module is local file work; it
//! never talks to the network. Only explicitly confirmed manual cleanup includes auth.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const INSTALLATION_ID_FILENAME: &str = "installation_id";

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct AccountIdentity {
    pub enabled: bool,
    pub installation_id: Option<String>,
    pub updated_at: Option<u64>,
}

pub(crate) fn installation_tail(id: &str) -> String {
    tail(id)
}

/// Read the installation identifier without creating or rotating it.
pub(crate) fn read_installation_id(home: &Path) -> Result<Option<String>, String> {
    let text = match fs::read_to_string(home.join(INSTALLATION_ID_FILENAME)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("无法读取安装标识。".into()),
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Uuid::parse_str(trimmed)
        .map(|id| Some(id.hyphenated().to_string()))
        .map_err(|_| "安装标识文件不是合法 UUID。".into())
}

/// Write a caller-chosen UUID. Codex normalizes the same way when it starts.
pub(crate) fn write_installation_id(home: &Path, id: &str) -> Result<String, String> {
    let parsed = Uuid::parse_str(id.trim()).map_err(|_| "安装标识不是合法 UUID。")?;
    let value = parsed.hyphenated().to_string();
    crate::vault::write_atomic(&home.join(INSTALLATION_ID_FILENAME), value.as_bytes())?;
    Ok(value)
}

/// Hold the exact pre-switch value until the corresponding auth/vault write
/// succeeds. Never overwrite a change made by another process on rollback.
pub(crate) struct InstallationChange {
    before: Option<String>,
    after: String,
}

impl InstallationChange {
    pub(crate) fn apply(home: &Path, target: Option<&str>) -> Result<Option<Self>, String> {
        let Some(target) = target else {
            return Ok(None);
        };
        let before = read_installation_id(home)?;
        if before.as_deref() == Some(target) {
            return Ok(None);
        }
        let after = write_installation_id(home, target)?;
        Ok(Some(Self { before, after }))
    }

    pub(crate) fn restore(self, home: &Path) -> Result<(), String> {
        if read_installation_id(home)?.as_ref() != Some(&self.after) {
            return Err("安装标识已被其他进程修改，请核对主窗口身份。".into());
        }
        match self.before {
            Some(id) => write_installation_id(home, &id).map(|_| ()),
            None => fs::remove_file(home.join(INSTALLATION_ID_FILENAME))
                .map_err(|_| "无法恢复主窗口安装标识。".into()),
        }
    }
}

/// Options for the shared Codex window only. No paths come from the webview.
/// Never include the home directory, auth, user preferences or chat history.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct FreshOptions {
    pub installation: bool,
    pub cache: bool,
    pub cookies: bool,
    pub storage: bool,
}

impl FreshOptions {
    pub(crate) fn validate(self) -> Result<(), String> {
        if self == Self::default() {
            return Err("请至少选择一项换新内容。".into());
        }
        Ok(())
    }

    fn paths(self) -> impl Iterator<Item = &'static str> {
        let groups: [(bool, &[&str]); 3] = [
            (
                self.cache,
                &[
                    "Cache",
                    "Code Cache",
                    "GPUCache",
                    "DawnGraphiteCache",
                    "DawnWebGPUCache",
                ],
            ),
            (
                self.cookies,
                &[
                    "Cookies",
                    "Cookies-journal",
                    "Cookies-wal",
                    "Cookies-shm",
                    "Network/Cookies",
                    "Network/Cookies-journal",
                    "Network/Cookies-wal",
                    "Network/Cookies-shm",
                ],
            ),
            (
                self.storage,
                &[
                    "Local Storage",
                    "Session Storage",
                    "IndexedDB",
                    "Service Worker",
                    "WebStorage",
                ],
            ),
        ];
        groups
            .into_iter()
            .filter(|(on, _)| *on)
            .flat_map(|(_, names)| names.iter().copied())
    }
}

// Windows junctions must not redirect a selected cache to an unrelated directory.
pub(crate) fn check_profile_path(path: &Path) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(meta)
                if meta.file_attributes()
                    & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                    != 0 =>
            {
                return Err("Codex 状态路径包含链接或重解析点，未清理。".into())
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err("无法检查 Codex 状态目录。".into()),
        }
    }
    Ok(())
}

/// Profile data stays beside its original location until the switch is verified.
#[derive(Default)]
pub(crate) struct MainChange {
    installation: Option<InstallationChange>,
    moved: Vec<Moved>,
}

impl MainChange {
    pub(crate) fn apply(
        home: &Path,
        profile: &Path,
        account_id: Option<&str>,
        fresh: Option<FreshOptions>,
    ) -> Result<Self, String> {
        Self::apply_local(home, profile, account_id, fresh, Vec::new())
    }

    // Extra targets are built only by the confirmed manual command. They are
    // never part of saved plans or of the switch request from the webview.
    pub(crate) fn apply_local(
        home: &Path,
        profile: &Path,
        account_id: Option<&str>,
        fresh: Option<FreshOptions>,
        extra: Vec<PathBuf>,
    ) -> Result<Self, String> {
        let mut change = Self::default();
        if let Some(options) = fresh {
            options.validate()?;
            for path in options.paths().map(|name| profile.join(name)).chain(extra) {
                match check_profile_path(&path).and_then(|_| move_aside(&path)) {
                    Ok(Some(item)) => change.moved.push(item),
                    Ok(None) => (),
                    Err(error) => {
                        restore_all(&change.moved)?;
                        return Err(error);
                    }
                }
            }
        }
        let generated = fresh
            .filter(|f| f.installation)
            .map(|_| Uuid::new_v4().to_string());
        match InstallationChange::apply(home, generated.as_deref().or(account_id)) {
            Ok(installation) => change.installation = installation,
            Err(error) => {
                restore_all(&change.moved)?;
                return Err(error);
            }
        }
        Ok(change)
    }

    pub(crate) fn restore(self, home: &Path) -> Result<(), String> {
        let identity = self.installation.map_or(Ok(()), |item| item.restore(home));
        // A failed launch may have already recreated empty caches. Preserve
        // those too instead of deleting anything that appeared during launch.
        let mut restored = Ok(());
        for item in self.moved.iter().rev() {
            let result = move_aside(&item.original).and_then(|_| item.restore());
            if result.is_err() {
                restored = Err("主窗口数据未完全恢复，请保留配置目录中的 .reset- 备份。".into());
            }
        }
        identity.and(restored)
    }

    pub(crate) fn finish(self) -> Result<String, String> {
        let mut warnings = Vec::new();
        let mut summary = Vec::new();
        if let Some(change) = self.installation {
            summary.push(format!(
                "安装标识尾号 …{}",
                installation_tail(&change.after)
            ));
        }
        if !self.moved.is_empty() {
            summary.push(format!("已清理 {} 项本机数据", self.moved.len()));
        } else if summary.is_empty() {
            summary.push("未找到需要清理的本机数据".into());
        }
        discard_all(&self.moved, &mut warnings);
        if !warnings.is_empty() {
            return Err("换新已生效，但部分旧数据备份未能删除。".into());
        }
        Ok(summary.join("，"))
    }
}

/// Create a fresh identifier only when the instance has none yet. Existing
/// identifiers are preserved; rotation happens only through `reset_identity`.
#[allow(dead_code)]
pub(crate) fn ensure_installation_id(home: &Path) -> Result<String, String> {
    match read_installation_id(home) {
        Ok(Some(id)) => Ok(id),
        _ => write_installation_id(home, &Uuid::new_v4().to_string()),
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ResetOptions {
    /// Also clear local Codex chat/state data. Auth and config are always kept.
    pub clear_local_state: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResetOutcome {
    pub installation_tail: String,
    pub desktop_stopped: bool,
    pub relaunched: bool,
    pub moved: Vec<String>,
    pub warnings: Vec<String>,
}

struct Moved {
    original: PathBuf,
    backup: PathBuf,
    was_dir: bool,
}

impl Moved {
    fn restore(&self) -> Result<(), String> {
        if fs::symlink_metadata(&self.backup).is_err() {
            return Ok(());
        }
        if fs::symlink_metadata(&self.original).is_ok() {
            return Err("回滚时目标位置已被占用。".into());
        }
        fs::rename(&self.backup, &self.original).map_err(|_| "回滚本地状态失败。".into())
    }
}

fn move_aside(path: &Path) -> Result<Option<Moved>, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("无法检查本地 Codex 状态。".into()),
    };
    let parent = path.parent().ok_or("本地状态路径无效。")?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("本地状态路径无效。")?;
    let backup = parent.join(format!(".{name}.reset-{}", Uuid::new_v4().simple()));
    fs::rename(path, &backup).map_err(|_| "无法移动本地 Codex 状态，请先关闭该账号的 Codex。")?;
    Ok(Some(Moved {
        original: path.to_owned(),
        backup,
        was_dir: meta.is_dir(),
    }))
}

fn restore_all(moved: &[Moved]) -> Result<(), String> {
    let mut failure = None;
    for item in moved.iter().rev() {
        if let Err(error) = item.restore() {
            if failure.is_none() {
                failure = Some(error);
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

fn discard_all(moved: &[Moved], warnings: &mut Vec<String>) {
    for item in moved {
        if item.was_dir {
            if fs::remove_dir_all(&item.backup).is_err()
                && fs::symlink_metadata(&item.backup).is_ok()
            {
                warnings.push(format!("旧状态备份未能删除：{}", item.backup.display()));
            }
        } else if fs::remove_file(&item.backup).is_err()
            && fs::symlink_metadata(&item.backup).is_ok()
        {
            warnings.push(format!("旧状态备份未能删除：{}", item.backup.display()));
        }
    }
}

fn display_name(instance: &Path, home: &Path, path: &Path) -> String {
    let display = if let Ok(relative) = path.strip_prefix(home) {
        format!("home/{}", relative.display())
    } else if let Ok(relative) = path.strip_prefix(instance) {
        relative.display().to_string()
    } else {
        path.display().to_string()
    };
    display.replace('\\', "/")
}

pub(crate) fn deep_state_targets(home: &Path) -> Result<Vec<PathBuf>, String> {
    let mut targets = [
        "sessions",
        "archived_sessions",
        "log",
        "logs",
        "history.jsonl",
    ]
    .into_iter()
    .map(|name| home.join(name))
    .collect::<Vec<_>>();
    let entries = match fs::read_dir(home) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(targets),
        Err(_) => return Err("无法检查本地聊天和日志。".into()),
    };
    for entry in entries {
        let entry = entry.map_err(|_| "无法列出本地聊天和日志。")?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let sqlite = name.ends_with(".sqlite")
            || name.ends_with(".sqlite-wal")
            || name.ends_with(".sqlite-shm")
            || name.contains(".sqlite.");
        if sqlite
            && (name.starts_with("state_")
                || name.starts_with("logs_")
                || name.starts_with("thread_history_"))
        {
            targets.push(entry.path());
        }
    }
    Ok(targets)
}

fn tail(id: &str) -> String {
    let compact = id.chars().filter(|c| *c != '-').collect::<String>();
    compact
        .get(compact.len().saturating_sub(6)..)
        .unwrap_or("")
        .to_owned()
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IdentityAuditRow {
    pub account: Uuid,
    pub present: bool,
    pub installation_tail: Option<String>,
    pub duplicate_count: usize,
    pub error: Option<String>,
}

/// Read-only audit over isolated instances. Never creates or repairs files.
pub(crate) fn audit(accounts: &[Uuid], instances_root: &Path) -> Vec<IdentityAuditRow> {
    let mut found = Vec::with_capacity(accounts.len());
    for account in accounts {
        let home = instances_root.join(account.to_string()).join("home");
        if !home.is_dir() {
            found.push((*account, None, None));
            continue;
        }
        match read_installation_id(&home) {
            Ok(id) => found.push((*account, id, None)),
            Err(error) => found.push((*account, None, Some(error))),
        }
    }
    let mut counts = std::collections::HashMap::<String, usize>::new();
    for (_, id, _) in &found {
        if let Some(id) = id {
            *counts.entry(id.clone()).or_default() += 1;
        }
    }
    found
        .into_iter()
        .map(|(account, id, error)| IdentityAuditRow {
            account,
            present: id.is_some(),
            duplicate_count: id
                .as_ref()
                .and_then(|id| counts.get(id))
                .copied()
                .unwrap_or(0),
            installation_tail: id.as_deref().map(tail),
            error,
        })
        .collect()
}

/// Freeze this installation identity: rotate `installation_id`, move identity
/// carrying profiles aside, and only then delete the backups.
pub(crate) fn reset_identity(
    instance: &Path,
    clear_local_state: bool,
) -> Result<ResetOutcome, String> {
    let home = instance.join("home");
    if !home.is_dir() {
        return Err("该账号还没有独立的 Codex 实例，无法重置设备身份。".into());
    }
    let mut targets = vec![instance.join("window"), instance.join("browser")];
    if clear_local_state {
        targets.extend(deep_state_targets(&home)?);
    }
    let mut moved = Vec::new();
    for target in &targets {
        match move_aside(target) {
            Ok(Some(item)) => moved.push(item),
            Ok(None) => {}
            Err(error) => {
                restore_all(&moved)?;
                return Err(error);
            }
        }
    }
    let new_id = match write_installation_id(&home, &Uuid::new_v4().to_string()) {
        Ok(id) => id,
        Err(error) => {
            restore_all(&moved)?;
            return Err(error);
        }
    };
    let mut warnings = Vec::new();
    discard_all(&moved, &mut warnings);
    Ok(ResetOutcome {
        installation_tail: tail(&new_id),
        desktop_stopped: false,
        relaunched: false,
        moved: moved
            .iter()
            .map(|item| display_name(instance, &home, &item.original))
            .collect(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let instance = root.path().join("instance");
        let home = instance.join("home");
        fs::create_dir_all(home.join("sessions")).unwrap();
        fs::create_dir_all(instance.join("window")).unwrap();
        fs::create_dir_all(instance.join("browser")).unwrap();
        fs::write(home.join("auth.json"), b"{\"tokens\":{}}").unwrap();
        fs::write(
            home.join("config.toml"),
            b"cli_auth_credentials_store = \"file\"\n",
        )
        .unwrap();
        fs::write(home.join("state_5.sqlite"), b"state").unwrap();
        fs::write(home.join("history.jsonl"), b"history").unwrap();
        fs::write(home.join("sessions").join("rollout.jsonl"), b"session").unwrap();
        fs::write(instance.join("window").join("Cookies"), b"cookie").unwrap();
        fs::write(instance.join("browser").join("Cookies"), b"cookie").unwrap();
        root
    }

    #[test]
    fn rollback_preserves_missing_or_concurrently_changed_identity() {
        let home = tempfile::tempdir().unwrap();
        let target = Uuid::new_v4().to_string();
        let apply = || {
            InstallationChange::apply(home.path(), Some(&target))
                .unwrap()
                .unwrap()
        };
        apply().restore(home.path()).unwrap();
        assert!(read_installation_id(home.path()).unwrap().is_none());
        let change = apply();
        let newer = write_installation_id(home.path(), &Uuid::new_v4().to_string()).unwrap();
        assert!(change.restore(home.path()).is_err());
        assert_eq!(read_installation_id(home.path()).unwrap(), Some(newer));
    }

    #[test]
    fn ensure_creates_a_valid_v4_uuid_and_keeps_it() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let first = ensure_installation_id(&home).unwrap();
        let parsed = Uuid::parse_str(&first).unwrap();
        assert_eq!(parsed.get_version_num(), 4);
        assert_eq!(read_installation_id(&home).unwrap(), Some(first.clone()));
        assert_eq!(ensure_installation_id(&home).unwrap(), first);
        assert_eq!(
            fs::read_to_string(home.join(INSTALLATION_ID_FILENAME)).unwrap(),
            first
        );
    }

    #[test]
    fn write_normalizes_uppercase_and_rejects_invalid_values() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let upper = "11111111-1111-4111-8111-111111111111";
        let written = write_installation_id(&home, &upper.to_uppercase()).unwrap();
        assert_eq!(written, upper);
        assert!(write_installation_id(&home, "not-a-uuid").is_err());
        fs::write(home.join(INSTALLATION_ID_FILENAME), b"broken").unwrap();
        assert!(read_installation_id(&home).is_err());
    }

    #[test]
    fn reset_rotates_identifier_clears_identity_profiles_and_keeps_history() {
        let root = instance();
        let instance = root.path().join("instance");
        let home = instance.join("home");
        let old = "22222222-2222-4222-8222-222222222222";
        write_installation_id(&home, old).unwrap();

        let outcome = reset_identity(&instance, false).unwrap();

        let current = read_installation_id(&home).unwrap().unwrap();
        assert_ne!(current, old);
        assert_eq!(outcome.installation_tail, tail(&current));
        assert!(outcome.moved.iter().any(|name| name == "window"));
        assert!(outcome.moved.iter().any(|name| name == "browser"));
        assert!(!instance.join("window").exists());
        assert!(!instance.join("browser").exists());
        assert!(home.join("auth.json").is_file());
        assert!(home.join("config.toml").is_file());
        assert!(home.join("sessions").join("rollout.jsonl").is_file());
        assert!(home.join("state_5.sqlite").is_file());
        assert_eq!(
            fs::read_dir(&home)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".window.reset-")
                    || e.file_name()
                        .to_string_lossy()
                        .starts_with(".browser.reset-"))
                .count(),
            0,
            "backups stay beside the instance, not in home"
        );
        let leftovers = fs::read_dir(&instance)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".reset-"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn deep_reset_removes_codex_state_but_never_auth_or_config() {
        let root = instance();
        let instance = root.path().join("instance");
        let home = instance.join("home");
        write_installation_id(&home, "33333333-3333-4333-8333-333333333333").unwrap();

        let outcome = reset_identity(&instance, true).unwrap();

        assert!(!home.join("sessions").exists());
        assert!(!home.join("state_5.sqlite").exists());
        assert!(!home.join("history.jsonl").exists());
        assert!(home.join("auth.json").is_file());
        assert!(home.join("config.toml").is_file());
        assert!(read_installation_id(&home).unwrap().unwrap().len() == 36);
        assert!(outcome.warnings.is_empty());
    }

    #[test]
    fn reset_refuses_an_instance_without_a_home() {
        let root = tempfile::tempdir().unwrap();
        let instance = root.path().join("instance");
        fs::create_dir_all(&instance).unwrap();
        let error = reset_identity(&instance, false).unwrap_err();
        assert!(error.contains("还没有独立的 Codex 实例"));
        assert!(!instance.join("installation_id").exists());
    }

    #[test]
    fn audit_reports_missing_duplicate_and_invalid_installation_ids() {
        let root = tempfile::tempdir().unwrap();
        let instances = root.path().join("instances");
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let d = Uuid::new_v4();
        let e = Uuid::new_v4();
        for id in [a, b, c, e] {
            fs::create_dir_all(instances.join(id.to_string()).join("home")).unwrap();
        }
        let shared = "44444444-4444-4444-8444-444444444444";
        write_installation_id(&instances.join(a.to_string()).join("home"), shared).unwrap();
        write_installation_id(&instances.join(b.to_string()).join("home"), shared).unwrap();
        write_installation_id(
            &instances.join(c.to_string()).join("home"),
            "55555555-5555-4555-8555-555555555555",
        )
        .unwrap();
        fs::write(
            instances
                .join(e.to_string())
                .join("home")
                .join(INSTALLATION_ID_FILENAME),
            b"not-a-uuid",
        )
        .unwrap();

        let rows = audit(&[a, b, c, d, e], &instances);
        let row = |id: Uuid| rows.iter().find(|row| row.account == id).unwrap();
        assert_eq!(row(a).duplicate_count, 2);
        assert_eq!(row(b).duplicate_count, 2);
        assert_eq!(row(c).duplicate_count, 1);
        assert_eq!(row(a).installation_tail.as_deref(), Some("444444"));
        assert!(!row(d).present);
        assert!(!row(d).error.is_some());
        assert!(!row(e).present);
        assert!(row(e).error.is_some());
    }
}

#[cfg(test)]
mod main_change_tests {
    use super::*;

    #[test]
    fn every_option_combination_only_touches_the_selected_data() {
        for flags in 1..16 {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().join("home");
            let profile = root.path().join("profile");
            fs::create_dir_all(home.join("sessions")).unwrap();
            fs::create_dir_all(profile.join("Network")).unwrap();
            for name in [
                "auth.json",
                "config.toml",
                "history.jsonl",
                "sessions/rollout.jsonl",
                "state_5.sqlite",
            ] {
                fs::write(home.join(name), b"keep").unwrap();
            }
            let old = write_installation_id(&home, &Uuid::new_v4().to_string()).unwrap();
            let options = FreshOptions {
                installation: flags & 1 != 0,
                cache: flags & 2 != 0,
                cookies: flags & 4 != 0,
                storage: flags & 8 != 0,
            };
            let samples = [
                ("Cache", options.cache),
                ("Network/Cookies", options.cookies),
                ("Network/Cookies-wal", options.cookies),
                ("IndexedDB", options.storage),
                ("Preferences", false),
                ("Network/Network Persistent State", false),
            ];
            for (name, _) in samples {
                fs::write(profile.join(name), b"test").unwrap();
            }
            MainChange::apply(&home, &profile, None, Some(options))
                .unwrap()
                .finish()
                .unwrap();
            assert_eq!(
                read_installation_id(&home).unwrap().unwrap() != old,
                options.installation
            );
            for (name, removed) in samples {
                assert_eq!(profile.join(name).exists(), !removed);
            }
            for name in [
                "auth.json",
                "config.toml",
                "history.jsonl",
                "sessions/rollout.jsonl",
                "state_5.sqlite",
            ] {
                assert_eq!(fs::read(home.join(name)).unwrap(), b"keep");
            }
        }
    }

    #[test]
    fn partial_failure_restores_moved_files() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let profile = root.path().join("profile");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(profile.join("Cache")).unwrap();
        fs::write(home.join("installation_id"), b"invalid").unwrap();
        fs::write(profile.join("Cache/file"), b"old").unwrap();
        let opts = FreshOptions {
            installation: true,
            cache: true,
            ..Default::default()
        };
        assert!(MainChange::apply(&home, &profile, None, Some(opts)).is_err());
        assert_eq!(fs::read(profile.join("Cache/file")).unwrap(), b"old");
    }
}
