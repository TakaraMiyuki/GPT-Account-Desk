use crate::{copy_and_clear, get_account, now, Account, AppState, LOCKED};
use serde::Serialize;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use uuid::Uuid;
use zeroize::Zeroizing;

const PREFIX: &str = "pinned-credential-";
const UNAVAILABLE: &str = "该凭据尚未录入。";

#[derive(Clone, Copy)]
pub enum Kind {
    Email,
    Password,
    Totp,
}

impl Kind {
    pub fn from_key(key: &str) -> Result<Self, String> {
        match key {
            "email" => Ok(Self::Email),
            "password" => Ok(Self::Password),
            "totp" => Ok(Self::Totp),
            _ => Err(UNAVAILABLE.into()),
        }
    }

    fn exists(self, account: &Account) -> bool {
        match self {
            Self::Email => !account.info.email.is_empty(),
            Self::Password => !account.password.is_empty(),
            Self::Totp => !account.totp.is_empty(),
        }
    }

    pub fn read(self, account: &Account, time: u64) -> Result<Zeroizing<String>, String> {
        if !self.exists(account) {
            return Err(UNAVAILABLE.into());
        }
        Ok(match self {
            Self::Email => Zeroizing::new(account.info.email.clone()),
            Self::Password => account.password.clone(),
            Self::Totp => Zeroizing::new(crate::model::totp_code(&account.totp, time)?),
        })
    }
}

struct Pinned {
    generation: u64,
    id: Uuid,
}

impl Pinned {
    fn from_window(window: &WebviewWindow) -> Result<Self, String> {
        let invalid = || "凭据窗口已失效。".to_string();
        let label = window.label().strip_prefix(PREFIX).ok_or_else(invalid)?;
        let (generation, id) = label.split_once('-').ok_or_else(invalid)?;
        Ok(Self {
            generation: generation.parse().map_err(|_| invalid())?,
            id: Uuid::parse_str(id).map_err(|_| invalid())?,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    email: String,
    password: Option<Zeroizing<String>>,
    totp: Option<Zeroizing<String>>,
    expires_at: Option<u64>,
}

#[tauri::command]
pub async fn pin_credential(window: WebviewWindow, id: Uuid) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在账号详情中打开置顶凭据。".into());
    }
    let app = window.app_handle();
    let state = app.state::<AppState>();
    let generation = {
        let mut inner = state.guard()?;
        let vault = inner.vault()?;
        get_account(&vault.book.accounts, id)?;
        vault.activity();
        inner.generation
    };
    let label = format!("{PREFIX}{generation}-{id}");
    if let Some(existing) = app.get_webview_window(&label) {
        let _ = existing.show();
        let _ = existing.unminimize();
        if existing.set_focus().is_ok() {
            return Ok(());
        }
        let _ = existing.destroy();
    }

    let mut builder = WebviewWindowBuilder::new(
        app,
        &label,
        WebviewUrl::App("index.html#pinned-credential".into()),
    )
    .title("置顶登录凭据")
    .decorations(false)
    .inner_size(396.0, 315.0)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false);
    if let Ok(Some(monitor)) = window.current_monitor() {
        let work = monitor.work_area();
        let scale = monitor.scale_factor();
        builder = builder.position(
            (f64::from(work.position.x) + f64::from(work.size.width)) / scale - 424.0,
            f64::from(work.position.y) / scale + 24.0,
        );
    }
    let pinned = builder
        .build()
        .map_err(|_| "无法打开置顶登录凭据窗口。".to_string())?;
    let allowed = state
        .guard()
        .is_ok_and(|mut inner| inner.generation == generation && inner.vault().is_ok());
    if !allowed || app.get_webview_window("main").is_none() {
        let _ = pinned.destroy();
        return Err(LOCKED.into());
    }
    pinned
        .show()
        .map_err(|_| "无法显示置顶登录凭据窗口。".to_string())
}

#[tauri::command]
pub fn read_pinned_credential(window: WebviewWindow) -> Result<Credential, String> {
    with_pinned_account(&window, false, |account| {
        let time = now();
        let totp = Kind::Totp
            .exists(account)
            .then(|| Kind::Totp.read(account, time))
            .transpose()?;
        let expires_at = totp.as_ref().map(|_| (time / 30 + 1) * 30);
        Ok(Credential {
            email: account.info.email.clone(),
            password: Kind::Password
                .exists(account)
                .then(|| account.password.clone()),
            totp,
            expires_at,
        })
    })
}

fn with_pinned_account<T>(
    window: &WebviewWindow,
    touch: bool,
    action: impl FnOnce(&Account) -> Result<T, String>,
) -> Result<T, String> {
    let pinned = Pinned::from_window(window)?;
    let state = window.state::<AppState>();
    let mut inner = state.guard()?;
    if inner.generation != pinned.generation {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    let result = action(get_account(&vault.book.accounts, pinned.id)?)?;
    if touch {
        vault.activity();
    }
    Ok(result)
}

#[tauri::command]
pub fn copy_pinned_credential(window: WebviewWindow, kind: String) -> Result<(), String> {
    let kind = Kind::from_key(&kind)?;
    with_pinned_account(&window, true, |account| {
        let value = kind.read(account, now())?;
        copy_and_clear(window.app_handle().clone(), &value)
    })
}

#[tauri::command]
pub async fn close_pinned_credential(window: WebviewWindow) -> Result<(), String> {
    Pinned::from_window(&window)?;
    window
        .destroy()
        .map_err(|_| "无法关闭置顶登录凭据窗口。".to_string())
}

pub fn close_missing(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if label.starts_with(PREFIX) && with_pinned_account(&window, false, |_| Ok(())).is_err() {
            let _ = window.destroy();
        }
    }
}

pub fn close_all(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if label.starts_with(PREFIX) {
            let _ = window.destroy();
        }
    }
}
