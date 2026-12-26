use crate::codex_proxy::Mode as ProxyMode;
use crate::model::{now, ConnectionState, Observation};
use crate::{login, ownership, quota};
use serde_json::{json, Value};
use std::{
    future::Future,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    time::timeout,
};
use zeroize::Zeroizing;

pub enum Failure {
    Auth,
    SignedOut,
    RefreshTemporary,
    QuotaDenied,
    WorkspaceUnavailable,
    IdentityChanged,
    IdentityUnclear(&'static str),
    Network,
    WorkspaceTimeout,
    Request(&'static str),
    Unsupported,
}

impl Failure {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Auth => {
                "Codex 拒绝刷新授权，已暂停检查。请在对应客户端重新登录或重新连接托管账号。"
            }
            Self::SignedOut => "当前没有 ChatGPT 登录，请确认后重新连接此账号。",
            Self::RefreshTemporary => {
                "授权刷新服务暂不可用，请稍后手动复核。尚无法判断授权是否失效。"
            }
            Self::QuotaDenied => "身份可读，但额度请求被拒绝。请核对工作区权限后手动复查。",
            Self::WorkspaceUnavailable => {
                "工作区路由或访问权限暂不可用，请先核对工作区与网络再检查。"
            }
            Self::IdentityChanged => {
                "检测期间 Codex 登录已变化，已丢弃本次额度。请重新核对身份和工作区。"
            }
            Self::IdentityUnclear(reason) => reason,
            Self::WorkspaceTimeout => "Codex 工作区查询超时，请检查网络和系统代理后重试。",
            Self::Request(reason) => reason,
            Self::Network => "暂时无法完成 Codex 检查，请稍后重试。",
            Self::Unsupported => "无法通过该 Codex CLI 读取账号，请检查版本或重新选择程序。",
        }
    }

    pub fn status(&self) -> &'static str {
        match self {
            Self::Auth => "reauth",
            Self::SignedOut => "signedOut",
            Self::RefreshTemporary => "temporary",
            Self::QuotaDenied => "quotaDenied",
            Self::WorkspaceUnavailable | Self::WorkspaceTimeout => "workspace",
            Self::IdentityChanged => "changed",
            Self::IdentityUnclear(_) => "review",
            _ => "unavailable",
        }
    }
}

pub type RpcResult<T> = Result<T, Failure>;

pub struct Identity {
    pub email: String,
    pub user_id: Option<String>,
    pub workspace_id: Option<String>,
    pub plan: Option<String>,
}

fn identity_field(result: &Value, name: &str) -> RpcResult<Option<String>> {
    let mut field = None;
    for value in [&result[name], &result["account"][name]] {
        if value.is_null() {
            continue;
        }
        let id =
            crate::usage::valid_id(value).ok_or(Failure::IdentityUnclear(ownership::AMBIGUOUS))?;
        if field.is_some_and(|known| known != id) {
            return Err(Failure::IdentityUnclear(ownership::AMBIGUOUS));
        }
        field = Some(id);
    }
    Ok(field.map(str::to_owned))
}

fn workspace_field(result: &Value) -> RpcResult<Option<String>> {
    let routing = &result["workspaceRouting"];
    let mut workspace = identity_field(result, "workspaceId")?
        .or(identity_field(result, "accountId")?)
        .or(identity_field(routing, "chatgptAccountId")?)
        .or(identity_field(routing, "workspaceId")?);
    for list in [&result["workspaces"], &result["account"]["workspaces"]] {
        if list.is_null() {
            continue;
        }
        let ambiguous = || Failure::IdentityUnclear(ownership::AMBIGUOUS);
        let values = list.as_array().ok_or_else(ambiguous)?;
        let ids = values
            .iter()
            .map(|item| {
                crate::usage::valid_id(item)
                    .or_else(|| crate::usage::valid_id(&item["id"]))
                    .or_else(|| crate::usage::valid_id(&item["workspaceId"]))
                    .ok_or_else(ambiguous)
            })
            .collect::<Result<Vec<_>, _>>()?;
        match &workspace {
            Some(id) if ids.contains(&id.as_str()) => (),
            None if ids.len() == 1 => workspace = Some(ids[0].to_owned()),
            _ => return Err(ambiguous()),
        }
    }
    Ok(workspace)
}

#[derive(Clone, Copy)]
enum Purpose {
    ManageProfile,
    CheckProfile,
    CheckLocal,
    DesktopStaging,
}

pub(crate) struct Connection {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    diagnostics: Option<Lines<BufReader<ChildStderr>>>,
    refresh_temporary: bool,
    next_id: u32,
}

impl Connection {
    async fn start(
        executable: &Path,
        home: &Path,
        purpose: Purpose,
        proxy: ProxyMode,
    ) -> RpcResult<Self> {
        let mut command = Command::new(executable);
        proxy.apply(&mut command).map_err(Failure::Request)?;
        command.args(["app-server", "--listen", "stdio://"]);
        // Only isolated Account Desk profiles require a keyring override.
        if matches!(purpose, Purpose::DesktopStaging) {
            command.args(["-c", "cli_auth_credentials_store=\"file\""]);
        } else if !matches!(purpose, Purpose::CheckLocal) {
            std::fs::create_dir_all(home).map_err(|_| Failure::Unsupported)?;
            command.args(["-c", "cli_auth_credentials_store=\"keyring\""]);
        }
        command
            .env("CODEX_HOME", home)
            .env_remove("OPENAI_API_KEY")
            .env_remove("CODEX_API_KEY")
            .env_remove("CODEX_ACCESS_TOKEN")
            .env_remove("OPENAI_BASE_URL")
            .env_remove("CODEX_HOME_OVERRIDE")
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(match purpose {
                Purpose::ManageProfile => Stdio::null(),
                _ => Stdio::piped(),
            })
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command.spawn().map_err(|_| Failure::Unsupported)?;
        let input = child.stdin.take().ok_or(Failure::Unsupported)?;
        let output = BufReader::new(child.stdout.take().ok_or(Failure::Unsupported)?).lines();
        let diagnostics = child
            .stderr
            .take()
            .map(|stream| BufReader::new(stream).lines());
        let mut server = Self {
            child,
            input,
            output,
            diagnostics,
            refresh_temporary: false,
            next_id: 1,
        };
        server.request("initialize", json!({
            "clientInfo": { "name": "account_desk", "title": "Account Desk", "version": env!("CARGO_PKG_VERSION") }
        })).await?;
        server.send(json!({ "method": "initialized" })).await?;
        Ok(server)
    }

    async fn send(&mut self, payload: Value) -> RpcResult<()> {
        let mut bytes = serde_json::to_vec(&payload).map_err(|_| Failure::Unsupported)?;
        bytes.push(b'\n');
        self.input
            .write_all(&bytes)
            .await
            .map_err(|_| Failure::Unsupported)
    }

    async fn next(&mut self) -> RpcResult<Value> {
        loop {
            // A refresh can fail during account/read before JSON-RPC returns anything.
            // Observe only this check's child, without saving or forwarding its logs.
            let line = tokio::select! {
                biased;
                _ = wait_for_auth_failure(&mut self.diagnostics, &mut self.refresh_temporary) => return Err(Failure::Auth),
                line = self.output.next_line() => line,
            }
            .map_err(|_| Failure::Network)?
            .ok_or(Failure::Unsupported)?;
            if let Ok(response) = serde_json::from_str(&line) {
                return Ok(response);
            }
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> RpcResult<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let mut call = json!({ "method": method, "id": id });
        if !params.is_null() {
            call["params"] = params;
        }
        // account/read can wait for workspace discovery. Give each RPC its own
        // deadline, so a slow identity check cannot consume the quota budget.
        let (seconds, timeout_message) = match method {
            "initialize" => (20, "Codex CLI 启动超时，请检查设置中的程序路径。"),
            "account/read" => (35, "读取 Codex 身份超时，请检查网络和系统代理。"),
            "account/rateLimits/read" => (25, "身份已确认，读取 Codex 额度超时，请稍后重试。"),
            _ => (25, "Codex 请求超时，请稍后重试。"),
        };
        timeout(Duration::from_secs(seconds), async {
            self.send(call).await?;
            loop {
                let response = match self.next().await {
                    Ok(response) => response,
                    Err(Failure::Unsupported) if method != "initialize" => {
                        return Err(Failure::Network);
                    }
                    Err(err) => return Err(err),
                };
                if response["id"].as_u64() != Some(id as u64) {
                    continue;
                }
                if let Some(error) = response.get("error") {
                    return Err(
                        match (map_error(error, method, self.refresh_temporary), method) {
                            (Failure::Network, "account/read") => Failure::Request(
                                "Codex 未能读取账号身份，请检查网络、系统代理和工作区状态。",
                            ),
                            (Failure::Network, "account/rateLimits/read") => {
                                Failure::Request("身份已确认，Codex 暂时无法读取额度，请稍后重试。")
                            }
                            (reason, _) => reason,
                        },
                    );
                }
                if method == "account/read"
                    && self.refresh_temporary
                    && response["result"]["account"].is_null()
                {
                    return Err(Failure::RefreshTemporary);
                }
                self.refresh_temporary = false;
                return response.get("result").cloned().ok_or(Failure::Unsupported);
            }
        })
        .await
        .map_err(|_| Failure::Request(timeout_message))?
    }

    async fn identity(&mut self) -> RpcResult<Identity> {
        let result = self
            .request("account/read", json!({"refreshToken": false}))
            .await?;
        let account = &result["account"];
        if result.get("account").is_some_and(Value::is_null) {
            return Err(Failure::SignedOut);
        }
        if account["type"].as_str() != Some("chatgpt") {
            return Err(Failure::Unsupported);
        }
        let email = account["email"]
            .as_str()
            .filter(|value| crate::model::validate_email(value))
            .ok_or(Failure::Unsupported)?;
        Ok(Identity {
            email: email.into(),
            user_id: identity_field(&result, "userId")?,
            workspace_id: workspace_field(&result)?,
            plan: quota::reported_plan(&account["planType"]),
        })
    }

    async fn login<F: Future<Output = ()>>(
        &mut self,
        attempt: &login::Attempt,
        signal: &mut tokio::sync::watch::Receiver<bool>,
        open_browser: impl FnOnce(&str) -> bool,
        autofill: Option<impl FnOnce(Zeroizing<String>) -> F>,
    ) -> Result<(), login::Error> {
        let result = tokio::select! {
            biased;
            _ = login::cancelled(signal) => return Err(login::Error::Cancelled),
            response = self.request("account/login/start", json!({
                "type": "chatgpt", "useHostedLoginSuccessPage": true, "appBrand": "codex"
            })) => response.map_err(|error| error.message())?,
        };
        let login_id = result["loginId"].as_str().ok_or("Codex 未返回登录编号。")?;
        let raw = result["authUrl"].as_str().ok_or("Codex 未返回授权链接。")?;
        let uri = url::Url::parse(raw).map_err(|_| "授权链接格式无效。")?;
        if uri.scheme() != "https"
            || !uri.username().is_empty()
            || uri.password().is_some()
            || uri.port().is_some()
            || !matches!(
                uri.host_str(),
                Some("auth.openai.com" | "auth0.openai.com" | "chatgpt.com")
            )
        {
            return Err("授权链接的来源无法确认。".into());
        }
        if !attempt.open(uri.as_str(), || {
            if autofill.is_some() {
                login::Stage::Automating
            } else if open_browser(uri.as_str()) {
                login::Stage::Waiting
            } else {
                login::Stage::Manual
            }
        }) {
            self.cancel_login(login_id).await;
            return Err(login::Error::Cancelled);
        }

        let fill_browser = async {
            if let Some(autofill) = autofill {
                autofill(Zeroizing::new(uri.to_string())).await;
                attempt.manual();
            }
            // Only the app-server callback can establish that authorization succeeded.
            std::future::pending::<std::convert::Infallible>().await
        };
        let result = tokio::select! {
            biased;
            _ = login::cancelled(signal) => Err(login::Error::Cancelled),
            response = timeout(Duration::from_secs(180), self.wait_for_login(login_id)) => {
                response.unwrap_or_else(|_| Err("授权已超时，请重新连接。".into()))
            }
            never = fill_browser => match never {},
        };
        attempt.finishing();
        if result.is_err() {
            self.cancel_login(login_id).await;
        }
        result
    }

    async fn wait_for_login(&mut self, login_id: &str) -> Result<(), login::Error> {
        loop {
            let notice = self.next().await.map_err(|error| error.message())?;
            if notice["method"] == "account/login/completed"
                && notice["params"]["loginId"] == login_id
            {
                return if notice["params"]["success"] == true {
                    Ok(())
                } else {
                    Err("浏览器授权未完成。".into())
                };
            }
        }
    }

    async fn cancel_login(&mut self, login_id: &str) {
        let _ = timeout(
            Duration::from_secs(2),
            self.request("account/login/cancel", json!({ "loginId": login_id })),
        )
        .await;
    }
}

fn revoked(message: &str) -> bool {
    [
        "token_revoked",
        "refresh_token_reused",
        "refresh_token_expired",
        "refresh_token_invalidated",
        "refresh token was revoked",
        "refresh token has been revoked",
        "refresh token has already been used",
        "refresh token has expired",
        "invalidated oauth token",
        "invalid_grant",
    ]
    .iter()
    .any(|word| message.contains(word))
}

fn http_401(message: &str) -> bool {
    // An elapsed time, port, or request ID can also be 401.
    let mut previous = "";
    for word in message
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '/' && c != '.')
        .filter(|word| !word.is_empty())
    {
        if word == "401"
            && (matches!(
                previous,
                "http" | "status" | "statuscode" | "httpstatuscode"
            ) || previous.starts_with("http/"))
        {
            return true;
        }
        previous = word;
    }
    false
}

fn refresh_denied(line: &str) -> bool {
    (line.contains("failed to refresh token") || line.contains("token refresh failed"))
        && (http_401(line) || line.contains("401 unauthorized"))
        && !line.contains("503")
        && !line.contains("temporarily_unavailable")
}

async fn wait_for_auth_failure(
    diagnostics: &mut Option<Lines<BufReader<ChildStderr>>>,
    temporary: &mut bool,
) {
    if let Some(lines) = diagnostics {
        while let Ok(Some(mut line)) = lines.next_line().await {
            line.make_ascii_lowercase();
            if revoked(&line) || refresh_denied(&line) {
                return;
            }
            // Do not abort the CLI's own recovery. Keep only this classification.
            if line.contains("failed to refresh token") || line.contains("token refresh failed") {
                *temporary = true;
            }
        }
        *diagnostics = None;
    }
    std::future::pending().await
}

#[derive(Default)]
struct Signals {
    permanent: bool,
    unauthorized: bool,
    temporary: bool,
    routing: bool,
}

fn signals(value: &Value, found: &mut Signals) {
    if let Some(fields) = value.as_object() {
        for (key, val) in fields {
            if matches!(
                key.as_str(),
                "code"
                    | "message"
                    | "data"
                    | "error"
                    | "status"
                    | "statusCode"
                    | "httpStatusCode"
                    | "error_description"
                    | "cause"
            ) {
                signals(val, found);
            }
        }
        return;
    }
    let Some(text) = value.as_str() else {
        found.unauthorized |= value.as_u64() == Some(401);
        found.temporary |= matches!(value.as_u64(), Some(429 | 500..=599));
        return;
    };
    let message = text.to_ascii_lowercase();
    found.permanent |= revoked(&message) || refresh_denied(&message);
    found.temporary |= message.contains("temporarily_unavailable")
        || message.contains("service unavailable")
        || message.contains("status=503")
        || message == "503";
    found.routing |= message.contains("workspace routing") || message.contains("routing discovery");
    found.unauthorized |= message.trim() == "401"
        || http_401(&message)
        || [
            "unauthorized",
            "reauthentication",
            "re-authenticate",
            "sign in again",
            "not authenticated",
            "not logged in",
            "invalid_grant",
            "requires chatgpt authentication",
        ]
        .iter()
        .any(|word| message.contains(word));
}

fn map_error(error: &Value, method: &str, refresh_temporary: bool) -> Failure {
    if error["code"].as_i64() == Some(-32601) {
        return Failure::Unsupported;
    }
    let mut found = Signals::default();
    signals(error, &mut found);
    if found.permanent {
        return Failure::Auth;
    }
    if refresh_temporary || (found.temporary && found.unauthorized) {
        return Failure::RefreshTemporary;
    }
    if error["message"] == "account changed during workspace routing discovery" {
        return Failure::IdentityChanged;
    }
    if found.unauthorized && method == "account/rateLimits/read" {
        return Failure::QuotaDenied;
    }
    if !found.unauthorized
        && method == "account/read"
        && error["message"] == "workspace routing discovery timed out"
    {
        return Failure::WorkspaceTimeout;
    }
    if found.routing || (found.unauthorized && method == "account/read") {
        return Failure::WorkspaceUnavailable;
    }
    Failure::Network
}

pub fn executable_from_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let executable = if cfg!(windows) { "codex.exe" } else { "codex" };
    std::env::split_paths(&path)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(executable))
        .find(|file| file.is_file())
}

pub fn local_home() -> Option<PathBuf> {
    let path = match std::env::var_os("CODEX_HOME").filter(|value| !value.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => PathBuf::from(std::env::var_os("USERPROFILE")?).join(".codex"),
    };
    path.is_absolute().then_some(path)
}

pub async fn local_session(
    executable: &Path,
    proxy: ProxyMode,
) -> RpcResult<Option<(Connection, Identity)>> {
    let home = local_home().ok_or(Failure::Unsupported)?;
    if !home.try_exists().map_err(|_| Failure::Unsupported)? {
        return Ok(None);
    }
    let mut server = Connection::start(executable, &home, Purpose::CheckLocal, proxy).await?;
    match server.identity().await {
        Ok(identity) => Ok(Some((server, identity))),
        Err(Failure::SignedOut) => Ok(None),
        Err(error) => Err(error),
    }
}

pub async fn desktop_quota(mut server: Connection, expected: &Identity) -> RpcResult<Observation> {
    let mut observation = initial_observation(expected);
    refresh_quota(&mut server, &mut observation, expected.plan.clone()).await?;
    confirm_identity(&mut server, expected).await?;
    observation.checked_at = observation.online_verified_at.unwrap_or_else(now);
    Ok(observation)
}

// A login can change while quota is in flight. Verify it again before
// storing a local badge, replacing an authorization or attributing a new quota.
async fn confirm_identity(server: &mut Connection, expected: &Identity) -> RpcResult<()> {
    let current = server.identity().await.map_err(|error| match error {
        Failure::SignedOut => Failure::IdentityChanged,
        other => other,
    })?;
    if !expected.email.eq_ignore_ascii_case(&current.email)
        || expected.user_id != current.user_id
        || expected.workspace_id != current.workspace_id
    {
        return Err(Failure::IdentityChanged);
    }
    Ok(())
}

pub async fn discover_executable() -> Option<PathBuf> {
    if let Some(path) = executable_from_path() {
        return Some(path);
    }
    let windows = std::env::var_os("SystemRoot")?;
    let powershell = PathBuf::from(windows).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut command = Command::new(powershell);
    command.args(["-NoProfile", "-NonInteractive", "-Command",
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8; Get-AppxPackage -Name OpenAI.Codex | Sort-Object Version -Descending | Select-Object -ExpandProperty InstallLocation -First 1"])
        .stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let output = timeout(Duration::from_secs(8), command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let location = String::from_utf8(output.stdout).ok()?;
    let path = PathBuf::from(location.trim()).join("app/resources/codex.exe");
    (path.is_absolute() && path.is_file()).then_some(path)
}

#[derive(Clone, Copy, PartialEq)]
pub enum DesktopStage {
    Login,
    TeamLogin,
    Renew,
}

// Only the official app-server handles login and renewal in a temporary home.
pub async fn stage_desktop<F: Future<Output = ()>>(
    executable: &Path,
    proxy: ProxyMode,
    home: &Path,
    attempt: &login::Attempt,
    stage: DesktopStage,
    open: impl FnOnce(&str) -> bool,
    fill: Option<impl FnOnce(Zeroizing<String>) -> F>,
) -> Result<(), login::Error> {
    let mut signal = attempt.subscribe();
    let mut server = Connection::start(executable, home, Purpose::DesktopStaging, proxy)
        .await
        .map_err(|e| e.message())?;
    if stage != DesktopStage::Renew {
        server.login(attempt, &mut signal, open, fill).await?;
    }
    // Refresh the official account state while the temporary server is still
    // alive. A browser callback alone can carry the previous team selection.
    if stage != DesktopStage::Login {
        let result = tokio::select! {
            biased;
            _ = login::cancelled(&mut signal) => return Err(login::Error::Cancelled),
            result = server.request("account/read", json!({"refreshToken":true})) =>
                result.map_err(|e| e.message())?,
        };
        if result["account"].is_null() {
            return Err(Failure::SignedOut.message().into());
        }
    }
    drop(server.input);
    if timeout(Duration::from_secs(3), server.child.wait())
        .await
        .is_err()
    {
        let _ = server.child.kill().await;
    }
    Ok(())
}

pub async fn authorize<F: Future<Output = ()>>(
    executable: &Path,
    proxy: ProxyMode,
    home: &Path,
    expected_email: &str,
    attempt: &login::Attempt,
    open_browser: impl FnOnce(&str) -> bool,
    autofill: Option<impl FnOnce(Zeroizing<String>) -> F>,
) -> Result<Observation, login::Error> {
    let mut signal = attempt.subscribe();
    let mut server = tokio::select! {
        biased;
        _ = login::cancelled(&mut signal) => return Err(login::Error::Cancelled),
        result = Connection::start(executable, home, Purpose::ManageProfile, proxy) => result.map_err(|error| error.message())?,
    };
    server
        .login(attempt, &mut signal, open_browser, autofill)
        .await?;
    tokio::select! {
        biased;
        _ = login::cancelled(&mut signal) => Err(login::Error::Cancelled),
        result = observe_authorized(&mut server, expected_email) => result,
    }
}

async fn observe_authorized(
    server: &mut Connection,
    expected_email: &str,
) -> Result<Observation, login::Error> {
    let identity = server.identity().await.map_err(|error| error.message())?;
    if !identity.email.eq_ignore_ascii_case(expected_email) {
        return Err(format!(
            "浏览器授权邮箱为 {}，与台账的 {} 不一致。请切换到正确的账号。",
            identity.email, expected_email
        )
        .into());
    }
    let mut observation = initial_observation(&identity);
    match refresh_quota(server, &mut observation, identity.plan.clone()).await {
        Ok(()) => confirm_identity(server, &identity)
            .await
            .map_err(|error| error.message())?,
        Err(
            error @ (Failure::Auth
            | Failure::SignedOut
            | Failure::IdentityChanged
            | Failure::IdentityUnclear(_)),
        ) => return Err(error.message().into()),
        Err(error) => record_failure(&mut observation, error),
    }
    Ok(observation)
}

pub(crate) fn initial_observation(identity: &Identity) -> Observation {
    Observation {
        subscription_until: None,
        subscription_check: None,
        state: ConnectionState::Connected,
        checked_at: now(),
        last_success_at: None,
        online_verified_at: None,
        email: Some(identity.email.clone()),
        user_id: identity.user_id.clone(),
        workspace_id: identity.workspace_id.clone(),
        identity_unverified: identity.user_id.is_none(),
        plan: identity.plan.clone(),
        detail: None,
        quota: None,
    }
}

async fn refresh_quota(
    server: &mut Connection,
    outcome: &mut Observation,
    plan: Option<String>,
) -> RpcResult<()> {
    let mut response = server
        .request("account/rateLimits/read", Value::Null)
        .await?;
    if quota::contradictory_empty_usage(&response) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        response = server
            .request("account/rateLimits/read", Value::Null)
            .await?;
        if quota::contradictory_empty_usage(&response) {
            return Err(Failure::Request(
                "Codex 同一额度周期的两份读数不一致，本次未覆盖上次记录。",
            ));
        }
    }
    let report = quota::read(&response).ok_or(Failure::Unsupported)?;
    let verified = now();
    outcome.checked_at = verified;
    outcome.state = ConnectionState::Connected;
    outcome.identity_unverified = outcome.user_id.is_none();
    outcome.detail = outcome
        .user_id
        .is_none()
        .then(|| ownership::NO_ID.to_owned());
    outcome.last_success_at = Some(verified);
    outcome.online_verified_at = Some(verified);
    outcome.plan = report.plan.or(plan);
    outcome.quota = Some(report.quota);
    Ok(())
}

fn record_failure(outcome: &mut Observation, error: Failure) {
    outcome.state = match error {
        Failure::Auth | Failure::SignedOut => ConnectionState::Reauth,
        Failure::IdentityUnclear(_) | Failure::IdentityChanged => ConnectionState::IdentityMismatch,
        _ => ConnectionState::Unreachable,
    };
    outcome.detail = Some(error.message().into());
}

pub fn refresh_allowed(
    previous: &Observation,
    automatic: bool,
    time: u64,
    interval_minutes: u16,
) -> bool {
    // A bulk refresh must not revive a rejected profile. Reconnecting creates a new one.
    if matches!(previous.state, ConnectionState::Reauth) {
        return false;
    }
    if !automatic {
        return true;
    }
    if interval_minutes == 0 || matches!(previous.state, ConnectionState::IdentityMismatch) {
        return false;
    }
    let minutes = if matches!(previous.state, ConnectionState::Unreachable) {
        interval_minutes.max(15)
    } else {
        interval_minutes
    };
    time.saturating_sub(previous.checked_at) >= u64::from(minutes) * 60
}

pub async fn check(
    executable: &Path,
    proxy: ProxyMode,
    home: &Path,
    linked_email: &str,
    previous: &Observation,
    published_identity: Option<&str>,
) -> Observation {
    let mut outcome = previous.clone();
    let result: RpcResult<()> = async {
        let mut server = Connection::start(executable, home, Purpose::CheckProfile, proxy).await?;
        // Only the isolated profile may retry an explicit routing timeout.
        // Never restart the CLI or repeat a rejected authorization.
        let identity = match server.identity().await {
            Err(Failure::WorkspaceTimeout) => {
                tokio::time::sleep(Duration::from_secs(2)).await;
                server.identity().await?
            }
            other => other?,
        };
        let matches = identity.email.eq_ignore_ascii_case(linked_email)
            && published_identity.is_none_or(|email| email.eq_ignore_ascii_case(&identity.email));
        if !matches {
            return Err(Failure::IdentityUnclear(
                "当前授权邮箱与台账或绑定邮箱不同，请确认后重新连接。",
            ));
        }
        ownership::compare(
            previous.user_id.as_deref(),
            previous.workspace_id.as_deref(),
            identity.user_id.as_deref(),
            identity.workspace_id.as_deref(),
        )
        .map_err(Failure::IdentityUnclear)?;
        // A legacy row may lack its display email. It already matched the
        // ledger and link above, independently of permission to read quota.
        if previous.user_id.is_none() && previous.email.is_none() {
            outcome.email = Some(identity.email.clone());
        }
        // Stage the complete observation. Even the successful quota and its
        // timestamp must be discarded if the second read sees another user.
        let mut candidate = initial_observation(&identity);
        refresh_quota(&mut server, &mut candidate, identity.plan.clone()).await?;
        if identity.user_id.is_some() {
            confirm_identity(&mut server, &identity).await?;
        }
        outcome = candidate;
        Ok(())
    }
    .await;
    if let Err(error) = result {
        outcome.checked_at = now();
        record_failure(&mut outcome, error);
        if matches!(previous.state, ConnectionState::IdentityMismatch)
            && matches!(outcome.state, ConnectionState::Unreachable)
        {
            // A failed manual review must not silently resume background checks.
            outcome.state = ConnectionState::IdentityMismatch;
            outcome.detail = Some("身份仍待核对，本次复核未成功。已保留旧归属和暂停状态。".into());
        }
    }
    outcome
}

pub async fn logout(executable: &Path, home: &Path, proxy: ProxyMode) -> Result<(), String> {
    let mut server = Connection::start(executable, home, Purpose::ManageProfile, proxy)
        .await
        .map_err(|err| err.message())?;
    let result = server.request("account/logout", Value::Null).await;
    // Windows can hold the profile directory open until the server has exited.
    let _ = server.child.kill().await;
    result.map(|_| ()).map_err(|err| err.message().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_or_mismatched_identity_requires_review() {
        assert!(identity_field(&json!({"account":{"userId":"a"},"userId":"b"}), "userId").is_err());
        assert!(workspace_field(&json!({"workspaces":["one","two"]})).is_err());
        assert!(workspace_field(&json!({"workspaces":["one"],"workspaceId":"other"})).is_err());
        assert_eq!(
            workspace_field(&json!({"workspaces":["one","two"],"workspaceId":"two"}))
                .ok()
                .flatten()
                .as_deref(),
            Some("two")
        );
        assert_eq!(
            workspace_field(&json!({"workspaceRouting":{"chatgptAccountId":"acct-one"}}))
                .ok()
                .flatten()
                .as_deref(),
            Some("acct-one")
        );
        for (user, scope) in [
            (None, Some("one")),
            (Some("b"), Some("one")),
            (Some("a"), None),
            (Some("a"), Some("two")),
        ] {
            assert!(ownership::compare(Some("a"), Some("one"), user, scope).is_err());
        }
        assert!(ownership::compare(Some("a"), Some("one"), Some("a"), Some("one")).is_ok());
    }

    #[test]
    fn distinguishes_auth_rejections_from_transient_failures() {
        for error in [
            json!({"message": "Encountered invalidated oauth token for user, failing request"}),
            json!({"message": "token_revoked"}),
            json!({"data": {"error": {"code": "refresh_token_revoked"}}}),
            json!({"message": "Failed to refresh token status=401 Unauthorized"}),
            json!({"data":{"error":"invalid_grant"}}),
        ] {
            assert!(matches!(
                map_error(&error, "account/read", false),
                Failure::Auth
            ));
        }
        for error in [
            json!({"code":401}),
            json!({"data": {"httpStatusCode": 401}}),
            json!({"message": "HTTP/1.1 401"}),
            json!({"message": "response status: 401"}),
            json!({"data":{"statusCode":"401"}}),
        ] {
            assert!(matches!(
                map_error(&error, "account/read", false),
                Failure::WorkspaceUnavailable
            ));
            assert!(matches!(
                map_error(&error, "account/rateLimits/read", false),
                Failure::QuotaDenied
            ));
            assert!(matches!(
                map_error(&error, "account/read", true),
                Failure::RefreshTemporary
            ));
        }
        let mixed = json!({"message":"workspace routing discovery unauthorized (401)", "cause":{"status":503}});
        assert!(matches!(
            map_error(&mixed, "account/read", false),
            Failure::RefreshTemporary
        ));
        assert!(matches!(
            map_error(
                &json!({"message":"workspace routing discovery missing backend origin"}),
                "account/read",
                false
            ),
            Failure::WorkspaceUnavailable
        ));
        for error in [
            json!({"message": "request 4010 timed out"}),
            json!({"message": "workspace timed out after 401 ms"}),
            json!({"message": "failed to refresh token after 401 ms"}),
            json!({"message": "request 401 timed out"}),
            json!({"message": "token refresh failed: 503 Service Unavailable"}),
            json!({"message": "Your workspace is out of credits."}),
            json!({"data": {"requestId": 401}}),
        ] {
            assert!(matches!(
                map_error(&error, "account/read", false),
                Failure::Network
            ));
        }
    }

    #[tokio::test]
    async fn stops_when_refresh_fails_before_the_identity_response() {
        let node = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("node.exe"))
            .find(|file| file.is_file())
            .unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("app-server"), r#"
            require('node:readline').createInterface({input:process.stdin}).on('line', line => {
                const {id, method} = JSON.parse(line);
                if (method === 'initialize') console.log(JSON.stringify({id, result:{}}));
                if (method === 'account/read') {
                    console.error('ERROR codex_login::auth::manager: Failed to refresh token status=401 Unauthorized');
                    // No RPC response. A timeout would previously become Unreachable.
                }
            });
        "#).unwrap();
        let mut prior: Observation = serde_json::from_value(json!({
            "state":"unreachable", "checkedAt":100, "onlineVerifiedAt":50
        }))
        .unwrap();
        for minutes in [5, 10] {
            assert!(!refresh_allowed(&prior, true, 999, minutes));
            assert!(refresh_allowed(&prior, true, 1000, minutes));
        }
        assert!(!refresh_allowed(&prior, true, u64::MAX, 0));
        assert!(refresh_allowed(&prior, false, 101, 0));
        let rejected = timeout(
            Duration::from_secs(5),
            check(
                &node,
                ProxyMode::Process,
                home.path(),
                "test@example.com",
                &prior,
                None,
            ),
        )
        .await
        .unwrap();
        assert!(matches!(rejected.state, ConnectionState::Reauth));
        assert_eq!(rejected.online_verified_at, Some(50));
        assert_eq!(rejected.detail.as_deref(), Some(Failure::Auth.message()));
        for automatic in [true, false] {
            assert!(!refresh_allowed(&rejected, automatic, u64::MAX, 0));
        }
        prior.state = ConnectionState::Connected;
        assert!(!refresh_allowed(&prior, true, u64::MAX, 0));
        assert!(refresh_allowed(&prior, false, 101, 0));
        for minutes in [5, 10] {
            let due = prior.checked_at + u64::from(minutes) * 60;
            assert!(!refresh_allowed(&prior, true, due - 1, minutes));
            assert!(refresh_allowed(&prior, true, due, minutes));
            assert!(!refresh_allowed(&rejected, true, u64::MAX, minutes));
        }
    }

    #[tokio::test]
    async fn retries_workspace_timeout_once_and_never_retries_auth() {
        let node = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("node.exe"))
            .find(|file| file.is_file())
            .unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("app-server"), r#"
            const fs = require('node:fs');
            const mode = fs.readFileSync('mode','utf8');
            let reads = 0;
            require('node:readline').createInterface({input:process.stdin}).on('line', line => {
                const {id,method,params}=JSON.parse(line);
                if (!id) return;
                if (method==='account/read') {
                    if (params.refreshToken !== false) process.exit(1);
                    fs.appendFileSync('reads','x');
                    if (++reads===1 || mode!=='recover') {
                        const error = {code:-32603, message:'workspace routing discovery timed out'};
                        if (mode==='auth') error.data={status:401};
                        console.log(JSON.stringify({id,error})); return;
                    }
                }
                const result = method==='account/read' ? {account:{type:'chatgpt',email:'test@example.com'}} :
                    {rateLimits:{planType:'plus',primary:{usedPercent:21}}};
                console.log(JSON.stringify({id,result}));
            });
        "#).unwrap();
        let prior: Observation = serde_json::from_value(json!({
            "state":"unreachable","checkedAt":1,"onlineVerifiedAt":1
        }))
        .unwrap();
        for mode in ["recover", "offline", "auth"] {
            std::fs::write(home.path().join("mode"), mode).unwrap();
            std::fs::write(home.path().join("reads"), "").unwrap();
            let result = check(
                &node,
                ProxyMode::Process,
                home.path(),
                "test@example.com",
                &prior,
                None,
            )
            .await;
            let count = std::fs::read(home.path().join("reads")).unwrap().len();
            match mode {
                "recover" => {
                    assert!(count == 2 && matches!(result.state, ConnectionState::Connected))
                }
                "offline" => {
                    assert!(count == 2 && matches!(result.state, ConnectionState::Unreachable));
                    assert_eq!(
                        result.detail.as_deref(),
                        Some(Failure::WorkspaceTimeout.message())
                    );
                    assert_eq!(result.online_verified_at, Some(1));
                }
                _ => assert!(count == 1 && matches!(result.state, ConnectionState::Unreachable)),
            }
        }
    }

    #[tokio::test]
    async fn managed_change_during_quota_does_not_commit_partial_success() {
        let node = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("node.exe"))
            .find(|file| file.is_file())
            .unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("package.json"), r#"{"type":"commonjs"}"#).unwrap();
        std::fs::write(home.path().join("app-server"), r#"
            let after=false;
            require('node:readline').createInterface({input:process.stdin}).on('line',line=>{
                const {id,method,params}=JSON.parse(line);
                if(!id) return;
                let result={};
                if(method==='account/read') {
                    if(params.refreshToken!==false) process.exit(1);
                    result={account:{type:'chatgpt',email:'one@example.com'},userId:'one',workspaceId:after?'other':'original'};
                }
                if(method==='account/rateLimits/read') {
                    after=true;
                    result={rateLimits:{planType:'pro',primary:{usedPercent:99}}};
                }
                console.log(JSON.stringify({id,result}));
            });
        "#).unwrap();
        let prior: Observation = serde_json::from_value(json!({
            "state":"connected","checkedAt":10,"onlineVerifiedAt":10,"lastSuccessAt":10,
            "userId":"one","workspaceId":"original","plan":"plus","email":"one@example.com"
        }))
        .unwrap();
        let changed = check(
            &node,
            ProxyMode::Process,
            home.path(),
            "one@example.com",
            &prior,
            None,
        )
        .await;
        assert!(matches!(changed.state, ConnectionState::IdentityMismatch));
        assert_eq!(changed.workspace_id, prior.workspace_id);
        assert_eq!(changed.online_verified_at, prior.online_verified_at);
        assert_eq!(changed.last_success_at, prior.last_success_at);
        assert_eq!(changed.plan, prior.plan);
        assert!(changed.quota.is_none());
        assert!(!refresh_allowed(&changed, true, u64::MAX, 5));
        assert!(refresh_allowed(&changed, false, u64::MAX, 5));
    }

    #[tokio::test]
    async fn slow_identity_still_gets_a_separate_quota_deadline() {
        let node = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("node.exe"))
            .find(|file| file.is_file())
            .unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("app-server"),
            r#"
            require('node:readline').createInterface({input:process.stdin}).on('line', line => {
                const {id,method}=JSON.parse(line);
                if (!id) return;
                const identity = method === 'account/read';
                const result = identity ? {account:{type:'chatgpt',email:'slow@example.com'}} :
                    {rateLimits:{planType:'plus',primary:{usedPercent:21}}};
                setTimeout(()=>console.log(JSON.stringify({id,result})), identity ? 16000 : 0);
            });
        "#,
        )
        .unwrap();
        let prior: Observation = serde_json::from_value(json!({
            "state":"unreachable","checkedAt":1
        }))
        .unwrap();
        let result = check(
            &node,
            ProxyMode::Process,
            home.path(),
            "slow@example.com",
            &prior,
            None,
        )
        .await;
        assert!(matches!(result.state, ConnectionState::Connected));
        assert!(result.online_verified_at.is_some() && result.quota.is_some());
    }

    #[tokio::test]
    async fn cancels_the_server_login_by_id_after_browser_handoff() {
        let node = std::env::split_paths(&std::env::var_os("PATH").expect("PATH"))
            .map(|dir| dir.join("node.exe"))
            .find(|file| file.is_file())
            .expect("Node.js");
        let directory = tempfile::tempdir().unwrap();
        let app = r#"
            const fs = require('node:fs');
            require('node:readline').createInterface({input: process.stdin}).on('line', line => {
                const {id, method, params} = JSON.parse(line);
                if (!id) return;
                let result = {};
                if (method === 'account/login/start') {
                    result = {loginId:'test-login-id',authUrl:'https://auth.openai.com/fixture?state=synthetic'};
                } else if (method === 'account/login/cancel') {
                    fs.writeFileSync('cancelled.txt', params.loginId);
                    result = {status:'canceled'};
                }
                console.log(JSON.stringify({id,result}));
            });
        "#;
        std::fs::write(directory.path().join("app-server"), app).unwrap();
        std::fs::write(
            directory.path().join("package.json"),
            r#"{"type":"commonjs"}"#,
        )
        .unwrap();
        let mut server = Connection::start(
            &node,
            directory.path(),
            Purpose::ManageProfile,
            ProxyMode::Process,
        )
        .await
        .unwrap_or_else(|error| panic!("{}", error.message()));
        let attempt = login::Attempt::new();
        let mut signal = attempt.subscribe();
        let (result, _) = tokio::join!(
            server.login(
                &attempt,
                &mut signal,
                |_| panic!("automatic login must not use the manual browser opener"),
                Some(|url: Zeroizing<String>| async move {
                    assert_eq!(
                        url.as_str(),
                        "https://auth.openai.com/fixture?state=synthetic"
                    );
                }),
            ),
            async {
                timeout(Duration::from_secs(5), async {
                    while attempt.stage() != login::Stage::Manual {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                assert!(attempt.url().is_some());
                assert!(attempt.cancel());
            }
        );
        assert!(matches!(result, Err(login::Error::Cancelled)));
        assert!(attempt.url().is_none());
        assert_eq!(
            std::fs::read_to_string(directory.path().join("cancelled.txt")).unwrap(),
            "test-login-id"
        );
    }

    #[tokio::test]
    async fn checks_accounts_independently_and_retains_last_success_on_error() {
        let node = std::env::split_paths(&std::env::var_os("PATH").expect("PATH"))
            .map(|dir| dir.join("node.exe"))
            .find(|file| file.is_file())
            .expect("Node.js");
        let directory = tempfile::tempdir().unwrap();
        let mock = r#"
            const name = require('node:path').basename(process.env.CODEX_HOME);
            require('node:readline').createInterface({input: process.stdin}).on('line', line => {
                const {id, method} = JSON.parse(line);
                if (!id) return;
                const email = name + '@example.com';
                let result;
                switch (method) {
                    case 'initialize': result = {}; break;
                    case 'account/read':
                        result = {account: {type: 'chatgpt', email, planType: 'plus'}};
                        break;
                    case 'account/rateLimits/read':
                        if (name === 'second') {
                            console.log(JSON.stringify({id, error: {code: -32000, message: '401 Unauthorized'}}));
                            return;
                        }
                        result = {rateLimitsByLimitId: {codex: {planType: 'pro', primary: {usedPercent: 20}}},
                                  rateLimitResetCredits: {availableCount: 2}};
                        break;
                }
                console.log(JSON.stringify({id, result}));
            });
        "#;
        for name in ["first", "second"] {
            let home = directory.path().join(name);
            std::fs::create_dir_all(&home).unwrap();
            std::fs::write(home.join("package.json"), r#"{"type":"commonjs"}"#).unwrap();
            std::fs::write(home.join("app-server"), mock).unwrap();
        }
        let prior = Observation {
            subscription_until: None,
            subscription_check: None,
            user_id: None,
            workspace_id: None,
            identity_unverified: false,
            state: ConnectionState::Connected,
            checked_at: 500,
            last_success_at: Some(500),
            online_verified_at: Some(480),
            email: None,
            plan: Some("go".into()),
            detail: None,
            quota: Some(quota::Quota {
                windows: vec![],
                reset_cards: Some(7),
                cards_checked_at: None,
                next_card_expiry: None,
                card_expiries: Vec::new(),
                status: quota::QuotaStatus::Unknown,
            }),
        };
        let first = check(
            &node,
            ProxyMode::Process,
            &directory.path().join("first"),
            "first@example.com",
            &prior,
            None,
        )
        .await;
        assert!(matches!(first.state, ConnectionState::Connected));
        assert!(first.identity_unverified);
        assert_eq!(first.email.as_deref(), Some("first@example.com"));
        assert_eq!(first.plan.as_deref(), Some("pro"));
        assert_eq!(first.online_verified_at, first.last_success_at);
        assert_eq!(first.quota.unwrap().reset_cards, Some(2));
        let second = check(
            &node,
            ProxyMode::Process,
            &directory.path().join("second"),
            "second@example.com",
            &prior,
            None,
        )
        .await;
        assert!(matches!(second.state, ConnectionState::Unreachable));
        assert_eq!(
            second.detail.as_deref(),
            Some(Failure::QuotaDenied.message())
        );
        assert!(refresh_allowed(&second, false, second.checked_at, 5));
        assert!(!refresh_allowed(&second, true, second.checked_at + 899, 5));
        assert!(refresh_allowed(&second, true, second.checked_at + 900, 5));
        assert_eq!(second.email.as_deref(), Some("second@example.com"));
        assert_eq!(second.plan.as_deref(), Some("go"));
        assert_eq!(second.last_success_at, Some(500));
        assert_eq!(second.online_verified_at, Some(480));
        assert_eq!(second.quota.unwrap().reset_cards, Some(7));
        let mismatch = check(
            &node,
            ProxyMode::Process,
            &directory.path().join("first"),
            "first@example.com",
            &prior,
            Some("changed@example.com"),
        )
        .await;
        assert!(matches!(mismatch.state, ConnectionState::IdentityMismatch));
        assert_eq!(mismatch.quota.unwrap().reset_cards, Some(7));
    }
}
