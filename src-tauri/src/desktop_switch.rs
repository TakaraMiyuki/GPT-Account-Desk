use crate::{browser, get_account, model, AppState};
use serde::Serialize;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tauri::{State, WebviewWindow};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::Mutex,
};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

const LOGIN_SUBMITTED: &str = "登录流程已提交，尚未核对到目标邮箱。如果 Codex 显示欢迎页，请完成引导后在个人资料中确认当前账号。";
pub(crate) const PASSWORD_FIELD: &str = "未能在无痕登录页识别或填写密码框。请在当前页面继续登录。";
pub(crate) const PASSWORD_SUBMIT: &str =
    "已找到密码框，但未能确认提交。请在无痕登录页检查密码和登录按钮。";
pub(crate) const PASSWORD_NEXT: &str =
    "已尝试提交密码，但未进入验证码或完成登录。请检查登录页显示的提示。";
pub(crate) const EMAIL_CODE_MANUAL: &str = "未能自动填写邮箱验证码，请在当前登录页手动完成验证。";
static BROWSER_LOGIN: Mutex<()> = Mutex::const_new(());

fn can_use_login_mailbox(account: &model::Account, email: &str) -> bool {
    account.info.rebind == model::Rebind::Changed && account.info.email.eq_ignore_ascii_case(email)
}

async fn wait_for_email_code(
    path: &Path,
    email: &str,
    since: chrono::DateTime<chrono::Utc>,
) -> Result<Zeroizing<String>, String> {
    let row = crate::rebind::library_line(path, email).ok_or(EMAIL_CODE_MANUAL)?;
    let mut mailbox = crate::mail::GraphMailbox::from_line(&row).ok_or(EMAIL_CODE_MANUAL)?;
    loop {
        match mailbox.login_code_since(since).await {
            Ok(Some(code)) => return Ok(code),
            Err(error) if error.fatal => return Err(EMAIL_CODE_MANUAL.into()),
            _ => tokio::time::sleep(Duration::from_secs(3)).await,
        }
    }
}

// Windows launches the Store app by its app ID, while the package execution
// alias otherwise gets a separate "chatgpt-desktop" single-instance lock.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DesktopProfile {
    Native(PathBuf),
    Isolated(PathBuf),
}

impl DesktopProfile {
    pub(crate) fn native() -> Result<Self, String> {
        Self::native_in(std::env::var_os("APPDATA").map(PathBuf::from))
    }

    pub(crate) fn native_in(roaming: Option<PathBuf>) -> Result<Self, String> {
        let roaming = roaming
            .filter(|p| p.is_absolute() && p.to_str().is_some())
            .ok_or("无法确定 Windows 漫游应用数据目录，请检查 APPDATA 后重试。")?;
        Ok(Self::Native(roaming.join(r"Codex\web\Codex")))
    }

    pub(crate) fn directory(&self) -> &Path {
        match self {
            Self::Native(dir) | Self::Isolated(dir) => dir,
        }
    }
}

pub(crate) const AMBIGUOUS_DESKTOP: &str =
    "检测到多个匹配的 Codex 进程。请先保存任务，完全退出重复的客户端后再重试。";

fn switch_target<'a>(
    inner: &'a mut crate::Inner,
    id: Uuid,
    expected_generation: Option<u64>,
    version: Option<&str>,
    staged_proxy: Option<&crate::codex_proxy::ProxyPlan>,
) -> Result<&'a model::Account, String> {
    inner.expire();
    let generation = inner.generation;
    let vault = inner.vault()?;
    let account = get_account(&vault.book.accounts, id)?;
    account.require_stable_link()?;
    if account.is_manually_unavailable() {
        return Err("目标账号已停用。请先确认可用，再切换 Codex。".into());
    }
    if account.archived_at.is_some() {
        return Err("账号已归档，请先恢复。".into());
    }
    if account.password.is_empty() {
        return Err("请先保存目标账号的登录密码。".into());
    }
    if expected_generation != Some(generation)
        || vault.check_edit_version(account, version).is_err()
    {
        return Err("账号库或目标账号已更改，请重新确认换号。".into());
    }
    if let Some(proxy) = staged_proxy {
        proxy.check_current(&vault.book, id)?;
    } else if crate::codex_proxy::ProxyPlan::resolve(&vault.book, id)?.is_explicit() {
        // This flow signs out an already running desktop. Its network settings
        // cannot be changed by opening a browser with different arguments.
        return Err(
            "浏览器换号无法更改当前 Codex 窗口的出口。请使用「授权 Codex」或「一键切换」。".into(),
        );
    }
    Ok(account)
}

pub enum LoginTarget<'a> {
    Desktop(&'a str),
    TeamDesktop,
    Staging {
        url: &'a str,
        version: &'a str,
        proxy: &'a crate::codex_proxy::ProxyPlan,
        opened: &'a mut bool,
    },
}

#[tauri::command]
pub async fn switch_desktop_account(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
    vault_generation: Option<u64>,
    edit_version: Option<String>,
    tasks_confirmed: Option<bool>,
) -> Result<Option<String>, String> {
    if window.label() != "main" {
        return Err("请在账号详情中发起换号。".into());
    }
    let _job = state
        .codex_jobs
        .foreground(crate::CodexJob::Desktop(id))
        .await?;
    let _desktop = state.reserve_desktop()?;
    let (email, browser, generation) = {
        let mut inner = state.guard()?;
        let email = switch_target(
            &mut inner,
            id,
            vault_generation,
            edit_version.as_deref(),
            None,
        )?
        .info
        .email
        .clone();
        crate::device_book::guard_desktop(inner.vault()?, &state.path, id)
            .map_err(|e| format!("目标账号：{e}"))?;
        state.upstream_limits.check(id)?;
        if tasks_confirmed != Some(true) {
            return Err("无法确认全部任务状态。请先检查 Codex 中的任务，再确认换号。".into());
        }
        let vault = inner.vault()?;
        vault.activity();
        (email, vault.book.settings.browser.clone(), inner.generation)
    };
    let version = edit_version.as_deref().ok_or("请重新确认目标账号。")?;
    let record = crate::health::start_switch(&state, generation, Some(id), None);
    let result = fill_browser_login(
        &state,
        LoginSource::Local(id),
        &email,
        generation,
        &browser,
        LoginTarget::Desktop(version),
    )
    .await;
    if result
        .as_ref()
        .is_err_and(|message| message == LOGIN_SUBMITTED)
    {
        crate::health::finish_switch_as(&state, generation, record, "submitted");
        return Ok(Some(LOGIN_SUBMITTED.into()));
    }
    crate::health::finish_switch(&state, generation, record, result.is_ok());
    result.map(|_| None)
}

pub(crate) enum LoginSource<'a> {
    Local(Uuid),
    Team(&'a crate::team::desktop::Login),
}

pub async fn fill_browser_login(
    state: &AppState,
    source: LoginSource<'_>,
    email: &str,
    generation: u64,
    browser: &str,
    target: LoginTarget<'_>,
) -> Result<(), String> {
    let mut desktop_opened = false;
    let (staging, version, private_opened) = match target {
        LoginTarget::Desktop(version) => (None, Some(version), &mut desktop_opened),
        LoginTarget::TeamDesktop => (None, None, &mut desktop_opened),
        LoginTarget::Staging {
            url,
            version,
            proxy,
            opened,
        } => (Some((url, proxy)), Some(version), opened),
    };
    let authorization_url = staging.map(|(url, _)| url);
    let validate = || -> Result<(), String> {
        let id = match &source {
            LoginSource::Team(login) => return login.check(state),
            LoginSource::Local(id) => *id,
        };
        let mut inner = state.guard()?;
        if let Some(version) = version {
            switch_target(
                &mut inner,
                id,
                Some(generation),
                Some(version),
                staging.map(|(_, proxy)| proxy),
            )?;
            crate::device_book::guard_desktop(inner.vault()?, &state.path, id)
                .map_err(|e| format!("目标账号：{e}"))?;
        } else {
            if inner.generation != generation {
                return Err(crate::LOCKED.into());
            }
            let row = get_account(&inner.vault()?.book.accounts, id)?;
            if row.is_manually_unavailable() || !row.info.email.eq_ignore_ascii_case(email) {
                return Err("账号已停用或更改，自动登录已停止。".into());
            }
        }
        Ok(())
    };
    validate()?;
    let _browser = BROWSER_LOGIN
        .try_lock()
        .map_err(|_| "已有一个 Codex 自动登录正在进行。")?;
    if authorization_url.is_some_and(|url| !is_oauth_issuer_url(url)) {
        return Err("授权链接的来源无法确认。".into());
    }
    let (prefer_team, email_otp) = match &source {
        LoginSource::Local(id) => {
            let mut inner = state.guard()?;
            let row = get_account(&inner.vault()?.book.accounts, *id)?;
            (row.prefers_team(), can_use_login_mailbox(row, email))
        }
        LoginSource::Team(login) => (login.prefers_team(state), false),
    };
    let (browser_wait_seconds, total_seconds) = if authorization_url.is_some() {
        // The loopback OAuth attempt times out after 180 seconds.
        (150, 175)
    } else {
        // Allow time for desktop sign-out, OAuth handoff and identity verification.
        (180, 285)
    };

    let system = std::env::var_os("SystemRoot").ok_or("找不到 Windows PowerShell。")?;
    let powershell =
        std::path::PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if !browser::private_browser_available(browser) {
        return Err("未找到所选登录浏览器，或无法使用无痕模式。请检查登录浏览器设置。".into());
    }
    // Windows environment blocks are Unicode. Keep the embedded script below
    // the per-variable size limit without expanding it to base64.
    let bootstrap: Vec<u8> = r"$source = $env:ACCOUNT_DESK_SWITCH_SOURCE; Remove-Item Env:ACCOUNT_DESK_SWITCH_SOURCE; & ([scriptblock]::Create($source))"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    if let LoginSource::Team(login) = &source {
        login.check(state)?;
    }
    let profile = authorization_url
        .is_none()
        .then(DesktopProfile::native)
        .transpose()?;
    let mut child = Command::new(powershell)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &data_encoding::BASE64.encode(&bootstrap),
        ])
        .env(
            "ACCOUNT_DESK_SWITCH_SOURCE",
            include_str!("desktop_switch.ps1"),
        )
        .env("ACCOUNT_DESK_RUNTIME", include_str!("desktop_runtime.ps1"))
        .env("ACCOUNT_DESK_OTP", include_str!("desktop_otp.ps1"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "无法启动 Codex 桌面换号。")?;
    let mut input = child.stdin.take().ok_or("无法连接换号程序。")?;
    let mut output = BufReader::new(child.stdout.take().ok_or("无法连接换号程序。")?).lines();
    #[derive(Serialize)]
    struct Request<'a> {
        email: &'a str,
        authorization_url: Option<&'a str>,
        profile: Option<DesktopProfile>,
        browser_wait_seconds: u64,
        prefer_team: bool,
        email_otp: bool,
    }
    let mut request = Zeroizing::new(
        serde_json::to_vec(&Request {
            email,
            authorization_url,
            profile,
            browser_wait_seconds,
            prefer_team,
            email_otp,
        })
        .map_err(|_| "无法准备自动登录。")?,
    );
    request.push(b'\n');
    input
        .write_all(&request)
        .await
        .map_err(|_| "无法连接换号程序。")?;
    drop(request);

    let mut timer = tokio::time::interval(Duration::from_millis(400));
    let mut password_sent = false;
    let mut password_at = None;
    let mut email_code_sent = false;
    let mut otp_sent = false;
    let flow = async {
        loop {
            let line = tokio::select! {
                line = output.next_line() => line.map_err(|_| "无法读取换号状态。")?,
                _ = timer.tick() => {
                    validate()?;
                    continue;
                }
            };
            validate()?;
            // The helper must ask again immediately before each destructive UI action.
            if line.as_deref() == Some("before-logout") {
                if staging.is_some() {
                    return Err("当前操作不允许退出桌面账号。".into());
                }
                input
                    .write_all(b"continue\n")
                    .await
                    .map_err(|_| "换号程序已结束。")?;
                continue;
            }
            if let Some(url) = line
                .as_deref()
                .and_then(|line| line.strip_prefix("authorize "))
            {
                let opened = !*private_opened
                    && match staging {
                        Some((expected, proxy)) => {
                            expected == url
                                && browser::open_account_authorization(browser, url, true, proxy)
                        }
                        None => {
                            is_authorization_link(url)
                                && browser::open_authorization(browser, url, true)
                        }
                    };
                *private_opened |= opened;
                input
                    .write_all(if opened { b"true\n" } else { b"false\n" })
                    .await
                    .map_err(|_| "登录程序已结束。")?;
                continue;
            }
            if let Some(sequence) = line
                .as_deref()
                .and_then(|line| line.strip_prefix("clipboard "))
                .and_then(|value| value.parse::<NonZeroU32>().ok())
            {
                crate::clipboard::clear(sequence);
                continue;
            }
            match line.as_deref() {
                Some("password" | "otp" | "email-otp") => {
                    if !*private_opened {
                        return Err("尚未打开无痕登录窗口。".into());
                    }
                    let is_password = line.as_deref() == Some("password");
                    let is_email_code = line.as_deref() == Some("email-otp");
                    let sent = if is_password {
                        &mut password_sent
                    } else if is_email_code {
                        &mut email_code_sent
                    } else {
                        &mut otp_sent
                    };
                    if *sent {
                        return Err("登录页重复请求凭据，自动登录已停止。".into());
                    }
                    *sent = true;
                    if !is_password && !is_email_code {
                        let remaining = 30 - model::now() % 30;
                        if remaining <= 5 {
                            tokio::time::sleep(Duration::from_secs(remaining)).await;
                        }
                    }
                    validate()?;
                    let mut value = match &source {
                        LoginSource::Local(_) if is_email_code && email_otp => {
                            let since = password_at.ok_or(EMAIL_CODE_MANUAL)?;
                            let poll = tokio::time::timeout(
                                Duration::from_secs(45),
                                wait_for_email_code(&state.path, email, since),
                            );
                            tokio::pin!(poll);
                            loop {
                                tokio::select! {
                                    result = &mut poll => break result.map_err(|_| EMAIL_CODE_MANUAL)??,
                                    _ = timer.tick() => validate()?,
                                }
                            }
                        }
                        _ if is_email_code => return Err(EMAIL_CODE_MANUAL.into()),
                        LoginSource::Team(login) => login.field(state, email, is_password).await?,
                        LoginSource::Local(id) => {
                            let mut inner = state.guard()?;
                            if inner.generation != generation {
                                return Err("账号库已锁定，自动登录已停止。".into());
                            }
                            let account = get_account(&inner.vault()?.book.accounts, *id)?;
                            if account.is_manually_unavailable()
                                || !account.info.email.eq_ignore_ascii_case(email)
                            {
                                return Err("账号邮箱已更改，自动登录已停止。".into());
                            }
                            if is_password {
                                if account.password.is_empty() {
                                    return Err("请先保存目标账号的登录密码。".into());
                                }
                                account.password.clone()
                            } else {
                                if account.totp.is_empty() {
                                    return Err(
                                        "目标账号未保存验证器密钥，请在登录页完成二次验证。".into(),
                                    );
                                }
                                Zeroizing::new(model::totp_code(&account.totp, model::now())?)
                            }
                        }
                    };
                    validate()?;
                    // A JSON string keeps whitespace and newlines in passwords on one IPC line.
                    let mut wire = Zeroizing::new(
                        serde_json::to_vec(&*value).map_err(|_| "无法准备登录凭据。")?,
                    );
                    zeroize::Zeroize::zeroize(&mut *value);
                    wire.push(b'\n');
                    if is_password {
                        password_at = Some(chrono::Utc::now());
                    }
                    input
                        .write_all(&wire)
                        .await
                        .map_err(|_| "登录程序已结束。")?;
                }
                // Workspace selection is not consent. The browser callback and identity
                // check during online verification remain the only way to finish linking.
                Some("await-callback")
                    if authorization_url.is_some()
                        && (otp_sent || email_code_sent || (prefer_team && password_sent)) =>
                {
                    return Ok(())
                }
                Some("ok") => return Ok(()),
                Some("active-task") => {
                    return Err("检测到 Codex 正在运行任务，已停止换号。请等待任务结束。".into())
                }
                Some("window") => {
                    return Err("请保持一个已打开的 Codex 桌面主窗口，再重试。".into())
                }
                Some("ambiguous") => return Err(AMBIGUOUS_DESKTOP.into()),
                Some("missing") => return Err("未找到 Microsoft Store 版 Codex。".into()),
                Some("profile") => {
                    return Err(
                        "无法打开 Codex 个人资料菜单。请在 Codex 中显示左侧边栏后重试。".into(),
                    )
                }
                Some("menu") => {
                    return Err(
                        "已打开 Codex 个人资料菜单，但未找到退出登录。请检查菜单中是否有该选项。"
                            .into(),
                    )
                }
                Some("signout") => {
                    return Err("未能确认 Codex 已进入登录界面，请检查客户端。".into())
                }
                Some("page") => return Err("未在无痕窗口中找到可确认来源的 OpenAI 登录页。".into()),
                Some("link") => {
                    return Err("无法从 Codex 取得登录链接，请检查 Codex 显示的登录提示。".into())
                }
                Some("private") => return Err("无法用所选浏览器打开无痕登录窗口。".into()),
                Some("challenge") => {
                    return Err("登录页需要额外验证或未识别到输入框，请查看登录页。".into())
                }
                Some("email-field") => {
                    return Err("邮箱输入框未稳定或填写未生效，请在无痕窗口继续登录。".into())
                }
                Some("email-conflict") => {
                    return Err(
                        "登录页已有其他邮箱，已停止自动填写。请核对无痕窗口中的账号。".into(),
                    )
                }
                Some("email-submit") => {
                    return Err("邮箱已填写，未找到可用的继续按钮。请在无痕窗口继续登录。".into())
                }
                Some("email-next") => {
                    return Err(
                        "已尝试提交邮箱，尚未识别到密码页。请在无痕窗口检查登录提示或完成验证。"
                            .into(),
                    )
                }
                Some("password-field") => return Err(PASSWORD_FIELD.into()),
                Some("password-submit") => return Err(PASSWORD_SUBMIT.into()),
                Some("password-next") => return Err(PASSWORD_NEXT.into()),
                Some("email-manual") => return Err(EMAIL_CODE_MANUAL.into()),
                Some("identity") => return Err(LOGIN_SUBMITTED.into()),
                Some("unsupported") | None => {
                    return Err("自动换号提前结束，请查看 Codex 当前的登录状态。".into())
                }
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(total_seconds), flow)
        .await
        .map_err(|_| "自动换号已超时，请检查 Codex 或浏览器的登录状态。")?
}

fn is_authorization_link(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    if (url.host_str(), url.path()) == (Some("chatgpt.com"), "/codex/desktop-auth") {
        return url.query_pairs().any(|(key, value)| {
            key == "authorize_url"
                && Url::parse(&value).is_ok_and(|issuer| is_oauth_issuer(&issuer))
        });
    }
    is_oauth_issuer(&url)
}

fn is_oauth_issuer(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.host_str(), Some("auth.openai.com" | "auth0.openai.com"))
        && url.path() == "/oauth/authorize"
        && url
            .query_pairs()
            .any(|(key, value)| key == "state" && !value.is_empty())
}

fn is_oauth_issuer_url(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| is_oauth_issuer(&url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_accounts_can_use_their_current_mailbox() {
        let (mut accounts, _) =
            crate::import::plan("new@example.com----example----", &[], &Default::default())
                .unwrap();
        let account = &mut accounts[0];
        account.info.previous_email = "old@example.com".into();
        for state in [model::Rebind::Unchanged, model::Rebind::Native] {
            account.info.rebind = state;
            assert!(!can_use_login_mailbox(account, "new@example.com"));
        }
        account.info.rebind = model::Rebind::Changed;
        assert!(!can_use_login_mailbox(account, "old@example.com"));
        assert!(can_use_login_mailbox(account, "NEW@example.com"));
    }

    #[tokio::test]
    async fn missing_library_falls_back_without_contacting_a_mailbox() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.vault");
        let error = wait_for_email_code(&path, "new@example.com", chrono::Utc::now())
            .await
            .unwrap_err();
        assert_eq!(error, EMAIL_CODE_MANUAL);
    }

    #[test]
    fn revalidates_the_confirmed_target_and_vault_before_each_logout() {
        let mut vault = crate::Vault::new("synthetic-switch-test").unwrap();
        let (accounts, _) = crate::import::plan(
            "sample@example.com----example----",
            &[],
            &Default::default(),
        )
        .unwrap();
        let id = accounts[0].info.id;
        let version = vault.edit_version(&accounts[0]).unwrap();
        vault.book.accounts = accounts;
        let mut inner = crate::Inner {
            verified_desktop: None,
            current: Some(vault),
            generation: 2,
            notify_lock: false,
            monitor: Default::default(),
        };
        let check =
            |i: &mut crate::Inner| switch_target(i, id, Some(2), Some(&version), None).map(|_| ());
        check(&mut inner).unwrap();
        assert!(switch_target(&mut inner, id, Some(1), Some(&version), None).is_err());
        assert!(switch_target(&mut inner, id, Some(2), None, None).is_err());
        inner.vault().unwrap().book.account_identity.insert(
            id,
            crate::identity::AccountIdentity {
                enabled: true,
                ..Default::default()
            },
        );
        assert!(check(&mut inner).unwrap_err().contains("固定出口"));
        inner.vault().unwrap().book.account_egress.insert(
            id,
            crate::codex_proxy::AccountEgress {
                url: "http://route.test:8111".into(),
                ..Default::default()
            },
        );
        let fixed =
            crate::codex_proxy::ProxyPlan::resolve(&inner.vault().unwrap().book, id).unwrap();
        assert!(check(&mut inner).unwrap_err().contains("浏览器换号"));
        assert!(switch_target(&mut inner, id, Some(2), Some(&version), Some(&fixed)).is_ok());
        inner.vault().unwrap().book.account_egress.remove(&id);
        assert!(switch_target(&mut inner, id, Some(2), Some(&version), Some(&fixed)).is_err());
        inner.vault().unwrap().book.account_identity.remove(&id);
        inner.vault().unwrap().book.accounts[0].info.availability =
            model::Availability::Unavailable;
        assert!(check(&mut inner).unwrap_err().contains("停用"));
        inner.vault().unwrap().book.accounts[0].info.availability = model::Availability::Unchecked;
        inner.vault().unwrap().book.accounts[0].info.email = "other@example.com".into();
        assert!(check(&mut inner).is_err());
        inner.lock();
        assert!(check(&mut inner).is_err());
    }

    #[test]
    fn checks_the_desktop_handoff_and_its_nested_oauth_origin() {
        assert!(is_authorization_link(
            "https://auth.openai.com/oauth/authorize?state=synthetic"
        ));
        assert!(is_authorization_link("https://chatgpt.com/codex/desktop-auth?authorize_url=https%3A%2F%2Fauth.openai.com%2Foauth%2Fauthorize%3Fstate%3Dsynthetic"));
        assert!(!is_authorization_link("https://auth.openai.com/log-in"));
        assert!(!is_authorization_link(
            "https://auth.openai.com/oauth/authorize"
        ));
        assert!(!is_authorization_link("https://chatgpt.com/codex/desktop-auth?authorize_url=https%3A%2F%2Fexample.test%2Foauth%2Fauthorize%3Fstate%3Dsynthetic"));
    }
}
