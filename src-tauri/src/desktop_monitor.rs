//! Read-only desktop sampling. Never launch Codex, request a refresh, or save a token.
use crate::{
    codex::{self, Identity},
    model::now,
    quota::{shared_skydive, Quota, QuotaStatus, QuotaWindow, SkydiveQuota},
    upstream::AccountClient,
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
    auth_mode: Option<String>,
    #[serde(rename = "OPENAI_API_KEY")]
    key: Option<Zeroizing<String>>,
}
fn decode(raw: &[u8]) -> Option<Auth> {
    let doc: Auth = serde_json::from_slice(raw).ok()?;
    (doc.key.is_none() && doc.auth_mode.as_deref().is_none_or(|m| m == "chatgpt")).then_some(doc)
}
#[derive(Deserialize)]
struct Tokens {
    access_token: Zeroizing<String>,
    id_token: Zeroizing<String>,
    account_id: String,
}
pub(crate) fn claims(jwt: &str) -> Option<Value> {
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
    decode(&raw).map(|a| a.tokens)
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
fn measurement(
    v: &Value,
    source: Option<&Value>,
    id: &Identity,
    time: u64,
) -> Result<Quota, &'static str> {
    check_usage_identity(v, id)?;
    let limit = &v["rate_limit"];
    let mut windows = Vec::new();
    for w in [&limit["primary_window"], &limit["secondary_window"]] {
        if w.is_null() {
            continue;
        }
        let seconds = w["limit_window_seconds"]
            .as_u64()
            .filter(|s| *s > 0 && *s % 60 == 0)
            .ok_or(FAILED)?;
        let reset = w["reset_at"]
            .as_u64()
            .or_else(|| time.checked_add(w["reset_after_seconds"].as_u64()?))
            .filter(|t| *t > time)
            .ok_or(FAILED)?;
        windows.push(QuotaWindow {
            used_percent: w["used_percent"]
                .as_f64()
                .filter(|n| (0.0..=100.0).contains(n))
                .ok_or(FAILED)?,
            resets_at: Some(reset),
            duration_minutes: Some((seconds / 60).try_into().map_err(|_| FAILED)?),
        });
    }
    let extra = source
        .and_then(|s| skydive_measurement(s, id, time))
        .or_else(|| {
            let entry = v["additional_rate_limits"]
                .as_array()?
                .iter()
                .find(|item| {
                    ["limit_name", "metered_feature"].iter().any(|key| {
                        item[*key]
                            .as_str()
                            .is_some_and(|name| name.eq_ignore_ascii_case("skydive"))
                    })
                })?;
            skydive_windows(entry, time, true)
        });
    let status = if windows.is_empty() {
        // A workspace may have a trial but no included Codex windows.
        if extra.is_none() {
            return Err(FAILED);
        }
        QuotaStatus::Unknown
    } else if limit["limit_reached"] == true || windows.iter().any(|w| w.used_percent >= 100.0) {
        QuotaStatus::LimitReached
    } else if limit["allowed"] == false {
        QuotaStatus::WorkspaceLimited
    } else if limit["allowed"] == true {
        QuotaStatus::Available
    } else {
        return Err(FAILED);
    };
    Ok(Quota {
        skydive: extra.or_else(|| {
            shared_skydive(v["plan_type"].as_str().or(id.plan.as_deref()))
                .then_some(SkydiveQuota::Shared)
        }),
        windows,
        status,
        reset_cards: None,
        cards_checked_at: None,
        next_card_expiry: None,
        card_expiries: Vec::new(),
    })
}

fn skydive_measurement(v: &Value, id: &Identity, time: u64) -> Option<SkydiveQuota> {
    check_usage_identity(v, id).ok()?;
    skydive_windows(v, time, false)
}

fn skydive_windows(v: &Value, time: u64, named_bucket: bool) -> Option<SkydiveQuota> {
    let limit = &v["rate_limit"];
    let primary = &limit["primary_window"];
    let secondary = &limit["secondary_window"];
    let fields = [primary, secondary, limit, v];
    let trial_window = [primary, secondary].iter().any(|w| w["is_trial"] == true);
    let trial = trial_window || limit["is_trial"] == true || v["is_trial"] == true;
    let will_reset = fields.iter().find_map(|item| item["will_reset"].as_bool());
    // Some servers ignore source and return ordinary Codex limits. Never infer a
    // trial from a plan name, remaining percentage, or a weekly window alone.
    let source = v["source"].as_str().or(limit["source"].as_str());
    if source.is_some_and(|s| s != "skydive") || (!named_bucket && !trial && source.is_none()) {
        return None;
    }
    let mut windows = Vec::new();
    for w in [primary, secondary] {
        if w.is_null()
            || (trial_window && w["is_trial"] != true)
            || (trial && w["is_trial"] == false)
        {
            continue;
        }
        let used_percent = w["used_percent"]
            .as_f64()
            .filter(|n| (0.0..=100.0).contains(n))?;
        let reset = if !w["reset_at"].is_null() {
            Some(w["reset_at"].as_u64()?)
        } else if !w["reset_after_seconds"].is_null() {
            Some(time.checked_add(w["reset_after_seconds"].as_u64()?)?)
        } else {
            None
        };
        if reset.is_some_and(|at| at <= time || at > 253_402_300_799) {
            return None;
        }
        let duration_minutes = w["limit_window_seconds"]
            .as_u64()
            .filter(|s| *s != 0 && *s % 60 == 0)
            .and_then(|s| (s / 60).try_into().ok());
        windows.push(QuotaWindow {
            used_percent,
            duration_minutes,
            resets_at: reset,
        });
    }
    (!windows.is_empty()).then_some(SkydiveQuota::Separate {
        windows,
        trial,
        will_reset,
    })
}

async fn skydive_response(net: AccountClient<'_>, auth: &Tokens, id: &Identity) -> Option<Value> {
    if shared_skydive(id.plan.as_deref()) || matches!(id.plan.as_deref(), Some("free" | "go")) {
        return None;
    }
    // This optional read must never pause monitoring or invalidate the main login.
    tokio::time::timeout(
        std::time::Duration::from_secs(4),
        read_account(net, auth, "wham/usage", &[("source", "skydive")]),
    )
    .await
    .ok()?
    .ok()
}

pub(crate) fn file_identity(raw: &[u8]) -> Option<Identity> {
    let doc = decode(raw)?;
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

pub(crate) async fn sample_saved(
    net: AccountClient<'_>,
    raw: &[u8],
) -> Result<(Identity, crate::model::Observation), String> {
    let doc = decode(raw).ok_or(CHANGED)?;
    let id = identity(&doc.tokens).ok_or(CHANGED)?;
    sample_authorized(net, &doc.tokens, id).await
}

// Manual and scheduled samples follow exactly the same identity and quota rules.
// Interactive authorization alone may succeed without any quota windows.
async fn sample_authorized(
    net: AccountClient<'_>,
    tokens: &Tokens,
    id: Identity,
) -> Result<(Identity, crate::model::Observation), String> {
    // Don't start an optional request before the primary permission and owner checks.
    let result = usage_response(net, tokens).await?;
    check_usage_identity(&result, &id)?;
    let extra = skydive_response(net, tokens, &id).await;
    let (id, obs) = verified_observation(net, tokens, id, result, extra.as_ref(), false).await?;
    if obs.quota.is_none() {
        return Err(FAILED.into());
    }
    Ok((id, obs))
}

pub(crate) async fn preflight(
    net: AccountClient<'_>,
    raw: &[u8],
) -> Result<(Identity, crate::model::Observation), String> {
    verify_desktop(net, raw, false).await
}

pub(crate) async fn verify_desktop(
    net: AccountClient<'_>,
    raw: &[u8],
    check_team: bool,
) -> Result<(Identity, crate::model::Observation), String> {
    let doc = decode(raw).ok_or(CHANGED)?;
    let id = identity(&doc.tokens).ok_or(CHANGED)?;
    let value = usage_response(net, &doc.tokens).await?;
    verified_observation(net, &doc.tokens, id, value, None, check_team).await
}

async fn verified_observation(
    net: AccountClient<'_>,
    tokens: &Tokens,
    mut id: Identity,
    value: Value,
    extra: Option<&Value>,
    check_team: bool,
) -> Result<(Identity, crate::model::Observation), String> {
    // A work account may have no quota windows. Require the online identity,
    // but don't conflate absent quota data with an invalid session.
    check_usage_identity(&value, &id)?;
    if check_team {
        let roster = read_workspaces(net, tokens).await?;
        id.plan = Some(confirmed_plan(
            &roster,
            &tokens.account_id,
            value["plan_type"].as_str(),
        )?);
    } else if let Some(plan) = value["plan_type"].as_str() {
        id.plan = Some(plan.into());
    }
    let mut obs = codex::initial_observation(&id);
    obs.last_success_at = Some(obs.checked_at);
    obs.online_verified_at = Some(obs.checked_at);
    obs.quota = measurement(&value, extra, &id, obs.checked_at).ok();
    obs.subscription_until = subscription_until(tokens);
    Ok((id, obs))
}

async fn usage_response(net: AccountClient<'_>, auth: &Tokens) -> Result<Value, String> {
    read_account(net, auth, "wham/usage", &[]).await
}

pub(crate) const FORBIDDEN: &str =
    "上游拒绝访问（HTTP 403）。请在官方客户端核对权限，确认后再手动刷新额度。";
pub(crate) const GATEWAY: &str = "在线核对服务暂时不可用，已保留原授权。";
fn read_failure(status: u16, retry_after: bool) -> &'static str {
    match status {
        401 => REAUTH,
        403 => FORBIDDEN,
        429 => crate::upstream::WAIT,
        502..=504 if !retry_after => GATEWAY,
        _ => FAILED,
    }
}

async fn read_account(
    net: AccountClient<'_>,
    auth: &Tokens,
    route: &str,
    params: &[(&str, &str)],
) -> Result<Value, String> {
    // Only the Rust test binary ever sees this fixture. Keep the real session,
    // ownership, quota parsing, device report and team sync paths under test.
    #[cfg(test)]
    if std::env::var_os("ACCOUNT_DESK_PAIR_FIXTURE").is_some() {
        if auth.account_id != "pair-atlas" || route != "wham/usage" || !params.is_empty() {
            return Err(FAILED.into());
        }
        return Ok(json!({
            "account_id":"pair-atlas","user_id":"user_fixture_0",
            "email":"atlas@example.com","plan_type":"team",
            "rate_limit":{"allowed":true,
                "primary_window":{"used_percent":32,"limit_window_seconds":18000,"reset_after_seconds":8100},
                "secondary_window":{"used_percent":53,"limit_window_seconds":604800,"reset_after_seconds":259200}}
        }));
    }
    let client = net
        .proxy
        .client(reqwest::Client::builder())?
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|_| FAILED)?;
    let mut url = reqwest::Url::parse(&format!("https://chatgpt.com/backend-api/{route}"))
        .map_err(|_| FAILED)?;
    if !params.is_empty() {
        url.query_pairs_mut().extend_pairs(params.iter().copied());
    }
    let mut request = client.get(url);
    if params.contains(&("source", "skydive")) {
        request = request.header("x-openai-codex-pricing-chooser", "1");
    }
    let request = request
        .bearer_auth(auth.access_token.as_str())
        .header("ChatGPT-Account-Id", &auth.account_id);
    let mut response = net
        .send(request, |e| {
            if e.is_connect() || e.is_timeout() {
                CONNECTION_LOST
            } else {
                FAILED
            }
        })
        .await?;
    if !response.status().is_success() {
        return Err(read_failure(
            response.status().as_u16(),
            response
                .headers()
                .contains_key(reqwest::header::RETRY_AFTER),
        )
        .into());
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
async fn read_workspaces(net: AccountClient<'_>, auth: &Tokens) -> Result<Value, String> {
    let zone = (chrono::Local::now().offset().utc_minus_local() / 60).to_string();
    read_account(
        net,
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

// Missing optional metadata is recoverable. A refusal must stop this lookup.
fn optional_subscription_data(result: Result<Value, String>) -> Result<Value, String> {
    match result {
        Err(e) if matches!(e.as_str(), REAUTH | FORBIDDEN | crate::upstream::WAIT) => Err(e),
        Err(_) => Ok(Value::Null),
        Ok(value) => Ok(value),
    }
}

// Keep subscription requests off the login, quota and switching paths.
pub(crate) async fn query_subscription(
    net: AccountClient<'_>,
    raw: &[u8],
) -> Result<crate::model::SubscriptionCheck, String> {
    let doc = decode(raw).ok_or(CHANGED)?;
    let auth = &doc.tokens;
    let workspace = auth.account_id.as_str();
    let accounts = optional_subscription_data(read_workspaces(net, auth).await)?;
    let fallback = subscription_result(workspace, &accounts, &Value::Null, now());
    if fallback.as_ref().is_some_and(|c| c.source == "free") {
        return Ok(fallback.unwrap());
    }
    let details = optional_subscription_data(
        read_account(net, auth, "subscriptions", &[("account_id", workspace)]).await,
    )?;
    subscription_result(workspace, &accounts, &details, now())
        .ok_or_else(|| "未获取到工作区订阅日期，已保留原记录。".into())
}

#[tauri::command]
pub async fn monitor_desktop(
    app: AppHandle,
    state: State<'_, AppState>,
    expected_account: Option<uuid::Uuid>,
    automatic: Option<bool>,
) -> Result<Option<Value>, String> {
    let _desktop = state.desktop_job.try_lock().map_err(|_| CHANGED)?;
    let generation = {
        let mut inner = state.guard()?;
        let generation = inner.generation;
        let settings = &inner.vault()?.book.settings;
        if automatic == Some(true) && !settings.desktop_monitor {
            return Ok(None);
        }
        generation
    };
    let Some(auth) = session() else {
        return Ok(None);
    };
    let id = identity(&auth).ok_or(CHANGED)?;
    let (target, version, proxy, mut job) = {
        let mut inner = state.guard()?;
        if inner.generation != generation {
            return Err(CHANGED.into());
        }
        let vault = inner.vault()?;
        let Some(row) = crate::desktop_account(&vault.book.accounts, &id)? else {
            return Ok(None);
        };
        if expected_account.is_some_and(|expected| expected != row.info.id) {
            return Ok(None);
        }
        crate::device_book::guard_desktop(vault, &state.path, row.info.id)?;
        let proxy = crate::codex_proxy::ProxyPlan::resolve(&vault.book, row.info.id)?;
        // Reserve under the same lock as route selection, before a routing edit can commit.
        let job = state
            .codex_jobs
            .start(crate::CodexJob::Refresh(row.info.id))?;
        (row.info.id, vault.edit_version(row)?, proxy, job)
    };
    let net = state.upstream_limits.account(target, &proxy);
    let delayed = net.check().is_err();
    if automatic == Some(true) || delayed {
        let allowed = !delayed && crate::device_book::monitor::allowed(&state, generation, target)?;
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
                    !q.skydive_needs_poll(now())
                        && q.windows.iter().any(|w| {
                            w.used_percent >= 100. && w.resets_at.is_some_and(|t| t > now() + 60)
                        })
                });
        if delayed {
            return Ok(Some(json!({"email":id.email,"userId":id.user_id,
                "verifiedAccount":verified,"waiting":true,"quotaError":crate::upstream::WAIT})));
        }
        if !allowed || exhausted {
            return Ok(Some(
                json!({"email":id.email,"userId":id.user_id,"verifiedAccount":verified,"waiting":!allowed}),
            ));
        }
    }
    // Do not make a foreground switch wait behind network polling.
    drop(_desktop);
    let deferred =
        json!({"email":id.email,"userId":id.user_id,"verifiedAccount":null,"waiting":true});
    let Some(result) = job.read(sample_authorized(net, &auth, id)).await else {
        return Ok(Some(deferred));
    };
    let _desktop = state.desktop_job.try_lock().map_err(|_| CHANGED)?;
    if automatic == Some(true) && !crate::device_book::monitor::allowed(&state, generation, target)?
    {
        return Ok(None);
    }
    if !session().is_some_and(|s| {
        s.account_id == auth.account_id
            && s.access_token == auth.access_token
            && s.id_token == auth.id_token
    }) {
        return Err(CHANGED.into());
    }
    let id = {
        let mut inner = state.guard()?;
        if inner.generation != generation {
            return Err(CHANGED.into());
        }
        let vault = inner.vault()?;
        let changed = proxy.check_current(&vault.book, target).is_err();
        if (automatic == Some(true) && !vault.book.settings.desktop_monitor) || changed {
            return Ok(None);
        }
        let row = crate::get_account(&vault.book.accounts, target)?;
        vault.check_edit_version(row, Some(&version))?;
        crate::device_book::guard_desktop(vault, &state.path, target)?;
        let (id, obs) = match result {
            Ok(value) => value,
            Err(e) => {
                inner.monitor.on_refusal(target, &e);
                if e != crate::upstream::WAIT {
                    inner.verified_desktop = None;
                }
                drop(inner);
                let _ = app.emit("personal-changed", ());
                return Err(e);
            }
        };
        if !crate::desktop_account(&vault.book.accounts, &id)?.is_some_and(|r| r.info.id == target)
        {
            return Ok(None);
        }
        obs.quota.as_ref().ok_or(FAILED)?;
        let mut book = vault.book.clone();
        let row = crate::get_account_mut(&mut book.accounts, target)?;
        if row
            .desktop
            .as_ref()
            .is_some_and(|old| old.checked_at > obs.checked_at)
        {
            return Ok(None);
        }
        crate::ownership::pin(row, &obs);
        row.record_desktop(obs);
        book.desktop_seen(vault, &state.path, target);
        vault.commit(&state.path, book)?;
        inner.monitor.resume(target);
        inner.verified_desktop = Some(VerifiedDesktop::new(generation, target));
        if automatic == Some(false) {
            crate::device_book::monitor::manual(&mut inner, &state.path, target);
        }
        id
    };
    drop(_desktop);
    drop(job);
    crate::health::verified(&state, generation, target);
    let _ = app.emit("personal-changed", ());
    // The committed observation is the durable source for the team's
    // coalesced sync. Manual verification never waits for a network round.
    let inner = state.guard()?;
    if !inner
        .verified_desktop
        .as_ref()
        .is_some_and(|v| v.account(inner.generation) == Some(target))
        || inner.generation != generation
    {
        return Err(CHANGED.into());
    }
    Ok(Some(
        json!({"email":id.email,"userId":id.user_id,"verifiedAccount":target}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_auth_denial_invalidates_login_and_explicit_backoff_is_respected() {
        for status in 300..600 {
            for delay in [false, true] {
                let reason = read_failure(status, delay);
                assert_eq!(reason == REAUTH, status == 401);
                assert_eq!(reason == GATEWAY, !delay && (502..=504).contains(&status));
            }
        }
    }
    #[test]
    fn subscription_never_falls_through_after_a_refusal() {
        for reason in [REAUTH, FORBIDDEN, crate::upstream::WAIT] {
            assert_eq!(
                optional_subscription_data(Err(reason.into())).unwrap_err(),
                reason
            );
        }
        assert_eq!(
            optional_subscription_data(Err(FAILED.into())).unwrap(),
            Value::Null
        );
        assert_eq!(read_failure(403, false), FORBIDDEN);
    }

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
    fn skydive_trial_is_scoped_to_the_verified_workspace() {
        let id = Identity {
            email: "a@example.com".into(),
            user_id: Some("u".into()),
            workspace_id: Some("w".into()),
            plan: Some("plus".into()),
        };
        let main = json!({"account_id":"w","user_id":"u","rate_limit":{"allowed":false,"limit_reached":true,
            "primary_window":{"used_percent":100,"limit_window_seconds":18000,"reset_at":500}}});
        assert!(skydive_measurement(&main, &id, 1).is_none());
        let mut named = main.clone();
        named["additional_rate_limits"] = json!([
            {"limit_name":"other","rate_limit":{"primary_window":{"used_percent":0}}},
            {"metered_feature":"skydive","rate_limit":{"primary_window":{"used_percent":30}}}
        ]);
        let named = measurement(&named, None, &id, 1).unwrap();
        assert_eq!(
            serde_json::to_value(named).unwrap()["skydive"]["windows"][0]["usedPercent"],
            30.0
        );
        let mut source = json!({"account_id":"w","user_id":"u","rate_limit":{
            "primary_window":{"used_percent":24.5,"limit_window_seconds":604800,"is_trial":true,"will_reset":false,"reset_after_seconds":300}}});
        let quota = measurement(&main, Some(&source), &id, 1).unwrap();
        let empty = json!({"account_id":"w","user_id":"u"});
        let trial_only = measurement(&empty, Some(&source), &id, 1).unwrap();
        assert_eq!(trial_only.status, QuotaStatus::Unknown);
        assert!(trial_only.windows.is_empty() && trial_only.skydive_needs_poll(1));
        assert!(measurement(&empty, None, &id, 1).is_err());
        assert!(quota.skydive_needs_poll(2));
        assert!(!quota.skydive_needs_poll(301));
        assert_eq!(quota.status, QuotaStatus::LimitReached);
        assert_eq!(quota.windows.len(), 1);
        assert_eq!(
            serde_json::to_value(&quota).unwrap()["skydive"],
            json!({
                "kind":"separate","trial":true,"willReset":false,
                "windows":[{"durationMinutes":10080,"usedPercent":24.5,"resetsAt":301}]
            })
        );
        source["account_id"] = json!("other");
        let unchanged = measurement(&main, Some(&source), &id, 1).unwrap();
        assert!(unchanged.skydive.is_none());
        assert_eq!(unchanged.status, QuotaStatus::LimitReached);
        assert!(skydive_measurement(&source, &id, 1).is_none());
        source["account_id"] = json!("w");
        source["user_id"] = json!("other");
        assert!(skydive_measurement(&source, &id, 1).is_none());
        source["user_id"] = json!("u");
        source["rate_limit"]["primary_window"]["used_percent"] = json!(101);
        assert!(skydive_measurement(&source, &id, 1).is_none());
        source["rate_limit"]["primary_window"]["used_percent"] = json!(0);
        source["rate_limit"]["primary_window"]["reset_after_seconds"] = Value::Null;
        assert!(skydive_measurement(&source, &id, 1).is_some());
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
        let mut doc = json!({"tokens":{"account_id":"w","access_token":auth.access_token.as_str(),"id_token":auth.id_token.as_str()}});
        assert!(file_identity(doc.to_string().as_bytes()).is_some());
        doc["auth_mode"] = json!("apikey");
        assert!(file_identity(doc.to_string().as_bytes()).is_none());
        doc["auth_mode"] = json!("chatgpt");
        doc["OPENAI_API_KEY"] = json!("synthetic");
        assert!(file_identity(doc.to_string().as_bytes()).is_none());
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
        let q = measurement(&data, None, &id, 1).unwrap();
        assert_eq!(q.status, QuotaStatus::Available);
        assert_eq!(q.windows[0].duration_minutes, Some(300));
        assert_eq!(q.windows[1].duration_minutes, Some(10080));
        assert!(measurement(&data, None, &id, 410).is_err());
        data["user_id"] = json!("other");
        assert!(measurement(&data, None, &id, 1).is_err());
    }
}
