use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInfo {
    pub team_id: String,
    pub team_name: String,
    pub user_id: String,
    pub user_name: String,
    pub protocol_version: u32,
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
pub struct AccountView {
    pub remote_id: String,
    pub label: String,
    pub plan: String,
    pub owner: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub latest: Option<ObservationView>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAccountRequest {
    pub remote_id: String,
    pub label: String,
    pub plan: String,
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
