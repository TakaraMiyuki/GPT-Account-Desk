//! A personal book is enrolled explicitly. Neither this file nor its pairing
//! keys are part of a portable backup. Device passes share encrypted aggregates only.
pub(crate) mod announcement;
pub(crate) mod daily;
mod delta;
pub(crate) mod diagnostics;
mod distribution;
mod duplicates;
mod layout;
pub(crate) mod monitor;
mod publish;
pub(crate) mod timeline;
mod verdicts;
use crate::account_activity::{combine, Event};
use crate::{
    model::{now, Account, AccountInfo, Book, SubscriptionCheck, TeamArchive, TeamSubscription},
    quota::Quota,
    AppState, Vault, LOCKED,
};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use data_encoding::{BASE64URL_NOPAD as B64, HEXLOWER};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};
use tauri::State;
use uuid::Uuid;
use zeroize::Zeroizing;

const BAD: &str = "设备同步数据校验失败，已保留本地记录。";
const CHANGED: &str = "账号簿有新改动，将在下一轮重新合并。";
const LOCAL_EDIT: &str = "同步期间本机共享资料发生编辑，已保留新改动。";
const REVISION_CONFLICT: &str = "另一台设备刚完成同步，团队数据版本已更新。请重新同步。";
const PAIR_CHECKPOINT: &str = "配对前需要合并增量记录。";
const SERVICE_BUSY: &str = "同步服务繁忙，请稍后重试。";
const BUSY: &str = "同步操作太频繁，请稍后重试。";
const CONFLICT_LIMIT: &str = "团队版本持续变化，本轮同步未完成，本机改动已保留。";
const PREPARE_STALE: &str = "排队期间团队数据已更新，本次尚未上传。请同步后重试。";
const PUBLISH_RETRY_LIMIT: usize = 2;
const PUBLISH_RETRY_WINDOW_SECS: u64 = 180;
// A full snapshot can take tens of seconds over the current public tunnel.
// Three sub-second retries keep two devices synchronized on the same phase.
const SYNC_RETRY_LIMIT: usize = 6;
const CONFLICT_BACKOFF_BASE_MS: u64 = 2_000;
const CONFLICT_BACKOFF_CAP_MS: u64 = 30_000;
const CONFLICT_RETRY_WINDOW_SECS: u64 = 300;
static REFRESHES_DURING_SYNC: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn diagnostics_enabled() -> bool {
    std::env::var_os("ACCOUNT_DESK_SYNC_DIAGNOSTICS").is_some_and(|v| v == "1")
}

#[derive(Default)]
struct RoundStats {
    device: Option<Uuid>,
    requests: usize,
    http: Option<u16>,
    transfer: diagnostics::Transfer,
    compact_heartbeat: Option<bool>,
    phase: &'static str,
    stage: &'static str,
    lock_ms: u64,
    uploads: usize,
    deltas: usize,
    samples: usize,
    upload_bytes: usize,
    conflicts: usize,
    reconnects: usize,
    conflict_wait_ms: u64,
    queue_ms: u64,
    rebases: usize,
    resumed_pulls: usize,
    deferred: bool,
    changes: std::collections::BTreeSet<&'static str>,
}
tokio::task_local! {
    static ROUND: std::cell::RefCell<RoundStats>;
}
type Result<T> = std::result::Result<T, String>;
type Secret = Zeroizing<String>;
type Key = Zeroizing<[u8; 32]>;
type Rows = BTreeMap<Uuid, Portable>;

#[derive(Serialize, Deserialize, Clone)]
struct Reading {
    #[serde(flatten)]
    extensions: BTreeMap<String, Value>,
    device: Uuid,
    at: u64,
    quota: Quota,
}

impl Reading {
    fn checked(a: &Account, device: Uuid, source: &str) -> Option<Self> {
        if a.is_manually_unavailable()
            || a.archived_at.is_some()
            || a.pending_disconnect().is_some()
        {
            return None;
        }
        let obs = a.desktop.as_ref()?;
        if !matches!(obs.state, crate::model::ConnectionState::Connected)
            || obs.identity_unverified
            || obs.user_id.is_none()
            || !obs.email.as_ref()?.eq_ignore_ascii_case(&a.info.email)
        {
            return None;
        }
        Some(Self {
            extensions: BTreeMap::from([("source".into(), json!(source))]),
            device,
            at: obs.online_verified_at?,
            quota: obs.quota.clone()?,
        })
    }
    fn merge(self, other: Self) -> Self {
        let (mut newest, older) = if self.at > other.at {
            (self, other)
        } else {
            (other, self)
        };
        newest
            .quota
            .retain_card_inventory(newest.at, &older.quota, older.at);
        newest
    }
}
#[derive(Serialize, Deserialize, Clone)]
struct WireInfo {
    #[serde(flatten)]
    profile: AccountInfo,
    #[serde(flatten)]
    extensions: BTreeMap<String, Value>,
}
impl std::ops::Deref for WireInfo {
    type Target = AccountInfo;
    fn deref(&self) -> &Self::Target {
        &self.profile
    }
}
impl std::ops::DerefMut for WireInfo {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.profile
    }
}

// Keep additive fields on the encrypted wire, never flatten them into a local
// Account (which also has local-only credentials and authorization fields).
#[derive(Serialize, Deserialize, Clone)]
struct Portable {
    #[serde(flatten)]
    extensions: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    events: Vec<Event>,
    info: WireInfo,
    password: Secret,
    totp: Secret,
    origin: Uuid,
    reading: Option<Reading>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    activity: BTreeMap<Uuid, u64>,
}
impl Portable {
    fn local(a: &Account, device: Uuid, old: Option<&Self>) -> Self {
        let mut info = a.info.clone();
        info.tracked_quota = None;
        info.team_fingerprint = a.fingerprint.clone();
        // A newly published personal copy never contributes an old private reason.
        info.team_archive = None;
        let mut reading = old
            .filter(|r| r.info.email.eq_ignore_ascii_case(&info.email))
            .and_then(|r| r.reading.clone());
        if a.is_manually_unavailable() {
            reading = None;
        }
        Self {
            extensions: old.map(|r| r.extensions.clone()).unwrap_or_default(),
            info: WireInfo {
                profile: info,
                extensions: old.map(|r| r.info.extensions.clone()).unwrap_or_default(),
            },
            password: a.password.clone(),
            totp: a.totp.clone(),
            origin: old.map_or(device, |r| r.origin),
            reading,
            events: old.map(|r| r.events.clone()).unwrap_or_default(),
            activity: old.map(|r| r.activity.clone()).unwrap_or_default(),
        }
    }
    fn materialize(&self) -> Account {
        let mut info = self.info.profile.clone();
        let fingerprint = info.team_fingerprint.take();
        info.team_subscription = None;
        Account {
            info,
            password: self.password.clone(),
            totp: self.totp.clone(),
            link: None,
            archived_at: self.info.team_archive.as_ref().and_then(|m| m.archived_at),
            archive_reason: self
                .info
                .team_archive
                .as_ref()
                .and_then(|m| m.reason.clone()),
            owner: None,
            desktop: None,
            desktop_windows: vec![],
            desktop_weeks: vec![],
            fingerprint,
            fingerprint_history: Vec::new(),
        }
    }
    fn same(&self, other: &Self) -> bool {
        self.same_core(other)
            && self.info.team_archive == other.info.team_archive
            && self.info.team_fingerprint == other.info.team_fingerprint
    }
    fn same_core(&self, other: &Self) -> bool {
        let mut mine = self.info.profile.clone();
        let mut theirs = other.info.profile.clone();
        for info in [&mut mine, &mut theirs] {
            info.team_fingerprint = None;
            info.team_subscription = None;
            info.team_archive = None;
        }
        self.password == other.password
            && self.totp == other.totp
            && serde_json::to_value(&mine).ok() == serde_json::to_value(&theirs).ok()
    }
}
// Ephemeral login travels inside the existing per-device encrypted envelope.
// Keep usage fields at the top level so old readers still see the same badge.
#[derive(Serialize, Deserialize, PartialEq, Default)]
struct DeviceReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timeline: Option<String>,
    // Encrypted peer capability. Older readers ignore this optional field.
    #[serde(
        default,
        rename = "archiveAndSkydive",
        skip_serializing_if = "std::ops::Not::not"
    )]
    archive_and_skydive: bool,
    #[serde(flatten)]
    usage: Option<crate::usage::BadgeUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    login: Option<DesktopLogin>,
}
#[derive(Serialize, Deserialize, PartialEq)]
struct DesktopLogin {
    wire: Uuid,
    group: String,
    at: u64,
}

#[derive(Serialize, Deserialize, Clone)]
struct Machine {
    #[serde(default)]
    external: bool,
    id: Uuid,
    name: String,
    primary: bool,
    seen: u64,
    #[serde(default)]
    suspended: bool,
    #[serde(default)]
    badge: u64,
    #[serde(default)]
    performance: Option<String>,
    #[serde(default)]
    joined: u64,
    #[serde(default)]
    end: Option<u64>,
    #[serde(default)]
    color: Option<String>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Intent {
    // Pre-beta.6 intents were already submitted to the server.
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    receipt: Option<Uuid>,
    id: Uuid,
    version: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct Local {
    #[serde(default)]
    external_devices: bool,
    #[serde(default)]
    distribution: bool,
    #[serde(default)]
    delivery_cursor: Option<String>,
    #[serde(default)]
    grants: distribution::Grants,
    // Local only. This cannot restore a session or grant access to a target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    withdrawn_desktop: Option<(Uuid, [u8; 32])>,
    // Only local IDs enter the vault and its usage ledger. Translate at the wire boundary.
    #[serde(default)]
    wire: BTreeMap<Uuid, Uuid>,
    #[serde(default)]
    saved: BTreeMap<Uuid, Account>,
    // A reviewed personal copy may have an old email. Restore it on
    // withdrawal of the chosen team identity, even after another rebind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    saved_targets: BTreeMap<Uuid, Uuid>,
    // Latest alternative per shared identity, only in this encrypted pairing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    alternatives: Rows,
    #[serde(default)]
    intents: BTreeMap<String, Intent>,
    #[serde(default)]
    protocol: u8,
    #[serde(default)]
    primary_account_control: bool,
    #[serde(default, rename = "deviceRolesV2")]
    device_roles_v2: bool,
    #[serde(default, rename = "devicePass")]
    device_pass: bool,
    #[serde(default)]
    cluster_layouts: bool,
    #[serde(default)]
    layouts: BTreeMap<Uuid, String>,
    #[serde(default, rename = "retainManager")]
    retain_manager: bool,
    #[serde(default, rename = "deviceAccess")]
    device_access: bool,
    #[serde(default, rename = "deviceColor")]
    device_color: bool,
    #[serde(default, rename = "canRenameDevices")]
    can_rename_devices: bool,
    #[serde(default, rename = "monitorLeases")]
    monitor_leases: bool,
    #[serde(default)]
    announcements: bool,
    #[serde(default, rename = "announcementEpoch")]
    announcement_epoch: Option<u64>,
    #[serde(default)]
    announcement: Option<announcement::Envelope>,
    #[serde(default, rename = "clearClaims")]
    clear_claims: bool,
    #[serde(default)]
    journal: Option<([u8; 32], Box<Local>)>,
    server: String,
    token: Secret,
    key: Key,
    book: Uuid,
    device: Uuid,
    primary: bool,
    devices: Vec<Machine>,
    version: i64,
    expires: Option<u64>,
    last: u64,
    #[serde(default, alias = "last_large_push")]
    last_upload: u64,
    #[serde(default)]
    sample_count: i64,
    base: Rows,
    // A restored personal record can have the same UUID as an existing
    // remote row. Never collapse unresolved legacy collisions by email.
    #[serde(default)]
    private_collisions: HashSet<Uuid>,
    #[serde(default)]
    owned: Option<BTreeMap<Uuid, String>>,
    #[serde(default)]
    receiving: HashSet<Uuid>,
    #[serde(default)]
    leaving: bool,
    #[serde(default)]
    leave_requested: bool,
    #[serde(default)]
    held: HashSet<Uuid>,
    #[serde(default)]
    publishing: BTreeMap<Uuid, String>,
    // Kept in the encrypted pairing file while the server refuses team access.
    #[serde(default)]
    parked: Option<Vec<Account>>,
    #[serde(default)]
    claims: Value,
    pending: BTreeMap<Uuid, (String, Reading)>,
    #[serde(default, rename = "idleManager")]
    idle_manager: bool,
}
type Registry = BTreeMap<Uuid, [String; 2]>;
const IDLE_MANAGER: &str = "idle";
const REMOVED: &str = "本机已被移除，已返回个人空间。";
const LEFT: &str = "已断开团队空间，仅保留本机账号。";
const EXPIRED: &str = "设备合同已到期，配对已清除，本地账号已保留。";
const OFFLINE: &str = "无法连接设备同步服务，本机账号簿仍可使用。";
const CONNECT_FAILED: &str = "同步连接建立失败，请检查网络或代理。本机账号簿仍可使用。";
const PULL_TIMEOUT: &str = "拉取团队数据超时，已保留本地记录。";
const PUSH_TIMEOUT: &str = "等待上传确认超时，下次同步会先核对服务器版本。";
const INTERRUPTED: &str = "同步响应传输中断，下次同步会先核对服务器版本。";
const GATEWAY_FAILED: &str = "同步网关暂时不可用，已保留本地记录。";

// Only ordinary sync and read-only presence can enter the automatic queue.
// A denied action, invalid snapshot or stale reviewed selection needs attention.
fn retry_kind(reason: &str) -> Option<&'static str> {
    match reason {
        PUSH_TIMEOUT | INTERRUPTED => Some("receipt"),
        OFFLINE | CONNECT_FAILED | PULL_TIMEOUT | GATEWAY_FAILED => Some("network"),
        BUSY | SERVICE_BUSY => Some("throttled"),
        LOCAL_EDIT | CHANGED | CONFLICT_LIMIT => Some("rebase"),
        _ => None,
    }
}

fn transport_error(reason: &str) -> bool {
    matches!(
        reason,
        CONNECT_FAILED | PULL_TIMEOUT | PUSH_TIMEOUT | INTERRUPTED | GATEWAY_FAILED
    )
}
impl Intent {
    fn completed(&self, claim: &Value, device: Uuid) -> bool {
        self.receipt.is_some_and(|receipt| {
            claim["history"].as_array().is_some_and(|events| {
                events
                    .iter()
                    .any(|e| e["actor"] == json!(device) && e["receipt"] == json!(receipt))
            })
        })
    }
}
// Prefer a subscription lookup over a date from login metadata. A confirmed
// Free result is a dated observation too, so an old paid date cannot resurrect.
fn subscription_rank(s: &TeamSubscription) -> (bool, u64, bool, Uuid) {
    (
        s.check.source != "authorization",
        s.check.checked_at,
        s.check.source == "free",
        s.device,
    )
}

fn newest_subscription<'a>(
    values: impl IntoIterator<Item = &'a TeamSubscription>,
) -> Option<&'a TeamSubscription> {
    let limit = now().saturating_add(30);
    values
        .into_iter()
        .filter(|s| {
            let c = &s.check;
            c.checked_at > 0
                && c.checked_at <= limit
                && !s.scope.is_empty()
                && match c.source.as_str() {
                    "free" => c.until.is_none(),
                    "subscription" | "entitlement" | "authorization" => {
                        c.until.is_some_and(|t| (1..=253402300799).contains(&t))
                    }
                    _ => false,
                }
        })
        .max_by_key(|s| subscription_rank(s))
}

// Schema 21 advertised distribution but had only one (restricted) contract role.
fn is_external(d: &Machine, distribution: bool, external_devices: bool) -> bool {
    d.external || (distribution && !external_devices && d.end.is_some())
}
impl Response {
    fn external(&self) -> bool {
        self.devices.iter().any(|d| {
            d.id == self.device && is_external(d, self.distribution, self.external_devices)
        })
    }
}
impl Local {
    fn external(&self) -> bool {
        self.devices.iter().any(|d| {
            d.id == self.device && is_external(d, self.distribution, self.external_devices)
        })
    }
    fn set_external(&self, body: &mut Value, end: Option<u64>, external: bool) -> Result<()> {
        if self.external_devices {
            body["external"] = json!(external);
        } else if external || (self.distribution && end.is_some()) {
            return Err("请先升级团队同步服务，再设置设备档位。".into());
        }
        Ok(())
    }
    fn subscription_scope(&self, email: &str, workspace: &str) -> String {
        self.tag("subscription/", &format!("{email}\n{workspace}"))
    }

    fn subscription_sample(&self, a: &Account) -> Option<TeamSubscription> {
        let obs = a.desktop.as_ref()?;
        let workspace = obs.workspace_id.as_deref().filter(|v| !v.is_empty())?;
        let at = obs.online_verified_at?;
        if a.is_manually_unavailable()
            || a.pending_disconnect().is_some()
            || obs.identity_unverified
            || !matches!(obs.state, crate::model::ConnectionState::Connected)
            || obs.user_id.as_deref().is_none_or(str::is_empty)
            || !obs.email.as_deref()?.eq_ignore_ascii_case(&a.info.email)
            || a.owner.as_ref().is_some_and(|owner| {
                Some(&owner.user_id) != obs.user_id.as_ref()
                    || owner
                        .workspace_id
                        .as_deref()
                        .is_some_and(|id| id != workspace)
            })
        {
            return None;
        }
        let check = match &obs.subscription_check {
            Some(check) => check.clone(),
            None => SubscriptionCheck {
                checked_at: at,
                until: Some(obs.subscription_until?),
                source: "authorization".into(),
            },
        };
        Some(TeamSubscription {
            device: self.device,
            scope: self.subscription_scope(&a.info.email, workspace),
            check,
        })
    }

    fn portable(&self, a: &Account, old: Option<&Portable>) -> Portable {
        let mut row = Portable::local(a, self.device, old);
        if self.shared(&a.info.id) {
            row.info.team_archive = a.info.team_archive.clone().filter(|m| m.book == self.book);
        }
        let sample = self.subscription_sample(a);
        let prior = old
            .filter(|r| same_email(&row, r))
            .and_then(|r| r.info.team_subscription.as_ref());
        row.info.team_subscription =
            newest_subscription(prior.into_iter().chain(sample.as_ref())).cloned();
        row
    }

    // Only expose a display value, never the workspace tag or a synthetic login.
    fn subscription_view(&self, a: &Account) -> Option<Value> {
        let id = &a.info.id;
        if !self.shared(id)
            || self.held.contains(id)
            || self.parked.is_some()
            || a.pending_disconnect().is_some()
            || a.is_manually_unavailable()
        {
            return None;
        }
        let row = self.base.get(id)?;
        if !row.info.email.eq_ignore_ascii_case(&a.info.email) {
            return None;
        }
        let shared = newest_subscription(&row.info.team_subscription)?;
        let matches =
            |workspace: &str| self.subscription_scope(&a.info.email, workspace) == shared.scope;
        if a.owner
            .as_ref()
            .and_then(|o| o.workspace_id.as_deref())
            .is_some_and(|w| !matches(w))
            || a.desktop
                .iter()
                .chain(a.link.iter().map(|l| &l.observation))
                .any(|obs| {
                    obs.identity_unverified
                        || matches!(obs.state, crate::model::ConnectionState::IdentityMismatch)
                        || obs.workspace_id.as_deref().is_some_and(|w| !matches(w))
                })
        {
            return None;
        }
        if let Some(local) = self.subscription_sample(a) {
            if subscription_rank(&local) >= subscription_rank(shared) {
                return None;
            }
        }
        Some(json!({"device":shared.device,"check":shared.check}))
    }

    fn shared(&self, id: &Uuid) -> bool {
        self.base.contains_key(id) && !self.private_collisions.contains(id)
    }
    fn submitted(&self, group: &str) -> bool {
        self.claims[group]["pending"]
            .as_array()
            .is_some_and(|ids| ids.contains(&json!(self.device)))
    }
    fn end(&self) -> Option<u64> {
        self.devices
            .iter()
            .find(|d| d.id == self.device)
            .and_then(|d| d.end)
    }
    fn tag(&self, kind: &str, value: &str) -> String {
        use hmac::{Hmac, Mac};
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&*self.key).expect("valid key");
        mac.update(kind.as_bytes());
        mac.update(value.trim().to_lowercase().as_bytes());
        HEXLOWER.encode(&mac.finalize().into_bytes())
    }
    fn registry(&self, rows: &Rows) -> Registry {
        rows.iter()
            .map(|(id, r)| {
                (
                    *id,
                    [
                        self.tag("number/", &r.info.number),
                        self.tag("email/", &r.info.email),
                    ],
                )
            })
            .collect()
    }

    fn group(&self, r: &Portable) -> String {
        self.tag("email/", &r.info.email)
    }
    fn manager(&self, r: &Portable) -> String {
        let steward = &self.claims[&self.group(r)]["steward"];
        if steward.as_str() == Some(IDLE_MANAGER) {
            return IDLE_MANAGER.to_owned();
        }
        steward
            .as_str()
            .and_then(|v| v.parse::<Uuid>().ok())
            .filter(|id| self.devices.iter().any(|d| d.id == *id))
            .or_else(|| self.devices.iter().find(|d| d.id == r.origin).map(|d| d.id))
            .or_else(|| self.devices.iter().find(|d| d.primary).map(|d| d.id))
            .unwrap_or(r.origin)
            .to_string()
    }
    // Old encrypted books displayed a manager before the server recorded one.
    // Only permanent clients may persist that fallback, using wire IDs.
    fn legacy_managers(&self, rows: &Rows, index: &Registry) -> BTreeMap<Uuid, String> {
        let mut assignments = BTreeMap::new();
        if self.end().is_some() {
            return assignments;
        }
        let mut counts = BTreeMap::new();
        for [_, group] in index.values() {
            *counts.entry(group).or_insert(0usize) += 1;
        }
        for (id, [_, group]) in index {
            let claim = &self.claims[group];
            if counts[group] == 1
                && claim["steward"].is_null()
                && claim["pending"].as_array().is_none_or(Vec::is_empty)
            {
                assignments.insert(*id, self.manager(&rows[id]));
            }
        }
        assignments
    }
    fn role_allows_account(&self, r: &Portable) -> bool {
        if self.external() {
            return false;
        }
        if self.device_roles_v2 {
            return self.end().is_none()
                || self.claims[&self.group(r)]["steward"] == json!(self.device);
        }
        self.end().is_none()
            && ((self.primary && self.primary_account_control)
                || self.manager(r) == self.device.to_string())
    }
    fn index_allowed(&self, r: &Portable, unique: bool) -> bool {
        unique
            && self.role_allows_account(r)
            && self.claims[&self.group(r)]["pending"]
                .as_array()
                .is_none_or(Vec::is_empty)
    }
    // A transfer chooses an account and its manager, not the whole book.
    // Exclude volatile quota, activity, and other accounts' revisions.
    fn transfer_stamp(&self, row: &Portable) -> Option<String> {
        let id = row.info.id;
        let group = self.group(row);
        if self.held.contains(&id) || self.intents.contains_key(&group) || self.external() {
            return None;
        }
        let stamp = digest(&(
            self.book,
            self.device,
            self.primary,
            self.end(),
            id,
            self.wire.get(&id).unwrap_or(&id),
            row.origin,
            &group,
            &row.info.number,
            self.manager(row),
            &self.claims[&group],
        ))
        .ok()?;
        Some(HEXLOWER.encode(&stamp))
    }

    fn can_manage(&self, id: Uuid) -> bool {
        self.shared(&id)
            && !self.held.contains(&id)
            && self.base.get(&id).is_some_and(|r| {
                self.index_allowed(
                    r,
                    !self
                        .base
                        .iter()
                        .any(|(other, x)| *other != id && same_email(x, r)),
                )
            })
    }
    fn on_wire(&self, items: &Rows) -> Result<Rows> {
        remap(items.clone(), &self.wire)
    }
    fn performance(&self, d: &Machine) -> Option<DeviceReport> {
        let data = open(
            &self.key,
            &format!("pass/1/{}/{}", self.book, d.id),
            d.performance.as_deref()?,
        )
        .ok()?;
        serde_json::from_slice(&data).ok()
    }
    fn publish_login(&self, account: &Account) -> Option<DesktopLogin> {
        let id = account.info.id;
        let row = self.base.get(&id)?;
        let desktop = account.desktop.as_ref()?;
        if !self.shared(&id)
            || self.held.contains(&id)
            || self.leave_requested
            || account.is_manually_unavailable()
            || account.pending_disconnect().is_some()
            || !row.info.email.eq_ignore_ascii_case(&account.info.email)
            || desktop.identity_unverified
            || desktop.user_id.is_none()
            || desktop.online_verified_at.is_none()
            || !desktop
                .email
                .as_ref()?
                .eq_ignore_ascii_case(&account.info.email)
            || !matches!(desktop.state, crate::model::ConnectionState::Connected)
        {
            return None;
        }
        Some(DesktopLogin {
            wire: *self.wire.get(&id).unwrap_or(&id),
            group: self.group(row),
            at: now(),
        })
    }
    fn login_view(&self, device: &Machine, login: &DesktopLogin) -> Option<Value> {
        let time = now();
        if device.id == self.device
            || device.suspended
            || device.end.is_some_and(|end| end <= time)
            || login.at > time + 30
            || time.saturating_sub(login.at) >= 120
            || time.saturating_sub(device.seen) >= 120
        {
            return None;
        }
        let id = self
            .wire
            .iter()
            .find_map(|(id, wire)| (*wire == login.wire).then_some(*id))
            .unwrap_or(login.wire);
        if !self.shared(&id)
            || self.held.contains(&id)
            || self.wire.get(&id).unwrap_or(&id) != &login.wire
            || self.group(self.base.get(&id)?) != login.group
        {
            return None;
        }
        Some(json!({"account":id,"at":login.at}))
    }
    fn update_alternatives(&mut self, merged: &Rows, conflicts: Rows) {
        if self.external() {
            self.alternatives.clear();
            return;
        }
        self.alternatives.extend(conflicts);
        self.alternatives.retain(|id, alt| {
            merged.get(id).is_some_and(|r| !r.same_core(alt))
                && !self.private_collisions.contains(id)
        });
    }

    fn view(&self) -> Value {
        self.view_with_signals(&[])
    }

    fn view_with_signals(&self, live: &[timeline::Signal]) -> Value {
        if self.parked.is_some() {
            let devices:Vec<_>=self.devices.iter().filter(|d|d.id==self.device).map(|d|json!({"id":d.id,"name":d.name,"badge":d.badge,"seen":d.seen,"joined":d.joined,"end":d.end,"external":self.external(),"primary":false,"suspended":true,"color":d.color})).collect();
            return json!({"external":self.external(),"externalDevices":self.external_devices,"protocol":self.protocol,"deviceAccess":true,"deviceColor":self.device_color,"monitorLeases":self.monitor_leases,"enabled":true,"suspended":true,"end":self.end(),"server":self.server,"device":self.device,"primary":false,"devices":devices,"version":self.version,"last":self.last,"idleManager":self.idle_manager,"accounts":{}});
        }
        let mut tests = BTreeMap::new();
        let devices: Vec<_> = self
            .devices
            .iter()
            .map(|d| {
                let mut view = json!(d);
                view["external"] = json!(is_external(d, self.distribution, self.external_devices));
                let report = self.performance(d).unwrap_or_default();
                if !self.external() || d.id == self.device {
                    view["timeline"] = timeline::view(self, d, &report, &mut tests, live);
                }
                view["login"] = json!(report
                    .login
                    .as_ref()
                    .and_then(|login| self.login_view(d, login)));
                view["performance"] = json!(report.usage);
                view
            })
            .collect();
        let mut counts = BTreeMap::<String, usize>::new();
        for r in self.base.values() {
            *counts
                .entry(r.info.email.trim().to_lowercase())
                .or_default() += 1;
        }
        let external = self.external();
        let accounts: BTreeMap<_, _> = self
            .base
            .iter()
            .filter(|(id,_)| self.shared(id))
            .map(|(id, r)| (id, json!({"origin":r.origin,"manager":self.manager(r),"transferStamp":self.transfer_stamp(r),"canManage":self.index_allowed(r, counts[&r.info.email.trim().to_lowercase()]==1),
                "alternative": self.alternatives.get(id).filter(|_| !external && !self.held.contains(id)).map(|alt| json!({
                    "updatedAt":alt.info.updated_at,"email":alt.info.email,"number":alt.info.number,
                    "notes":alt.info.notes,"tags":alt.info.tags,
                    "credentialsDiffer":alt.password != r.password || alt.totp != r.totp
                })),
                "candidate":self.intents.get(&self.group(r)).map(|i|i.id),
                "localClaim":self.intents.get(&self.group(r)).is_some_and(|i| i.draft),
                "edits":r.visible_history(self.held.contains(id),tests.remove(id).unwrap_or_default()),
                "activity":r.activity,"reading":r.reading.as_ref().map(|x|json!({"at":x.at,"device":x.device,"quota":x.quota,"source":x.extensions.get("source")})),"claim":self.claims.get(self.tag("email/",&r.info.email)),
                "personalNumber":self.owned.as_ref().and_then(|owned|owned.get(id))})))
            .collect();
        json!({"external":self.external(),"externalDevices":self.external_devices,"distribution":self.distribution,"grants":distribution::view(self),"protocol":self.protocol,"deviceRolesV2":self.device_roles_v2,"primaryAccountControl":self.primary_account_control,"enabled":true,"end":self.end(),"server":self.server,"device":self.device,"primary":self.primary,"devices":devices,"retainManager":self.retain_manager,"idleManager":self.idle_manager,"devicePass":self.device_pass,"deviceAccess":self.device_access,"deviceColor":self.device_color,"canRenameDevices":self.can_rename_devices && self.primary,"monitorLeases":self.monitor_leases,"clearClaims":self.clear_claims,
        "clusterLayouts":self.cluster_layouts, "layouts":layout::views(self),
        "announcements": self.announcements, "announcementEpoch":self.announcement_epoch, "announcement":self.announcement.as_ref().and_then(|a| a.view(self)),
        "version":self.version,"expires":self.expires,"last":self.last,"accounts":accounts})
    }
    fn validate_identity(&self, res: &Response) -> Result<()> {
        if res.book != self.book
            || res.device != self.device
            || (self.primary && !res.primary && !res.device_roles_v2)
            || res.version < self.version
            || !res
                .devices
                .iter()
                .any(|d| d.id == self.device && d.primary == res.primary)
        {
            return Err(BAD.into());
        }
        Ok(())
    }
    fn update(&mut self, res: &Response) -> Result<()> {
        self.validate_identity(res)?;
        self.update_presence(res);
        if !self.external() {
            self.delivery_cursor = None;
        }
        self.clear_claims = res.clear_claims;
        self.protocol = res.protocol;
        self.cluster_layouts = res.cluster_layouts;
        if !res.cluster_layouts {
            self.layouts.clear();
        } else if let Some(layouts) = &res.layouts {
            self.layouts = layouts.clone();
        }
        self.retain_manager = res.retain_manager;
        self.idle_manager = res.idle_manager;
        self.claims = res.claims.clone();
        let temporary = self.end().is_some();
        self.intents.retain(|g, intent| {
            let submitted = self.claims[g]["pending"]
                .as_array()
                .is_some_and(|list| list.contains(&json!(self.device)));
            if submitted && temporary {
                intent.draft = false;
            }
            intent.draft || submitted || intent.completed(&self.claims[g], self.device)
        });
        Ok(())
    }
    // A heartbeat never acknowledges an account revision, claim or sample.
    fn update_presence(&mut self, res: &Response) {
        self.external_devices = res.external_devices;
        self.distribution = res.distribution;
        // Grants have no book revision. Another K7/K8 can change them between syncs.
        self.grants = res.grants.clone().unwrap_or_default();
        self.primary = res.primary;
        self.device_roles_v2 = res.device_roles_v2;
        self.device_access = res.device_access;
        self.device_color = res.device_color;
        self.can_rename_devices = res.can_rename_devices;
        self.monitor_leases = res.monitor_leases;
        self.announcements = res.announcements;
        if res.announcement_epoch.is_none() || res.announcement_epoch >= self.announcement_epoch {
            self.announcement_epoch = res.announcement_epoch;
            self.announcement = res.announcement.clone();
        }
        self.device_pass = res.device_pass;
        self.primary_account_control = self.primary && res.primary_account_control;
        self.devices = res.devices.clone();
        normalize_names(&mut self.devices);
        self.expires = res.expires;
    }
}
fn device_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.len() > 12 || name.chars().any(char::is_control) {
        return Err("设备名称须为 1 至 12 个 UTF-8 字节。".into());
    }
    Ok(name)
}

// Match migration 0015 when displaying an old cache or connecting to an older server.
// Reserve existing names and unclaimed badge numbers before resolving collisions.
fn normalize_names(devices: &mut [Machine]) {
    let mut used = HashSet::new();
    let mut pending = Vec::new();
    for d in devices {
        if d.name.len() > 12 {
            pending.push(d);
        } else {
            used.insert(d.name.clone());
        }
    }
    pending.sort_by_key(|d| (d.badge, d.id));
    pending.retain_mut(|d| {
        let preferred = format!("设备{:02}", d.badge);
        if d.badge > 0 && preferred.len() <= 12 && used.insert(preferred.clone()) {
            d.name = preferred;
            return false;
        }
        true
    });
    let mut next = 1u64;
    for d in pending {
        loop {
            let candidate = if next <= 999999 {
                format!("设备{next:02}")
            } else {
                format!("D{next}")
            };
            next += 1;
            if used.insert(candidate.clone()) {
                d.name = candidate;
                break;
            }
        }
    }
}

fn load(vault: &Vault, path: &Path) -> Result<Option<Local>> {
    let (key, file) = vault.device_store(path)?;
    if !file.try_exists().map_err(|_| BAD)? {
        return Ok(None);
    }
    let mut state: Local = key.read(&file).ok_or(BAD)?;
    if let Some((hash, next)) = state.journal.take() {
        // Personal renumbers can change history without changing any shared account.
        if hash == digest(&vault.book.accounts)?
            || hash == digest(&(&vault.book.accounts, &vault.book.history))?
        {
            state = *next;
        }
    }
    // A purely local deletion commits the vault without grabbing the network
    // sync lock. An older pairing (or an in-flight sync) can still list that
    // UUID as a number owner. Resolve the journal first, then discard only
    // reservations that have no live, recoverable or pending record.
    if let Some(owned) = state.owned.as_mut() {
        let mut keep: HashSet<_> = vault.book.accounts.iter().map(|a| a.info.id).collect();
        keep.extend(state.parked.iter().flatten().map(|a| a.info.id));
        keep.extend(state.intents.values().map(|intent| intent.id));
        owned.retain(|id, _| {
            keep.contains(id)
                || state.base.contains_key(id)
                || state.saved.contains_key(id)
                || state.receiving.contains(id)
                || state.publishing.contains_key(id)
                || state.held.contains(id)
        });
    }
    normalize_names(&mut state.devices);
    Ok(Some(state))
}
fn store(vault: &Vault, path: &Path, local: &Local) -> Result<()> {
    let (key, file) = vault.device_store(path)?;
    key.write(&file, local)
}
// Only verified server rows may seed a follow-up pull. Keep them separate
// from the committed local baseline and from the unacknowledged proposal.
struct VerifiedPull {
    version: i64,
    samples: i64,
    rows: Rows,
}

fn wire_rows(local: &Local, reply: &Response) -> Result<Rows> {
    wire_rows_from(local, reply, None)
}

fn wire_rows_from(local: &Local, reply: &Response, previous: Option<VerifiedPull>) -> Result<Rows> {
    diagnostics::stage("decodeSnapshot");
    if reply.external() {
        return distribution::decode(local, reply);
    }
    let rows = if let Some(head) = &reply.delta_sync {
        diagnostics::stage("restoreDelta");
        head.restore(local, reply, previous)?
    } else if previous.is_some() && reply.payload.is_none() {
        // A server losing delta support cannot confirm the previous tail.
        return Err(BAD.into());
    } else if reply.version == local.version {
        local.on_wire(&local.base)?
    } else {
        let data = open(
            &local.key,
            &format!("book/1/{}/{}", local.book, reply.version),
            reply.payload.as_deref().ok_or(BAD)?,
        )?;
        serde_json::from_slice(&data).map_err(|_| BAD)?
    };
    diagnostics::stage("verifyRegistry");
    if reply
        .registry
        .as_ref()
        .is_some_and(|registry| *registry != local.registry(&rows))
    {
        return Err(BAD.into());
    }
    Ok(rows)
}
pub fn event_actors(v: &Vault, path: &Path) -> impl Fn(Uuid) -> Option<Uuid> {
    let local = load(v, path).ok().flatten();
    move |id| {
        local
            .as_ref()
            .filter(|s| s.shared(&id) && !s.held.contains(&id) && s.parked.is_none())
            .map(|s| s.device)
    }
}
pub fn team_events(v: &Vault, path: &Path, id: Uuid) -> Result<Vec<Event>> {
    Ok(load(v, path)?
        .filter(|s| s.shared(&id) && s.parked.is_none() && !s.held.contains(&id))
        .and_then(|mut s| s.base.remove(&id))
        .map(|r| r.history())
        .unwrap_or_default())
}
pub fn save_personal(
    v: &mut Vault,
    path: &Path,
    id: Uuid,
    previous: Option<&str>,
    number: &str,
    book: crate::model::Book,
) -> Result<()> {
    let mut s = load(v, path)?.ok_or(CHANGED)?;
    if !s.shared(&id) || s.held.contains(&id) || s.parked.is_some() {
        return Err(CHANGED.into());
    }
    let number = number.trim();
    if number.is_empty() || number.chars().count() > 32 || number.chars().any(char::is_control) {
        return Err("个人编号需为 1 到 32 个字符。".into());
    }
    remember_local(&mut s, &book.accounts);
    let owned = s.owned.as_mut().ok_or(CHANGED)?;
    if previous.is_none() || owned.get(&id).map(String::as_str) != previous {
        return Err("个人编号已变化，请重新打开编辑页。".into());
    }
    if owned
        .iter()
        .any(|(key, n)| *key != id && n.trim().to_lowercase() == number.to_lowercase())
    {
        return Err("个人编号已被占用。".into());
    }
    owned.insert(id, number.into());
    if let Some(saved) = s.saved.get_mut(&id) {
        saved.info.number = number.into();
    }
    let mut prev = load(v, path)?.ok_or(CHANGED)?;
    prev.journal = Some((
        digest(&(&book.accounts, &book.history))?,
        Box::new(s.clone()),
    ));
    store(v, path, &prev)?;
    v.commit(path, book)?;
    store(v, path, &s)
}
pub fn annotate(devices: &Value, account: &Account, out: &mut Value) {
    let entry = &devices["accounts"][account.info.id.to_string()];
    let label = |id: &Value| {
        if id == IDLE_MANAGER {
            return json!("空闲");
        }
        devices["devices"]
            .as_array()
            .and_then(|ds| ds.iter().find(|d| d["id"] == *id))
            .map_or(json!("—"), |d| d["name"].clone())
    };
    if !entry.is_null() {
        // A pending email review suspends edits, not team membership.
        out["deviceName"] = label(&entry["manager"]);
        out["archiveScope"] = json!(
            if entry["canManage"] == true && entry["pendingEmail"].is_null() {
                "team"
            } else {
                "readOnly"
            }
        );
        out["teamArchived"] = json!(account
            .info
            .team_archive
            .as_ref()
            .is_some_and(|m| m.archived_at.is_some()));
    }
    if !entry.is_null() && devices["external"] == true {
        out["distributedReadOnly"] = json!(true);
    }
    if let Some(email) = entry["pendingEmail"].as_str() {
        out["pendingEmail"] = json!(email);
        out["canKeepEmail"] = entry["canKeepEmail"].clone();
        out["numberLocked"] = json!(true);
        out["deleteLocked"] = json!(true);
        return;
    }
    if !entry.is_null() && (devices["external"] == true || entry["manager"] != devices["device"]) {
        out["deleteLocked"] = json!(true);
    }
    if !entry.is_null() && entry["canManage"] != true {
        out["numberLocked"] = json!(true);
    }
    let check = &entry["subscription"]["check"];
    if check.is_object() {
        let source = &check["source"];
        out["subscriptionUntil"] = check["until"].clone();
        if source != "authorization" {
            out["subscriptionCheckedAt"] = check["checkedAt"].clone();
            out["subscriptionSource"] = source.clone();
        }
        out["subscriptionDevice"] = label(&entry["subscription"]["device"]);
    }
    let r = &entry["reading"];
    if r.is_null() {
        return;
    }
    if r["device"] != devices["device"] {
        out["deviceReading"] = r.clone();
        out["deviceReading"]["name"] = label(&r["device"]);
        return;
    }
    // This device can publish current quota windows with older inventory learned
    // from another device. Keep showing that inventory on the publisher as well.
    let Some(local) = account.observation().filter(|local| {
        matches!(local.state, crate::model::ConnectionState::Connected)
            && !local.identity_unverified
            && local
                .email
                .as_ref()
                .is_some_and(|email| email.eq_ignore_ascii_case(&account.info.email))
    }) else {
        return;
    };
    if let (Some(at), Some(mut quota), Ok(shared)) = (
        local.online_verified_at,
        local.quota.clone(),
        serde_json::from_value::<Reading>(r.clone()),
    ) {
        if quota.retain_card_inventory(at, &shared.quota, shared.at) {
            out["observed"]["quota"] = json!(quota);
        }
    }
}
pub fn summary(v: &Vault, p: &Path, session: Option<(&timeline::Journal, u64)>) -> Value {
    match load(v, p) {
        Ok(Some(s)) => {
            let live = session
                .map(|(journal, g)| journal.read(g, s.device))
                .unwrap_or_default();
            let mut view = s.view_with_signals(&live);
            if s.parked.is_some() {
                return view;
            }
            if s.cluster_layouts {
                view["layoutState"] = json!(layout::status(&s, v.book.cluster_layout.as_ref()));
            }
            for account in &v.book.accounts {
                if let Some(subscription) = s.subscription_view(account) {
                    view["accounts"][account.info.id.to_string()]["subscription"] = subscription;
                }
            }
            if !s.external() && s.parked.is_none() {
                let ids: HashSet<_> = v.book.accounts.iter().map(|a| a.info.id).collect();
                for (peer, wire) in &s.wire {
                    if s.shared(peer) && !s.shared(wire) && ids.contains(wire) {
                        view["accounts"][peer.to_string()]["conflictingLocal"] = json!(wire);
                    }
                }
                view["personalCopies"] = Value::Array(duplicates::personal_copies(&s));
            }
            for (id, r) in &s.base {
                if s.held.contains(id) {
                    let entry = &mut view["accounts"][id.to_string()];
                    entry["pendingEmail"] = json!(r.info.email);
                    entry["canKeepEmail"] = json!(v
                        .book
                        .accounts
                        .iter()
                        .find(|a| a.info.id == *id)
                        .is_some_and(|a| a.pending_disconnect().is_none()
                            && a.link
                                .as_ref()
                                .is_none_or(|l| l.email.eq_ignore_ascii_case(&a.info.email))
                            && may_rebind(&s, &s.base, *id, &a.info.email)));
                    entry["reading"] = Value::Null;
                    entry["canManage"] = json!(false);
                }
                let group = s.group(r);
                if let Some(i) = s.intents.get(&group) {
                    if let Ok(a) = crate::get_account(&v.book.accounts, i.id) {
                        let entry = &mut view["accounts"][id.to_string()];
                        entry["stale"] = json!(v.check_edit_version(a, Some(&i.version)).is_err());
                        entry["passwordDiff"] = json!(a.password != r.password);
                        entry["totpDiff"] = json!(a.totp != r.totp);
                    }
                }
            }
            view
        }
        Ok(None) => Value::Null,
        Err(e) => json!({"error":e}),
    }
}
// A backup contains neither the pairing state nor a record of intentional team deletions.
// Reconcile only personal rows. The live shared rows (including local observations) win.
pub fn protect_restore(v: &Vault, path: &Path, incoming: &mut crate::model::Book) -> Result<()> {
    let Some(s) = load(v, path)? else {
        return Ok(());
    };
    if s.parked.is_some() || s.leaving || s.leave_requested {
        return Err("请先完成设备恢复访问或断开操作，再恢复备份。".into());
    }
    let keep = |id: &Uuid| s.shared(id) || s.saved.contains_key(id) || s.receiving.contains(id);
    incoming.accounts.retain(|a| !keep(&a.info.id));
    incoming
        .accounts
        .extend(v.book.accounts.iter().filter(|a| keep(&a.info.id)).cloned());
    Ok(())
}

fn random() -> Key {
    let mut k = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *k);
    k
}
fn derive(domain: &str, code: &str) -> Key {
    Zeroizing::new(
        Sha256::new()
            .chain_update(domain)
            .chain_update(code)
            .finalize()
            .into(),
    )
}
fn ticket(code: &str) -> String {
    HEXLOWER.encode(&*derive("personal/ticket/1:", code))
}
fn wrap_key(code: &str) -> Key {
    derive("personal/wrap/1:", code)
}
fn seal(key: &Key, aad: &str, data: &[u8]) -> Result<String> {
    let mut iv = [0u8; 12];
    OsRng.fill_bytes(&mut iv);
    let bytes = Aes256Gcm::new_from_slice(&**key)
        .map_err(|_| BAD)?
        .encrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: data,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| BAD)?;
    Ok(B64.encode(&[&iv[..], &bytes].concat()))
}
fn open(key: &Key, aad: &str, cipher: &str) -> Result<Zeroizing<Vec<u8>>> {
    let bytes = B64.decode(cipher.as_bytes()).map_err(|_| BAD)?;
    if bytes.len() < 29 {
        return Err(BAD.into());
    }
    Aes256Gcm::new_from_slice(&**key)
        .map_err(|_| BAD)?
        .decrypt(
            Nonce::from_slice(&bytes[..12]),
            Payload {
                msg: &bytes[12..],
                aad: aad.as_bytes(),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| BAD.into())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeartbeatHint {
    sample_cursor: i64,
    checkpoint: bool,
    claims_hash: String,
}

#[derive(Deserialize)]
struct Response {
    heartbeat: Option<HeartbeatHint>,
    #[serde(default, rename = "externalDevices")]
    external_devices: bool,
    #[serde(default)]
    distribution: bool,
    #[serde(rename = "deliveryCursor")]
    delivery_cursor: Option<String>,
    grants: Option<distribution::Grants>,
    #[serde(rename = "copyTags")]
    copy_tags: Option<BTreeMap<Uuid, Option<String>>>,
    deliveries: Option<BTreeMap<Uuid, String>>,
    #[serde(default, rename = "writeTurns")]
    write_turns: bool,
    #[serde(default, rename = "deltaSync")]
    delta_sync: Option<delta::Head>,
    #[serde(default, rename = "legacyManagers")]
    legacy_managers: bool,
    #[serde(default, rename = "directClaim")]
    direct_claim: bool,
    #[serde(default)]
    protocol: u8,
    #[serde(default, rename = "primaryAccountControl")]
    primary_account_control: bool,
    #[serde(default, rename = "deviceRolesV2")]
    device_roles_v2: bool,
    #[serde(default, rename = "devicePass")]
    device_pass: bool,
    #[serde(default, rename = "clusterLayouts")]
    cluster_layouts: bool,
    #[serde(default)]
    layouts: Option<BTreeMap<Uuid, String>>,
    #[serde(default, rename = "retainManager")]
    retain_manager: bool,
    #[serde(default, rename = "deviceAccess")]
    device_access: bool,
    #[serde(default, rename = "deviceColor")]
    device_color: bool,
    #[serde(default, rename = "canRenameDevices")]
    can_rename_devices: bool,
    #[serde(default, rename = "monitorLeases")]
    monitor_leases: bool,
    #[serde(default)]
    announcements: bool,
    #[serde(default, rename = "announcementEpoch")]
    announcement_epoch: Option<u64>,
    #[serde(default)]
    announcement: Option<announcement::Envelope>,
    #[serde(default, rename = "clearClaims")]
    clear_claims: bool,
    #[serde(default, rename = "idleManager")]
    idle_manager: bool,
    leases: Option<BTreeMap<String, monitor::Lease>>,
    registry: Option<Registry>,
    claims: Value,
    book: Uuid,
    device: Uuid,
    primary: bool,
    devices: Vec<Machine>,
    version: i64,
    expires: Option<u64>,
    wrapped: Option<String>,
    payload: Option<String>,
}
// A proxy may use chunked encoding. Require the same small, structured
// response in either case before changing pairing or suspension state.
async fn control_reply(mut response: reqwest::Response) -> Option<Value> {
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await.ok()? {
        diagnostics::received(part.len());
        if part.len() > 4096 - body.len() {
            return None;
        }
        body.extend_from_slice(&part);
    }
    serde_json::from_slice(&body).ok()
}

fn conflict_message(reply: Option<&Value>) -> &'static str {
    let message = reply
        .filter(|v| v["error"]["code"] == "conflict")
        .and_then(|v| v["error"]["message"].as_str());
    match message {
        Some("另一台设备刚完成同步，请重试。") => REVISION_CONFLICT,
        Some(PAIR_CHECKPOINT) => PAIR_CHECKPOINT,
        Some("账号编号重复或索引无效。") => {
            "团队账号编号重复或账号索引无效，请检查团队编号后重新同步。"
        }
        Some("已有同名账号，请先认领。") => {
            "团队中已有同名账号，请在同步管理中先处理认领，再重新同步。"
        }
        Some("认领数据已变化。") => "认领状态已变化，请刷新同步管理后重新操作。",
        Some("设备名称已变化。") => "设备已被改名，请同步后核对新名称。",
        Some("设备名称已存在。") => "团队中已有同名设备，请更换设备名称。",
        Some("该开通码已使用。") => "该开通码已使用，请使用新的开通码或配对码。",
        Some("记录已存在。") => "团队记录已存在，请刷新同步管理后重试。",
        _ => "服务端返回数据冲突（HTTP 409），未提供可识别的具体原因。请刷新后重试。",
    }
}

fn replacement_server(input: &str) -> Result<String> {
    let server = crate::team::normalize_server_url(input)?;
    if !server.starts_with("https://") {
        return Err("请输入以 https:// 开头的新同步地址。".into());
    }
    Ok(server)
}

async fn verify_replacement_server(local: &Local, server: &str) -> Result<i64> {
    // Check the service before presenting the existing device credential.
    // The shared client validates certificates and refuses redirects.
    diagnostics::stage("checkAddress");
    let ready = crate::team::http_client()?
        .get(format!("{server}/readyz"))
        .send()
        .await
        .map_err(|_| "无法连接新地址，请检查地址和网络。仍使用原同步地址。")?;
    if !ready.status().is_success()
        || !control_reply(ready)
            .await
            .is_some_and(|value| value["status"] == "ok" && value["protocolVersion"] == 2)
    {
        return Err("新地址未返回设备同步服务的就绪状态，仍使用原同步地址。".into());
    }
    // A pull carries no account edits. Handle all errors here so a 401/423
    // from the candidate cannot disconnect or suspend the current pairing.
    let reply = request(
        server,
        &local.token,
        json!({"op":"sync","version":local.version,"sampleCursor":local.sample_count}),
    )
    .await
    .map_err(|reason| match reason.as_str() {
        REMOVED => "新地址无法验证本机配对，请确认它指向原团队空间。仍使用原地址。".into(),
        SUSPENDED => "新地址上的本机访问已冻结，仍使用原同步地址。".into(),
        EXPIRED => "本机设备合同已到期，仍使用原同步地址。".into(),
        _ => format!("验证新地址失败。{reason} 仍使用原同步地址。"),
    })?;
    if reply.protocol != 2 {
        return Err("新地址的设备同步协议不兼容，仍使用原同步地址。".into());
    }
    local
        .validate_identity(&reply)
        .map_err(|_| "新地址的团队、设备或数据版本与本机配对不匹配，仍使用原同步地址。")?;
    wire_rows(local, &reply).map_err(|_| "新地址的团队数据校验失败，仍使用原同步地址。")?;
    Ok(reply.version)
}

fn forbidden_message(headers: &reqwest::header::HeaderMap, op: Option<&str>) -> &'static str {
    if headers
        .get("ngrok-error-code")
        .is_some_and(|value| value == "ERR_NGROK_725")
    {
        "同步入口本月流量已用尽。请在「同步管理 → 服务器连接」更换可用地址，无需重新配对。"
    } else {
        match op {
            Some("renameDevice") => "仅 K8 可修改同一团队内下级设备的名称，请同步后核对设备权限。",
            Some("create") => "创建团队被拒绝，请核对开通码和服务地址。",
            Some("join") => "加入团队被拒绝，请核对配对码是否有效及服务地址。",
            _ => "服务拒绝此操作，请核对设备权限和服务入口（HTTP 403）。",
        }
    }
}

async fn request(server: &str, token: &str, body: Value) -> Result<Response> {
    request_with(
        &crate::team::http_client()?,
        server,
        token,
        body,
        RequestMode::Normal,
    )
    .await
}

#[derive(Clone, Copy)]
enum RequestMode {
    Normal,
    QueuedPull,
    Heartbeat,
    Write(Uuid),
}

async fn request_with(
    client: &reqwest::Client,
    server: &str,
    token: &str,
    body: Value,
    mode: RequestMode,
) -> Result<Response> {
    let res: Response = exchange(client, server, token, body, mode).await?;
    // A presence-only reply may never be applied as a book or K2 delivery.
    if let Some(hint) = &res.heartbeat {
        if !matches!(mode, RequestMode::Heartbeat)
            || res.external()
            || !(0..=64).contains(&hint.sample_cursor)
            || hint.claims_hash.len() != 64
            || !hint.claims_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(BAD.into());
        }
    }
    Ok(res)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteTurn {
    book: Uuid,
    device: Uuid,
    version: i64,
    delta_count: i64,
    write_turn: Option<Uuid>,
}

async fn exchange<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    server: &str,
    token: &str,
    mut body: Value,
    mode: RequestMode,
) -> Result<T> {
    let mut req = client
        .post(format!("{server}/v1/device-books"))
        .header("x-account-desk-distribution", "1")
        .header("x-account-desk-delta", "1");
    // dev.18+ queues a layout pull behind the current writer when the
    // fast-read header is absent. Still prepare every subsequent upload.
    if !matches!(mode, RequestMode::QueuedPull) {
        req = req.header("x-account-desk-turns", "1");
    }
    if let Some(Value::String(cursor)) = body
        .as_object_mut()
        .and_then(|b| b.remove("deliveryCursor"))
    {
        req = req.header("x-account-desk-delivery", cursor);
    }
    match mode {
        RequestMode::Heartbeat => req = req.header("x-account-desk-heartbeat", "1"),
        RequestMode::Write(t) => req = req.header("x-account-desk-turn", t.to_string()),
        RequestMode::Normal | RequestMode::QueuedPull => {}
    }
    if let Some(cursor) = body
        .as_object_mut()
        .and_then(|m| m.remove("sampleCursor"))
        .and_then(|v| v.as_i64())
    {
        req = req.header("x-account-desk-samples", cursor.to_string());
    }
    let is_sync = matches!(
        body["op"].as_str(),
        Some("sync" | "prepareSync" | "distribute" | "refreshCopies")
    );
    let upload = body.get("payload").is_some() || body.get("delta").is_some();
    let _ = ROUND.try_with(|r| {
        let mut stats = r.borrow_mut();
        stats.requests += 1;
        stats.stage = "send";
        stats.http = None;
        stats.transfer = Default::default();
        stats.phase = if upload {
            "upload"
        } else {
            match body["op"].as_str() {
                Some("sync") => "pull",
                Some("prepareSync") => "prepare",
                _ => "control",
            }
        };
    });
    // Joining downloads the initial snapshot. Older servers also send it
    // back to the issuer on pair/cancel. Keep the usual connect timeout.
    if is_sync
        || matches!(
            body["op"].as_str(),
            Some("bulletin" | "pair" | "cancel" | "join")
        )
    {
        req = req.timeout(std::time::Duration::from_secs(180));
    }
    let req = req
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(serde_json::to_vec(&body).map_err(|_| BAD)?);
    let sent = std::time::Instant::now();
    let mut res = req.send().await.map_err(|err| {
        diagnostics::stage(if err.is_connect() {
            "connect"
        } else if err.is_timeout() {
            "timeout"
        } else {
            "send"
        });
        if err.is_connect() && (is_sync || body["op"] == "pair") {
            CONNECT_FAILED
        } else if !is_sync {
            OFFLINE
        } else if err.is_timeout() {
            if upload {
                PUSH_TIMEOUT
            } else {
                PULL_TIMEOUT
            }
        } else {
            INTERRUPTED
        }
    })?;
    let download = diagnostics::Download::start(sent, &res);
    diagnostics::stage("httpResponse");
    match res.status().as_u16() {
        200 => {}
        409 if body["op"] == "bulletin" => {
            return Err("公告已变更或已经提交，请刷新后核对。".into())
        }
        403 if body["op"] == "bulletin" => return Err("只有当前 K8 主设备可管理团队公告。".into()),
        404 if body["op"] == "bulletin" => return Err("公告图片已不可用。".into()),
        400 | 422 if body["op"] == "bulletin" => {
            return Err("公告或图片无效，请检查内容及服务端版本。".into())
        }
        410 => return Err(EXPIRED.into()),
        423 => {
            if let Some(reply) = control_reply(res)
                .await
                .filter(|v| v["error"]["code"] == "suspended")
            {
                return Err(
                    if reply["error"]["message"] == "请升级客户端以接收分发账号。" {
                        DISTRIBUTION_REQUIRED
                    } else {
                        SUSPENDED
                    }
                    .into(),
                );
            }
            return Err(OFFLINE.into());
        }
        401 => {
            // A reverse proxy sign-in page is not evidence of revocation.
            if control_reply(res)
                .await
                .is_some_and(|v| v["error"]["code"] == "unauthorized")
            {
                return Err(REMOVED.into());
            }
            return Err("服务端身份校验失败，未更改本机数据。".into());
        }
        403 => return Err(forbidden_message(res.headers(), body["op"].as_str()).into()),
        409 => return Err(conflict_message(control_reply(res).await.as_ref()).into()),
        413 => return Err("账号簿超过同步容量。".into()),
        429 => return Err(BUSY.into()),
        503 => {
            if control_reply(res)
                .await
                .is_some_and(|v| v["error"]["code"] == "busy")
            {
                return Err(SERVICE_BUSY.into());
            }
            return Err(GATEWAY_FAILED.into());
        }
        500 | 502 | 504 | 520..=530 => return Err(GATEWAY_FAILED.into()),
        _ => return Err("服务未开通设备同步或请求无效，请检查地址和输入。".into()),
    }
    diagnostics::stage("readResponse");
    let mut bytes = Vec::new();
    while let Some(part) = res.chunk().await.map_err(|_| INTERRUPTED)? {
        diagnostics::received(part.len());
        if bytes.len() + part.len() > 5 * 1024 * 1024 + 512 * 1024 {
            return Err(BAD.into());
        }
        bytes.extend_from_slice(&part);
    }
    drop(download);
    diagnostics::stage("decodeResponse");
    let reply = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
    diagnostics::stage("verifyResponse");
    Ok(reply)
}
fn unlocked<T>(
    state: &AppState,
    generation: u64,
    f: impl FnOnce(&mut Vault) -> Result<T>,
) -> Result<T> {
    let mut inner = state.guard()?;
    if inner.generation != generation {
        return Err(LOCKED.into());
    }
    f(inner.vault()?)
}
fn rows(s: &Local, accounts: &[Account], selected: &BTreeMap<Uuid, String>) -> Rows {
    accounts
        .iter()
        .filter(|a| s.shared(&a.info.id) || selected.contains_key(&a.info.id))
        .map(|a| (a.info.id, s.portable(a, s.base.get(&a.info.id))))
        .collect()
}
fn digest<T: Serialize>(rows: &T) -> Result<[u8; 32]> {
    let data = Zeroizing::new(serde_json::to_vec(rows).map_err(|_| BAD)?);
    Ok(Sha256::digest(&*data).into())
}

// apply() starts from the live vault. Refreshed quota, usage and timestamps
// survive the commit and can be published on the next pass. Check the fields
// the proposal can overwrite, membership and login associations. Explicit
// profile choices and pending claims still require the exact reviewed state.
fn sync_guard(
    s: &Local,
    accounts: &[Account],
    allow_refresh: bool,
    reviewed: &HashSet<Uuid>,
) -> Result<[u8; 32]> {
    if !allow_refresh {
        return digest(&accounts);
    }
    fn identity(o: &crate::model::Observation) -> (Option<&str>, Option<&str>, Option<&str>, bool) {
        (
            o.email.as_deref(),
            o.user_id.as_deref(),
            o.workspace_id.as_deref(),
            o.identity_unverified,
        )
    }
    let mut rows = BTreeMap::new();
    for a in accounts {
        let id = a.info.id;
        let hash = if reviewed.contains(&id)
            || s.publishing.contains_key(&id)
            || s.receiving.contains(&id)
        {
            digest(a)?
        } else if !s.shared(&id) {
            digest(&(&a.info.number, &a.info.email))?
        } else {
            let mut info = a.info.clone();
            info.tracked_quota = None;
            digest(&(
                info,
                &a.password,
                &a.totp,
                a.archived_at,
                &a.archive_reason,
                &a.fingerprint,
                &a.fingerprint_history,
                a.owner.as_ref().map(|o| (&o.user_id, &o.workspace_id)),
                a.desktop_windows.is_empty() && a.desktop_weeks.is_empty(),
                a.desktop.as_ref().map(identity),
                a.link.as_ref().map(|l| {
                    (
                        l.profile,
                        &l.email,
                        l.pending_disconnect,
                        identity(&l.observation),
                    )
                }),
            ))?
        };
        if rows.insert(id, hash).is_some() {
            return Err(BAD.into());
        }
    }
    digest(&rows)
}
// Both devices may have brought their own GPT-001. Prefer the existing
// server number and allocate the next free number for the newcomer.
fn number(rows: &mut Rows, remote: &Rows) {
    let mut seen = HashSet::new();
    let mut collisions = vec![];
    for known in [true, false] {
        for (id, r) in rows.iter() {
            if remote
                .get(id)
                .is_some_and(|a| a.info.number == r.info.number)
                != known
            {
                continue;
            }
            if !seen.insert(r.info.number.to_lowercase()) {
                collisions.push(*id)
            }
        }
    }
    let mut n = 0;
    for id in collisions {
        loop {
            n += 1;
            let name = format!("GPT-{n:03}");
            if seen.insert(name.to_lowercase()) {
                rows.get_mut(&id).unwrap().info.number = name;
                break;
            }
        }
    }
}

// Reserve team numbers on the proposed rows only. Until the server accepts
// the batch, the personal number and its edit token must remain unchanged.
fn allocate_numbers(
    remote: &Rows,
    book: &Book,
    selected: &BTreeMap<Uuid, String>,
    proposed: &mut Rows,
) {
    if selected.is_empty() {
        return;
    }
    let mut taken: HashSet<_> = remote
        .values()
        .map(|r| r.info.number.trim().to_lowercase())
        .collect();
    let mut reserved = taken.clone();
    reserved.extend(
        book.accounts
            .iter()
            .map(|a| a.info.number.trim().to_lowercase()),
    );
    let mut n = 0;
    for id in selected.keys() {
        let Some(row) = proposed.get_mut(id) else {
            continue;
        };
        if taken.insert(row.info.number.trim().to_lowercase()) {
            continue;
        }
        loop {
            n += 1;
            let number = format!("GPT-{n:03}");
            if reserved.insert(number.to_lowercase()) {
                row.info.number = number;
                break;
            }
        }
    }
}

// Notes and tags are independent of the rest of a profile. Treat identity,
// credentials and availability as a unit, including future profile fields.
fn reconcile(base: &Portable, mine: &Portable, peer: &Portable) -> Option<Portable> {
    if !same_email(base, mine)
        || !same_email(base, peer)
        || (mine.info.availability.blocked() && !peer.info.availability.blocked())
    {
        return None;
    }
    fn choose<T: Eq + Clone>(base: &T, mine: &T, peer: &T) -> Option<T> {
        if mine == base {
            Some(peer.clone())
        } else if peer == base || mine == peer {
            Some(mine.clone())
        } else {
            None
        }
    }
    let mut left = mine.clone();
    let mut right = peer.clone();
    for r in [&mut left, &mut right] {
        r.info.notes.clone_from(&base.info.notes);
        r.info.tags.clone_from(&base.info.tags);
        r.info.updated_at = base.info.updated_at;
    }
    let mut row = if left.same_core(base) {
        right
    } else if right.same_core(base) || left.same_core(&right) {
        left
    } else {
        return None;
    };
    row.info.notes = choose(&base.info.notes, &mine.info.notes, &peer.info.notes)?;
    row.info.tags = choose(&base.info.tags, &mine.info.tags, &peer.info.tags)?;
    row.info.updated_at = mine.info.updated_at.max(peer.info.updated_at);
    Some(row)
}

struct Merge {
    shared: Rows,
    conflicts: Rows,
}

// Resolve identity before the generic profile merge. An offline note edit
// must never be interpreted as a request to restore a previous address.
fn isolate_rebinds(s: &mut Local, local: &Rows, remote: &Rows, protected: &HashSet<Uuid>) {
    s.held.retain(|id| {
        local
            .get(id)
            .zip(remote.get(id))
            .is_some_and(|(a, b)| !same_email(a, b))
    });
    for (id, mine) in local {
        let (Some(base), Some(peer)) = (s.base.get(id), remote.get(id)) else {
            continue;
        };
        if same_email(mine, peer) || !s.shared(id) {
            continue;
        }
        let local_change = !same_email(base, mine);
        let team_change = !same_email(base, peer);
        let deliberate = mine.events.iter().any(|e| {
            e.actor == Some(s.device)
                && matches!(e.kind, crate::account_activity::Kind::Email)
                && !base.events.iter().any(|old| old.id == e.id)
        });
        // A stale peer can publish an old address without recording any
        // explicit rebind. Never silently undo this device's own last edit.
        let unrecorded_rollback = base
            .events
            .iter()
            .rev()
            .find(|e| matches!(e.kind, crate::account_activity::Kind::Email))
            .is_some_and(|e| e.actor == Some(s.device))
            && !peer.events.iter().any(|e| {
                matches!(e.kind, crate::account_activity::Kind::Email)
                    && !base.events.iter().any(|old| old.id == e.id)
            });
        if team_change && (protected.contains(id) || !mine.same_core(base) || unrecorded_rollback)
            || local_change && (!deliberate || !may_rebind(s, remote, *id, &mine.info.email))
        {
            s.held.insert(*id);
        }
    }
}

fn keep_email(s: &Local, remote: &Rows, merged: &mut Rows, mine: &Portable) -> Result<()> {
    let id = mine.info.id;
    if !s.held.contains(&id)
        || !may_rebind(s, remote, id, &mine.info.email)
        || merged.iter().any(|(k, r)| *k != id && same_email(mine, r))
    {
        return Err("无法保留本机邮箱，请核对管理权限、认领申请及重复邮箱。".into());
    }
    let row = merged.get_mut(&id).ok_or(CHANGED)?;
    // Keep team notes, status, numbering and archive. Credentials belong
    // with the selected address, never splice them from a different login.
    row.info.email.clone_from(&mine.info.email);
    row.info
        .previous_email
        .clone_from(&mine.info.previous_email);
    row.info.rebind = mine.info.rebind.clone();
    row.info.rebind_date.clone_from(&mine.info.rebind_date);
    row.info.two_factor = mine.info.two_factor.clone();
    row.password = mine.password.clone();
    row.totp = mine.totp.clone();
    row.info.updated_at = now();
    // A confirmed address change is not a foreground quota sample.
    row.reading = None;
    row.info.team_subscription = mine.info.team_subscription.clone();
    row.info.team_fingerprint = mine.info.team_fingerprint.clone();
    row.merge_history([Event {
        id: Uuid::new_v4(),
        actor: Some(s.device),
        kind: crate::account_activity::Kind::Email,
        at: now(),
        verdict: None,
    }]);
    Ok(())
}

fn merge(s: &Local, local: &Rows, remote: &Rows, protected: &HashSet<Uuid>) -> Result<Merge> {
    let mut conflicts = Rows::new();
    let mut out = remote.clone();
    for (id, r) in remote {
        if r.info.id != *id
            || r.info.tracked_quota.is_some()
            || r.info
                .team_archive
                .as_ref()
                .is_some_and(|m| !m.valid_for(s.book))
            || !crate::model::validate_email(&r.info.email)
            || r.info.number.trim().is_empty()
            || r.info.number.chars().count() > 32
        {
            return Err(BAD.into());
        }
        // Propagate a deliberate local deletion only against an unchanged row.
        if !s.held.contains(id)
            && !local.contains_key(id)
            && s.shared(id)
            && s.base.get(id).is_some_and(|b| b.same(r))
        {
            out.remove(id);
        }
    }
    for (id, mine) in local {
        if s.held.contains(id) && remote.contains_key(id) {
            continue;
        }
        let old = s.base.get(id);
        let edited = old.is_none_or(|b| !b.same_core(mine));
        let Some(other) = remote.get(id) else {
            if old.is_none() {
                out.insert(*id, mine.clone());
            }
            continue;
        };
        let changed = old.is_none_or(|b| !b.same_core(other));
        let mut row = if edited && changed && !mine.same_core(other) {
            old.and_then(|base| reconcile(base, mine, other))
                .unwrap_or_else(|| {
                    conflicts.insert(*id, other.clone());
                    mine.clone()
                })
        } else if edited {
            mine.clone()
        } else {
            other.clone()
        };
        // Independent of profile edits. Revision wins, then a stable random
        // change ID for simultaneous edits. Missing legacy fields never restore.
        row.info.team_archive = [&mine.info.team_archive, &other.info.team_archive]
            .into_iter()
            .chain(old.map(|r| &r.info.team_archive))
            .flatten()
            .max()
            .cloned();
        row.info.team_fingerprint =
            latest_fingerprint(&mine.info.team_fingerprint, &other.info.team_fingerprint);
        if protected.contains(id) && !row.info.email.eq_ignore_ascii_case(&mine.info.email) {
            return Err(CHANGED.into());
        }
        if edited
            && changed
            && other.info.availability.blocked()
            && !mine.info.availability.blocked()
        {
            row.info.availability = other.info.availability;
            row.info.freeze_until = other.info.freeze_until;
            row.info.unavailable_since = other.info.unavailable_since;
            row.info.review_confirmed = false;
        }
        row.info.team_subscription = newest_subscription(
            [mine, other]
                .into_iter()
                .filter(|r| same_email(&row, r))
                .filter_map(|r| r.info.team_subscription.as_ref()),
        )
        .cloned();
        row.extensions.clone_from(&other.extensions);
        row.info.extensions.clone_from(&other.info.extensions);
        row.origin = other.origin;
        row.activity = other.activity.clone();
        row.events.clear();
        row.merge_history(other.history().into_iter().chain(mine.history()));
        row.reading = [mine, other]
            .iter()
            .filter(|r| r.info.email.eq_ignore_ascii_case(&row.info.email))
            .filter_map(|r| r.reading.clone())
            .reduce(Reading::merge);
        out.insert(*id, row);
    }
    // Pre-upgrade pending observations carry no proof of a foreground
    // session or explicit refresh. The next commit retires them locally.
    for r in out.values_mut().filter(|r| r.info.availability.blocked()) {
        r.reading = None;
    }
    for (id, row) in &mut out {
        if let Some(previous) = remote.get(id).filter(|old| same_email(row, old)) {
            retain_unchanged_observations(row, previous)?;
        }
    }
    number(&mut out, remote);
    Ok(Merge {
        shared: out,
        conflicts,
    })
}

// Verification time and the reporting device are local evidence. Keep the
// server's original sample when the actual values did not change, even when
// another profile in the same transaction requires a full upload.
fn retain_unchanged_observations(row: &mut Portable, old: &Portable) -> Result<()> {
    if let (Some(current), Some(previous)) = (&mut row.reading, &old.reading) {
        let mut values = current.quota.clone();
        values.cards_checked_at = previous.quota.cards_checked_at;
        if digest(&values)? == digest(&previous.quota)? {
            current.clone_from(previous);
        }
    }
    if let (Some(current), Some(previous)) =
        (&mut row.info.team_subscription, &old.info.team_subscription)
    {
        if current.scope == previous.scope
            && current.check.until == previous.check.until
            && current.check.source == previous.check.source
        {
            current.clone_from(previous);
        }
    }
    Ok(())
}

fn describe_changes(merged: &Rows, remote: &Rows) {
    let _ = ROUND.try_with(|stats| {
        let mut stats = stats.borrow_mut();
        let flags = &mut stats.changes;
        if merged.keys().ne(remote.keys()) {
            flags.insert("membership");
        }
        for (id, row) in merged {
            let Some(old) = remote.get(id) else { continue };
            if digest(row).ok() == digest(old).ok() {
                continue;
            }
            if !row.same(old) {
                flags.insert("profile");
            }
            if row.events != old.events {
                flags.insert("events");
            }
            if row.activity != old.activity {
                flags.insert("activity");
            }
            if digest(&row.info.team_subscription).ok() != digest(&old.info.team_subscription).ok()
            {
                flags.insert("subscription");
            }
            if digest(&row.reading).ok() != digest(&old.reading).ok() {
                flags.insert("reading");
            }
        }
    });
}

// Coalesce only recent activity. Even a fractional quota change is significant.
fn routine_samples(merged: &Rows, remote: &Rows, device: Uuid) -> Result<bool> {
    if merged.len() != remote.len() {
        return Ok(false);
    }
    for (id, row) in merged {
        let Some(old) = remote.get(id) else {
            return Ok(false);
        };
        let mut comparable = row.clone();
        if let (Some(at), Some(prior)) = (
            comparable.activity.get_mut(&device),
            old.activity.get(&device),
        ) {
            if *at >= *prior {
                *at = *prior;
            }
        }
        if let (Some(r), Some(previous)) = (&mut comparable.reading, &old.reading) {
            if r.device == device && r.at >= previous.at {
                r.at = previous.at;
                if r.quota.cards_checked_at >= previous.quota.cards_checked_at {
                    r.quota.cards_checked_at = previous.quota.cards_checked_at;
                }
            }
        }
        if let (Some(sub), Some(previous)) = (
            &mut comparable.info.team_subscription,
            &old.info.team_subscription,
        ) {
            if sub.device == device && sub.check.checked_at >= previous.check.checked_at {
                sub.check.checked_at = previous.check.checked_at;
            }
        }
        if digest(&comparable)? != digest(old)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn latest_fingerprint(
    mine: &Option<crate::fingerprint::FingerprintRecord>,
    other: &Option<crate::fingerprint::FingerprintRecord>,
) -> Option<crate::fingerprint::FingerprintRecord> {
    match (mine, other) {
        (Some(a), Some(b)) => Some(
            if a.detected_at
                .cmp(&b.detected_at)
                .then_with(|| {
                    serde_json::to_vec(a)
                        .unwrap_or_default()
                        .cmp(&serde_json::to_vec(b).unwrap_or_default())
                })
                .is_ge()
            {
                a.clone()
            } else {
                b.clone()
            },
        ),
        (Some(a), None) => Some(a.clone()),
        (None, Some(b)) => Some(b.clone()),
        (None, None) => None,
    }
}

fn same_email(a: &Portable, b: &Portable) -> bool {
    a.info.email.trim().to_lowercase() == b.info.email.trim().to_lowercase()
}
fn remap(items: Rows, map: &BTreeMap<Uuid, Uuid>) -> Result<Rows> {
    let mut result = Rows::new();
    for (id, mut row) in items {
        if row.info.id != id {
            return Err(BAD.into());
        }
        row.info.id = *map.get(&id).unwrap_or(&id);
        if result.insert(row.info.id, row).is_some() {
            return Err(BAD.into());
        }
    }
    Ok(result)
}
fn restore_profile(a: &mut Account, original: &Account) {
    let tracking = a.info.tracked_quota.take();
    a.info = original.info.clone();
    a.archived_at = original.archived_at;
    a.archive_reason = original.archive_reason.clone();
    a.info.tracked_quota = tracking;
    a.password = original.password.clone();
    a.totp = original.totp.clone();
    a.fingerprint = original.fingerprint.clone();
    a.fingerprint_history = original.fingerprint_history.clone();
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolve {
    candidate: Option<Uuid>,
    account: Uuid,
    source: Uuid,
    manager: String,
    version: i64,
    #[serde(default)]
    expected: Option<String>,
}
impl Resolve {
    // Only a single, unchanged account may follow an earlier queued write.
    // Claims, duplicate consolidation and legacy requests keep the exact revision.
    fn validate_revision(&self, s: &Local, remote: &Rows, version: i64) -> Result<()> {
        let Some(expected) = self.expected.as_deref() else {
            return if self.version == s.version && version == s.version {
                Ok(())
            } else {
                Err(CHANGED.into())
            };
        };
        if self.version > s.version
            || version < s.version
            || !self.transfer_only(&s.base)
            || !self.transfer_only(remote)
            || !s.can_manage(self.account)
            || s.transfer_stamp(&s.base[&self.account]).as_deref() != Some(expected)
            || s.transfer_stamp(&remote[&self.account]).as_deref() != Some(expected)
        {
            return Err(CHANGED.into());
        }
        let eligible = if self.manager == IDLE_MANAGER {
            s.idle_manager
        } else {
            s.devices.iter().any(|d| {
                d.id.to_string() == self.manager
                    && !d.external
                    && !d.suspended
                    && d.end.is_none_or(|end| end > now())
            })
        };
        if !eligible {
            return Err("所选管理设备已不可用，请核对设备权限和合同。".into());
        }
        Ok(())
    }

    // A transfer selects a manager, not a profile to replace or consolidate.
    fn transfer_only(&self, rows: &Rows) -> bool {
        self.candidate.is_none()
            && self.account == self.source
            && rows.get(&self.account).is_some_and(|row| {
                !rows
                    .iter()
                    .any(|(id, other)| *id != self.account && same_email(row, other))
            })
    }

    fn confirmed(&self, s: &Local) -> bool {
        self.transfer_only(&s.base)
            && s.shared(&self.account)
            && s.claims[&s.group(&s.base[&self.account])]["steward"].as_str()
                == Some(self.manager.as_str())
    }
}
fn resolve_rows(
    s: &Local,
    remote: &Rows,
    merged: &mut Rows,
    action: &Resolve,
    candidate: Option<&Account>,
) -> Result<Value> {
    let keep = action.account;
    let current = remote.get(&keep).ok_or(CHANGED)?;
    let group = s.group(current);
    if !s.shared(&keep)
        || !(action.manager == IDLE_MANAGER
            || s.devices.iter().any(|d| d.id.to_string() == action.manager))
    {
        return Err(CHANGED.into());
    }
    let ids: Vec<_> = remote
        .iter()
        .filter(|(_, r)| same_email(r, current))
        .map(|(id, _)| *id)
        .collect();
    if ids
        .iter()
        .any(|id| !s.shared(id) || !merged.get(id).is_some_and(|r| r.same(&remote[id])))
    {
        return Err(CHANGED.into());
    }
    let applying = candidate.is_some();
    let pending = |key: &str| {
        s.claims[&group][key]
            .as_array()
            .is_some_and(|list| list.contains(&json!(s.device)))
    };
    let retaining = s.retain_manager
        && action.manager != IDLE_MANAGER
        && s.claims[&group]["steward"] == json!(action.manager);
    if action.candidate != candidate.map(|a| a.info.id) || s.held.contains(&keep) {
        return Err(CHANGED.into());
    }
    if applying && action.manager != s.device.to_string() && !retaining {
        return Err(CHANGED.into());
    }
    if s.end().is_some()
        && (ids.len() != 1 || (applying && (!pending("pending") || !pending("approved"))))
    {
        return Err("请等待审批或由管理设备先处理旧版重复记录。".into());
    }
    if !applying
        && ids.len() == 1
        && (!(s.can_manage(keep) || (s.primary && !s.device_roles_v2)) || action.source != keep)
    {
        return Err("当前设备无权移交该账号，或有认领待处理。".into());
    }
    let mut selected = if let Some(a) = candidate.filter(|a| a.info.id == action.source) {
        s.portable(a, None)
    } else if ids.contains(&action.source) {
        remote[&action.source].clone()
    } else {
        return Err(CHANGED.into());
    };
    if !same_email(current, &selected) {
        return Err(CHANGED.into());
    }
    selected.info.team_archive = merged.get(&keep).and_then(|r| r.info.team_archive.clone());
    selected.info.id = keep;
    selected.info.number = current.info.number.clone();
    selected.origin = current.origin;
    for id in ids {
        let r = merged.remove(&id).ok_or(CHANGED)?;
        selected.merge_history(r.history());
        if r.reading.as_ref().map(|r| r.at) > selected.reading.as_ref().map(|r| r.at) {
            selected.reading = r.reading;
        }
        selected.info.team_subscription = newest_subscription(
            selected
                .info
                .team_subscription
                .iter()
                .chain(&r.info.team_subscription),
        )
        .cloned();
        for (dev, t) in r.activity {
            let v = selected.activity.entry(dev).or_default();
            *v = (*v).max(t);
        }
    }
    merged.insert(keep, selected);
    let receipt = candidate.and_then(|_| s.intents.get(&group)?.receipt);
    Ok(
        json!({"group":group,"keep":s.wire.get(&keep).unwrap_or(&keep),"manager":action.manager,"receipt":receipt}),
    )
}

// Collapse only explicitly confirmed candidates or IDs retired by a committed legacy merge.
// A private same-email record is never linked just because a peer claimed that email.
fn fold_local(
    s: &mut Local,
    accounts: &[Account],
    merged: &mut Rows,
    original: &mut Rows,
    confirmed: Option<(Uuid, Uuid)>,
) -> Result<HashSet<Uuid>> {
    let mut hidden = HashSet::new();
    let owned = s.owned.as_ref().ok_or(BAD)?;
    for keep in merged.keys().copied().collect::<Vec<_>>() {
        let row = &merged[&keep];
        let group = s.group(row);
        let claim = &s.claims[&group];
        let retired = claim["merged"].as_array();
        let local = confirmed.filter(|(id, _)| *id == keep).map(|(_, id)| id);
        let affected = local.is_some()
            || retired.is_some_and(|r| !r.is_empty())
            || claim["history"]
                .as_array()
                .is_some_and(|list| list.iter().any(|e| e["kind"] == "claim"));
        if !affected {
            continue;
        }
        let mut candidates: Vec<_> = accounts
            .iter()
            .filter(|a| {
                let id = a.info.id;
                Some(id) == local
                    || id == keep && s.shared(&id)
                    || (s.shared(&id)
                        && !merged.contains_key(&id)
                        && s.base.get(&id).is_some_and(|b| same_email(b, row))
                        && retired.is_some_and(|ids| {
                            ids.contains(&json!(s.wire.get(&id).unwrap_or(&id)))
                        }))
            })
            .collect();
        candidates.sort_by_key(|a| {
            (
                a.link.is_none(),
                !protected(a),
                !owned.contains_key(&a.info.id),
                a.info.id != keep,
            )
        });
        let Some(active) = candidates.first().copied() else {
            continue;
        };
        let use_id = active.info.id;
        if candidates.iter().filter(|a| a.link.is_some()).count() > 1 {
            return Err("两条记录均关联了本机登录，请先在账号枢纽断开其中一条再合并。".into());
        }
        for a in candidates {
            let id = a.info.id;
            if owned.contains_key(&id) {
                s.saved.entry(id).or_insert_with(|| {
                    let mut copy = a.clone();
                    copy.info.number = owned[&id].clone();
                    copy
                });
            }
            if id != use_id {
                hidden.insert(id);
            }
        }
        if keep != use_id {
            let mut r = merged.remove(&keep).ok_or(BAD)?;
            r.info.id = use_id;
            if merged.insert(use_id, r).is_some() {
                return Err(BAD.into());
            }
            let wire = s.wire.remove(&keep).unwrap_or(keep);
            if wire != use_id {
                s.wire.insert(use_id, wire);
            } else {
                s.wire.remove(&use_id);
            }
            original
                .entry(use_id)
                .or_insert_with(|| s.portable(active, None));
        }
        if local.is_some() {
            s.intents.remove(&group);
        }
    }
    s.wire.retain(|id, _| merged.contains_key(id));
    Ok(hidden)
}
fn protected(a: &Account) -> bool {
    a.owner.is_some()
        || a.link.is_some()
        || a.desktop.is_some()
        || !a.desktop_windows.is_empty()
        || !a.desktop_weeks.is_empty()
}
struct SyncResult {
    merged: Rows,
    local: Rows,
    hidden: HashSet<Uuid>,
    version: i64,
    conflicts: Rows,
}

fn apply(v: &mut Vault, state: &AppState, s: &mut Local, result: SyncResult) -> Result<()> {
    let SyncResult {
        mut merged,
        local,
        hidden,
        version,
        conflicts,
    } = result;
    let mut book = v.book.clone();
    let mut changed = false;
    let mut cancel = vec![];
    if s.external() {
        if let Some(parked) = s.parked.take() {
            // Restore authorized bindings and personal records atomically with
            // the new scope. Revoked team rows are removed below, before commit.
            book.accounts.extend(parked);
            changed = true;
        }
    }
    if s.withdrawn_desktop
        .is_some_and(|(id, _)| merged.contains_key(&id))
    {
        s.withdrawn_desktop = None;
    }
    book.accounts.retain_mut(|a| {
        let id = a.info.id;
        if hidden.contains(&id) {
            changed = true;
            cancel.push(id);
            false
        } else if !local.contains_key(&id) || merged.contains_key(&id) {
            true
        } else if let Some(number) = s.owned.as_ref().and_then(|m| m.get(&id)) {
            if let Some(original) = s.saved.remove(&id) {
                restore_profile(a, &original);
            }
            a.info.number = number.clone();
            changed = true;
            true
        } else if protected(a) || s.base.get(&id).is_some_and(|old| !old.same(&local[&id])) {
            // Never republish a withdrawn row just because this vault has
            // an active login or an unsent edit. Keep that local work.
            true
        } else {
            changed = true;
            cancel.push(a.info.id);
            false
        }
    });
    for a in &mut book.accounts {
        let id = a.info.id;
        let (Some(r), Some(before)) = (merged.get(&id), local.get(&id)) else {
            continue;
        };
        if !r.same(before) {
            let tracked = a.info.tracked_quota.take();
            let same = a.info.email.eq_ignore_ascii_case(&r.info.email);
            let incoming_fingerprint = r.info.team_fingerprint.clone();
            let mut info = r.info.profile.clone();
            info.team_fingerprint = None;
            info.team_subscription = None;
            a.info = info;
            apply_archive(a);
            if same {
                a.info.tracked_quota = tracked;
            }
            a.password = r.password.clone();
            a.totp = r.totp.clone();
            // Team sync only adopts the latest label; test history belongs to
            // local fingerprint runs and must not grow on every sync round.
            if let Some(incoming) = incoming_fingerprint {
                a.fingerprint = Some(incoming);
            }
            if !same || a.is_manually_unavailable() {
                cancel.push(id)
            }
            changed = true;
        }
    }
    // Only reattach newly received, identical originals before materializing
    // temporary rows. Existing duplicates always require a reviewed selection.
    changed |= duplicates::reattach(s, &mut book, &mut merged, &conflicts)?;
    // A previous receive may have committed the vault before its final sync
    // state. Replaying it must not append the same ID twice.
    let present: HashSet<_> = book.accounts.iter().map(|a| a.info.id).collect();
    for (id, r) in &merged {
        if !present.contains(id) && !s.private_collisions.contains(id) {
            book.accounts.push(r.materialize());
            changed = true;
        }
    }
    let active_wire: HashSet<_> = merged
        .keys()
        .map(|id| *s.wire.get(id).unwrap_or(id))
        .collect();
    // Restore absorbed originals when the last shared row is withdrawn.
    let restore: Vec<_> = s
        .saved
        .iter()
        .filter(|(id, a)| {
            !merged.contains_key(id)
                && match s.saved_targets.get(id) {
                    Some(target) => !active_wire.contains(target),
                    None => !merged
                        .values()
                        .any(|r| r.info.email.eq_ignore_ascii_case(&a.info.email)),
                }
        })
        .map(|(id, _)| *id)
        .collect();
    for id in restore {
        s.saved_targets.remove(&id);
        if let Some(a) = s.saved.remove(&id) {
            if !present.contains(&id) {
                book.accounts.push(a);
                changed = true;
            }
        }
    }
    // Drop drafts only when their team group ceases to exist, never just
    // because another device has completed its own claim.
    if !s.intents.is_empty() {
        let groups: HashSet<_> = merged.values().map(|r| s.group(r)).collect();
        s.intents.retain(|key, _| groups.contains(key));
    }
    for a in &mut book.accounts {
        if !merged.contains_key(&a.info.id) && a.info.team_archive.take().is_some() {
            // Detached rows retain their visible state locally, never a shareable marker.
            changed = true;
        }
    }
    s.update_alternatives(&merged, conflicts);
    s.base = merged;
    s.version = version;
    s.receiving.clear();
    s.publishing.clear();
    s.pending.clear();
    s.last = now();
    if changed {
        // The journal selects the matching state even if the process stops between the two atomic writes.
        let mut prev = load(v, &state.path)?.ok_or(BAD)?;
        prev.journal = Some((digest(&book.accounts)?, Box::new(s.clone())));
        store(v, &state.path, &prev)?;
        v.commit(&state.path, book)?;
    }
    if !cancel.is_empty() {
        state.cancel_active_login(Some(&cancel));
    }
    store(v, &state.path, s)?;
    if s.external() {
        for id in hidden {
            // Never let a locked file hold up applying a server revocation.
            let _ = crate::quick_switch::discard_cache(state, id);
        }
    }
    Ok(())
}

fn desktop_digest(identity: &crate::codex::Identity) -> Option<[u8; 32]> {
    let user = identity.user_id.as_deref().filter(|s| !s.is_empty())?;
    let workspace = identity.workspace_id.as_deref().filter(|s| !s.is_empty())?;
    digest(&(identity.email.to_ascii_lowercase(), user, workspace)).ok()
}

fn remember_withdrawal(
    s: &mut Local,
    rows: &[Account],
    hidden: &HashSet<Uuid>,
    identity: &crate::codex::Identity,
) {
    let Some(id) = crate::quick_switch::matched_desktop(rows, identity) else {
        return;
    };
    if hidden.contains(&id) && s.shared(&id) && !s.held.contains(&id) {
        s.withdrawn_desktop = desktop_digest(identity).map(|hash| (id, hash));
    }
}

pub(crate) fn was_withdrawn(
    v: &Vault,
    path: &Path,
    identity: &crate::codex::Identity,
) -> Result<bool> {
    let Some(s) = load(v, path)? else {
        return Ok(false);
    };
    Ok(s.withdrawn_desktop.is_some_and(|(id, hash)| {
        !s.base.contains_key(&id) && desktop_digest(identity) == Some(hash)
    }))
}

// Local.expires describes a pairing invitation issued by this device.
// Only the device contract (Local.end) limits existing desktop access.
fn check_shared_access(s: &Local, id: Uuid, email: &str, now: u64) -> Result<()> {
    if !s.shared(&id) {
        return Ok(());
    }
    let reason = if s.parked.is_some() {
        "团队库访问已暂停，请在同步管理核对设备访问状态。"
    } else if s.leaving {
        "正在断开团队连接，请等待断开完成。"
    } else if s.leave_requested {
        "退出团队的请求待确认，请保持联网等待处理。"
    } else if s.end().is_some_and(|end| end <= now) {
        "本机设备合同已到期，请联系管理设备核对期限。"
    } else if s.held.contains(&id) {
        "团队邮箱换绑待确认，请在账号详情核对原邮箱与新邮箱。"
    } else if !s.base[&id].info.email.eq_ignore_ascii_case(email) {
        "本机邮箱与团队记录不一致，请同步后在账号详情核对。"
    } else {
        return Ok(());
    };
    Err(reason.into())
}

pub(crate) fn guard_desktop(v: &Vault, path: &Path, id: Uuid) -> Result<()> {
    if let Some(s) = load(v, path)? {
        if s.shared(&id) {
            let row = crate::get_account(&v.book.accounts, id)?;
            check_shared_access(&s, id, &row.info.email, crate::model::now())?;
        }
    }
    Ok(())
}

pub fn guard_rebind_key(v: &Vault, path: &Path, id: Uuid) -> Result<()> {
    if let Some(s) = load(v, path)? {
        if s.held.contains(&id) {
            return Err("请先在账号详情核对本机和团队邮箱，再进行换绑。".into());
        }
        if s.shared(&id) && !s.can_manage(id) {
            return Err("请先核对该账号的管理权限和团队认领状态。".into());
        }
    }
    Ok(())
}

fn may_rebind(s: &Local, rows: &Rows, id: Uuid, target: &str) -> bool {
    let Some(current) = rows.get(&id) else {
        return false;
    };
    let manager = s.manager(current);
    s.shared(&id)
        && !s.leaving
        && !s.leave_requested
        && s.parked.is_none()
        && crate::model::validate_email(target)
        && s.index_allowed(
            current,
            !rows
                .iter()
                .any(|(key, r)| *key != id && same_email(current, r)),
        )
        && (s.device_roles_v2
            || manager == s.device.to_string()
            || (s.primary && s.primary_account_control && manager == IDLE_MANAGER))
        && !rows
            .values()
            .any(|r| r.info.email.eq_ignore_ascii_case(target))
}

pub fn guard_email(v: &Vault, path: &Path, a: &Account) -> Result<()> {
    let Some(s) = load(v, path)? else {
        return Ok(());
    };
    if !s.shared(&a.info.id) {
        return Ok(());
    }
    if s.held.contains(&a.info.id) {
        return Err("请先在详情中核对团队换绑。".into());
    }
    if s.external() {
        return Err(distribution::LIMITED.into());
    }
    let previous = &s.base[&a.info.id];
    if !previous.info.email.eq_ignore_ascii_case(&a.info.email)
        && !may_rebind(&s, &s.base, a.info.id, &a.info.email)
    {
        return Err("改绑前请确认管理权，并先处理团队中的同名账号。".into());
    }
    Ok(())
}
impl TeamArchive {
    fn valid_for(&self, book: Uuid) -> bool {
        self.book == book
            && self.revision > 0
            && self.archived_at != Some(0)
            && self.reason.as_ref().is_none_or(|text| {
                self.archived_at.is_some()
                    && text.chars().count() <= 160
                    && !text.chars().any(char::is_control)
            })
    }
}

fn apply_archive(a: &mut Account) {
    if let Some(marker) = &a.info.team_archive {
        a.archived_at = marker.archived_at;
        a.archive_reason = marker.reason.clone();
    }
}

pub fn archive_book(v: &Vault, path: &Path, id: Uuid, team: bool) -> Result<Option<Uuid>> {
    let state = load(v, path)?;
    archive_target(state.as_ref(), id, team)
}

fn archive_target(state: Option<&Local>, id: Uuid, team: bool) -> Result<Option<Uuid>> {
    let shared = state.filter(|s| s.shared(&id));
    if team != shared.is_some() {
        return Err("账号共享范围已变化，请重新打开详情。".into());
    }
    if let Some(s) = shared {
        if s.held.contains(&id) {
            return Err("请先在账号详情核对本机和团队邮箱，再归档或恢复。".into());
        }
        if s.parked.is_some() || !s.can_manage(id) {
            return Err("归档或恢复团队账号需要管理权限，请先核对认领和换绑状态。".into());
        }
        return Ok(Some(s.book));
    }
    Ok(None)
}

pub fn change_archive(
    a: &mut Account,
    book: Option<Uuid>,
    archived: bool,
    reason: Option<String>,
) -> Result<bool> {
    // Restoring a pre-upgrade local archive must not race a real team archive
    // with a new shared revision (or publish that the local archive existed).
    if !archived && a.info.team_archive.is_none() {
        return a.set_archived(false, None);
    }
    // Historical local archives require an explicit, newly entered shared reason.
    let publish =
        book.is_some() && archived && a.archived_at.is_some() && a.info.team_archive.is_none();
    let previous = a.archived_at;
    if publish {
        a.archived_at = None;
    }
    if !a.set_archived(archived, reason)? {
        return Ok(false);
    }
    if publish {
        a.archived_at = previous;
    }
    a.info.team_archive = if let Some(book) = book {
        let revision = a
            .info
            .team_archive
            .as_ref()
            .filter(|m| m.book == book)
            .map_or(0, |m| m.revision)
            .checked_add(1)
            .ok_or(BAD)?;
        Some(TeamArchive {
            revision,
            change: Uuid::new_v4(),
            book,
            archived_at: a.archived_at,
            reason: a.archive_reason.clone(),
        })
    } else {
        None
    };
    Ok(true)
}

pub fn guard_number(v: &Vault, path: &Path, id: Uuid, number: Option<&str>) -> Result<()> {
    let state = load(v, path)?;
    if let Some(s) = &state {
        if s.held.contains(&id) {
            return Err("请先在详情中核对团队换绑。".into());
        }
        if number.is_none() && s.shared(&id) && s.manager(&s.base[&id]) != s.device.to_string() {
            return Err("请在设备工作台从团队移除账号，保留各设备的本地记录。".into());
        }
        if s.shared(&id)
            && !s.can_manage(id)
            && s.base
                .get(&id)
                .is_some_and(|a| Some(a.info.number.as_str()) != number)
        {
            return Err("请先处理认领或核对管理设备权限。K2 仅可使用已分发的账号。".into());
        }
    }
    if let Some(number) = number {
        if state.as_ref().is_some_and(|s| {
            s.saved.iter().any(|(other, a)| {
                *other != id && !s.shared(&id) && a.info.number.eq_ignore_ascii_case(number)
            })
        }) {
            return Err("此个人编号已为退出团队后的恢复保留。".into());
        }
        let team = state.as_ref().is_some_and(|s| s.shared(&id));
        for row in &v.book.accounts {
            if row.info.id == id {
                continue;
            }
            let other = state.as_ref().is_some_and(|s| s.shared(&row.info.id));
            let reserved = if team == other {
                Some(&row.info.number)
            } else if !team {
                state
                    .as_ref()
                    .and_then(|s| s.owned.as_ref()?.get(&row.info.id))
            } else {
                None
            };
            if reserved.is_some_and(|n| n.to_lowercase() == number.to_lowercase()) {
                return Err("该账号编号已存在。".into());
            }
        }
    }
    Ok(())
}
pub fn personal_for_import(v: &Vault, path: &Path) -> Result<crate::model::Book> {
    if let Some(mut s) = load(v, path)? {
        remember_local(&mut s, &v.book.accounts);
        return Ok(personal_book(&s, &v.book));
    }
    Ok(v.book.clone())
}
// Local membership is independent of the shared number, claim and login.
// Only this vault knows which rows it had before merging.
fn remember_local(s: &mut Local, accounts: &[Account]) {
    let legacy = s.owned.is_none();
    let ids = s.owned.get_or_insert_with(BTreeMap::new);
    for account in accounts {
        let id = account.info.id;
        if (!s.base.contains_key(&id) || s.private_collisions.contains(&id))
            && !s.receiving.contains(&id)
        {
            ids.insert(id, account.info.number.clone());
        } else if legacy && s.base.get(&id).is_some_and(|r| r.origin == s.device) {
            ids.entry(id).or_insert_with(|| account.info.number.clone());
        }
    }
}
fn personal_book(s: &Local, original: &crate::model::Book) -> crate::model::Book {
    let mut book = original.clone();
    if let Some(parked) = &s.parked {
        book.accounts.extend(parked.iter().cloned());
    }
    let owned = s.owned.as_ref().expect("membership was initialized");
    book.accounts.retain(|a| owned.contains_key(&a.info.id));
    for (id, original) in &s.saved {
        if !owned.contains_key(id) {
            continue;
        }
        if let Some(a) = book.accounts.iter_mut().find(|a| a.info.id == *id) {
            restore_profile(a, original);
        } else {
            book.accounts.push(original.clone());
        }
    }
    let mut used = HashSet::new();
    let mut next = 1;
    // A number freed by renumbering in the shared book may have been reused
    // by a later local addition. Prior personal reservations take priority.
    let mut order: Vec<_> = book.accounts.iter_mut().collect();
    order.sort_by_key(|a| !s.base.contains_key(&a.info.id));
    for a in order {
        a.info.team_archive = None;
        let number = &owned[&a.info.id];
        if used.insert(number.to_lowercase()) {
            a.info.number = number.clone();
        } else if !used.insert(a.info.number.to_lowercase()) {
            loop {
                let n = format!("GPT-{next:03}");
                next += 1;
                if used.insert(n.to_lowercase()) {
                    a.info.number = n;
                    break;
                }
            }
        }
    }
    if let Some(ids) = &mut book.settings.auto_refresh_accounts {
        ids.retain(|id| owned.contains_key(id));
    }
    for source in &mut book.usage_sources {
        if source.account_id.is_some_and(|id| !owned.contains_key(&id)) {
            source.account_id = None;
        }
    }
    book
}
fn disconnect(state: &AppState, g: u64, s: &mut Local) -> Result<()> {
    let mut inner = state.guard()?;
    if inner.generation != g {
        return Err(LOCKED.into());
    }
    let v = inner.vault()?;
    remember_local(s, &v.book.accounts);
    let personal = personal_book(s, &v.book);
    let (_, file) = v.device_store(&state.path)?;
    // Journal the transition first. If interrupted, retry cleanup instead
    // of publishing the pruned personal book as a bulk deletion.
    s.leaving = true;
    store(v, &state.path, s)?;
    v.commit(&state.path, personal)?;
    std::fs::remove_file(file).map_err(|_| "无法清除配对文件，请重试。")?;
    inner.generation += 1;
    drop(inner);
    state.cancel_active_login(None);
    state.clear_usage_cache();
    state.clear_clipboard(None);
    Ok(())
}
pub fn notify_disconnect(app: &tauri::AppHandle, message: &str) {
    use tauri::Emitter;
    crate::credential_window::close_all(app);
    let _ = app.emit("device-disconnected", message);
}
pub fn ended(message: &str) -> bool {
    matches!(message, EXPIRED | REMOVED | LEFT)
}
const DISTRIBUTION_REQUIRED: &str =
    "服务未确认 K2 分发能力，已暂停团队访问。请核对客户端版本和同步入口的分发请求头。";
const SUSPENDED: &str = "团队库访问已冻结，配对仍然保留。";
fn park(state: &AppState, g: u64, s: &mut Local, suspend: bool) -> Result<()> {
    if suspend == s.parked.is_some() {
        return Ok(());
    }
    // Journal removing/restoring rows together with the membership state. No
    // missing team row can be interpreted as a deletion on the next pull.
    unlocked(state, g, |v| {
        let mut prev = load(v, &state.path)?.ok_or(BAD)?;
        let mut book = v.book.clone();
        if suspend {
            let mut rows = Vec::new();
            book.accounts.retain(|a| {
                if s.shared(&a.info.id) {
                    rows.push(a.clone());
                    false
                } else {
                    true
                }
            });
            s.parked = Some(rows);
        } else if let Some(rows) = s.parked.take() {
            if rows
                .iter()
                .any(|r| book.accounts.iter().any(|a| a.info.id == r.info.id))
            {
                return Err(CHANGED.into());
            }
            book.accounts.extend(rows);
        }
        prev.journal = Some((digest(&book.accounts)?, Box::new(s.clone())));
        store(v, &state.path, &prev)?;
        v.commit(&state.path, book)?;
        store(v, &state.path, s)
    })?;
    if suspend {
        state.cancel_active_login(None);
        state.clear_clipboard(None);
    }
    state.clear_usage_cache();
    Ok(())
}
fn expire_on_error<T>(state: &AppState, g: u64, s: &mut Local, result: Result<T>) -> Result<T> {
    if let Err(reason) = &result {
        if matches!(reason.as_str(), SUSPENDED | DISTRIBUTION_REQUIRED) {
            // Use the committed membership, even if a push raced a suspension.
            let mut current = unlocked(state, g, |v| load(v, &state.path))?.ok_or(BAD)?;
            park(state, g, &mut current, true)?;
        }
        if (s.device_roles_v2 || !s.primary) && matches!(reason.as_str(), REMOVED | EXPIRED) {
            disconnect(state, g, s)?;
            return Err(if reason == REMOVED { REMOVED } else { EXPIRED }.into());
        }
        if (s.device_roles_v2 || !s.primary)
            && (reason == OFFLINE || transport_error(reason))
            && s.end().is_some_and(|end| end <= now())
        {
            // Never irreversibly disconnect on transient offline/gateway errors:
            // an admin may have extended the contract while this device was offline.
            let mut current = unlocked(state, g, |v| load(v, &state.path))?.ok_or(BAD)?;
            park(state, g, &mut current, true)?;
            return Err(
                "网络异常且本机缓存的设备合同已到期，已暂停团队访问。请联网后同步以确认最新期限。"
                    .into(),
            );
        }
    }
    result
}
async fn sync(state: &AppState, g: u64, s: &mut Local) -> Result<()> {
    sync_round(state, g, s, false).await
}
async fn sync_round(state: &AppState, g: u64, s: &mut Local, background: bool) -> Result<()> {
    sync_with_retries(state, g, s, SyncPlan::Regular { background }).await
}

// One connection pool and one reconnect budget for the whole invitation,
// including a second checkpoint if another desktop wrote after the first.
struct PairSession {
    client: reqwest::Client,
    reconnects: u8,
}

impl PairSession {
    async fn request(
        &mut self,
        state: &AppState,
        generation: u64,
        s: &Local,
        body: &Value,
        mode: RequestMode,
    ) -> Result<Response> {
        let pull =
            body["op"] == "sync" && body.get("payload").is_none() && body.get("delta").is_none();
        if !pull && body["op"] != "pair" {
            return Err(BAD.into());
        }
        loop {
            let result = request_with(&self.client, &s.server, &s.token, body.clone(), mode).await;
            let Err(reason) = &result else { return result };
            // A failed connect precedes sending the request. Once an invitation
            // might have reached the server, never submit it again on a timeout,
            // broken response or gateway error. Only a pull may be reread.
            if self.reconnects >= 2
                || !(reason == CONNECT_FAILED
                    || pull && matches!(reason.as_str(), INTERRUPTED | GATEWAY_FAILED))
            {
                return result;
            }
            self.reconnects += 1;
            let _ = ROUND.try_with(|r| r.borrow_mut().reconnects += 1);
            tokio::time::sleep(std::time::Duration::from_secs(self.reconnects.into())).await;
            unlocked(state, generation, |_| Ok(()))?;
            self.client = crate::team::http_client()?;
        }
    }
}

enum SyncPlan<'a> {
    Regular {
        background: bool,
    },
    Publish {
        selected: &'a BTreeMap<Uuid, String>,
        batch: Option<&'a mut publish::Batch>,
    },
    PairCheckpoint(&'a mut PairSession),
}

struct RetryState {
    background: bool,
    previous: Option<VerifiedPull>,
    checkpoint_guard: Option<[u8; 32]>,
}

async fn sync_with_retries(
    state: &AppState,
    g: u64,
    s: &mut Local,
    mut plan: SyncPlan<'_>,
) -> Result<()> {
    let background = matches!(plan, SyncPlan::Regular { background: true });
    let publishing = matches!(plan, SyncPlan::Publish { .. });
    let checkpoint = matches!(plan, SyncPlan::PairCheckpoint(_));
    let empty = BTreeMap::new();
    let mut round = RetryState {
        background,
        previous: None,
        checkpoint_guard: None,
    };
    let mut retries = 0;
    let mut reconnected = false;
    let started = std::time::Instant::now();
    loop {
        let (selected, edit) = match &mut plan {
            SyncPlan::Regular { .. } => (&empty, None),
            SyncPlan::PairCheckpoint(session) => (&empty, Some(IndexEdit::Checkpoint(session))),
            SyncPlan::Publish { selected, batch } => {
                let edit = batch.as_deref_mut().map(|batch| {
                    batch.decisions.clear();
                    IndexEdit::PublishBatch(batch)
                });
                (*selected, edit)
            }
        };
        let result = sync_selection(state, g, s, selected, edit, Some(&mut round)).await;
        let local_edit = matches!(&result, Err(reason) if reason == LOCAL_EDIT);
        let stale = matches!(&result, Err(reason) if reason == PREPARE_STALE);
        // Only a refused write turn proves that no checkpoint was uploaded.
        // Never replay an uncertain upload or issue an invitation in this loop.
        if checkpoint && !stale {
            return result;
        }
        // A publication is an explicit selection. Retry only a confirmed
        // preflight miss, never an interrupted upload or a changed selection.
        if publishing
            && (!stale
                || retries >= PUBLISH_RETRY_LIMIT
                || started.elapsed().as_secs() >= PUBLISH_RETRY_WINDOW_SECS)
        {
            return result;
        }
        let interrupted = matches!(&result, Err(reason) if transport_error(reason));
        let busy = matches!(&result, Err(reason) if reason == SERVICE_BUSY);
        if interrupted {
            // A missing acknowledgement is not proof of a failed write. Pull
            // from the persisted revision on a fresh connection before merging.
            if reconnected
                || retries == SYNC_RETRY_LIMIT
                || started.elapsed().as_secs() >= CONFLICT_RETRY_WINDOW_SECS
            {
                return result;
            }
            reconnected = true;
            let _ = ROUND.try_with(|r| r.borrow_mut().reconnects += 1);
        } else if busy {
            if retries > 0
                || background
                || started.elapsed().as_secs() >= CONFLICT_RETRY_WINDOW_SECS
            {
                return result;
            }
        } else if stale || local_edit {
            let _ = ROUND.try_with(|r| r.borrow_mut().rebases += 1);
        } else if !matches!(&result, Err(reason) if reason == REVISION_CONFLICT) {
            return result;
        } else {
            let _ = ROUND.try_with(|r| r.borrow_mut().conflicts += 1);
        }
        if retries >= SYNC_RETRY_LIMIT || started.elapsed().as_secs() >= CONFLICT_RETRY_WINDOW_SECS
        {
            if local_edit {
                return result;
            }
            return Err(CONFLICT_LIMIT.into());
        }

        // Recalculate from the committed local baseline. A failed proposal may
        // already have changed the in-memory wire mapping, claims or held rows.
        // Never replay its encrypted payload against a newer revision.
        let delay = if interrupted || busy {
            1000
        } else if stale || local_edit {
            // The other writer has already finished. Pull its new baseline now.
            rand::random::<u64>() % 350
        } else {
            let step = CONFLICT_BACKOFF_BASE_MS.saturating_mul(1u64 << retries.min(4));
            (step + rand::random::<u64>() % step).min(CONFLICT_BACKOFF_CAP_MS)
        };
        if !interrupted && !busy {
            let _ = ROUND.try_with(|r| r.borrow_mut().conflict_wait_ms += delay);
        }
        retries += 1;
        #[cfg(not(test))]
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        *s = unlocked(state, g, |v| {
            let current = load(v, &state.path)?.ok_or(CHANGED)?;
            if current.book != s.book
                || current.device != s.device
                || current.server != s.server
                || current.leave_requested
                || current.leaving
                || current.parked.is_some()
            {
                return Err(CHANGED.into());
            }
            Ok(current)
        })?;
    }
}
enum IndexEdit<'a> {
    PublishBatch(&'a mut publish::Batch),
    KeepEmail {
        account: Uuid,
        email: String,
        version: i64,
        edit: String,
    },
    Checkpoint(&'a mut PairSession),
    Withdraw(Uuid),
    Renumber(Uuid, String),
    Compact(BTreeMap<Uuid, String>),
}

fn checked_index_row(s: &Local, remote: &Rows, id: Uuid) -> Result<()> {
    if !s.can_manage(id) {
        return Err("请先处理认领或核对管理设备权限。K2 仅可使用已分发的账号。".into());
    }
    if !remote.get(&id).is_some_and(|r| r.same(&s.base[&id])) {
        return Err(CHANGED.into());
    }
    Ok(())
}

fn apply_numbers(
    s: &Local,
    remote: &Rows,
    merged: &mut Rows,
    changes: BTreeMap<Uuid, String>,
) -> Result<()> {
    for id in changes.keys() {
        checked_index_row(s, remote, *id)?;
        if !merged.contains_key(id) {
            return Err(CHANGED.into());
        }
    }
    // Check the final index, so numbers freed by this same batch can be reused.
    let mut taken = HashSet::new();
    if merged.iter().any(|(id, row)| {
        !taken.insert(
            changes
                .get(id)
                .unwrap_or(&row.info.number)
                .trim()
                .to_lowercase(),
        )
    }) {
        return Err("此编号已被占用。".into());
    }
    let updated = now();
    for (id, number) in changes {
        let row = merged.get_mut(&id).ok_or(CHANGED)?;
        row.info.number = number;
        row.info.updated_at = updated;
    }
    Ok(())
}

fn compact_numbers(s: &Local) -> Result<Vec<(Uuid, String, String)>> {
    let mut rows: Vec<_> = s.base.iter().collect();
    let numeric = |number: &str| {
        number
            .to_ascii_uppercase()
            .strip_prefix("GPT-")
            .filter(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|digits| digits.parse::<u64>().ok())
    };
    rows.sort_by(|(a_id, a), (b_id, b)| {
        let a_number = a.info.number.trim();
        let b_number = b.info.number.trim();
        match (numeric(a_number), numeric(b_number)) {
            (Some(a), Some(b)) => a.cmp(&b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a_number.to_lowercase().cmp(&b_number.to_lowercase()),
        }
        .then_with(|| a_id.cmp(b_id))
    });
    rows.into_iter()
        .enumerate()
        .filter_map(|(index, (id, row))| {
            let next = format!("GPT-{:03}", index + 1);
            (row.info.number != next).then(|| (*id, row.info.number.clone(), next))
        })
        .map(|(id, old, next)| {
            if !s.can_manage(id) {
                return Err(format!("当前设备无法改动团队编号 {old}，本批没有写入。"));
            }
            Ok((id, old, next))
        })
        .collect()
}

pub(crate) use announcement::publish as publish_announcement;

pub(crate) async fn compact_team_numbers(
    state: &AppState,
    apply: bool,
    show_plan: impl FnOnce(i64, &[(Uuid, String, String)]),
) -> Result<()> {
    let _guard = state.devices.lock().await;
    let generation = state.guard()?.generation;
    let mut local = unlocked(state, generation, |vault| load(vault, &state.path))?
        .ok_or("当前账号库尚未配对团队空间。")?;
    if local.protocol < 2
        || local.parked.is_some()
        || local.leaving
        || local.leave_requested
        || (!local.device_roles_v2 && local.end().is_some())
    {
        return Err("当前设备或配对状态不允许整理团队编号。".into());
    }
    let plan = compact_numbers(&local)?;
    show_plan(local.version, &plan);
    if !apply || plan.is_empty() {
        return Ok(());
    }
    let changes = plan
        .into_iter()
        .map(|(id, _, number)| (id, number))
        .collect();
    sync_inner(
        state,
        generation,
        &mut local,
        &BTreeMap::new(),
        Some(IndexEdit::Compact(changes)),
        None,
        None,
    )
    .await
}
async fn sync_selection(
    state: &AppState,
    g: u64,
    s: &mut Local,
    selected: &BTreeMap<Uuid, String>,
    edit: Option<IndexEdit<'_>>,
    round: Option<&mut RetryState>,
) -> Result<()> {
    if s.leaving {
        disconnect(state, g, s)?;
        return Err(LEFT.into());
    }
    // Drop the in-flight request on revocation. Only acknowledged state can
    // advance the journal. Any uncertain write is reconciled on the next pull.
    let result = tokio::select! {
        biased;
        _ = state.device_revoked.notified() => return Err(CHANGED.into()),
        result = sync_inner(state, g, s, selected, edit, None, round) => result,
    };
    expire_on_error(state, g, s, result)
}
fn attach_report(
    state: &AppState,
    g: u64,
    s: &Local,
    pull: &mut Value,
    presence_only: bool,
) -> Result<()> {
    if s.device_pass && s.parked.is_none() {
        let ledger = if presence_only {
            None
        } else {
            state
                .usage_cache
                .lock()
                .ok()
                .and_then(|c| c.as_ref()?.ledger(g))
        };
        let last = s
            .devices
            .iter()
            .find(|d| d.id == s.device)
            .and_then(|d| s.performance(d))
            .unwrap_or_default();
        let login = {
            let mut inner = state.guard()?;
            if inner.generation != g {
                return Err(LOCKED.into());
            }
            let id = inner.verified_desktop.as_ref().and_then(|v| v.account(g));
            let vault = inner.vault()?;
            id.and_then(|id| crate::get_account(&vault.book.accounts, id).ok())
                .and_then(|row| s.publish_login(row))
        };
        let usage = ledger
            .map(|l| l.badge_usage(chrono::Local::now()))
            .or_else(|| last.usage.clone());
        // Refresh the two-minute login marker at most once per minute.
        // Switching or signing out must still be advertised immediately.
        let login = match (login, &last.login) {
            (Some(mut current), Some(old))
                if current.wire == old.wire
                    && current.group == old.group
                    && current.at.checked_sub(old.at).is_some_and(|age| age < 60) =>
            {
                current.at = old.at;
                Some(current)
            }
            (current, _) => current,
        };
        let mut report = DeviceReport {
            timeline: None,
            usage,
            login,
            archive_and_skydive: true,
        };
        timeline::attach(state, g, s, &last, &mut report, presence_only);
        if report != last {
            let aad = format!("pass/1/{}/{}", s.book, s.device);
            if s.distribution {
                pull["badgeOnly"] = json!(seal(
                    &s.key,
                    &aad,
                    &serde_json::to_vec(&report.usage).map_err(|_| BAD)?
                )?);
            }
            pull["performance"] = json!(seal(
                &s.key,
                &aad,
                &serde_json::to_vec(&report).map_err(|_| BAD)?
            )?);
        }
    }
    Ok(())
}

async fn sync_inner(
    state: &AppState,
    g: u64,
    s: &mut Local,
    selected: &BTreeMap<Uuid, String>,
    mut edit: Option<IndexEdit<'_>>,
    resolve: Option<&Resolve>,
    mut round: Option<&mut RetryState>,
) -> Result<()> {
    let background = round.as_ref().is_some_and(|r| r.background);
    let previous = round
        .as_mut()
        .and_then(|r| r.previous.take())
        .filter(|p| !s.external() && s.parked.is_none() && p.version >= s.version);
    let compact = matches!(&edit, Some(IndexEdit::Compact(_)));
    let checkpoint = matches!(&edit, Some(IndexEdit::Checkpoint(_)));
    // A promoted K2 has a subset, never a usable full-book delta baseline.
    let (version, samples) = previous
        .as_ref()
        .map_or((s.version, s.sample_count), |p| (p.version, p.samples));
    let mut pull =
        json!({"op":"sync","version":if s.external(){-1}else{version},"sampleCursor":samples});
    if s.cluster_layouts && s.parked.is_none() && !s.leave_requested {
        let layout = unlocked(state, g, |vault| Ok(vault.book.cluster_layout.clone()))?;
        pull["layout"] = layout::offer(s, layout.as_ref());
    }
    attach_report(state, g, s, &mut pull, false)?;
    let started = std::time::Instant::now();
    if s.monitor_leases {
        pull["monitor"] = monitor::offer(state, g, s)?;
    }
    let mode = if previous.is_some() {
        let _ = ROUND.try_with(|r| r.borrow_mut().resumed_pulls += 1);
        RequestMode::QueuedPull
    } else {
        RequestMode::Normal
    };
    let (client, mut res) = if let Some(IndexEdit::Checkpoint(session)) = &mut edit {
        let res = session.request(state, g, s, &pull, mode).await?;
        (session.client.clone(), res)
    } else {
        let client = crate::team::http_client()?;
        let res = request_with(&client, &s.server, &s.token, pull, mode).await?;
        (client, res)
    };
    s.update(&res)?;
    if s.external() {
        distribution::receive(state, g, s, &res)?;
        if edit.is_some() || resolve.is_some() || !selected.is_empty() {
            return Err(distribution::LIMITED.into());
        }
        return Ok(());
    }
    if let Some(leases) = &res.leases {
        monitor::accept(state, g, s, leases, started)?;
    }
    if compact && res.version != s.version {
        return Err("团队账号已变化，请在客户端同步后重新预览编号。".into());
    }
    // Recover requests made by an older client or interrupted between the
    // two legacy calls. Only withdraw this permanent device's own requests.
    if !compact && s.end().is_none() {
        let pending: Vec<_> = s
            .intents
            .keys()
            .filter(|group| s.submitted(group))
            .cloned()
            .collect();
        for group in pending {
            let intent = s.intents.get_mut(&group).ok_or(BAD)?;
            intent.draft = true;
            intent.receipt.get_or_insert_with(Uuid::new_v4);
            unlocked(state, g, |v| store(v, &state.path, s))?;
            res = request(&s.server, &s.token, json!({"op":"retract","group":group})).await?;
            s.update(&res)?;
            if s.end().is_some() {
                return Err(CHANGED.into());
            }
        }
    }
    if s.protocol < 2 && (resolve.is_some() || !selected.is_empty()) {
        return Err("请先升级设备同步服务，再同步本地账号或认领。".into());
    }
    let wire_remote = wire_rows_from(s, &res, previous)?;
    if let Some(index) = res
        .registry
        .as_ref()
        .filter(|_| res.legacy_managers && !compact)
    {
        let assignments = s.legacy_managers(&wire_remote, index);
        if !assignments.is_empty() {
            let ack = request(
                &s.server,
                &s.token,
                json!({
                    "op":"sync","version":res.version,"legacyManagers":assignments
                }),
            )
            .await?;
            if ack.version != res.version || ack.registry != res.registry {
                return Err(CHANGED.into());
            }
            s.update(&ack)?;
            res = ack;
        }
    }
    let inverse = s.wire.iter().map(|(id, wire)| (*wire, *id)).collect();
    let mut remote = remap(wire_remote.clone(), &inverse)?;
    if let Some(action) = resolve {
        action.validate_revision(s, &remote, res.version)?;
    }
    if s.parked.is_some() {
        park(state, g, s, false)?;
    }
    let mut accepted = BTreeMap::new();
    let ordinary = selected.is_empty() && edit.is_none() && resolve.is_none();
    // Pairing forces a snapshot without selecting or editing any profile.
    // Preserve fresh observations from the live vault just as in a normal sync.
    let allow_refresh = ordinary || checkpoint || resolve.is_some_and(|a| a.transfer_only(&remote));
    // Recovery may retire an intent during this very pass. Keep the same
    // snapshot rules on both sides of the network request.
    let reviewed = s.intents.values().map(|intent| intent.id).collect();
    let (mut local, protected_ids, initial, full_snapshot, candidate) = unlocked(state, g, |v| {
        if let Some(IndexEdit::KeepEmail {
            account,
            email,
            version,
            edit,
        }) = &edit
        {
            let a = crate::get_account(&v.book.accounts, *account)?;
            v.check_edit_version(a, Some(edit))?;
            if s.version != *version
                || res.version != *version
                || !s.held.contains(account)
                || !remote.get(account).is_some_and(|r| r.info.email == *email)
                || a.pending_disconnect().is_some()
                || a.link
                    .as_ref()
                    .is_some_and(|l| !l.email.eq_ignore_ascii_case(&a.info.email))
            {
                return Err("资料已变化或本机关联待清理，请重新同步后核对邮箱。".into());
            }
        }
        // Record personal ownership before recovering a first upload into the shared baseline.
        remember_local(s, &v.book.accounts);
        // An earlier push may have committed on the server but lost its reply.
        // Only adopt its exact, unchanged personal row from this device.
        for (id, version) in &s.publishing {
            if let (Some(r), Ok(a)) = (remote.get(id), crate::get_account(&v.book.accounts, *id)) {
                if r.origin == s.device
                    && v.check_edit_version(a, Some(version)).is_ok()
                    && a.info.email.eq_ignore_ascii_case(&r.info.email)
                {
                    s.base.insert(*id, r.clone());
                }
            }
        }
        let batch = match &mut edit {
            Some(IndexEdit::PublishBatch(b)) => Some(&mut **b),
            _ => None,
        };
        accepted = publish::select(s, v, &remote, selected, batch)?;
        let candidate = if let Some(action) = resolve {
            let r = remote.get(&action.account).ok_or(CHANGED)?;
            if let Some(i) = s.intents.get(&s.group(r)) {
                let a = crate::get_account(&v.book.accounts, i.id)?;
                v.check_edit_version(a, Some(&i.version))?;
                if s.shared(&i.id) || !a.info.email.eq_ignore_ascii_case(&r.info.email) {
                    return Err(CHANGED.into());
                }
                Some(a.clone())
            } else {
                None
            }
        } else {
            None
        };
        for a in &v.book.accounts {
            let id = a.info.id;
            if remote.contains_key(&id)
                && (!s.base.contains_key(&id) || s.private_collisions.contains(&id))
                && !s.receiving.contains(&id)
            {
                // Stage a collision separately. On re-pair, apply() can prove
                // exact continuity against the latest locked vault.
                let mut team = remote.remove(&id).ok_or(BAD)?;
                let temp = Uuid::new_v4();
                team.info.id = temp;
                remote.insert(temp, team);
                let wire = s.wire.remove(&id).unwrap_or(id);
                s.wire.insert(temp, wire);
                s.private_collisions.remove(&id);
            }
        }
        Ok((
            {
                let mut local = rows(s, &v.book.accounts, &accepted);
                for account in &v.book.accounts {
                    let id = &account.info.id;
                    if !s.shared(id) || s.held.contains(id) {
                        continue;
                    }
                    if let (Some(row), Some(events)) = (local.get_mut(id), v.book.history.get(id)) {
                        row.merge_local_history(s.device, account, events);
                    }
                }
                local
            },
            v.book
                .accounts
                .iter()
                .filter(|a| protected(a))
                .map(|a| a.info.id)
                .collect::<HashSet<_>>(),
            sync_guard(s, &v.book.accounts, allow_refresh, &reviewed)?,
            (allow_refresh && diagnostics_enabled())
                .then(|| digest(&v.book.accounts))
                .transpose()?,
            candidate,
        ))
    })?;
    let selected = &accepted;
    let mut original = local.clone();
    if !selected.is_empty() {
        unlocked(state, g, |v| {
            allocate_numbers(&remote, &v.book, selected, &mut local);
            Ok(())
        })?;
    }
    // Recheck the fresh team role before publishing an offline action.
    for (id, r) in &remote {
        if let Some(a) = local.get_mut(id) {
            if a.info.team_archive != r.info.team_archive
                && (!s.role_allows_account(r) || !s.can_manage(*id))
            {
                a.info.team_archive = r.info.team_archive.clone();
            }
        }
    }
    if s.end().is_some() {
        // A change of access may have happened during an offline edit.
        for (id, r) in &remote {
            if s.role_allows_account(r) {
                continue;
            }
            if let Some(a) = local.get_mut(id) {
                if let Some(old) = s.base.get(id) {
                    a.info.number = old.info.number.clone();
                } else {
                    a.info.number = r.info.number.clone();
                }
            }
        }
    }
    isolate_rebinds(s, &local, &remote, &protected_ids);
    original.retain(|id, _| !s.held.contains(id));
    diagnostics::stage("merge");
    // Authorizations and saved instance snapshots are never an automatic source.
    let manual = monitor::prepare(state, g, s, &mut local)?;
    let Merge {
        shared: mut merged,
        conflicts,
    } = merge(s, &local, &remote, &protected_ids)?;
    let resolution = resolve
        .map(|a| resolve_rows(s, &remote, &mut merged, a, candidate.as_ref()))
        .transpose()?;
    if s.protocol >= 2 {
        let joined = s
            .devices
            .iter()
            .find(|d| d.id == s.device)
            .map_or(0, |d| d.joined);
        if let Some(times) = state
            .usage_cache
            .lock()
            .ok()
            .and_then(|c| c.as_ref()?.activity(g))
        {
            for (id, at) in times {
                if let Some(row) = merged
                    .get_mut(&id)
                    .filter(|_| s.shared(&id) && !s.held.contains(&id))
                {
                    let since = s.claims[&s.group(row)]["introduced"]
                        .as_u64()
                        .unwrap_or(s.last);
                    if at >= since.max(joined)
                        && at <= now()
                        && at > row.activity.get(&s.device).copied().unwrap_or(0)
                    {
                        row.activity.insert(s.device, at);
                    }
                }
            }
        }
    }
    let mut kept_email = None;
    if let Some(edit) = edit {
        // Apply the number to the proposed snapshot only. A rejected write must
        // not leave an unsynced number in the local vault.
        match edit {
            IndexEdit::PublishBatch(_) | IndexEdit::Checkpoint(_) => {}
            IndexEdit::KeepEmail { account, .. } => {
                let mine = local.get(&account).ok_or(CHANGED)?;
                keep_email(s, &remote, &mut merged, mine)?;
                original.insert(account, mine.clone());
                kept_email = Some(account);
            }
            IndexEdit::Withdraw(id) => {
                checked_index_row(s, &remote, id)?;
                merged.remove(&id);
            }
            IndexEdit::Renumber(id, number) => {
                apply_numbers(s, &remote, &mut merged, BTreeMap::from([(id, number)]))?;
            }
            IndexEdit::Compact(changes) => {
                if !conflicts.is_empty() || digest(&merged)? != digest(&remote)? {
                    return Err("有待同步的团队资料，请在客户端同步后重新预览编号。".into());
                }
                apply_numbers(s, &remote, &mut merged, changes)?;
            }
        }
    }
    if s.end().is_some() {
        for (id, r) in &remote {
            if s.role_allows_account(r) {
                continue;
            }
            merged.entry(*id).or_insert_with(|| r.clone()).info.number = r.info.number.clone();
        }
        number(&mut merged, &remote);
    }
    if checkpoint {
        // A re-pull must not silently adopt a profile edit made in the queue.
        if let Some(retry) = round.as_deref_mut() {
            if *retry.checkpoint_guard.get_or_insert(initial) != initial {
                return Err(CHANGED.into());
            }
        }
    }
    let check = |v: &Vault, s: &Local| -> Result<()> {
        if sync_guard(s, &v.book.accounts, allow_refresh, &reviewed)? != initial {
            Err(if ordinary { LOCAL_EDIT } else { CHANGED }.into())
        } else {
            Ok(())
        }
    };
    // A successful response may have been lost before we committed the local vault.
    // Match only this vault's random receipt and the exact reviewed local edit.
    let recovered = unlocked(state, g, |v| {
        let mut pair = None;
        for (id, r) in &remote {
            let group = s.group(r);
            if let Some(intent) = s
                .intents
                .get(&group)
                .filter(|i| i.completed(&s.claims[&group], s.device))
            {
                if v.book.accounts.iter().any(|a| {
                    a.info.id == intent.id
                        && a.info.email.eq_ignore_ascii_case(&r.info.email)
                        && v.check_edit_version(a, Some(&intent.version)).is_ok()
                }) {
                    pair = Some((*id, intent.id));
                    break;
                }
                // A subsequent local change requires another deliberate reconciliation.
                s.intents.remove(&group);
            }
        }
        Ok(pair)
    })?;
    let confirmed = resolve
        .zip(candidate.as_ref())
        .map(|(a, c)| (a.account, c.info.id))
        .or(recovered);
    if confirmed.is_some() || resolve.is_some() {
        unlocked(state, g, |v| {
            let mut draft = s.clone();
            fold_local(
                &mut draft,
                &v.book.accounts,
                &mut merged.clone(),
                &mut original.clone(),
                confirmed,
            )
            .map(|_| ())
        })?;
    }
    let mut dirty =
        resolution.is_some() || res.registry.is_none() || digest(&merged)? != digest(&remote)?;
    if dirty {
        describe_changes(&merged, &remote);
    }
    let push_age = now().checked_sub(s.last_upload).unwrap_or(u64::MAX);
    if dirty
        && !res.delta_sync.as_ref().is_some_and(|h| h.checkpoint)
        && background
        && ordinary
        && res.registry.is_some()
        && manual.is_empty()
        && s.pending.is_empty()
        && s.publishing.is_empty()
        && confirmed.is_none()
        && push_age < 300
        && routine_samples(&merged, &remote, s.device)?
    {
        // Keep the committed baseline equal to the server. The source observations
        // and activity ledger remain local and are reconsidered on each pull.
        merged = remote;
        dirty = false;
        let _ = ROUND.try_with(|r| r.borrow_mut().deferred = true);
    }
    let head = res.delta_sync.as_ref();
    let compatibility_snapshot = head.is_some_and(|h| !h.mixed() && (dirty || h.count > 0))
        && delta::needs_snapshot(s, &wire_remote, &merged);
    if dirty
        || head
            .is_some_and(|h| h.checkpoint || (checkpoint || compatibility_snapshot) && h.count > 0)
    {
        let wire = s.on_wire(&merged)?;
        let data = Zeroizing::new(serde_json::to_vec(&wire).map_err(|_| BAD)?);
        if (data.len() + 28).saturating_mul(4).div_ceil(3) > 4 * 1024 * 1024 {
            return Err("账号簿超出同步容量，已保留本机记录。".into());
        }
        let patch = if let Some(h) = head.filter(|_| {
            !checkpoint && !compatibility_snapshot && resolution.is_none() && res.registry.is_some()
        }) {
            h.encode(s, res.version, &wire_remote, &wire, data.len())?
        } else {
            None
        };
        let samples = patch.is_some() && head.is_some_and(delta::Head::mixed);
        let next = res
            .version
            .checked_add(if samples { 0 } else { 1 })
            .ok_or(BAD)?;
        let mut body = json!({"op":"sync","version":res.version});
        let index = s.registry(&wire);
        if let Some(h) = head {
            body["deltaCount"] = json!(h.count);
        }
        let expected_count = if let Some(cipher) = patch {
            body["delta"] = Value::String(cipher);
            body["samples"] = json!(samples);
            if samples {
                body["sampleCursor"] = json!(head.ok_or(BAD)?.count + 1);
            }
            if res.registry.as_ref() != Some(&index) {
                body["registry"] = json!(&index);
            }
            head.ok_or(BAD)?.count + 1
        } else {
            body["payload"] =
                Value::String(seal(&s.key, &format!("book/1/{}/{next}", s.book), &data)?);
            body["registry"] = json!(&index);
            0
        };
        unlocked(state, g, |v| check(v, s))?;
        let mut legacy_group = None;
        if let Some(mut r) = resolution {
            if candidate.is_some() && s.end().is_none() {
                if res.direct_claim {
                    r["direct"] = json!(true);
                } else {
                    legacy_group = Some(r["group"].as_str().ok_or(BAD)?.to_owned());
                }
            }
            body["resolve"] = r;
        }
        // Older servers require an outstanding request. Only create it after
        // explicit confirmation and after the local merge has been validated.
        let pushed = async {
            if let Some(group) = &legacy_group {
                let ack = request(&s.server, &s.token, json!({"op":"claim","group":group})).await?;
                if ack.version != res.version
                    || !ack
                        .devices
                        .iter()
                        .any(|d| d.id == s.device && d.end.is_none())
                {
                    return Err(CHANGED.into());
                }
                unlocked(state, g, |v| check(v, s))?;
            }
            let turn = if res.write_turns && head.is_some() {
                let count = head.ok_or(BAD)?.count;
                let start = std::time::Instant::now();
                let grant: WriteTurn = exchange(
                    &client,
                    &s.server,
                    &s.token,
                    json!({"op":"prepareSync","version":res.version,"deltaCount":count}),
                    RequestMode::Normal,
                )
                .await?;
                let _ = ROUND
                    .try_with(|r| r.borrow_mut().queue_ms += start.elapsed().as_millis() as u64);
                if grant.book != s.book || grant.device != s.device || grant.version < res.version {
                    return Err(BAD.into());
                }
                if grant.version != res.version || grant.delta_count != count {
                    if grant.write_turn.is_some() || !(0..=64).contains(&grant.delta_count) {
                        return Err(BAD.into());
                    }
                    if let Some(round) = round {
                        round.previous = Some(VerifiedPull {
                            version: res.version,
                            samples: head.ok_or(BAD)?.cursor(),
                            rows: wire_remote,
                        });
                    }
                    return Err(PREPARE_STALE.into());
                }
                Some(grant.write_turn.ok_or(BAD)?)
            } else {
                None
            };
            // Only a real upload can have a missing acknowledgement. A stale
            // preflight must not leave a speculative wire ID in the vault.
            unlocked(state, g, |v| {
                check(v, s)?;
                if !selected.is_empty() {
                    let mut previous = load(v, &state.path)?.ok_or(BAD)?;
                    publish::remember(&mut previous, s, selected);
                    store(v, &state.path, &previous)?;
                }
                Ok(())
            })?;
            let _ = ROUND.try_with(|r| {
                let mut stats = r.borrow_mut();
                stats.uploads += 1;
                if let Some(cipher) = body["delta"].as_str() {
                    stats.deltas += 1;
                    stats.samples += usize::from(samples);
                    stats.upload_bytes += cipher.len();
                } else {
                    stats.upload_bytes += body["payload"].as_str().map_or(0, str::len);
                }
            });
            request_with(
                &client,
                &s.server,
                &s.token,
                body,
                turn.map_or(RequestMode::Normal, RequestMode::Write),
            )
            .await
        }
        .await;
        if pushed.is_err() {
            if let Some(group) = legacy_group {
                let _ = request(&s.server, &s.token, json!({"op":"retract","group":group})).await;
            }
        }
        res = pushed?;
        s.update(&res)?;
        if res.version != next
            || res.registry.as_ref() != Some(&index)
            || res.delta_sync.as_ref().map_or(0, |h| h.count) != expected_count
            || res.delta_sync.as_ref().is_some_and(|h| h.samples) != samples
        {
            return Err(BAD.into());
        }
        s.last_upload = now();
    }
    diagnostics::stage("commit");
    s.sample_count = res.delta_sync.as_ref().map_or(0, delta::Head::cursor);
    unlocked(state, g, |v| {
        check(v, s)?;
        if let Some(before) = full_snapshot {
            if digest(&v.book.accounts)? != before {
                REFRESHES_DURING_SYNC.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if let Some(id) = kept_email {
            s.held.remove(&id);
        }
        let hidden = fold_local(s, &v.book.accounts, &mut merged, &mut original, confirmed)?;
        s.private_collisions
            .retain(|id| merged.contains_key(id) && !selected.contains_key(id));
        apply(
            v,
            state,
            s,
            SyncResult {
                merged,
                local: original,
                hidden,
                version: res.version,
                conflicts,
            },
        )
    })?;
    monitor::acknowledge(state, g, &manual);
    distribution::refresh(&client, s, &res, &s.base).await
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Create {
        server: String,
        name: String,
        code: Secret,
    },
    Join {
        server: String,
        name: String,
        code: Secret,
    },
    ChangeServer {
        server: String,
    },
    Heartbeat {
        cursor: Option<(i64, i64)>,
    },
    Sync {
        #[serde(default)]
        background: bool,
    },
    Distribute {
        id: Uuid,
        version: i64,
        expected: Vec<Uuid>,
        accounts: Vec<Uuid>,
    },
    Publish {
        #[serde(default)]
        partial: bool,
        #[serde(default)]
        independent: BTreeMap<Uuid, Uuid>,
        versions: BTreeMap<Uuid, String>,
    },
    Withdraw {
        account: Uuid,
    },
    Pair {
        #[serde(default)]
        external: bool,
        #[serde(default)]
        primary: bool,
        end: Option<u64>,
    },
    Suspend {
        id: Uuid,
        suspended: bool,
    },
    Access {
        #[serde(default)]
        external: bool,
        #[serde(default)]
        primary: bool,
        id: Uuid,
        end: Option<u64>,
    },
    Claim {
        account: Uuid,
        local: Uuid,
        version: String,
    },
    SubmitApproval {
        account: Uuid,
        local: Uuid,
    },
    Retract {
        account: Uuid,
    },
    Resolve {
        decision: Resolve,
    },
    Review {
        account: Uuid,
        id: Uuid,
        approve: bool,
    },
    Renumber {
        account: Uuid,
        number: String,
    },
    Cancel,
    RenameDevice {
        id: Uuid,
        expected: String,
        name: String,
    },
    Rename {
        name: String,
    },
    Color {
        #[serde(default)]
        color: Option<String>,
    },
    LocalNumber {
        account: Uuid,
        number: String,
    },
    ScanDuplicates,
    MergeDuplicates {
        selection: BTreeMap<Uuid, String>,
        #[serde(default, rename = "useTeam")]
        use_team: bool,
    },
    AdoptTeam {
        selection: BTreeMap<Uuid, duplicates::Choice>,
        #[serde(default)]
        reviewed: bool,
    },
    ClearClaims {
        #[serde(default)]
        account: Option<Uuid>,
    },
    Remove {
        id: Uuid,
    },
    KeepEmail {
        account: Uuid,
        email: String,
        version: i64,
        edit: String,
    },
    AcceptEmail {
        account: Uuid,
        email: String,
        version: i64,
        edit: String,
    },
    Detach,
}
#[tauri::command]
pub fn copy_pair_code(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    generation: u64,
    code: String,
    expires: u64,
) -> Result<()> {
    let code = Zeroizing::new(code);
    if window.label() != "main" || code.len() != 43 || B64.decode(code.as_bytes()).is_err() {
        return Err("请在账号簿主窗口复制有效的配对码。".into());
    }
    unlocked(&state, generation, |vault| {
        let local = load(vault, &state.path)?.ok_or(CHANGED)?;
        if !local.primary || local.expires != Some(expires) || expires <= now() {
            return Err("配对码已失效，请重新生成。".into());
        }
        vault.activity();
        crate::copy_and_clear(app, &code)
    })
}

#[tauri::command]
pub async fn device_action(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    action: Action,
    generation: u64,
    scheduled_retry: Option<bool>,
) -> Result<Value> {
    let syncing = matches!(action, Action::Sync { .. });
    let checking = matches!(action, Action::Heartbeat { .. });
    let automatic = matches!(
        action,
        Action::Sync { background: true } | Action::Heartbeat { .. }
    ) || (syncing && scheduled_retry == Some(true));
    let voluntary = matches!(action, Action::Detach);
    // Ordinary sync can be 8–12 minutes apart. Reuse the existing presence
    // exchange for a fresh encrypted badge, even with the window minimized.
    if checking || syncing {
        let at = now();
        let enabled = unlocked(&state, generation, |vault| {
            Ok(load(vault, &state.path)?.is_some_and(|s| {
                s.device_pass
                    && s.parked.is_none()
                    && !s.leaving
                    && !s.leave_requested
                    && s.devices.iter().any(|d| {
                        d.id == s.device && !d.suspended && d.end.is_none_or(|end| end > at)
                    })
            }))
        });
        if matches!(enabled, Ok(true)) {
            crate::usage_commands::refresh_badge(app.clone(), generation, at / 60 * 60).await;
        }
    }
    let operation = diagnostics::operation(&action);
    let signal = timeline::action(&action);
    let started = std::time::Instant::now();
    let (mut result, stats) = ROUND
        .scope(Default::default(), async {
            let result = process(&state, action, generation).await;
            (result, ROUND.with(|r| r.take()))
        })
        .await;
    let reply = result.as_ref().ok();
    let reason = result.as_ref().err().map(String::as_str);
    let duration_ms = started.elapsed().as_millis() as u64;
    let retry = match reason {
        Some(INTERRUPTED) if checking => Some("network"),
        _ => reason.and_then(retry_kind).filter(|_| automatic),
    };
    let quiet = stats.device.is_some_and(|device| {
        state.team_activity.observe(
            generation,
            device,
            signal.filter(|_| reason.is_none()),
            reason.map(|r| timeline::Signal::failure(r, &stats, operation, duration_ms, retry)),
            (stats.requests > 0).then_some(started),
        )
    });
    let event = json!({
        "operation":operation, "at":now(), "durationMs":duration_ms,
        "outcome":diagnostics::outcome(reason),"retry":retry,"quiet":quiet,
        "phase":stats.phase,"stage":stats.stage, "requests":stats.requests,"lastHttpStatus":stats.http,"lockWaitMs":stats.lock_ms,
        "responseHeadersMs":stats.transfer.headers_ms,"firstByteMs":stats.transfer.first_byte_ms,
        "responseBytes":stats.transfer.bytes,"contentLength":stats.transfer.content_length,
        "downloadMs":stats.transfer.download_ms,"compactHeartbeat":stats.compact_heartbeat,
        "uploads":stats.uploads,"encryptedBytes":stats.upload_bytes,"deltas":stats.deltas,"samples":stats.samples,
        "changes":stats.changes,
        "conflicts":stats.conflicts,"reconnects":stats.reconnects,"deferred":stats.deferred,
        "conflictWaitMs":stats.conflict_wait_ms,"queueMs":stats.queue_ms,"rebases":stats.rebases,"resumedPulls":stats.resumed_pulls,
        "version":reply.and_then(|r|r["version"].as_i64()),
        "protocol":reply.and_then(|r|r["protocol"].as_u64()),
        "skipped":reply.and_then(|r|r["skipped"].as_object()).map(|m|m.len()),
        "publishDecisions":reply.and_then(diagnostics::decisions),
        "concurrentRefreshes":REFRESHES_DURING_SYNC.load(std::sync::atomic::Ordering::Relaxed),
    });
    state.sync_history.record(generation, event.clone());
    if syncing && diagnostics_enabled() {
        static HISTORY: std::sync::Mutex<std::collections::VecDeque<Value>> =
            std::sync::Mutex::new(std::collections::VecDeque::new());
        if let Ok(mut history) = HISTORY.lock() {
            if history.len() >= 12 {
                history.pop_front();
            }
            history.push_back(event);
            if let Ok(data) = serde_json::to_vec(&*history) {
                let _ = crate::vault::write_atomic(
                    &state.path.with_file_name("device-sync-status.json"),
                    &data,
                );
            }
        }
    }
    crate::credential_window::close_missing(&app);
    if result
        .as_ref()
        .is_err_and(|e| matches!(e.as_str(), SUSPENDED | DISTRIBUTION_REQUIRED))
    {
        crate::credential_window::close_all(&app);
        use tauri::Emitter;
        let _ = app.emit("personal-changed", ());
    }
    match &result {
        Ok(_) if voluntary => notify_disconnect(&app, LEFT),
        Err(reason) if ended(reason) => notify_disconnect(&app, reason),
        _ => {}
    }
    if let Err(reason) = &result {
        if let Some(kind) = retry {
            return Ok(json!({"retry":reason, "kind":kind,"quiet":quiet}));
        }
    } else if syncing {
        if let Ok(Value::Object(view)) = &mut result {
            if stats.conflicts + stats.rebases > 0 || stats.reconnects > 0 {
                view.insert(
                    "recovery".into(),
                    json!({
                        "rebases":stats.conflicts + stats.rebases, "reconnects":stats.reconnects
                    }),
                );
            }
        }
    }
    result
}
// Persist only locally generated material before the one-time server transaction.
// Retrying the same server and code after a crash uses the same device and book key.
#[derive(Serialize, Deserialize)]
struct Enrollment {
    token: Secret,
    key: Key,
}

fn enrollment(
    v: &Vault,
    path: &Path,
    server: &str,
    code: &str,
    create: bool,
) -> Result<(Enrollment, std::path::PathBuf)> {
    let (storage, file) = v.device_store(path)?;
    let id = HEXLOWER.encode(&Sha256::digest(
        serde_json::to_vec(&(server, code, create)).map_err(|_| BAD)?,
    ));
    let file = file.with_extension(format!("{id}.pending"));
    if file.try_exists().map_err(|_| BAD)? {
        return Ok((storage.read(&file).ok_or(BAD)?, file));
    }
    let pending = Enrollment {
        token: Zeroizing::new(HEXLOWER.encode(&*random())),
        key: random(),
    };
    storage.write(&file, &pending)?;
    Ok((pending, file))
}

impl Response {
    fn claims_changed(&self, local: &Value) -> Result<bool> {
        let Some(hint) = &self.heartbeat else {
            return Ok(self.claims != *local);
        };
        // Both sides sort recursively, regardless of serde_json feature flags.
        let mut canonical = local.clone();
        canonical.sort_all_objects();
        Ok(HEXLOWER.encode(&digest(&canonical)?) != hint.claims_hash)
    }
}

// Older servers ignore the heartbeat header and send a normal pull. Its
// cursor is private to this loop and never used to restore the account book.
async fn heartbeat(state: &AppState, g: u64, cursor: Option<(i64, i64)>) -> Result<Value> {
    let read = || unlocked(state, g, |v| load(v, &state.path));
    let Some(s) = read()? else {
        return Ok(Value::Null);
    };
    let _ = ROUND.try_with(|r| r.borrow_mut().device = Some(s.device));
    if s.leaving || s.leave_requested {
        return Ok(json!({"resume":true}));
    }
    let (version, samples) = cursor
        .filter(|(v, n)| *v > s.version || (*v == s.version && *n > s.sample_count))
        .unwrap_or((s.version, s.sample_count));
    let mut pull = json!({"op":"sync","version":version,"sampleCursor":samples});
    if s.parked.is_none() && s.external() {
        pull["deliveryCursor"] = json!(s.delivery_cursor);
    }
    if state.devices.try_lock().is_ok() {
        attach_report(state, g, &s, &mut pull, true)?;
    }
    let started = std::time::Instant::now();
    if s.monitor_leases {
        pull["monitor"] = monitor::offer(state, g, &s)?;
    }
    let mode = if s.external() {
        RequestMode::Normal
    } else {
        RequestMode::Heartbeat
    };
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        request_with(
            &crate::team::http_client()?,
            &s.server,
            &s.token,
            pull,
            mode,
        ),
    )
    .await
    .unwrap_or_else(|_| Err(PULL_TIMEOUT.into()));
    let same = |current: &Local| {
        current.device == s.device
            && current.book == s.book
            && current.server == s.server
            && !current.leaving
            && !current.leave_requested
    };
    let res = match response {
        Ok(res) => res,
        Err(reason) => {
            if !matches!(
                reason.as_str(),
                SUSPENDED | DISTRIBUTION_REQUIRED | REMOVED | EXPIRED
            ) && !s.end().is_some_and(|end| end <= now())
            {
                return Err(reason);
            }
            if !read()?.as_ref().is_some_and(same) {
                return Ok(Value::Null);
            }
            state.device_revoked.notify_waiters();
            let _guard = state.devices.lock().await;
            let Some(mut latest) = read()?.filter(same) else {
                return Ok(Value::Null);
            };
            return expire_on_error(state, g, &mut latest, Err(reason));
        }
    };
    let _ = ROUND.try_with(|r| r.borrow_mut().compact_heartbeat = Some(res.heartbeat.is_some()));
    s.validate_identity(&res)?;
    let Some(latest) = read()?.filter(same) else {
        return Ok(Value::Null);
    };
    if res.external() {
        let Ok(_guard) = state.devices.try_lock() else {
            return Ok(json!({"resume":true}));
        };
        let Some(mut current) = read()?.filter(same) else {
            return Ok(Value::Null);
        };
        if current.last != s.last
            || current.version != s.version
            || current.delivery_cursor != s.delivery_cursor
        {
            return Ok(json!({"resume":true}));
        }
        current.update(&res)?;
        if current.parked.is_none()
            && res.distribution
            && res.delivery_cursor.is_some()
            && res.delivery_cursor == current.delivery_cursor
            && res.deliveries.is_none()
            && res.registry.as_ref() == Some(&current.registry(&current.on_wire(&current.base)?))
        {
            current.version = res.version;
            unlocked(state, g, |v| store(v, &state.path, &current))?;
        } else {
            distribution::receive(state, g, &mut current, &res)?;
        }
        return Ok(json!({"cursor":[res.version,0]}));
    }
    if latest.external() || latest.parked.is_some() {
        return Ok(json!({"resume":true}));
    }
    if let Some(leases) = &res.leases {
        monitor::accept(state, g, &latest, leases, started)?;
    }
    // Presence-only updates would drop the departing device but leave its old
    // claims in the cache. Refresh membership, ownership and history together.
    if s.devices
        .iter()
        .any(|old| !res.devices.iter().any(|d| d.id == old.id))
        && res.claims_changed(&s.claims)?
    {
        return Ok(json!({"resume":true}));
    }
    let (samples, checkpoint) = match (&res.heartbeat, &res.delta_sync) {
        (Some(hint), _) => (hint.sample_cursor, hint.checkpoint),
        (_, Some(head)) => (head.cursor(), head.checkpoint),
        _ => (0, false),
    };
    let cursor = (res.version, samples);
    let changed = cursor != (latest.version, latest.sample_count)
        || checkpoint
        || res.claims_changed(&latest.claims)?;
    // Never replace membership data written by a concurrent sync or admin action.
    if let Ok(_guard) = state.devices.try_lock() {
        unlocked(state, g, |v| {
            if let Some(mut current) = load(v, &state.path)?.filter(same) {
                if current.parked.is_none()
                    && current.version == s.version
                    && current.last == s.last
                    && digest(&current.devices)? == digest(&s.devices)?
                {
                    current.update_presence(&res);
                    store(v, &state.path, &current)?;
                }
            }
            Ok(())
        })?;
    }
    // A hint only. A normal pull still validates and commits the revision.
    Ok(json!({"cursor":cursor,"changed":changed}))
}

async fn process(state: &AppState, action: Action, generation: u64) -> Result<Value> {
    diagnostics::stage("local");
    if let Action::Heartbeat { cursor } = action {
        return heartbeat(state, generation, cursor).await;
    }
    if let Action::ChangeServer { server } = &action {
        replacement_server(server)?;
        unlocked(state, generation, |_| Ok(()))?;
        state.cancel_background_sync.notify_waiters();
    }
    let waiting = std::time::Instant::now();
    let _guard = state.devices.lock().await;
    let _ = ROUND.try_with(|r| r.borrow_mut().lock_ms = waiting.elapsed().as_millis() as u64);
    match &action {
        Action::ScanDuplicates => return duplicates::run(state, generation, None),
        Action::MergeDuplicates {
            selection,
            use_team,
        } => return duplicates::run(state, generation, Some((selection, *use_team))),
        _ => {}
    }
    let current = unlocked(state, generation, |v| load(v, &state.path))?;
    let _ = ROUND.try_with(|r| r.borrow_mut().device = current.as_ref().map(|s| s.device));
    let create = matches!(action, Action::Create { .. });
    let mut issued = None;
    let mut s = match action {
        Action::ChangeServer { server } => {
            let paired = current.ok_or("请先创建或加入设备空间。")?;
            if paired.leaving || paired.leave_requested {
                return Err("当前设备正在断开连接，无法更换同步地址。".into());
            }
            let server = replacement_server(&server)?;
            if server == paired.server {
                return Ok(paired.view());
            }
            let verified_version = verify_replacement_server(&paired, &server).await?;
            return unlocked(state, generation, |vault| {
                let mut latest = load(vault, &state.path)?.ok_or(CHANGED)?;
                if latest.book != paired.book
                    || latest.device != paired.device
                    || latest.server != paired.server
                    || latest.version > verified_version
                    || latest.leaving
                    || latest.leave_requested
                {
                    return Err(CHANGED.into());
                }
                latest.server = server;
                store(vault, &state.path, &latest)?;
                Ok(latest.view())
            });
        }
        Action::Create { server, name, code } | Action::Join { server, name, code } => {
            if current.is_some() {
                return Err("当前账号库已经配对。".into());
            }
            let server = crate::team::normalize_server_url(&server)
                .map_err(|_| "请输入有效的 HTTPS 服务地址。")?;
            if server.is_empty() {
                return Err("请输入设备同步服务地址。".into());
            }
            let name = device_name(&name)?;
            let cleaned_code: String = code
                .chars()
                .filter(|c| {
                    !c.is_whitespace() && !matches!(c, '\u{feff}' | '\u{200b}'..='\u{200d}')
                })
                .collect();
            let normalized_code = if create {
                cleaned_code.to_ascii_lowercase()
            } else {
                cleaned_code
                    .strip_suffix('=')
                    .unwrap_or(&cleaned_code)
                    .to_owned()
            };
            let code = normalized_code.as_str();
            let body = if create {
                if HEXLOWER
                    .decode(code.as_bytes())
                    .map_or(true, |b| b.len() != 32)
                {
                    return Err("请检查服务端开通码。".into());
                }
                json!({"op":"create","name":name,"setup":code})
            } else {
                if B64.decode(code.as_bytes()).map_or(true, |b| b.len() != 32) {
                    return Err("请检查配对码。".into());
                }
                json!({"op":"join","name":name,"ticket":ticket(code)})
            };
            let (
                Enrollment {
                    token,
                    key: creation_key,
                },
                pending,
            ) = unlocked(state, generation, |v| {
                enrollment(v, &state.path, &server, code, create)
            })?;
            let mut res = request(&server, &token, body).await?;
            normalize_names(&mut res.devices);
            if create && !res.primary {
                return Err(BAD.into());
            }
            let key = if create {
                creation_key
            } else {
                let bytes = open(
                    &wrap_key(code),
                    &format!("pair/1/{}", res.book),
                    res.wrapped.as_deref().ok_or(BAD)?,
                )?;
                Zeroizing::new(bytes.as_slice().try_into().map_err(|_| BAD)?)
            };
            let s = Local {
                distribution: res.distribution,
                external_devices: res.external_devices,
                delivery_cursor: None,
                withdrawn_desktop: None,
                grants: res.grants.unwrap_or_default(),
                server,
                token,
                key,
                book: res.book,
                device: res.device,
                primary: res.primary,
                devices: res.devices,
                version: 0,
                expires: None,
                last: 0,
                last_upload: 0,
                sample_count: 0,
                base: Rows::new(),
                private_collisions: HashSet::new(),
                owned: Some(BTreeMap::new()),
                receiving: HashSet::new(),
                leaving: false,
                leave_requested: false,
                held: HashSet::new(),
                publishing: BTreeMap::new(),
                parked: None,
                device_access: res.device_access,
                device_color: res.device_color,
                can_rename_devices: res.can_rename_devices,
                monitor_leases: res.monitor_leases,
                announcements: res.announcements,
                announcement_epoch: res.announcement_epoch,
                announcement: res.announcement,
                clear_claims: res.clear_claims,
                idle_manager: res.idle_manager,
                wire: BTreeMap::new(),
                saved: BTreeMap::new(),
                saved_targets: BTreeMap::new(),
                alternatives: Rows::new(),
                intents: BTreeMap::new(),
                protocol: 0,
                primary_account_control: false,
                device_roles_v2: false,
                device_pass: res.device_pass,
                cluster_layouts: res.cluster_layouts,
                layouts: BTreeMap::new(),
                retain_manager: res.retain_manager,
                journal: None,
                claims: Value::Null,
                pending: BTreeMap::new(),
            };
            unlocked(state, generation, |v| store(v, &state.path, &s))?;
            let _ = std::fs::remove_file(pending);
            s
        }
        other => {
            let mut s = current.ok_or("请先创建或加入设备空间。")?;
            if s.leaving {
                disconnect(state, generation, &mut s)?;
                return Err(LEFT.into());
            }
            if matches!(other, Action::Detach) || s.leave_requested {
                let retry = s.leave_requested;
                if !retry && s.primary {
                    s.leave_requested = true;
                    unlocked(state, generation, |v| store(v, &state.path, &s))?;
                }
                diagnostics::stage("leave");
                let result = crate::team::http_client()?
                    .post(format!("{}/v1/device-books", s.server))
                    .bearer_auth(&*s.token)
                    .timeout(std::time::Duration::from_secs(5))
                    .header("content-type", "application/json")
                    .body(r#"{"op":"leave"}"#)
                    .send()
                    .await;
                if let Ok(res) = result {
                    if res.status().as_u16() == 403 {
                        s.leave_requested = false;
                        unlocked(state, generation, |v| store(v, &state.path, &s))?;
                        return Err("请先保留至少一台其他主设备。".into());
                    }
                    if retry && res.status().as_u16() == 401 {
                        // Older servers answer a repeated, already committed leave with a structured 401.
                        if control_reply(res)
                            .await
                            .is_some_and(|v| v["error"]["code"] == "unauthorized")
                        {
                            disconnect(state, generation, &mut s)?;
                            return Err(LEFT.into());
                        }
                        return Err(OFFLINE.into());
                    }
                    if res.status().is_success()
                        && control_reply(res).await.is_some_and(|v| v["left"] == true)
                    {
                        disconnect(state, generation, &mut s)?;
                        if retry {
                            return Err(LEFT.into());
                        }
                        return Ok(Value::Null);
                    }
                }
                if s.primary {
                    return Err("退出请求待确认，将自动重试。请联网并保留另一台主设备。".into());
                }
                disconnect(state, generation, &mut s)?;
                return Ok(Value::Null);
            }
            if s.parked.is_some() && !matches!(other, Action::Sync { .. }) {
                return Err(SUSPENDED.into());
            }
            if s.external()
                && !matches!(
                    other,
                    Action::Sync { .. }
                        | Action::Color { .. }
                        | Action::Rename { .. }
                        | Action::LocalNumber { .. }
                        | Action::AcceptEmail { .. }
                )
            {
                return Err(distribution::LIMITED.into());
            }
            let body = match other {
                Action::Distribute {
                    id,
                    version,
                    expected,
                    accounts,
                } => Some(distribution::distribute(
                    &s, id, version, expected, accounts,
                )?),
                Action::KeepEmail {
                    account,
                    email,
                    version,
                    edit,
                } => {
                    if !s.held.contains(&account) || s.version != version {
                        return Err(CHANGED.into());
                    }
                    sync_selection(
                        state,
                        generation,
                        &mut s,
                        &BTreeMap::new(),
                        Some(IndexEdit::KeepEmail {
                            account,
                            email,
                            version,
                            edit,
                        }),
                        None,
                    )
                    .await?;
                    return Ok(s.view());
                }
                Action::AcceptEmail {
                    account,
                    email,
                    version,
                    edit,
                } => {
                    unlocked(state, generation, |v| {
                        let incoming = s.base.get(&account).ok_or(CHANGED)?;
                        if s.version != version
                            || incoming.info.email != email
                            || !s.held.contains(&account)
                        {
                            return Err(CHANGED.into());
                        }
                        let row = crate::get_account(&v.book.accounts, account)?;
                        v.check_edit_version(row, Some(&edit))?;
                        if row.link.is_some() {
                            return Err("请先清理旧邮箱的历史关联，再确认团队换绑。".into());
                        }
                        let mut book = v.book.clone();
                        let updated = crate::get_account_mut(&mut book.accounts, account)?;
                        // Keep the verified owner and local UUID as historical anchors only.
                        updated.info = incoming.info.profile.clone();
                        updated.info.team_subscription = None;
                        apply_archive(updated);
                        updated.password = incoming.password.clone();
                        updated.totp = incoming.totp.clone();
                        updated.desktop = None;
                        updated.desktop_windows.clear();
                        updated.desktop_weeks.clear();
                        s.held.remove(&account);
                        s.pending.remove(&account);
                        let mut prev = load(v, &state.path)?.ok_or(BAD)?;
                        prev.journal = Some((digest(&book.accounts)?, Box::new(s.clone())));
                        store(v, &state.path, &prev)?;
                        v.commit(&state.path, book)?;
                        state.cancel_active_login(Some(&[account]));
                        store(v, &state.path, &s)
                    })?;
                    return Ok(s.view());
                }
                Action::LocalNumber { account, number } => {
                    if s.shared(&account) {
                        return Err("这是团队账号，请在团队账号中修改编号。".into());
                    }
                    let number = number.trim();
                    if number.is_empty()
                        || number.chars().count() > 32
                        || number.chars().any(char::is_control)
                    {
                        return Err("请输入 1 至 32 个字符的编号。".into());
                    }
                    unlocked(state, generation, |v| {
                        let mut book = v.book.clone();
                        if s.shared(&account) || s.private_collisions.contains(&account) {
                            return Err("这是团队账号，请在团队账号中修改编号。".into());
                        }
                        if book.accounts.iter().any(|a| {
                            a.info.id != account
                                && a.info.number.trim().eq_ignore_ascii_case(number)
                        }) {
                            return Err("该编号已被占用，请换一个编号。".into());
                        }
                        if s.owned.as_ref().is_some_and(|owned| {
                            owned
                                .iter()
                                .any(|(id, n)| *id != account && n.eq_ignore_ascii_case(number))
                        }) {
                            return Err("该编号已被保留，请换一个编号。".into());
                        }
                        let row = book
                            .accounts
                            .iter_mut()
                            .find(|a| a.info.id == account)
                            .ok_or(BAD)?;
                        row.info.number = number.to_owned();
                        row.info.updated_at = now();
                        let owned = s.owned.get_or_insert_with(BTreeMap::new);
                        owned.insert(account, number.to_owned());
                        store(v, &state.path, &s)?;
                        v.commit(&state.path, book)?;
                        Ok(())
                    })?;
                    return Ok(s.view());
                }
                Action::AdoptTeam {
                    selection,
                    reviewed,
                } => {
                    return duplicates::adopt(state, generation, &selection, reviewed);
                }
                Action::ClearClaims { account } => {
                    if s.end().is_some() {
                        return Err("临时设备不能清空认领申请。".into());
                    }
                    if !s.clear_claims {
                        return Err("当前设备同步服务不支持清空认领申请。".into());
                    }
                    let group = match account {
                        Some(id) => {
                            let base = s.base.get(&id).ok_or(CHANGED)?;
                            Some(s.tag("email/", &base.info.email))
                        }
                        None => None,
                    };
                    Some(json!({"op":"clearClaims","group":group}))
                }
                Action::Publish {
                    versions,
                    partial,
                    independent,
                } if !versions.is_empty() => {
                    let mut batch = publish::Batch {
                        independent,
                        ..Default::default()
                    };
                    sync_with_retries(
                        state,
                        generation,
                        &mut s,
                        SyncPlan::Publish {
                            selected: &versions,
                            batch: partial.then_some(&mut batch),
                        },
                    )
                    .await?;
                    let mut reply = s.view();
                    if partial {
                        let assigned: BTreeMap<_, _> = versions
                            .keys()
                            .filter_map(|id| {
                                s.base
                                    .get(id)
                                    .filter(|_| s.shared(id))
                                    .map(|r| (*id, &r.info.number))
                            })
                            .collect();
                        reply["assigned"] = json!(assigned);
                        reply["decisions"] = json!(batch.decisions);
                    }
                    return Ok(reply);
                }
                Action::Withdraw { account } => {
                    sync_selection(
                        state,
                        generation,
                        &mut s,
                        &BTreeMap::new(),
                        Some(IndexEdit::Withdraw(account)),
                        None,
                    )
                    .await?;
                    return Ok(s.view());
                }
                Action::Pair {
                    end,
                    primary,
                    external,
                } if s.primary && (!primary || s.device_access) => {
                    let code = Zeroizing::new(B64.encode(&*random()));
                    let wrapped = seal(&wrap_key(&code), &format!("pair/1/{}", s.book), &*s.key)?;
                    let mut body =
                        json!({"op":"pair","end":end,"ticket":ticket(&code),"wrapped":wrapped});
                    s.set_external(&mut body, end, external)?;
                    if primary {
                        body["primary"] = json!(true);
                    }
                    issued = Some(code);
                    Some(body)
                }
                Action::Access {
                    id,
                    end,
                    primary,
                    external,
                } if s.primary && id != s.device && (!primary || s.device_access) => {
                    let mut body = json!({"op":"access","id":id,"end":end});
                    s.set_external(&mut body, end, external)?;
                    if primary {
                        body["primary"] = json!(true);
                    }
                    Some(body)
                }
                Action::Suspend { id, suspended }
                    if s.device_access && s.end().is_none() && id != s.device =>
                {
                    Some(json!({"op":"suspend","id":id,"suspended":suspended}))
                }
                Action::Claim {
                    account,
                    local,
                    version,
                } if s.shared(&account) && !s.shared(&local) => {
                    if s.protocol < 2 {
                        return Err("请升级设备同步服务后再认领。".into());
                    }
                    let base = s.base.get(&account).ok_or(BAD)?;
                    let group = s.group(base);
                    let email = base.info.email.clone();
                    if s.held.contains(&account)
                        || s.intents.contains_key(&group)
                        || s.submitted(&group)
                    {
                        return Err("该账号已有待办或换绑待核对，请先处理。".into());
                    }
                    unlocked(state, generation, |v| {
                        let a = crate::get_account(&v.book.accounts, local)?;
                        v.check_edit_version(a, Some(&version))?;
                        if !a.info.email.eq_ignore_ascii_case(&email) {
                            return Err(CHANGED.into());
                        }
                        s.intents.insert(
                            group,
                            Intent {
                                id: local,
                                version,
                                receipt: Some(Uuid::new_v4()),
                                draft: true,
                            },
                        );
                        store(v, &state.path, &s)
                    })?;
                    return Ok(s.view());
                }
                Action::SubmitApproval { account, local }
                    if s.shared(&account) && s.end().is_some() =>
                {
                    let base = &s.base[&account];
                    let group = s.group(base);
                    let intent = s
                        .intents
                        .get(&group)
                        .filter(|i| i.draft && i.id == local)
                        .ok_or(CHANGED)?;
                    if s.held.contains(&account) || s.shared(&local) || s.submitted(&group) {
                        return Err(CHANGED.into());
                    }
                    unlocked(state, generation, |v| {
                        let a = crate::get_account(&v.book.accounts, local)?;
                        v.check_edit_version(a, Some(&intent.version))?;
                        if !a.info.email.eq_ignore_ascii_case(&base.info.email) {
                            return Err(CHANGED.into());
                        }
                        Ok(())
                    })?;
                    Some(json!({"op":"claim","group":group}))
                }
                Action::Retract { account } if s.shared(&account) => {
                    let group = s.group(&s.base[&account]);
                    if s.intents.remove(&group).is_some_and(|i| i.draft) && !s.submitted(&group) {
                        unlocked(state, generation, |v| store(v, &state.path, &s))?;
                        return Ok(s.view());
                    }
                    Some(json!({"op":"retract","group":group}))
                }
                Action::Resolve { decision } => {
                    let transfer = decision.transfer_only(&s.base);
                    let result = sync_inner(
                        state,
                        generation,
                        &mut s,
                        &BTreeMap::new(),
                        None,
                        Some(&decision),
                        None,
                    )
                    .await;
                    if transfer
                        && matches!(&result, Err(reason) if reason == CHANGED || reason == PREPARE_STALE || reason == REVISION_CONFLICT)
                    {
                        // The upload may already have committed. Reload from disk and
                        // reconcile once without resubmitting the transfer.
                        s = unlocked(state, generation, |v| load(v, &state.path))?.ok_or(BAD)?;
                        sync(state, generation, &mut s).await?;
                        if !decision.confirmed(&s) {
                            return Err(
                                "已同步最新资料，账号归属与选择不一致，请核对后重新移交。".into()
                            );
                        }
                    } else {
                        expire_on_error(state, generation, &mut s, result)?;
                    }
                    return Ok(s.view());
                }
                Action::Review {
                    account,
                    id,
                    approve,
                } if s.end().is_none() && s.shared(&account) => Some(
                    json!({"op":"review","group":s.tag("email/",&s.base.get(&account).ok_or(BAD)?.info.email),"id":id,"approve":approve}),
                ),
                Action::Renumber { account, number } => {
                    let number = number.trim();
                    if number.is_empty()
                        || number.chars().count() > 32
                        || number.chars().any(char::is_control)
                    {
                        return Err("请输入 1 至 32 个字符的编号。".into());
                    }
                    sync_selection(
                        state,
                        generation,
                        &mut s,
                        &BTreeMap::new(),
                        Some(IndexEdit::Renumber(account, number.to_owned())),
                        None,
                    )
                    .await?;
                    return Ok(s.view());
                }
                Action::Cancel if s.primary => Some(json!({"op":"cancel"})),
                Action::Remove { id } if s.primary && id != s.device => {
                    Some(json!({"op":"remove","id":id}))
                }
                Action::RenameDevice { id, expected, name } => {
                    if !s.primary || s.end().is_some() || id == s.device {
                        return Err("仅 K8 主设备可修改下级设备名称。".into());
                    }
                    if !s.can_rename_devices {
                        return Err("请升级团队服务端并同步后再修改下级设备名称。".into());
                    }
                    let target = s.devices.iter().find(|d| d.id == id).ok_or(CHANGED)?;
                    if target.primary
                        || target.end.is_some_and(|end| end <= now())
                        || target.name != expected
                    {
                        return Err("设备名称或权限已变化，请同步后重新核对。".into());
                    }
                    Some(
                        json!({"op":"renameDevice","id":id,"expected":expected,"name":device_name(&name)?}),
                    )
                }
                Action::Rename { name } => Some(json!({"op":"rename","name":device_name(&name)?})),
                Action::Color { color } => {
                    let color = match color.map(|value| value.trim().to_ascii_lowercase()) {
                        Some(value) if !value.is_empty() => {
                            let raw = value.strip_prefix('#').unwrap_or(&value);
                            let normalized = if raw.len() == 6
                                && raw.bytes().all(|b| b.is_ascii_hexdigit())
                            {
                                format!("#{raw}")
                            } else if raw.len() == 3 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
                                let mut expanded = String::with_capacity(7);
                                expanded.push('#');
                                for ch in raw.chars() {
                                    expanded.push(ch);
                                    expanded.push(ch);
                                }
                                expanded
                            } else {
                                return Err("颜色格式应为 #RRGGBB。".into());
                            };
                            Some(normalized)
                        }
                        _ => None,
                    };
                    Some(json!({"op":"color","color":color}))
                }
                Action::Sync { background } => {
                    // Cancel the whole scheduled round, including backoff. A manual sync or
                    // explicit user write must still finish before the address can change.
                    tokio::select! {
                        biased;
                        _ = state.cancel_background_sync.notified(), if background => return Err(CHANGED.into()),
                        result = sync_round(state, generation, &mut s, background) => result?,
                    }
                    return Ok(s.view());
                }
                Action::Pair { .. }
                | Action::Access { .. }
                | Action::Cancel
                | Action::Remove { .. } => return Err("只有主设备可以管理配对。".into()),
                Action::Suspend { .. } => return Err("仅管理设备可冻结或恢复其他设备访问。".into()),
                Action::Claim { .. }
                | Action::SubmitApproval { .. }
                | Action::Retract { .. }
                | Action::Review { .. } => {
                    return Err("账号状态或认领权限已变化，请先刷新同步状态。".into())
                }
                _ => return Err("当前设备状态不支持此操作，请刷新后重试。".into()),
            };
            if let Some(body) = body {
                let response = if issued.is_some() {
                    let mut session = PairSession {
                        client: crate::team::http_client()?,
                        reconnects: 0,
                    };
                    // Another writer may append a row between checkpoint and issue.
                    // Only an explicit refusal permits a new checkpoint.
                    let mut checkpoints = 0;
                    loop {
                        let response = session
                            .request(state, generation, &s, &body, RequestMode::Normal)
                            .await;
                        if checkpoints == 2
                            || !matches!(&response, Err(reason) if reason == PAIR_CHECKPOINT)
                        {
                            break response;
                        }
                        checkpoints += 1;
                        sync_with_retries(
                            state,
                            generation,
                            &mut s,
                            SyncPlan::PairCheckpoint(&mut session),
                        )
                        .await?;
                    }
                } else {
                    request(&s.server, &s.token, body).await
                };
                let res = expire_on_error(state, generation, &mut s, response)?;
                let was_guest = s.external();
                s.update(&res)?;
                if s.external() {
                    distribution::receive(state, generation, &mut s, &res)?;
                } else if was_guest {
                    // Re-pull from the committed subset to force a full checkpoint.
                    s = unlocked(state, generation, |v| load(v, &state.path))?.ok_or(CHANGED)?;
                    sync(state, generation, &mut s).await?;
                } else {
                    unlocked(state, generation, |v| store(v, &state.path, &s))?;
                }
                let mut view = s.view();
                if let Some(code) = issued {
                    view["code"] = json!(&*code)
                }
                return Ok(view);
            }
            s
        }
    };
    sync(state, generation, &mut s).await?;
    Ok(s.view())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn local_number_collision_allocates_next_free_team_number() {
        let mut book = Book::default();
        let mut local = subscription_account();
        local.info.number = "GPT-001".into();
        let mut other = subscription_account();
        other.info.number = "GPT-002".into();
        book.accounts = vec![local, other];
        let mut remote = Rows::new();
        let mut team = Portable::local(&book.accounts[0], Uuid::new_v4(), None);
        team.info.number = "GPT-001".into();
        remote.insert(team.info.id, team);
        let id = book.accounts[0].info.id;
        let mut second = subscription_account();
        second.info.number = "gpt-001".into();
        let other = second.info.id;
        book.accounts.push(second);
        let selection = BTreeMap::from([(id, String::new()), (other, String::new())]);
        let mut proposed = rows(&test_local(), &book.accounts, &selection);
        allocate_numbers(&remote, &book, &selection, &mut proposed);
        let assigned: HashSet<_> = proposed.values().map(|r| r.info.number.as_str()).collect();
        assert_eq!(assigned, HashSet::from(["GPT-003", "GPT-004"]));
        assert_eq!(book.accounts[0].info.number, "GPT-001");
        assert_eq!(book.accounts[2].info.number, "gpt-001");
    }

    #[test]
    fn retry_reasons_exclude_permission_and_data_errors() {
        for reason in [
            BAD,
            EXPIRED,
            SUSPENDED,
            DISTRIBUTION_REQUIRED,
            REMOVED,
            LOCKED,
            "unknown",
        ] {
            assert_eq!(retry_kind(reason), None);
        }
        assert_eq!(retry_kind(PUSH_TIMEOUT), Some("receipt"));
        assert_eq!(retry_kind(CONFLICT_LIMIT), Some("rebase"));
        assert_eq!(retry_kind(BUSY), Some("throttled"));
        assert_eq!(retry_kind(CONNECT_FAILED), Some("network"));
    }

    #[test]
    fn distinguishes_bandwidth_exhaustion_from_permission_denial() {
        let mut headers = reqwest::header::HeaderMap::new();
        assert!(forbidden_message(&headers, Some("create")).contains("开通码"));
        assert!(forbidden_message(&headers, Some("join")).contains("配对码"));
        assert!(!forbidden_message(&headers, Some("distribute")).contains("配对码"));
        assert!(forbidden_message(&headers, Some("sync")).contains("设备权限"));
        headers.insert("ngrok-error-code", "ERR_NGROK_725".parse().unwrap());
        assert!(forbidden_message(&headers, Some("sync")).contains("流量已用尽"));
        headers.insert("ngrok-error-code", "ERR_NGROK_999".parse().unwrap());
        assert!(forbidden_message(&headers, Some("sync")).contains("设备权限"));
    }

    #[test]
    fn replacement_address_requires_https_without_embedded_credentials() {
        assert_eq!(
            replacement_server(" https://dev.example.com:8443/ ").unwrap(),
            "https://dev.example.com:8443"
        );
        for invalid in [
            "",
            "http://127.0.0.1:8788",
            "https://user:password@dev.example.com",
            "https://dev.example.com/?key=test",
            "https://dev.example.com/#fragment",
        ] {
            assert!(replacement_server(invalid).is_err());
        }
    }

    #[tokio::test]
    async fn address_verification_accepts_only_the_current_pairing_and_revision() {
        let mut local = test_local();
        local.token = Secret::new("synthetic-device-credential".into());
        let identity = json!({
            "protocol": 2, "version": local.version, "book": local.book, "device": local.device,
            "primary": true, "devices":[{"id":local.device,"name":"QA","primary":true,"seen":now()}],
            "registry": {}, "claims": {}
        });
        let ready = json!({"status":"ok","protocolVersion":2}).to_string();
        let (addr, rejected) = crate::test_http::mock_server(vec![(
            "/readyz",
            200,
            "not a device sync service".into(),
        )]);
        assert!(verify_replacement_server(&local, &format!("http://{addr}"))
            .await
            .unwrap_err()
            .contains("就绪状态"));
        let rejected = rejected.lock().unwrap();
        assert_eq!(rejected.len(), 1);
        assert!(!rejected[0].contains("synthetic-device-credential"));
        drop(rejected);

        let mut wrong_book = identity.clone();
        wrong_book["book"] = json!(Uuid::new_v4());
        let mut stale = identity.clone();
        stale["version"] = json!(local.version - 1);
        let mut bad_payload = identity.clone();
        bad_payload["version"] = json!(local.version + 1);
        bad_payload["payload"] = json!("invalid");
        for (status, reply, expected) in [
            (200, wrong_book, "不匹配"),
            (200, stale, "不匹配"),
            (200, bad_payload, "数据校验失败"),
            (
                401,
                json!({"error":{"code":"unauthorized"}}),
                "无法验证本机配对",
            ),
            (200, identity, ""),
        ] {
            let (addr, requests) = crate::test_http::mock_server(vec![
                ("/readyz", 200, ready.clone()),
                ("/v1/device-books", status, reply.to_string()),
            ]);
            let result = verify_replacement_server(&local, &format!("http://{addr}")).await;
            if expected.is_empty() {
                assert_eq!(result.unwrap(), local.version);
            } else {
                assert!(result.unwrap_err().contains(expected));
            }
            let requests = requests.lock().unwrap();
            assert_eq!(requests.len(), 2);
            assert!(!requests[0].contains("synthetic-device-credential"));
            assert!(requests[1].contains("synthetic-device-credential"));
            let body = requests[1].split_once("\r\n\r\n").unwrap().1;
            assert_eq!(
                serde_json::from_str::<Value>(body).unwrap(),
                json!({"op":"sync","version":local.version})
            );
        }
    }

    // Run the normal sync path against bounded HTTP replies, including the pull
    // and encrypted push after a concurrent write.
    fn retry_fixture(
        responses: Vec<(u16, Value)>,
        mut on_request: impl FnMut(usize) + Send + 'static,
    ) -> (String, std::thread::JoinHandle<Vec<Value>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, reply) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut size = None;
                loop {
                    let mut line = String::new();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            size = Some(value.trim().parse::<usize>().unwrap());
                        }
                    }
                }
                let mut body = vec![0; size.unwrap()];
                reader.read_exact(&mut body).unwrap();
                requests.push(serde_json::from_slice(&body).unwrap());
                on_request(requests.len());
                if status == 0 {
                    // Accepted the request, but the connection lost the response.
                    continue;
                }
                let reply = reply.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
            requests
        });
        (url, worker)
    }

    #[tokio::test]
    async fn pairing_accepts_slow_legacy_responses() {
        use std::time::Duration;
        // Scale down the normal control deadline. Older servers include the
        // snapshot even when the issuer only needs the invitation receipt.
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(50))
            .build()
            .unwrap();
        for op in ["pair", "cancel", "join"] {
            let reply = json!({"payload":"P".repeat(1_277_518)});
            let (url, worker) = retry_fixture(vec![(200, reply)], |_| {
                std::thread::sleep(Duration::from_millis(120));
            });
            let res: Value = exchange(&client, &url, "qa", json!({"op":op}), RequestMode::Normal)
                .await
                .unwrap();
            assert_eq!(res["payload"].as_str().unwrap().len(), 1_277_518);
            assert_eq!(worker.join().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn heartbeat_deadline_keeps_partial_response_diagnostics() {
        use std::time::Duration;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut lines = BufReader::new(&mut stream).lines();
            let mut compact = false;
            while let Some(line) = lines.next_line().await.unwrap() {
                if line.is_empty() {
                    break;
                }
                compact |= line.eq_ignore_ascii_case("x-account-desk-heartbeat: 1");
            }
            assert!(compact);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc")
                .await
                .unwrap();
            // Keep the socket open while the client waits for the other 97 bytes.
            stream
        });
        ROUND.scope(Default::default(), async {
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let read = request_with(&client, &url, "qa", json!({"op":"sync","version":0}), RequestMode::Heartbeat);
            let wait_for_body = async {
                while ROUND.with(|r| r.borrow().transfer.bytes) < 3 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            let mut read = Box::pin(read);
            tokio::select! {
                _ = &mut read => panic!("premature end of response"),
                result = tokio::time::timeout(Duration::from_secs(5), wait_for_body) => result.unwrap()
            }
            // Move the future into timeout so cancellation runs the download guard.
            assert!(tokio::time::timeout(Duration::from_millis(50), read).await.is_err());
            let stats = ROUND.with(|r|r.take());
            assert_eq!((stats.http, stats.stage), (Some(200), "readResponse"));
            assert_eq!(stats.transfer.content_length, Some(100));
            assert_eq!(stats.transfer.bytes, 3);
            assert!(stats.transfer.headers_ms.is_some());
            assert!(stats.transfer.first_byte_ms.is_some());
            assert!(stats.transfer.download_ms.unwrap() >= 40);
        }).await;
        drop(server.await.unwrap());
    }

    #[tokio::test]
    async fn heartbeat_renews_presence_without_consuming_revisions_or_waiting_for_upload() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let mut s = test_local();
        s.last = 123;
        s.sample_count = 2;
        s.claims = json!({"original":true});
        let peer = Uuid::new_v4();
        let reply = json!({
            "book":s.book,"device":s.device,"primary":true,"claims":{"new":true},
            "devices":[{"id":s.device,"name":"QA","primary":true,"seen":now()},
                {"id":peer,"name":"Peer","primary":false,"seen":now()}],
            "version":4
        });
        let mut compact = reply.clone();
        compact["version"] = json!(1);
        compact["claims"] = Value::Null;
        compact["heartbeat"] = json!({"sampleCursor":2,"checkpoint":false,
            "claimsHash":HEXLOWER.encode(&digest(&s.claims).unwrap())});
        let mut checkpoint = compact.clone();
        checkpoint["heartbeat"]["checkpoint"] = json!(true);
        let mut departed = compact.clone();
        departed["devices"].as_array_mut().unwrap().pop();
        departed["heartbeat"]["claimsHash"] = json!("0".repeat(64));
        let (url, worker) = retry_fixture(
            vec![
                (200, reply.clone()),
                (200, reply),
                (200, compact.clone()),
                (200, checkpoint),
                (200, departed),
                (423, json!({"error":{"code":"suspended"}})),
                (200, compact),
            ],
            |_| {},
        );
        s.server = url;
        let mut vault = Vault::new("qa-heartbeat").unwrap();
        vault
            .commit(&state.path, crate::model::Book::default())
            .unwrap();
        store(&vault, &state.path, &s).unwrap();
        let g = {
            let mut inner = state.guard().unwrap();
            inner.current = Some(vault);
            inner.generation
        };
        let guard = state.devices.lock().await;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            heartbeat(&state, g, None),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result["cursor"], json!([4, 0]));
        assert_eq!(result["changed"], true);
        drop(guard);
        heartbeat(&state, g, Some((4, 0))).await.unwrap();
        let read = || {
            unlocked(&state, g, |v| load(v, &state.path))
                .unwrap()
                .unwrap()
        };
        let after = read();
        assert_eq!(after.devices[0].name, "QA");
        assert_eq!((after.version, after.sample_count, after.last), (1, 2, 123));
        assert_eq!(after.claims, s.claims);
        let (presence, stats) = ROUND
            .scope(Default::default(), async {
                let presence = heartbeat(&state, g, None).await.unwrap();
                (presence, ROUND.with(|r| r.take()))
            })
            .await;
        assert_eq!(presence, json!({"cursor":[1,2],"changed":false}));
        assert_eq!(stats.compact_heartbeat, Some(true));
        assert_eq!(
            stats.transfer.content_length,
            Some(stats.transfer.bytes as u64)
        );
        assert!(stats.transfer.first_byte_ms.is_some() && stats.transfer.download_ms.is_some());
        assert_eq!(heartbeat(&state, g, None).await.unwrap()["changed"], true);
        assert_eq!(heartbeat(&state, g, None).await.unwrap()["resume"], true);
        assert_eq!(read().devices.len(), 2);
        assert_eq!(read().claims, s.claims);
        assert_eq!(heartbeat(&state, g, None).await.unwrap_err(), SUSPENDED);
        assert!(read().parked.is_some());
        assert_eq!(
            request(&s.server, &s.token, json!({"op":"sync","version":1}))
                .await
                .err()
                .as_deref(),
            Some(BAD)
        );
        let requests = worker.join().unwrap();
        assert_eq!(requests[0]["version"], 1);
        assert_eq!(requests[1]["version"], 4);
        assert!(requests
            .iter()
            .all(|r| r["payload"].is_null() && r["delta"].is_null() && r["registry"].is_null()));
    }

    #[tokio::test]
    async fn publish_retries_only_before_upload_and_bounds_contention() {
        for dropped_ack in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = AppState::new(dir.path()).unwrap();
            let mut s = test_local();
            s.protocol = 2;
            let account = subscription_account();
            let id = account.info.id;
            let mut vault = Vault::new("qa-publish-rebase").unwrap();
            let selected = BTreeMap::from([(id, vault.edit_version(&account).unwrap())]);
            vault
                .commit(
                    &state.path,
                    crate::model::Book {
                        accounts: vec![account],
                        ..Default::default()
                    },
                )
                .unwrap();
            let mut replies = Vec::new();
            for version in 1..=3 {
                let payload = (version != 1)
                    .then(|| seal(&s.key, &format!("book/1/{}/{version}", s.book), b"{}").unwrap());
                replies.push((200, json!({
                    "book":s.book,"device":s.device,"primary":true,"claims":{},"protocol":2,
                    "devices":[{"id":s.device,"name":"QA","primary":true,"seen":now()}],
                    "version":version,"registry":{},"payload":payload,"writeTurns":true,
                    "deltaSync":{"snapshot":version,"count":0,"entries":[],"samples":false,"mixed":false}
                })));
                let granted = dropped_ack && version == 2;
                replies.push((200, json!({
                    "book":s.book,"device":s.device,"version":if granted {version} else {version+1},
                    "deltaCount":0,"writeTurn":granted.then(Uuid::new_v4)
                })));
                if granted {
                    replies.push((0, Value::Null));
                    break;
                }
            }
            let (url, worker) = retry_fixture(replies, |_| {});
            s.server = url;
            store(&vault, &state.path, &s).unwrap();
            let g = {
                let mut inner = state.guard().unwrap();
                inner.current = Some(vault);
                inner.generation
            };
            let mut batch = publish::Batch::default();
            let (reason, stats) = ROUND
                .scope(Default::default(), async {
                    let error = sync_with_retries(
                        &state,
                        g,
                        &mut s,
                        SyncPlan::Publish {
                            selected: &selected,
                            batch: Some(&mut batch),
                        },
                    )
                    .await
                    .unwrap_err();
                    (error, ROUND.with(|r| r.take()))
                })
                .await;
            let saved = unlocked(&state, g, |v| load(v, &state.path))
                .unwrap()
                .unwrap();
            assert_eq!(saved.version, 1);
            assert!(saved.base.is_empty());
            assert_eq!(saved.publishing.contains_key(&id), dropped_ack);
            assert_eq!(stats.uploads, usize::from(dropped_ack));
            assert_eq!(stats.resumed_pulls, if dropped_ack { 1 } else { 2 });
            assert_eq!(stats.rebases, stats.resumed_pulls);
            if dropped_ack {
                assert!(transport_error(&reason));
            } else {
                assert_eq!(reason, PREPARE_STALE);
            }
            let requests = worker.join().unwrap();
            assert_eq!(requests.len(), if dropped_ack { 5 } else { 6 });
            assert_eq!(requests[2]["version"], 1);
            if !dropped_ack {
                assert_eq!(requests[4]["version"], 2);
            }
        }
    }

    #[tokio::test]
    async fn lost_ack_reloads_committed_snapshot_without_replaying_push() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let mut s = test_local();
        s.protocol = 2;
        let mut account = subscription_account();
        let id = account.info.id;
        s.base.insert(id, s.portable(&account, None));
        account.info.notes = "one edit".into();
        let edited = BTreeMap::from([(id, s.portable(&account, s.base.get(&id)))]);
        let cipher = seal(
            &s.key,
            &format!("book/1/{}/2", s.book),
            &serde_json::to_vec(&edited).unwrap(),
        )
        .unwrap();
        let reply = |version: i64, payload: Option<String>| {
            json!({
                "protocol":2,"book":s.book,"device":s.device,"primary":true,"claims":{},
                "devices":[{"id":s.device,"name":"QA","primary":true,"seen":now()}],
                "version":version,"registry":s.registry(&edited),"payload":payload
            })
        };
        let (url, worker) = retry_fixture(
            vec![
                (200, reply(1, None)),
                (0, Value::Null),
                (200, reply(2, Some(cipher))),
            ],
            |_| {},
        );
        s.server = url;
        let mut vault = Vault::new("qa-network-recovery").unwrap();
        vault
            .commit(
                &state.path,
                crate::model::Book {
                    accounts: vec![account],
                    ..Default::default()
                },
            )
            .unwrap();
        store(&vault, &state.path, &s).unwrap();
        let g = {
            let mut inner = state.guard().unwrap();
            inner.current = Some(vault);
            inner.generation
        };
        sync_round(&state, g, &mut s, true).await.unwrap();
        let requests = worker.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[1]["payload"].is_string());
        assert!(requests[2]["payload"].is_null());
        assert_eq!(requests[2]["version"], 1);
        assert_eq!(s.version, 2);
        assert_eq!(s.base[&id].info.notes, "one edit");
    }

    #[test]
    fn delta_replay_from_snapshot_and_cursor_preserves_exact_wire_rows() {
        let mut s = test_local();
        s.claims = json!({});
        for n in 0..60 {
            let mut a = subscription_account();
            a.info.number = format!("GPT-{n:03}");
            a.info.email = format!("test-{n}@example.com");
            a.info.notes = "fixture".repeat(100);
            s.base.insert(a.info.id, s.portable(&a, None));
        }
        let before = s.base.clone();
        let plain = serde_json::to_vec(&before).unwrap();
        let full = seal(&s.key, &format!("book/1/{}/1", s.book), &plain).unwrap();
        let head = |count, mixed| {
            serde_json::from_value::<delta::Head>(json!({
                "snapshot":1,"count":count,"entries":[],"samples":false,
                "mixed":mixed,"remaining":524288,"checkpoint":false
            }))
            .unwrap()
        };
        let mut after = before.clone();
        let id = *after.keys().next().unwrap();
        let mut row = after.remove(&id).unwrap();
        let removed = *after.keys().next().unwrap();
        after.remove(&removed);
        row.info.id = Uuid::new_v4();
        after.insert(row.info.id, row);
        let (&changed, r) = after.iter_mut().next().unwrap();
        r.info.notes.push_str(" edit");
        let first = head(0, false)
            .encode(&s, 1, &before, &after, plain.len())
            .unwrap()
            .unwrap();
        assert!(first.len() < full.len() / 8);
        assert!(head(0, true)
            .encode(&s, 1, &before, &after, plain.len())
            .unwrap()
            .is_none());
        let mut last = after.clone();
        last.get_mut(&changed)
            .unwrap()
            .activity
            .insert(s.device, 123);
        let second = head(1, false)
            .encode(&s, 2, &after, &last, plain.len())
            .unwrap()
            .unwrap();
        let reply = |entries: Value, payload: Option<&String>| {
            serde_json::from_value::<Response>(json!({
                "book":s.book,"device":s.device,"primary":true,"devices":[],"claims":{},"version":3,
                "registry":s.registry(&last),"payload":payload,"deltaSync":{
                    "snapshot":1,"count":2,"entries":entries,"samples":false,
                    "mixed":false,"remaining":400000,"checkpoint":false
                }
            }))
            .unwrap()
        };
        let entries = json!([[1, 1, first], [2, 2, second]]);
        let mut peer = s.clone();
        peer.version = 0;
        peer.base.clear();
        assert_eq!(
            digest(&wire_rows(&peer, &reply(entries.clone(), Some(&full))).unwrap()).unwrap(),
            digest(&last).unwrap()
        );
        assert_eq!(
            digest(&wire_rows(&s, &reply(entries.clone(), None)).unwrap()).unwrap(),
            digest(&last).unwrap()
        );
        peer.base = after;
        peer.version = 2;
        let tail = reply(json!([[2, 2, second]]), None);
        assert_eq!(
            digest(&wire_rows(&peer, &tail).unwrap()).unwrap(),
            digest(&last).unwrap()
        );
        assert!(wire_rows(&s, &tail).is_err());
        let verified = || VerifiedPull {
            version: 2,
            samples: 0,
            rows: peer.base.clone(),
        };
        assert_eq!(
            digest(&wire_rows_from(&s, &tail, Some(verified())).unwrap()).unwrap(),
            digest(&last).unwrap()
        );
        let mut bad_registry = reply(json!([[2, 2, second]]), None);
        bad_registry.registry = Some(Registry::new());
        assert!(wire_rows_from(&s, &bad_registry, Some(verified())).is_err());
        assert_eq!(s.version, 1);
        assert_eq!(digest(&s.base).unwrap(), digest(&before).unwrap());
        peer.base.get_mut(&changed).unwrap().info.notes.push('x');
        assert!(wire_rows(&peer, &tail).is_err());
        assert!(wire_rows(&s, &reply(json!([[1, 1, second], [2, 2, first]]), None)).is_err());
        assert!(wire_rows(&s, &reply(json!([[1, 1, first], [1, 1, first]]), None)).is_err());
    }

    #[test]
    fn mixed_patches_are_small_and_never_replace_newer_or_reassigned_data() {
        let mut s = test_local();
        s.claims = json!({});
        let mut a = subscription_account();
        let id = a.info.id;
        a.info.notes = "large-unchanged".repeat(4000);
        s.base.insert(id, s.portable(&a, None));
        let mut after = s.base.clone();
        let row = after.get_mut(&id).unwrap();
        row.activity.insert(s.device, 130);
        row.info
            .team_subscription
            .as_mut()
            .unwrap()
            .check
            .checked_at = 130;
        let policy = json!({"snapshot":1,"count":0,"entries":[],"samples":false,
            "mixed":true,"remaining":524288,"checkpoint":false});
        let head: delta::Head = serde_json::from_value(policy.clone()).unwrap();
        let cipher = head.encode(&s, 1, &s.base, &after, 60000).unwrap().unwrap();
        assert!(cipher.len() < 1024);
        let reply = |rows: &Rows| {
            serde_json::from_value::<Response>(json!({
            "book":s.book,"device":s.device,"primary":true,"devices":[],"claims":{},"version":2,
            "registry":s.registry(rows),"payload":seal(&s.key,&format!("book/1/{}/2",s.book),&serde_json::to_vec(rows).unwrap()).unwrap(),
            "deltaSync":{"snapshot":2,"count":1,"entries":[[1,1,cipher]],"samples":true,
            "mixed":true,"remaining":400000,"checkpoint":false}
        })).unwrap()
        };
        assert_eq!(
            digest(&wire_rows(&s, &reply(&s.base)).unwrap()).unwrap(),
            digest(&after).unwrap()
        );
        let mut newer = after.clone();
        newer.get_mut(&id).unwrap().activity.insert(s.device, 150);
        assert_eq!(
            digest(&wire_rows(&s, &reply(&newer)).unwrap()).unwrap(),
            digest(&newer).unwrap()
        );
        let mut reassigned = s.base.clone();
        reassigned.get_mut(&id).unwrap().info.email = "other@example.com".into();
        assert_eq!(
            digest(&wire_rows(&s, &reply(&reassigned)).unwrap()).unwrap(),
            digest(&reassigned).unwrap()
        );
        assert!(head
            .encode(&s, 1, &s.base, &reassigned, 60000)
            .unwrap()
            .is_none());
        assert!(wire_rows(&s, &reply(&Rows::new())).unwrap().is_empty());
    }

    #[test]
    fn coalescing_only_accepts_repeated_observations_and_existing_activity() {
        let s = test_local();
        let a = subscription_account();
        let id = a.info.id;
        let mut r = s.portable(&a, None);
        r.activity.insert(s.device, 100);
        r.reading = Some(Reading {
            extensions: BTreeMap::new(),
            device: s.device,
            at: 100,
            quota: crate::quota::Quota {
                windows: vec![],
                skydive: None,
                reset_cards: Some(1),
                cards_checked_at: Some(100),
                next_card_expiry: None,
                card_expiries: vec![],
                status: crate::quota::QuotaStatus::Available,
            },
        });
        let remote = BTreeMap::from([(id, r.clone())]);
        r.activity.insert(s.device, 120);
        r.info.team_subscription.as_mut().unwrap().check.checked_at = 120;
        r.reading.as_mut().unwrap().at = 120;
        let check =
            |r: Portable| routine_samples(&BTreeMap::from([(id, r)]), &remote, s.device).unwrap();
        assert!(check(r.clone()));
        for n in 0..6 {
            let mut changed = r.clone();
            match n {
                0 => changed.info.notes.push('x'),
                1 => changed.reading.as_mut().unwrap().quota.reset_cards = Some(0),
                2 => changed.info.team_subscription.as_mut().unwrap().check.until = None,
                3 => changed.password.push('x'),
                4 => {
                    changed.reading.as_mut().unwrap().quota.status =
                        crate::quota::QuotaStatus::LimitReached
                }
                _ => {
                    changed.activity.insert(Uuid::new_v4(), 130);
                }
            }
            assert!(!check(changed));
        }
        assert!(!routine_samples(&Rows::new(), &remote, s.device).unwrap());
        let mut earlier = r.clone();
        earlier
            .reading
            .as_mut()
            .unwrap()
            .quota
            .windows
            .push(crate::quota::QuotaWindow {
                used_percent: 30.0,
                duration_minutes: Some(300),
                resets_at: Some(1000),
            });
        let baseline = BTreeMap::from([(id, earlier.clone())]);
        for (used, reset, expected) in [
            (30.0, 1000, true),
            (31.0, 1000, false),
            (33.0, 1000, false),
            (29.0, 1000, false),
            (31.0, 1200, false),
        ] {
            let mut current = earlier.clone();
            let window = &mut current.reading.as_mut().unwrap().quota.windows[0];
            window.used_percent = used;
            window.resets_at = Some(reset);
            assert_eq!(
                routine_samples(&BTreeMap::from([(id, current)]), &baseline, s.device).unwrap(),
                expected
            );
        }
        assert!(matches!(
            serde_json::from_value::<Action>(json!({"op":"sync"})).unwrap(),
            Action::Sync { background: false }
        ));
        assert!(!transport_error(OFFLINE));
        assert!(!transport_error(REMOVED));
    }

    #[tokio::test]
    async fn ordinary_sync_rebases_conflicts_and_limits_retries() {
        for conflict_count in [1, 7, 0] {
            let dir = tempfile::tempdir().unwrap();
            let state = AppState::new(dir.path()).unwrap();
            let mut local = test_local();
            local.protocol = 2;
            let device = local.device;
            let book = local.book;
            local.devices.push(
                serde_json::from_value(
                    json!({"id":device,"name":"QA","primary":true,"seen":now()}),
                )
                .unwrap(),
            );
            let (mut accounts, _) = crate::import::plan(
                "a@example.com----fixture----\nb@example.com----fixture----",
                &[],
                &Default::default(),
            )
            .unwrap();
            for account in &accounts {
                local
                    .base
                    .insert(account.info.id, Portable::local(account, device, None));
            }
            let a = accounts[0].info.id;
            let b = accounts[1].info.id;
            accounts[0].info.notes = "local edit".into();
            let mut remote = local.base.clone();
            remote.get_mut(&b).unwrap().info.notes = "peer edit".into();
            let response = |version: i64, payload: Option<String>| {
                json!({
                    "protocol":2, "book":book, "device":device, "primary":true,
                    "devices":local.devices,"claims":{},"version":version,
                    "registry":local.registry(&remote),"payload":payload
                })
            };
            let peer_payload = seal(
                &local.key,
                &format!("book/1/{book}/2"),
                &serde_json::to_vec(&remote).unwrap(),
            )
            .unwrap();
            let stale =
                json!({"error":{"code":"conflict","message":"另一台设备刚完成同步，请重试。"}});
            let duplicate =
                json!({"error":{"code":"conflict","message":"账号编号重复或索引无效。"}});
            let mut responses = Vec::new();
            if conflict_count == 0 {
                responses.extend([(200, response(1, None)), (409, duplicate)]);
            } else {
                for attempt in 0..conflict_count {
                    let first = attempt == 0;
                    responses.push((
                        200,
                        if first {
                            response(1, None)
                        } else {
                            response(2, Some(peer_payload.clone()))
                        },
                    ));
                    responses.push((409, stale.clone()));
                }
                if conflict_count == 1 {
                    responses.push((200, response(2, Some(peer_payload.clone()))));
                    responses.push((200, response(3, None)));
                }
            }
            let (url, worker) = retry_fixture(responses, |_| {});
            local.server = url;
            let mut vault = Vault::new("qa-sync-retry-password").unwrap();
            vault
                .commit(
                    &state.path,
                    crate::model::Book {
                        accounts,
                        ..Default::default()
                    },
                )
                .unwrap();
            store(&vault, &state.path, &local).unwrap();
            let generation = {
                let mut inner = state.guard().unwrap();
                inner.current = Some(vault);
                inner.generation
            };
            let result = sync(&state, generation, &mut local).await;
            match conflict_count {
                1 => {
                    result.unwrap();
                    assert_eq!(local.version, 3);
                    assert_eq!(local.base[&a].info.notes, "local edit");
                    assert_eq!(local.base[&b].info.notes, "peer edit");
                }
                7 => assert_eq!(result.unwrap_err(), CONFLICT_LIMIT),
                _ => assert!(result.unwrap_err().contains("团队账号编号重复")),
            }
            let persisted = unlocked(&state, generation, |v| load(v, &state.path))
                .unwrap()
                .unwrap();
            assert_eq!(persisted.version, if conflict_count == 1 { 3 } else { 1 });
            // The failed proposals must leave the original local edit intact.
            unlocked(&state, generation, |v| {
                assert_eq!(
                    crate::get_account(&v.book.accounts, a)?.info.notes,
                    "local edit"
                );
                Ok(())
            })
            .unwrap();
            let requests = worker.join().unwrap();
            assert_eq!(
                requests.len(),
                match conflict_count {
                    0 => 2,
                    1 => 4,
                    _ => conflict_count * 2,
                }
            );
            assert_eq!(requests[1]["version"], 1);
            if conflict_count == 1 {
                assert_eq!(requests[2]["version"], 1);
                assert_eq!(requests[3]["version"], 2);
                let bytes = open(
                    &local.key,
                    &format!("book/1/{book}/3"),
                    requests[3]["payload"].as_str().unwrap(),
                )
                .unwrap();
                let rows: Rows = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(rows[&a].info.notes, "local edit");
                assert_eq!(rows[&b].info.notes, "peer edit");
            }
        }
    }

    #[test]
    fn sync_guard_preserves_associations_and_reviewed_edits() {
        let mut s = test_local();
        let a = subscription_account();
        let id = a.info.id;
        s.base.insert(id, s.portable(&a, None));
        let check = |a: &Account, ordinary| {
            sync_guard(&s, std::slice::from_ref(a), ordinary, &HashSet::new()).unwrap()
        };
        let mut refreshed = a.clone();
        refreshed.desktop.as_mut().unwrap().checked_at += 1;
        assert_eq!(check(&a, true), check(&refreshed, true));
        assert_ne!(check(&a, false), check(&refreshed, false));
        for change in 0..6 {
            let mut edited = a.clone();
            match change {
                0 => edited.info.email = "new@example.com".into(),
                1 => edited.password.push('x'),
                2 => edited.totp.push('y'),
                3 => edited.info.notes.push('z'),
                4 => edited.desktop.as_mut().unwrap().workspace_id = Some("different".into()),
                _ => edited.desktop = None,
            }
            assert_ne!(check(&a, true), check(&edited, true));
        }
        assert_ne!(
            check(&a, true),
            sync_guard(&s, &[], true, &HashSet::new()).unwrap()
        );
        let reviewed = HashSet::from([id]);
        assert_ne!(
            sync_guard(&s, &[a], true, &reviewed).unwrap(),
            sync_guard(&s, &[refreshed], true, &reviewed).unwrap()
        );
    }

    #[tokio::test]
    async fn pairing_checkpoint_keeps_refresh_but_stops_on_profile_edit() {
        for (edit, stale) in [(false, false), (true, false), (false, true), (true, true)] {
            let dir = tempfile::tempdir().unwrap();
            let state = std::sync::Arc::new(AppState::new(dir.path()).unwrap());
            let mut s = test_local();
            s.protocol = 2;
            s.version = 2;
            let a = subscription_account();
            let id = a.info.id;
            s.base.insert(id, s.portable(&a, None));
            let group = s.group(&s.base[&id]);
            let mut vault = Vault::new("qa-pair-checkpoint").unwrap();
            let mut book = crate::model::Book::default();
            book.accounts.push(a);
            vault.commit(&state.path, book).unwrap();
            let g = {
                let mut inner = state.guard().unwrap();
                inner.current = Some(vault);
                inner.generation
            };
            let reply = |version| {
                json!({
                    "protocol":2,"book":s.book,"device":s.device,"primary":true,
                    "devices":[{"id":s.device,"name":"QA","primary":true,"seen":now()}],
                    "claims":{(group.clone()):{"steward":s.device}},
                    "version":version,"registry":s.registry(&s.base)
                })
            };
            let mut pull = reply(2);
            pull["writeTurns"] = json!(true);
            pull["deltaSync"] = json!({"snapshot":1,"count":1,"samples":false,"mixed":false});
            let grant = json!({"book":s.book,"device":s.device,"version":2,
                "deltaCount":1,"writeTurn":Uuid::new_v4()});
            let conflict = json!({"error":{"code":"conflict","message":PAIR_CHECKPOINT}});
            let mut replies = vec![(409, conflict), (200, pull)];
            if stale {
                // The other writer already compacted the book. Reuse its
                // verified snapshot rather than sending our stale proposal.
                let mut newer = reply(3);
                newer["writeTurns"] = json!(true);
                newer["deltaSync"] = json!({"snapshot":3,"count":0,"mixed":false,"samples":false});
                newer["payload"] = json!(seal(
                    &s.key,
                    &format!("book/1/{}/3", s.book),
                    &serde_json::to_vec(&s.base).unwrap()
                )
                .unwrap());
                replies.push((
                    200,
                    json!({"book":s.book,"device":s.device,"version":3,
                    "deltaCount":0,"writeTurn":null}),
                ));
                replies.push((200, newer));
            } else {
                replies.extend([(200, grant), (200, reply(3))]);
            }
            let expiry = now() + 300;
            if !edit {
                let mut invitation = reply(3);
                invitation["expires"] = json!(expiry);
                replies.push((200, invitation));
            }
            let background = state.clone();
            let (url, worker) = retry_fixture(replies, move |n| {
                if n == (if stale { 3 } else { 4 }) {
                    unlocked(&background, g, |v| {
                        let mut book = v.book.clone();
                        book.accounts[0]
                            .desktop
                            .as_mut()
                            .unwrap()
                            .online_verified_at = Some(200);
                        if edit {
                            book.accounts[0].info.notes = "concurrent edit".into();
                        }
                        v.commit(&background.path, book)
                    })
                    .unwrap();
                }
            });
            s.server = url;
            unlocked(&state, g, |v| store(v, &state.path, &s)).unwrap();
            let action = Action::Pair {
                end: None,
                primary: false,
                external: false,
            };
            let result = process(&state, action, g).await;
            if edit {
                assert_eq!(result.as_ref().err().map(String::as_str), Some(CHANGED));
            } else {
                let view = result.unwrap();
                assert!(view["code"].is_string());
                assert_eq!(view["expires"], expiry);
            }
            let requests = worker.join().unwrap();
            assert_eq!(requests[0]["op"], "pair");
            assert_eq!(requests[1]["op"], "sync");
            assert_eq!(requests[2]["op"], "prepareSync");
            assert_eq!(requests[3]["op"], "sync");
            assert_eq!(requests[3]["payload"].is_string(), !stale);
            if !edit {
                assert_eq!(requests[0], requests[4]);
            }
            unlocked(&state, g, |v| {
                let saved = load(v, &state.path)?.unwrap();
                assert_eq!(saved.version, if edit { 2 } else { 3 });
                assert_eq!(saved.expires, (!edit).then_some(expiry));
                let a = &v.book.accounts[0];
                assert_eq!(a.desktop.as_ref().unwrap().online_verified_at, Some(200));
                if edit {
                    assert_eq!(a.info.notes, "concurrent edit");
                }
                Ok(())
            })
            .unwrap();
        }
    }

    #[tokio::test]
    async fn refresh_during_upload_commits_without_losing_fresh_observation() {
        refresh_during_upload(false).await;
    }

    #[tokio::test]
    async fn transfer_preserves_concurrent_refresh_without_replaying_the_write() {
        refresh_during_upload(true).await;
    }

    async fn refresh_during_upload(transfer: bool) {
        let dir = tempfile::tempdir().unwrap();
        let state = std::sync::Arc::new(AppState::new(dir.path()).unwrap());
        let mut s = test_local();
        s.protocol = 2;
        let mut a = subscription_account();
        let id = a.info.id;
        s.base.insert(id, s.portable(&a, None));
        if !transfer {
            a.info.notes = "intentional edit".into();
        }
        let notes = a.info.notes.clone();
        let group = s.group(&s.base[&id]);
        let private = crate::import::plan(
            "private@example.com----fixture----",
            &[],
            &Default::default(),
        )
        .unwrap()
        .0
        .remove(0);
        let reply = |version| {
            json!({
                "protocol":2, "book":s.book, "device":s.device, "primary":true,
                "devices":[{"id":s.device,"name":"QA","primary":true,"seen":now()}],
                "claims":{(group.clone()):{"steward":if transfer && version == 2 { IDLE_MANAGER.to_owned() } else { s.device.to_string() }}},
                "idleManager":true, "version":version, "registry":s.registry(&s.base)
            })
        };
        let mut vault = Vault::new("qa-race-test-password").unwrap();
        vault
            .commit(
                &state.path,
                crate::model::Book {
                    accounts: vec![a, private],
                    ..Default::default()
                },
            )
            .unwrap();
        let g = {
            let mut inner = state.guard().unwrap();
            inner.current = Some(vault);
            inner.generation
        };
        let background = state.clone();
        let (url, worker) = retry_fixture(vec![(200, reply(1)), (200, reply(2))], move |n| {
            if n == 2 {
                unlocked(&background, g, |v| {
                    let mut book = v.book.clone();
                    book.accounts[0]
                        .desktop
                        .as_mut()
                        .unwrap()
                        .online_verified_at = Some(200);
                    book.accounts[1].info.notes = "private change".into();
                    v.commit(&background.path, book)
                })
                .unwrap();
            }
        });
        s.server = url;
        unlocked(&state, g, |v| store(v, &state.path, &s)).unwrap();
        if transfer {
            let decision = Resolve {
                expected: None,
                account: id,
                source: id,
                candidate: None,
                version: 1,
                manager: IDLE_MANAGER.to_owned(),
            };
            process(&state, Action::Resolve { decision }, g)
                .await
                .unwrap();
        } else {
            sync(&state, g, &mut s).await.unwrap();
        }
        let requests = worker.join().unwrap();
        assert_eq!(requests.len(), 2);
        if transfer {
            assert_eq!(requests[1]["resolve"]["manager"], IDLE_MANAGER);
        }
        unlocked(&state, g, |v| {
            let stored = load(v, &state.path)?.unwrap();
            assert_eq!(stored.version, 2);
            assert_eq!(stored.base.len(), 1);
            assert_eq!(stored.base[&id].info.notes, notes);
            if transfer {
                assert_eq!(stored.manager(&stored.base[&id]), IDLE_MANAGER);
            }
            assert_eq!(
                v.book.accounts[0]
                    .desktop
                    .as_ref()
                    .unwrap()
                    .online_verified_at,
                Some(200)
            );
            assert_eq!(v.book.accounts[1].info.notes, "private change");
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn pairing_reconnects_only_before_send_or_on_a_pull() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let g = {
            let mut inner = state.guard().unwrap();
            inner.current = Some(Vault::new("qa-pair-reconnect").unwrap());
            inner.generation
        };
        let mut s = test_local();
        let mut session = PairSession {
            client: crate::team::http_client().unwrap(),
            reconnects: 0,
        };
        let pair = json!({"op":"pair"});
        let pull = json!({"op":"sync","version":1});
        let ok = json!({"protocol":2,"book":s.book,"device":s.device,"primary":true,
            "version":1,"registry":{},"claims":{},"devices":[]});
        let (server, worker) = retry_fixture(
            vec![
                (0, Value::Null),
                (502, Value::Null),
                (200, ok),
                (502, Value::Null),
                (502, Value::Null),
            ],
            |_| {},
        );
        s.server = server;
        // The invitation may have reached the server. A lost reply cannot
        // spend a retry, but a failed pull can. Both pulls share one budget.
        assert!(session
            .request(&state, g, &s, &pair, RequestMode::Normal)
            .await
            .is_err());
        assert_eq!(session.reconnects, 0);
        session
            .request(&state, g, &s, &pull, RequestMode::Normal)
            .await
            .unwrap();
        assert_eq!(session.reconnects, 1);
        assert!(session
            .request(&state, g, &s, &pull, RequestMode::QueuedPull)
            .await
            .is_err());
        assert_eq!(session.reconnects, 2);
        let requests = worker.join().unwrap();
        assert_eq!(
            requests,
            vec![pair, pull.clone(), pull.clone(), pull.clone(), pull]
        );
    }

    #[tokio::test]
    async fn pairing_bounds_stale_turns_and_never_replays_a_lost_upload() {
        for lost in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = AppState::new(dir.path()).unwrap();
            let mut s = test_local();
            s.protocol = 2;
            s.version = 2;
            let mut vault = Vault::new("qa-pair-retry").unwrap();
            vault
                .commit(&state.path, crate::model::Book::default())
                .unwrap();
            let mut replies = vec![(
                409,
                json!({"error":{"code":"conflict","message":PAIR_CHECKPOINT}}),
            )];
            for attempt in 0..=SYNC_RETRY_LIMIT {
                let version = 2 + attempt;
                let count = version - 1;
                let mut head = json!({"snapshot":1,"count":count,"samples":false,"mixed":false});
                if attempt > 0 {
                    let prev: delta::Head = serde_json::from_value(json!({"snapshot":1,
                        "count":count-1,"samples":false,"mixed":false,"remaining":524288}))
                    .unwrap();
                    let change = prev
                        .encode(&s, (version - 1) as i64, &s.base, &s.base, 4096)
                        .unwrap()
                        .unwrap();
                    head["entries"] = json!([[count, version - 1, change]]);
                }
                replies.push((
                    200,
                    json!({
                        "book":s.book,"device":s.device,"primary":true,"protocol":2,"claims":{},
                        "devices":[{"id":s.device,"name":"QA","primary":true,"seen":now()}],
                        "version":version,"registry":{},"writeTurns":true,"deltaSync":head
                    }),
                ));
                if lost && attempt == 1 {
                    replies.push((
                        200,
                        json!({"book":s.book,"device":s.device,"version":version,
                        "deltaCount":count,"writeTurn":Uuid::new_v4()}),
                    ));
                    replies.push((0, Value::Null));
                    break;
                }
                replies.push((
                    200,
                    json!({"book":s.book,"device":s.device,"version":version+1,
                    "deltaCount":count+1,"writeTurn":null}),
                ));
            }
            let (url, worker) = retry_fixture(replies, |_| {});
            s.server = url;
            store(&vault, &state.path, &s).unwrap();
            let g = {
                let mut inner = state.guard().unwrap();
                inner.current = Some(vault);
                inner.generation
            };
            let action = Action::Pair {
                end: None,
                primary: true,
                external: false,
            };
            let err = process(&state, action, g).await.unwrap_err();
            if lost {
                assert!(transport_error(&err), "{err}");
            } else {
                assert_eq!(err, CONFLICT_LIMIT);
            }
            let requests = worker.join().unwrap();
            assert_eq!(requests.iter().filter(|r| r["op"] == "pair").count(), 1);
            assert_eq!(
                requests.iter().filter(|r| r["payload"].is_string()).count(),
                usize::from(lost)
            );
            let saved = unlocked(&state, g, |v| load(v, &state.path))
                .unwrap()
                .unwrap();
            assert_eq!(saved.version, 2);
            assert_eq!(saved.expires, None);
        }
    }

    #[test]
    fn sync_conflicts_preserve_the_server_reason() {
        for (server, expected) in [
            ("另一台设备刚完成同步，请重试。", "团队数据版本已更新"),
            ("账号编号重复或索引无效。", "团队账号编号重复"),
            ("已有同名账号，请先认领。", "同名账号"),
            ("认领数据已变化。", "认领状态已变化"),
            ("设备名称已存在。", "同名设备"),
            ("该开通码已使用。", "开通码已使用"),
            ("记录已存在。", "团队记录已存在"),
        ] {
            let reply = json!({"error":{"code":"conflict","message":server}});
            assert!(conflict_message(Some(&reply)).contains(expected));
        }
        let fallback = conflict_message(None);
        for invalid in [
            json!(null),
            json!({"error":{"code":"unauthorized","message":"设备名称已存在。"}}),
            json!({"error":{"code":"conflict","message":"unrecognized"}}),
        ] {
            assert_eq!(conflict_message(Some(&invalid)), fallback);
        }
        assert!(fallback.contains("HTTP 409"));
    }

    pub(super) fn fingerprint(at: u64, prediction: &str) -> crate::fingerprint::FingerprintRecord {
        crate::fingerprint::FingerprintRecord {
            model: "gpt-6.3-astra".into(),
            effort: "low".into(),
            status: "ok".into(),
            prediction: prediction.into(),
            prediction_name: prediction.into(),
            probability: Some(0.9),
            used_outputs: 3,
            decision: Some("model".into()),
            reason: None,
            results: Vec::new(),
            detected_at: at,
        }
    }

    #[test]
    fn desktop_presence_is_short_lived_and_follows_shared_wire_ids() {
        let mut space = test_local();
        let dev = Uuid::new_v4();
        let mut machine: Machine =
            serde_json::from_value(json!({"id":dev,"name":"mobile","primary":false,"seen":now()}))
                .unwrap();
        let a = crate::import::plan("a@example.com----example----", &[], &Default::default())
            .unwrap()
            .0
            .remove(0);
        let id = a.info.id;
        let wire = Uuid::new_v4();
        let row = Portable::local(&a, dev, None);
        let mut login = DesktopLogin {
            wire,
            group: space.group(&row),
            at: now(),
        };
        space.base.insert(id, row);
        space.wire.insert(id, wire);
        assert!(space.publish_login(&a).is_none());
        assert_eq!(
            space.login_view(&machine, &login).unwrap()["account"],
            json!(id)
        );
        machine.suspended = true;
        assert!(space.login_view(&machine, &login).is_none());
        machine.suspended = false;
        login.at = now() - 121;
        assert!(space.login_view(&machine, &login).is_none());
        login.at = now();
        space.private_collisions.insert(id);
        assert!(space.login_view(&machine, &login).is_none());
        space.private_collisions.clear();
        space.base.get_mut(&id).unwrap().info.email = "other@example.com".into();
        assert!(space.login_view(&machine, &login).is_none());
        let usage = crate::usage::BadgeUsage::default();
        let legacy = serde_json::to_value(&usage).unwrap();
        let report: DeviceReport = serde_json::from_value(legacy.clone()).unwrap();
        assert!(report.login.is_none() && report.usage.as_ref() == Some(&usage));
        let data = serde_json::to_value(DeviceReport {
            login: Some(login),
            ..report
        })
        .unwrap();
        assert_eq!(
            serde_json::from_value::<crate::usage::BadgeUsage>(data.clone()).unwrap(),
            usage
        );
        let decoded: DeviceReport = serde_json::from_value(data).unwrap();
        assert!(decoded.login.is_some() && decoded.usage.as_ref() == Some(&usage));
    }

    pub(super) fn subscription_account() -> Account {
        let mut a = crate::import::plan("sub@example.com----example----", &[], &Default::default())
            .unwrap()
            .0
            .remove(0);
        let mut obs = crate::codex::initial_observation(&crate::codex::Identity {
            email: a.info.email.clone(),
            user_id: Some("private-user".into()),
            workspace_id: Some("private-workspace".into()),
            plan: Some("plus".into()),
        });
        obs.online_verified_at = Some(100);
        obs.subscription_check = Some(SubscriptionCheck {
            source: "entitlement".into(),
            until: Some(1900000000),
            checked_at: 100,
        });
        a.record_desktop(obs);
        a
    }

    #[test]
    fn subscription_is_visible_on_paired_device_without_local_access() {
        let sender = test_local();
        let a = subscription_account();
        let id = a.info.id;
        let mut peer = test_local();
        peer.key = sender.key.clone();
        let published = rows(&sender, &[a], &BTreeMap::from([(id, String::new())]));
        let wire = serde_json::to_string(&published).unwrap();
        assert!(!wire.contains("private-user") && !wire.contains("private-workspace"));
        let sealed = seal(&sender.key, "book/fixture", wire.as_bytes()).unwrap();
        peer.base =
            serde_json::from_slice(&open(&peer.key, "book/fixture", &sealed).unwrap()).unwrap();
        let mut recipient = peer.base[&id].materialize();
        assert!(recipient.info.team_subscription.is_none());
        assert!(recipient.desktop.is_none() && recipient.link.is_none());
        let shared = peer.subscription_view(&recipient).unwrap();
        let devices = json!({"device":peer.device, "devices":[{"id":sender.device,"name":"Office"}],
            "accounts":{(id.to_string()):{"subscription":shared}}});
        let mut view = json!(recipient.view());
        annotate(&devices, &recipient, &mut view);
        assert_eq!(view["subscriptionUntil"], 1900000000);
        assert_eq!(view["subscriptionCheckedAt"], 100);
        assert_eq!(view["subscriptionSource"], "entitlement");
        assert_eq!(view["subscriptionDevice"], "Office");
        assert!(view["observed"].is_null());
        assert!(peer.publish_login(&recipient).is_none());
        let next = rows(&peer, &[recipient.clone()], &BTreeMap::new());
        assert_eq!(digest(&peer.base).unwrap(), digest(&next).unwrap());
        peer.held.insert(id);
        assert!(peer.subscription_view(&recipient).is_none());
        peer.held.clear();
        recipient.info.email = "changed@example.com".into();
        assert!(peer.subscription_view(&recipient).is_none());
        assert!(peer
            .portable(&recipient, peer.base.get(&id))
            .info
            .team_subscription
            .is_none());
    }

    #[test]
    fn subscription_updates_merge_independently_of_profile_edits_and_login() {
        let mut space = test_local();
        let mut a = subscription_account();
        let id = a.info.id;
        let published = space.portable(&a, None);
        let mut legacy = published.clone();
        legacy.info.team_subscription = None;
        let old_wire = serde_json::to_string(&legacy).unwrap();
        assert!(!old_wire.contains("teamSubscription"));
        space
            .base
            .insert(id, serde_json::from_str(&old_wire).unwrap());
        assert!(published.same(&legacy));
        let mut remote = Rows::from([(id, published)]);
        let peer = remote.get_mut(&id).unwrap();
        peer.info.notes = "peer edit".into();
        peer.info.team_subscription.as_mut().unwrap().check = SubscriptionCheck {
            checked_at: 200,
            source: "free".into(),
            until: None,
        };
        let local = rows(&space, &[a.clone()], &BTreeMap::new());
        let merged = merge(&space, &local, &remote, &HashSet::new())
            .unwrap()
            .shared;
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[&id].info.notes, "peer edit");
        space.base = merged;
        let view = space.subscription_view(&a).unwrap();
        assert_eq!(view["check"]["source"], "free");
        assert!(view["check"]["until"].is_null());
        let obs = a.desktop.as_mut().unwrap();
        obs.subscription_check.as_mut().unwrap().checked_at = 300;
        assert!(space.subscription_view(&a).is_none());
        let local = rows(&space, &[a.clone()], &BTreeMap::new());
        assert_eq!(
            merge(&space, &local, &remote, &HashSet::new())
                .unwrap()
                .shared[&id]
                .info
                .team_subscription
                .as_ref()
                .unwrap()
                .check
                .checked_at,
            300
        );
        let obs = a.desktop.as_mut().unwrap();
        obs.subscription_check = None;
        obs.subscription_until = Some(1900000000);
        assert_eq!(
            space.subscription_sample(&a).unwrap().check.source,
            "authorization"
        );
        a.desktop.as_mut().unwrap().workspace_id = Some("another".into());
        assert!(space.subscription_view(&a).is_none());
        a.desktop.as_mut().unwrap().identity_unverified = true;
        assert!(space.subscription_sample(&a).is_none());
    }

    #[test]
    fn fingerprint_round_trips_in_team_wire_and_keeps_newest_copy() {
        let mut accounts = crate::import::plan(
            "sample@example.com----example----",
            &[],
            &crate::import::BatchOptions::default(),
        )
        .unwrap()
        .0;
        let older = fingerprint(10, "gpt-6.3-astra");
        let newer = fingerprint(20, "gpt-5.6-luna");
        accounts[0].fingerprint = Some(older.clone());
        let portable = Portable::local(&accounts[0], Uuid::new_v4(), None);
        assert_eq!(portable.info.team_fingerprint.as_ref(), Some(&older));
        let wire = serde_json::to_value(&portable).unwrap();
        // Older clients ignore unknown AccountInfo keys instead of failing.
        assert_eq!(
            wire.pointer("/info/teamFingerprint/prediction"),
            Some(&json!("gpt-6.3-astra"))
        );
        let restored = portable.materialize();
        assert_eq!(restored.fingerprint.as_ref(), Some(&older));
        assert!(restored.info.team_fingerprint.is_none());
        assert_eq!(
            latest_fingerprint(&Some(older.clone()), &Some(newer.clone())),
            Some(newer.clone())
        );
        assert_eq!(
            latest_fingerprint(&Some(older.clone()), &None),
            Some(older.clone())
        );
        assert_eq!(latest_fingerprint(&None, &Some(newer.clone())), Some(newer));
    }

    #[test]
    fn simultaneous_fingerprints_choose_the_same_result_on_both_devices() {
        let a = Some(fingerprint(10, "gpt-6.3-astra"));
        let b = Some(fingerprint(10, "gpt-5.6-luna"));
        let chosen = latest_fingerprint(&a, &b);
        assert_eq!(chosen, latest_fingerprint(&b, &a));
        assert_eq!(chosen, latest_fingerprint(&a, &chosen));
        assert_eq!(chosen, latest_fingerprint(&b, &chosen));
    }

    #[test]
    fn repeated_quota_and_subscription_checks_do_not_dirty_the_wire() {
        let mut s = test_local();
        let mut a = subscription_account();
        let id = a.info.id;
        let obs = a.desktop.as_mut().unwrap();
        obs.quota = Some(Quota {
            windows: vec![crate::quota::QuotaWindow {
                used_percent: 31.0,
                duration_minutes: Some(300),
                resets_at: Some(9000),
            }],
            status: crate::quota::QuotaStatus::Available,
            reset_cards: Some(1),
            next_card_expiry: Some(500),
            card_expiries: vec![500],
            cards_checked_at: Some(100),
            skydive: None,
        });
        let mut old = s.portable(&a, None);
        assert!(old.reading.is_none());
        old.reading = Reading::checked(&a, s.device, "main");
        old.reading.as_mut().unwrap().device = Uuid::new_v4();
        s.base.insert(id, old.clone());
        let merge_one = |account: &Account| {
            let mut sample = s.portable(account, Some(&old));
            sample.reading = Reading::checked(account, s.device, "main");
            let local = BTreeMap::from([(id, sample)]);
            merge(&s, &local, &s.base, &HashSet::new())
                .unwrap()
                .shared
                .remove(&id)
                .unwrap()
        };
        let obs = a.desktop.as_mut().unwrap();
        obs.online_verified_at = Some(1000);
        obs.quota.as_mut().unwrap().cards_checked_at = Some(1000);
        obs.subscription_check.as_mut().unwrap().checked_at = 1000;
        assert_eq!(digest(&merge_one(&a)).unwrap(), digest(&old).unwrap());
        a.info.notes = "local edit".into();
        let row = merge_one(&a);
        assert_eq!(row.info.notes, "local edit");
        assert_eq!(digest(&row.reading).unwrap(), digest(&old.reading).unwrap());
        for n in 0..5 {
            let mut next = a.clone();
            let q = next.desktop.as_mut().unwrap().quota.as_mut().unwrap();
            match n {
                0 => q.windows[0].used_percent += 0.1,
                1 => q.windows[0].resets_at = Some(9500),
                2 => q.reset_cards = Some(0),
                3 => q.status = crate::quota::QuotaStatus::LimitReached,
                _ => q.skydive = Some(crate::quota::SkydiveQuota::Shared),
            }
            assert_eq!(merge_one(&next).reading.unwrap().at, 1000);
        }
    }

    #[test]
    fn wire_extensions_survive_edits_without_becoming_local_login_fields() {
        let mut s = test_local();
        let mut a = subscription_account();
        let id = a.info.id;
        let old = s.portable(&a, None);
        let mut value = serde_json::to_value(&old).unwrap();
        // Old snapshots have no extensions and must retain their digest.
        let plain: Portable = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(digest(&plain).unwrap(), digest(&old).unwrap());
        assert_eq!(
            digest(&plain.info).unwrap(),
            digest(&plain.info.profile).unwrap()
        );
        value["futureMetadata"] = json!({"counter":7});
        value["info"]["futureField"] = json!("optional");
        value["info"]["link"] = json!("must stay opaque");
        let peer: Portable = serde_json::from_value(value.clone()).unwrap();
        assert!(peer.materialize().link.is_none());
        s.base.insert(id, old.clone());
        a.info.notes = "changed".into();
        let mine = BTreeMap::from([(id, s.portable(&a, Some(&old)))]);
        let rows = merge(&s, &mine, &BTreeMap::from([(id, peer)]), &HashSet::new())
            .unwrap()
            .shared;
        let merged = serde_json::to_value(&rows[&id]).unwrap();
        assert_eq!(merged["futureMetadata"], value["futureMetadata"]);
        assert_eq!(merged["info"]["futureField"], "optional");
        assert_eq!(merged["info"]["notes"], "changed");
        value["info"]["availability"] = json!("notSupported");
        assert!(serde_json::from_value::<Portable>(value).is_err());
    }

    #[test]
    fn quota_readings_keep_card_inventory_until_a_new_check() {
        let reading = |at, cards: Option<u32>| Reading {
            extensions: BTreeMap::new(),
            device: Uuid::new_v4(),
            at,
            quota: Quota {
                windows: vec![],
                skydive: None,
                reset_cards: cards,
                cards_checked_at: None,
                next_card_expiry: cards.filter(|count| *count > 0).map(|_| 100),
                card_expiries: vec![100; cards.unwrap_or_default() as usize],
                status: crate::quota::QuotaStatus::Available,
            },
        };
        // A legacy reading has no separate verification time for cards.
        let old: Reading =
            serde_json::from_value(serde_json::to_value(reading(10, Some(2))).unwrap()).unwrap();
        let preserved = old.merge(reading(20, None)).merge(reading(30, None));
        assert_eq!(preserved.at, 30);
        assert_eq!(preserved.quota.reset_cards, Some(2));
        assert_eq!(preserved.quota.cards_checked_at, Some(10));
        assert_eq!(preserved.quota.next_card_expiry, Some(100));
        let mut account =
            crate::import::plan("owner@example.com----fixture----", &[], &Default::default())
                .unwrap()
                .0
                .remove(0);
        let mut local = crate::codex::initial_observation(&crate::codex::Identity {
            email: account.info.email.clone(),
            user_id: Some("fixture".into()),
            workspace_id: None,
            plan: None,
        });
        local.online_verified_at = Some(30);
        local.quota = Some(reading(30, None).quota);
        account.record_desktop(local);
        let mut view = json!(account.view());
        annotate(
            &json!({"device": preserved.device,"accounts":{(account.info.id.to_string()):{"reading":preserved}}}),
            &account,
            &mut view,
        );
        assert_eq!(view["observed"]["quota"]["resetCards"], 2);
        assert_eq!(view["observed"]["quota"]["cardsCheckedAt"], 10);
        assert!(view["deviceReading"].is_null());
        let empty = preserved.merge(reading(25, Some(0)));
        assert_eq!(empty.at, 30);
        assert_eq!(empty.quota.reset_cards, Some(0));
        assert_eq!(empty.quota.cards_checked_at, Some(25));
    }

    #[test]
    fn utf8_device_names_preserve_short_names_and_resolve_collisions() {
        for name in ["书房电脑", "abcdefgh1234", "🖥🖥🖥", " 一号 "] {
            assert_eq!(device_name(name).unwrap(), name.trim());
        }
        for name in ["书房电脑1", "abcdefgh12345", "🖥🖥🖥a", "  ", "a\nb"] {
            assert!(device_name(name).is_err());
        }
        let mut devices: Vec<Machine> = ["设备02", "旧的设备名称", "旧的设备名称二", "主机"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                serde_json::from_value(json!({
                    "id":Uuid::new_v4(),"badge":i+1,"seen":1,"joined":1,"name":name,"primary":false
                }))
                .unwrap()
            })
            .collect();
        normalize_names(&mut devices);
        devices.reverse();
        normalize_names(&mut devices);
        assert_eq!(
            devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["主机", "设备03", "设备01", "设备02"]
        );
    }

    #[tokio::test]
    async fn personal_number_reuse_after_deletion_keeps_recoverable_rows() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let path = &state.path;
        let mut v = Vault::new("synthetic-reservation").unwrap();
        let mut s = test_local();
        let mut accounts = crate::import::plan(
            "team@example.com----mock----\nprivate@example.com----mock----\nsaved@example.com----mock----\narchived@example.com----mock----",
            &[], &Default::default(),
        ).unwrap().0;
        let saved = accounts.remove(2);
        let saved_number = saved.info.number.clone();
        let archived = accounts[2].info.id;
        accounts[2].archived_at = Some(100);
        let id = accounts[0].info.id;
        let previous = accounts[0].info.number.clone();
        let remove_id = accounts[1].info.id;
        let freed = accounts[1].info.number.clone();
        remember_local(&mut s, &accounts);
        s.owned
            .as_mut()
            .unwrap()
            .insert(saved.info.id, saved_number.clone());
        s.saved.insert(saved.info.id, saved);
        s.base
            .insert(id, Portable::local(&accounts[0], s.device, None));
        v.book.accounts = accounts;
        store(&v, path, &s).unwrap();
        state.guard().unwrap().current = Some(v);
        crate::remove_from_book(&state, remove_id).await.unwrap();
        let mut inner = state.guard().unwrap();
        let v = inner.vault().unwrap();
        // Simulate the last write from a sync that read the book before deletion.
        let parked = Uuid::new_v4();
        let mut parked_row = v.book.accounts[0].clone();
        parked_row.info.id = parked;
        s.owned.as_mut().unwrap().insert(parked, "PARKED".into());
        s.parked = Some(vec![parked_row]);
        store(v, path, &s).unwrap();
        let after = load(v, path).unwrap().unwrap();
        let owned = after.owned.as_ref().unwrap();
        assert!(owned.contains_key(&parked));
        s.parked = None;
        store(v, path, &s).unwrap();
        assert!(
            !owned.contains_key(&remove_id),
            "deleted UUID still owns a number"
        );
        assert!(owned.contains_key(&archived));
        assert!(
            save_personal(v, path, id, Some(&previous), &saved_number, v.book.clone()).is_err()
        );
        save_personal(v, path, id, Some(&previous), &freed, v.book.clone()).unwrap();
        let reopened = Vault::from_file(path, "synthetic-reservation").unwrap();
        let after = load(&reopened, path).unwrap().unwrap();
        assert_eq!(after.owned.as_ref().unwrap()[&id], freed);
        assert_eq!(after.saved.len(), 1);
        assert_eq!(reopened.book.accounts.len(), 2);
    }
    #[test]
    fn personal_number_and_editor_history_are_independent_of_team_rows() {
        use crate::account_activity::Kind;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("book");
        let mut vault = Vault::new("synthetic-editor-check").unwrap();
        let mut s = test_local();
        vault.book.accounts = crate::import::plan(
            "a@example.com----sample----\nb@example.com----demo----",
            &[],
            &Default::default(),
        )
        .unwrap()
        .0;
        remember_local(&mut s, &vault.book.accounts);
        let id = vault.book.accounts[0].info.id;
        let old = vault.book.accounts[0].info.number.clone();
        let taken = vault.book.accounts[1].info.number.clone();
        vault.book.accounts[0].info.number = "TEAM-09".into();
        let row = &vault.book.accounts[0];
        s.base.insert(id, Portable::local(row, s.device, None));
        s.saved.insert(id, row.clone());
        store(&vault, &path, &s).unwrap();
        let mut book = vault.book.clone();
        book.tag_presets.push("preset".into());
        book.log_change(
            &vault,
            &path,
            id,
            &[Kind::PersonalNumber, Kind::Password, Kind::Fingerprint],
            12,
        );
        assert!(save_personal(&mut vault, &path, id, Some(&old), &taken, book.clone()).is_err());
        assert!(save_personal(&mut vault, &path, id, Some("stale"), "NEW", book.clone()).is_err());
        save_personal(&mut vault, &path, id, Some(&old), "NEW", book).unwrap();
        let reopened = Vault::from_file(&path, "synthetic-editor-check").unwrap();
        assert_eq!(reopened.book.accounts[0].info.number, "TEAM-09");
        let local = load(&reopened, &path).unwrap().unwrap();
        assert_eq!(
            personal_book(&local, &reopened.book).accounts[0]
                .info
                .number,
            "NEW"
        );
        assert_eq!(reopened.book.tag_presets, ["preset"]);
        let events = &reopened.book.history[&id];
        assert_eq!(events.len(), 3);
        assert!(events.iter().all(|event| event.actor
            == if event.kind == Kind::PersonalNumber {
                None
            } else {
                Some(s.device)
            }));
        assert!(!serde_json::to_string(events).unwrap().contains("sample"));
        let mut copy = events.clone();
        combine(&mut copy, events.iter().cloned(), 64);
        assert_eq!(&copy, events);
    }

    #[test]
    fn restore_preserves_team_and_pending_enrollment_is_repeatable() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("book");
        let mut vault = Vault::new("test-only-backup").unwrap();
        let mut s = test_local();
        vault.book.accounts =
            crate::import::plan("a@example.com----sample----", &[], &Default::default())
                .unwrap()
                .0;
        let row = &vault.book.accounts[0];
        let id = row.info.id;
        s.base.insert(id, Portable::local(row, s.device, None));
        store(&vault, &path, &s).unwrap();
        let mut incoming = crate::model::Book::default();
        protect_restore(&vault, &path, &mut incoming).unwrap();
        assert_eq!(incoming.accounts.len(), 1);
        incoming.accounts[0].info.notes = "outdated".into();
        protect_restore(&vault, &path, &mut incoming).unwrap();
        let local = rows(&s, &incoming.accounts, &BTreeMap::new());
        assert!(local[&id].same(&s.base[&id]));
        assert!(merge(&s, &local, &s.base, &HashSet::new())
            .unwrap()
            .shared
            .contains_key(&id));
        let next = || {
            enrollment(&vault, &path, "https://example.invalid", "setup", true)
                .unwrap()
                .0
        };
        let a = next();
        let b = next();
        assert!(a.key == b.key && a.token == b.token);
    }

    #[tokio::test]
    async fn confirm_local_email_waits_for_server_ack() {
        for success in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let state = AppState::new(dir.path()).unwrap();
            let mut s = test_local();
            s.protocol = 2;
            s.device_roles_v2 = true;
            let account = subscription_account();
            let id = account.info.id;
            let chosen = s.portable(&account, None);
            let mut incoming = chosen.clone();
            incoming.info.email = "stale@example.com".into();
            incoming.info.notes = "team".into();
            s.base.insert(id, incoming.clone());
            s.held.insert(id);
            let reply = |version: i64, row: Portable| {
                json!({"protocol":2,"book":s.book,"device":s.device,
                "devices":[{"id":s.device,"name":"QA","primary":true,"seen":now()}],
                "primary":true,"deviceRolesV2":true,"claims":{},"version":version,
                "registry":s.registry(&Rows::from([(id,row)]))})
            };
            let ack = if success {
                (200, reply(2, chosen.clone()))
            } else {
                (409, json!({}))
            };
            let (url, worker) = retry_fixture(vec![(200, reply(1, incoming.clone())), ack], |_| {});
            s.server = url;
            let mut vault = Vault::new("rebind-fixture").unwrap();
            vault
                .commit(
                    &state.path,
                    crate::model::Book {
                        accounts: vec![account],
                        ..Default::default()
                    },
                )
                .unwrap();
            let edit = vault.edit_version(&vault.book.accounts[0]).unwrap();
            store(&vault, &state.path, &s).unwrap();
            let g = {
                let mut inner = state.guard().unwrap();
                inner.current = Some(vault);
                inner.generation
            };
            let result = process(
                &state,
                Action::KeepEmail {
                    account: id,
                    email: incoming.info.email.clone(),
                    version: 1,
                    edit,
                },
                g,
            )
            .await;
            assert_eq!(result.is_ok(), success, "{:?}", result.err());
            let requests = worker.join().unwrap();
            assert_eq!(requests.len(), 2);
            assert!(requests[1]["payload"].is_string());
            let saved = unlocked(&state, g, |v| load(v, &state.path))
                .unwrap()
                .unwrap();
            assert_eq!(saved.held.contains(&id), !success);
            assert_eq!(
                saved.base[&id].info.email,
                if success {
                    chosen.info.email.as_str()
                } else {
                    incoming.info.email.as_str()
                }
            );
            assert_eq!(saved.base[&id].info.notes, "team");
        }
    }

    #[test]
    fn stale_notes_never_revert_a_remote_rebind() {
        let mut s = test_local();
        let a = subscription_account();
        let id = a.info.id;
        s.base.insert(id, s.portable(&a, None));
        let mut mine = s.base.clone();
        mine.get_mut(&id).unwrap().info.notes = "offline edit".into();
        let mut remote = s.base.clone();
        remote.get_mut(&id).unwrap().info.email = "new@example.com".into();
        isolate_rebinds(&mut s, &mine, &remote, &HashSet::new());
        assert!(s.held.contains(&id));
        let out = merge(&s, &mine, &remote, &HashSet::new()).unwrap().shared;
        assert!(out[&id].same_core(&remote[&id]));
        s.base = remote.clone();
        isolate_rebinds(&mut s, &mine, &remote, &HashSet::new());
        assert!(s.held.contains(&id));
        isolate_rebinds(&mut s, &mine, &mine, &HashSet::new());
        assert!(s.held.is_empty());
    }

    #[test]
    fn only_an_unsynced_local_email_edit_can_change_the_team_address() {
        let mut s = test_local();
        s.device_roles_v2 = true;
        let a = subscription_account();
        let id = a.info.id;
        s.base.insert(id, s.portable(&a, None));
        let remote = s.base.clone();
        let mut mine = s.base.clone();
        mine.get_mut(&id).unwrap().info.email = "chosen@example.com".into();
        isolate_rebinds(&mut s, &mine, &remote, &HashSet::new());
        assert!(s.held.remove(&id));
        let event = Event {
            id: Uuid::new_v4(),
            kind: crate::account_activity::Kind::Email,
            actor: Some(s.device),
            at: now(),
            verdict: None,
        };
        mine.get_mut(&id).unwrap().events.push(event.clone());
        isolate_rebinds(&mut s, &mine, &remote, &HashSet::from([id]));
        assert!(s.held.is_empty());
        s.base.get_mut(&id).unwrap().events.push(event);
        isolate_rebinds(&mut s, &mine, &remote, &HashSet::new());
        assert!(s.held.contains(&id));
    }

    #[test]
    fn keep_email_preserves_team_fields_and_checks_permissions_and_duplicates() {
        let mut s = test_local();
        s.device_roles_v2 = true;
        let a = subscription_account();
        let id = a.info.id;
        let mine = s.portable(&a, None);
        let mut peer = mine.clone();
        peer.info.email = "team@example.com".into();
        peer.info.notes = "team notes".into();
        peer.info.availability = crate::model::Availability::Frozen;
        s.base.insert(id, peer);
        let mut out = s.base.clone();
        assert!(keep_email(&s, &s.base, &mut out, &mine).is_err());
        s.held.insert(id);
        keep_email(&s, &s.base, &mut out, &mine).unwrap();
        assert!(same_email(&out[&id], &mine));
        assert_eq!(out[&id].info.notes, "team notes");
        assert!(out[&id].info.availability.blocked() && out[&id].reading.is_none());
        assert!(s.held.contains(&id));
        assert_eq!(out[&id].events.last().unwrap().actor, Some(s.device));
        s.devices = serde_json::from_value(
            json!([{"id":s.device,"name":"QA","primary":false,"seen":1,"external":true}]),
        )
        .unwrap();
        assert!(keep_email(&s, &s.base, &mut out, &mine).is_err());
        s.devices.clear();
        s.base.insert(Uuid::new_v4(), mine.clone());
        assert!(keep_email(&s, &s.base, &mut out, &mine).is_err());
    }

    #[test]
    fn held_rebind_does_not_block_independent_changes_or_publish_stale_data() {
        let mut s = test_local();
        let rows = crate::import::plan(
            "a@example.com----sample----\nb@example.com----sample----",
            &[],
            &Default::default(),
        )
        .unwrap()
        .0;
        let id = rows[0].info.id;
        let other = rows[1].info.id;
        for row in &rows {
            s.base
                .insert(row.info.id, Portable::local(row, s.device, None));
        }
        let mut remote = s.base.clone();
        remote.get_mut(&id).unwrap().info.email = "new@example.com".into();
        let mut local = s.base.clone();
        local.get_mut(&other).unwrap().info.notes = "update".into();
        s.held.insert(id);
        let merged = merge(&s, &local, &remote, &HashSet::from([id]))
            .unwrap()
            .shared;
        assert_eq!(merged[&id].info.email, "new@example.com");
        assert_eq!(merged[&other].info.notes, "update");
        assert!(merged.len() == 2);
    }

    #[test]
    fn only_a_matching_receipt_can_finish_an_interrupted_claim() {
        let id = Uuid::new_v4();
        let device = Uuid::new_v4();
        let receipt = Uuid::new_v4();
        let i = Intent {
            draft: true,
            id,
            version: String::new(),
            receipt: Some(receipt),
        };
        let history = json!({"history":[{"kind":"claim","actor":device,"receipt":receipt}]});
        assert!(i.completed(&history, device));
        assert!(!i.completed(&history, Uuid::new_v4()));
        assert!(!i.completed(
            &json!({"history":[{"actor":device,"receipt":Uuid::new_v4()}]}),
            device
        ));
    }
    #[test]
    fn envelopes_bind_book_and_version() {
        let key = random();
        let payload = seal(&key, "book/1/a/2", b"fixture").unwrap();
        assert_eq!(*open(&key, "book/1/a/2", &payload).unwrap(), b"fixture");
        for other in ["book/1/b/2", "book/1/a/1", "pair/1/a"] {
            assert!(open(&key, other, &payload).is_err());
        }
        assert!(open(&random(), "book/1/a/2", &payload).is_err());
    }
    pub(crate) fn withdraw_active_fixture(
        v: &mut Vault,
        path: &Path,
        id: Uuid,
        identity: &crate::codex::Identity,
    ) {
        let mut s = test_local();
        s.primary = false;
        s.distribution = true;
        s.external_devices = true;
        s.devices=serde_json::from_value(json!([{"id":s.device,"name":"QA","primary":false,"external":true,"seen":1,"end":now()+3600}])).unwrap();
        for row in &v.book.accounts {
            s.base
                .insert(row.info.id, Portable::local(row, s.device, None));
        }
        remember_withdrawal(&mut s, &v.book.accounts, &HashSet::from([id]), identity);
        s.base.remove(&id);
        v.book.accounts.retain(|r| r.info.id != id);
        store(v, path, &s).unwrap();
    }

    #[tokio::test]
    async fn expired_cache_is_parked_offline_until_the_server_confirms() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let mut s = test_local();
        s.primary = false;
        s.devices = serde_json::from_value(
            json!([{"id":s.device,"name":"QA","primary":false,"seen":1,"end":301}]),
        )
        .unwrap();
        let mut vault = Vault::new("qa-only-offline").unwrap();
        vault
            .commit(&state.path, crate::model::Book::default())
            .unwrap();
        store(&vault, &state.path, &s).unwrap();
        let g = {
            let mut inner = state.guard().unwrap();
            inner.current = Some(vault);
            inner.generation
        };
        let result = expire_on_error::<()>(&state, g, &mut s, Err(GATEWAY_FAILED.into()));
        assert!(result.unwrap_err().contains("已暂停"));
        let mut current = unlocked(&state, g, |v| load(v, &state.path))
            .unwrap()
            .unwrap();
        assert_eq!(current.device, s.device);
        assert!(current.parked.is_some());
        let result = expire_on_error::<()>(&state, g, &mut current, Err(EXPIRED.into()));
        assert_eq!(result.unwrap_err(), EXPIRED);
        assert!(load(state.guard().unwrap().vault().unwrap(), &state.path)
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn change_server_cancels_background_sync_without_reconnecting() {
        use std::net::TcpListener;
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let mut s = test_local();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        s.server = format!("http://{}", listener.local_addr().unwrap());
        let mut vault = Vault::new("qa-only-pr63").unwrap();
        vault
            .commit(&state.path, crate::model::Book::default())
            .unwrap();
        store(&vault, &state.path, &s).unwrap();
        let g = {
            let mut inner = state.guard().unwrap();
            inner.current = Some(vault);
            inner.generation
        };
        let wait = || async {
            loop {
                if let Ok((stream, _)) = listener.accept() {
                    return stream;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let sync = process(&state, Action::Sync { background: true }, g);
        tokio::pin!(sync);
        let _first = tokio::select! {
            result=&mut sync=> panic!("unexpected sync completion {result:?}"),
            stream=tokio::time::timeout(Duration::from_secs(5),wait())=>stream.unwrap(),
        };
        {
            // Poll the change until queued behind the sync. Never poll it again
            // after the lock is released, so no connection to the new host occurs.
            let change = process(
                &state,
                Action::ChangeServer {
                    server: "https://new.invalid".into(),
                },
                g,
            );
            tokio::pin!(change);
            tokio::select! {
                biased;
                _=&mut change=>panic!("expected synchronization lock to be held initially"),
                result=&mut sync=>assert_eq!(result.unwrap_err(),CHANGED),
                _=tokio::time::sleep(Duration::from_secs(2))=>panic!("background sync did not yield"),
            }
        } // Dropping the queued waiter returns its reserved mutex permit.
        assert!(state.devices.try_lock().is_ok());
        assert!(listener.accept().is_err());
    }

    pub(super) fn test_local() -> Local {
        Local {
            distribution: false,
            external_devices: false,
            delivery_cursor: None,
            withdrawn_desktop: None,
            grants: Default::default(),
            server: String::new(),
            token: Secret::default(),
            key: random(),
            book: Uuid::new_v4(),
            device: Uuid::new_v4(),
            primary: true,
            devices: vec![],
            version: 1,
            expires: None,
            last: 0,
            last_upload: 0,
            sample_count: 0,
            base: Rows::new(),
            private_collisions: HashSet::new(),
            owned: Some(BTreeMap::new()),
            receiving: HashSet::new(),
            leaving: false,
            leave_requested: false,
            held: HashSet::new(),
            publishing: BTreeMap::new(),
            parked: None,
            device_access: true,
            device_color: false,
            can_rename_devices: false,
            monitor_leases: false,
            announcements: false,
            announcement_epoch: None,
            announcement: None,
            clear_claims: false,
            idle_manager: false,
            wire: BTreeMap::new(),
            saved: BTreeMap::new(),
            saved_targets: BTreeMap::new(),
            alternatives: Rows::new(),
            intents: BTreeMap::new(),
            protocol: 0,
            primary_account_control: false,
            device_roles_v2: false,
            device_pass: false,
            cluster_layouts: false,
            layouts: BTreeMap::new(),
            retain_manager: false,
            journal: None,
            claims: Value::Null,
            pending: BTreeMap::new(),
        }
    }
    #[test]
    fn invitation_expiry_never_revokes_access_but_real_guards_still_block() {
        let mut s = test_local();
        let row = crate::import::plan("a@example.com----fixture----", &[], &Default::default())
            .unwrap()
            .0
            .remove(0);
        let id = row.info.id;
        let email = &row.info.email;
        s.base.insert(id, Portable::local(&row, s.device, None));
        s.expires = Some(300);
        for now in [299, 300, 301] {
            check_shared_access(&s, id, email, now).unwrap();
        }
        let blocked = |s: &Local, text: &str| {
            assert!(check_shared_access(s, id, email, 301)
                .unwrap_err()
                .contains(text))
        };
        assert!(check_shared_access(&s, id, "other@example.com", 301)
            .unwrap_err()
            .contains("不一致"));
        s.held.insert(id);
        blocked(&s, "换绑");
        s.held.clear();
        s.leaving = true;
        blocked(&s, "断开");
        s.leaving = false;
        s.leave_requested = true;
        blocked(&s, "请求待确认");
        s.leave_requested = false;
        s.parked = Some(Default::default());
        blocked(&s, "暂停");
        s.parked = None;
        s.devices = serde_json::from_value(
            json!([{"id":s.device,"name":"QA","primary":false,"seen":1,"end":301}]),
        )
        .unwrap();
        check_shared_access(&s, id, email, 300).unwrap();
        blocked(&s, "合同");
        check_shared_access(&s, Uuid::new_v4(), email, 301).unwrap();
    }

    #[test]
    fn contract_role_is_independent_of_expiry_and_preserves_older_vaults() {
        let mut s = test_local();
        s.primary = false;
        s.devices = serde_json::from_value(
            json!([{"id":s.device,"name":"QA","primary":false,"seen":1,"end":1234567890}]),
        )
        .unwrap();
        assert!(!s.external());
        assert!(s
            .set_external(&mut json!({}), Some(1234567890), true)
            .is_err());
        s.distribution = true;
        assert!(s.external());
        s.external_devices = true;
        assert!(!s.external());
        s.devices[0].external = true;
        assert!(s.external());
        let mut change = json!({});
        s.set_external(&mut change, Some(1234567890), false)
            .unwrap();
        assert_eq!(change["external"], false);
    }

    #[test]
    fn cluster_layout_shares_only_owned_team_geometry() {
        let mut s = test_local();
        let (accounts, _) = crate::import::plan(
            "one@example.com----fixture----\ntwo@example.com----fixture----",
            &[],
            &Default::default(),
        )
        .unwrap();
        let local = accounts[0].info.id;
        let wire = Uuid::new_v4();
        s.wire.insert(local, wire);
        s.base
            .insert(local, Portable::local(&accounts[0], s.device, None));
        let private = accounts[1].info.id;
        let v = json!({"shareWith":s.device,"positions":{"device:local":[50,60],"g1":[61,122],local.to_string():[72,92,"g1"],private.to_string():[66,77,"g1"]},
            "groups":[{"id":"g1","host":"local","type":"folder","name":"Desk"},{"id":"g2","type":"auth","name":"queue"}],
            "entries":{local.to_string():{"folder":"g1","queue":"g2"}}});
        let update = layout::offer(&s, Some(&v));
        let cipher = update["publish"].as_str().unwrap().to_string();
        let bytes = open(
            &s.key,
            &format!("cluster/1/{}/{}", s.book, s.device),
            &cipher,
        )
        .unwrap();
        let decoded: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded["groups"].as_array().unwrap().len(), 1);
        assert_eq!(decoded["accounts"].as_object().unwrap().len(), 1);
        assert_eq!(decoded["accounts"][wire.to_string()]["xy"], json!([22, 32]));
        assert!(!decoded.to_string().contains("queue"));
        s.layouts.insert(s.device, cipher);
        assert_eq!(layout::status(&s, Some(&v)), "synced");
        assert_eq!(layout::status(&s, None), "clearing");
        assert_eq!(layout::offer(&s, Some(&v)), json!({}));
        assert_eq!(layout::offer(&s, None)["clear"], true);
    }

    #[test]
    fn compact_preview_preserves_number_order_and_reuses_freed_slots() {
        let mut s = test_local();
        let (accounts, _) = crate::import::plan(
            "one@example.com----fixture----\ntwo@example.com----fixture----\nthree@example.com----fixture----",
            &[],
            &Default::default(),
        ).unwrap();
        for (account, number) in accounts.iter().zip(["GPT-001", "GPT-003", "GPT-010"]) {
            let mut row = Portable::local(account, s.device, None);
            row.info.number = number.to_owned();
            s.base.insert(row.info.id, row);
        }
        let plan = compact_numbers(&s).unwrap();
        assert_eq!(
            plan.iter()
                .map(|(_, old, new)| (old.as_str(), new.as_str()))
                .collect::<Vec<_>>(),
            [("GPT-003", "GPT-002"), ("GPT-010", "GPT-003")],
        );
        let changes = plan
            .into_iter()
            .map(|(id, _, new)| (id, new))
            .collect::<BTreeMap<_, _>>();
        let remote = s.base.clone();
        let mut merged = remote.clone();
        let blocked_id = accounts[2].info.id;
        let group = s.group(&s.base[&blocked_id]);
        s.claims = json!({(group):{"pending":[Uuid::new_v4()]}});
        assert!(compact_numbers(&s).is_err());
        assert!(apply_numbers(&s, &remote, &mut merged, changes.clone()).is_err());
        assert_eq!(merged[&accounts[1].info.id].info.number, "GPT-003");
        s.claims = Value::Null;
        apply_numbers(&s, &remote, &mut merged, changes).unwrap();
        assert_eq!(merged[&accounts[1].info.id].info.number, "GPT-002");
        assert_eq!(merged[&blocked_id].info.number, "GPT-003");
    }

    #[test]
    fn legacy_manager_backfill_preserves_claim_locks_and_uses_wire_ids() {
        let mut s = test_local();
        let (accounts, _) = crate::import::plan(
            "legacy@example.com----example----",
            &[],
            &crate::import::BatchOptions::default(),
        )
        .unwrap();
        let row = Portable::local(&accounts[0], s.device, None);
        let id = Uuid::new_v4();
        let mut rows = Rows::from([(id, row.clone())]);
        let group = s.group(&row);
        let index = s.registry(&rows);
        s.primary = false;
        assert_eq!(
            s.legacy_managers(&rows, &index).get(&id),
            Some(&s.device.to_string())
        );
        for claim in [
            json!({"steward":"idle"}),
            json!({"pending":[s.device]}),
            json!({"steward":Uuid::new_v4()}),
        ] {
            s.claims = json!({(group.clone()):claim});
            assert!(s.legacy_managers(&rows, &index).is_empty());
        }
        s.claims = Value::Null;
        rows.insert(Uuid::new_v4(), row);
        assert!(s.legacy_managers(&rows, &s.registry(&rows)).is_empty());
        s.devices.push(
            serde_json::from_value(
                json!({"id":s.device,"primary":false,"name":"QA","seen":now(),"end":now()+3600}),
            )
            .unwrap(),
        );
        assert!(s.legacy_managers(&rows, &index).is_empty());
    }

    #[test]
    fn primary_index_permission_preserves_steward_and_claim_locks() {
        let mut s = test_local();
        let other = Uuid::new_v4();
        let (accounts, _) = crate::import::plan(
            "sample@example.com----example----",
            &[],
            &crate::import::BatchOptions::default(),
        )
        .unwrap();
        let id = accounts[0].info.id;
        let r = Portable::local(&accounts[0], other, None);
        let group = s.group(&r);
        s.base.insert(id, r.clone());
        let mut legacy = serde_json::to_value(&s).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("primary_account_control");
        let legacy: Local = serde_json::from_value(legacy).unwrap();
        assert!(!legacy.can_manage(id));
        s.primary_account_control = true;
        assert!(s.can_manage(id));
        let view = s.view();
        assert_eq!(view["accounts"][id.to_string()]["canManage"], true);
        assert_eq!(view["accounts"][id.to_string()]["manager"], json!(other));
        s.primary = false;
        assert!(!s.can_manage(id));
        s.primary = true;
        s.claims = json!({(group):{"pending":[other]}});
        assert!(!s.can_manage(id));
        s.claims = Value::Null;
        s.base.insert(Uuid::new_v4(), r);
        assert!(!s.can_manage(id));
        assert_eq!(s.view()["accounts"][id.to_string()]["canManage"], false);
    }
    #[test]
    fn idle_manager_has_no_owner_and_stays_primary_managed() {
        let mut s = test_local();
        let other = Uuid::new_v4();
        let (accounts, _) = crate::import::plan(
            "idle@example.com----example----",
            &[],
            &crate::import::BatchOptions::default(),
        )
        .unwrap();
        let id = accounts[0].info.id;
        let r = Portable::local(&accounts[0], other, None);
        let group = s.group(&r);
        s.base.insert(id, r.clone());
        s.idle_manager = true;
        s.claims = json!({(group.clone()):{"steward":IDLE_MANAGER,"pending":[]}});
        assert_eq!(s.manager(&r), IDLE_MANAGER);
        assert!(!s.can_manage(id));
        s.primary_account_control = true;
        assert!(s.can_manage(id));
        let view = s.view();
        assert_eq!(view["idleManager"], true);
        assert_eq!(
            view["accounts"][id.to_string()]["manager"],
            json!(IDLE_MANAGER)
        );
        assert_eq!(view["accounts"][id.to_string()]["canManage"], true);
        let mut annotated = json!({});
        annotate(&view, &accounts[0], &mut annotated);
        assert_eq!(annotated["deviceName"], json!("空闲"));
        assert_eq!(annotated["deleteLocked"], true);
        s.primary = false;
        assert!(!s.can_manage(id));
        s.claims = json!({(group):{"steward":other,"pending":[]}});
        assert_eq!(s.manager(&r), other.to_string());
    }
    #[test]
    fn pending_email_keeps_team_label_but_blocks_management_and_team_observations() {
        let account = subscription_account();
        let id = account.info.id;
        let devices = json!({
            "devices":[{"id":"peer","name":"办公电脑"}],
            "accounts":{(id.to_string()):{"manager":"peer","pendingEmail":"team@example.com",
                "canManage":false,"subscription":{"check":{"until":1234}}}}
        });
        let mut row = json!({});
        annotate(&devices, &account, &mut row);
        assert_eq!(row["deviceName"], "办公电脑");
        assert_eq!(row["pendingEmail"], "team@example.com");
        assert_eq!(row["archiveScope"], "readOnly");
        assert_eq!(row["numberLocked"], true);
        assert_eq!(row["deleteLocked"], true);
        assert!(row["subscriptionUntil"].is_null());
    }

    #[test]
    fn queued_transfer_follows_unrelated_revisions_only() {
        let mut s = test_local();
        s.idle_manager = true;
        s.device_roles_v2 = true;
        let a = subscription_account();
        let id = a.info.id;
        let row = s.portable(&a, None);
        let group = s.group(&row);
        s.claims = json!({(group.clone()):{"steward":s.device,"pending":[]}});
        s.base.insert(id, row.clone());
        let mut action = Resolve {
            account: id,
            source: id,
            candidate: None,
            manager: IDLE_MANAGER.into(),
            version: s.version,
            expected: s.transfer_stamp(&row),
        };
        assert!(action.expected.is_some());
        s.version += 1;
        let version = s.version + 1;
        let mut remote = s.base.clone();
        action.validate_revision(&s, &remote, version).unwrap();
        remote.get_mut(&id).unwrap().info.number.push('X');
        assert!(action.validate_revision(&s, &remote, version).is_err());
        remote = s.base.clone();
        remote.get_mut(&id).unwrap().info.email = "changed@example.com".into();
        assert!(action.validate_revision(&s, &remote, version).is_err());
        remote = s.base.clone();
        remote.insert(Uuid::new_v4(), row.clone());
        assert!(action.validate_revision(&s, &remote, version).is_err());
        remote = s.base.clone();
        action.candidate = Some(Uuid::new_v4());
        assert!(action.validate_revision(&s, &remote, version).is_err());
        action.candidate = None;
        s.held.insert(id);
        assert!(action.validate_revision(&s, &remote, version).is_err());
        s.held.clear();
        s.primary = false;
        assert!(action.validate_revision(&s, &remote, version).is_err());
        s.primary = true;
        s.claims[&group]["steward"] = json!(Uuid::new_v4());
        assert!(action.validate_revision(&s, &remote, version).is_err());
        action.expected = None;
        assert!(action.validate_revision(&s, &remote, version).is_err());
        assert!(action.validate_revision(&s, &remote, s.version).is_err());
    }

    #[test]
    fn resolve_accepts_idle_for_primary_or_steward_and_rejects_others() {
        let mut s = test_local();
        s.version = 1;
        let device = s.device;
        let (accounts, _) = crate::import::plan(
            "resolve-idle@example.com----example----",
            &[],
            &crate::import::BatchOptions::default(),
        )
        .unwrap();
        let id = accounts[0].info.id;
        let row = Portable::local(&accounts[0], device, None);
        let group = s.group(&row);
        s.claims = json!({(group.clone()):{"steward":device.to_string(),"pending":[]}});
        s.base.insert(id, row.clone());
        let mut remote = Rows::new();
        remote.insert(id, row.clone());
        let action = Resolve {
            expected: None,
            candidate: None,
            account: id,
            source: id,
            manager: IDLE_MANAGER.to_string(),
            version: 1,
        };
        let mut merged = remote.clone();
        assert!(action.transfer_only(&remote));
        assert!(!action.confirmed(&s));
        let mut duplicate = remote.clone();
        duplicate.insert(Uuid::new_v4(), row.clone());
        assert!(!action.transfer_only(&duplicate));
        let value = resolve_rows(&s, &remote, &mut merged, &action, None).unwrap();
        assert_eq!(value["manager"], IDLE_MANAGER);
        assert!(merged.contains_key(&id));
        let other = Uuid::new_v4();
        s.device = other;
        s.primary = false;
        let mut merged = remote.clone();
        assert!(resolve_rows(&s, &remote, &mut merged, &action, None).is_err());
        s.primary = true;
        s.primary_account_control = true;
        let mut merged = remote.clone();
        assert!(resolve_rows(&s, &remote, &mut merged, &action, None).is_ok());
    }
    #[test]
    fn delayed_email_update_after_freeze_never_allocates_a_personal_number() {
        let mut s = test_local();
        let mut account =
            crate::import::plan("old@example.com----mock----", &[], &Default::default())
                .unwrap()
                .0
                .remove(0);
        account.info.number = "GPT-011".into();
        let id = account.info.id;
        s.base.insert(id, Portable::local(&account, s.device, None));
        let mut remote = s.base.clone();
        let changed = remote.get_mut(&id).unwrap();
        changed.info.email = "new@example.com".into();
        changed.info.availability = crate::Availability::Available;
        changed.info.updated_at += 1;
        let mut mine = remote.clone();
        let frozen = mine.get_mut(&id).unwrap();
        frozen.info.availability = crate::Availability::Frozen;
        frozen.info.updated_at += 37;
        let merged = merge(&s, &mine, &remote, &HashSet::new()).unwrap();
        assert_eq!(merged.shared.len(), 1);
        assert_eq!(merged.shared[&id].info.number, "GPT-011");
        assert!(merged.shared[&id].info.availability.blocked());
        s.update_alternatives(&merged.shared, merged.conflicts);
        assert_eq!(s.alternatives.len(), 1);
        assert!(s.alternatives[&id].same(&remote[&id]));
        assert!(s.owned.as_ref().unwrap().is_empty());
    }

    #[test]
    fn archive_sync_updates_existing_vault_without_touching_same_email_personal_copy() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let mut s = test_local();
        let mut a = subscription_account();
        let id = a.info.id;
        let mut personal = a.clone();
        personal.info.id = Uuid::new_v4();
        personal.info.number = "GPT-999".into();
        personal.set_archived(true, Some("private".into())).unwrap();
        s.base.insert(id, s.portable(&a, None));
        let mut vault = Vault::new("archive-test").unwrap();
        vault
            .commit(
                &state.path,
                crate::model::Book {
                    accounts: vec![a.clone(), personal],
                    ..Default::default()
                },
            )
            .unwrap();
        store(&vault, &state.path, &s).unwrap();
        for archived in [true, false] {
            change_archive(&mut a, Some(s.book), archived, Some("shared".into())).unwrap();
            let remote = Rows::from([(id, s.portable(&a, s.base.get(&id)))]);
            let local = rows(&s, &vault.book.accounts, &BTreeMap::new());
            let result = merge(&s, &local, &remote, &HashSet::new()).unwrap();
            let version = s.version + 1;
            apply(
                &mut vault,
                &state,
                &mut s,
                SyncResult {
                    merged: result.shared,
                    local,
                    hidden: HashSet::new(),
                    version,
                    conflicts: result.conflicts,
                },
            )
            .unwrap();
            vault = Vault::from_file(&state.path, "archive-test").unwrap();
            let saved = &vault.book.accounts;
            assert_eq!(saved[0].archived_at, a.archived_at);
            assert_eq!(saved[0].archive_reason, a.archive_reason);
            assert_eq!(saved[1].archive_reason.as_deref(), Some("private"));
            assert!(saved[1].info.team_archive.is_none());
        }
    }

    #[test]
    fn archive_roundtrip_preserves_profile_and_restore_beats_offline_archive() {
        let mut s = test_local();
        let (mut accounts, _) = crate::import::plan(
            "sample@example.com----example----",
            &[],
            &Default::default(),
        )
        .unwrap();
        let a = &mut accounts[0];
        let id = a.info.id;
        s.base.insert(id, s.portable(a, None));
        let target = archive_target(Some(&s), id, true).unwrap();
        change_archive(a, target, true, Some(" 复核 ".into())).unwrap();
        let local = Rows::from([(id, s.portable(a, s.base.get(&id)))]);
        let mut peer = s.base.clone();
        peer.get_mut(&id).unwrap().info.notes = "independent".into();
        let result = merge(&s, &local, &peer, &HashSet::new()).unwrap();
        assert!(result.conflicts.is_empty());
        let archived: Rows =
            serde_json::from_slice(&serde_json::to_vec(&result.shared).unwrap()).unwrap();
        let mut receiver = archived[&id].materialize();
        assert_eq!(receiver.archived_at, a.archived_at);
        assert_eq!(receiver.archive_reason.as_deref(), Some("复核"));
        assert_eq!(receiver.info.notes, "independent");
        s.base = archived.clone();
        change_archive(&mut receiver, target, false, None).unwrap();
        let restored = Rows::from([(id, s.portable(&receiver, s.base.get(&id)))]);
        for (mine, other) in [
            (&archived, &restored),
            (&restored, &archived),
            (&restored, &peer),
        ] {
            let result = merge(&s, mine, other, &HashSet::new()).unwrap().shared;
            let r = result[&id].materialize();
            assert!(r.archived_at.is_none() && r.archive_reason.is_none());
            assert_eq!(r.info.team_archive.unwrap().revision, 2);
        }
    }

    #[test]
    fn archive_legacy_reasons_stay_private_and_permissions_are_checked() {
        let mut s = test_local();
        let (mut accounts, _) = crate::import::plan(
            "sample@example.com----example----",
            &[],
            &Default::default(),
        )
        .unwrap();
        let a = &mut accounts[0];
        let id = a.info.id;
        assert!(archive_target(Some(&s), id, true).is_err());
        change_archive(a, None, true, Some("private".into())).unwrap();
        let personal = a.clone();
        s.base.insert(id, s.portable(a, None));
        assert!(archive_target(Some(&s), id, false).is_err());
        let legacy = s.portable(a, s.base.get(&id));
        assert!(!serde_json::to_string(&legacy).unwrap().contains("private"));
        assert!(legacy.materialize().archived_at.is_none());
        let mut restored = a.clone();
        assert!(change_archive(&mut restored, Some(s.book), false, None).unwrap());
        assert!(restored.archived_at.is_none() && restored.archive_reason.is_none());
        assert!(s.portable(&restored, None).info.team_archive.is_none());
        s.held.insert(id);
        assert!(archive_target(Some(&s), id, true).is_err());
        s.held.clear();
        change_archive(a, Some(s.book), true, Some("public".into())).unwrap();
        assert_eq!(a.archived_at, personal.archived_at);
        let shared = s.portable(a, s.base.get(&id));
        assert_eq!(
            shared.materialize().archive_reason.as_deref(),
            Some("public")
        );
        let mut foreign = test_local();
        foreign.base.insert(id, legacy);
        assert!(foreign.portable(a, None).info.team_archive.is_none());
        assert!(merge(
            &foreign,
            &Rows::new(),
            &Rows::from([(id, shared)]),
            &HashSet::new()
        )
        .is_err());
        restore_profile(a, &personal);
        assert_eq!(a.archive_reason.as_deref(), Some("private"));
        assert!(a.info.team_archive.is_none());
    }

    #[test]
    fn independent_edits_merge_without_splitting_login_identity() {
        let mut s = test_local();
        let (accounts, _) = crate::import::plan(
            "sample@example.com----example----",
            &[],
            &Default::default(),
        )
        .unwrap();
        let id = accounts[0].info.id;
        let base = Portable::local(&accounts[0], s.device, None);
        s.base.insert(id, base.clone());
        let legacy = serde_json::to_value(&s).unwrap();
        assert!(legacy.get("alternatives").is_none());
        assert!(serde_json::from_value::<Local>(legacy)
            .unwrap()
            .alternatives
            .is_empty());
        let mut mine = base.clone();
        mine.info.tags.push("同步冲突".into());
        mine.info.updated_at += 1;
        let mut peer = base.clone();
        peer.info.notes = "note".into();
        peer.info.updated_at += 2;
        let result = merge(
            &s,
            &Rows::from([(id, mine.clone())]),
            &Rows::from([(id, peer.clone())]),
            &HashSet::new(),
        )
        .unwrap();
        assert!(result.conflicts.is_empty());
        let row = &result.shared[&id];
        assert_eq!(row.info.tags, mine.info.tags);
        assert_eq!(row.info.notes, peer.info.notes);
        assert_eq!(row.info.updated_at, peer.info.updated_at);
        peer.info.email = "another@example.com".into();
        assert!(reconcile(&base, &mine, &peer).is_none());
        peer.info.email.clone_from(&base.info.email);
        peer.password = Zeroizing::new("fixture-peer-secret".into());
        mine.totp = Zeroizing::new("fixture-totp".into());
        assert!(reconcile(&base, &mine, &peer).is_none());
        s.update_alternatives(&s.base.clone(), Rows::from([(id, peer)]));
        assert!(!s.view().to_string().contains("fixture-peer-secret"));
        s.primary = false;
        s.distribution = true;
        s.devices = serde_json::from_value(
            json!([{"id":s.device,"name":"QA","primary":false,"seen":1,"end":1234567890}]),
        )
        .unwrap();
        assert!(s.external());
        assert!(s.view()["accounts"][id.to_string()]["alternative"].is_null());
        s.update_alternatives(&s.base.clone(), Rows::new());
        assert!(s.alternatives.is_empty());
    }

    #[test]
    fn local_state_is_excluded_and_edits_do_not_clobber() {
        let mut s = test_local();
        let (mut accounts, _) = crate::import::plan(
            "sample@example.com----example----",
            &[],
            &crate::import::BatchOptions::default(),
        )
        .unwrap();
        accounts[0].desktop_windows.push((123, 456));
        let id = accounts[0].info.id;
        assert!(rows(&s, &accounts, &BTreeMap::new()).is_empty());
        s.base = rows(&s, &accounts, &BTreeMap::from([(id, String::new())]));
        s.owned = None;
        let mut remote_copy = accounts[0].clone();
        remote_copy.info.id = Uuid::new_v4();
        remote_copy.info.number = "GPT-812".into();
        let mut remote_portable = Portable::local(&remote_copy, Uuid::new_v4(), None);
        remote_portable.info.email = accounts[0].info.email.clone();
        s.base.insert(remote_copy.info.id, remote_portable);
        let mut offline = remote_copy.clone();
        offline.info.id = Uuid::new_v4();
        offline.info.number = "GPT-920".into();
        let mut test = crate::model::Book {
            accounts: vec![remote_copy.clone(), accounts[0].clone(), offline],
            ..Default::default()
        };
        remember_local(&mut s, &test.accounts);
        test.accounts[1].info.number = "GPT-888".into();
        let personal = personal_book(&s, &test);
        assert_eq!(personal.accounts.len(), 2);
        assert_eq!(personal.accounts[0].info.number, accounts[0].info.number);
        assert_eq!(personal.accounts[0].info.id, id);
        assert_eq!(personal.accounts[1].info.number, "GPT-920");
        s.base.remove(&remote_copy.info.id);
        // A v11 duplicate from this device must remain recoverable by its original ID.
        let mut old = s.clone();
        old.base.insert(
            remote_copy.info.id,
            Portable::local(&remote_copy, Uuid::new_v4(), None),
        );
        let mut merged = old.base.clone();
        merged.remove(&id);
        let tag = old.group(&old.base[&id]);
        old.claims = json!({(tag):{"merged":[id],"history":[{"kind":"merge"}]}});
        let mut orig = old.base.clone();
        let hidden = fold_local(&mut old, &test.accounts, &mut merged, &mut orig, None).unwrap();
        assert!(hidden.contains(&remote_copy.info.id));
        assert_eq!(merged.len(), 1);
        assert!(merged.contains_key(&id));
        assert!(old
            .on_wire(&merged)
            .unwrap()
            .contains_key(&remote_copy.info.id));
        let mut after = test.clone();
        after.accounts.remove(0);
        after.accounts[0].info.notes = "shared change".into();
        after.accounts[0].password = Zeroizing::new("changed".into());
        let restored = personal_book(&old, &after);
        assert_eq!(restored.accounts[0].info.id, id);
        assert_eq!(restored.accounts[0].info.number, accounts[0].info.number);
        assert_eq!(restored.accounts[0].info.notes, accounts[0].info.notes);
        assert_eq!(restored.accounts[0].password, accounts[0].password);
        assert_eq!(
            restored.accounts[0].desktop_windows,
            accounts[0].desktop_windows
        );
        let value = serde_json::to_value(&s.base[&id]).unwrap();
        for k in [
            "desktop",
            "desktopWindows",
            "link",
            "owner",
            "usage",
            "profile",
        ] {
            assert!(value.get(k).is_none());
        }
        assert!(s.base[&id].materialize().desktop_windows.is_empty());
        let mut local = s.base.clone();
        local.get_mut(&id).unwrap().info.notes = "local".into();
        let mut remote = s.base.clone();
        remote.get_mut(&id).unwrap().info.notes = "other".into();
        let Merge { shared, conflicts } = merge(&s, &local, &remote, &HashSet::new()).unwrap();
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[&id].info.notes, "local");
        assert_eq!(conflicts[&id].info.notes, "other");
        s.update_alternatives(&shared, conflicts);
        assert_eq!(
            s.view()["accounts"][id.to_string()]["alternative"]["notes"],
            "other"
        );
        let serialized = serde_json::to_vec(&s).unwrap();
        let mut restored: Local = serde_json::from_slice(&serialized).unwrap();
        assert!(restored.alternatives[&id].same_core(&remote[&id]));
        restored.update_alternatives(&Rows::new(), Rows::new());
        assert!(restored.alternatives.is_empty());
        assert!(merge(&s, &Rows::new(), &s.base, &HashSet::new())
            .unwrap()
            .shared
            .is_empty());
        assert_eq!(
            merge(&s, &Rows::new(), &remote, &HashSet::new())
                .unwrap()
                .shared
                .len(),
            1
        );
    }
}
