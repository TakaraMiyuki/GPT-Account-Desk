use crate::{credential_window, vault};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, CloseRequestApi, Manager, State, WebviewWindow, Window,
};
use tauri_plugin_dialog::DialogExt;

const TRAY_ID: &str = "account-desk";
const OPEN: &str = "tray-open";
const EXIT: &str = "tray-exit";

// A window property disappears with its HWND. It contains no account data
// and cannot grant access to the vault. Only the file lock grants ownership.
#[cfg(windows)]
fn marker(directory: &Path) -> Option<Vec<u16>> {
    use sha2::{Digest, Sha256};
    use std::os::windows::ffi::OsStrExt;
    let path = fs::canonicalize(directory).ok()?;
    let bytes: Vec<u8> = path
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    let name = format!("AccountDesk.Main.{:x}", Sha256::digest(bytes));
    Some(name.encode_utf16().chain([0]).collect())
}

pub fn register_main(app: &AppHandle, directory: &Path) {
    #[cfg(windows)]
    if let (Some(key), Some(main)) = (marker(directory), app.get_webview_window("main")) {
        if let Ok(hwnd) = main.hwnd() {
            // SAFETY: the key is nul-terminated and the property is a non-owning HWND.
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::SetPropW(hwnd.0, key.as_ptr(), hwnd.0);
            }
        }
    }
}

pub fn activate_existing(directory: &Path) -> bool {
    #[cfg(windows)]
    if let Some(key) = marker(directory) {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, GetPropW, IsIconic, SetForegroundWindow, ShowWindowAsync, SW_RESTORE,
            SW_SHOW,
        };
        let mut hwnd = null_mut();
        // SAFETY: these calls only use top-level window handles returned by
        // Windows. Match the vault-specific marker before showing any window.
        unsafe {
            loop {
                hwnd = FindWindowExW(null_mut(), hwnd, null(), windows_sys::w!("账号簿"));
                if hwnd.is_null() {
                    break;
                }
                if GetPropW(hwnd, key.as_ptr()) == hwnd {
                    let cmd = if IsIconic(hwnd) != 0 {
                        SW_RESTORE
                    } else {
                        SW_SHOW
                    };
                    if ShowWindowAsync(hwnd, cmd) != 0 {
                        SetForegroundWindow(hwnd);
                        return true;
                    }
                    break;
                }
            }
        }
    }
    false
}

pub fn on_event(window: &Window, event: &tauri::WindowEvent) {
    if window.label() != "main" {
        return;
    }
    match event {
        tauri::WindowEvent::CloseRequested { api, .. } => close_requested(window, api),
        tauri::WindowEvent::Focused(true) => {
            if let Some(tray) = window.app_handle().tray_by_id(TRAY_ID) {
                let _ = tray.set_visible(false);
            }
        }
        // Closing to the tray hides the main window. Once it is actually
        // destroyed, auxiliary windows must not keep the vault locked.
        tauri::WindowEvent::Destroyed => window.app_handle().exit(0),
        _ => {}
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CloseAction {
    #[default]
    Exit,
    Tray,
}

pub struct ClosePreference {
    path: PathBuf,
    action: Mutex<CloseAction>,
}

impl ClosePreference {
    pub fn load(directory: &Path) -> Self {
        let path = directory.join("window-close.json");
        let action = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            action: Mutex::new(action),
        }
    }
}

#[tauri::command]
pub fn get_close_action(preference: State<'_, ClosePreference>) -> Result<CloseAction, String> {
    preference
        .action
        .lock()
        .map(|action| *action)
        .map_err(|_| "无法读取关闭窗口设置。".into())
}

#[tauri::command]
pub fn set_close_action(
    window: WebviewWindow,
    preference: State<'_, ClosePreference>,
    action: CloseAction,
) -> Result<CloseAction, String> {
    if window.label() != "main" {
        return Err("请在设置中修改关闭窗口行为。".into());
    }
    let mut current = preference
        .action
        .lock()
        .map_err(|_| "无法保存关闭窗口设置。")?;
    let bytes = serde_json::to_vec(&action).map_err(|_| "无法保存关闭窗口设置。")?;
    vault::write_atomic(&preference.path, &bytes).map_err(|_| "无法保存关闭窗口设置。")?;
    *current = action;
    Ok(action)
}

fn close_requested(window: &Window, api: &CloseRequestApi) {
    let app = window.app_handle();
    if matches!(
        get_close_action(app.state::<ClosePreference>()),
        Ok(CloseAction::Tray)
    ) {
        api.prevent_close();
        if hide_to_tray(window).is_err() {
            app.dialog()
                .message("无法最小化到系统托盘。请重试，或在设置中选择直接退出。")
                .title("账号簿")
                .show(|_| {});
            return;
        }
    }
    credential_window::close_all(app);
    crate::inbox::close_all(app);
}

fn hide_to_tray(window: &Window) -> tauri::Result<()> {
    let app = window.app_handle();
    let tray = if let Some(tray) = app.tray_by_id(TRAY_ID) {
        tray.set_visible(true)?;
        tray
    } else {
        create_tray(app)?
    };
    if let Err(error) = window.hide() {
        let _ = tray.set_visible(false);
        return Err(error);
    }
    Ok(())
}

fn create_tray(app: &AppHandle) -> tauri::Result<TrayIcon> {
    let icon = app
        .default_window_icon()
        .ok_or_else(|| tauri::Error::AssetNotFound("window icon".into()))?;
    let open = MenuItem::with_id(app, OPEN, "打开账号簿", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, EXIT, "退出账号簿", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &exit])?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon.clone())
        .tooltip("账号簿")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN => restore_window(app),
            EXIT => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                restore_window(tray.app_handle());
            }
        })
        .build(app)
}

fn restore_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if window.show().is_ok() {
            let _ = window.unminimize();
            let _ = window.set_focus();
            if let Some(tray) = app.tray_by_id(TRAY_ID) {
                let _ = tray.set_visible(false);
            }
        }
    }
}
