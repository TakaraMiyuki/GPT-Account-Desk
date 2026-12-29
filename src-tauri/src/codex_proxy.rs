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

fn source(mode: Mode, process: &Group, user: Option<&Group>, system: Option<&Group>) -> Source {
    match mode {
        // An explicitly empty value, a partial group, and a lone NO_PROXY
        // all belong to the launcher. Preserve each of them exactly.
        Mode::Auto if process.iter().all(Option::is_none) => {
            if user.is_some_and(|group| group.iter().any(Option::is_some)) {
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
            Mode::Auto if process.iter().all(Option::is_none) => user_group(),
            _ => None,
        };
        let system = match self {
            Mode::Auto
                if process.iter().all(Option::is_none)
                    && user
                        .as_ref()
                        .is_none_or(|group| group.iter().all(Option::is_none)) =>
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
        let Some(url) = group[0]
            .as_ref()
            .or(group[1].as_ref())
            .filter(|v| !v.is_empty())
        else {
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

    pub fn apply(self, command: &mut Command) -> Result<(), &'static str> {
        let process = KEYS.map(std::env::var_os);
        let user = match self {
            Mode::User => user_group(),
            Mode::Auto if process.iter().all(Option::is_none) => user_group(),
            _ => None,
        };
        let system = match self {
            Mode::Auto
                if process.iter().all(Option::is_none)
                    && user
                        .as_ref()
                        .is_none_or(|group| group.iter().all(Option::is_none)) =>
            {
                system_group()
            }
            _ => None,
        };
        configure(command, self, &process, user.as_ref(), system.as_ref())
    }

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
            Mode::Auto if process.iter().all(Option::is_none) => user_group(),
            _ => None,
        };
        let system = match self {
            Mode::Auto
                if process.iter().all(Option::is_none)
                    && user
                        .as_ref()
                        .is_none_or(|group| group.iter().all(Option::is_none)) =>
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
        group[0]
            .as_ref()
            .or(group[1].as_ref())
            .filter(|value| !value.is_empty())
            .map(|value| value.to_string_lossy().into_owned())
    }

    pub fn report(self) -> Value {
        let process = KEYS.map(std::env::var_os);
        let user = user_group();
        let system = system_group();
        describe(self, &process, user.as_ref(), system.as_ref())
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
        for index in 0..4 {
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
}
