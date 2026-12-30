//! Resolve the complete proxy environment for each Codex child. An updater
//! may have inherited an old environment. Never alter the parent or mix a
//! different user's bypass list into an explicit process override.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{ffi::OsString, io::ErrorKind};
use tokio::process::Command;
use winreg::{enums::HKEY_CURRENT_USER, RegKey};

const KEYS: [&str; 4] = ["HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "HTTP_PROXY"];
type Group = [Option<OsString>; 4];

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Auto,
    Process,
    User,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Source {
    Process,
    User,
    System,
    Off,
}

fn user_group() -> Option<Group> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Environment")
        .ok()?;
    let mut result = Group::default();
    for (slot, name) in result.iter_mut().zip(KEYS) {
        match key.get_value::<OsString, _>(name) {
            Ok(value) => *slot = Some(value),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(_) => return None, // refuse to assemble a partial group
        }
    }
    Some(result)
}

fn proxy_url(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if value.contains("://") {
        Some(value.to_owned())
    } else {
        Some(format!("http://{value}"))
    }
}

fn parse_system_proxy(server: &str, overrides: &str) -> Option<Group> {
    let mut http = None;
    let mut https = None;
    let mut fallback = None;
    for part in server.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((kind, address)) = part.split_once('=') {
            let url = proxy_url(address)?;
            match kind.trim().to_ascii_lowercase().as_str() {
                "http" => http = Some(url),
                "https" => https = Some(url),
                _ => {}
            }
        } else {
            fallback = proxy_url(part);
        }
    }
    let http_url = http
        .or_else(|| https.clone())
        .or_else(|| fallback.clone())?;
    let https_url = https
        .or_else(|| Some(http_url.clone()))
        .or_else(|| fallback)?;
    let mut group = Group::default();
    group[0] = Some(OsString::from(&https_url));
    group[1] = Some(OsString::from(&https_url));
    group[3] = Some(OsString::from(&http_url));
    let bypass = overrides
        .split(';')
        .map(str::trim)
        .filter(|item| !item.is_empty() && *item != "<local>")
        .collect::<Vec<_>>();
    if !bypass.is_empty() {
        group[2] = Some(OsString::from(bypass.join(",")));
    }
    Some(group)
}

fn system_group() -> Option<Group> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        .ok()?;
    let enabled: u32 = key.get_value("ProxyEnable").ok()?;
    if enabled == 0 {
        return None;
    }
    let server: String = key.get_value("ProxyServer").ok()?;
    let overrides: String = key.get_value("ProxyOverride").unwrap_or_default();
    parse_system_proxy(&server, &overrides)
}

// NO_PROXY lists exceptions. It does not specify a proxy endpoint.
fn has_override(group: &Group) -> bool {
    [0, 1, 3].iter().any(|&index| group[index].is_some())
}

fn proxy_address(group: &Group) -> Option<&OsString> {
    group[0]
        .as_ref()
        .or(group[1].as_ref())
        .or(group[3].as_ref())
        .filter(|v| !v.is_empty())
}

fn source(mode: Mode, process: &Group, user: Option<&Group>, system: Option<&Group>) -> Source {
    match mode {
        // An explicit (even empty) endpoint still takes precedence.
        Mode::Auto if !has_override(process) => {
            if user.is_some_and(has_override) {
                Source::User
            } else if system.is_some() {
                Source::System
            } else {
                Source::Process
            }
        }
        Mode::Auto | Mode::Process => Source::Process,
        Mode::User => Source::User,
        Mode::Off => Source::Off,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn configure(
    command: &mut Command,
    mode: Mode,
    process: &Group,
    user: Option<&Group>,
    system: Option<&Group>,
) -> Result<(), &'static str> {
    let selected = source(mode, process, user, system);
    if selected == Source::Process {
        return Ok(());
    }
    for name in KEYS {
        command.env_remove(name);
    }
    let group = match selected {
        Source::User => user.ok_or("无法读取 Windows 用户代理设置，请核对后再试。")?,
        Source::System => system.ok_or("无法读取 Windows 系统代理设置，请核对后再试。")?,
        Source::Process | Source::Off => return Ok(()),
    };
    for (name, value) in KEYS.iter().zip(group) {
        if let Some(value) = value {
            command.env(name, value);
        }
    }
    Ok(())
}

impl Mode {
    pub fn quota_client(
        self,
        builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder, &'static str> {
        let process = KEYS.map(std::env::var_os);
        let user = match self {
            Mode::User => user_group(),
            Mode::Auto if !has_override(&process) => user_group(),
            _ => None,
        };
        let system = match self {
            Mode::Auto
                if !has_override(&process)
                    && user.as_ref().is_none_or(|group| !has_override(group)) =>
            {
                system_group()
            }
            _ => None,
        };
        let group = match source(self, &process, user.as_ref(), system.as_ref()) {
            Source::Off => return Ok(builder.no_proxy()),
            Source::User => user.as_ref().ok_or("无法读取 Windows 用户代理设置。")?,
            Source::System => system.as_ref().ok_or("无法读取 Windows 系统代理设置。")?,
            Source::Process => return Ok(builder),
        };
        let Some(url) = proxy_address(group) else {
            return Ok(builder.no_proxy());
        };
        let proxy = reqwest::Proxy::https(url.to_string_lossy().as_ref())
            .map_err(|_| "请检查用户代理设置。")?
            .no_proxy(
                group[2]
                    .as_ref()
                    .and_then(|v| reqwest::NoProxy::from_string(&v.to_string_lossy())),
            );
        Ok(builder.no_proxy().proxy(proxy))
    }

    #[allow(dead_code)]
    pub fn apply(self, command: &mut Command) -> Result<(), &'static str> {
        let process = KEYS.map(std::env::var_os);
        let user = match self {
            Mode::User => user_group(),
            Mode::Auto if !has_override(&process) => user_group(),
            _ => None,
        };
        let system = match self {
            Mode::Auto
                if !has_override(&process)
                    && user.as_ref().is_none_or(|group| !has_override(group)) =>
            {
                system_group()
            }
            _ => None,
        };
        configure(command, self, &process, user.as_ref(), system.as_ref())
    }

    #[allow(dead_code)]
    pub fn apply_isolated(self, command: &mut Command) -> Result<(), &'static str> {
        for name in KEYS {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        self.apply(command)
    }

    /// Resolve the effective proxy URL using the same precedence as Codex
    /// child processes, for engines that accept one explicit proxy address.
    pub fn effective_proxy_url(self) -> Option<String> {
        let process = KEYS.map(std::env::var_os);
        let user = match self {
            Mode::User => user_group(),
            Mode::Auto if !has_override(&process) => user_group(),
            _ => None,
        };
        let system = match self {
            Mode::Auto
                if !has_override(&process)
                    && user.as_ref().is_none_or(|group| !has_override(group)) =>
            {
                system_group()
            }
            _ => None,
        };
        let group = match source(self, &process, user.as_ref(), system.as_ref()) {
            Source::Process => &process,
            Source::User => user.as_ref()?,
            Source::System => system.as_ref()?,
            Source::Off => return None,
        };
        proxy_address(group).map(|value| value.to_string_lossy().into_owned())
    }

    pub fn report(self) -> Value {
        let process = KEYS.map(std::env::var_os);
        let user = user_group();
        let system = system_group();
        describe(self, &process, user.as_ref(), system.as_ref())
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct EgressExit {
    pub ip: String,
    pub asn: Option<String>,
    pub country: Option<String>,
    pub timezone: Option<String>,
    pub verified_at: u64,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct AccountEgress {
    pub url: String,
    pub bypass: String,
    pub label: String,
    pub exit: Option<EgressExit>,
}

impl AccountEgress {
    /// Frontend-safe descriptor: never includes credentials or the full URL.
    pub fn summary(&self) -> Value {
        let parsed = normalize_fixed_url(&self.url)
            .ok()
            .and_then(|url| url::Url::parse(&url).ok());
        let host = parsed.as_ref().and_then(|url| {
            let host = url.host_str()?;
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            })
        });
        let has_auth = parsed
            .as_ref()
            .is_some_and(|url| !url.username().is_empty() || url.password().is_some());
        json!({
            "configured": !self.url.trim().is_empty(),
            "host": host,
            "label": self.label,
            "hasAuth": has_auth,
            "exit": self.exit,
        })
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) fn parse_ipinfo(value: &Value, at: u64) -> EgressExit {
    let ip = value["ip"].as_str().unwrap_or("").trim().to_owned();
    if ip.parse::<std::net::IpAddr>().is_err() {
        return EgressExit {
            ok: false,
            error: Some("出口探测未返回 IP。".into()),
            verified_at: at,
            ..Default::default()
        };
    }
    let text = |key: &str| {
        value[key]
            .as_str()
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
    };
    EgressExit {
        ip,
        asn: text("org").or_else(|| text("asn")),
        country: text("country"),
        timezone: text("timezone"),
        verified_at: at,
        ok: true,
        error: None,
    }
}

pub(crate) fn parse_ipwhois(value: &Value, at: u64) -> EgressExit {
    let ip = value["ip"].as_str().unwrap_or("").trim().to_owned();
    if value["success"].as_bool() == Some(false) || ip.parse::<std::net::IpAddr>().is_err() {
        return EgressExit {
            ok: false,
            error: Some("出口探测未返回 IP。".into()),
            verified_at: at,
            ..Default::default()
        };
    }
    let text = |key: &str| {
        value[key]
            .as_str()
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
    };
    let asn = match (
        value["connection"]["asn"].as_u64(),
        value["connection"]["org"].as_str(),
    ) {
        (Some(asn), Some(org)) => Some(format!("AS{asn} {org}")),
        (Some(asn), None) => Some(format!("AS{asn}")),
        (None, Some(org)) => Some(org.to_owned()),
        (None, None) => None,
    };
    EgressExit {
        ip,
        asn,
        country: text("country_code").or_else(|| text("country")),
        timezone: value["timezone"]["id"]
            .as_str()
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned),
        verified_at: at,
        ok: true,
        error: None,
    }
}

fn parse_ipify(value: &Value, at: u64) -> EgressExit {
    let ip = value["ip"].as_str().unwrap_or("").trim().to_owned();
    if ip.parse::<std::net::IpAddr>().is_err() {
        return EgressExit {
            ok: false,
            error: Some("出口探测未返回 IP。".into()),
            verified_at: at,
            ..Default::default()
        };
    }
    EgressExit {
        ip,
        verified_at: at,
        ok: true,
        ..Default::default()
    }
}

/// Probe the public exit through this plan. Errors never contain the proxy URL
/// or its credentials.
pub(crate) async fn probe_exit(plan: &ProxyPlan) -> EgressExit {
    let at = unix_now();
    let failed = |message: &str| EgressExit {
        ok: false,
        error: Some(message.to_owned()),
        verified_at: at,
        ..Default::default()
    };
    let builder = match plan.client(
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(12)),
    ) {
        Ok(builder) => builder,
        Err(message) => return failed(message),
    };
    let client = match builder.build() {
        Ok(client) => client,
        Err(_) => return failed("无法创建出口探测请求。"),
    };
    // ipinfo.io rate-limits shared exits. Try a full info source first and
    // fall back to another full source, then to an IP-only probe.
    let mut last_error = "出口探测失败，请检查代理是否可用。".to_owned();
    for (url, kind) in [
        ("https://ipwho.is/", "ipwhois"),
        ("https://ipinfo.io/json", "ipinfo"),
        ("https://api.ipify.org?format=json", "ipify"),
    ] {
        let response = match client
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => response,
            _ => continue,
        };
        let body = match response.text().await {
            Ok(body) => body,
            Err(_) => continue,
        };
        let value = match serde_json::from_str::<Value>(&body) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let exit = match kind {
            "ipwhois" => parse_ipwhois(&value, at),
            "ipinfo" => parse_ipinfo(&value, at),
            _ => parse_ipify(&value, at),
        };
        if exit.ok {
            return exit;
        }
        if let Some(error) = exit.error {
            last_error = error;
        }
    }
    failed(&last_error)
}

fn normalize_fixed_url(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("代理地址无效。");
    }
    let candidate = proxy_url(raw).ok_or("代理地址无效。")?;
    let parsed = url::Url::parse(&candidate).map_err(|_| "代理地址无效。")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("仅支持 http:// 或 https:// 代理。");
    }
    if parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.port() == Some(0)
    {
        return Err("请填写代理主机和端口，地址不能包含路径、查询参数或片段。");
    }
    Ok(candidate)
}

/// Complete outbound proxy decision for one account request or child process.
/// An account fixed egress wins; otherwise the legacy global `Mode` resolves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyPlan {
    group: Group,
    inherit: bool,
    explicit: bool,
    // A change of the local identity also invalidates pending account work.
    identity: Option<crate::identity::AccountIdentity>,
}

impl ProxyPlan {
    pub(crate) fn has_fixed(book: &crate::model::Book, id: uuid::Uuid) -> bool {
        book.account_egress
            .get(&id)
            .is_some_and(|e| normalize_fixed_url(e.url.trim()).is_ok())
    }

    pub(crate) fn requires_fixed(book: &crate::model::Book, id: uuid::Uuid) -> bool {
        book.account_identity
            .get(&id)
            .is_some_and(|entry| entry.enabled)
    }

    /// The single policy for account-scoped network requests and launches.
    /// Cleanup and recovery of local files must not depend on a working proxy.
    pub(crate) fn resolve(book: &crate::model::Book, id: uuid::Uuid) -> Result<Self, &'static str> {
        let identity = book.account_identity.get(&id).filter(|entry| entry.enabled);
        let mut plan = Self::for_account(book.settings.codex_proxy, book.account_egress.get(&id))?;
        if identity.is_some() && !plan.explicit {
            return Err(
                "此账号已启用新身份，请先在「设备身份」保存固定出口。授权、切换和额度查询已暂停。",
            );
        }
        plan.identity = identity.cloned();
        Ok(plan)
    }

    pub(crate) fn check_current(
        &self,
        book: &crate::model::Book,
        id: uuid::Uuid,
    ) -> Result<(), &'static str> {
        if Self::resolve(book, id)? != *self {
            return Err("账号出口或身份已更改，旧任务已停止，请重新操作。");
        }
        Ok(())
    }

    pub fn is_explicit(&self) -> bool {
        self.explicit
    }

    pub fn for_account(global: Mode, egress: Option<&AccountEgress>) -> Result<Self, &'static str> {
        if let Some(egress) = egress {
            let raw = egress.url.trim();
            if !raw.is_empty() {
                let url = normalize_fixed_url(raw)?;
                let bypass = if egress.bypass.trim().is_empty() {
                    "localhost,127.0.0.1,::1".to_owned()
                } else {
                    egress.bypass.trim().to_owned()
                };
                let mut group = Group::default();
                group[0] = Some(OsString::from(&url));
                group[1] = Some(OsString::from(&url));
                group[2] = Some(OsString::from(bypass));
                group[3] = Some(OsString::from(url));
                return Ok(Self {
                    group,
                    inherit: false,
                    explicit: true,
                    identity: None,
                });
            }
        }
        Self::from_mode(global)
    }

    pub fn from_mode(mode: Mode) -> Result<Self, &'static str> {
        let process = KEYS.map(std::env::var_os);
        let user = match mode {
            Mode::User => user_group(),
            Mode::Auto if !has_override(&process) => user_group(),
            _ => None,
        };
        let system = match mode {
            Mode::Auto
                if !has_override(&process)
                    && user.as_ref().is_none_or(|group| !has_override(group)) =>
            {
                system_group()
            }
            _ => None,
        };
        match source(mode, &process, user.as_ref(), system.as_ref()) {
            Source::Process => Ok(Self {
                group: process,
                inherit: true,
                explicit: false,
                identity: None,
            }),
            Source::Off => Ok(Self {
                group: Group::default(),
                inherit: false,
                explicit: false,
                identity: None,
            }),
            Source::User => Ok(Self {
                group: user.ok_or("无法读取 Windows 用户代理设置。")?,
                inherit: false,
                explicit: false,
                identity: None,
            }),
            Source::System => Ok(Self {
                group: system.ok_or("无法读取 Windows 系统代理设置。")?,
                inherit: false,
                explicit: false,
                identity: None,
            }),
        }
    }

    pub fn client(
        &self,
        builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder, &'static str> {
        if self.inherit {
            return Ok(builder);
        }
        let Some(url) = proxy_address(&self.group) else {
            return Ok(builder.no_proxy());
        };
        let proxy = reqwest::Proxy::https(url.to_string_lossy().as_ref())
            .map_err(|_| "请检查代理设置。")?
            .no_proxy(
                self.group[2]
                    .as_ref()
                    .and_then(|value| reqwest::NoProxy::from_string(&value.to_string_lossy())),
            );
        Ok(builder.no_proxy().proxy(proxy))
    }

    pub fn apply_isolated(&self, command: &mut Command) -> Result<(), &'static str> {
        // Fingerprint workers clear their environment before applying this plan.
        for name in KEYS {
            command.env_remove(name);
        }
        for (name, value) in KEYS.iter().zip(&self.group) {
            if let Some(value) = value {
                command.env(name, value);
            }
        }
        Ok(())
    }

    /// Chromium/Electron command line for an explicit account egress. Global
    /// modes keep their existing system/inherited proxy behavior.
    pub fn chromium_args(&self) -> Vec<OsString> {
        if !self.explicit {
            return Vec::new();
        }
        let Some(server) = proxy_address(&self.group) else {
            return Vec::new();
        };
        // Process arguments are visible outside the child. Keep userinfo out.
        let url = url::Url::parse(&server.to_string_lossy()).expect("validated account proxy");
        let mut args = vec![OsString::from(format!(
            "--proxy-server={}",
            url.origin().ascii_serialization()
        ))];
        if let Some(bypass) = self.group[2].as_ref() {
            // Chromium bypass lists use ';' and bracketed IPv6. Loopback is
            // covered by localhost/127.0.0.1 here, so skip bare IPv6 entries.
            let list = bypass
                .to_string_lossy()
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty() && !value.contains(':'))
                .collect::<Vec<_>>()
                .join(";");
            if !list.is_empty() {
                args.push(OsString::from(format!("--proxy-bypass-list={list}")));
            }
        }
        args
    }
}

fn describe(mode: Mode, process: &Group, user: Option<&Group>, system: Option<&Group>) -> Value {
    let selected = source(mode, process, user, system);
    let empty = Group::default();
    let effective = match selected {
        Source::Process => Some(process),
        Source::User => user,
        Source::System => system,
        Source::Off => Some(&empty),
    };
    let present = |group: &Group| {
        KEYS.into_iter()
            .zip(group)
            .filter_map(|(name, value)| value.as_ref().filter(|v| !v.is_empty()).map(|_| name))
            .collect::<Vec<_>>()
    };
    json!({
        "source": selected,
        "process": present(process),
        "user": user.map(present),
        "system": system.map(present),
        "effective": effective.map(present),
        "matchesUser": user.map(|user| user == process),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bypass_only_does_not_hide_system_proxy() {
        let bypass = [None, None, Some("localhost".into()), None];
        let http = [None, None, None, Some("http://localhost:7897".into())];
        assert_eq!(
            source(Mode::Auto, &bypass, Some(&bypass), Some(&http)),
            Source::System
        );
        assert_eq!(source(Mode::Auto, &bypass, Some(&http), None), Source::User);
        assert_eq!(
            source(Mode::Process, &bypass, None, Some(&http)),
            Source::Process
        );
        assert_eq!(source(Mode::Off, &bypass, None, Some(&http)), Source::Off);
        assert_eq!(proxy_address(&http), http[3].as_ref());
        assert!(proxy_address(&bypass).is_none());
    }

    #[test]
    fn explorer_update_override_disable_and_bypass_are_atomic_and_private() {
        let unset = Group::default();
        let user = [
            Some("synthetic-https".into()),
            Some("synthetic-all".into()),
            Some("private-bypass".into()),
            None,
        ];
        let system = [
            Some("http://127.0.0.1:7897".into()),
            Some("http://127.0.0.1:7897".into()),
            Some("localhost,127.*".into()),
            Some("http://127.0.0.1:7897".into()),
        ];
        assert_eq!(
            source(Mode::Auto, &user, Some(&user), Some(&system)),
            Source::Process
        );
        assert_eq!(
            source(Mode::Auto, &unset, Some(&user), Some(&system)),
            Source::User
        );
        assert_eq!(
            source(Mode::Auto, &unset, Some(&unset), Some(&system)),
            Source::System
        );
        assert_eq!(
            source(Mode::Auto, &unset, None, Some(&system)),
            Source::System
        );
        assert_eq!(source(Mode::Auto, &unset, None, None), Source::Process);
        assert_eq!(
            source(Mode::Process, &unset, Some(&user), Some(&system)),
            Source::Process
        );
        assert_eq!(
            source(Mode::User, &unset, Some(&unset), Some(&system)),
            Source::User
        );
        for index in [0, 1, 3] {
            let mut explicit = Group::default();
            for value in ["", "launcher-setting"] {
                explicit[index] = Some(value.into());
                assert_eq!(
                    source(Mode::Auto, &explicit, Some(&user), Some(&system)),
                    Source::Process
                );
                let mut command = Command::new("unused");
                configure(
                    &mut command,
                    Mode::Auto,
                    &explicit,
                    Some(&user),
                    Some(&system),
                )
                .unwrap();
                assert_eq!(command.as_std().get_envs().count(), 0);
            }
        }
        let mut cmd = Command::new("unused");
        configure(&mut cmd, Mode::Auto, &unset, Some(&user), Some(&system)).unwrap();
        let changes: std::collections::HashMap<_, _> = cmd.as_std().get_envs().collect();
        for (name, value) in KEYS.iter().zip(&user) {
            assert!(changes[std::ffi::OsStr::new(name)] == value.as_deref());
        }
        let mut system_cmd = Command::new("unused");
        configure(
            &mut system_cmd,
            Mode::Auto,
            &unset,
            Some(&unset),
            Some(&system),
        )
        .unwrap();
        let changes: std::collections::HashMap<_, _> = system_cmd.as_std().get_envs().collect();
        for (name, value) in KEYS.iter().zip(&system) {
            assert!(changes[std::ffi::OsStr::new(name)] == value.as_deref());
        }
        let mut disabled = Command::new("unused");
        configure(&mut disabled, Mode::Off, &user, Some(&user), Some(&system)).unwrap();
        assert_eq!(
            disabled
                .as_std()
                .get_envs()
                .filter(|(_, v)| v.is_none())
                .count(),
            4
        );
        assert!(configure(&mut disabled, Mode::User, &user, None, Some(&system)).is_err());
        let diagnostic = describe(Mode::Auto, &unset, Some(&user), Some(&system));
        assert_eq!(diagnostic["source"], "user");
        assert_eq!(diagnostic["matchesUser"], false);
        assert_eq!(
            diagnostic["effective"],
            json!(["HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"])
        );
        let system_diagnostic = describe(Mode::Auto, &unset, Some(&unset), Some(&system));
        assert_eq!(system_diagnostic["source"], "system");
        assert_eq!(
            system_diagnostic["effective"],
            json!(["HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "HTTP_PROXY"])
        );
        assert!(!diagnostic.to_string().contains("synthetic"));
        assert!(!diagnostic.to_string().contains("private-bypass"));
    }

    #[test]
    fn parses_windows_system_proxy_formats() {
        let group = parse_system_proxy("127.0.0.1:7897", "localhost;127.*;<local>").unwrap();
        assert_eq!(
            group[0].as_deref(),
            Some(std::ffi::OsStr::new("http://127.0.0.1:7897"))
        );
        assert_eq!(
            group[1].as_deref(),
            Some(std::ffi::OsStr::new("http://127.0.0.1:7897"))
        );
        assert_eq!(
            group[2].as_deref(),
            Some(std::ffi::OsStr::new("localhost,127.*"))
        );
        assert_eq!(
            group[3].as_deref(),
            Some(std::ffi::OsStr::new("http://127.0.0.1:7897"))
        );
        let split = parse_system_proxy("http=127.0.0.1:7890;https=127.0.0.1:7897", "").unwrap();
        assert_eq!(
            split[3].as_deref(),
            Some(std::ffi::OsStr::new("http://127.0.0.1:7890"))
        );
        assert_eq!(
            split[0].as_deref(),
            Some(std::ffi::OsStr::new("http://127.0.0.1:7897"))
        );
        assert!(split[2].is_none());
        assert!(parse_system_proxy("", "").is_none());
    }

    #[test]
    fn fixed_account_egress_overrides_global_and_redacts_credentials() {
        let egress = AccountEgress {
            url: "http://user:secret@127.0.0.1:18001".into(),
            bypass: String::new(),
            label: "a01".into(),
            exit: None,
        };
        let plan = ProxyPlan::for_account(Mode::Off, Some(&egress)).unwrap();
        assert!(plan.explicit);
        assert!(!plan.inherit);
        assert_eq!(
            plan.group[0].as_deref(),
            Some(std::ffi::OsStr::new("http://user:secret@127.0.0.1:18001"))
        );
        assert_eq!(
            plan.group[2].as_deref(),
            Some(std::ffi::OsStr::new("localhost,127.0.0.1,::1"))
        );
        let shown = egress.summary().to_string();
        assert!(!shown.contains("secret"));
        assert!(shown.contains("\"host\":\"127.0.0.1:18001\""));
        assert!(shown.contains("\"hasAuth\":true"));
        let args = plan.chromium_args();
        assert_eq!(args[0], "--proxy-server=http://127.0.0.1:18001");
        assert!(!format!("{args:?}").contains("secret"));
        assert!(args
            .iter()
            .any(|arg| arg.to_string_lossy().starts_with("--proxy-server=http://")));
        assert!(
            args.iter()
                .any(|arg| arg
                    == &std::ffi::OsString::from("--proxy-bypass-list=localhost;127.0.0.1"))
        );
    }

    #[test]
    fn account_egress_falls_back_when_absent_or_blank_and_validates() {
        let inherited = ProxyPlan::for_account(Mode::Process, None).unwrap();
        assert!(inherited.inherit);
        assert!(!inherited.explicit);
        let blank = AccountEgress {
            url: "   ".into(),
            ..Default::default()
        };
        let off = ProxyPlan::for_account(Mode::Off, Some(&blank)).unwrap();
        assert!(!off.inherit);
        assert_eq!(off.group, Group::default());
        for bad in [
            "ftp://127.0.0.1:1",
            "http://",
            "http://a b:1",
            "http://host:0",
            "http://host/path",
            "http://host/?token=x",
        ] {
            let egress = AccountEgress {
                url: bad.into(),
                ..Default::default()
            };
            assert!(
                ProxyPlan::for_account(Mode::Off, Some(&egress)).is_err(),
                "{bad}"
            );
        }
        let no_scheme = AccountEgress {
            url: "127.0.0.1:18001".into(),
            ..Default::default()
        };
        let plan = ProxyPlan::for_account(Mode::Off, Some(&no_scheme)).unwrap();
        assert_eq!(
            plan.group[0].as_deref(),
            Some(std::ffi::OsStr::new("http://127.0.0.1:18001"))
        );
    }

    #[test]
    fn egress_summary_stays_safe_for_invalid_urls() {
        let egress = AccountEgress {
            url: "ftp://user:secret@example.test:1".into(),
            ..Default::default()
        };
        let shown = egress.summary().to_string();
        assert!(!shown.contains("secret"));
        assert!(shown.contains("\"configured\":true"));
        assert!(shown.contains("\"host\":null"));
    }

    #[test]
    fn ipinfo_response_becomes_exit_summary_and_rejects_missing_ip() {
        let exit = parse_ipinfo(
            &json!({
                "ip": "203.0.113.9",
                "org": "AS64500 Example Residential",
                "country": "JP",
                "timezone": "Asia/Tokyo"
            }),
            42,
        );
        assert!(exit.ok);
        assert_eq!(exit.ip, "203.0.113.9");
        assert_eq!(exit.asn.as_deref(), Some("AS64500 Example Residential"));
        assert_eq!(exit.country.as_deref(), Some("JP"));
        assert_eq!(exit.timezone.as_deref(), Some("Asia/Tokyo"));
        assert_eq!(exit.verified_at, 42);
        let missing = parse_ipinfo(&json!({}), 42);
        assert!(!missing.ok);
        assert!(missing.ip.is_empty());
        assert!(missing.error.is_some());
    }

    #[test]
    fn probes_require_real_ip_addresses() {
        let bad = json!({"ip": "unknown"});
        assert!(!parse_ipify(&bad, 1).ok);
        assert!(!parse_ipinfo(&bad, 1).ok);
        assert!(!parse_ipwhois(&bad, 1).ok);
        assert!(parse_ipify(&json!({"ip":"2001:db8::1"}), 1).ok);
    }

    #[test]
    fn isolated_worker_receives_process_proxy_after_clearing_environment() {
        let mut plan = ProxyPlan::from_mode(Mode::Process).unwrap();
        plan.group[0] = Some("http://example.test:8080".into());
        let mut command = Command::new("unused");
        command.env_clear();
        plan.apply_isolated(&mut command).unwrap();
        assert!(command
            .as_std()
            .get_envs()
            .any(|(key, value)| key == "HTTPS_PROXY" && value == plan.group[0].as_deref()));
    }

    #[test]
    fn ipwhois_response_maps_country_timezone_and_asn() {
        let exit = parse_ipwhois(
            &json!({
                "ip": "203.0.113.10",
                "success": true,
                "country": "Japan",
                "country_code": "JP",
                "timezone": {"id": "Asia/Tokyo"},
                "connection": {"asn": 64500, "org": "Example Network"}
            }),
            42,
        );
        assert!(exit.ok);
        assert_eq!(exit.ip, "203.0.113.10");
        assert_eq!(exit.country.as_deref(), Some("JP"));
        assert_eq!(exit.timezone.as_deref(), Some("Asia/Tokyo"));
        assert_eq!(exit.asn.as_deref(), Some("AS64500 Example Network"));
        let failed = parse_ipwhois(&json!({"success": false, "ip": ""}), 42);
        assert!(!failed.ok);
    }
}
