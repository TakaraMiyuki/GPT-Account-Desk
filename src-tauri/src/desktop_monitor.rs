//! Read-only desktop sampling. Never launch Codex, request a refresh, or save a token.
use crate::{
    codex::{self, Identity},
    model::now,
    quota::{Quota, QuotaStatus, QuotaWindow},
    AppState,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Read;
use tauri::{AppHandle, Emitter, State};
use zeroize::Zeroizing;

// In-memory only. A quota sample or the last desktop history event is not
// evidence of a current desktop login. Never start Codex to renew presence.
pub(crate) struct VerifiedDesktop {
    generation: u64,
    account: uuid::Uuid,
    verified_at: u64,
    modified: Option<std::time::SystemTime>,
}
impl VerifiedDesktop {
    fn stamp() -> Option<std::time::SystemTime> {
        std::fs::metadata(codex::local_home()?.join("auth.json"))
            .ok()?
            .modified()
            .ok()
    }
    pub fn new(generation: u64, account: uuid::Uuid) -> Self {
        Self {
            generation,
            account,
            verified_at: now(),
            modified: Self::stamp(),
        }
    }
    pub fn account(&self, generation: u64) -> Option<uuid::Uuid> {
        // Without a file-backed session we can only attest to a recent check.
        (generation == self.generation
            && self.modified == Self::stamp()
            && (self.modified.is_some() || now().saturating_sub(self.verified_at) < 120))
            .then_some(self.account)
    }
}

pub(crate) const REAUTH: &str = "桌面授权被拒绝，请重新授权。";
const FAILED: &str = "本机额度暂时无法核验，已保留原记录。";
pub(crate) const CONNECTION_LOST: &str = "在线核对连接中断，尚未确认登录身份。";
const CHANGED: &str = "登录身份或工作区变化，已忽略此次额度。";

#[derive(Deserialize)]
struct Auth {
    tokens: Tokens,
}
#[derive(Deserialize)]
struct Tokens {
    access_token: Zeroizing<String>,
    id_token: Zeroizing<String>,
    account_id: String,
}
fn claims(jwt: &str) -> Option<Value> {
    let body = jwt.split('.').nth(1)?.trim_end_matches('=');
    let raw = Zeroizing::new(
        data_encoding::BASE64URL_NOPAD
            .decode(body.as_bytes())
            .ok()?,
    );
    serde_json::from_slice(&raw).ok()
}
fn session() -> Option<Tokens> {
    let mut raw = Zeroizing::new(Vec::new());
    std::fs::File::open(codex::local_home()?.join("auth.json"))
        .ok()?
        .take(1024 * 1024)
        .read_to_end(&mut raw)
        .ok()?;
    serde_json::from_slice::<Auth>(&raw).ok().map(|a| a.tokens)
}
pub(crate) fn current_identity() -> Option<Identity> {
    identity(&session()?)
}
pub fn current_email() -> Option<String> {
    Some(claims(&session()?.id_token)?["email"].as_str()?.to_owned())
}
fn identity(tokens: &Tokens) -> Option<Identity> {
    let id = claims(&tokens.id_token)?;
    let access = claims(&tokens.access_token)?;
    let email = id["email"].as_str()?;
    let auth = "https://api.openai.com/auth";
    let user = |v: &Value| {
        crate::usage::valid_id(&v[auth]["chatgpt_user_id"])
            .or_else(|| crate::usage::valid_id(&v[auth]["user_id"]))
            .map(str::to_owned)
    };
    let uid = user(&access)?;
    if !crate::model::validate_email(email)
        || tokens.account_id.is_empty()
        || user(&id).is_some_and(|u| u != uid)
        || access["https://api.openai.com/profile"]["email"]
            .as_str()
            .is_some_and(|e| !email.eq_ignore_ascii_case(e))
        || [&id, &access].iter().any(|v| {
            v[auth]["chatgpt_account_id"]
                .as_str()
                .is_some_and(|a| a != tokens.account_id)
        })
    {
        return None;
    }
    Some(Identity {
        email: email.into(),
        user_id: Some(uid),
        workspace_id: Some(tokens.account_id.clone()),
        plan: id[auth]["chatgpt_plan_type"].as_str().map(str::to_owned),
    })
}

fn check_usage_identity(v: &Value, id: &Identity) -> Result<(), &'static str> {
    if v["account_id"].as_str() != id.workspace_id.as_deref()
        || v["user_id"].as_str() != id.user_id.as_deref()
        || v["email"]
            .as_str()
            .is_some_and(|e| !e.eq_ignore_ascii_case(&id.email))
    {
        return Err(CHANGED);
    }
    Ok(())
}
fn measurement(v: &Value, id: &Identity, time: u64) -> Result<Quota, &'static str> {
    check_usage_identity(v, id)?;
    let limit = &v["rate_limit"];
    let mut windows = Vec::new();
    for w in [&limit["primary_window"], &limit["secondary_window"]] {
        if w.is_null() {
            continue;
        }
        let seconds = w["limit_window_seconds"]
            .as_u64()
            .filter(|s| *s > 0)
            .ok_or(FAILED)?;
        let reset = w["reset_at"]
            .as_u64()
            .or_else(|| time.checked_add(w["reset_after_seconds"].as_u64()?))
            .filter(|t| *t > time && *t <= 253_402_300_799)
            .ok_or(FAILED)?;
        windows.push(QuotaWindow {
            used_percent: w["used_percent"]
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .map(|n| n.min(100.0))
                .ok_or(FAILED)?,
            resets_at: Some(reset),
            duration_minutes: Some(seconds.div_ceil(60).try_into().map_err(|_| FAILED)?),
        });
    }
    if windows.is_empty() {
        return Err(FAILED);
    }
    let status =
        if limit["limit_reached"] == true || windows.iter().any(|w| w.used_percent >= 100.0) {
            QuotaStatus::LimitReached
        } else if limit["allowed"] == false {
            QuotaStatus::WorkspaceLimited
        } else if limit["allowed"] == true {
            QuotaStatus::Available
        } else {
            return Err(FAILED);
        };
    Ok(Quota {
        windows,
        status,
        reset_cards: None,
        cards_checked_at: None,
        next_card_expiry: None,
        card_expiries: Vec::new(),
    })
}

pub(crate) fn file_identity(raw: &[u8]) -> Option<Identity> {
    let doc: Auth = serde_json::from_slice(raw).ok()?;
    identity(&doc.tokens)
}

fn subscription_until(tokens: &Tokens) -> Option<u64> {
    [&tokens.id_token, &tokens.access_token]
        .into_iter()
        .find_map(|jwt| {
            let payload = claims(jwt)?;
            let date = &payload["https://api.openai.com/auth"]["chatgpt_subscription_active_until"];
            parse_expiry(date)
        })
}
fn parse_expiry(date: &Value) -> Option<u64> {
    let epoch = date
        .as_u64()
        .or_else(|| date.as_str()?.parse().ok())
        .or_else(|| {
            chrono::DateTime::parse_from_rfc3339(date.as_str()?)
                .ok()?
                .timestamp()
                .try_into()
                .ok()
        })?;
    let seconds = if epoch >= 1_000_000_000_000 {
        epoch / 1000
    } else {
        epoch
    };
    (1_000_000_000..4_102_444_800)
        .contains(&seconds)
        .then_some(seconds)
}

pub(crate) async fn preflight(
    proxy: crate::codex_proxy::Mode,
    raw: &[u8],
) -> Result<(Identity, crate::model::Observation), String> {
    verify_desktop(proxy, raw, false).await
}

pub(crate) async fn verify_desktop(
    proxy: crate::codex_proxy::Mode,
    raw: &[u8],
    check_team: bool,
) -> Result<(Identity, crate::model::Observation), String> {
    let doc: Auth = serde_json::from_slice(raw).map_err(|_| CHANGED)?;
    let mut id = identity(&doc.tokens).ok_or(CHANGED)?;
    // A work account may have no quota windows. Require the online identity,
    // but don't conflate absent quota data with an invalid session.
    let value = usage_response(proxy, &doc.tokens).await?;
    check_usage_identity(&value, &id)?;
    if check_team {
        let roster = read_workspaces(proxy, &doc.tokens).await?;
        id.plan = Some(confirmed_plan(
            &roster,
            &doc.tokens.account_id,
            value["plan_type"].as_str(),
        )?);
    } else if let Some(plan) = value["plan_type"].as_str() {
        id.plan = Some(plan.into());
    }
    let mut obs = codex::initial_observation(&id);
    obs.last_success_at = Some(obs.checked_at);
    obs.online_verified_at = Some(obs.checked_at);
    obs.quota = measurement(&value, &id, obs.checked_at).ok();
    obs.subscription_until = subscription_until(&doc.tokens);
    Ok((id, obs))
}

async fn usage_response(proxy: crate::codex_proxy::Mode, auth: &Tokens) -> Result<Value, String> {
    read_account(proxy, auth, "wham/usage", &[]).await
}

async fn read_account(
    proxy: crate::codex_proxy::Mode,
    auth: &Tokens,
    route: &str,
    params: &[(&str, &str)],
) -> Result<Value, String> {
    let client = proxy
        .quota_client(reqwest::Client::builder())?
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|_| FAILED)?;
    let mut url = reqwest::Url::parse(&format!("https://chatgpt.com/backend-api/{route}"))
        .map_err(|_| FAILED)?;
    if !params.is_empty() {
        url.query_pairs_mut().extend_pairs(params.iter().copied());
    }
    let mut response = client
        .get(url)
        .bearer_auth(auth.access_token.as_str())
        .header("ChatGPT-Account-Id", &auth.account_id)
        .send()
        .await
        .map_err(|e| {
            if e.is_connect() || e.is_timeout() {
                CONNECTION_LOST
            } else {
                FAILED
            }
        })?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(REAUTH.into());
    }
    if !response.status().is_success() {
        return Err(FAILED.into());
    }
    let mut raw = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
        if raw.len() + chunk.len() > 1024 * 1024 {
            return Err(FAILED.into());
        }
        raw.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&raw).map_err(|_| FAILED.into())
}

fn workspace_record<'a>(value: &'a Value, workspace: &str) -> Option<&'a Value> {
    let accounts = value.get("accounts").unwrap_or(value);
    let matches = |key: Option<&str>, row: &Value| {
        let data = row.get("account").unwrap_or(row);
        ["account_id", "chatgpt_account_id", "workspace_id", "id"]
            .iter()
            .find_map(|field| data[*field].as_str())
            .or(key)
            == Some(workspace)
    };
    if let Some(map) = accounts.as_object() {
        map.iter()
            .find(|(k, row)| matches(Some(k), row))
            .map(|(_, row)| row)
    } else {
        accounts.as_array()?.iter().find(|row| matches(None, row))
    }
}
// Do not infer Free from a denied request, an incomplete list or a different
// account's entitlement. Only the workspace selected by the official login
// is eligible to supply a plan.
fn confirmed_plan(roster: &Value, workspace: &str, usage: Option<&str>) -> Result<String, String> {
    let row = workspace_record(roster, workspace)
        .ok_or("未在当前工作区列表中找到授权的工作区。请重新授权并选择仍可访问的空间。")?;
    let data = row.get("account").unwrap_or(row);
    if data["is_deactivated"] == true || data["is_active"] == false || row["is_deactivated"] == true
    {
        return Err("原工作区已停用，请重新授权并选择可用的工作区。".into());
    }
    let plan = data["plan_type"]
        .as_str()
        .or_else(|| row["entitlement"]["subscription_plan"].as_str());
    let team = crate::model::team_plan;
    if let (Some(a), Some(b)) = (usage, plan) {
        if team(Some(a)) != team(Some(b)) && (a == "free" || b == "free") {
            return Err("工作区的套餐与在线额度不一致，请重新授权并核对工作区。".into());
        }
    }
    usage
        .or(plan)
        .filter(|name| !name.is_empty())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "未核验到当前工作区套餐，已保留原记录。".into())
}
async fn read_workspaces(proxy: crate::codex_proxy::Mode, auth: &Tokens) -> Result<Value, String> {
    let zone = (chrono::Local::now().offset().utc_minus_local() / 60).to_string();
    read_account(
        proxy,
        auth,
        "accounts/check/v4-2023-04-27",
        &[("timezone_offset_min", &zone)],
    )
    .await
}

fn subscription_result(
    workspace: &str,
    accounts: &Value,
    details: &Value,
    at: u64,
) -> Option<crate::model::SubscriptionCheck> {
    let row = workspace_record(accounts, workspace).unwrap_or(&Value::Null);
    let entitlement = &row["entitlement"];
    let data = row.get("account").unwrap_or(row);
    let until =
        parse_expiry(&entitlement["expires_at"]).or_else(|| parse_expiry(&data["expires_at"]));
    let free = data["plan_type"]
        .as_str()
        .or_else(|| entitlement["subscription_plan"].as_str())
        .is_some_and(|plan| plan.eq_ignore_ascii_case("free"))
        && until.is_none_or(|end| end <= at);
    let detail = if ["account_id", "workspace_id", "chatgpt_account_id"]
        .iter()
        .any(|k| details[*k].as_str().is_some_and(|id| id != workspace))
    {
        None
    } else {
        parse_expiry(&details["active_until"]).or_else(|| parse_expiry(&details["expires_at"]))
    };
    let (source, until) = if free {
        ("free", None)
    } else if let Some(date) = detail {
        ("subscription", Some(date))
    } else {
        ("entitlement", Some(until?))
    };
    Some(crate::model::SubscriptionCheck {
        checked_at: at,
        source: source.into(),
        until,
    })
}

// Keep subscription requests off the login, quota and switching paths.
pub(crate) async fn query_subscription(
    proxy: crate::codex_proxy::Mode,
    raw: &[u8],
) -> Result<crate::model::SubscriptionCheck, String> {
    let doc: Auth = serde_json::from_slice(raw).map_err(|_| CHANGED)?;
    let auth = &doc.tokens;
    let workspace = auth.account_id.as_str();
    let accounts = match read_workspaces(proxy, auth).await {
        Ok(v) => v,
        Err(e) if e == REAUTH => return Err(e),
        Err(_) => Value::Null,
    };
    let fallback = subscription_result(workspace, &accounts, &Value::Null, now());
    if fallback.as_ref().is_some_and(|c| c.source == "free") {
        return Ok(fallback.unwrap());
    }
    let details = read_account(proxy, auth, "subscriptions", &[("account_id", workspace)])
        .await
        .unwrap_or(Value::Null);
    subscription_result(workspace, &accounts, &details, now())
        .ok_or_else(|| "未获取到工作区订阅日期，已保留原记录。".into())
}

fn session_matches_for_result(
    current: &Tokens,
    original: &Tokens,
    id: &Identity,
    succeeded: bool,
) -> bool {
    let exact = current.account_id == original.account_id
        && current.access_token == original.access_token
        && current.id_token == original.id_token;
    if exact {
        return true;
    }
    // Preserve #53: a stale 401/error from an older token must never pause a newer authorization.
    if !succeeded {
        return false;
    }
    identity(current).is_some_and(|cur| {
        cur.email.eq_ignore_ascii_case(&id.email)
            && cur.user_id == id.user_id
            && cur.workspace_id == id.workspace_id
    })
}

#[tauri::command]
pub async fn monitor_desktop(
    app: AppHandle,
    state: State<'_, AppState>,
    expected_account: Option<uuid::Uuid>,
    automatic: Option<bool>,
) -> Result<Option<Value>, String> {
    let _desktop = state.reserve_desktop()?;
    let (generation, proxy) = {
        let mut inner = state.guard()?;
        let generation = inner.generation;
        let settings = &inner.vault()?.book.settings;
        if !settings.desktop_monitor {
            return Ok(None);
        }
        (generation, settings.codex_proxy)
    };
    let Some(auth) = session() else {
        return Ok(None);
    };
    let mut id = identity(&auth).ok_or(CHANGED)?;
    let target = {
        let mut inner = state.guard()?;
        if inner.generation != generation {
            return Err(CHANGED.into());
        }
        let vault = inner.vault()?;
        let Some(row) = crate::desktop_account(&vault.book.accounts, &id)
            .ok()
            .flatten()
        else {
            return Ok(None);
        };
        row.info.id
    };
    if expected_account.is_some_and(|expected| expected != target) {
        return Ok(None);
    }
    if automatic == Some(true) {
        let allowed = crate::device_book::monitor::allowed(&state, generation, target)?;
        let mut inner = state.guard()?;
        if inner.generation != generation {
            return Err(CHANGED.into());
        }
        let verified = inner
            .verified_desktop
            .as_ref()
            .and_then(|v| v.account(generation))
            .filter(|id| *id == target);
        let vault = inner.vault()?;
        let exhausted = vault.book.settings.smart_monitor
            && verified.is_some()
            && crate::get_account(&vault.book.accounts, target)?
                .desktop
                .as_ref()
                .and_then(|o| o.quota.as_ref())
                .is_some_and(|q| {
                    q.windows.iter().any(|w| {
                        w.used_percent >= 100. && w.resets_at.is_some_and(|t| t > now() + 60)
                    })
                });
        if !allowed || exhausted {
            return Ok(Some(
                json!({"email":id.email,"userId":id.user_id,"verifiedAccount":verified,"waiting":!allowed}),
            ));
        }
    }
    // Do not make a foreground switch wait behind network polling.
    drop(_desktop);
    let result = usage_response(proxy, &auth).await;
    let Ok(_desktop) = state.desktop_job.try_lock() else {
        if automatic == Some(true) {
            return Ok(None);
        }
        return Err(CHANGED.into());
    };
    let current_session = session();
    let same_identity = current_session
        .as_ref()
        .and_then(identity)
        .is_some_and(|current| {
            current.email.eq_ignore_ascii_case(&id.email)
                && current.user_id == id.user_id
                && current.workspace_id == id.workspace_id
        });
    if !current_session
        .as_ref()
        .is_some_and(|s| session_matches_for_result(s, &auth, &id, result.is_ok()))
    {
        if !same_identity {
            if let Ok(mut inner) = state.guard() {
                inner.verified_desktop = None;
            }
        }
        return Err(CHANGED.into());
    }
    let mut inner = state.guard()?;
    if inner.generation != generation {
        return Err(CHANGED.into());
    }
    let vault = inner.vault()?;
    if !vault.book.settings.desktop_monitor
        || vault.book.settings.codex_proxy != proxy
        || !crate::desktop_account(&vault.book.accounts, &id)
            .ok()
            .flatten()
            .is_some_and(|r| r.info.id == target)
    {
        return Ok(None);
    }
    let v = match result {
        Ok(value) => value,
        Err(e) if e == REAUTH => {
            inner.monitor.pause(target);
            return Err(e);
        }
        Err(_) => return Err(FAILED.into()),
    };
    let time = now();
    let quota = measurement(&v, &id, time)?;
    let mut book = vault.book.clone();
    let row = crate::get_account_mut(&mut book.accounts, target)?;
    if row.observation().is_some_and(|old| old.checked_at > time) {
        return Ok(None);
    }
    if let Some(plan) = v["plan_type"].as_str() {
        id.plan = Some(plan.into());
    }
    let mut obs = codex::initial_observation(&id);
    obs.checked_at = time;
    obs.last_success_at = Some(time);
    obs.online_verified_at = Some(time);
    obs.quota = Some(quota);
    obs.subscription_until = subscription_until(&auth);
    crate::ownership::pin(row, &obs);
    row.record_desktop(obs);
    book.desktop_seen(vault, &state.path, target);
    vault.commit(&state.path, book)?;
    inner.monitor.resume(target);
    inner.verified_desktop = Some(VerifiedDesktop::new(generation, target));
    drop(inner);
    let _ = app.emit("personal-changed", ());
    Ok(Some(
        json!({"email":id.email,"userId":id.user_id,"verifiedAccount":target}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn team_login_must_match_the_selected_active_workspace() {
        let roster = json!({"accounts":{"one":{"account":{"account_id":"personal","plan_type":"free"}},"two":{"account":{"account_id":"team","plan_type":"business"}},"old":{"account":{"is_deactivated":true,"plan_type":"team"}}}});
        assert_eq!(
            confirmed_plan(&roster, "personal", Some("free")).unwrap(),
            "free"
        );
        assert_eq!(
            confirmed_plan(&roster, "team", Some("team")).unwrap(),
            "team"
        );
        assert!(confirmed_plan(&roster, "old", Some("team")).is_err());
        assert!(confirmed_plan(&roster, "missing", Some("team")).is_err());
        assert!(confirmed_plan(&roster, "personal", Some("team")).is_err());
        assert!(confirmed_plan(&Value::Null, "personal", Some("free")).is_err());
    }
    #[test]
    fn subscription_matches_the_workspace_and_prefers_subscription_records() {
        let data = json!({"accounts":{"other":{"entitlement":{"expires_at":1850000000}},"org":{"account":{"account_id":"a","plan_type":"plus"},"entitlement":{"expires_at":1900000000}}}});
        let sample = |details: Value| {
            subscription_result("a", &data, &details, 1800000000)
                .unwrap()
                .until
        };
        assert_eq!(sample(json!({"active_until":1910000000})), Some(1910000000));
        assert_eq!(
            sample(json!({"account_id":"other","active_until":1910000000})),
            Some(1900000000)
        );
        assert!(subscription_result("missing", &data, &Value::Null, 1800000000).is_none());
        let free = json!({"accounts":[{"account":{"id":"a","plan_type":"free"}}]});
        assert_eq!(
            subscription_result("a", &free, &Value::Null, 1800000000)
                .unwrap()
                .source,
            "free"
        );
    }
    #[test]
    fn subscription_is_never_derived_from_access_token_expiration() {
        for (date, expected) in [
            (Value::Null, None),
            (json!("2030-01-01T00:00:00Z"), Some(1893456000)),
            (json!(1893456000000_u64), Some(1893456000)),
        ] {
            let payload = json!({"exp":1999999999,"https://api.openai.com/auth":{"chatgpt_subscription_active_until":date}});
            let jwt = format!(
                "mock.{}.mock",
                data_encoding::BASE64URL_NOPAD.encode(payload.to_string().as_bytes())
            );
            let auth = Tokens {
                account_id: "fixture".into(),
                id_token: Zeroizing::new(jwt),
                access_token: Zeroizing::new(String::new()),
            };
            assert_eq!(subscription_until(&auth), expected)
        }
    }
    #[test]
    fn isolated_measurements_check_identity_and_windows() {
        let jwt = |v: Value| {
            Zeroizing::new(format!(
                "header.{}.sig",
                data_encoding::BASE64URL_NOPAD.encode(v.to_string().as_bytes())
            ))
        };
        let mut auth = Tokens {
            access_token: jwt(
                json!({"https://api.openai.com/auth":{"chatgpt_user_id":"user-123","chatgpt_account_id":"w"}}),
            ),
            id_token: jwt(json!({"email":"a@example.com"})),
            account_id: "w".into(),
        };
        let id = identity(&auth).unwrap();
        auth.account_id = "other".into();
        assert!(identity(&auth).is_none());
        let mut data = json!({"account_id":"w","user_id":"user-123","rate_limit":{"allowed":true,
            "primary_window":{"used_percent":20,"limit_window_seconds":18000,"reset_at":400},
            "secondary_window":{"used_percent":3,"limit_window_seconds":604800,"reset_after_seconds":401}}});
        assert!(check_usage_identity(&json!({"account_id":"w","user_id":"user-123"}), &id).is_ok());
        assert!(check_usage_identity(
            &json!({"account_id":"w","user_id":"user-123","email":"other@example.com"}),
            &id
        )
        .is_err());
        let q = measurement(&data, &id, 1).unwrap();
        assert_eq!(q.status, QuotaStatus::Available);
        assert_eq!(q.windows[0].duration_minutes, Some(300));
        assert_eq!(q.windows[1].duration_minutes, Some(10080));
        assert!(measurement(&data, &id, 410).is_err());
        data["user_id"] = json!("other");
        assert!(measurement(&data, &id, 1).is_err());
    }

    #[test]
    fn stale_error_never_matches_rotated_token_but_success_allows_same_identity() {
        let jwt = |v: Value| {
            Zeroizing::new(format!(
                "header.{}.sig",
                data_encoding::BASE64URL_NOPAD.encode(v.to_string().as_bytes())
            ))
        };
        let old_auth = Tokens {
            access_token: jwt(
                json!({"jti":"old","https://api.openai.com/auth":{"chatgpt_user_id":"user-123","chatgpt_account_id":"w"}}),
            ),
            id_token: jwt(json!({"email":"a@example.com","jti":"old"})),
            account_id: "w".into(),
        };
        let rotated_same = Tokens {
            access_token: jwt(
                json!({"jti":"new","https://api.openai.com/auth":{"chatgpt_user_id":"user-123","chatgpt_account_id":"w"}}),
            ),
            id_token: jwt(json!({"email":"a@example.com","jti":"new"})),
            account_id: "w".into(),
        };
        let other_account = Tokens {
            access_token: jwt(
                json!({"jti":"other","https://api.openai.com/auth":{"chatgpt_user_id":"user-999","chatgpt_account_id":"w"}}),
            ),
            id_token: jwt(json!({"email":"b@example.com","jti":"other"})),
            account_id: "w".into(),
        };
        let id = identity(&old_auth).unwrap();
        assert!(session_matches_for_result(&old_auth, &old_auth, &id, false));
        assert!(!session_matches_for_result(
            &rotated_same,
            &old_auth,
            &id,
            false
        ));
        assert!(session_matches_for_result(
            &rotated_same,
            &old_auth,
            &id,
            true
        ));
        assert!(!session_matches_for_result(
            &other_account,
            &old_auth,
            &id,
            true
        ));
    }
}
