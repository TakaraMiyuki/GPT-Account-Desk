use std::{
    ffi::{c_void, OsString},
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
};

#[link(name = "shlwapi")]
extern "system" {
    fn AssocQueryStringW(
        flags: u32,
        kind: u32,
        association: *const u16,
        verb: *const u16,
        output: *mut u16,
        length: *mut u32,
    ) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn known_browser(name: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    match name {
        "firefox" => {
            for root in [&program_files, &program_files_x86].into_iter().flatten() {
                candidates.push(root.join(r"Mozilla Firefox/firefox.exe"));
            }
        }
        "edge" => {
            for root in [&program_files_x86, &program_files].into_iter().flatten() {
                candidates.push(root.join(r"Microsoft/Edge/Application/msedge.exe"));
            }
        }
        "chrome" => {
            for root in [&program_files, &program_files_x86, &local_app_data]
                .into_iter()
                .flatten()
            {
                candidates.push(root.join(r"Google/Chrome/Application/chrome.exe"));
            }
        }
        "brave" => {
            for root in [&program_files, &program_files_x86, &local_app_data]
                .into_iter()
                .flatten()
            {
                candidates.push(root.join(r"BraveSoftware/Brave-Browser/Application/brave.exe"));
            }
        }
        _ => return None,
    }
    candidates.into_iter().find(|path| path.is_file())
}

pub(crate) fn selected_browser(preference: &str) -> Option<PathBuf> {
    if preference == "system" {
        return default_browser();
    }
    known_browser(preference)
}

fn default_browser() -> Option<PathBuf> {
    const ASSOCF_IS_PROTOCOL: u32 = 0x1000;
    const ASSOCSTR_EXECUTABLE: u32 = 2;
    let protocol = wide("https");
    let open = wide("open");
    let mut buffer = vec![0u16; 4096];
    let mut length = buffer.len() as u32;
    // Windows resolves the current user's HTTPS handler to its registered binary.
    // Some builds return ERROR_NO_ASSOCIATION unless the open verb is explicit.
    let mut code = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_EXECUTABLE,
            protocol.as_ptr(),
            open.as_ptr(),
            buffer.as_mut_ptr(),
            &mut length,
        )
    };
    if code != 0 {
        let mut length = buffer.len() as u32;
        code = unsafe {
            AssocQueryStringW(
                ASSOCF_IS_PROTOCOL,
                ASSOCSTR_EXECUTABLE,
                protocol.as_ptr(),
                null(),
                buffer.as_mut_ptr(),
                &mut length,
            )
        };
    }
    if code != 0 {
        return None;
    }
    let end = buffer.iter().position(|unit| *unit == 0)?;
    let path = PathBuf::from(OsString::from_wide(&buffer[..end]));
    (path.is_absolute() && path.is_file()).then_some(path)
}

struct PrivateMode {
    flag: &'static str,
    policy_path: &'static str,
    policy_value: &'static str,
}

fn private_mode(executable: &Path) -> Option<PrivateMode> {
    let name = executable.file_name()?.to_str()?.to_ascii_lowercase();
    let (flag, policy_path, policy_value) = match name.as_str() {
        "msedge.exe" => (
            "--inprivate",
            r"SOFTWARE\Policies\Microsoft\Edge",
            "InPrivateModeAvailability",
        ),
        "chrome.exe" => (
            "--incognito",
            r"SOFTWARE\Policies\Google\Chrome",
            "IncognitoModeAvailability",
        ),
        "brave.exe" => (
            "--incognito",
            r"SOFTWARE\Policies\BraveSoftware\Brave",
            "IncognitoModeAvailability",
        ),
        "firefox.exe" => (
            "--private-window",
            r"SOFTWARE\Policies\Mozilla\Firefox",
            "DisablePrivateBrowsing",
        ),
        _ => return None,
    };
    Some(PrivateMode {
        flag,
        policy_path,
        policy_value,
    })
}

fn registry_disables_private_mode(mode: &PrivateMode) -> bool {
    let path = wide(mode.policy_path);
    let name = wide(mode.policy_value);
    // Inspect both machine and user policy, including the 32-bit policy registry view.
    [0x8000_0001u32, 0x8000_0002].into_iter().any(|root| {
        [0x1_0010, 0x2_0010].into_iter().any(|flags| {
            let mut value = 0u32;
            let mut size = 4u32;
            let status = unsafe {
                RegGetValueW(
                    root as i32 as isize,
                    path.as_ptr(),
                    name.as_ptr(),
                    flags,
                    null_mut(),
                    (&mut value as *mut u32).cast(),
                    &mut size,
                )
            };
            status == 0 && size == 4 && value == 1
        })
    })
}

fn private_command(
    preference: &str,
    url: &str,
    fresh_window: bool,
    fixed: Option<(&crate::codex_proxy::ProxyPlan, &Path)>,
) -> Option<Command> {
    let executable = selected_browser(preference)?;
    let mode = private_mode(&executable)?;
    if registry_disables_private_mode(&mode) {
        return None;
    }
    if executable
        .file_name()?
        .to_str()?
        .eq_ignore_ascii_case("firefox.exe")
    {
        let policy = executable
            .parent()?
            .join("distribution")
            .join("policies.json");
        if let Ok(contents) = std::fs::read_to_string(policy) {
            if serde_json::from_str::<serde_json::Value>(&contents)
                .ok()
                .is_some_and(|data| data["policies"]["DisablePrivateBrowsing"] == true)
            {
                return None;
            }
        }
    }
    private_launch(&executable, &mode, url, fresh_window, fixed)
}

fn private_launch(
    executable: &Path,
    mode: &PrivateMode,
    url: &str,
    fresh_window: bool,
    fixed: Option<(&crate::codex_proxy::ProxyPlan, &Path)>,
) -> Option<Command> {
    let mut command = Command::new(executable);
    command.arg(mode.flag);
    if fresh_window && mode.flag != "--private-window" {
        // Autofill must not reuse an existing Chromium private window.
        command.arg("--new-window");
    }
    if let Some((proxy, profile)) = fixed {
        if mode.flag == "--private-window" || !proxy.is_explicit() {
            return None;
        }
        // A running browser may forward a new URL to its existing process and
        // discard the new command line. Use a temporary profile per login.
        let mut arg = OsString::from("--user-data-dir=");
        arg.push(profile);
        command
            .arg(arg)
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .args(proxy.chromium_args());
    }
    command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000);
    Some(command)
}

pub fn open_authorization(preference: &str, url: &str, private_window: bool) -> bool {
    if private_window {
        // A direct process call sends the URL as one argument and avoids the shell and ordinary-mode fallback.
        return private_command(preference, url, false, None)
            .is_some_and(|mut command| command.spawn().is_ok());
    }
    if preference == "system" {
        return open::that_detached(url).is_ok();
    }
    if let Some(executable) = known_browser(preference) {
        let mut command = Command::new(executable);
        command
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000);
        return command.spawn().is_ok();
    }
    false
}

pub(crate) const FIXED_OPEN_FAILED: &str =
    "未能通过固定出口打开授权窗口，请检查登录浏览器设置后重试。";

pub(crate) fn check_account_browser(
    preference: &str,
    proxy: &crate::codex_proxy::ProxyPlan,
) -> Result<(), &'static str> {
    if proxy.is_explicit() {
        let supported = selected_browser(preference)
            .as_deref()
            .and_then(private_mode)
            .is_some_and(|mode| mode.flag != "--private-window");
        if !supported || !private_browser_available(preference) {
            return Err("当前浏览器无法按账号固定出口授权。请在「设置 → 登录浏览器」选择可用的 Edge、Chrome 或 Brave。");
        }
    }
    Ok(())
}

pub(crate) fn open_account_authorization(
    preference: &str,
    url: &str,
    fresh_window: bool,
    proxy: &crate::codex_proxy::ProxyPlan,
) -> bool {
    if !proxy.is_explicit() {
        return private_command(preference, url, fresh_window, None)
            .is_some_and(|mut command| command.spawn().is_ok());
    }
    let Ok(profile) = tempfile::Builder::new()
        .prefix("account-desk-login-")
        .tempdir()
    else {
        return false;
    };
    let Some(mut command) =
        private_command(preference, url, fresh_window, Some((proxy, profile.path())))
    else {
        return false;
    };
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    // Do not close a browser the user is still using, including after cancellation.
    std::thread::spawn(move || {
        let _ = child.wait();
        drop(profile);
    });
    true
}

pub fn private_browser_available(preference: &str) -> bool {
    private_command(preference, "", false, None).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_authorization_uses_an_isolated_proxy_for_both_browser_flows() {
        let proxy = crate::codex_proxy::ProxyPlan::for_account(
            crate::codex_proxy::Mode::Off,
            Some(&crate::codex_proxy::AccountEgress {
                url: "http://fake:private@proxy.test:8111".into(),
                ..Default::default()
            }),
        )
        .unwrap();
        let url = "https://auth.openai.com/fixture";
        for fresh in [false, true] {
            for name in ["chrome.exe", "msedge.exe", "brave.exe", "firefox.exe"] {
                let exe = Path::new(name);
                let mode = private_mode(exe).unwrap();
                let command = private_launch(
                    exe,
                    &mode,
                    url,
                    fresh,
                    Some((&proxy, Path::new("qa-profile"))),
                );
                if name == "firefox.exe" {
                    assert!(command.is_none());
                    assert!(private_launch(exe, &mode, url, fresh, None).is_some());
                    continue;
                }
                let command = command.unwrap();
                let args: Vec<_> = command
                    .get_args()
                    .map(|arg| arg.to_string_lossy())
                    .collect();
                assert!(args
                    .iter()
                    .any(|arg| arg == "--proxy-server=http://proxy.test:8111"));
                assert!(args.iter().any(|arg| arg == "--user-data-dir=qa-profile"));
                assert!(!args.iter().any(|arg| arg.contains("private@")));
                assert_eq!(args.iter().any(|arg| arg == "--new-window"), fresh);
                assert_eq!(args.last().unwrap(), url);
            }
        }
    }

    #[test]
    fn missing_explicit_browser_does_not_fall_back_to_default() {
        assert!(selected_browser("missing").is_none());
        assert!(!private_browser_available("missing"));
    }

    #[test]
    fn detects_firefox_when_installed() {
        if Path::new("C:/Program Files/Mozilla Firefox/firefox.exe").is_file()
            || Path::new("C:/Program Files (x86)/Mozilla Firefox/firefox.exe").is_file()
        {
            let browser = selected_browser("firefox").expect("installed Firefox should resolve");
            assert_eq!(
                browser.file_name().and_then(|name| name.to_str()),
                Some("firefox.exe")
            );
        }
    }

    #[test]
    fn maps_only_browsers_with_known_private_flags() {
        for (exe, flag) in [
            ("msedge.exe", "--inprivate"),
            ("chrome.exe", "--incognito"),
            ("brave.exe", "--incognito"),
            ("firefox.exe", "--private-window"),
        ] {
            assert_eq!(private_mode(Path::new(exe)).unwrap().flag, flag);
        }
        assert!(private_mode(Path::new("unrecognized.exe")).is_none());
    }

    #[test]
    fn uses_the_registered_windows_browser_and_passes_the_url_as_a_separate_argument() {
        let resolved = default_browser();
        if let Some(wanted) = std::env::var_os("ACCOUNT_DESK_QA_BROWSER") {
            assert_eq!(
                resolved.as_deref().and_then(Path::file_name),
                Some(wanted.as_os_str())
            );
            assert!(
                private_command("system", "https://auth.openai.com/fixture", false, None).is_some()
            );
        }
        let Some(executable) = resolved else {
            return;
        };
        let Some(mode) = private_mode(&executable) else {
            return;
        };
        let url = "https://auth.openai.com/fixture?example=a%20b&mode=test";
        if let Some(command) = private_command("system", url, false, None) {
            assert_eq!(command.get_program(), executable.as_os_str());
            assert_eq!(command.get_args().collect::<Vec<_>>(), [mode.flag, url]);
        }
        if let Some(command) = private_command("system", url, true, None) {
            let mut expected = vec![mode.flag];
            if mode.flag != "--private-window" {
                expected.push("--new-window");
            }
            expected.push(url);
            assert_eq!(command.get_args().collect::<Vec<_>>(), expected);
        }
    }
}
