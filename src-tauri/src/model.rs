use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Plan {
    Unknown,
    Free,
    Go,
    Plus,
    Team,
    Pro,
    Pro100,
    Pro200,
    Pro500,
    Business,
    Enterprise,
    Edu,
    Other,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Availability {
    Unchecked,
    Available,
    Unavailable,
    Frozen,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Rebind {
    #[serde(alias = "unknown", alias = "pending")]
    Unchanged,
    Changed,
    Native,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TwoFactor {
    Unknown,
    None,
    Authenticator,
    Other,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionState {
    Connected,
    Reauth,
    Unreachable,
    IdentityMismatch,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionCheck {
    pub checked_at: u64,
    pub until: Option<u64>,
    pub source: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamSubscription {
    pub device: Uuid,
    pub scope: String,
    pub check: SubscriptionCheck,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_check: Option<SubscriptionCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_until: Option<u64>,
    pub state: ConnectionState,
    pub checked_at: u64,
    pub last_success_at: Option<u64>,
    pub online_verified_at: Option<u64>,
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub identity_unverified: bool,
    pub plan: Option<String>,
    pub detail: Option<String>,
    #[serde(default)]
    pub quota: Option<crate::quota::Quota>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub profile: Uuid,
    pub email: String,
    // Paired with the owning account ID and profile in the encrypted book.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_disconnect: Option<Uuid>,
    pub observation: Observation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::usage::AccountUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quota_history: Vec<crate::quota::QuotaSample>,
}

// Only explicit actions on an already shared row create this marker.
// A restore must survive a later sync from an offline or older client.
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub struct TeamArchive {
    pub revision: u64,
    pub change: Uuid,
    pub book: Uuid,
    pub archived_at: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    pub id: Uuid,
    pub number: String,
    pub email: String,
    pub previous_email: String,
    pub plan: Plan,
    pub availability: Availability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freeze_until: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_since: Option<u64>,
    #[serde(default)]
    pub review_confirmed: bool,
    pub rebind: Rebind,
    pub rebind_date: String,
    #[serde(default)]
    pub renewal_date: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subscription_purchase_date: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subscription_purchase_time: String,
    pub two_factor: TwoFactor,
    pub notes: String,
    pub tags: Vec<String>,
    pub verified_at: Option<u64>,
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracked_quota: Option<crate::quota::QuotaConsumption>,
    // Team-sync copy of the latest fingerprint result, kept inside AccountInfo
    // so older clients ignore it instead of rejecting the wire payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_fingerprint: Option<crate::fingerprint::FingerprintRecord>,
    // Wire-only, like team_fingerprint. A peer's check never grants local access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_subscription: Option<TeamSubscription>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_archive: Option<TeamArchive>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    #[serde(flatten)]
    pub info: AccountInfo,
    pub password: Zeroizing<String>,
    pub totp: Zeroizing<String>,
    pub link: Option<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop: Option<Observation>,
    // Local-only anchor for historical usage. Never inferred from team marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<crate::ownership::Owner>,
    // Local reset pairs used to identify requests even after the short
    // quota chart rolls over. Kept under the original encrypted field name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desktop_windows: Vec<(u64, u64)>,
    // Verified weekly-only Codex readings. Keep these distinct from exact pairs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desktop_weeks: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<crate::fingerprint::FingerprintRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fingerprint_history: Vec<crate::fingerprint::FingerprintRecord>,
}

impl Availability {
    pub fn freeze_deadline(self, deadline: Option<u64>, time: u64) -> Result<Option<u64>, String> {
        if self != Self::Frozen {
            return Ok(None);
        }
        if deadline.is_some_and(|end| end <= time || end > 253_402_300_799) {
            return Err("请选择未来的冻结提醒时间。".into());
        }
        Ok(deadline)
    }

    pub fn blocked(self) -> bool {
        matches!(self, Self::Unavailable | Self::Frozen)
    }
    pub fn unavailable_since(self, previous: Option<&AccountInfo>, time: u64) -> Option<u64> {
        if !self.blocked() {
            return None;
        }
        Some(
            previous
                .filter(|row| row.availability.blocked())
                .map_or(time, |row| {
                    // Older records have no dedicated disable timestamp.
                    row.unavailable_since
                        .or(row.verified_at)
                        .unwrap_or(row.updated_at)
                }),
        )
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub lock_minutes: u16,
    pub review_days: u16,
    pub auto_refresh_minutes: u16,
    #[serde(default = "monitor_default")]
    pub desktop_monitor: bool,
    #[serde(default = "monitor_default")]
    pub cooperative_monitor: bool,
    #[serde(default = "monitor_default")]
    pub smart_monitor: bool,
    // Missing/null preserves prior behavior. An empty set means no targets.
    #[serde(default)]
    pub auto_refresh_accounts: Option<std::collections::BTreeSet<Uuid>>,
    #[serde(default)]
    pub codex_proxy: crate::codex_proxy::Mode,
    #[serde(default = "default_browser_setting")]
    pub browser: String,
}

fn monitor_default() -> bool {
    true
}
fn default_browser_setting() -> String {
    "system".into()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lock_minutes: 5,
            review_days: 30,
            auto_refresh_minutes: 0,
            desktop_monitor: true,
            cooperative_monitor: true,
            smart_monitor: true,
            auto_refresh_accounts: None,
            codex_proxy: Default::default(),
            browser: default_browser_setting(),
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct AccountFilters {
    pub query: String,
    pub plan: String,
    pub availability: String,
    pub availabilities: Option<Vec<Availability>>,
    pub rebind: String,
    pub tag: String,
    pub connection: String,
    pub extra_filters: bool,
    pub detailed: Option<DetailedFilters>,
    pub review_detailed: Option<DetailedFilters>,
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct DetailedFilters {
    pub plans: Option<Vec<Plan>>,
    pub plan_groups: Option<Vec<Plan>>,
    pub availabilities: Option<Vec<Availability>>,
    pub statuses: Option<Vec<String>>,
    pub rebinds: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub connections: Option<Vec<String>>,
    pub fingerprints: Option<Vec<String>>,
}

// The vault predates the UI's 0 = off convention. Keep a valid fallback
// for 2.1.0 readers, which reject intervals other than 0/15/30/60.
mod vault_settings {
    use super::Settings;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Stored {
        #[serde(flatten)]
        settings: Settings,
        #[serde(default)]
        codex_refresh_minutes: Option<u16>,
    }

    pub fn serialize<S: Serializer>(settings: &Settings, s: S) -> Result<S::Ok, S::Error> {
        let minutes = settings.auto_refresh_minutes;
        Stored {
            settings: Settings {
                auto_refresh_minutes: match minutes {
                    5 => 0,
                    10 => 15,
                    _ => 60,
                },
                ..settings.clone()
            },
            codex_refresh_minutes: Some(minutes),
        }
        .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Settings, D::Error> {
        let stored = Stored::deserialize(d)?;
        let mut settings = stored.settings;
        settings.auto_refresh_minutes = match stored.codex_refresh_minutes {
            Some(minutes) => minutes,
            None => match settings.auto_refresh_minutes {
                0 => 5,
                15 | 30 | 60 => 10,
                _ => return Err(serde::de::Error::custom("invalid legacy refresh interval")),
            },
        };
        Ok(settings)
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Book {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tag_presets: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub history: std::collections::BTreeMap<Uuid, Vec<crate::account_activity::Event>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_desktop: Option<Uuid>,
    // Only a local commit can select a restored ledger file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ledger_revision: Option<Uuid>,
    pub accounts: Vec<Account>,
    // Intermediate addresses disappear from the two visible email fields.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub retired_email_hashes: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub manual_order: bool,
    #[serde(default)]
    pub has_custom_order: bool,
    #[serde(with = "vault_settings")]
    pub settings: Settings,
    #[serde(default)]
    pub account_filters: AccountFilters,
    // Per-vault canvas layout. Team account records and credentials stay separate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_layout: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage_sources: Vec<crate::usage::Source>,
    #[serde(default)]
    pub default_usage_disabled: bool,
    // Local-only fixed outbound proxy per account. Never synced to the team
    // and never accepted through save_settings, so credentials stay in the vault.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub account_egress: std::collections::BTreeMap<Uuid, crate::codex_proxy::AccountEgress>,
    // Original default-window installation id, kept so accounts without a
    // main-window identity restore it when the default client switches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_installation_id: Option<String>,
    // Per-account main-window identity assignments. Local only.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub account_identity: std::collections::BTreeMap<Uuid, crate::identity::AccountIdentity>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView<'a> {
    #[serde(flatten)]
    pub info: &'a AccountInfo,
    pub has_password: bool,
    pub has_totp: bool,
    pub archived_at: Option<u64>,
    pub archive_reason: Option<&'a str>,
    pub observed: Option<&'a Observation>,
    pub observed_on_desktop: bool,
    pub linked_email: Option<&'a str>,
    pub link_profile: Option<Uuid>,
    pub pending_disconnect: Option<Uuid>,
    pub quota_history: &'a [crate::quota::QuotaSample],
    pub quota_consumption: Option<crate::quota::QuotaConsumption>,
    pub fingerprint: Option<&'a crate::fingerprint::FingerprintRecord>,
    pub fingerprint_history: &'a [crate::fingerprint::FingerprintRecord],
}

pub fn team_plan(plan: Option<&str>) -> bool {
    matches!(
        plan.unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "team" | "business" | "self_serve_business_prolite" | "self_serve_business_usage_based"
    )
}

impl AccountInfo {
    /// Match the plan groups shown by the client. A missing or unrecognised
    /// value must never erase the last known subscription.
    pub fn remember_verified_plan(&mut self, observation: &Observation) {
        if !matches!(observation.state, ConnectionState::Connected)
            || observation.identity_unverified
            || observation.user_id.is_none()
            || observation.online_verified_at.is_none()
            || !observation
                .email
                .as_deref()
                .is_some_and(|email| email.eq_ignore_ascii_case(&self.email))
        {
            return;
        }
        let Some(name) = &observation.plan else {
            return;
        };
        let plan = match name.trim().to_ascii_lowercase().as_str() {
            "free" => Plan::Free,
            "go" => Plan::Go,
            "plus" => Plan::Plus,
            "team" => Plan::Team,
            "prolite" | "pro100" => Plan::Pro100,
            "pro" | "pro200" => Plan::Pro200,
            "promax" | "pro500" => Plan::Pro500,
            "business" | "self_serve_business_prolite" | "self_serve_business_usage_based" => {
                Plan::Business
            }
            "enterprise" | "ent26" | "enterprise_cbp_automation" | "enterprise_cbp_usage_based" => {
                Plan::Enterprise
            }
            "edu" | "edu_plus" | "edu_pro" => Plan::Edu,
            "sci" | "sci_plus" => Plan::Other,
            _ => return,
        };
        if self.plan != plan {
            self.plan = plan;
            self.updated_at = now();
        }
    }
}

impl Account {
    pub fn set_archived(&mut self, archived: bool, reason: Option<String>) -> Result<bool, String> {
        if self.archived_at.is_some() == archived {
            return Ok(false);
        }
        let reason = if archived {
            let text = reason.as_deref().unwrap_or_default().trim();
            if text.chars().count() > 160 || text.chars().any(char::is_control) {
                return Err("归档原因限 160 字，请勿使用换行符。".into());
            }
            (!text.is_empty()).then(|| text.to_owned())
        } else {
            None
        };
        self.archive_reason = reason;
        self.archived_at = archived.then(crate::now);
        Ok(true)
    }

    pub fn pending_disconnect(&self) -> Option<Uuid> {
        self.link.as_ref()?.pending_disconnect
    }

    pub fn require_stable_link(&self) -> Result<(), String> {
        if self.pending_disconnect().is_some() {
            return Err("此账号的断开操作尚未完成，请先在详情中核对。".into());
        }
        Ok(())
    }

    pub fn is_manually_unavailable(&self) -> bool {
        self.info.availability.blocked()
    }

    pub fn observation(&self) -> Option<&Observation> {
        if self.pending_disconnect().is_some() {
            return None;
        }
        let managed = self.link.as_ref().map(|link| &link.observation);
        let desktop = self.desktop.as_ref().filter(|value| {
            value
                .email
                .as_deref()
                .is_some_and(|email| email.eq_ignore_ascii_case(&self.info.email))
        });
        match (managed, desktop) {
            (Some(link), Some(local))
                if !matches!(
                    link.state,
                    ConnectionState::IdentityMismatch | ConnectionState::Reauth
                ) && local.online_verified_at > link.online_verified_at
                    && local.checked_at >= link.checked_at =>
            {
                Some(local)
            }
            _ => managed.or(desktop),
        }
    }

    // Only a rejected CLI known to belong to this record may be ignored.
    // Desktop identity and workspace still require independent validation.
    pub fn pinned_expired_cli(&self) -> bool {
        self.link.as_ref().is_some_and(|link| {
            matches!(link.observation.state, ConnectionState::Reauth)
                && !link.email.trim().is_empty()
                && (link.email.eq_ignore_ascii_case(&self.info.email)
                    || link.email.eq_ignore_ascii_case(&self.info.previous_email))
        }) && self.owner.as_ref().is_some_and(|owner| {
            !owner.user_id.trim().is_empty()
                && owner
                    .workspace_id
                    .as_deref()
                    .is_some_and(|w| !w.trim().is_empty())
        })
    }

    // An expired CLI or a verified link to the previous address can be stale.
    // Only override the displayed sample. Never authorize the CLI with it.
    pub fn desktop_over_stale_cli(&self, current: bool, saved: bool) -> Option<&Observation> {
        if !current && !saved {
            return None;
        }
        let link = self.link.as_ref()?;
        let local = self.desktop.as_ref()?;
        let owner = self.owner.as_ref()?;
        let cli = &link.observation;
        let previous = matches!(cli.state, ConnectionState::Connected)
            && !link.email.trim().is_empty()
            && link.email.eq_ignore_ascii_case(&self.info.previous_email)
            && !link.email.eq_ignore_ascii_case(&self.info.email)
            && !cli.identity_unverified
            && cli.email.as_deref()?.eq_ignore_ascii_case(&link.email)
            && !owner.user_id.trim().is_empty()
            && cli.user_id.as_ref()? == &owner.user_id
            && !owner.workspace_id.as_deref()?.trim().is_empty()
            && cli.workspace_id == owner.workspace_id;
        if self.is_manually_unavailable()
            || self.pending_disconnect().is_some()
            || !(previous || self.pinned_expired_cli())
            || !matches!(local.state, ConnectionState::Connected)
            || local.identity_unverified
            || local.online_verified_at? <= link.observation.checked_at
            || !local
                .email
                .as_deref()?
                .eq_ignore_ascii_case(&self.info.email)
            || local.user_id.as_ref()? != &owner.user_id
            || local.workspace_id != owner.workspace_id
        {
            return None;
        }
        Some(local)
    }

    pub fn track_observation(&mut self, observation: &Observation) {
        if let Some(sample) = crate::quota::usage_sample(observation) {
            let mut tracked = self.tracked_quota().unwrap_or_default();
            if let Some(before) = self.observation().and_then(crate::quota::usage_sample) {
                tracked.record(&before, &sample);
            }
            tracked.fill_missing(&sample);
            self.info.tracked_quota = Some(tracked);
        }
    }

    pub fn prefers_team(&self) -> bool {
        matches!(self.info.plan, Plan::Team | Plan::Business)
            || self
                .observation()
                .is_some_and(|o| team_plan(o.plan.as_deref()))
    }

    pub fn record_desktop(&mut self, mut observation: Observation) {
        if let Some(prior) = self.desktop.as_ref().filter(|old| {
            old.user_id.is_some()
                && old.user_id == observation.user_id
                && old.workspace_id.is_some()
                && old.workspace_id == observation.workspace_id
                && old
                    .email
                    .as_deref()
                    .zip(observation.email.as_deref())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        }) {
            if observation.subscription_check.is_none() {
                // A previous Free result must not mask a newly paid plan.
                observation.subscription_check = prior
                    .subscription_check
                    .clone()
                    .filter(|check| check.source != "free" || observation.plan.is_none());
            }
            observation.subscription_until =
                observation.subscription_until.or(prior.subscription_until);
        }
        if let (Some(at), Some(quota)) =
            (observation.online_verified_at, observation.quota.as_mut())
        {
            let managed = self.link.as_ref().map(|link| &link.observation);
            for old in self.desktop.iter().chain(managed) {
                if old.identity_unverified
                    || old.user_id != observation.user_id
                    || old.workspace_id != observation.workspace_id
                    || !old
                        .email
                        .as_ref()
                        .is_some_and(|email| email.eq_ignore_ascii_case(&self.info.email))
                {
                    continue;
                }
                if let (Some(old_at), Some(old_quota)) = (old.online_verified_at, &old.quota) {
                    quota.retain_card_inventory(at, old_quota, old_at);
                }
            }
        }
        // An online Free result supersedes any previous paid entitlement, even
        // when the service retains the same workspace ID.
        if observation
            .plan
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case("free"))
            && observation.online_verified_at.is_some()
            && !observation.identity_unverified
            && matches!(observation.state, ConnectionState::Connected)
            && observation.user_id.is_some()
            && observation
                .email
                .as_deref()
                .is_some_and(|email| email.eq_ignore_ascii_case(&self.info.email))
        {
            observation.subscription_until = None;
            observation.subscription_check = Some(SubscriptionCheck {
                checked_at: observation.checked_at,
                source: "free".into(),
                until: None,
            });
        }
        self.track_observation(&observation);
        self.info.remember_verified_plan(&observation);
        self.desktop = Some(observation);
    }

    pub fn tracked_quota(&self) -> Option<crate::quota::QuotaConsumption> {
        let tracked = self.info.tracked_quota.clone();
        let Some(link) = self
            .link
            .as_ref()
            .filter(|link| self.info.email.eq_ignore_ascii_case(&link.email))
        else {
            return tracked;
        };
        let last = crate::quota::usage_sample(&link.observation);
        let mut total = tracked.unwrap_or_else(|| {
            crate::quota::QuotaConsumption::from_history(&link.quota_history, last.as_ref())
        });
        for sample in last.iter().chain(link.quota_history.iter().rev()) {
            if total.short.is_some() && total.week.is_some() {
                break;
            }
            total.fill_missing(sample);
        }
        Some(total)
    }

    pub fn view(&self) -> AccountView<'_> {
        AccountView {
            info: &self.info,
            has_password: !self.password.is_empty(),
            has_totp: !self.totp.is_empty(),
            archived_at: self.archived_at,
            archive_reason: self.archive_reason.as_deref(),
            observed: self.observation(),
            observed_on_desktop: self
                .observation()
                .zip(self.desktop.as_ref())
                .is_some_and(|(a, b)| std::ptr::eq(a, b)),
            linked_email: self.link.as_ref().map(|link| link.email.as_str()),
            link_profile: self.link.as_ref().map(|link| link.profile),
            pending_disconnect: self.pending_disconnect(),
            quota_history: self
                .link
                .as_ref()
                .map_or(&[], |link| link.quota_history.as_slice()),
            quota_consumption: self.tracked_quota(),
            fingerprint: self.fingerprint.as_ref(),
            fingerprint_history: self.fingerprint_history.as_slice(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInput {
    pub id: Option<Uuid>,
    pub number: String,
    pub email: String,
    pub previous_email: String,
    pub plan: Plan,
    pub availability: Availability,
    #[serde(default)]
    pub freeze_until: Option<u64>,
    pub rebind: Rebind,
    pub rebind_date: String,
    #[serde(default)]
    pub subscription_purchase_date: String,
    #[serde(default)]
    pub subscription_purchase_time: String,
    pub two_factor: TwoFactor,
    pub notes: String,
    pub tags: Vec<String>,
    pub verified_at: Option<u64>,
    pub password: Option<Zeroizing<String>>,
    pub totp: Option<Zeroizing<String>>,
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn authenticator_uri(input: &str) -> Result<Zeroizing<String>, String> {
    let uri = url::Url::parse(input).map_err(|_| "2FA 链接的格式无效。")?;
    if !uri
        .host_str()
        .is_some_and(|v| v.eq_ignore_ascii_case("totp"))
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.port().is_some()
    {
        return Err("只支持 TOTP 验证器链接。".into());
    }
    let mut secret = None;
    for (key, value) in uri.query_pairs() {
        match key.to_ascii_lowercase().as_str() {
            "secret" if secret.is_none() => secret = Some(Zeroizing::new(value.into_owned())),
            "secret" => return Err("2FA 链接包含重复密钥。".into()),
            "algorithm" if !value.eq_ignore_ascii_case("SHA1") => {
                return Err("只支持 SHA1 验证器。".into())
            }
            "digits" if value != "6" => return Err("只支持六位验证码。".into()),
            "period" if value != "30" => return Err("只支持 30 秒更新的验证码。".into()),
            _ => {}
        }
    }
    secret
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "2FA 链接缺少密钥。".into())
}

pub fn totp_seed(text: &str) -> Result<Zeroizing<String>, String> {
    let text = text.trim();
    let parsed;
    let text = if text
        .get(..10)
        .is_some_and(|v| v.eq_ignore_ascii_case("otpauth://"))
    {
        parsed = authenticator_uri(text)?;
        parsed.as_str()
    } else {
        text
    };
    let seed = Zeroizing::new(
        text.chars()
            .filter(|c| !c.is_ascii_whitespace() && *c != '-')
            .collect::<String>()
            .to_ascii_uppercase(),
    );
    if seed.is_empty() {
        return Ok(seed);
    }
    if seed.len() > 256 {
        return Err("2FA 密钥太长。".into());
    }
    let bytes = Zeroizing::new(
        data_encoding::BASE32_NOPAD
            .decode(seed.trim_end_matches('=').as_bytes())
            .map_err(|_| "请输入验证器提供的 Base32 密钥。")?,
    );
    if bytes.len() < 10 {
        return Err("2FA 密钥太短，请检查是否完整复制。".into());
    }
    Ok(Zeroizing::new(data_encoding::BASE32_NOPAD.encode(&bytes)))
}

pub fn totp_code(seed: &str, timestamp: u64) -> Result<String, String> {
    use hmac::{Hmac, Mac};
    let bytes = Zeroizing::new(
        data_encoding::BASE32_NOPAD
            .decode(seed.as_bytes())
            .map_err(|_| "2FA 密钥无效。")?,
    );
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(&bytes).map_err(|_| "2FA 密钥无效。")?;
    mac.update(&(timestamp / 30).to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let digits = u32::from_be_bytes(digest[offset..offset + 4].try_into().unwrap()) & 0x7fff_ffff;
    Ok(format!("{:06}", digits % 1_000_000))
}

pub fn validate_email(text: &str) -> bool {
    let Some((name, domain)) = text.split_once('@') else {
        return false;
    };
    !name.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && text.len() <= 320
        && !text.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub(crate) fn valid_date(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let parts: Vec<_> = text.split('-').collect();
    if parts.len() != 3
        || [parts[0].len(), parts[1].len(), parts[2].len()] != [4, 2, 2]
        || !parts
            .iter()
            .all(|part| part.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let year: u16 = parts[0].parse().unwrap();
    let month: u8 = parts[1].parse().unwrap();
    let day: u8 = parts[2].parse().unwrap();
    let days = match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    year > 0 && (1..=days).contains(&day)
}

fn valid_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 5
        && bytes[2] == b':'
        && [bytes[0], bytes[1], bytes[3], bytes[4]]
            .iter()
            .all(u8::is_ascii_digit)
        && bytes[..2] < b"24"[..]
        && bytes[3..] < b"60"[..]
}

pub const TAG_BYTES: usize = 18;

// Keep existing long labels readable and removable without allowing a new
// oversized tag to enter the book via an editor or an older frontend.
pub fn valid_tag(tag: &str, previous: &[String]) -> bool {
    !tag.trim().is_empty()
        && !tag.chars().any(char::is_control)
        && (tag.len() <= TAG_BYTES || previous.iter().any(|old| old == tag))
}

impl AccountInput {
    pub fn into_account(self, existing: Option<&Account>) -> Result<Account, String> {
        let number = self.number.trim().to_string();
        let email = self.email.trim().to_string();
        let previous_email = self.previous_email.trim().to_string();
        if number.is_empty() || number.chars().count() > 32 || number.chars().any(char::is_control)
        {
            return Err("账号编号需为 1 到 32 个字符。".into());
        }
        if !validate_email(&email)
            || (!previous_email.is_empty() && !validate_email(&previous_email))
        {
            return Err("请检查登录邮箱和原邮箱的格式。".into());
        }
        if self.notes.chars().count() > 2000 {
            return Err("备注最多 2000 字。".into());
        }
        if !valid_date(&self.rebind_date)
            || !valid_date(&self.subscription_purchase_date)
            || (!self.subscription_purchase_time.is_empty()
                && (self.subscription_purchase_date.is_empty()
                    || !valid_time(&self.subscription_purchase_time)))
        {
            return Err("请检查改绑日期和订阅日期。".into());
        }
        let mut tags = Vec::new();
        for tag in self.tags {
            let tag = tag.trim();
            if !tag.is_empty()
                && !tags
                    .iter()
                    .any(|current: &String| current.eq_ignore_ascii_case(tag))
            {
                tags.push(tag.into());
            }
        }
        let previous = existing.map_or(&[][..], |row| row.info.tags.as_slice());
        if tags.len() > 10 || tags.iter().any(|tag| !valid_tag(tag, previous)) {
            return Err("最多添加 10 个标签，每个标签限 18 个 UTF-8 字节（约 6 个汉字）。".into());
        }
        let password = self
            .password
            .or_else(|| existing.map(|e| e.password.clone()))
            .unwrap_or_default();
        if password.len() > 4096 {
            return Err("密码字段太长。".into());
        }
        let totp = match self.totp {
            Some(seed) => totp_seed(&seed)?,
            None => existing.map(|e| e.totp.clone()).unwrap_or_default(),
        };
        let two_factor = if totp.is_empty() {
            self.two_factor
        } else {
            TwoFactor::Authenticator
        };
        let updated_at = now();
        let verified_at = if matches!(self.availability, Availability::Unchecked) {
            None
        } else {
            self.verified_at
                .map(|date| date.min(updated_at))
                .or(Some(updated_at))
        };
        let review_confirmed = matches!(self.availability, Availability::Available)
            && existing.is_some_and(|account| {
                account.info.review_confirmed && account.info.email.eq_ignore_ascii_case(&email)
            });
        let tracked_quota = existing
            .filter(|account| account.info.email.eq_ignore_ascii_case(&email))
            .and_then(Account::tracked_quota);
        Ok(Account {
            archived_at: existing.and_then(|row| row.archived_at),
            archive_reason: existing.and_then(|row| row.archive_reason.clone()),
            owner: existing.and_then(|e| e.owner.clone()),
            desktop_windows: existing
                .filter(|e| e.info.email.eq_ignore_ascii_case(&email))
                .map(|e| e.desktop_windows.clone())
                .unwrap_or_default(),
            desktop_weeks: existing
                .filter(|e| e.info.email.eq_ignore_ascii_case(&email))
                .map(|e| e.desktop_weeks.clone())
                .unwrap_or_default(),
            desktop: existing
                .filter(|e| e.info.email.eq_ignore_ascii_case(&email))
                .and_then(|e| e.desktop.clone()),
            info: AccountInfo {
                id: existing.map(|e| e.info.id).unwrap_or_else(Uuid::new_v4),
                number,
                email,
                previous_email,
                plan: self.plan,
                availability: self.availability,
                // An elapsed reminder stays on the account when editing unrelated fields.
                freeze_until: if self.availability == Availability::Frozen
                    && existing.is_some_and(|old| {
                        old.info.availability == Availability::Frozen
                            && old.info.freeze_until == self.freeze_until
                    }) {
                    self.freeze_until
                } else {
                    self.availability
                        .freeze_deadline(self.freeze_until, updated_at)?
                },
                unavailable_since: self
                    .availability
                    .unavailable_since(existing.map(|account| &account.info), updated_at),
                review_confirmed,
                rebind: self.rebind,
                rebind_date: self.rebind_date,
                renewal_date: String::new(),
                subscription_purchase_date: self.subscription_purchase_date,
                subscription_purchase_time: self.subscription_purchase_time,
                two_factor,
                notes: self.notes.trim().to_string(),
                tags,
                verified_at,
                updated_at,
                tracked_quota,
                team_fingerprint: None,
                team_subscription: None,
                team_archive: existing.and_then(|a| a.info.team_archive.clone()),
            },
            password,
            totp,
            link: existing.and_then(|e| e.link.clone()),
            fingerprint: existing.and_then(|e| e.fingerprint.clone()),
            fingerprint_history: existing
                .map(|e| e.fingerprint_history.clone())
                .unwrap_or_default(),
        })
    }
}

impl Settings {
    #[cfg(test)]
    pub fn refresh_selected(&self, id: Uuid) -> bool {
        self.auto_refresh_minutes > 0
            && self
                .auto_refresh_accounts
                .as_ref()
                .is_none_or(|ids| ids.contains(&id))
    }

    pub fn validate(&self) -> Result<(), String> {
        if ![0, 1, 5, 15, 30].contains(&self.lock_minutes)
            || ![7, 14, 30, 60, 90].contains(&self.review_days)
            || ![0, 5, 10].contains(&self.auto_refresh_minutes)
            || !matches!(
                self.browser.as_str(),
                "system" | "firefox" | "edge" | "chrome" | "brave"
            )
        {
            return Err("设置值超出范围。".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_reason_is_local_and_optional_for_legacy_rows() {
        let (mut rows, _) =
            crate::import::plan("qa@example.com----example----", &[], &Default::default()).unwrap();
        let mut row = rows.pop().unwrap();
        let mut legacy = serde_json::to_value(&row).unwrap();
        legacy["archivedAt"] = serde_json::json!(100);
        let old: Account = serde_json::from_value(legacy).unwrap();
        assert!(old.archive_reason.is_none());
        assert!(row.set_archived(true, Some("a".repeat(161))).is_err());
        assert!(row.archived_at.is_none());
        assert!(row.set_archived(true, Some(" 邮箱二验 ".into())).unwrap());
        let mut loaded: Account =
            serde_json::from_value(serde_json::to_value(&row).unwrap()).unwrap();
        assert_eq!(loaded.view().archive_reason, Some("邮箱二验"));
        assert!(serde_json::to_value(&loaded.info)
            .unwrap()
            .get("archiveReason")
            .is_none());
        assert!(loaded.set_archived(false, None).unwrap());
        assert!(loaded.view().archive_reason.is_none());
    }

    #[test]
    fn tag_limit_counts_utf8_bytes_and_preserves_existing_labels() {
        assert!(valid_tag("一二三四五六", &[]));
        assert!(valid_tag("123456789012345678", &[]));
        assert!(valid_tag("一二三四😀ab", &[]));
        assert!(!valid_tag("一二三四😀abc", &[]));
        let old = vec!["这是一条旧长标签".to_string()];
        assert!(valid_tag(&old[0], &old));
        assert!(!valid_tag("这是一条新长标签", &old));
        assert!(!valid_tag("1234567890123456789", &[]));
    }

    #[test]
    fn freeze_deadlines_only_remind_and_are_optional_on_legacy_rows() {
        let frozen = Availability::Frozen;
        assert!(frozen.freeze_deadline(Some(20), 20).is_err());
        assert_eq!(frozen.freeze_deadline(Some(21), 20).unwrap(), Some(21));
        assert_eq!(frozen.freeze_deadline(None, 20).unwrap(), None);
        assert_eq!(
            Availability::Available
                .freeze_deadline(Some(21), 20)
                .unwrap(),
            None
        );
        let (mut rows, _) = crate::import::plan(
            "sample@example.com----example----",
            &[],
            &Default::default(),
        )
        .unwrap();
        let row = &mut rows[0];
        let legacy = serde_json::to_value(&row).unwrap();
        assert!(legacy.get("freezeUntil").is_none());
        assert!(serde_json::from_value::<Account>(legacy)
            .unwrap()
            .info
            .freeze_until
            .is_none());
        row.info.availability = frozen;
        row.info.freeze_until = Some(21);
        let saved: Account = serde_json::from_value(serde_json::to_value(&row).unwrap()).unwrap();
        assert!(saved.is_manually_unavailable());
        assert_eq!(saved.info.freeze_until, Some(21));
    }

    #[test]
    fn old_cli_after_rebind_requires_a_new_verified_desktop_identity() {
        let mut row =
            crate::import::plan("new@example.com----example----", &[], &Default::default())
                .unwrap()
                .0
                .remove(0);
        row.info.previous_email = "old@example.com".into();
        let mut local = crate::codex::initial_observation(&crate::codex::Identity {
            email: row.info.email.clone(),
            user_id: Some("verified".into()),
            workspace_id: Some("personal".into()),
            plan: None,
        });
        local.online_verified_at = Some(20);
        local.checked_at = 20;
        let mut old = local.clone();
        old.checked_at = 10;
        old.online_verified_at = None;
        old.email = Some(row.info.previous_email.clone());
        old.state = ConnectionState::Reauth;
        row.link = Some(Link {
            profile: Uuid::new_v4(),
            email: row.info.previous_email.clone(),
            pending_disconnect: None,
            observation: old,
            usage: None,
            quota_history: vec![],
        });
        row.desktop = Some(local.clone());
        assert!(row.desktop_over_stale_cli(false, true).is_none());
        crate::ownership::pin(&mut row, &local);
        assert_eq!(
            row.desktop_over_stale_cli(false, true).unwrap().checked_at,
            20
        );
        let identity = crate::codex::Identity {
            email: row.info.email.clone(),
            user_id: local.user_id.clone(),
            workspace_id: local.workspace_id.clone(),
            plan: None,
        };
        assert!(
            crate::desktop_account(std::slice::from_ref(&row), &identity)
                .unwrap()
                .is_some()
        );
        let mut stranger = row.clone();
        stranger.link.as_mut().unwrap().email = "unrelated@example.com".into();
        assert!(crate::desktop_account(std::slice::from_ref(&stranger), &identity).is_err());
        assert_eq!(row.observation().unwrap().checked_at, 10);
        let mut connected = row.clone();
        let old = &mut connected.link.as_mut().unwrap().observation;
        old.state = ConnectionState::Connected;
        old.online_verified_at = Some(10);
        assert_eq!(
            connected
                .desktop_over_stale_cli(false, true)
                .unwrap()
                .checked_at,
            20
        );
        assert!(connected.desktop_over_stale_cli(false, false).is_none());
        for case in 0..7 {
            let mut bad = connected.clone();
            let cli = &mut bad.link.as_mut().unwrap().observation;
            match case {
                0 => cli.email = Some("different@example.com".into()),
                1 => cli.user_id = Some("other".into()),
                2 => cli.workspace_id = Some("other".into()),
                3 => cli.identity_unverified = true,
                4 => cli.checked_at = 20,
                5 => cli.state = ConnectionState::IdentityMismatch,
                _ => cli.state = ConnectionState::Unreachable,
            }
            assert!(
                bad.desktop_over_stale_cli(false, true).is_none(),
                "connected case {case}"
            );
        }
        for case in 0..11 {
            let mut bad = row.clone();
            let obs = bad.desktop.as_mut().unwrap();
            let cli = bad.link.as_mut().unwrap();
            match case {
                0 => obs.email = Some("other@example.com".into()),
                1 => obs.user_id = None,
                2 => obs.workspace_id = Some("other".into()),
                3 => obs.online_verified_at = Some(9),
                4 => obs.identity_unverified = true,
                5 => cli.email = "unrelated@example.com".into(),
                6 => cli.pending_disconnect = Some(Uuid::new_v4()),
                7 => cli.observation.state = ConnectionState::IdentityMismatch,
                8 => obs.online_verified_at = Some(cli.observation.checked_at),
                9 => cli.email.clear(),
                _ => obs.state = ConnectionState::Reauth,
            }
            assert!(
                bad.desktop_over_stale_cli(false, true).is_none(),
                "case {case}"
            );
        }
    }

    #[test]
    fn desktop_plan_survives_sync_and_ignores_unverified_changes() {
        let mut row =
            crate::import::plan("one@example.com----example----", &[], &Default::default())
                .unwrap()
                .0
                .remove(0);
        row.info.plan = Plan::Free;
        let mut obs = crate::codex::initial_observation(&crate::codex::Identity {
            email: row.info.email.clone(),
            user_id: Some("test".into()),
            workspace_id: None,
            plan: Some("plus".into()),
        });
        obs.online_verified_at = Some(7);
        row.record_desktop(obs.clone());
        assert_eq!(row.info.plan, Plan::Plus);
        obs.plan = Some("free".into());
        obs.identity_unverified = true;
        row.record_desktop(obs);
        assert_eq!(row.info.plan, Plan::Plus);
        assert!(row.link.is_none());
    }

    #[test]
    fn only_verified_plans_replace_the_saved_plan() {
        let (mut rows, _) = crate::import::plan(
            "sample@example.com----example----",
            &[],
            &Default::default(),
        )
        .unwrap();
        let info = &mut rows[0].info;
        info.plan = Plan::Free;
        let mut observation = crate::codex::initial_observation(&crate::codex::Identity {
            email: info.email.clone(),
            user_id: Some("fixture".into()),
            workspace_id: None,
            plan: Some("pro".into()),
        });
        info.remember_verified_plan(&observation);
        assert_eq!(info.plan, Plan::Free);
        observation.online_verified_at = Some(1);
        info.remember_verified_plan(&observation);
        assert_eq!(info.plan, Plan::Pro200);
        for plan in [None, Some("unknown"), Some("unsupported")] {
            observation.plan = plan.map(String::from);
            info.remember_verified_plan(&observation);
            assert_eq!(info.plan, Plan::Pro200);
        }
        observation.plan = Some("plus".into());
        observation.identity_unverified = true;
        info.remember_verified_plan(&observation);
        assert_eq!(info.plan, Plan::Pro200);
        observation.identity_unverified = false;
        observation.email = Some("another@example.com".into());
        info.remember_verified_plan(&observation);
        assert_eq!(info.plan, Plan::Pro200);
    }

    #[test]
    fn preserves_the_start_of_a_manual_disable_until_the_account_is_reactivated() {
        let batch = crate::import::BatchOptions::default();
        let (mut accounts, _) =
            crate::import::plan("sample@example.com----example----", &[], &batch).unwrap();
        let info = &mut accounts[0].info;
        info.verified_at = Some(10);
        info.updated_at = 20;
        assert_eq!(
            Availability::Unavailable.unavailable_since(Some(info), 30),
            Some(30)
        );
        info.availability = Availability::Unavailable;
        assert_eq!(
            Availability::Unavailable.unavailable_since(Some(info), 40),
            Some(10)
        );
        info.unavailable_since = Some(30);
        info.verified_at = Some(40);
        assert_eq!(
            Availability::Unavailable.unavailable_since(Some(info), 50),
            Some(30)
        );
        assert_eq!(
            Availability::Available.unavailable_since(Some(info), 50),
            None
        );
        info.availability = Availability::Available;
        assert_eq!(
            Availability::Unavailable.unavailable_since(Some(info), 60),
            Some(60)
        );
    }

    #[test]
    fn expired_cli_allows_verified_current_or_saved_desktop() {
        let mut row =
            crate::import::plan("new@example.com----example----", &[], &Default::default())
                .unwrap()
                .0
                .remove(0);
        let mut local = crate::codex::initial_observation(&crate::codex::Identity {
            email: row.info.email.clone(),
            user_id: Some("verified".into()),
            workspace_id: Some("personal".into()),
            plan: None,
        });
        local.online_verified_at = Some(20);
        local.checked_at = 20;
        let mut old = local.clone();
        old.checked_at = 10;
        old.online_verified_at = None;
        old.email = Some(row.info.email.clone());
        old.state = ConnectionState::Reauth;
        row.link = Some(Link {
            profile: Uuid::new_v4(),
            email: row.info.email.clone(),
            pending_disconnect: None,
            observation: old,
            usage: None,
            quota_history: vec![],
        });
        row.desktop = Some(local.clone());
        assert!(row.desktop_over_stale_cli(true, false).is_none());
        crate::ownership::pin(&mut row, &local);
        assert_eq!(
            row.desktop_over_stale_cli(true, false).unwrap().checked_at,
            20
        );
        // Switching to another account keeps the verified sample, not the login badge.
        assert_eq!(
            row.desktop_over_stale_cli(false, true).unwrap().checked_at,
            20
        );
        assert!(row.desktop_over_stale_cli(false, false).is_none());
        assert_eq!(row.observation().unwrap().checked_at, 10);
        let mut stale = row.clone();
        stale.desktop.as_mut().unwrap().online_verified_at = Some(9);
        assert!(stale.desktop_over_stale_cli(false, true).is_none());
        let mut other = row.clone();
        other.desktop.as_mut().unwrap().workspace_id = Some("other".into());
        assert!(other.desktop_over_stale_cli(false, true).is_none());
        let id = crate::codex::Identity {
            email: row.info.email.clone(),
            user_id: local.user_id.clone(),
            workspace_id: local.workspace_id.clone(),
            plan: None,
        };
        let rows = std::slice::from_ref(&row);
        assert!(crate::desktop_account(rows, &id).unwrap().is_some());
        let mut wrong = id;
        wrong.workspace_id = Some("other".into());
        assert!(crate::desktop_account(rows, &wrong).is_err());
        wrong.workspace_id = local.workspace_id.clone();
        wrong.user_id = None;
        assert!(crate::desktop_account(rows, &wrong).is_err());
        wrong.user_id = local.user_id.clone();
        row.link.as_mut().unwrap().observation.state = ConnectionState::IdentityMismatch;
        assert!(crate::desktop_account(std::slice::from_ref(&row), &wrong).is_err());
        assert!(row.desktop_over_stale_cli(true, false).is_none());
    }

    #[test]
    fn totp_matches_rfc_6238_at_two_windows() {
        let seed = totp_seed("gezd gnbv-gy3t qojq gezd gnbv gy3t qojq").unwrap();
        assert_eq!(totp_code(&seed, 59).unwrap(), "287082");
        assert_eq!(totp_code(&seed, 1_111_111_109).unwrap(), "081804");
        assert!(totp_seed("JBSWY3").is_err());
        assert!(totp_seed("THIS IS INVALID!").is_err());
        let uri = "OTPAUTH://totp/test?SECRET=JBSWY3DPEHPK3PXP";
        assert_eq!(totp_seed(uri).unwrap().as_str(), "JBSWY3DPEHPK3PXP");
        assert!(totp_seed(&uri.replace("totp", "hotp")).is_err());
        for param in [
            "digits=8",
            "algorithm=SHA256",
            "period=60",
            "secret=JBSWY3DPEHPK3PXP",
        ] {
            assert!(totp_seed(&format!("{uri}&{param}")).is_err());
        }
    }
}
