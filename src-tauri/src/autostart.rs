use crate::AppState;
use std::{ffi::OsString, io, path::Path};
use tauri::{Manager, WebviewWindow};
use winreg::{
    enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE},
    RegKey,
};

const RUN_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const ENTRY: &str = "Account Desk";

fn same_windows_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

fn supported(window: &WebviewWindow) -> Result<bool, String> {
    if window.label() != "main" {
        return Err("请在设置中修改开机自启动。".into());
    }
    let state = window.state::<AppState>();
    state.guard()?.vault()?;
    let default_dir = window
        .path()
        .app_local_data_dir()
        .map_err(|_| "无法定位默认数据目录。".to_string())?;
    Ok(state
        .path
        .parent()
        .is_some_and(|parent| same_windows_path(parent, &default_dir)))
}

fn command(executable: &Path) -> OsString {
    let mut command = OsString::from("\"");
    command.push(executable);
    command.push("\"");
    command
}

#[tauri::command]
pub fn get_autostart(window: WebviewWindow) -> Result<Option<bool>, String> {
    if !supported(&window)? {
        return Ok(None);
    }
    let user = RegKey::predef(HKEY_CURRENT_USER);
    match user
        .open_subkey_with_flags(RUN_PATH, KEY_QUERY_VALUE)
        .and_then(|key| key.get_raw_value(ENTRY))
    {
        Ok(_) => Ok(Some(true)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Some(false)),
        Err(error) => Err(format!("无法读取开机自启动设置。{error}")),
    }
}

#[tauri::command]
pub fn set_autostart(window: WebviewWindow, enabled: bool) -> Result<bool, String> {
    if !supported(&window)? {
        return Err("仅默认账号库支持开机自启动。".into());
    }
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let result = if enabled {
        let executable =
            std::env::current_exe().map_err(|error| format!("无法确定账号簿程序路径。{error}"))?;
        user.create_subkey(RUN_PATH)
            .and_then(|(key, _)| key.set_value(ENTRY, &command(&executable)))
    } else {
        match user
            .open_subkey_with_flags(RUN_PATH, KEY_SET_VALUE)
            .and_then(|key| key.delete_value(ENTRY))
        {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    };
    result.map_err(|error| format!("无法更新开机自启动设置。{error}"))?;
    Ok(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_windows_paths_with_spaces() {
        let executable = Path::new(r"C:\My Apps\账号簿\Account Desk.exe");
        assert_eq!(
            command(executable),
            r#""C:\My Apps\账号簿\Account Desk.exe""#
        );
    }
}
