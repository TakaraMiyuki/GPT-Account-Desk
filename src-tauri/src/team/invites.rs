use super::{http_client, normalize_server_url, sync::Session, TeamConfigInput, TeamView};
use crate::AppState;
use data_encoding::BASE64URL_NOPAD;
use serde::{Deserialize, Serialize};
use tauri::State;
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    id: Uuid,
    role: String,
    uses: u32,
    max_uses: u32,
    expires_at: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issued {
    id: Uuid,
    code: String,
    expires_at: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Destination {
    server_url: String,
    team_id: Uuid,
}

fn parse(value: &str) -> Result<(Destination, String), String> {
    let bad = "邀请码格式不正确，请复制完整邀请码。";
    if value.len() > 2048 {
        return Err(bad.into());
    }
    let cleaned: String = value
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '\u{feff}' | '\u{200b}'..='\u{200d}'))
        .collect();
    let mut parts = cleaned.split('.');
    if parts.next() != Some("acbi1") {
        return Err(bad.into());
    }
    let bytes = BASE64URL_NOPAD
        .decode(parts.next().ok_or(bad)?.as_bytes())
        .map_err(|_| bad)?;
    let server_url = normalize_server_url(std::str::from_utf8(&bytes).map_err(|_| bad)?)?;
    let team_id = Uuid::parse_str(parts.next().ok_or(bad)?).map_err(|_| bad)?;
    let code = parts.next().ok_or(bad)?;
    if server_url.is_empty()
        || server_url.len() > 512
        || parts.next().is_some()
        || !code
            .strip_prefix("inv_")
            .is_some_and(|s| s.len() == 43 && BASE64URL_NOPAD.decode(s.as_bytes()).is_ok())
    {
        return Err(bad.into());
    }
    Ok((
        Destination {
            server_url,
            team_id,
        },
        code.to_owned(),
    ))
}

#[tauri::command]
pub fn preview_team_invite(value: String) -> Result<Destination, String> {
    parse(&value).map(|(target, _)| target)
}

#[tauri::command]
pub fn copy_team_invite(
    app: tauri::AppHandle,
    state: State<AppState>,
    value: String,
) -> Result<(), String> {
    let session = Session::start(&state)?;
    let (dest, _) = parse(&value)?;
    if dest.server_url != session.config.server_url
        || dest.team_id.to_string() != session.config.team_id
    {
        return Err("团队已变更。".into());
    }
    crate::copy_and_clear(app, &value)
}

async fn send(req: reqwest::RequestBuilder) -> Result<String, String> {
    let response = req
        .send()
        .await
        .map_err(|_| "无法连接团队服务器，请检查网络后重试。")?;
    if !response.status().is_success() {
        return Err(match response.status().as_u16() {
            400 => "请检查显示名和邀请设置。",
            401 | 403 => "需要有效的管理员或所有者权限。",
            404 => "邀请码无效、已过期、已用完或服务器不支持邀请。",
            409 => "有效邀请已达上限，请先撤销旧邀请。",
            429 => "操作过于频繁，请稍后重试。",
            _ => "团队服务暂时不可用，请稍后重试。",
        }
        .into());
    }
    response
        .text()
        .await
        .map_err(|_| "无法读取邀请响应。".into())
}

async fn manage(
    state: &AppState,
    method: reqwest::Method,
    path: &str,
    body: Option<String>,
) -> Result<(Session, String), String> {
    let session = Session::start(state)?;
    let mut req = http_client()?
        .request(
            method,
            format!("{}/v1/invites{path}", session.config.server_url),
        )
        .bearer_auth(session.token.as_str());
    if let Some(body) = body {
        req = req.header("Content-Type", "application/json").body(body);
    }
    let result = send(req).await?;
    session.check(state)?;
    Ok((session, result))
}

#[tauri::command]
pub async fn create_team_invite(
    state: State<'_, AppState>,
    role: String,
    hours: u32,
    max_uses: u32,
) -> Result<Issued, String> {
    let input = serde_json::json!({"role":role,"hours":hours,"maxUses":max_uses});
    let (session, text) =
        manage(&state, reqwest::Method::POST, "", Some(input.to_string())).await?;
    let mut item: Issued = serde_json::from_str(&text).map_err(|_| "无法识别邀请响应。")?;
    item.code = format!(
        "acbi1.{}.{}.{}",
        BASE64URL_NOPAD.encode(session.config.server_url.as_bytes()),
        session.config.team_id,
        item.code
    );
    parse(&item.code)?;
    Ok(item)
}

#[tauri::command]
pub async fn list_team_invites(state: State<'_, AppState>) -> Result<Vec<Invite>, String> {
    let (_, text) = manage(&state, reqwest::Method::GET, "", None).await?;
    serde_json::from_str(&text).map_err(|_| "无法读取有效邀请。".into())
}

#[tauri::command]
pub async fn revoke_team_invite(state: State<'_, AppState>, id: Uuid) -> Result<(), String> {
    manage(&state, reqwest::Method::DELETE, &format!("/{id}"), None).await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Joined {
    team_id: Uuid,
    token: Zeroizing<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinPreferences {
    share_usage: bool,
    share_all: bool,
    auto_import: bool,
    upload_secrets: bool,
}

#[tauri::command]
pub async fn join_team(
    state: State<'_, AppState>,
    value: String,
    name: String,
    request_id: Uuid,
    preferences: JoinPreferences,
) -> Result<TeamView, String> {
    let (dest, code) = parse(&value)?;
    let _busy = state
        .team
        .usage_lock
        .try_lock()
        .map_err(|_| "团队操作进行中，请稍后再试。")?;
    let (generation, epoch) = {
        let mut inner = state.guard()?;
        inner.expire();
        let generation = inner.generation;
        state.team.load(inner.vault()?, generation);
        state.team.check_storage()?;
        if state.team.config().enabled
            || state.team.token().is_some()
            || state.team.team_key().is_some()
        {
            return Err("本机已有团队配置，请先在设置中处理原有团队。".into());
        }
        (generation, *state.team.epoch.borrow())
    };
    let payload = serde_json::json!({"teamId":dest.team_id,"code":code,"name":name.trim(),"requestId":request_id});
    let text = Zeroizing::new(
        send(
            http_client()?
                .post(format!("{}/v1/join", dest.server_url))
                .header("Content-Type", "application/json")
                .body(payload.to_string()),
        )
        .await?,
    );
    let result: Joined = serde_json::from_str(&text).map_err(|_| "无法读取加入结果。")?;
    if result.team_id != dest.team_id
        || !result.token.starts_with("acb_")
        || result.token.len() > 256
    {
        return Err("团队信息不匹配，请联系管理员。".into());
    }
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != generation || *state.team.epoch.borrow() != epoch {
        return Err("账号库或团队设置已变化，未覆盖当前配置。".into());
    }
    let vault = inner.vault()?;
    let view = state.team.save_config(
        TeamConfigInput {
            enabled: true,
            server_url: dest.server_url,
            team_id: dest.team_id.to_string(),
            token: Some(result.token),
            team_key: None,
            key_version: Some(1),
            device_label: "Windows".into(),
            share_all: preferences.share_all,
            auto_import: preferences.auto_import,
            upload_secrets: Some(preferences.upload_secrets),
            share_usage: preferences.share_usage,
            credential_consent: false,
            excluded: state.team.config().excluded,
        },
        vault,
    )?;
    vault.activity();
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invitation_destination_requires_secure_url_and_complete_code() {
        let make = |url: &str| {
            format!(
                "acbi1.{}.{}.inv_{}",
                BASE64URL_NOPAD.encode(url.as_bytes()),
                Uuid::new_v4(),
                BASE64URL_NOPAD.encode(&[1; 32])
            )
        };
        let code = make("https://team.example.com/base");
        assert_eq!(
            parse(&code).unwrap().0.server_url,
            "https://team.example.com/base"
        );
        assert!(parse(&make("http://team.example.com")).is_err());
        assert!(parse(&make("https://user@team.example.com")).is_err());
        assert!(parse(&format!("{code}.extra")).is_err());
        assert!(parse(&code[..code.len() - 1]).is_err());
    }
}
