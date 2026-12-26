#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account_activity;
use account_activity::Kind;
mod autostart;
mod browser;
mod cli;
mod clipboard;
mod codex;
mod codex_jobs;
use codex_jobs::Job as CodexJob;
mod codex_proxy;
mod compact_window;
mod credential_window;
mod desktop_monitor;
mod desktop_switch;
mod device;
mod device_book;
mod disconnect;
mod fingerprint;
mod health;
mod import;
mod inbox;
mod login;
mod mail;
mod model;
mod ownership;
mod prices;
mod quick_switch;
mod quota;
mod radar;
mod rebind;
#[allow(dead_code)]
mod team;
#[cfg(test)]
mod test_http;
mod updater;
mod usage;
mod usage_commands;
mod vault;
mod window_behavior;

use fs2::FileExt;
use model::{
    now, Account, AccountFilters, AccountInput, Availability, ConnectionState, Link, Settings,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::{DialogExt, FilePath};
use uuid::Uuid;
use vault::Vault;
use zeroize::Zeroizing;

const LOCKED: &str = "账号库已锁定，请先解锁。";
const ALREADY_OPEN: &str = "账号簿已打开，请切换到已有窗口。";
fn cli_block_reason(status: Availability) -> &'static str {
    if status == Availability::Frozen {
        "此账号冻结中，请先解除冻结。"
    } else {
        "此账号已手动标记为不可用，无法连接 Codex。"
    }
}

struct Inner {
    verified_desktop: Option<desktop_monitor::VerifiedDesktop>,
    monitor: device_book::monitor::Schedule,
    current: Option<Vault>,
    generation: u64,
    notify_lock: bool,
    codex_exe: Option<PathBuf>,
}

impl Inner {
    fn expire(&mut self) {
        if self.current.as_ref().is_some_and(Vault::expired) {
            self.lock();
            self.notify_lock = true;
        }
    }

    fn lock(&mut self) {
        if let Some(release) = self.monitor.take_release(self.current.as_ref()) {
            tauri::async_runtime::spawn(release);
        }
        self.monitor = Default::default();
        self.verified_desktop = None;
        self.current = None;
        self.generation += 1;
        self.notify_lock = false;
    }

    fn vault(&mut self) -> Result<&mut Vault, String> {
        self.expire();
        self.current.as_mut().ok_or_else(|| LOCKED.into())
    }
}

struct AppState {
    path: PathBuf,
    profiles: PathBuf,
    executable_config: PathBuf,
    device_token: PathBuf,
    inner: Mutex<Inner>,
    codex_jobs: codex_jobs::Jobs,
    desktop_job: tokio::sync::Mutex<()>,
    login_attempts: Mutex<HashMap<Uuid, PendingLogin>>,
    fingerprint_jobs: Mutex<HashMap<Uuid, fingerprint::FingerprintJob>>,
    fingerprint_runtime: tokio::sync::OnceCell<fingerprint::Runtime>,
    usage_cache: Mutex<Option<usage_commands::Cache>>,
    usage_scan: Mutex<()>,
    health_scan: Mutex<health::Scanner>,
    prices: prices::PriceStore,
    radar: radar::RadarStore,
    team: team::TeamSync,
    devices: tokio::sync::Mutex<()>,
    device_revoked: tokio::sync::Notify,
    clipboard: Mutex<Clipboard>,
    _instance: File,
}

struct PendingLogin {
    account: Uuid,
    attempt: Arc<login::Attempt>,
}

// A desktop cleanup and another account's CLI login can have independent
// cancellation handles. A dropped command must retire only its own handle.
struct LoginRegistration<'a> {
    attempts: &'a Mutex<HashMap<Uuid, PendingLogin>>,
    id: Uuid,
}

impl Drop for LoginRegistration<'_> {
    fn drop(&mut self) {
        if let Ok(mut attempts) = self.attempts.lock() {
            attempts.remove(&self.id);
        }
    }
}

#[derive(Default)]
struct Clipboard {
    generation: u64,
    sequence: Option<std::num::NonZeroU32>,
}

impl AppState {
    fn new(directory: &Path) -> Result<Self, String> {
        Self::open(directory, true)
    }

    fn open(directory: &Path, recover: bool) -> Result<Self, String> {
        fs::create_dir_all(directory).map_err(|_| "无法创建本地数据目录。")?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("instance.lock"))
            .map_err(|_| "无法打开账号簿。")?;
        file.try_lock_exclusive().map_err(|_| ALREADY_OPEN)?;
        let executable_config = directory.join("codex-path.txt");
        let codex_exe = fs::read_to_string(&executable_config)
            .ok()
            .map(PathBuf::from)
            .filter(|path| path.is_absolute() && path.is_file())
            .or_else(codex::executable_from_path);
        let path = directory.join("accounts.vault");
        let device_token = directory.join("trusted-device.dat");
        let mut current = if path.is_file() && device_token.is_file() {
            Vault::from_device(&path, &device_token).ok()
        } else {
            None
        };
        if let Some(vault) = current.as_mut().filter(|_| recover) {
            // A read-only book still exposes the pending marker for review.
            let _ = disconnect::recover(vault, &path, &directory.join("codex"));
        }
        Ok(Self {
            path,
            profiles: directory.join("codex"),
            executable_config,
            device_token,
            inner: Mutex::new(Inner {
                verified_desktop: None,
                monitor: Default::default(),
                current,
                generation: 0,
                notify_lock: false,
                codex_exe,
            }),
            codex_jobs: Default::default(),
            desktop_job: tokio::sync::Mutex::new(()),
            login_attempts: Default::default(),
            fingerprint_jobs: Mutex::new(HashMap::new()),
            fingerprint_runtime: tokio::sync::OnceCell::new(),
            usage_cache: Mutex::new(None),
            usage_scan: Mutex::new(()),
            health_scan: Mutex::new(health::Scanner::default()),
            prices: prices::PriceStore::new(directory.join("priceai-snapshots.json")),
            radar: radar::RadarStore::new(directory.join("prodclub-radar.json")),
            team: team::TeamSync::new(directory),
            devices: tokio::sync::Mutex::new(()),
            device_revoked: tokio::sync::Notify::new(),
            clipboard: Mutex::new(Clipboard::default()),
            _instance: file,
        })
    }

    fn guard(&self) -> Result<MutexGuard<'_, Inner>, String> {
        self.inner.lock().map_err(|_| "账号库暂时无法读取。".into())
    }

    fn view(&self, inner: &Inner) -> Value {
        let executable = inner
            .codex_exe
            .as_deref()
            .filter(|path| path.is_file())
            .map(|path| path.to_string_lossy());
        match &inner.current {
            Some(vault) => {
                let active = inner
                    .verified_desktop
                    .as_ref()
                    .and_then(|v| v.account(inner.generation));
                let devices = device_book::summary(vault, &self.path);
                let desktop_flags = quick_switch::snapshot_flags(self, vault.book.accounts.len());
                let frozen_login = vault
                    .book
                    .accounts
                    .iter()
                    .any(|row| row.info.availability == Availability::Frozen)
                    .then(desktop_monitor::current_email)
                    .flatten();
                let accounts: Vec<Value> = vault
                    .book
                    .accounts
                    .iter()
                    .map(|account| {
                        let mut value = serde_json::to_value(account.view()).unwrap_or(Value::Null);
                        value["editVersion"] = json!(vault.edit_version(account).ok());
                        value["switchVersion"] = json!(vault.switch_version(account).ok());
                        let (saved, instance) = desktop_flags(account.info.id);
                        value["desktopSaved"] = Value::Bool(saved);
                        value["instanceReady"] = Value::Bool(instance);
                        if account.info.availability == Availability::Frozen
                            && (saved
                                || instance
                                || frozen_login.as_ref().is_some_and(|email| {
                                    email.eq_ignore_ascii_case(&account.info.email)
                                }))
                        {
                            value["desktopRevokePending"] = Value::Bool(true);
                        }
                        value["desktopCurrent"] = json!(active == Some(account.info.id));
                        let desktop = account.desktop.as_ref().filter(|obs| {
                            obs.email
                                .as_ref()
                                .is_some_and(|e| e.eq_ignore_ascii_case(&account.info.email))
                        });
                        if let Some(check) = desktop.and_then(|o| o.subscription_check.as_ref()) {
                            value["subscriptionUntil"] = json!(check.until);
                            value["subscriptionCheckedAt"] = json!(check.checked_at);
                            value["subscriptionSource"] = json!(check.source);
                        } else {
                            value["subscriptionUntil"] =
                                json!(desktop.and_then(|obs| obs.subscription_until));
                        }
                        device_book::annotate(&devices, account, &mut value);
                        inner
                            .monitor
                            .annotate(&devices, account.info.id, &mut value);
                        if value["pendingEmail"].is_null() {
                            if let Some(sample) = account.desktop_over_stale_cli(
                                active == Some(account.info.id),
                                saved || instance,
                            ) {
                                value["observed"] = json!(sample);
                                value["observedOnDesktop"] = Value::Bool(true);
                                value["cliNeedsLogin"] = Value::Bool(true);
                            }
                        }
                        value
                    })
                    .collect();
                // These two trees already contain JSON. Move them into the response
                // instead of serializing every account and reading twice under the lock.
                let mut snapshot = json!({
                    "phase": "unlocked", "vaultGeneration": inner.generation,
                    "tagPresets": vault.book.tag_presets,"settings": vault.book.settings, "accountFilters": vault.book.account_filters, "codexPath": executable,
                    "proxyReport": vault.book.settings.codex_proxy.report(),
                    "usageSources": usage_commands::selected_sources(&vault.book), "usageManaged": usage_commands::managed_sources(self, &vault.book.accounts), "deviceTrusted": self.device_token.is_file(), "manualOrder": vault.book.manual_order, "hasCustomOrder": vault.book.has_custom_order,
                    "team": self.team.view()
                });
                snapshot["accounts"] = Value::Array(accounts);
                snapshot["devices"] = devices;
                snapshot
            }
            None => json!({
                "phase": if self.path.exists() { "locked" } else { "new" },
                "deviceTrusted": self.path.exists() && self.device_token.is_file()
            }),
        }
    }

    fn clear_usage_cache(&self) {
        if let Ok(mut cache) = self.usage_cache.lock() {
            *cache = None;
        }
    }

    fn register_login(
        &self,
        id: Uuid,
        account: Uuid,
        attempt: Arc<login::Attempt>,
    ) -> Result<LoginRegistration<'_>, &'static str> {
        let mut attempts = self
            .login_attempts
            .lock()
            .map_err(|_| "无法登记授权任务。")?;
        let std::collections::hash_map::Entry::Vacant(entry) = attempts.entry(id) else {
            return Err("此授权任务已经在运行。");
        };
        entry.insert(PendingLogin { account, attempt });
        Ok(LoginRegistration {
            attempts: &self.login_attempts,
            id,
        })
    }

    fn pending_login(&self, attempt: Uuid) -> Option<Arc<login::Attempt>> {
        self.login_attempts
            .lock()
            .ok()?
            .get(&attempt)
            .map(|login| Arc::clone(&login.attempt))
    }

    fn cancel_active_login(&self, accounts: Option<&[Uuid]>) {
        if let Ok(attempts) = self.login_attempts.lock() {
            for login in attempts.values() {
                if accounts.is_none_or(|ids| ids.contains(&login.account)) {
                    login.attempt.cancel();
                }
            }
        }
    }

    fn cancel_fingerprint(&self, accounts: Option<&[Uuid]>) -> bool {
        let Ok(jobs) = self.fingerprint_jobs.lock() else {
            return false;
        };
        let mut cancelled = false;
        for (account, job) in jobs.iter() {
            if accounts.is_none_or(|ids| ids.contains(account)) && job.cancel() {
                cancelled = true;
            }
        }
        cancelled
    }

    // This guard outlives a vault lock/unlock or a remounted title bar. Managed
    // profiles have their own directories and do not use the desktop login.
    fn reserve_desktop(&self) -> Result<tokio::sync::MutexGuard<'_, ()>, &'static str> {
        self.desktop_job
            .try_lock()
            .map_err(|_| "本机 Codex 正在检测登录或切换账号，请稍后再试。")
    }

    fn profile(&self, id: Uuid) -> PathBuf {
        self.profiles.join(id.to_string())
    }

    fn clear_clipboard(&self, expected: Option<u64>) {
        let Ok(mut owned) = self.clipboard.lock() else {
            return;
        };
        if expected.is_some_and(|generation| generation != owned.generation) {
            return;
        }
        if let Some(sequence) = owned.sequence {
            if clipboard::clear(sequence) {
                owned.sequence = None;
                owned.generation += 1;
            }
        }
    }

    fn copy(&self, owner: *mut std::ffi::c_void, value: &str) -> Result<u64, String> {
        let mut owned = self
            .clipboard
            .lock()
            .map_err(|_| "暂时无法访问系统剪贴板。")?;
        owned.sequence = Some(clipboard::write(owner, value)?);
        owned.generation += 1;
        Ok(owned.generation)
    }
}

fn get_account(accounts: &[Account], id: Uuid) -> Result<&Account, String> {
    accounts
        .iter()
        .find(|account| account.info.id == id)
        .ok_or_else(|| "这条账号记录已不存在。".into())
}

fn get_account_mut(accounts: &mut [Account], id: Uuid) -> Result<&mut Account, String> {
    accounts
        .iter_mut()
        .find(|account| account.info.id == id)
        .ok_or_else(|| "这条账号记录已不存在。".into())
}

#[tauri::command]
fn snapshot(state: State<AppState>) -> Result<Value, String> {
    let mut inner = state.guard()?;
    inner.expire();
    Ok(state.view(&inner))
}

fn desktop_account<'a>(
    accounts: &'a [Account],
    id: &codex::Identity,
) -> Result<Option<&'a Account>, &'static str> {
    let mut matches = accounts
        .iter()
        .filter(|row| row.info.email.eq_ignore_ascii_case(&id.email));
    let Some(row) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err("邮箱匹配多条记录，请核对后再检测。");
    }
    ownership::validate(
        accounts,
        row.info.id,
        id.user_id.as_deref(),
        id.workspace_id.as_deref(),
    )?;
    if row.is_manually_unavailable()
        || row.pending_disconnect().is_some()
        || row.link.as_ref().is_some_and(|link| {
            match link.observation.state {
                ConnectionState::IdentityMismatch => true,
                // ownership::validate above checks the actual user and workspace.
                ConnectionState::Reauth => !row.pinned_expired_cli(),
                _ => !link.email.eq_ignore_ascii_case(&id.email),
            }
        })
    {
        return Err("台账中的授权待核对，请先检查账号详情。");
    }
    Ok(Some(row))
}

#[tauri::command]
async fn local_codex_identity(
    app: AppHandle,
    state: State<'_, AppState>,
    force: Option<bool>,
    expected_account: Option<Uuid>,
) -> Result<Option<Value>, String> {
    let _desktop = state.reserve_desktop()?;
    let mut executable = state.guard()?.codex_exe.clone();
    if executable.as_ref().is_none_or(|path| !path.is_file()) {
        executable = resolve_codex_exe(&state).await;
    }
    let (executable, generation, proxy) = {
        let mut inner = state.guard()?;
        let proxy = inner.vault()?.book.settings.codex_proxy;
        let exe = executable
            .filter(|path| path.is_file())
            .ok_or("请先在设置中选择 Codex CLI。")?;
        (exe, inner.generation, proxy)
    };
    if let Some(email) = desktop_monitor::current_email() {
        if state
            .guard()?
            .vault()?
            .book
            .accounts
            .iter()
            .any(|row| row.is_manually_unavailable() && row.info.email.eq_ignore_ascii_case(&email))
        {
            return Ok(Some(
                json!({"status":"review","message":"此账号已冻结或不可用，已暂停检测。"}),
            ));
        }
    }
    let session = codex::local_session(&executable, proxy).await;
    let validate = |inner: &mut Inner| -> Result<(), String> {
        let current_proxy = inner.vault()?.book.settings.codex_proxy;
        if current_proxy != proxy
            || inner.generation != generation
            || inner.codex_exe.as_ref() != Some(&executable)
        {
            return Err("账号库或 Codex 配置已更改。".into());
        }
        Ok(())
    };
    let (server, identity) = match session {
        Ok(Some(session)) => session,
        Ok(None) => {
            let mut inner = state.guard()?;
            validate(&mut inner)?;
            inner.verified_desktop = None;
            return Ok(None);
        }
        Err(reason) => {
            let mut inner = state.guard()?;
            validate(&mut inner)?;
            if matches!(
                reason,
                codex::Failure::Auth | codex::Failure::SignedOut | codex::Failure::IdentityChanged
            ) {
                inner.verified_desktop = None;
            }
            return Ok(Some(
                json!({"status": reason.status(), "message": reason.message()}),
            ));
        }
    };
    let mut error = None;
    let (target, existing_verified) = {
        let mut inner = state.guard()?;
        validate(&mut inner)?;
        let (matched_id, target) = {
            let accounts = &inner.vault()?.book.accounts;
            let account = desktop_account(accounts, &identity).unwrap_or_else(|reason| {
                error = Some(reason);
                None
            });
            let matched_id = account.map(|row| row.info.id);
            let target = account
                .filter(|row| {
                    force.unwrap_or(false)
                        || row
                            .desktop
                            .as_ref()
                            .is_none_or(|last| now().saturating_sub(last.checked_at) >= 55)
                })
                .map(|row| row.info.id);
            (matched_id, target)
        };
        let kept = inner
            .verified_desktop
            .as_ref()
            .and_then(|v| v.account(generation))
            .filter(|id| Some(*id) == matched_id);
        if matched_id.is_none() {
            inner.verified_desktop = None;
        }
        (target, kept)
    };
    if expected_account.is_some() && target != expected_account {
        return Ok(Some(json!({"identityChanged":true})));
    }
    // Only an explicit desktop check enters this path. Managed CLI
    // refreshes, switches and background reconciliation never call it.
    let mut verified = if target.is_none() {
        existing_verified
    } else {
        None
    };
    let mut quota = None;
    if target.is_some() {
        let result = codex::desktop_quota(server, &identity).await;
        let mut inner = state.guard()?;
        validate(&mut inner)?;
        let vault = inner.vault()?;
        match result {
            Ok(observation) => {
                if !matches!(observation.state, ConnectionState::Connected) {
                    return Err("未核验登录身份，未同步。".into());
                }
                // A unique email can still show an unverified local observation.
                // It cannot pin ownership, earn a login badge or feed a team report.
                let identified = !observation.identity_unverified && identity.user_id.is_some();
                if identified {
                    quota = observation.quota.clone();
                }
                if let Some(id) = target {
                    if desktop_account(&vault.book.accounts, &identity)?.is_some_and(|row| {
                        row.info.id == id
                            && row.observation().is_none_or(|old| {
                                old.online_verified_at <= observation.online_verified_at
                            })
                    }) {
                        let mut book = vault.book.clone();
                        let row = get_account_mut(&mut book.accounts, id)?;
                        if identified {
                            ownership::pin(row, &observation);
                        }
                        row.record_desktop(observation);
                        if identified {
                            book.desktop_seen(vault, &state.path, id);
                        }
                        vault.commit(&state.path, book)?;
                        if identified {
                            inner.monitor.resume(id);
                            inner.verified_desktop =
                                Some(desktop_monitor::VerifiedDesktop::new(generation, id));
                            verified = Some(id);
                        } else {
                            error = Some(ownership::NO_ID);
                        }
                        let _ = app.emit("personal-changed", ());
                    }
                }
            }
            Err(codex::Failure::IdentityChanged) => {
                // Do not return the initial identity as a verified desktop login.
                return Ok(Some(json!({
                    "identityChanged": true,
                    "quotaError": codex::Failure::IdentityChanged.message()
                })));
            }
            Err(reason) => {
                return Ok(Some(
                    json!({"status":reason.status(),"message":reason.message(),
                    "email":identity.email,"userId":identity.user_id,"quotaError":reason.message(),"verifiedAccount":null}),
                ));
            }
        }
    }
    validate(&mut *state.guard()?)?;
    if let Some(id) = verified {
        health::verified(&state, generation, id);
    }
    let mut team_error = None;
    let mut team_checked = false;
    if force == Some(true) {
        if let (Some(id), Some(verified_quota)) = (verified, quota) {
            match device_book::report(&state, generation, id, verified_quota).await {
                Ok(sent) => team_checked = sent,
                Err(reason) => {
                    if device_book::ended(&reason) {
                        device_book::notify_disconnect(&app, &reason);
                    }
                    team_error = Some(reason);
                }
            }
        }
    }
    validate(&mut *state.guard()?)?;
    Ok(Some(
        json!({"email": identity.email, "userId": identity.user_id, "quotaError": error, "verifiedAccount": verified,"teamNumber":null,"teamChecked":team_checked,"teamError":team_error}),
    ))
}

#[tauri::command]
async fn unlock(
    app: AppHandle,
    password: Zeroizing<String>,
    create: bool,
    remember: Option<bool>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut inner = state.guard()?;
        inner.expire();
        if inner.current.is_some() {
            return Ok(json!({"snapshot": state.view(&inner), "warning": null}));
        }
        let mut vault = if create && !state.path.exists() {
            let vault = Vault::new(&password)?;
            vault.write(&state.path, &vault.book)?;
            vault
        } else if !create && state.path.exists() {
            Vault::from_file(&state.path, &password)?
        } else {
            return Err("账号库的状态已变化，请重新打开此窗口。".into());
        };
        let recovery = disconnect::recover(&mut vault, &state.path, &state.profiles).err();
        let device_warning = match remember {
            Some(true) => vault.remember_device(&state.device_token).err(),
            Some(false) => device::forget(&state.device_token).err(),
            None => None,
        };
        let warning = match (recovery, device_warning) {
            (Some(a), Some(b)) => Some(a + &b),
            (a, b) => a.or(b),
        };
        inner.current = Some(vault);
        inner.notify_lock = false;
        inner.generation += 1;
        Ok(json!({"snapshot": state.view(&inner), "warning": warning}))
    })
    .await
    .map_err(|_| "无法打开加密库。")?
}

#[tauri::command]
async fn unlock_device(app: AppHandle) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut inner = state.guard()?;
        inner.expire();
        if inner.current.is_none() {
            let mut vault = Vault::from_device(&state.path, &state.device_token)
                .map_err(|_| "本机解锁凭据不可用，请输入主密码。")?;
            let _ = disconnect::recover(&mut vault, &state.path, &state.profiles);
            inner.current = Some(vault);
            inner.notify_lock = false;
            inner.generation += 1;
        }
        Ok(state.view(&inner))
    })
    .await
    .map_err(|_| "无法使用本机解锁。")?
}

#[tauri::command]
fn trust_device(state: State<AppState>, trusted: bool) -> Result<Value, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    if trusted {
        vault.remember_device(&state.device_token)?;
    } else {
        device::forget(&state.device_token)?;
    }
    vault.activity();
    Ok(state.view(&inner))
}

#[tauri::command]
fn reorder_accounts(state: State<AppState>, ids: Vec<Uuid>) -> Result<Value, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    let mut book = vault.book.clone();
    if ids.len() != book.accounts.len() {
        return Err("账号列表已变化，请重试。".into());
    }
    let mut by_id: std::collections::HashMap<_, _> = book
        .accounts
        .into_iter()
        .map(|row| (row.info.id, row))
        .collect();
    book.accounts = ids
        .into_iter()
        .map(|id| by_id.remove(&id).ok_or("排序列表不完整，请重试。"))
        .collect::<Result<_, _>>()?;
    book.manual_order = true;
    book.has_custom_order = true;
    vault.commit(&state.path, book)?;
    vault.activity();
    Ok(state.view(&inner))
}

#[tauri::command]
fn set_order_mode(state: State<AppState>, manual: bool) -> Result<Value, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    let mut book = vault.book.clone();
    if manual && !book.has_custom_order {
        return Err("请先拖动一条账号。".into());
    }
    book.manual_order = manual;
    vault.commit(&state.path, book)?;
    vault.activity();
    Ok(state.view(&inner))
}

#[tauri::command]
fn import_accounts(
    state: State<AppState>,
    input: Zeroizing<String>,
    commit: bool,
    options: Option<import::BatchOptions>,
) -> Result<Value, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    let personal = device_book::personal_for_import(vault, &state.path)?;
    let (rows, issues) = import::plan(&input, &personal.accounts, &options.unwrap_or_default())?;
    let count = rows.len();
    let mut ids = Vec::new();
    if commit && count > 0 {
        ids.extend(rows.iter().map(|row| row.info.id));
        let mut book = vault.book.clone();
        book.accounts.extend(rows);
        vault.commit(&state.path, book)?;
    }
    vault.activity();
    Ok(
        json!({"count": count, "issues": issues, "ids": ids, "snapshot": if commit { state.view(&inner) } else { Value::Null }}),
    )
}

#[tauri::command]
fn update_import_batch(
    state: State<AppState>,
    ids: Vec<Uuid>,
    options: import::BatchOptions,
) -> Result<Value, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    let mut book = vault.book.clone();
    let mut personal = device_book::personal_for_import(vault, &state.path)?;
    import::update_batch(&mut personal.accounts, &ids, &options)?;
    let devices = device_book::summary(vault, &state.path);
    for id in ids {
        if !devices["accounts"][id.to_string()].is_null() {
            return Err("账号已加入团队，请在设备工作台修改团队编号。".into());
        }
        *get_account_mut(&mut book.accounts, id)? = get_account(&personal.accounts, id)?.clone();
    }
    vault.commit(&state.path, book)?;
    vault.activity();
    Ok(state.view(&inner))
}

#[tauri::command]
async fn lock(app: AppHandle) -> Result<Value, String> {
    let state = app.state::<AppState>();
    let view = {
        let mut inner = state.guard()?;
        inner.lock();
        state.team.stop();
        state.view(&inner)
    };
    state.cancel_active_login(None);
    state.cancel_fingerprint(None);
    state.clear_usage_cache();
    state.clear_clipboard(None);
    credential_window::close_all(&app);
    inbox::close_all(&app);
    Ok(view)
}

#[tauri::command]
fn keep_active(state: State<AppState>) -> Result<(), String> {
    let mut inner = state.guard()?;
    inner.vault()?.activity();
    Ok(())
}

#[tauri::command]
async fn save_account(
    state: State<'_, AppState>,
    account: AccountInput,
    edit_version: Option<String>,
    editor: Option<account_activity::EditorOptions>,
) -> Result<Value, String> {
    let personal = editor.as_ref().filter(|e| e.personal_number.is_some());
    let _devices = if personal.is_some() {
        Some(
            tokio::time::timeout(Duration::from_secs(3), state.devices.lock())
                .await
                .map_err(|_| "团队正在同步，请稍后保存个人编号。")?,
        )
    } else {
        None
    };
    let mut inner = state.guard()?;
    inner.expire();
    if editor
        .as_ref()
        .is_some_and(|e| e.vault_generation != inner.generation)
    {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    let mut book = vault.book.clone();
    let existing = account
        .id
        .map(|id| get_account(&book.accounts, id))
        .transpose()?;
    if let Some(current) = existing {
        vault.check_edit_version(current, edit_version.as_deref())?;
    }
    let mut updated = account.into_account(existing)?;
    device_book::guard_email(vault, &state.path, &updated)?;
    device_book::guard_number(
        vault,
        &state.path,
        updated.info.id,
        Some(&updated.info.number),
    )?;
    let id = updated.info.id;
    let mut changes = account_activity::diff(existing, &updated);
    if let Some(old) = existing.filter(|old| {
        editor.is_some() && changes.is_empty() && old.info.number == updated.info.number
    }) {
        // Local-only presets and personal numbering must
        // not bump the team's edit version or rewrite credentials.
        updated = old.clone();
    }
    if personal.is_some() || existing.is_some_and(|a| a.info.number != updated.info.number) {
        changes.push(Kind::PersonalNumber);
    }
    if let Some(options) = &editor {
        options.apply(&mut book)?;
    }
    book.log_change(vault, &state.path, id, &changes, now());
    let unavailable = updated.is_manually_unavailable();
    if let Some(row) = book.accounts.iter_mut().find(|e| e.info.id == id) {
        *row = updated;
    } else {
        book.accounts.push(updated);
    }
    if let Some(options) = personal {
        device_book::save_personal(
            vault,
            &state.path,
            id,
            options.previous_number.as_deref(),
            options.personal_number.as_deref().unwrap_or_default(),
            book,
        )?;
    } else {
        vault.commit(&state.path, book)?;
    }
    vault.activity();
    if unavailable {
        state.cancel_active_login(Some(&[id]));
        state.cancel_fingerprint(Some(&[id]));
    }
    Ok(json!({ "id": id, "snapshot": state.view(&inner) }))
}

#[tauri::command]
fn set_account_archived(
    state: State<'_, AppState>,
    id: Uuid,
    archived: bool,
    reason: Option<String>,
    vault_generation: u64,
) -> Result<Value, String> {
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != vault_generation {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    let mut book = vault.book.clone();
    let row = get_account_mut(&mut book.accounts, id)?;
    if row.set_archived(archived, reason)? {
        book.log_change(
            vault,
            &state.path,
            id,
            &[if archived {
                Kind::Archived
            } else {
                Kind::Restored
            }],
            now(),
        );
        vault.commit(&state.path, book)?;
    }
    vault.activity();
    Ok(state.view(&inner))
}

#[tauri::command]
async fn mark_accounts(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    ids: Vec<Uuid>,
    availability: Availability,
    freeze_until: Option<u64>,
) -> Result<Value, String> {
    if ids.is_empty() {
        return Err("请先选择账号。".into());
    }
    let generation = {
        let mut inner = state.guard()?;
        let vault = inner.vault()?;
        let mut book = vault.book.clone();
        let time = now();
        let actor = device_book::event_actors(vault, &state.path);
        for id in &ids {
            let row = get_account_mut(&mut book.accounts, *id)?;
            row.info.unavailable_since = availability.unavailable_since(Some(&row.info), time);
            row.info.freeze_until = availability.freeze_deadline(freeze_until, time)?;
            row.info.availability = availability;
            row.info.review_confirmed = matches!(availability, Availability::Available);
            row.info.verified_at = if matches!(availability, Availability::Unchecked) {
                None
            } else {
                Some(time)
            };
            row.info.updated_at = time;
            book.append_events(
                *id,
                actor(*id),
                &[account_activity::status(availability)],
                time,
            );
        }
        vault.commit(&state.path, book)?;
        vault.activity();
        if availability.blocked() {
            state.cancel_active_login(Some(&ids));
            state.cancel_fingerprint(Some(&ids));
        }
        inner.generation
    };
    if availability == Availability::Frozen {
        quick_switch::revoke_frozen(&window, &state, Some((&ids, generation))).await?;
    }
    let inner = state.guard()?;
    if inner.generation != generation {
        return Err(LOCKED.into());
    }
    Ok(state.view(&inner))
}

async fn release_profile(
    state: &AppState,
    exe: Option<&Path>,
    profile: Uuid,
    proxy: codex_proxy::Mode,
) -> bool {
    let home = state.profile(profile);
    if disconnect::absent(&home) {
        return true;
    }
    let Some(exe) = exe else {
        return false;
    };
    if !disconnect::owned_directory(&state.profiles, &home) {
        return false;
    }
    if codex::logout(exe, &home, proxy).await.is_err() {
        return false;
    }
    disconnect::clear_local(&state.profiles, &home)
}

#[tauri::command]
async fn remove_account(state: State<'_, AppState>, id: Uuid) -> Result<Value, String> {
    remove_from_book(&state, id).await
}

async fn remove_from_book(state: &AppState, id: Uuid) -> Result<Value, String> {
    let _job = state.codex_jobs.start(CodexJob::Remove(id))?;
    let mut exe = state.guard()?.codex_exe.clone();
    if exe.as_ref().is_some_and(|path| !path.is_file()) {
        exe = resolve_codex_exe(state).await;
    }
    let (profile, exe, proxy) = {
        let mut inner = state.guard()?;
        let vault = inner.vault()?;
        let mut book = vault.book.clone();
        device_book::guard_number(vault, &state.path, id, None)?;
        get_account(&book.accounts, id)?.require_stable_link()?;
        let profile = get_account(&book.accounts, id)?
            .link
            .as_ref()
            .map(|link| link.profile);
        if let Some(profile) = profile {
            disconnect::ensure_exclusive(&book.accounts, id, profile)?;
        }
        if profile.is_some() && exe.as_ref().is_none_or(|path| !path.is_file()) {
            return Err("请先恢复 Codex CLI 路径，以便移除此账号的本地授权。".into());
        }
        if quick_switch::has_instance(state, id) {
            return Err("请先在本机授权中解除该账号的独立实例，保留会话后再删除。".into());
        }
        book.accounts.retain(|row| row.info.id != id);
        book.history.remove(&id);
        if book.last_desktop == Some(id) {
            book.last_desktop = None;
        }
        if let Some(ids) = &mut book.settings.auto_refresh_accounts {
            ids.remove(&id);
        }
        for source in &mut book.usage_sources {
            if source.account_id == Some(id) {
                source.account_id = None;
            }
        }
        vault.commit(&state.path, book)?;
        vault.activity();
        (profile, exe, vault.book.settings.codex_proxy)
    };
    let cleanup = quick_switch::discard_cache(state, id);
    let warning = match profile {
        Some(profile) if !release_profile(state, exe.as_deref(), profile, proxy).await => {
            Some("记录已删除，但 Codex 本地授权清理失败。")
        }
        _ if cleanup.is_err() => Some("记录已删除，但本机快速换号缓存清理失败。"),
        _ => None,
    };
    let inner = state.guard()?;
    Ok(json!({ "snapshot": state.view(&inner), "warning": warning }))
}

#[tauri::command]
fn save_settings(state: State<AppState>, mut settings: Settings) -> Result<Value, String> {
    settings.validate()?;
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    let mut book = vault.book.clone();
    if let Some(ids) = &mut settings.auto_refresh_accounts {
        let known: std::collections::HashSet<_> =
            book.accounts.iter().map(|row| row.info.id).collect();
        ids.retain(|id| known.contains(id));
    }
    book.settings = settings;
    vault.commit(&state.path, book)?;
    vault.activity();
    Ok(state.view(&inner))
}

#[tauri::command]
async fn account_cluster_layout(
    app: AppHandle,
    generation: u64,
    layout: Option<Value>,
) -> Result<Option<Value>, String> {
    // Auto-save runs shortly after camera movement. Keep vault serialization
    // and the atomic file write off the native window event loop.
    tauri::async_runtime::spawn_blocking(move || {
        cluster_layout(&app.state::<AppState>(), generation, layout)
    })
    .await
    .map_err(|_| "无法读写账号集群布局。")?
}

fn cluster_layout(
    state: &AppState,
    generation: u64,
    layout: Option<Value>,
) -> Result<Option<Value>, String> {
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != generation {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    let Some(layout) = layout else {
        return Ok(vault.book.cluster_layout.clone());
    };
    if layout["version"].as_u64() != Some(1)
        || !layout["groups"].is_array()
        || !layout["positions"].is_object()
        || layout.to_string().len() > 2_000_000
    {
        return Err("账号集群布局无效或过大".into());
    }
    if vault.book.cluster_layout.as_ref() != Some(&layout) {
        let mut book = vault.book.clone();
        book.cluster_layout = Some(layout);
        vault.commit(&state.path, book)?;
    }
    Ok(None)
}

#[tauri::command]
fn save_account_filters(state: State<AppState>, filters: AccountFilters) -> Result<(), String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    if vault.book.account_filters != filters {
        let mut book = vault.book.clone();
        book.account_filters = filters;
        vault.commit(&state.path, book)?;
    }
    Ok(())
}

#[tauri::command]
fn read_editor_credentials(
    window: tauri::WebviewWindow,
    state: State<AppState>,
    id: Uuid,
    vault_generation: u64,
    edit_version: String,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err("请在主窗口编辑账号。".into());
    }
    let mut inner = state.guard()?;
    if inner.generation != vault_generation {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    let account = get_account(&vault.book.accounts, id)?;
    vault.check_edit_version(account, Some(&edit_version))?;
    // Keep credentials out of snapshots, including the import receipt.
    Ok(json!({"password": account.password.as_str(), "totp": account.totp.as_str()}))
}

#[tauri::command]
fn reveal_password(state: State<AppState>, id: Uuid) -> Result<String, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    vault.activity();
    let secret = &get_account(&vault.book.accounts, id)?.password;
    if secret.is_empty() {
        return Err("这个账号没有保存密码。".into());
    }
    Ok(secret.to_string())
}

#[tauri::command]
fn read_totp(state: State<AppState>, id: Uuid) -> Result<Value, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    let account = get_account(&vault.book.accounts, id)?;
    if account.totp.is_empty() {
        return Err("这个账号没有保存验证器密钥。".into());
    }
    let time = now();
    Ok(json!({ "code": model::totp_code(&account.totp, time)?, "expiresAt": (time / 30 + 1) * 30 }))
}

#[tauri::command]
fn copy_receipt_image(
    window: tauri::WebviewWindow,
    state: State<AppState>,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    let mut inner = state.guard()?;
    inner.vault()?.activity();
    if window.label() != "main" {
        return Err("请在账号簿主窗口复制收据。".into());
    }
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("无法读取收据图片。".into());
    };
    clipboard::write_image(window.hwnd().map_err(|_| "无法访问账号簿窗口。")?.0, bytes)
}

#[tauri::command]
fn copy_credential(app: AppHandle, id: Uuid, kind: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    vault.activity();
    let account = get_account(&vault.book.accounts, id)?;
    let value = credential_window::Kind::from_key(&kind)?.read(account, now())?;

    copy_and_clear(app.clone(), &value)
}

#[tauri::command]
fn copy_mail_code(
    app: AppHandle,
    window: tauri::WebviewWindow,
    code: String,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在账号簿主窗口复制验证码。".into());
    }
    let cleaned: String = code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '－')
        .collect();
    if cleaned.is_empty()
        || cleaned.len() > 12
        || !cleaned.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err("验证码格式无效。".into());
    }
    copy_and_clear(app, &cleaned)
}

fn copy_and_clear(app: AppHandle, value: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let window = app.get_webview_window("main").ok_or("账号簿窗口已关闭。")?;
    let token = state.copy(window.hwnd().map_err(|_| "无法访问账号簿窗口。")?.0, value)?;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(25)).await;
        app.state::<AppState>().clear_clipboard(Some(token));
    });
    Ok(())
}

fn selected_path(selection: Option<FilePath>) -> Result<Option<PathBuf>, String> {
    selection
        .map(|item| item.into_path().map_err(|_| "请选择本机文件。".into()))
        .transpose()
}

pub(crate) async fn resolve_codex_exe(state: &AppState) -> Option<PathBuf> {
    if let Ok(inner) = state.guard() {
        if let Some(path) = inner.codex_exe.as_ref().filter(|path| path.is_file()) {
            return Some(path.clone());
        }
    }
    let executable = codex::discover_executable().await?;
    if let Ok(mut inner) = state.guard() {
        if inner.codex_exe.as_ref().is_none_or(|path| !path.is_file()) {
            let _ = vault::write_atomic(
                &state.executable_config,
                executable.to_string_lossy().as_bytes(),
            );
            inner.codex_exe = Some(executable.clone());
        }
        return inner.codex_exe.clone().filter(|path| path.is_file());
    }
    Some(executable)
}

// Store updates replace the versioned WindowsApps directory. Explorer's PATH
// normally does not include the embedded CLI, even if a developer shell does.
async fn recover_codex(app: AppHandle) {
    let state = app.state::<AppState>();
    let mut timer = tokio::time::interval(Duration::from_secs(60));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let missing = |inner: &Inner| inner.codex_exe.as_ref().is_none_or(|path| !path.is_file());
        if !state.guard().is_ok_and(|inner| missing(&inner)) {
            continue;
        }
        let Some(executable) = codex::discover_executable().await else {
            continue;
        };
        let Ok(mut inner) = state.guard() else { return };
        if !missing(&inner) {
            continue;
        }
        let _ = vault::write_atomic(
            &state.executable_config,
            executable.to_string_lossy().as_bytes(),
        );
        inner.codex_exe = Some(executable);
        drop(inner);
        let _ = app.emit("personal-changed", ());
    }
}

#[tauri::command]
async fn discover_codex(state: State<'_, AppState>) -> Result<Value, String> {
    {
        state.guard()?.vault()?;
    }
    let executable = codex::discover_executable()
        .await
        .ok_or("未找到 Codex CLI。请安装 Codex CLI，或选择已有的 codex.exe。")?;
    let mut inner = state.guard()?;
    inner.vault()?.activity();
    vault::write_atomic(
        &state.executable_config,
        executable.to_string_lossy().as_bytes(),
    )?;
    inner.codex_exe = Some(executable);
    Ok(state.view(&inner))
}

#[tauri::command]
async fn choose_codex(app: AppHandle) -> Result<Option<Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state.guard()?.vault()?;
        let selected = selected_path(
            app.dialog()
                .file()
                .add_filter("Codex CLI", &["exe"])
                .set_title("选择 Codex CLI 程序")
                .blocking_pick_file(),
        )?;
        let Some(path) = selected else {
            return Ok(None);
        };
        if !path.is_absolute()
            || !path.is_file()
            || !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("codex.exe"))
        {
            return Err("请选择可信来源的 codex.exe。".into());
        }
        let mut inner = state.guard()?;
        inner.vault()?.activity();
        vault::write_atomic(&state.executable_config, path.to_string_lossy().as_bytes())
            .map_err(|_| "无法保存 CLI 路径。")?;
        inner.codex_exe = Some(path);
        Ok(Some(state.view(&inner)))
    })
    .await
    .map_err(|_| "无法选择 Codex 程序。")?
}

#[tauri::command]
async fn export_backup(app: AppHandle) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state.guard()?.vault()?;
        let selection = selected_path(
            app.dialog()
                .file()
                .add_filter("账号簿加密备份", &["vault"])
                .set_file_name("Account Desk Backup.vault")
                .blocking_save_file(),
        )?;
        let Some(path) = selection else {
            return Ok(false);
        };
        let _scan = state.usage_scan.lock().map_err(|_| "无法锁定消费账本。")?;
        let mut inner = state.guard()?;
        let vault = inner.vault()?;
        vault.export_backup(&state.path, &path)?;
        vault.activity();
        Ok(true)
    })
    .await
    .map_err(|_| "无法导出加密备份。")?
}

#[tauri::command]
async fn restore_backup(
    app: AppHandle,
    password: Zeroizing<String>,
) -> Result<Option<Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let generation = state.guard()?.generation;
        let selection = selected_path(
            app.dialog()
                .file()
                .add_filter("账号簿加密备份", &["vault"])
                .set_title("选择加密备份")
                .blocking_pick_file(),
        )?;
        let Some(path) = selection else {
            return Ok(None);
        };
        let (mut incoming, history) = Vault::open_backup(&path, &password)?;
        // Selecting and decrypting a file does not touch the current book.
        let _job = state.codex_jobs.start(CodexJob::Restore)?;
        let _devices = {
            let mut waited = 0u32;
            loop {
                match state.devices.try_lock() {
                    Ok(guard) => break guard,
                    Err(_) if waited < 30 => {
                        waited += 1;
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    Err(_) => return Err("设备同步中，请稍后再恢复。".into()),
                }
            }
        };
        let _scan = state.usage_scan.lock().map_err(|_| "无法锁定消费账本。")?;
        let mut inner = state.guard()?;
        inner.expire();
        if generation != inner.generation {
            return Err(LOCKED.into());
        }
        if let Some(v) = inner.current.as_ref() {
            device_book::protect_restore(v, &state.path, &mut incoming.book)?;
        }
        incoming.prepare_restore(inner.current.as_ref())?;
        if let Some(v) = inner.current.as_ref() {
            // prepare_restore strips desktop observations from portable rows.
            device_book::protect_restore(v, &state.path, &mut incoming.book)?;
        }
        state.team.guard_restore(
            inner.current.as_ref().unwrap_or(&incoming),
            &incoming.book.accounts,
            generation,
        )?;
        if let Some(vault) = inner.current.as_mut() {
            vault.restore_book(&state.path, std::mem::take(&mut incoming.book), history)?;
            vault.activity();
        } else if !state.path.exists() {
            let book = std::mem::take(&mut incoming.book);
            incoming.restore_book(&state.path, book, history)?;
            incoming.activity();
            inner.current = Some(incoming);
            inner.notify_lock = false;
        } else {
            return Err(LOCKED.into());
        }
        inner.generation += 1;
        state.clear_usage_cache();
        let snapshot = state.view(&inner);
        drop(inner);
        inbox::close_all(&app);
        Ok(Some(snapshot))
    })
    .await
    .map_err(|_| "无法恢复加密备份。")?
}

#[tauri::command]
fn codex_login_stage(state: State<AppState>, attempt: Uuid) -> Option<login::Stage> {
    state.pending_login(attempt).map(|current| current.stage())
}

#[tauri::command]
fn cancel_codex_login(state: State<AppState>, attempt: Uuid) -> bool {
    state
        .pending_login(attempt)
        .is_some_and(|current| current.cancel())
}

#[tauri::command]
fn copy_codex_login_url(app: AppHandle, attempt: Uuid) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut inner = state.guard()?;
    inner.vault()?.activity();
    let url = state
        .pending_login(attempt)
        .and_then(|current| current.url())
        .ok_or("授权链接已失效。")?;
    copy_and_clear(app.clone(), &url)
}

#[tauri::command]
async fn connect_codex(
    state: State<'_, AppState>,
    id: Uuid,
    attempt: Uuid,
    private_window: bool,
    automatic: Option<bool>,
) -> Result<Value, String> {
    let automatic = automatic.unwrap_or(false);
    // Automatic credential filling always uses a fresh private window; the
    // checkbox only applies to manual authorization.
    let private_window = private_window || automatic;
    let _job = state.codex_jobs.start(CodexJob::Connect(id))?;
    let mut exe_candidate = state.guard()?.codex_exe.clone();
    if exe_candidate.as_ref().is_none_or(|path| !path.is_file()) {
        exe_candidate = resolve_codex_exe(&state).await;
    }
    let pending = Arc::new(login::Attempt::new());
    let _registration;
    let (exe, expected_email, generation, old_profile, browser, proxy) = {
        let mut inner = state.guard()?;
        inner.expire();
        let exe = exe_candidate
            .filter(|path| path.is_file())
            .ok_or("请先在设置中选择 Codex CLI。")?;
        let generation = inner.generation;
        let vault = inner.vault()?;
        vault.activity();
        let row = get_account(&vault.book.accounts, id)?;
        row.require_stable_link()?;
        if let Some(link) = &row.link {
            disconnect::ensure_exclusive(&vault.book.accounts, id, link.profile)?;
        }
        if row.is_manually_unavailable() {
            return Err(cli_block_reason(row.info.availability).into());
        }
        if automatic && row.password.is_empty() {
            return Err("请先保存目标账号的登录密码。".into());
        }
        _registration = state.register_login(attempt, id, Arc::clone(&pending))?;
        (
            exe,
            row.info.email.clone(),
            generation,
            row.link.as_ref().map(|link| link.profile),
            vault.book.settings.browser.clone(),
            vault.book.settings.codex_proxy,
        )
    };
    let profile = Uuid::new_v4();
    let app_state = state.inner();
    let email = expected_email.as_str();
    let browser = browser.as_str();
    let authorized = codex::authorize(
        &exe,
        proxy,
        &state.profile(profile),
        &expected_email,
        &pending,
        |url| browser::open_authorization(browser, url, private_window),
        automatic.then_some(move |url: Zeroizing<String>| async move {
            // If autofill stops, the same OAuth attempt stays available for manual completion.
            let _ = desktop_switch::fill_browser_login(
                app_state,
                desktop_switch::LoginSource::Local(id),
                email,
                generation,
                browser,
                desktop_switch::LoginTarget::Managed(url.as_str()),
            )
            .await;
        }),
    )
    .await;
    let result = (|| -> Result<(), login::Error> {
        let observation = authorized?;
        let mut inner = state.guard()?;
        inner.expire();
        if generation != inner.generation {
            return Err(LOCKED.into());
        }
        let vault = inner.vault()?;
        let mut book = vault.book.clone();
        ownership::reconcile_login(&mut book.accounts, id, &observation, true)?;
        let row = get_account_mut(&mut book.accounts, id)?;
        if row.is_manually_unavailable() {
            return Err(cli_block_reason(row.info.availability).into());
        }
        if !row.info.email.eq_ignore_ascii_case(&expected_email) {
            return Err("授权期间账号邮箱发生变化，请重新连接。".into());
        }
        if (row.link.is_some() || row.desktop.is_some())
            && (!matches!(observation.state, ConnectionState::Connected)
                || observation.identity_unverified)
        {
            return Err(
                "新授权尚未完成身份和额度核验，已保留原连接。请核对工作区和网络后再试。".into(),
            );
        }
        if !pending.begin_commit() {
            return Err(login::Error::Cancelled);
        }
        ownership::pin(row, &observation);
        row.info.remember_cli_plan(&observation);
        row.info.review_confirmed = false;
        row.info.tracked_quota = row.tracked_quota();
        row.desktop = None;
        row.link = Some(Link {
            profile,
            pending_disconnect: None,
            email: expected_email.clone(),
            quota_history: quota::sample(&observation).into_iter().collect(),
            observation,
            usage: None,
        });
        row.info.tracked_quota = row.tracked_quota();
        book.log_change(vault, &state.path, id, &[Kind::Login], now());
        vault.commit(&state.path, book)?;
        vault.activity();
        Ok(())
    })();
    let response = match result {
        Ok(()) => {
            let warning = match old_profile {
                Some(previous) if !release_profile(&state, Some(&exe), previous, proxy).await => {
                    Some("新连接已建立，但旧的本地授权清理失败。")
                }
                _ => None,
            };
            Ok((false, warning))
        }
        Err(error) => {
            let cancelled = matches!(error, login::Error::Cancelled)
                || pending.stage() == login::Stage::Cancelling;
            // Invalidate the browser link immediately and keep cleanup limited to the new profile.
            if !cancelled {
                pending.finishing();
            }
            let cleanup = tokio::time::timeout(
                Duration::from_secs(5),
                release_profile(&state, Some(&exe), profile, proxy),
            )
            .await
            .unwrap_or(false);
            if cancelled {
                Ok((
                    true,
                    (!cleanup).then_some("已取消登录，临时授权清理未完成。"),
                ))
            } else if let login::Error::Failed(message) = error {
                Err(message)
            } else {
                unreachable!()
            }
        }
    };
    let (cancelled, warning) = response?;
    let inner = state.guard()?;
    Ok(json!({ "snapshot": state.view(&inner), "warning": warning, "cancelled": cancelled }))
}

#[tauri::command]
async fn refresh_accounts(
    state: State<'_, AppState>,
    ids: Option<Vec<Uuid>>,
    automatic: Option<bool>,
) -> Result<Value, String> {
    let automatic = automatic.unwrap_or(false);
    let _batch = state.codex_jobs.start(CodexJob::RefreshBatch)?;
    let single = !automatic && ids.as_ref().is_some_and(|ids| ids.len() == 1);
    let include_archived = !automatic && ids.is_some();
    let mut exe_candidate = state.guard()?.codex_exe.clone();
    if exe_candidate.as_ref().is_none_or(|path| !path.is_file()) {
        exe_candidate = resolve_codex_exe(&state).await;
    }
    let (exe, connections, generation, proxy) = {
        let mut inner = state.guard()?;
        inner.expire();
        let exe = exe_candidate;
        let generation = inner.generation;
        let active = inner
            .verified_desktop
            .as_ref()
            .and_then(|v| v.account(generation));
        let vault = inner.vault()?;
        if automatic && device_book::configured(vault, &state.path) {
            return Ok(state.view(&inner));
        }
        let requested = ids.map(|ids| ids.into_iter().collect::<std::collections::HashSet<_>>());
        let time = now();
        let connections = vault
            .book
            .accounts
            .iter()
            .filter(|row| include_archived || row.archived_at.is_none())
            .filter(|row| !automatic || vault.book.settings.refresh_selected(row.info.id))
            .filter(|row| !row.is_manually_unavailable())
            .filter_map(|row| {
                let link = row.link.as_ref()?;
                // An old-email CLI cannot verify the new address. Rechecking it
                // would turn a verified desktop rebind into IdentityMismatch.
                if !link.email.eq_ignore_ascii_case(&row.info.email)
                    && row
                        .desktop_over_stale_cli(
                            active == Some(row.info.id),
                            quick_switch::has_saved(&state, row.info.id)
                                || quick_switch::has_instance(&state, row.info.id),
                        )
                        .is_some()
                {
                    return None;
                }
                if link.pending_disconnect.is_some() {
                    return None;
                }
                if requested
                    .as_ref()
                    .is_some_and(|ids| !ids.contains(&row.info.id))
                {
                    return None;
                }
                if !codex::refresh_allowed(
                    &link.observation,
                    automatic,
                    time,
                    vault.book.settings.auto_refresh_minutes,
                ) {
                    return None;
                }
                Some((row.info.id, row.info.email.clone(), link.clone()))
            })
            .collect::<Vec<_>>();
        if connections.is_empty() {
            return Ok(state.view(&inner));
        }
        let exe = exe
            .filter(|path| path.is_file())
            .ok_or("请先在设置中选择 Codex CLI。")?;
        (
            exe,
            connections,
            generation,
            vault.book.settings.codex_proxy,
        )
    };
    let mut connections = connections.into_iter();
    let mut tasks = tokio::task::JoinSet::new();
    let mut results = HashMap::new();
    let mut checked = Vec::new();
    let mut skipped_busy = 0;
    loop {
        // Each CLI also opens several connections for workspace and model discovery.
        while tasks.len() < 3 {
            let Some((id, email, link)) = connections.next() else {
                break;
            };
            // Queued rows are not in use yet. Reserve before checking the live
            // link so a deletion cannot race between validation and spawn.
            let job = match state.codex_jobs.start(CodexJob::Refresh(id)) {
                Ok(job) => job,
                Err(reason) if single => return Err(reason.into()),
                Err(_) => {
                    skipped_busy += 1;
                    continue;
                }
            };
            // Do not launch an excluded or changed profile from an older queue.
            {
                let mut inner = state.guard()?;
                inner.expire();
                if inner.generation != generation {
                    return Err(LOCKED.into());
                }
                let book = &inner.vault()?.book;
                let settings = &book.settings;
                if settings.codex_proxy != proxy
                    || (automatic
                        && (!settings.refresh_selected(id)
                            || !codex::refresh_allowed(
                                &link.observation,
                                true,
                                now(),
                                settings.auto_refresh_minutes,
                            )))
                {
                    continue;
                }
                if !book.accounts.iter().any(|row| {
                    row.info.id == id
                        && (include_archived || row.archived_at.is_none())
                        && !row.is_manually_unavailable()
                        && row.info.email.eq_ignore_ascii_case(&email)
                        && row.pending_disconnect().is_none()
                        && row
                            .link
                            .as_ref()
                            .is_some_and(|current| current.profile == link.profile)
                }) {
                    continue;
                }
            }
            let exe = exe.clone();
            let profile_home = state.profile(link.profile);
            tasks.spawn(async move {
                let observation = codex::check(
                    &exe,
                    proxy,
                    &profile_home,
                    &link.email,
                    &link.observation,
                    Some(&email),
                )
                .await;
                (id, email, link.profile, observation, job)
            });
        }
        let Some(result) = tasks.join_next().await else {
            break;
        };
        let (id, email, profile, observation, _job) = result.map_err(|_| "Codex 检查进程中断。")?;
        checked.push((id, profile));
        let rejected = matches!(observation.state, ConnectionState::Reauth);
        let mut inner = state.guard()?;
        inner.expire();
        if inner.generation != generation {
            return Err(LOCKED.into());
        }
        // A later lock discards the rest of this batch. Persist a confirmed
        // rejection now, while the original vault session is still valid.
        if rejected {
            // Keep other successes in one batch so a rejection cannot split
            // simultaneous observations of a duplicate, previously unknown ID.
            commit_refresh_results(
                &state,
                inner.vault()?,
                HashMap::from([(id, (email, profile, observation))]),
            )?;
        } else {
            results.insert(id, (email, profile, observation));
        }
    }
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != generation {
        return Err(LOCKED.into());
    }
    commit_refresh_results(&state, inner.vault()?, results)?;
    // Return the exact managed profiles that completed a check. A full snapshot
    // also contains paused, desktop-only and unrequested records.
    let mut snapshot = state.view(&inner);
    snapshot["checkedProfiles"] = json!(checked);
    snapshot["skippedBusy"] = json!(skipped_busy);
    Ok(snapshot)
}

fn commit_refresh_results(
    state: &AppState,
    vault: &mut Vault,
    mut results: HashMap<Uuid, (String, Uuid, model::Observation)>,
) -> Result<(), String> {
    if !results.is_empty() {
        let mut book = vault.book.clone();
        let mut counts = HashMap::<String, usize>::new();
        // A finished profile may have been removed or replaced while other
        // checks ran. It must not count as a duplicate of a still-live row.
        for row in &book.accounts {
            let Some((email, profile, observation)) = results.get(&row.info.id) else {
                continue;
            };
            if row.is_manually_unavailable()
                || !row.info.email.eq_ignore_ascii_case(email)
                || row.link.as_ref().is_none_or(|link| {
                    link.profile != *profile || link.pending_disconnect.is_some()
                })
            {
                results.remove(&row.info.id);
                continue;
            }
            if matches!(observation.state, ConnectionState::Connected) {
                if let Some(user) = &observation.user_id {
                    *counts.entry(user.clone()).or_default() += 1;
                }
            }
        }
        for row in &mut book.accounts {
            let Some((_, _, observation)) = results.remove(&row.info.id) else {
                continue;
            };
            if matches!(observation.state, ConnectionState::Connected) {
                let user = observation.user_id.as_deref();
                let validation = if user.is_some_and(|id| counts.get(id).copied().unwrap_or(0) > 1)
                {
                    Err(ownership::DUPLICATE)
                } else {
                    ownership::validate(
                        &vault.book.accounts,
                        row.info.id,
                        user,
                        observation.workspace_id.as_deref(),
                    )
                };
                if let Err(reason) = validation {
                    let old = &mut row.link.as_mut().unwrap().observation;
                    old.checked_at = observation.checked_at;
                    old.detail = Some(reason.into());
                    old.state = ConnectionState::IdentityMismatch;
                    continue;
                }
                ownership::pin(row, &observation);
                row.info.remember_cli_plan(&observation);
                row.track_observation(&observation);
            }
            if let Some(link) = row.link.as_mut() {
                if let Some(sample) = quota::sample(&observation) {
                    if link
                        .quota_history
                        .last()
                        .is_none_or(|last| sample.0.saturating_sub(last.0) >= 1800)
                    {
                        link.quota_history.push(sample);
                    }
                }
                let cutoff = now().saturating_sub(7 * 86_400);
                link.quota_history.retain(|sample| sample.0 >= cutoff);
                if matches!(observation.state, ConnectionState::Reauth)
                    && !matches!(link.observation.state, ConnectionState::Reauth)
                {
                    row.info.review_confirmed = false;
                }
                link.observation = observation;
            }
        }
        vault.commit(&state.path, book)?;
    }
    Ok(())
}

// Tauri treats a failed setup hook as a panic. Resolve the single-instance
// handoff before run() creates a WebView or starts any background tasks.
fn prepare_desktop(app: &tauri::App) -> Result<bool, String> {
    let mut args = std::env::args_os();
    let directory = match args.nth(1) {
        Some(flag) if flag == "--data-dir" => args
            .next()
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or("数据目录须为完整路径。")?,
        _ => app.path().app_local_data_dir().map_err(|e| e.to_string())?,
    };
    // The previous instance may still be starting or releasing its lock.
    for attempt in 0..=20 {
        match AppState::new(&directory) {
            Ok(state) => {
                app.manage(state);
                app.manage(window_behavior::ClosePreference::load(&directory));
                return Ok(true);
            }
            Err(e) if e == ALREADY_OPEN => {
                if window_behavior::activate_existing(&directory) {
                    return Ok(false);
                }
                if attempt < 20 {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err("账号库仍在使用中。请从系统托盘打开账号簿，或等上一个进程退出后重试。".into())
}

fn main() {
    if let Some(code) = cli::run() {
        std::process::exit(code);
    }
    let app = tauri::Builder::default()
        .manage(updater::Updater::default())
        .manage(rebind::PageJob::default())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if let Some(directory) = app.state::<AppState>().path.parent() {
                window_behavior::register_main(app.handle(), directory);
            }
            tauri::async_runtime::spawn(disconnect::drain_blocked(app.handle().clone()));
            tauri::async_runtime::spawn(recover_codex(app.handle().clone()));
            app.manage(compact_window::CompactWindow::default());
            let price_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(30));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                interval.tick().await;
                loop {
                    interval.tick().await;
                    price_handle
                        .state::<AppState>()
                        .prices
                        .poll_background()
                        .await;
                }
            });
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(1));
                loop {
                    tick.tick().await;
                    let state = handle.state::<AppState>();
                    let expired = state.guard().is_ok_and(|mut inner| {
                        inner.expire();
                        let expired = std::mem::take(&mut inner.notify_lock);
                        if expired {
                            state.team.stop();
                        }
                        expired
                    });
                    if expired {
                        state.cancel_active_login(None);
                        state.cancel_fingerprint(None);
                        state.clear_usage_cache();
                        state.clear_clipboard(None);
                        credential_window::close_all(&handle);
                        inbox::close_all(&handle);
                        let _ = handle.emit("vault-locked", ());
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            window_behavior::on_event(window, event);
        })
        .invoke_handler(inbox::local_only(tauri::generate_handler![
            inbox::open_inbox,
            snapshot,
            health::read_history,
            health::label_history,
            local_codex_identity,
            desktop_monitor::monitor_desktop,
            unlock,
            unlock_device,
            trust_device,
            reorder_accounts,
            set_order_mode,
            import_accounts,
            update_import_batch,
            lock,
            keep_active,
            save_account,
            account_activity::account_history,
            rebind::choose_rebind_file,
            rebind::open_chatgpt_page,
            rebind::cancel_chatgpt_page,
            rebind::prepare_rebind,
            rebind::copy_rebind_field,
            rebind::export_rebind_batch,
            rebind::record_rebind,
            mail::fetch_mailbox,
            mail::check_rebind_mailbox,
            fingerprint::run_fingerprint_test,
            fingerprint::cancel_fingerprint_test,
            mark_accounts,
            set_account_archived,
            remove_account,
            save_settings,
            save_account_filters,
            account_cluster_layout,
            read_editor_credentials,
            reveal_password,
            read_totp,
            copy_credential,
            copy_mail_code,
            copy_receipt_image,
            autostart::get_autostart,
            autostart::set_autostart,
            window_behavior::get_close_action,
            compact_window::set_compact_mode,
            compact_window::get_compact_mode,
            window_behavior::set_close_action,
            credential_window::pin_credential,
            desktop_switch::switch_desktop_account,
            quick_switch::desktop_authorization,
            quick_switch::quick_desktop,
            quick_switch::refresh_saved_desktop,
            quick_switch::refresh_subscription,
            credential_window::read_pinned_credential,
            credential_window::copy_pinned_credential,
            credential_window::close_pinned_credential,
            choose_codex,
            discover_codex,
            export_backup,
            restore_backup,
            connect_codex,
            codex_login_stage,
            cancel_codex_login,
            copy_codex_login_url,
            usage_commands::add_usage_source,
            usage_commands::remove_usage_source,
            usage_commands::assign_usage_source,
            prices::read_prices,
            prices::sync_prices,
            prices::open_price_source,
            radar::read_radar,
            radar::sync_radar,
            radar::open_radar_source,
            updater::check_update,
            updater::install_update,
            updater::open_update_page,
            usage_commands::local_usage,
            usage_commands::account_usage_totals,
            disconnect::disconnect_codex,
            refresh_accounts,
            device_book::device_action
        ]))
        .build(tauri::generate_context!());
    let app = app
        .map_err(|e| e.to_string())
        .and_then(|app| prepare_desktop(&app).map(|start| start.then_some(app)));
    match app {
        Ok(None) => (),
        Ok(Some(app)) => app.run(|handle, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                let state = handle.state::<AppState>();
                let release = state.guard().ok().and_then(|mut inner| {
                    let Inner {
                        monitor, current, ..
                    } = &mut *inner;
                    monitor.take_release(current.as_ref())
                });
                if let Some(release) = release {
                    tauri::async_runtime::block_on(release);
                }
                state.team.stop();
                state.clear_clipboard(None);
            }
        }),
        Err(error) => {
            // Startup failures may occur before the event loop is available.
            eprintln!("{error}");
            #[cfg(windows)]
            {
                let body = format!("账号簿无法打开。\n{error}");
                startup_message(&body);
            }
        }
    }
}

#[cfg(windows)]
fn startup_message(body: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(window: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }
    let text: Vec<_> = body.encode_utf16().chain([0]).collect();
    let caption: Vec<_> = "账号簿".encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(0, text.as_ptr(), caption.as_ptr(), 0x10);
    }
}
