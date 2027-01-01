//! Local desktop authorizations never enter Book, exports, sync payloads or the webview.
//! Codex owns the active file. Only an inactive, validated session is kept in DPAPI.
use crate::{
    browser,
    codex::{self, Identity},
    codex_proxy::ProxyPlan,
    desktop_monitor::{file_identity, preflight},
    desktop_switch::{self, DesktopProfile, LoginSource, LoginTarget},
    device, device_book, get_account,
    identity::{FreshOptions, MainChange},
    login, ownership,
    upstream::AccountClient,
    vault, AppState,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tauri::{Emitter, Manager, State, WebviewWindow};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};
use uuid::Uuid;
use zeroize::Zeroizing;

type Bytes = Zeroizing<Vec<u8>>;
const WINDOW_LATE: &str = "尚未检测到目标窗口。";
const WINDOW_HIDDEN: &str = "暂时无法确认窗口状态，请打开对应的 Codex 窗口核对。";
const WINDOW_TIMEOUT: &str = "桌面响应超时，请核对当前窗口。";
const CHANGED: &str = "身份或工作区不匹配，已停止切换。请核对目标账号。";
const STORE: &str = "快速切换需要 Codex 文件授权。当前存储方式不兼容，请使用浏览器登录。";
const BUSY: &str = "检测到 Codex 正在处理任务。可等待任务结束，或取消换号。";
const CANCEL: &str = "已取消，本次没有替换默认桌面授权。";

fn read(path: &Path) -> Result<Bytes, String> {
    let data = vault::retry_windows_io(|| {
        let mut buf = Zeroizing::new(Vec::new());
        fs::File::open(path)?
            .take(1_048_577)
            .read_to_end(&mut buf)?;
        Ok(buf)
    })
    .map_err(|_| "无法读取本机桌面授权。")?;
    if data.len() > 1_048_576 || data.is_empty() {
        return Err(STORE.into());
    }
    Ok(data)
}

fn file_store(home: &Path) -> Result<(), String> {
    let raw = match vault::retry_windows_io(|| fs::read_to_string(home.join("config.toml"))) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        _ => return Err(STORE.into()),
    };
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let config: toml::Table = toml::from_str(clean).map_err(|_| STORE)?;
    if config
        .get("cli_auth_credentials_store")
        .is_some_and(|v| v.as_str() != Some("file"))
    {
        return Err(STORE.into());
    }
    Ok(())
}

fn identify(data: &[u8]) -> Result<Identity, String> {
    file_identity(data).ok_or_else(|| STORE.into())
}
fn same(a: &Identity, b: &Identity) -> bool {
    a.email.eq_ignore_ascii_case(&b.email)
        && a.user_id.is_some()
        && a.user_id == b.user_id
        && a.workspace_id.is_some()
        && a.workspace_id == b.workspace_id
}

fn save(path: &Path, id: Uuid, data: &[u8]) -> Result<(), String> {
    identify(data)?;
    let mut plain = Zeroizing::new(id.as_bytes().to_vec());
    plain.extend_from_slice(data);
    vault::write_atomic(path, &device::transform(&plain, true)?)
}
fn load(path: &Path, id: Uuid) -> Result<Bytes, String> {
    let data = device::transform(&read(path)?, false)?;
    let raw = data.strip_prefix(id.as_bytes().as_slice()).ok_or(CHANGED)?;
    identify(raw)?;
    Ok(Zeroizing::new(raw.to_vec()))
}

/// Import a Codex OAuth auth.json into the same encrypted per-account cache
/// used by the browser authorization flow. The account UUID prefix and
/// identity checks are identical to `save`, so a mismatched/forged file is
/// rejected before it can be selected by the desktop switcher.
pub(crate) fn import_cached_auth(state: &AppState, id: Uuid, data: &[u8]) -> Result<(), String> {
    let path = cache(state, id);
    save(&path, id, data)
}

/// Read the decrypted per-account auth.json bytes from the desktop cache.
pub(crate) fn read_cached_auth(state: &AppState, id: Uuid) -> Result<Vec<u8>, String> {
    let path = cache(state, id);
    Ok(load(&path, id)?.to_vec())
}

/// Read the encrypted cache only when it still belongs to the account's
/// current email; returns the auth.json bytes and optional plan label.
pub(crate) fn read_matching_cached_auth(
    state: &AppState,
    id: Uuid,
    email: &str,
) -> Option<(Vec<u8>, Option<String>)> {
    let path = cache(state, id);
    let data = load(&path, id).ok()?;
    let identity = identify(&data).ok()?;
    if !identity.email.eq_ignore_ascii_case(email) {
        return None;
    }
    Some((data.to_vec(), identity.plan))
}
fn remove(path: &Path) -> Result<(), String> {
    vault::remove_file_retry(path).map_err(|_| "未能清理授权文件，请关闭相关实例后重试。".into())
}

#[derive(Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum Action {
    Authorize,
    ImportAuth,
    Switch,
    Instance,
    FreshInstance,
    Forget,
    ForgetInstance,
    Revoke,
    #[serde(skip)]
    RevokeFrozen,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Request {
    id: Uuid,
    edit_version: String,
    vault_generation: u64,
    attempt: Uuid,
    action: Action,

    #[serde(default)]
    fresh: Option<FreshOptions>,
    wait_for_idle: bool,
    automatic: bool,
}
struct Target {
    email: String,
    browser: String,
    proxy: ProxyPlan,
    password: bool,
    prefer_team: bool,
}
impl Request {
    fn check(&self, state: &AppState, identity: Option<&Identity>) -> Result<Target, String> {
        let mut inner = state.guard()?;
        self.check_locked(&mut inner, &state.path, identity)
    }
    fn check_locked(
        &self,
        inner: &mut crate::Inner,
        path: &Path,
        identity: Option<&Identity>,
    ) -> Result<Target, String> {
        let (vault, row) = self.validate_locked(inner, path, identity)?;
        let proxy = match self.action {
            Action::Authorize
            | Action::ImportAuth
            | Action::Switch
            | Action::Instance
            | Action::FreshInstance => ProxyPlan::resolve(&vault.book, self.id)?,
            Action::Forget | Action::ForgetInstance | Action::Revoke | Action::RevokeFrozen => {
                ProxyPlan::from_mode(crate::codex_proxy::Mode::Off)?
            }
        };
        Ok(Target {
            email: row.info.email.clone(),
            browser: vault.book.settings.browser.clone(),
            proxy,
            password: !row.password.is_empty(),
            prefer_team: row.prefers_team(),
        })
    }

    fn validate_locked<'a>(
        &self,
        inner: &'a mut crate::Inner,
        path: &Path,
        identity: Option<&Identity>,
    ) -> Result<(&'a crate::Vault, &'a crate::model::Account), String> {
        inner.expire();
        if inner.generation != self.vault_generation {
            return Err(crate::LOCKED.into());
        }
        let vault = inner.vault()?;
        let row = get_account(&vault.book.accounts, self.id)?;
        vault.check_edit_version(row, Some(&self.edit_version))?;
        if self.action == Action::RevokeFrozen
            && row.info.availability != crate::Availability::Frozen
        {
            return Err("冻结状态已变更，已停止清理。".into());
        }
        if !matches!(
            self.action,
            Action::Forget | Action::ForgetInstance | Action::Revoke | Action::RevokeFrozen
        ) {
            row.require_stable_link()?;
            if row.archived_at.is_some() || row.is_manually_unavailable() {
                return Err("账号已归档、冻结或停用，不能启动。".into());
            }
            device_book::guard_desktop(vault, path, self.id)
                .map_err(|e| format!("目标账号：{e}"))?;
        }
        if let Some(id) = identity {
            if !row.info.email.eq_ignore_ascii_case(&id.email)
                || vault
                    .book
                    .accounts
                    .iter()
                    .filter(|a| a.info.email.eq_ignore_ascii_case(&id.email))
                    .count()
                    != 1
            {
                return Err(CHANGED.into());
            }
            ownership::validate(
                &vault.book.accounts,
                self.id,
                id.user_id.as_deref(),
                id.workspace_id.as_deref(),
            )?;
        }
        Ok((vault, row))
    }
}

pub(crate) fn discard_cache(state: &AppState, id: Uuid) -> Result<(), String> {
    remove(&cache(state, id))
}
pub(crate) fn has_local_files(state: &AppState, id: Uuid) -> bool {
    cache(state, id).try_exists().unwrap_or(true)
        || instance(state, id).try_exists().unwrap_or(true)
        || temporary_base(state, id).try_exists().unwrap_or(true)
}

pub(crate) fn has_saved(state: &AppState, id: Uuid) -> bool {
    cache(state, id).is_file()
}
pub(crate) fn has_instance(state: &AppState, id: Uuid) -> bool {
    Runtime::isolated(state, id).auth().is_file()
}

/// Directory holding one account's isolated Codex home, Electron window and
/// (when enabled) authorization browser profile.
pub(crate) fn instance_path(state: &AppState, id: Uuid) -> PathBuf {
    instance(state, id)
}

/// A reset may delete history and relaunch the desktop. Use the same account,
/// workspace, availability and team access checks as an isolated launch.
pub(crate) fn reset_target(
    state: &AppState,
    id: Uuid,
    vault_generation: u64,
    edit_version: &str,
) -> Result<(String, ProxyPlan), String> {
    let request = Request {
        id,
        vault_generation,
        edit_version: edit_version.to_owned(),
        action: Action::Instance,
        fresh: None,
        attempt: Uuid::new_v4(),
        wait_for_idle: false,
        automatic: false,
    };
    let auth = Runtime::isolated(state, id).auth();
    if !auth.is_file() {
        return Err("该账号还没有独立的 Codex 实例，无法重置设备身份。".into());
    }
    let identity = identify(&read(&auth)?)?;
    let target = request.check(state, Some(&identity))?;
    Ok((target.email, target.proxy))
}

/// Gracefully close the Codex window owned by this account's isolated profile.
/// Returns `Ok(false)` when nothing was running. Never kills a window with a
/// visible task and never touches the default/native Codex profile.
pub(crate) async fn stop_isolated_desktop(state: &AppState, id: Uuid) -> Result<bool, String> {
    let runtime = Runtime::isolated(state, id);
    if !runtime.auth().is_file() {
        return Err("该账号还没有独立的 Codex 实例，无法重置设备身份。".into());
    }
    match runtime.call("inspect", None, "", None).await?.as_str() {
        "closed" => Ok(false),
        "active-task" => Err("该账号的 Codex 还有任务在运行，请先结束任务再重置。".into()),
        status if status.starts_with("open:") => {
            let pid = status
                .strip_prefix("open:")
                .and_then(|value| value.parse::<u32>().ok())
                .ok_or("无法确认该账号的 Codex 窗口。")?;
            if runtime.call("stop", Some(pid), "", None).await? == "closed" {
                Ok(true)
            } else {
                Err("Codex 仍在运行，请先结束任务并退出该窗口。".into())
            }
        }
        _ => Err("无法确认该账号的 Codex 窗口状态。".into()),
    }
}

/// Launch the isolated Codex window again with a freshly reset identity.
pub(crate) async fn launch_isolated_desktop(
    state: &AppState,
    id: Uuid,
    email: &str,
    proxy: Option<&ProxyPlan>,
) -> Result<String, String> {
    let runtime = Runtime::isolated(state, id);
    if !runtime.auth().is_file() {
        return Err("该账号还没有独立的 Codex 实例。".into());
    }
    runtime.call("launch", None, email, proxy).await
}

fn default_installation_for(book: &crate::model::Book, account: Uuid) -> Option<String> {
    book.account_identity
        .get(&account)
        .filter(|entry| entry.enabled)
        .and_then(|entry| entry.installation_id.clone())
        .or_else(|| book.default_installation_id.clone())
}

pub(crate) fn lock_default_home(home: &Path) -> Result<fs::File, String> {
    exclusive(&home.join(".account-desk-switch.lock"))
}

// A view only needs two flags per account. Skip probes for missing entries
// in large books. Keep the direct checks on hits and on enumeration errors.
// The index lives for one snapshot and is never used to authorize an action.
pub(crate) fn snapshot_flags(state: &AppState, count: usize) -> impl Fn(Uuid) -> (bool, bool) + '_ {
    use std::collections::HashSet;
    let ids = |dir: &Path, suffix: &str| -> Option<HashSet<Uuid>> {
        if count < 16 {
            return None;
        }
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(HashSet::new()),
            Err(_) => return None,
        };
        let mut found = HashSet::new();
        for entry in entries {
            let name = entry.ok()?.file_name();
            if let Some(id) = name
                .to_string_lossy()
                .to_ascii_lowercase()
                .strip_suffix(suffix)
                .and_then(|s| Uuid::parse_str(s).ok())
            {
                found.insert(id);
            }
        }
        Some(found)
    };
    let base = root(state);
    let saved = ids(&base, ".dpapi");
    let instances = ids(&base.join("instances"), "");
    move |id| {
        (
            saved.as_ref().is_none_or(|set| set.contains(&id)) && has_saved(state, id),
            instances.as_ref().is_none_or(|set| set.contains(&id)) && has_instance(state, id),
        )
    }
}

fn root(state: &AppState) -> PathBuf {
    state.path.with_file_name("desktop-local")
}
fn cache(state: &AppState, id: Uuid) -> PathBuf {
    root(state).join(format!("{id}.dpapi"))
}
fn instance(state: &AppState, id: Uuid) -> PathBuf {
    root(state).join("instances").join(id.to_string())
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Outgoing {
    id: Uuid,
    stale_email: bool,
}

// A desktop session can outlive an email change. Only a previously verified
// user AND workspace can substitute for the address when saving it on exit.
// This does not permit using an old address to authorize a target or write quota.
fn resolve_outgoing(rows: &[crate::model::Account], id: &Identity) -> Result<Outgoing, String> {
    let mut direct = rows
        .iter()
        .filter(|row| row.info.email.eq_ignore_ascii_case(&id.email));
    let exact = direct.next();
    if direct.next().is_some() {
        return Err("默认 Codex 登录的邮箱对应多条记录，请先核对重复账号。".into());
    }
    let row = if let Some(row) = exact {
        row
    } else {
        let mut known = rows.iter().filter(|r| {
            r.owner.as_ref().is_some_and(|o| {
                !o.user_id.is_empty() && Some(o.user_id.as_str()) == id.user_id.as_deref()
            })
        });
        let Some(row) = known.next() else {
            return Err(if rows.iter().any(|r|r.info.previous_email.eq_ignore_ascii_case(&id.email)) {
                "默认 Codex 仍用换绑前的邮箱，缺少可核对的身份和工作区。请核对原账号，无需重复添加目标账号。"
            } else {
                "默认 Codex 的登录与当前账号簿无法匹配。请核对切出账号或打开独立实例，目标账号无需重复添加。"
            }.into());
        };
        if known.next().is_some()
            || rows.iter().any(|r| {
                r.info.id != row.info.id
                    && (r.info.email.eq_ignore_ascii_case(&row.info.email)
                        || r.info.previous_email.eq_ignore_ascii_case(&id.email))
            })
        {
            return Err(ownership::DUPLICATE.into());
        }
        if !row
            .owner
            .as_ref()
            .and_then(|o| o.workspace_id.as_deref())
            .is_some_and(|workspace| {
                !workspace.is_empty() && Some(workspace) == id.workspace_id.as_deref()
            })
        {
            return Err(
                "已找到默认 Codex 对应的账号，但工作区无法核对。请先检查原账号的工作区。".into(),
            );
        }
        row
    };
    if row.is_manually_unavailable() || row.archived_at.is_some() {
        return Err("默认 Codex 登录的账号已归档、冻结或停用，请先核对原账号。".into());
    }
    row.require_stable_link()?;
    ownership::validate(
        rows,
        row.info.id,
        id.user_id.as_deref(),
        id.workspace_id.as_deref(),
    )?;
    Ok(Outgoing {
        id: row.info.id,
        stale_email: exact.is_none(),
    })
}

pub(crate) fn default_file_identity() -> Option<Identity> {
    let home = codex::local_home()?;
    file_store(&home).ok()?;
    identify(&read(&home.join("auth.json")).ok()?).ok()
}

pub(crate) fn matched_desktop(rows: &[crate::model::Account], identity: &Identity) -> Option<Uuid> {
    resolve_outgoing(rows, identity).ok().map(|m| m.id)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SwitchSource {
    Known(Outgoing),
    Withdrawn,
}

fn switch_source(
    vault: &crate::Vault,
    path: &Path,
    identity: &Identity,
) -> Result<SwitchSource, String> {
    let rows = &vault.book.accounts;
    match resolve_outgoing(rows, identity) {
        Ok(source) => {
            device_book::guard_desktop(vault, path, source.id)
                .map_err(|e| format!("切出账号：{e}"))?;
            Ok(SwitchSource::Known(source))
        }
        Err(reason) => {
            // A current record (including a conflicting owner or an old email)
            // must always go through normal ownership and availability checks.
            if rows.iter().any(|r| {
                r.info.email.eq_ignore_ascii_case(&identity.email)
                    || r.info.previous_email.eq_ignore_ascii_case(&identity.email)
                    || r.owner
                        .as_ref()
                        .is_some_and(|o| Some(o.user_id.as_str()) == identity.user_id.as_deref())
            }) || !device_book::was_withdrawn(vault, path, identity)?
            {
                return Err(reason);
            }
            Ok(SwitchSource::Withdrawn)
        }
    }
}

fn outgoing_view(vault: &crate::Vault, path: &Path, identity: &Identity) -> Value {
    let rows = &vault.book.accounts;
    let masked = identity
        .email
        .split_once('@')
        .map(|(user, domain)| format!("{}***@{domain}", user.chars().take(2).collect::<String>()));
    match switch_source(vault, path, identity) {
        Ok(SwitchSource::Withdrawn) => json!({"email":masked,"withdrawn":true}),
        Ok(SwitchSource::Known(m)) => {
            json!({"email":masked,"number":rows.iter().find(|r|r.info.id==m.id).map(|r|&r.info.number),"staleEmail":m.stale_email})
        }
        Err(reason) => json!({"email":masked,"issue":reason}),
    }
}

#[tauri::command]
pub fn desktop_authorization(
    window: WebviewWindow,
    state: State<AppState>,
    id: Uuid,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err(crate::LOCKED.into());
    }
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    let row = get_account(&vault.book.accounts, id)?;
    let path = cache(&state, id);
    let saved = load(&path, id)
        .ok()
        .and_then(|d| identify(&d).ok())
        .filter(|a| a.email.eq_ignore_ascii_case(&row.info.email));
    let home = codex::local_home().ok_or(STORE)?;
    let supported = file_store(&home).is_ok();
    let desktop = supported
        .then(|| read(&home.join("auth.json")).ok())
        .flatten()
        .and_then(|d| identify(&d).ok());
    let outgoing = desktop
        .as_ref()
        .map(|a| outgoing_view(vault, &state.path, a));
    let current = desktop.filter(|a| a.email.eq_ignore_ascii_case(&row.info.email));
    let isolated = read(&Runtime::isolated(&state, id).auth())
        .ok()
        .and_then(|d| identify(&d).ok())
        .filter(|a| a.email.eq_ignore_ascii_case(&row.info.email));
    // A default client can still be open on the old workspace after a fresh login.
    let compatible = |a: &Identity| {
        ownership::validate(
            &vault.book.accounts,
            id,
            a.user_id.as_deref(),
            a.workspace_id.as_deref(),
        )
        .is_ok()
    };
    let active = current.as_ref().filter(|a| compatible(a));
    let identity = active
        .or_else(|| saved.as_ref().filter(|a| compatible(a)))
        .or_else(|| isolated.as_ref().filter(|a| compatible(a)));
    let modified = path
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    Ok(
        json!({"outgoing":outgoing,"supported":supported,"saved":path.is_file(),"valid":identity.is_some(),"current":active.is_some(),"defaultMatch":current.is_some(),
        "workspace":identity.and_then(|v|v.workspace_id.as_deref()),"savedAt":modified,
        "instance":instance(&state,id).join("home/auth.json").is_file()}),
    )
}

struct Runtime {
    home: PathBuf,
    profile: DesktopProfile,
}

const NO_ALIAS: &str = "无法使用 ChatGPT 的程序包启动入口。请检查 Windows「应用执行别名」中的 chatgpt-desktop.exe，再重试。";

// Use the package-specific execution alias. Running the image under WindowsApps
// directly loses package identity, whereas shell activation cannot carry a
// per-instance CODEX_HOME and our sanitized child environment.
fn desktop_alias() -> Result<PathBuf, String> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(NO_ALIAS)?);
    let alias = local.join(r"Microsoft\WindowsApps\OpenAI.Codex_2p2nqsd0c76g0\chatgpt-desktop.exe");
    if !alias.is_absolute() || !is_app_execution_alias(&alias) {
        return Err(NO_ALIAS.into());
    }
    Ok(alias)
}

fn is_app_execution_alias(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            FindClose, FindFirstFileW, FILE_ATTRIBUTE_REPARSE_POINT, WIN32_FIND_DATAW,
        },
    };
    const IO_REPARSE_TAG_APPEXECLINK: u32 = 0x8000001b;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: wide is NUL-terminated, data is writable and the only valid
    // search handle is closed here. Inspect the link itself, not its target.
    unsafe {
        let handle = FindFirstFileW(wide.as_ptr(), &mut data);
        if handle == INVALID_HANDLE_VALUE {
            return false;
        }
        FindClose(handle);
    }
    data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && data.dwReserved0 == IO_REPARSE_TAG_APPEXECLINK
}

impl Runtime {
    fn default() -> Result<Self, String> {
        let home = codex::local_home().ok_or(STORE)?;
        file_store(&home)?;
        Ok(Self {
            home,
            profile: DesktopProfile::native()?,
        })
    }
    fn isolated(state: &AppState, id: Uuid) -> Self {
        let base = instance(state, id);
        Self {
            home: base.join("home"),
            profile: DesktopProfile::Isolated(base.join("window")),
        }
    }
    fn auth(&self) -> PathBuf {
        self.home.join("auth.json")
    }
    async fn call(
        &self,
        operation: &str,
        pid: Option<u32>,
        email: &str,
        proxy: Option<&ProxyPlan>,
    ) -> Result<String, String> {
        let response = self.inspect(operation, pid, email).await?;
        if operation != "launch" || !response.starts_with("start:") {
            return Ok(response);
        }
        let executable = PathBuf::from(&response[6..]);
        if !executable.is_absolute()
            || executable.file_name().and_then(|s| s.to_str()) != Some("ChatGPT.exe")
            || !executable.is_file()
        {
            return Err("找不到官方客户端。".into());
        }
        let alias = desktop_alias()?;
        let mut command = self.launch_command(&alias, &executable, proxy)?;
        let mut launched = command
            .spawn()
            .map_err(|e| format!("通过 Windows 程序包启动 Codex 失败。{e}"))?;
        tauri::async_runtime::spawn(async move {
            let _ = launched.wait().await;
        });
        self.inspect("ready", None, email).await
    }
    fn launch_command(
        &self,
        alias: &Path,
        executable: &Path,
        proxy: Option<&ProxyPlan>,
    ) -> Result<Command, String> {
        // Keep the working directory on the installed image, never the alias directory.
        let mut command = Command::new(alias);
        let dir = self.profile.directory();
        // The Store launcher chooses the Chromium lock before Electron applies
        // its environment override. Both must point to the same directory.
        let mut profile_arg = std::ffi::OsString::from("--user-data-dir=");
        profile_arg.push(dir);
        command
            .current_dir(executable.parent().ok_or(STORE)?)
            .env("CODEX_HOME", &self.home)
            .env("CODEX_ELECTRON_USER_DATA_PATH", dir)
            .arg(profile_arg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for name in [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "OPENAI_BASE_URL",
            "CODEX_HOME_OVERRIDE",
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "WEBVIEW2_USER_DATA_FOLDER",
            "NODE_OPTIONS",
        ] {
            command.env_remove(name);
        }
        if let Some(proxy) = proxy {
            proxy.apply_isolated(&mut command)?;
            for arg in proxy.chromium_args() {
                command.arg(arg);
            }
        }
        Ok(command)
    }
    async fn inspect(
        &self,
        operation: &str,
        pid: Option<u32>,
        email: &str,
    ) -> Result<String, String> {
        let exe = PathBuf::from(std::env::var_os("SystemRoot").ok_or("缺少 Windows 目录。")?)
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut child=Command::new(exe).args(["-NoProfile","-NoLogo","-NonInteractive","-Command",
            "$s=$env:ACCOUNT_DESK_SWITCH_SOURCE; Remove-Item Env:ACCOUNT_DESK_SWITCH_SOURCE; & ([scriptblock]::Create($s))"])
            .env("ACCOUNT_DESK_SWITCH_SOURCE",include_str!("desktop_switch.ps1"))
            .env("ACCOUNT_DESK_RUNTIME",include_str!("desktop_runtime.ps1"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(0x08000000).kill_on_drop(true)
            .spawn().map_err(|_|"无法调用桌面客户端。")?;
        let request = json!({"operation":operation,"home":self.home,"profile":self.profile,"pid":pid,"email":email});
        child
            .stdin
            .take()
            .ok_or(STORE)?
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|_| "无法发送桌面操作。")?;
        let out = timeout(
            Duration::from_secs(if operation == "ready" || operation == "stop" {
                26
            } else {
                16
            }),
            child.wait_with_output(),
        )
        .await
        .map_err(|_| WINDOW_TIMEOUT)?
        .map_err(|_| "无法确认窗口状态。")?;
        let line = std::str::from_utf8(&out.stdout).unwrap_or("").trim();
        match line {
            _ if line.starts_with("temporary:") && operation.starts_with("scan-") => Ok(line.to_owned()),
            "hidden" | "window" => Err(WINDOW_HIDDEN.into()),
            "launch" => Err(WINDOW_LATE.into()),
            "closed" | "opened" | "running" | "active-task" => Ok(line.to_owned()),
            _ if line.starts_with("open:") || line.starts_with("start:") => Ok(line.to_owned()),
            "still-running" => Err("复查后对应的 Codex 窗口进程仍在运行，未替换授权。请保存任务并正常退出该窗口。".into()),
            "unknown" => Err("无法确认对应的 Codex 进程是否已退出，未替换授权。请核对当前窗口。".into()),
            "identity" => Err("客户端已启动，尚未核对窗口邮箱。请打开侧栏并检查账号。".into()),
            "missing" => Err("未找到 Microsoft Store 版 Codex。".into()),
            "client-updated" => Err("检测到 Codex 客户端已更新，请重启正在运行的 Codex 窗口后再试。".into()),
            "other-running" => Err("检测到另一个 Codex 窗口或后台实例。请退出普通多开窗口后再临时登录。".into()),
            "ambiguous" => Err(desktop_switch::AMBIGUOUS_DESKTOP.into()),
            "unpackaged" => Err("当前 Codex 窗口没有正确的程序包身份，Skydive 无法启动。请先保存任务并从托盘退出该窗口，再用账号簿重新打开。".into()),
            "changed" => Err("窗口已发生变化，本次未替换授权。".into()),
            _ => Err("无法唯一确认 Codex 窗口，请检查客户端和后台进程。".into()),
        }
    }
}

trait Desktop {
    fn pick_auth(&self) -> Result<Option<PathBuf>, String>;
    fn progress(&self, attempt: Uuid, stage: &str);
    fn default_runtime(&self, launch: bool) -> Result<Runtime, String>;
    async fn live_temporary(&self, state: &AppState, exclusive: bool) -> Result<Vec<Uuid>, String>;
    async fn verify(
        &self,
        net: AccountClient<'_>,
        data: &[u8],
    ) -> Result<(Identity, crate::model::Observation), String>;
    async fn window(
        &self,
        runtime: &Runtime,
        op: &str,
        pid: Option<u32>,
        email: &str,
        proxy: Option<&ProxyPlan>,
    ) -> Result<String, String>;
}
impl Desktop for WebviewWindow {
    fn pick_auth(&self) -> Result<Option<PathBuf>, String> {
        use tauri::Manager;
        use tauri_plugin_dialog::DialogExt;
        let state = self.state::<AppState>();
        let Some(dir) = crate::rebind::ensure_json_dir(self, &state.path, false)? else {
            return Ok(None);
        };
        crate::selected_path(
            self.dialog()
                .file()
                .set_parent(self)
                .set_directory(dir)
                .set_title("选择本人的 Codex auth.json")
                .add_filter("Codex 授权文件", &["json"])
                .blocking_pick_file(),
        )
    }
    fn progress(&self, attempt: Uuid, stage: &str) {
        let _ = self.emit("desktop-step", json!({"attempt":attempt,"stage":stage}));
    }
    async fn live_temporary(&self, state: &AppState, exclusive: bool) -> Result<Vec<Uuid>, String> {
        // Query all live owners in one pass, independent of the number of old folders.
        let root = root(state).join("temporary");
        if !exclusive && !root.try_exists().map_err(|_| STORE)? {
            return Ok(Vec::new());
        }
        crate::identity::check_profile_path(&root)?;
        let scan = Runtime {
            home: root,
            profile: DesktopProfile::native()?,
        };
        let op = if exclusive {
            "scan-exclusive"
        } else {
            "scan-temporary"
        };
        let result = scan.inspect(op, None, "").await?;
        let list = result.strip_prefix("temporary:").ok_or(CHANGED)?;
        let mut ids = Vec::new();
        for value in list.split(',').filter(|s| !s.is_empty()) {
            let id = Uuid::parse_str(value).map_err(|_| CHANGED)?;
            if ids.contains(&id) {
                return Err(desktop_switch::AMBIGUOUS_DESKTOP.into());
            }
            ids.push(id);
        }
        Ok(ids)
    }
    fn default_runtime(&self, launch: bool) -> Result<Runtime, String> {
        // Fail before stopping a working client or replacing its authorization.
        if launch {
            desktop_alias()?;
        }
        Runtime::default()
    }
    async fn verify(
        &self,
        net: AccountClient<'_>,
        data: &[u8],
    ) -> Result<(Identity, crate::model::Observation), String> {
        preflight(net, data).await
    }
    async fn window(
        &self,
        runtime: &Runtime,
        op: &str,
        pid: Option<u32>,
        email: &str,
        proxy: Option<&ProxyPlan>,
    ) -> Result<String, String> {
        runtime.call(op, pid, email, proxy).await
    }
}

// Record the actual write boundary, independent of error wording. Even a
// failure while checking rollback eligibility must preserve the committed state.
#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
enum SwitchPhase {
    #[default]
    Unchanged,
    Submitted,
    Restored,
    Verified,
}

impl SwitchPhase {
    fn outcome(self, result: &Result<String, String>) -> &'static str {
        match self {
            Self::Submitted => "submitted",
            Self::Restored => "restored",
            Self::Verified if result.is_err() => "cleanup",
            _ if result.is_ok() => "success",
            _ => "failed",
        }
    }
}

struct Job<'a, D> {
    state: &'a AppState,
    window: &'a D,
    req: &'a Request,
    target: Target,
    sample: std::sync::Mutex<Option<crate::model::Observation>>,
    attempt: Arc<login::Attempt>,
}
impl<D: Desktop> Job<'_, D> {
    fn upstream(&self) -> AccountClient<'_> {
        self.state
            .upstream_limits
            .account(self.req.id, &self.target.proxy)
    }

    async fn verify(&self, raw: &[u8]) -> Result<Identity, String> {
        let initial = self.window.verify(self.upstream(), raw).await;
        let (id, obs) = match initial {
            // Never repeat a login, token rotation, rate-limited read or denial.
            Err(e)
                if matches!(
                    e.as_str(),
                    crate::desktop_monitor::CONNECTION_LOST | crate::desktop_monitor::GATEWAY
                ) =>
            {
                self.step("在线核对暂时中断，正在重试");
                let mut signal = self.attempt.subscribe();
                tokio::select! {
                    _ = login::cancelled(&mut signal) => return Err(CANCEL.into()),
                    _ = tokio::time::sleep(Duration::from_millis(450)) => {}
                }
                self.guard(Some(&identify(raw)?))?;
                self.window.verify(self.upstream(), raw).await?
            }
            other => other?,
        };
        if !same(&id, &identify(raw)?) {
            return Err(CHANGED.into());
        }
        self.guard(Some(&id))?;
        *self.sample.lock().map_err(|_| CHANGED)? = Some(obs);
        Ok(id)
    }
    fn step(&self, stage: &str) {
        self.window.progress(self.req.attempt, stage);
    }
    fn guard(&self, id: Option<&Identity>) -> Result<(), String> {
        let mut inner = self.state.guard()?;
        self.guard_locked(&mut inner, id)
    }
    fn guard_locked(&self, inner: &mut crate::Inner, id: Option<&Identity>) -> Result<(), String> {
        if self.attempt.stage() == login::Stage::Cancelling {
            return Err(CANCEL.into());
        }
        let current = self.req.check_locked(inner, &self.state.path, id)?;
        if current.proxy != self.target.proxy || current.browser != self.target.browser {
            return Err("登录设置已变更，请重新确认。".into());
        }
        Ok(())
    }
    fn pin_verified(&self, id: &Identity) -> Result<(), String> {
        self.guard(Some(id))?;
        let mut inner = self.state.guard()?;
        if inner.generation != self.req.vault_generation {
            return Err(crate::LOCKED.into());
        }
        let vault = inner.vault()?;
        let row = get_account(&vault.book.accounts, self.req.id)?;
        vault.check_edit_version(row, Some(&self.req.edit_version))?;
        ownership::validate(
            &vault.book.accounts,
            self.req.id,
            id.user_id.as_deref(),
            id.workspace_id.as_deref(),
        )?;
        if row
            .owner
            .as_ref()
            .is_some_and(|owner| owner.workspace_id.is_some())
        {
            return Ok(());
        }
        let mut book = vault.book.clone();
        let mut observation = codex::initial_observation(id);
        observation.online_verified_at = Some(crate::model::now());
        ownership::pin(
            crate::get_account_mut(&mut book.accounts, self.req.id)?,
            &observation,
        );
        vault.commit(&self.state.path, book)
    }
    fn commit(&self, id: &Identity) -> Result<(), String> {
        self.guard(Some(id))?;
        self.attempt
            .begin_commit()
            .then_some(())
            .ok_or_else(|| CANCEL.into())
    }

    async fn stage(&self, existing: Option<&[u8]>) -> Result<Bytes, String> {
        self.guard(None)?;
        self.step(if existing.is_some() {
            "更新本机授权"
        } else {
            "等待浏览器授权"
        });
        let browser = &self.target.browser;
        if existing.is_none() {
            browser::check_account_browser(browser, &self.target.proxy)?;
        }
        let result = codex::stage_desktop(
            self.upstream(),
            &self.attempt,
            existing,
            |url| browser::open_account_authorization(browser, url, false, &self.target.proxy),
            (self.req.automatic && self.target.password).then_some(
                |url: Zeroizing<String>| async move {
                    let mut opened = false;
                    let filled = desktop_switch::fill_browser_login(
                        self.state,
                        LoginSource::Local(self.req.id),
                        &self.target.email,
                        self.req.vault_generation,
                        browser,
                        LoginTarget::Staging {
                            url: &url,
                            version: &self.req.edit_version,
                            proxy: &self.target.proxy,
                            opened: &mut opened,
                        },
                    )
                    .await;
                    if self.target.proxy.is_explicit() && !opened {
                        return Err(filled
                            .err()
                            .unwrap_or_else(|| browser::FIXED_OPEN_FAILED.into()));
                    }
                    if let Err(reason) = filled {
                        use desktop_switch::{
                            EMAIL_CODE_MANUAL, PASSWORD_FIELD, PASSWORD_NEXT, PASSWORD_SUBMIT,
                        };
                        self.step(match reason.as_str() {
                            PASSWORD_FIELD | PASSWORD_SUBMIT | PASSWORD_NEXT
                            | EMAIL_CODE_MANUAL => &reason,
                            _ if self.target.proxy.is_explicit() => {
                                "请在已打开的固定出口浏览器窗口中手动完成授权"
                            }
                            _ => "请在浏览器手动完成授权，未打开可复制授权链接",
                        });
                    }
                    Ok(())
                },
            ),
        )
        .await;
        let data = match result {
            Err(login::Error::Cancelled) => return Err(CANCEL.into()),
            Err(login::Error::Failed(msg)) => return Err(msg),
            Ok(data) => data,
        };
        let id = identify(&data)?;
        if existing.is_none() && self.req.action == Action::Authorize {
            self.guard(None)?;
            if !id.email.eq_ignore_ascii_case(&self.target.email) {
                return Err(CHANGED.into());
            }
        } else {
            self.guard(Some(&id))?;
        }
        Ok(data)
    }

    async fn verify_renewal(
        &self,
        prior: &[u8],
        staged: Result<Bytes, String>,
        saved: Option<&Path>,
    ) -> Result<(Bytes, Identity), String> {
        let raw = match staged {
            Err(e) if e == codex::Failure::Auth.message() => {
                Err("Codex 拒绝续期，请重新授权。".into())
            }
            Err(e) if e == codex::Failure::SignedOut.message() => {
                Err("Codex 未检测到登录，请重新授权。".into())
            }
            other => other,
        }?;
        if !same(&identify(prior)?, &identify(&raw)?) {
            return Err(CHANGED.into());
        }
        if let Some(path) = saved.filter(|_| raw.as_slice() != prior) {
            // Keep a rotated credential even if the next network request fails.
            save(path, self.req.id, &raw)?;
        }
        // A successful renewal may leave the credential unchanged.
        // Only an online identity check can authorize the switch.
        self.step("重新核对账号和工作区");
        let id = self.verify(&raw).await.map_err(|e| {
            if e == crate::desktop_monitor::REAUTH {
                "再次查询额度仍返回 HTTP 401，未切换账号。请核对工作区后重试。".to_owned()
            } else {
                e
            }
        })?;
        Ok((raw, id))
    }
    async fn recover_instance(&self, path: &Path) -> Result<(Bytes, Identity), String> {
        let runtime = Runtime::isolated(self.state, self.req.id);
        file_store(&runtime.home)?;
        let auth = runtime.auth();
        let mut raw = optional_read(&auth)?.ok_or("本机没有可用授权，请先授权 Codex。")?;
        self.guard(Some(&identify(&raw)?))?;
        self.step("核对已有独立实例的授权");
        let id = self.verify(&raw).await?;
        self.pin_verified(&id)?;
        let status = self
            .window
            .window(&runtime, "inspect", None, "", None)
            .await?;
        if status == "active-task" {
            return Err(BUSY.into());
        }
        if status != "closed" {
            let pid = status
                .strip_prefix("open:")
                .and_then(|p| p.parse().ok())
                .ok_or(CHANGED)?;
            self.commit(&id)?;
            self.step("退出原独立实例并回收授权");
            let closed = self
                .window
                .window(&runtime, "stop", Some(pid), "", None)
                .await?;
            if closed != "closed" {
                return Err("独立实例仍在运行，请退出后重试。".into());
            }
            let latest = read(&auth)?;
            if latest != raw {
                if !same(&id, &identify(&latest)?) || !same(&id, &self.verify(&latest).await?) {
                    return Err(CHANGED.into());
                }
                raw = latest;
            }
        }
        self.guard(Some(&id))?;
        if read(&auth)? != raw || path.exists() {
            return Err(CHANGED.into());
        }
        save(path, self.req.id, &raw)?;
        remove(&auth)?;
        Ok((raw, id))
    }
    fn finish_authorization(
        &self,
        path: &Path,
        raw: &[u8],
        obs: crate::model::Observation,
    ) -> Result<String, String> {
        self.guard(None)?;
        let id = identify(raw)?;
        if !matches!(self.req.action, Action::Authorize | Action::ImportAuth)
            || id.workspace_id != obs.workspace_id
            || id.user_id != obs.user_id
            || !id.email.eq_ignore_ascii_case(&self.target.email)
            || !obs
                .email
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(&id.email))
            || obs.online_verified_at.is_none()
            || obs.identity_unverified
            || !matches!(obs.state, crate::model::ConnectionState::Connected)
        {
            return Err(CHANGED.into());
        }
        let mut inner = self.state.guard()?;
        inner.expire();
        if inner.generation != self.req.vault_generation {
            return Err(crate::LOCKED.into());
        }
        let vault = inner.vault()?;
        let row = get_account(&vault.book.accounts, self.req.id)?;
        vault.check_edit_version(row, Some(&self.req.edit_version))?;
        device_book::guard_desktop(vault, &self.state.path, self.req.id)?;
        row.require_stable_link()?;
        if row.is_manually_unavailable()
            || row.archived_at.is_some()
            || row
                .desktop
                .as_ref()
                .is_some_and(|old| old.checked_at > obs.checked_at)
            || vault
                .book
                .accounts
                .iter()
                .filter(|a| a.info.email.eq_ignore_ascii_case(&id.email))
                .count()
                != 1
        {
            return Err(CHANGED.into());
        }
        let mut book = vault.book.clone();
        let moved = ownership::reconcile_login(&mut book.accounts, self.req.id, &obs)?;
        let row = crate::get_account_mut(&mut book.accounts, self.req.id)?;
        ownership::pin(row, &obs);
        row.record_desktop(obs);
        let free = row.info.plan == crate::model::Plan::Free;
        let prior = optional_read(path)?;
        if !self.attempt.begin_commit() {
            return Err(CANCEL.into());
        }
        save(path, self.req.id, raw)?;
        if let Err(error) = vault.commit(&self.state.path, book) {
            if let Some(before) = prior {
                vault::write_atomic(path, &before)?;
            } else {
                remove(path)?;
            }
            return Err(error);
        }
        inner.monitor.resume(self.req.id);
        if moved
            && inner
                .verified_desktop
                .as_ref()
                .and_then(|v| v.account(self.req.vault_generation))
                == Some(self.req.id)
        {
            inner.verified_desktop = None;
        }
        Ok(if free && self.target.prefer_team {
            "已授权，在线核验显示当前为 Free，已更新订阅状态。"
        } else {
            "已核验并保存授权。下次点「一键切换」即可。"
        }
        .into())
    }
    async fn prepare(&self, path: &Path) -> Result<(Bytes, Identity), String> {
        if !path.try_exists().map_err(|_| STORE)? {
            return self.recover_instance(path).await;
        }
        let mut raw = load(path, self.req.id)?;
        self.guard(Some(&identify(&raw)?))?;
        self.step("在线核对邮箱、身份和工作区");
        let id = match self.verify(&raw).await {
            Ok(id) => id,
            Err(e) if e == crate::desktop_monitor::REAUTH && path.is_file() => {
                let staged = self.stage(Some(&raw)).await;
                let (updated, id) = self.verify_renewal(&raw, staged, Some(path)).await?;
                raw = updated;
                id
            }
            Err(e) => return Err(e),
        };
        self.pin_verified(&id)?;
        save(path, self.req.id, &raw)?;
        Ok((raw, id))
    }

    async fn probe(&self, runtime: &Runtime, id: &Identity) -> Result<Option<u32>, String> {
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        let mut retries = [350, 900].into_iter();
        loop {
            self.guard(Some(id))?;
            let status = match self.window.window(runtime, "probe", None, "", None).await {
                Err(e) if e == WINDOW_HIDDEN => {
                    let Some(delay) = retries.next() else {
                        return Err(e);
                    };
                    self.step("窗口尚未就绪，正在重新检测");
                    let mut signal = self.attempt.subscribe();
                    tokio::select! {
                        _ = login::cancelled(&mut signal) => return Err(CANCEL.into()),
                        _ = tokio::time::sleep(Duration::from_millis(delay)) => {}
                    }
                    continue;
                }
                other => other?,
            };
            if status == "closed" {
                return Ok(None);
            }
            if status == "active-task" {
                if !self.req.wait_for_idle || std::time::Instant::now() >= deadline {
                    return Err(BUSY.into());
                }
                self.step("检测到运行中任务，正在等待");
                let mut signal = self.attempt.subscribe();
                tokio::select! {
                    _=login::cancelled(&mut signal)=>return Err(CANCEL.into()),
                    _=tokio::time::sleep(Duration::from_secs(4))=>{}
                }
                continue;
            }
            return status
                .strip_prefix("open:")
                .and_then(|p| p.parse().ok())
                .map(Some)
                .ok_or_else(|| "无法确认桌面进程。".into());
        }
    }

    // Restore local credentials independently of permission to reopen a window.
    // Re-read the outgoing account after rollback, never default to a shared proxy.
    async fn reopen_previous(
        &self,
        runtime: &Runtime,
        old: &Identity,
        previous: Option<SwitchSource>,
    ) -> Result<(), String> {
        let proxy = {
            let mut inner = self.state.guard()?;
            if inner.generation != self.req.vault_generation {
                return Err(crate::LOCKED.into());
            }
            let vault = inner.vault()?;
            let source = switch_source(vault, &self.state.path, old)?;
            if Some(source) != previous {
                return Err(CHANGED.into());
            }
            let SwitchSource::Known(account) = source else {
                return Err("原账号已被收回。".into());
            };
            let row = get_account(&vault.book.accounts, account.id)?;
            if row.archived_at.is_some() || row.is_manually_unavailable() {
                return Err("原账号已归档、冻结或停用。".into());
            }
            ProxyPlan::resolve(&vault.book, account.id)?
        };
        self.window
            .window(runtime, "launch", None, &old.email, Some(&proxy))
            .await?;
        Ok(())
    }

    async fn launch(&self, runtime: &Runtime, id: &Identity) -> Result<(), String> {
        self.step("启动并核对客户端");
        let first = self
            .window
            .window(runtime, "launch", None, &id.email, Some(&self.target.proxy))
            .await;
        let status = match first {
            Err(e) if matches!(e.as_str(), WINDOW_LATE | WINDOW_HIDDEN | WINDOW_TIMEOUT) => {
                // Recheck only. Never launch a second instance or replace a rotated session.
                self.guard(Some(id))?;
                if !same(id, &identify(&read(&runtime.auth())?)?) {
                    return Err(CHANGED.into());
                }
                self.step("等待窗口就绪，正在复核");
                self.window
                    .window(runtime, "ready", None, &id.email, None)
                    .await?
            }
            other => other?,
        };
        if status != "opened" || !same(id, &identify(&read(&runtime.auth())?)?) {
            return Err("客户端登录结果待核对，请在窗口中检查邮箱与工作区。".into());
        }
        self.guard(Some(id))
    }

    // Inspect every live temporary profile before the first exit. Never close
    // unrelated multi-open profiles or continue on an unknown process state.
    async fn close_temporary(&self, id: &Identity) -> Result<(), String> {
        let mut open = Vec::new();
        for key in self
            .window
            .live_temporary(self.state, self.req.action == Action::FreshInstance)
            .await?
        {
            let runtime = temporary(self.state, key);
            let status = self
                .window
                .window(&runtime, "inspect", None, "", None)
                .await?;
            match status.as_str() {
                "closed" => continue,
                "active-task" => return Err(BUSY.into()),
                _ => {
                    let pid = status
                        .strip_prefix("open:")
                        .and_then(|s| s.parse::<u32>().ok())
                        .ok_or(CHANGED)?;
                    open.push((key, runtime, pid));
                }
            }
        }
        for (key, runtime, pid) in open {
            self.commit(id)?;
            self.step("退出上次的临时窗口并复查后台");
            if self
                .window
                .window(&runtime, "stop", Some(pid), "", None)
                .await?
                != "closed"
                || self
                    .window
                    .window(&runtime, "status", None, "", None)
                    .await?
                    != "closed"
            {
                return Err("临时窗口仍在后台运行，已停止切换。".into());
            }
            if temporary_stamp(self.state, key).is_some() {
                self.step("保存用量并清理已退出的临时实例");
                clear_temporary(self.state, key, self.req.vault_generation)?;
            }
        }
        Ok(())
    }

    async fn fresh_instance(&self) -> Result<String, String> {
        let account = self.req.id;
        let saved = cache(self.state, account);
        let main = self.window.default_runtime(true)?;
        fs::create_dir_all(&main.home).map_err(|_| STORE)?;
        let _writer = lock_default_home(&main.home)?;
        let before = optional_read(&main.auth())?;
        let current = before.as_ref().filter(|data| {
            identify(data).is_ok_and(|a| a.email.eq_ignore_ascii_case(&self.target.email))
        });
        let mut raw = match current {
            Some(data) => data.clone(),
            None if saved.is_file() => load(&saved, account)?,
            None => return Err("请先保存本机 Codex 授权，再打开临时实例。".into()),
        };
        self.guard(Some(&identify(&raw)?))?;
        self.step("在线核对目标账号和工作区");
        let id = self.verify(&raw).await?;
        self.pin_verified(&id)?;
        let runtime = temporary(self.state, account);
        self.step("检查主窗口和临时窗口的任务");
        let pid = self.probe(&main, &id).await?;
        if optional_read(&main.auth())? != before
            || (current.is_none() && load(&saved, account)? != raw)
        {
            return Err("本机授权发生变化，请重新确认。".into());
        }
        self.close_temporary(&id).await?;
        self.commit(&id)?;
        if let Some(pid) = pid {
            self.step("正常退出主窗口并复查后台");
            match self
                .window
                .window(&main, "stop", Some(pid), "", None)
                .await?
                .as_str()
            {
                "closed" => (),
                "active-task" => return Err(BUSY.into()),
                _ => return Err("主窗口尚未退出，未打开临时实例。".into()),
            }
        }
        if self.window.window(&main, "status", None, "", None).await? != "closed"
            || self
                .window
                .window(&runtime, "status", None, "", None)
                .await?
                != "closed"
        {
            return Err("Codex 仍在后台运行，已停止临时登录。".into());
        }
        if current.is_some() {
            let latest = read(&main.auth())?;
            if latest != raw {
                if !same(&id, &identify(&latest)?) || !same(&id, &self.verify(&latest).await?) {
                    return Err(CHANGED.into());
                }
                raw = latest;
            }
        } else if load(&saved, account)? != raw {
            return Err(CHANGED.into());
        }
        self.guard(Some(&id))?;
        self.step("清理上次的临时数据，创建全新实例");
        clear_temporary(self.state, account, self.req.vault_generation)?;
        let base = temporary_base(self.state, account);
        fs::create_dir_all(base.parent().ok_or(STORE)?).map_err(|_| STORE)?;
        fs::create_dir(&base).map_err(|_| "无法创建临时实例。")?;
        fs::write(base.join(TEMP_MARKER), account.to_string()).map_err(|_| STORE)?;
        fs::write(base.join(EXIT_TICKET), Uuid::new_v4().to_string()).map_err(|_| STORE)?;
        fs::create_dir(&runtime.home).map_err(|_| STORE)?;
        fs::create_dir(runtime.profile.directory()).map_err(|_| STORE)?;
        crate::identity::ensure_installation_id(&runtime.home)?;
        // Windows routes completion toast clicks to the package default profile.
        // Seed only the newly-created temporary home before its first startup.
        vault::write_atomic(
            &runtime.home.join(".codex-global-state.json"),
            br#"{"notifications-turn-mode":"off"}"#,
        )?;
        self.guard(Some(&id))?;
        persist_if_unchanged(&runtime.auth(), None, &raw)?;
        self.launch(&runtime, &id).await?;
        Ok("已用目标账号打开临时实例。完全退出临时窗口后自动清理本次数据。".into())
    }

    async fn independent(&self) -> Result<String, String> {
        let runtime = Runtime::isolated(self.state, self.req.id);
        let path = runtime.auth();
        let running = match self
            .window
            .window(&runtime, "probe", None, "", None)
            .await?
            .as_str()
        {
            "running" => true,
            "closed" => false,
            _ => return Err("无法确认独立窗口。".into()),
        };
        if self.req.action == Action::ForgetInstance {
            if running {
                return Err("请先退出该账号的独立窗口。".into());
            }
            self.guard(None)?;
            remove(&path)?;
            return Ok("已清除独立实例的文件授权，保留本机会话。".into());
        }
        fs::create_dir_all(&runtime.home).map_err(|_| "无法创建独立目录。")?;
        file_store(&runtime.home)?;
        let prior = optional_read(&path)?;
        let mut raw = if let Some(existing) = &prior {
            existing.clone()
        } else {
            if running {
                return Err("正在运行的实例没有可用授权，请在该窗口登录。".into());
            }
            self.stage(None).await?
        };
        self.guard(Some(&identify(&raw)?))?;
        self.step("核对独立实例的账号和工作区");
        let id = match self.verify(&raw).await {
            Err(e) if e == crate::desktop_monitor::REAUTH && !running && prior.is_some() => {
                let staged = self.stage(Some(&raw)).await;
                let (updated, id) = self.verify_renewal(&raw, staged, None).await?;
                raw = updated;
                id
            }
            result => result?,
        };
        self.pin_verified(&id)?;
        self.commit(&id)?;
        if !running && prior.as_ref() != Some(&raw) {
            if self
                .window
                .window(&runtime, "probe", None, "", None)
                .await?
                != "closed"
            {
                return Err(CHANGED.into());
            }
            persist_if_unchanged(&path, prior.as_ref().map(|b| b.as_slice()), &raw)?;
        } else if !same(&id, &identify(&read(&path)?)?) {
            return Err(CHANGED.into());
        }
        self.launch(&runtime, &id).await?;
        Ok("独立实例已核验，默认窗口保持原账号。".into())
    }

    async fn revoke_profile(&self, runtime: Runtime) -> Result<(), String> {
        let default = matches!(runtime.profile, DesktopProfile::Native(_));
        let path = runtime.auth();
        let Some(raw) = optional_read(&path)? else {
            return Ok(());
        };
        let identity = identify(&raw)?;
        if !identity.email.eq_ignore_ascii_case(&self.target.email) {
            return if default { Ok(()) } else { Err(CHANGED.into()) };
        }
        file_store(&runtime.home)?;
        self.guard(Some(&identity))?;
        let _writer = if default {
            Some(exclusive(&runtime.home.join(".account-desk-switch.lock"))?)
        } else {
            None
        };
        // A synced freeze or startup sweep must never focus or quit a running client.
        let passive = self.req.action == Action::RevokeFrozen && self.req.automatic;
        let op = if passive { "status" } else { "inspect" };
        let status = self.window.window(&runtime, op, None, "", None).await?;
        if status == "active-task" {
            return Err("Codex 有任务正在运行。请等任务结束后再解除授权。".into());
        }
        if status != "closed" {
            if passive {
                return Err("请退出对应的 Codex 窗口后再解除授权。".into());
            }
            let pid = status
                .strip_prefix("open:")
                .and_then(|p| p.parse().ok())
                .ok_or(CHANGED)?;
            self.guard(Some(&identity))?;
            if read(&path)? != raw {
                return Err(CHANGED.into());
            }
            self.step(if default {
                "正在退出默认 Codex 窗口"
            } else {
                "正在退出独立 Codex 窗口"
            });
            if self
                .window
                .window(&runtime, "stop", Some(pid), "", None)
                .await?
                != "closed"
            {
                return Err("Codex 仍在运行，请先结束任务并退出该窗口。".into());
            }
        }
        // A clean exit may refresh the file. Never remove a replacement login.
        self.guard(Some(&identity))?;
        file_store(&runtime.home)?;
        let Some(latest) = optional_read(&path)? else {
            return Ok(());
        };
        if latest != raw {
            return Err(CHANGED.into());
        }
        remove(&path)?;
        if default {
            self.state.guard()?.verified_desktop = None;
        }
        Ok(())
    }

    async fn revoke(&self) -> Result<String, String> {
        self.guard(None)?;
        if !self.attempt.begin_commit() {
            return Err(CANCEL.into());
        }
        // Clear each store independently, even when another profile is busy.
        let saved = remove(&cache(self.state, self.req.id));
        let isolated = self
            .revoke_profile(Runtime::isolated(self.state, self.req.id))
            .await;
        let temp = self
            .revoke_profile(temporary(self.state, self.req.id))
            .await;
        let current = match self.window.default_runtime(false) {
            Ok(runtime) => self.revoke_profile(runtime).await,
            Err(reason) => Err(reason),
        };
        let mut failures = Vec::new();
        for (label, result) in [
            ("换号缓存", saved),
            ("独立实例", isolated),
            ("临时实例", temp),
            ("默认窗口", current),
        ] {
            if let Err(reason) = result {
                failures.push(format!("{label}：{reason}"));
            }
        }
        if !failures.is_empty() {
            return Err(format!("本机授权未完全解除。{}", failures.join(" ")));
        }
        Ok("已解除该账号的本机桌面授权，保留会话记录。".into())
    }

    fn outgoing(&self, raw: &[u8]) -> Result<SwitchSource, String> {
        let id = identify(raw)?;
        let mut inner = self.state.guard()?;
        let vault = inner.vault()?;
        switch_source(vault, &self.state.path, &id)
    }

    #[cfg(test)]
    async fn run(&self) -> Result<String, String> {
        self.run_tracked(&mut SwitchPhase::default()).await
    }

    async fn run_tracked(&self, phase: &mut SwitchPhase) -> Result<String, String> {
        if matches!(
            self.req.action,
            Action::Authorize
                | Action::ImportAuth
                | Action::Instance
                | Action::FreshInstance
                | Action::Switch
        ) {
            self.upstream().check()?;
        }
        let path = cache(self.state, self.req.id);
        if self.req.action == Action::Forget {
            remove(&path)?;
            return Ok("已清除快速换号缓存，当前桌面登录不变。".into());
        }
        if matches!(self.req.action, Action::Revoke | Action::RevokeFrozen) {
            return self.revoke().await;
        }
        if self.req.action == Action::FreshInstance {
            return self.fresh_instance().await;
        }
        if matches!(self.req.action, Action::Instance | Action::ForgetInstance) {
            return self.independent().await;
        }
        if matches!(self.req.action, Action::Authorize | Action::ImportAuth) {
            let raw = if self.req.action == Action::ImportAuth {
                self.guard(None)?;
                self.step("选择 Codex 授权文件");
                let Some(file) = self.window.pick_auth()? else {
                    return Err("已取消选择，原授权不变。".into());
                };
                self.guard(None)?;
                if !file.is_file()
                    || !file
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                {
                    return Err("请选择 Codex 的 auth.json 文件。".into());
                }
                let data =
                    read(&file).map_err(|_| "无法读取文件，请选择不超过 1 MB 的 auth.json。")?;
                let id = identify(&data)
                    .map_err(|_| "授权文件无效，请选择使用 ChatGPT 登录生成的 auth.json。")?;
                if !id.email.eq_ignore_ascii_case(&self.target.email) {
                    return Err("文件邮箱与目标账号不符，未导入。".into());
                }
                self.guard(Some(&id))?;
                data
            } else {
                self.stage(None).await?
            };
            self.step("在线核对账号、工作区和套餐");
            let (id, obs) = if self.target.prefer_team {
                crate::desktop_monitor::verify_desktop(self.upstream(), &raw, true).await?
            } else {
                self.window.verify(self.upstream(), &raw).await?
            };
            if !same(&id, &identify(&raw)?) {
                return Err(CHANGED.into());
            }
            return self.finish_authorization(&path, &raw, obs);
        }
        if let Some(options) = self.req.fresh {
            options.validate()?;
        }
        let runtime = self.window.default_runtime(true)?;
        // A second Account Desk data directory may be using the same desktop.
        fs::create_dir_all(&runtime.home).map_err(|_| STORE)?;
        let _writer = lock_default_home(&runtime.home)?;
        let auth = runtime.auth();
        let before = optional_read(&auth)?;
        let previous = before.as_deref().map(|d| self.outgoing(d)).transpose()?;
        // Switching may write the outgoing account's cache as well.
        let _outgoing = match previous {
            Some(SwitchSource::Known(source)) if source.id != self.req.id => Some(
                self.state
                    .codex_jobs
                    .foreground(crate::CodexJob::Outgoing(source.id))
                    .await?,
            ),
            _ => None,
        };
        let already_active = matches!(previous,Some(SwitchSource::Known(m)) if m.id == self.req.id && !m.stale_email);
        let refresh_current = already_active && self.req.fresh.is_some();
        if already_active && !refresh_current {
            let current = before.as_deref().ok_or(CHANGED)?;
            match self.verify(current).await {
                Ok(id) => {
                    self.pin_verified(&id)?;
                    self.commit(&id)?;
                    self.close_temporary(&id).await?;
                    // Opening an already active account is not a switch. Keep
                    // the current installation, including a global reset.
                    if crate::identity::read_installation_id(&runtime.home)?.is_none() {
                        let target = default_installation_for(
                            &self.state.guard()?.vault()?.book,
                            self.req.id,
                        );
                        crate::identity::InstallationChange::apply(
                            &runtime.home,
                            target.as_deref(),
                        )?;
                    }
                    self.launch(&runtime, &id).await?;
                    return Ok("目标账号已在默认桌面登录，已核对工作区。".into());
                }
                Err(e) if e == crate::desktop_monitor::REAUTH => {}
                Err(e) => return Err(e),
            }
        }
        if already_active
            && !refresh_current
            && !path.is_file()
            && !has_instance(self.state, self.req.id)
        {
            return Err(crate::desktop_monitor::REAUTH.into());
        }
        let (mut raw, id) = if refresh_current {
            let data = before.as_ref().ok_or(CHANGED)?;
            self.step("核对当前登录，保留本机授权");
            let verified = self.verify(data).await?;
            self.pin_verified(&verified)?;
            (data.clone(), verified)
        } else {
            self.prepare(&path).await?
        };
        if already_active && !same(&id, &identify(before.as_ref().ok_or(CHANGED)?)?) {
            return Err(CHANGED.into());
        }
        self.step("检查桌面运行中的任务");
        let checked = std::time::Instant::now();
        let pid = self.probe(&runtime, &id).await?;
        if checked.elapsed() > Duration::from_secs(30) {
            self.step("重新核对目标授权");
            if !same(&id, &self.verify(&raw).await?) {
                return Err(CHANGED.into());
            }
        }
        self.guard(Some(&id))?;
        if let Some(old) = before.as_ref() {
            if Some(self.outgoing(old)?) != previous {
                return Err(CHANGED.into());
            }
        }
        if optional_read(&auth)? != before {
            return Err("桌面授权已变化，请重新确认。".into());
        }
        self.close_temporary(&id).await?;
        // Cancellation is accepted up to the first window mutation.
        self.commit(&id)?;
        if let Some(pid) = pid {
            self.step("正在正常退出旧窗口");
            let status = self
                .window
                .window(&runtime, "stop", Some(pid), "", None)
                .await?;
            if status == "active-task" {
                return Err(BUSY.into());
            }
            if status != "closed" {
                return Err("客户端尚未退出，本次未替换授权。".into());
            }
        }
        // A clean exit may persist a newer session. Preserve it only if the
        // original account, user and workspace still match.
        let latest = optional_read(&auth)?;
        let before = if latest == before {
            before
        } else {
            let old = before.as_ref().ok_or(CHANGED)?;
            let new = latest.as_ref().ok_or(CHANGED)?;
            if pid.is_none()
                || (already_active && !refresh_current)
                || !same(&identify(old)?, &identify(new)?)
                || self.outgoing(new)? != previous.ok_or(CHANGED)?
            {
                return Err("退出期间桌面身份发生变化，已保留最新登录，未切换。".into());
            }
            if refresh_current {
                raw = new.clone();
            }
            latest
        };
        self.step("保存原账号并切换授权");
        if self.req.fresh.is_some() {
            self.step("准备主窗口新设备环境");
        }
        let mut main_change = None;
        let result = (|| -> Result<(), String> {
            file_store(&runtime.home)?;
            // A delivery must not revoke the target or purge the outgoing cache
            // between these last checks and the local file replacement.
            let mut inner = self.state.guard()?;
            self.guard_locked(&mut inner, Some(&id))?;
            if let Some(old) = before.as_ref() {
                let source = switch_source(inner.vault()?, &self.state.path, &identify(old)?)?;
                if Some(source) != previous {
                    return Err(CHANGED.into());
                }
                if let SwitchSource::Known(source) = source {
                    if source.id != self.req.id {
                        let saved = cache(self.state, source.id);
                        // Never overwrite a newer login made under the new address.
                        if !source.stale_email || !saved.try_exists().map_err(|_| STORE)? {
                            save(&saved, source.id, old)?;
                        }
                    }
                }
            }
            let vault = inner.vault()?;
            // A one-off reset must not become the shared identity of all
            // later accounts that use the default settings.
            if self.req.fresh.is_some_and(|options| options.installation)
                && vault.book.default_installation_id.is_none()
            {
                let mut book = vault.book.clone();
                book.default_installation_id = Some(
                    crate::identity::read_installation_id(&runtime.home)?
                        .unwrap_or_else(|| Uuid::new_v4().to_string()),
                );
                vault.commit(&self.state.path, book)?;
            }
            let target = default_installation_for(&vault.book, self.req.id);
            main_change = Some(MainChange::apply(
                &runtime.home,
                runtime.profile.directory(),
                target.as_deref(),
                self.req.fresh,
            )?);
            if refresh_current {
                if optional_read(&auth)? != before {
                    return Err(CHANGED.into());
                }
                Ok(())
            } else {
                persist_if_unchanged(&auth, before.as_deref().map(Vec::as_slice), &raw)
            }
        })();
        if let Err(e) = result {
            if let Some(change) = main_change {
                change.restore(&runtime.home)?;
            }
            if let Some(data) = before
                .as_ref()
                .filter(|_| pid.is_some() && optional_read(&auth).ok().as_ref() == Some(&before))
            {
                let old = identify(data)?;
                if let Err(reason) = self.reopen_previous(&runtime, &old, previous).await {
                    return Err(format!("未替换桌面授权。{e} 原窗口未自动重开。{reason}"));
                }
            }
            return Err(format!("未替换桌面授权。{e}"));
        }
        *phase = SwitchPhase::Submitted;
        let cleanup = if refresh_current {
            Ok(())
        } else {
            remove(&path)
        };
        if let Err(e) = self.launch(&runtime, &id).await {
            // Never silently change auth under a live process, even for rollback.
            if self
                .window
                .window(&runtime, "probe", None, "", None)
                .await
                .as_deref()
                == Ok("closed")
                && optional_read(&auth)?.as_ref() == Some(&raw)
            {
                if !refresh_current {
                    save(&path, self.req.id, &raw)?;
                }
                if let Some(old) = before.as_ref() {
                    let prior = identify(old)?;
                    if !refresh_current {
                        persist_if_unchanged(&auth, Some(&raw), old)?;
                    }
                    *phase = SwitchPhase::Restored;
                    if let Some(change) = main_change {
                        change.restore(&runtime.home)?;
                    }
                    if let Err(reason) = self.reopen_previous(&runtime, &prior, previous).await {
                        return Err(format!(
                            "启动未完成，已恢复原授权。{e} 原窗口未自动重开。{reason}"
                        ));
                    }
                    return Err(format!("启动未完成，已恢复原授权。{e}"));
                }
            }
            if self.req.fresh.is_some() {
                return Err(format!(
                    "{e} 换新已提交，未确认窗口状态，已保留可能存在的 .reset- 备份。"
                ));
            }
            return Err(e);
        }
        *phase = SwitchPhase::Verified;
        let summary = main_change.map(MainChange::finish).transpose()?;
        cleanup.map_err(|_| "已成功切换。重复缓存未清除，请在本机授权中核对。")?;
        if self.req.fresh.is_some() {
            return Ok(format!(
                "已切换账号并完成换新。{}。",
                summary.unwrap_or_default()
            ));
        }
        Ok("已启动目标窗口，已核对本机授权和工作区。".into())
    }
}

fn exclusive(path: &Path) -> Result<fs::File, String> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .map_err(|_| "无法锁定桌面授权目录。")?;
    fs2::FileExt::try_lock_exclusive(&file).map_err(|_| "其他换号操作尚未结束。")?;
    Ok(file)
}
fn optional_read(path: &Path) -> Result<Option<Bytes>, String> {
    if path.try_exists().map_err(|_| STORE)? {
        read(path).map(Some)
    } else {
        Ok(None)
    }
}
fn persist_if_unchanged(path: &Path, before: Option<&[u8]>, after: &[u8]) -> Result<(), String> {
    if optional_read(path)?.as_ref().map(|b| b.as_slice()) != before {
        return Err("授权在切换期间发生变化，已保留较新的登录。".into());
    }
    vault::write_atomic(path, after)
}

fn store_sample(
    state: &AppState,
    request: &Request,
    proxy: &ProxyPlan,
    obs: crate::model::Observation,
) -> Result<(), String> {
    commit_sample(state, request, proxy, obs, false)
}
fn commit_sample(
    state: &AppState,
    request: &Request,
    proxy: &ProxyPlan,
    obs: crate::model::Observation,
    manual: bool,
) -> Result<(), String> {
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != request.vault_generation {
        return Err(crate::LOCKED.into());
    }
    let vault = inner.vault()?;
    proxy.check_current(&vault.book, request.id)?;
    let row = get_account(&vault.book.accounts, request.id)?;
    vault.check_edit_version(row, Some(&request.edit_version))?;
    row.require_stable_link()?;
    device_book::guard_desktop(vault, &state.path, request.id)?;
    if row.is_manually_unavailable()
        || row.archived_at.is_some()
        || !obs
            .email
            .as_deref()
            .is_some_and(|email| email.eq_ignore_ascii_case(&row.info.email))
    {
        return Err(CHANGED.into());
    }
    ownership::validate(
        &vault.book.accounts,
        request.id,
        obs.user_id.as_deref(),
        obs.workspace_id.as_deref(),
    )?;
    if row
        .desktop
        .as_ref()
        .is_some_and(|old| old.checked_at > obs.checked_at)
    {
        return Ok(());
    }
    let mut book = vault.book.clone();
    let row = crate::get_account_mut(&mut book.accounts, request.id)?;
    ownership::pin(row, &obs);
    row.record_desktop(obs);
    vault.commit(&state.path, book)?;
    inner.monitor.resume(request.id);
    if manual {
        device_book::monitor::manual(&mut inner, &state.path, request.id);
    }
    Ok(())
}

// Reuse a verified session without handing out its long-lived renewal secret.
fn desktop_snapshot(state: &AppState, id: Uuid, generation: u64) -> Result<Bytes, String> {
    let active = state
        .guard()?
        .verified_desktop
        .as_ref()
        .and_then(|v| v.account(generation));
    if active == Some(id) {
        return read(&Runtime::default()?.auth());
    }
    let path = cache(state, id);
    if path.try_exists().map_err(|_| STORE)? {
        return load(&path, id);
    }
    let instance = Runtime::isolated(state, id);
    file_store(&instance.home)?;
    optional_read(&instance.auth())?.ok_or_else(|| "请先授权 Codex，或核验本机当前登录。".into())
}
fn desktop_request(id: Uuid, vault_generation: u64, edit_version: String) -> Request {
    Request {
        id,
        edit_version,
        vault_generation,
        attempt: Uuid::new_v4(),
        action: Action::Switch,
        fresh: None,
        wait_for_idle: false,
        automatic: false,
    }
}

#[tauri::command]
pub async fn refresh_subscription(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
    vault_generation: u64,
    edit_version: String,
    automatic: Option<bool>,
) -> Result<bool, String> {
    if window.label() != "main" {
        return Err(crate::LOCKED.into());
    }
    if automatic == Some(true) && !device_book::monitor::allowed(&state, vault_generation, id)? {
        return Err("监控分配已变化，等待下一轮同步。".into());
    }
    let req = desktop_request(id, vault_generation, edit_version);
    let mut job = state.codex_jobs.start(crate::CodexJob::Subscription(id))?;
    let target = req.check(&state, None)?;
    let raw = desktop_snapshot(&state, id, vault_generation)?;
    let identity = identify(&raw)?;
    if req.check(&state, Some(&identity))?.proxy != target.proxy {
        return Ok(false);
    }
    let matches = |obs: &crate::model::Observation| {
        obs.online_verified_at.is_some()
            && !obs.identity_unverified
            && obs.workspace_id == identity.workspace_id
            && obs.user_id == identity.user_id
            && obs
                .email
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(&identity.email))
    };
    {
        let mut inner = state.guard()?;
        if inner.generation != vault_generation {
            return Err(crate::LOCKED.into());
        }
        let row = get_account(&inner.vault()?.book.accounts, id)?;
        if !row.desktop.as_ref().is_some_and(matches) {
            return Err("请先刷新本机额度以核对账号。".into());
        }
    }
    let Some(check) = job
        .read(crate::desktop_monitor::query_subscription(
            state.upstream_limits.account(id, &target.proxy),
            &raw,
        ))
        .await
    else {
        return Ok(false);
    };
    if automatic == Some(true) && !device_book::monitor::allowed(&state, vault_generation, id)? {
        return Err("监控分配已变化，等待下一轮同步。".into());
    }
    if desktop_snapshot(&state, id, vault_generation)? != raw {
        return Err(CHANGED.into());
    }
    if req.check(&state, Some(&identity))?.proxy != target.proxy {
        return Ok(false);
    }
    let check = check.inspect_err(|e| {
        device_book::monitor::on_error(&state, vault_generation, id, e);
        let _ = window.emit("personal-changed", ());
    })?;
    let mut inner = state.guard()?;
    if inner.generation != vault_generation {
        return Err(crate::LOCKED.into());
    }
    let vault = inner.vault()?;
    target.proxy.check_current(&vault.book, id)?;
    let mut book = vault.book.clone();
    let row = crate::get_account_mut(&mut book.accounts, id)?;
    vault.check_edit_version(row, Some(&req.edit_version))?;
    let obs = row.desktop.as_mut().ok_or(CHANGED)?;
    if !matches(obs) {
        return Err(CHANGED.into());
    }
    obs.subscription_check = Some(check);
    vault.commit(&state.path, book)?;
    Ok(true)
}

pub(crate) fn fingerprint_auth(
    state: &AppState,
    id: Uuid,
    generation: u64,
    version: &str,
) -> Result<(Bytes, ProxyPlan), String> {
    let check = |identity: Option<&Identity>| -> Result<Option<ProxyPlan>, String> {
        let mut inner = state.guard()?;
        if generation != inner.generation {
            return Err(crate::LOCKED.into());
        }
        let vault = inner.vault()?;
        let row = get_account(&vault.book.accounts, id)?;
        if vault.probe_version(row)? != version {
            return Err(CHANGED.into());
        }
        let req = desktop_request(id, generation, vault.edit_version(row)?);
        let (vault, _) = req.validate_locked(&mut inner, &state.path, identity)?;
        // Check permission before reading credentials, then their owner before egress.
        if identity.is_none() {
            return Ok(None);
        }
        let plan = ProxyPlan::resolve(&vault.book, id)?;
        if !plan.is_explicit() {
            return Err("请先在该账号的「设备身份」保存固定出口，再运行模型指纹测试。".into());
        }
        Ok(Some(plan))
    };
    check(None)?;
    let data = desktop_snapshot(state, id, generation)?;
    let proxy = check(Some(&identify(&data)?))?.ok_or(CHANGED)?;
    Ok((data, proxy))
}

// Read-only network sampling must never start login, renew a token, or block a switch.
#[tauri::command]
pub async fn refresh_saved_desktop(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
    edit_version: String,
    automatic: Option<bool>,
    vault_generation: u64,
) -> Result<bool, String> {
    if window.label() != "main" {
        return Err(crate::LOCKED.into());
    }
    // Background reads use monitor_desktop, which verifies the main window.
    if automatic != Some(false) {
        return Err("监控分配已变化，仅自动检查主窗口当前登录账号。".into());
    }
    let req = desktop_request(id, vault_generation, edit_version);
    req.check(&state, None)?;
    let mut job = state.codex_jobs.start(crate::CodexJob::Refresh(id))?;
    let data = desktop_snapshot(&state, id, vault_generation)?;
    let target = req.check(&state, Some(&identify(&data)?))?;
    let Some(result) = job
        .read(crate::desktop_monitor::sample_saved(
            state.upstream_limits.account(id, &target.proxy),
            &data,
        ))
        .await
    else {
        return Ok(false);
    };
    finish_saved_sample(&state, &req, &target.proxy, &data, result)
}

// A late 401 belongs to the sampled credential, not to a replacement login.
// Return false when superseded so the UI neither reports success nor backs off.
fn finish_saved_sample(
    state: &AppState,
    req: &Request,
    proxy: &ProxyPlan,
    data: &[u8],
    result: Result<(Identity, crate::model::Observation), String>,
) -> Result<bool, String> {
    if desktop_snapshot(state, req.id, req.vault_generation)?.as_slice() != data {
        return Ok(false);
    }
    if &req.check(state, Some(&identify(data)?))?.proxy != proxy {
        return Ok(false);
    }
    let (verified, obs) = result.map_err(|error| {
        device_book::monitor::on_error(state, req.vault_generation, req.id, &error);
        if error == crate::desktop_monitor::REAUTH {
            "额度查询被拒绝（HTTP 401），已暂停自动监控。请先手动刷新额度，若仍被拒绝，再核对本机授权。".to_owned()
        } else {
            error
        }
    })?;
    req.check(state, Some(&verified))?;
    commit_sample(state, req, proxy, obs, true)?;
    Ok(true)
}

// This confirmation is deliberately not part of FreshOptions. A switch request
// (including a saved repeating plan) cannot specify either destructive level.
#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ConfirmedCleanup {
    Disconnect,
    EraseHistory,
}

// A new ticket for every launch prevents a late exit event from removing a
// replacement profile for the same account. Older untagged folders stay manual.
const EXIT_TICKET: &str = ".cleanup-on-exit";
fn exit_ticket(state: &AppState, id: Uuid) -> Option<Uuid> {
    temporary_stamp(state, id)?;
    let path = temporary_base(state, id).join(EXIT_TICKET);
    crate::identity::check_profile_path(&path).ok()?;
    fs::read_to_string(path).ok()?.parse().ok()
}

pub(crate) fn resume_exit_cleanup(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    if let Ok(ids) = managed_ids(&root(&state).join("temporary"), "") {
        for id in ids {
            watch_temporary_exit(app, id);
        }
    }
}

async fn cleanup_exited(
    state: &AppState,
    desktop: &impl Desktop,
    id: Uuid,
    ticket: Uuid,
) -> Result<bool, String> {
    let Ok(_lock) = state.desktop_job.try_lock() else {
        return Ok(false);
    };
    if exit_ticket(state, id) != Some(ticket) {
        return Ok(true);
    }
    let generation = {
        let mut inner = state.guard()?;
        inner.vault()?;
        inner.generation
    };
    if desktop
        .window(&temporary(state, id), "status", None, "", None)
        .await?
        != "closed"
    {
        return Ok(false);
    }
    let _job = state.codex_jobs.start(crate::CodexJob::Cleanup(id))?;
    if exit_ticket(state, id) == Some(ticket) {
        clear_temporary(state, id, generation)?;
    }
    Ok(true)
}

fn watch_temporary_exit(app: &tauri::AppHandle, id: Uuid) {
    let Some(ticket) = exit_ticket(&app.state::<AppState>(), id) else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if exit_ticket(&state, id) != Some(ticket) {
                return;
            }
            if !state.guard().is_ok_and(|mut s| s.vault().is_ok()) {
                continue;
            }
            let runtime = temporary(&state, id);
            match runtime.inspect("watch", None, "").await {
                Ok(status) if status == "closed" => {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    let Some(window) = app.get_webview_window("main") else {
                        return;
                    };
                    if matches!(cleanup_exited(&state, &window, id, ticket).await, Ok(true)) {
                        let _ = app.emit("history-changed", ());
                        return;
                    }
                }
                Ok(status) => {
                    if let Some(pid) = status
                        .strip_prefix("open:")
                        .and_then(|s| s.parse::<u32>().ok())
                    {
                        // Use the actual profile owner, not the short-lived Store launcher.
                        // The handle only wakes us up. Always recheck profile ownership.
                        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
                        use windows_sys::Win32::{
                            Foundation::WAIT_TIMEOUT,
                            System::Threading::{
                                OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
                            },
                        };
                        // SAFETY: take ownership only of a valid wait-only process handle.
                        let process = unsafe {
                            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
                            (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
                        };
                        if let Some(process) = process {
                            // SAFETY: the handle stays owned until this task exits the loop.
                            while unsafe { WaitForSingleObject(process.as_raw_handle(), 0) }
                                == WAIT_TIMEOUT
                            {
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                        }
                        continue;
                    }
                }
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_secs(12)).await;
        }
    });
}

const TEMP_MARKER: &str = ".account-desk-temporary-v1";
pub(crate) fn temporary_stamps(state: &AppState) -> Result<Vec<(Uuid, u64)>, String> {
    let mut entries = vec![];
    for id in managed_ids(&root(state).join("temporary"), "")? {
        if let Some(at) = temporary_stamp(state, id) {
            entries.push((id, at));
        }
    }
    Ok(entries)
}
pub(crate) fn temporary_stamp(state: &AppState, id: Uuid) -> Option<u64> {
    let marker = temporary_base(state, id).join(TEMP_MARKER);
    crate::identity::check_profile_path(&marker).ok()?;
    if fs::read_to_string(&marker).ok()? != id.to_string() {
        return None;
    }
    Some(
        fs::metadata(marker)
            .ok()?
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
}
pub(crate) fn temporary_home(state: &AppState, id: Uuid) -> PathBuf {
    temporary(state, id).home
}
fn temporary_base(state: &AppState, id: Uuid) -> PathBuf {
    root(state).join("temporary").join(id.to_string())
}
fn temporary(state: &AppState, id: Uuid) -> Runtime {
    let base = temporary_base(state, id);
    Runtime {
        home: base.join("home"),
        profile: DesktopProfile::Isolated(base.join("window")),
    }
}

// Never accept a path from the webview. Only remove our two dedicated folders.
// Keep the marker until both are gone, so a locked file can be retried safely.
fn clear_temporary(state: &AppState, id: Uuid, generation: u64) -> Result<(), String> {
    let base = temporary_base(state, id);
    let marker = base.join(TEMP_MARKER);
    crate::identity::check_profile_path(&marker)?;
    if !base.try_exists().map_err(|_| STORE)? {
        return Ok(());
    }
    if fs::read_to_string(&marker).ok().as_deref() != Some(&id.to_string()) {
        return Err("目录缺少临时实例标记，已保留。".into());
    }
    let dirs = [base.join("home"), base.join("window")];
    for path in &dirs {
        crate::identity::check_profile_path(path)?;
    }
    crate::usage_commands::preserve_temporary(state, generation, id)?;
    for path in dirs {
        if path.try_exists().map_err(|_| STORE)? {
            fs::remove_dir_all(path).map_err(|_| "部分临时文件仍在使用，退出后请重试。")?;
        }
    }
    let ticket = base.join(EXIT_TICKET);
    if ticket.try_exists().map_err(|_| STORE)? {
        fs::remove_file(ticket).map_err(|_| STORE)?;
    }
    fs::remove_file(marker).map_err(|_| STORE)?;
    fs::remove_dir(base).map_err(|_| "临时目录有其他文件，已保留。".into())
}

#[tauri::command]
pub async fn clear_temporary_desktops(
    window: WebviewWindow,
    state: State<'_, AppState>,
    vault_generation: u64,
) -> Result<String, String> {
    if window.label() != "main" {
        return Err(crate::LOCKED.into());
    }
    let _job = state.codex_jobs.start(crate::CodexJob::FreshCleanup)?;
    let _desktop = state
        .desktop_job
        .try_lock()
        .map_err(|_| "桌面操作进行中，请稍后再试。")?;
    clean_closed(&state, &window, vault_generation).await
}

async fn clean_closed(
    state: &AppState,
    desktop: &impl Desktop,
    generation: u64,
) -> Result<String, String> {
    let check = || -> Result<(), String> {
        let mut inner = state.guard()?;
        if inner.generation != generation {
            return Err(crate::LOCKED.into());
        }
        inner.vault()?.activity();
        Ok(())
    };
    check()?;
    let (mut cleared, mut skipped, mut failed) = (0, 0, 0);
    for id in managed_ids(&root(state).join("temporary"), "")? {
        match desktop
            .window(&temporary(state, id), "status", None, "", None)
            .await
            .as_deref()
        {
            Ok("closed") => {
                check()?;
                if clear_temporary(state, id, generation).is_ok() {
                    cleared += 1;
                } else {
                    failed += 1;
                }
            }
            Ok("running") => skipped += 1,
            _ => failed += 1,
        }
    }
    Ok(format!(
        "已清理 {cleared} 个临时实例，跳过运行中 {skipped} 个，未能清理 {failed} 个。"
    ))
}

fn managed_ids(dir: &Path, suffix: &str) -> Result<Vec<Uuid>, String> {
    crate::identity::check_profile_path(dir)?;
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("无法检查本机授权目录。".into()),
    };
    let mut ids = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| "无法检查本机授权条目。")?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let Some(id) = name
            .strip_suffix(suffix)
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            continue;
        };
        if name != format!("{id}{suffix}") {
            continue;
        }
        crate::identity::check_profile_path(&entry.path())?;
        let ty = entry.file_type().map_err(|_| "无法确认本机授权类型。")?;
        if (suffix.is_empty() && !ty.is_dir()) || (!suffix.is_empty() && !ty.is_file()) {
            return Err("本机授权目录结构异常，未清理。".into());
        }
        ids.push(id);
    }
    Ok(ids)
}

fn local_targets(
    runtime: &Runtime,
    cleanup: ConfirmedCleanup,
    paths: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let home = &runtime.home;
    crate::identity::check_profile_path(home)?;
    file_store(home)?;
    let auth = runtime.auth();
    crate::identity::check_profile_path(&auth)?;
    if auth.is_dir() {
        return Err("本机授权文件类型异常。".into());
    }
    paths.push(auth);
    if cleanup == ConfirmedCleanup::EraseHistory {
        paths.extend(crate::identity::deep_state_targets(home)?);
        paths.push(home.join("session_index.jsonl"));
        paths.extend(
            ["logs", "debug.log", "chrome_debug.log"]
                .map(|name| runtime.profile.directory().join(name)),
        );
    }
    Ok(())
}

// Manual reset never stops live clients. Check every affected runtime before
// moving any data, then stage all selected paths in one rollback transaction.
async fn fresh_closed_window(
    state: &AppState,
    desktop: &impl Desktop,
    generation: u64,
    options: FreshOptions,
    confirmed: Option<ConfirmedCleanup>,
) -> Result<String, String> {
    options.validate()?;
    let check = || -> Result<(), String> {
        let mut inner = state.guard()?;
        if inner.generation != generation {
            return Err(crate::LOCKED.into());
        }
        inner.vault()?.activity();
        Ok(())
    };
    check()?;
    let _job = confirmed
        .map(|_| state.codex_jobs.start(crate::CodexJob::FreshCleanup))
        .transpose()?;
    let _desktop = state.reserve_desktop()?;
    let runtime = desktop.default_runtime(false)?;
    crate::identity::check_profile_path(&runtime.home)?;
    fs::create_dir_all(&runtime.home).map_err(|_| STORE)?;
    let _writer = lock_default_home(&runtime.home)?;
    if let Some(cleanup) = confirmed {
        if !(options.installation && options.cache && options.cookies && options.storage) {
            return Err("高档清理仅允许确认后立即执行全部所选项目。".into());
        }
        let mut paths = Vec::new();
        for id in managed_ids(&root(state).join("temporary"), "")? {
            let temp = temporary(state, id);
            if desktop.window(&temp, "status", None, "", None).await? != "closed" {
                return Err("请先退出所有临时实例，未清理。".into());
            }
            local_targets(&temp, cleanup, &mut paths)?;
        }
        for id in managed_ids(&root(state).join("instances"), "")? {
            let instance = Runtime::isolated(state, id);
            if desktop.window(&instance, "status", None, "", None).await? != "closed" {
                return Err("仍有独立实例在运行，请先保存工作并正常退出，未清理。".into());
            }
            local_targets(&instance, cleanup, &mut paths)?;
        }
        if desktop.window(&runtime, "status", None, "", None).await? != "closed" {
            return Err("请先正常退出 Codex 主窗口和所有独立实例，未清理。".into());
        }
        local_targets(&runtime, cleanup, &mut paths)?;
        paths.extend(
            managed_ids(&root(state), ".dpapi")?
                .into_iter()
                .map(|id| cache(state, id)),
        );
        let _usage = state
            .usage_scan
            .try_lock()
            .map_err(|_| "正在读取用量，请稍后重试。")?;
        let mut health = state
            .health_scan
            .try_lock()
            .map_err(|_| "正在读取健康记录，请稍后重试。")?;
        let mut inner = state.guard()?;
        if inner.generation != generation {
            return Err(crate::LOCKED.into());
        }
        inner.vault()?.activity();
        let change = MainChange::apply_local(
            &runtime.home,
            runtime.profile.directory(),
            None,
            Some(options),
            paths,
        )?;
        drop(inner);
        if cleanup == ConfirmedCleanup::EraseHistory {
            state.clear_usage_cache();
            *health = Default::default();
        }
        return change.finish();
    }
    if desktop.window(&runtime, "status", None, "", None).await? != "closed" {
        return Err("主窗口仍在运行。请先正常退出 Codex，或改用“下次换号”。".into());
    }
    check()?;
    let change = MainChange::apply(
        &runtime.home,
        runtime.profile.directory(),
        None,
        Some(options),
    )?;
    change.finish()
}

#[tauri::command]
pub(crate) async fn fresh_default(
    window: WebviewWindow,
    state: State<'_, AppState>,
    vault_generation: u64,
    options: FreshOptions,
    confirmed_cleanup: Option<ConfirmedCleanup>,
) -> Result<String, String> {
    if window.label() != "main" {
        return Err(crate::LOCKED.into());
    }
    fresh_closed_window(
        state.inner(),
        &window,
        vault_generation,
        options,
        confirmed_cleanup,
    )
    .await
}

#[tauri::command]
pub async fn quick_desktop(
    window: WebviewWindow,
    state: State<'_, AppState>,
    request: Request,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err(crate::LOCKED.into());
    }
    // Only actions touching the default session need its process/file mutex.
    let uses_default = matches!(
        request.action,
        Action::Switch | Action::FreshInstance | Action::Revoke | Action::RevokeFrozen
    );
    let _desktop = if uses_default {
        Some(
            tokio::time::timeout(Duration::from_secs(3), state.desktop_job.lock())
                .await
                .map_err(|_| "另一个桌面操作仍在进行，请稍后再试。")?,
        )
    } else {
        None
    };
    let _job = state
        .codex_jobs
        .foreground(match request.action {
            Action::Forget | Action::ForgetInstance | Action::Revoke | Action::RevokeFrozen => {
                crate::CodexJob::Cleanup(request.id)
            }
            Action::Authorize
            | Action::ImportAuth
            | Action::Instance
            | Action::FreshInstance
            | Action::Switch => crate::CodexJob::Desktop(request.id),
        })
        .await?;
    if request.action == Action::Switch {
        state.upstream_limits.check(request.id)?;
        state.guard()?.verified_desktop = None;
    }
    if request.action != Action::RevokeFrozen {
        state.guard()?.vault()?.activity();
    }
    let target = request.check(&state, None)?;
    let directory = root(&state);
    fs::create_dir_all(&directory).map_err(|_| "无法打开本机授权目录。")?;
    let _lock = if uses_default {
        Some(exclusive(&directory.join("switch.lock"))?)
    } else {
        None
    };
    let attempt = Arc::new(login::Attempt::new());
    let _registration = state.register_login(request.attempt, request.id, attempt.clone())?;
    let job = Job {
        state: &state,
        window: &window,
        req: &request,
        target,
        sample: Default::default(),
        attempt,
    };
    let record = match request.action {
        Action::Switch | Action::FreshInstance | Action::Instance => {
            Some(crate::health::start_login(
                &state,
                request.vault_generation,
                Some(request.id),
                None,
                match request.action {
                    Action::FreshInstance => Some("temporary"),
                    Action::Instance => Some("independent"),
                    _ => None,
                },
            ))
        }
        _ => None,
    };
    let mut phase = SwitchPhase::default();
    let result = job.run_tracked(&mut phase).await;
    if request.action == Action::FreshInstance {
        watch_temporary_exit(window.app_handle(), request.id);
    }
    if let Err(reason) = &result {
        if reason == crate::desktop_monitor::FORBIDDEN {
            device_book::monitor::on_error(&state, request.vault_generation, request.id, reason);
        }
        if reason == crate::desktop_monitor::FORBIDDEN || job.upstream().check().is_err() {
            let _ = window.emit("personal-changed", ());
        }
    }
    let outcome = phase.outcome(&result);
    use device_book::timeline::Kind as Activity;
    let signal = match request.action {
        Action::Switch | Action::FreshInstance | Action::Instance => Some(match outcome {
            "success" => Activity::Switch,
            "cleanup" => Activity::Cleanup,
            "restored" => Activity::Reverted,
            "submitted" => Activity::Unconfirmed,
            _ => Activity::Failed,
        }),
        Action::Revoke if result.is_ok() => Some(Activity::Revoked),
        Action::Authorize | Action::ImportAuth if result.is_ok() => Some(Activity::Authorized),
        _ => None,
    };
    if let Some(kind) = signal {
        device_book::timeline::desktop(&state, request.vault_generation, request.id, kind);
    }
    if request.action == Action::Revoke
        || (result.is_ok() && matches!(request.action, Action::Authorize | Action::ImportAuth))
    {
        let _ = window.emit("personal-changed", ());
    } else if result.is_ok() || phase == SwitchPhase::Verified {
        if let Some(obs) = job.sample.lock().ok().and_then(|mut s| s.take()) {
            if store_sample(&state, &request, &job.target.proxy, obs).is_ok() {
                let _ = window.emit("personal-changed", ());
            }
        }
    }
    if let Some(record) = record {
        if record
            .and_then(|id| {
                crate::health::finish_login(&state, request.vault_generation, id, outcome)
            })
            .is_err()
        {
            let _ = window.emit("history-save-failed", ());
        }
        let _ = window.emit("history-changed", ());
    }
    match result {
        Ok(message) => Ok(json!(message)),
        Err(message) if phase != SwitchPhase::Unchanged => {
            let _ = window.emit("personal-changed", ());
            Ok(json!({"outcome":outcome,"message":message}))
        }
        Err(message) => Err(message),
    }
}

// Only process accounts with an actual local credential. Batch both directory
// scans and the default identity read, including when the book has many rows.
pub(crate) async fn revoke_frozen(
    window: &WebviewWindow,
    state: &State<'_, AppState>,
    selection: Option<(&[Uuid], u64)>,
) -> Result<(), String> {
    let requests = {
        let mut inner = state.guard()?;
        let generation = inner.generation;
        let vault = inner.vault()?;
        if selection.is_some_and(|(_, expected)| expected != generation) {
            return Err(crate::LOCKED.into());
        }
        if !vault
            .book
            .accounts
            .iter()
            .any(|row| row.info.availability == crate::Availability::Frozen)
        {
            return Ok(());
        }
        let flags = snapshot_flags(state, vault.book.accounts.len());
        let current = crate::desktop_monitor::current_email();
        let mut requests = Vec::new();
        for row in &vault.book.accounts {
            let id = row.info.id;
            if row.info.availability != crate::Availability::Frozen
                || selection.is_some_and(|(ids, _)| !ids.contains(&id))
                || (flags(id) == (false, false)
                    && !temporary(state, id).auth().is_file()
                    && !current
                        .as_ref()
                        .is_some_and(|email| email.eq_ignore_ascii_case(&row.info.email)))
            {
                continue;
            }
            requests.push(Request {
                action: Action::RevokeFrozen,
                automatic: selection.is_none(),
                ..desktop_request(id, generation, vault.edit_version(row)?)
            });
        }
        requests
    };
    if !requests.is_empty() {
        for request in requests {
            // Recheck actual files in the next snapshot. A failed cleanup must
            // leave the freeze in place and the remaining login visible.
            let _ = quick_desktop(window.clone(), state.clone(), request).await;
        }
        let _ = window.emit("personal-changed", ());
    }
    Ok(())
}

#[cfg(test)]
#[path = "quick_switch_tests.rs"]
mod tests;
