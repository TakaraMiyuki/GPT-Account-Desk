use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 2;
pub const MAX_ACCOUNT_LABEL: usize = 80;
pub const MAX_PLAN: usize = 60;
pub const MAX_OBSERVATIONS: usize = 500;
pub const MAX_QUOTA_WINDOWS: usize = 8;
pub const MAX_RESET_CARDS: u32 = 10_000;
pub const MAX_CARD_EXPIRIES: usize = 100;
pub const MAX_TIMESTAMP: i64 = 253_402_300_799;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInfo {
    #[serde(default)]
    pub workspace: Value,
    pub team_id: String,
    pub team_name: String,
    pub user_id: String,
    pub user_name: String,
    pub protocol_version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub usage: Vec<UsageMark>,
    #[serde(default)]
    pub event_floor: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageMark {
    pub user_id: String,
    pub user_name: String,
    pub account_id: String,
    pub marked_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    pub used_percent: f64,
    pub duration_minutes: Option<u32>,
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    pub windows: Vec<QuotaWindow>,
    pub reset_cards: Option<u32>,
    pub next_card_expiry: Option<i64>,
    #[serde(default)]
    pub card_expiries: Vec<i64>,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservationView {
    pub observed_at: i64,
    pub plan: String,
    pub availability: String,
    pub state: String,
    pub quota: Option<Quota>,
    pub online_verified_at: Option<i64>,
    pub source_user: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretEnvelope {
    pub nonce: String,
    pub ciphertext: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub remote_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_ids: Vec<String>,
    pub label: String,
    pub plan: String,
    pub owner: String,
    #[serde(default)]
    pub can_delete: bool,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_key: Option<String>,
    #[serde(default)]
    pub has_secret: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<SecretEnvelope>,
    pub latest: Option<ObservationView>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateAccountRequest {
    pub remote_id: String,
    pub label: String,
    pub plan: String,
    #[serde(default)]
    pub identity_key: Option<String>,
    #[serde(default)]
    pub key_version: Option<u32>,
    #[serde(default)]
    pub secret: Option<SecretEnvelope>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateProfileRequest {
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateAccountRequest {
    pub label: Option<String>,
    pub plan: Option<String>,
    #[serde(default)]
    pub base_revision: Option<u64>,
    #[serde(default)]
    pub identity_key: Option<String>,
    #[serde(default)]
    pub key_version: Option<u32>,
    #[serde(default)]
    pub secret: Option<SecretEnvelope>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationUpload {
    pub account_id: String,
    pub observed_at: i64,
    pub plan: String,
    pub availability: String,
    pub state: String,
    pub quota: Option<Quota>,
    pub online_verified_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationBatch {
    pub observations: Vec<ObservationUpload>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventView {
    pub id: i64,
    pub kind: String,
    pub account_id: Option<String>,
    pub payload: Value,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthView {
    pub status: String,
    pub version: String,
    pub protocol_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database_version: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiErrorBody {
    pub error: ApiErrorDetail,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiErrorDetail {
    pub code: String,
    pub message: String,
}

pub fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn validate_remote_id(value: &str) -> Result<(), &'static str> {
    uuid::Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| "remoteId 必须是 UUID")
}

pub fn validate_identity_key(value: &str) -> Result<(), &'static str> {
    if !(16..=128).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("identityKey 必须是 16-128 位十六进制字符串");
    }
    Ok(())
}

pub fn validate_key_version(value: u32) -> Result<(), &'static str> {
    if !(1..=1_000_000).contains(&value) {
        return Err("keyVersion 超出范围");
    }
    Ok(())
}

pub fn validate_user_name(value: &str) -> Result<String, &'static str> {
    let name = value.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err("显示名需为 1-40 个字符且不能包含控制字符");
    }
    Ok(name.to_owned())
}

pub fn validate_label(value: &str) -> Result<String, &'static str> {
    let label = value.trim();
    if label.is_empty()
        || label.chars().count() > MAX_ACCOUNT_LABEL
        || label.chars().any(char::is_control)
    {
        return Err("label 必须为 1-80 个可打印字符");
    }
    Ok(label.to_owned())
}

pub fn validate_plan(value: &str) -> Result<String, &'static str> {
    let plan = value.trim();
    if plan.is_empty() || plan.chars().count() > MAX_PLAN || plan.chars().any(char::is_control) {
        return Err("plan 必须为 1-60 个可打印字符");
    }
    Ok(plan.to_owned())
}

pub fn validate_availability(value: &str) -> Result<(), &'static str> {
    if matches!(value, "unchecked" | "available" | "unavailable") {
        Ok(())
    } else {
        Err("availability 无效")
    }
}

pub fn validate_state(value: &str) -> Result<(), &'static str> {
    if matches!(
        value,
        "connected" | "reauth" | "unreachable" | "identityMismatch"
    ) {
        Ok(())
    } else {
        Err("state 无效")
    }
}

pub fn validate_quota(quota: &Quota) -> Result<(), &'static str> {
    if quota.windows.len() > MAX_QUOTA_WINDOWS {
        return Err("额度窗口过多");
    }
    for window in &quota.windows {
        if !window.used_percent.is_finite() || !(0.0..=100.0).contains(&window.used_percent) {
            return Err("usedPercent 必须在 0-100 之间");
        }
        if window.duration_minutes == Some(0) {
            return Err("durationMinutes 必须大于 0");
        }
        if let Some(at) = window.resets_at {
            if !(1..=MAX_TIMESTAMP).contains(&at) {
                return Err("resetsAt 超出范围");
            }
        }
    }
    if quota
        .reset_cards
        .is_some_and(|cards| cards > MAX_RESET_CARDS)
    {
        return Err("resetCards 超出范围");
    }
    if let Some(at) = quota.next_card_expiry {
        if !(1..=MAX_TIMESTAMP).contains(&at) {
            return Err("nextCardExpiry 超出范围");
        }
    }
    if quota.card_expiries.len() > MAX_CARD_EXPIRIES {
        return Err("cardExpiries 过多");
    }
    if quota
        .card_expiries
        .iter()
        .any(|at| !(1..=MAX_TIMESTAMP).contains(at))
    {
        return Err("cardExpiries 超出范围");
    }
    if !matches!(
        quota.status.as_str(),
        "available" | "limitReached" | "workspaceLimited" | "unknown"
    ) {
        return Err("quota.status 无效");
    }
    Ok(())
}

pub fn validate_observation(upload: &ObservationUpload, now: i64) -> Result<(), &'static str> {
    validate_remote_id(&upload.account_id)?;
    if upload.observed_at <= 0 || upload.observed_at > now.saturating_add(300) {
        return Err("observedAt 超出允许范围");
    }
    validate_plan(&upload.plan)?;
    validate_availability(&upload.availability)?;
    validate_state(&upload.state)?;
    if let Some(at) = upload.online_verified_at {
        if !(1..=MAX_TIMESTAMP).contains(&at) {
            return Err("onlineVerifiedAt 超出范围");
        }
    }
    if let Some(quota) = &upload.quota {
        validate_quota(quota)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quota() -> Quota {
        Quota {
            windows: vec![QuotaWindow {
                used_percent: 42.0,
                duration_minutes: Some(300),
                resets_at: Some(1_700_000_000),
            }],
            reset_cards: Some(1),
            next_card_expiry: Some(1_700_000_000),
            card_expiries: vec![1_700_000_000],
            status: "available".into(),
        }
    }

    #[test]
    fn validates_observations() {
        let upload = ObservationUpload {
            account_id: "00000000-0000-4000-8000-000000000001".into(),
            observed_at: 1_700_000_000,
            plan: "plus".into(),
            availability: "available".into(),
            state: "connected".into(),
            quota: Some(quota()),
            online_verified_at: Some(1_700_000_000),
        };
        assert!(validate_observation(&upload, 1_700_000_100).is_ok());
        assert!(validate_observation(&upload, 1_600_000_000).is_err());
    }

    #[test]
    fn rejects_unknown_observation_fields() {
        let value = serde_json::json!({
            "accountId": "00000000-0000-4000-8000-000000000001",
            "observedAt": 1,
            "plan": "plus",
            "availability": "available",
            "state": "connected",
            "quota": null,
            "onlineVerifiedAt": null,
            "password": "must-not-cross-the-wire"
        });
        assert!(serde_json::from_value::<ObservationUpload>(value).is_err());
    }

    #[test]
    fn validates_quota_bounds() {
        let mut bad = quota();
        bad.windows[0].used_percent = 101.0;
        assert!(validate_quota(&bad).is_err());
        let mut bad = quota();
        bad.card_expiries = vec![0];
        assert!(validate_quota(&bad).is_err());
    }
}
