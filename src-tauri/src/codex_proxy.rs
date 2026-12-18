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

fn source(mode: Mode, process: &Group, user: Option<&Group>) -> Mode {
    match mode {
        // An explicitly empty value, a partial group, and a lone NO_PROXY
        // all belong to the launcher. Preserve each of them exactly.
        Mode::Auto
            if process.iter().all(Option::is_none)
                && user.is_some_and(|group| group.iter().any(Option::is_some)) =>
        {
            Mode::User
        }
        Mode::Auto => Mode::Process,
        other => other,
    }
}

fn configure(
    command: &mut Command,
    mode: Mode,
    process: &Group,
    user: Option<&Group>,
) -> Result<(), &'static str> {
    let selected = source(mode, process, user);
    if selected == Mode::Process {
        return Ok(());
    }
    for name in KEYS {
        command.env_remove(name);
    }
    if selected == Mode::User {
        let group = user.ok_or("无法读取 Windows 用户代理设置，请核对后再试。")?;
        for (name, value) in KEYS.iter().zip(group) {
            if let Some(value) = value {
                command.env(name, value);
            }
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
        let user = user_group();
        let group = match source(self, &process, user.as_ref()) {
            Mode::Off => return Ok(builder.no_proxy()),
            Mode::User => user.as_ref().ok_or("无法读取 Windows 用户代理设置。")?,
            _ => return Ok(builder),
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
        configure(command, self, &process, user.as_ref())
    }

    pub fn report(self) -> Value {
        describe(self, &KEYS.map(std::env::var_os), user_group().as_ref())
    }
}

fn describe(mode: Mode, process: &Group, user: Option<&Group>) -> Value {
    let selected = source(mode, process, user);
    let empty = Group::default();
    let effective = match selected {
        Mode::Process => Some(process),
        Mode::User => user,
        _ => Some(&empty),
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
        assert_eq!(source(Mode::Auto, &user, Some(&user)), Mode::Process);
        assert_eq!(source(Mode::Auto, &unset, Some(&user)), Mode::User);
        assert_eq!(source(Mode::Auto, &unset, None), Mode::Process);
        assert_eq!(source(Mode::Process, &unset, Some(&user)), Mode::Process);
        for index in 0..4 {
            let mut explicit = Group::default();
            for value in ["", "launcher-setting"] {
                explicit[index] = Some(value.into());
                assert_eq!(source(Mode::Auto, &explicit, Some(&user)), Mode::Process);
                let mut command = Command::new("unused");
                configure(&mut command, Mode::Auto, &explicit, Some(&user)).unwrap();
                assert_eq!(command.as_std().get_envs().count(), 0);
            }
        }
        let mut cmd = Command::new("unused");
        configure(&mut cmd, Mode::Auto, &unset, Some(&user)).unwrap();
        let changes: std::collections::HashMap<_, _> = cmd.as_std().get_envs().collect();
        for (name, value) in KEYS.iter().zip(&user) {
            assert!(changes[std::ffi::OsStr::new(name)] == value.as_deref());
        }
        let mut disabled = Command::new("unused");
        configure(&mut disabled, Mode::Off, &user, Some(&user)).unwrap();
        assert_eq!(
            disabled
                .as_std()
                .get_envs()
                .filter(|(_, v)| v.is_none())
                .count(),
            4
        );
        assert!(configure(&mut disabled, Mode::User, &user, None).is_err());
        let diagnostic = describe(Mode::Auto, &unset, Some(&user));
        assert_eq!(diagnostic["matchesUser"], false);
        assert_eq!(
            diagnostic["effective"],
            json!(["HTTPS_PROXY", "ALL_PROXY", "NO_PROXY"])
        );
        assert!(!diagnostic.to_string().contains("synthetic"));
        assert!(!diagnostic.to_string().contains("private-bypass"));
    }
}
