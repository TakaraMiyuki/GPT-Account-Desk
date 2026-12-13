use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 2;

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

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProfileRequest {
    pub name: String,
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
    #[serde(default)]
    pub key_version: Option<u32>,
    #[serde(default)]
    pub identity_key: Option<String>,
    #[serde(default)]
    pub has_secret: bool,
    #[serde(default)]
    pub secret: Option<SecretEnvelope>,
    pub latest: Option<ObservationView>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservationUpload {
    pub account_id: String,
    pub observed_at: i64,
    pub plan: String,
    pub availability: String,
    pub state: String,
    pub quota: Option<Quota>,
    pub online_verified_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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
