//! A personal book is enrolled explicitly. Neither this file nor its pairing
//! keys are part of a portable backup. Device passes share encrypted aggregates only.
use crate::{
    model::{now, Account, AccountInfo},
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
type Result<T> = std::result::Result<T, String>;
type Secret = Zeroizing<String>;
type Key = Zeroizing<[u8; 32]>;
type Rows = BTreeMap<Uuid, Portable>;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Reading {
    device: Uuid,
    at: u64,
    quota: Quota,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Portable {
    info: AccountInfo,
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
        let mut reading = old
            .filter(|r| r.info.email.eq_ignore_ascii_case(&info.email))
            .and_then(|r| r.reading.clone());
        if a.is_manually_unavailable() {
            reading = None;
        } else if let Some(obs) = a.observation().filter(|o| {
            matches!(o.state, crate::model::ConnectionState::Connected)
                && !o.identity_unverified
                && o.user_id.is_some()
                && o.email
                    .as_ref()
                    .is_some_and(|e| e.eq_ignore_ascii_case(&info.email))
        }) {
            if let (Some(at), Some(quota)) = (obs.online_verified_at, obs.quota.as_ref()) {
                if reading.as_ref().is_none_or(|r| at > r.at) {
                    reading = Some(Reading {
                        device,
                        at,
                        quota: quota.clone(),
                    });
                }
            }
        }
        Self {
            info,
            password: a.password.clone(),
            totp: a.totp.clone(),
            origin: old.map_or(device, |r| r.origin),
            reading,
            activity: old.map(|r| r.activity.clone()).unwrap_or_default(),
        }
    }
    fn materialize(&self) -> Account {
        let mut info = self.info.clone();
        let fingerprint = info.team_fingerprint.take();
        Account {
            info,
            password: self.password.clone(),
            totp: self.totp.clone(),
            link: None,
            owner: None,
            desktop: None,
            desktop_windows: vec![],
            fingerprint,
            fingerprint_history: Vec::new(),
        }
    }
    fn same(&self, other: &Self) -> bool {
        self.password == other.password
            && self.totp == other.totp
            && serde_json::to_value(&self.info).ok() == serde_json::to_value(&other.info).ok()
    }
    fn same_core(&self, other: &Self) -> bool {
        let mut mine = self.info.clone();
        let mut theirs = other.info.clone();
        mine.team_fingerprint = None;
        theirs.team_fingerprint = None;
        self.password == other.password
            && self.totp == other.totp
            && serde_json::to_value(&mine).ok() == serde_json::to_value(&theirs).ok()
    }
}
#[derive(Serialize, Deserialize, Clone)]
struct Machine {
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
    #[serde(default)]
    receipt: Option<Uuid>,
    id: Uuid,
    version: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct Local {
    // Only local IDs enter the vault and its usage ledger. Translate at the wire boundary.
    #[serde(default)]
    wire: BTreeMap<Uuid, Uuid>,
    #[serde(default)]
    saved: BTreeMap<Uuid, Account>,
    #[serde(default)]
    intents: BTreeMap<String, Intent>,
    #[serde(default)]
    protocol: u8,
    #[serde(default)]
    primary_account_control: bool,
    #[serde(default, rename = "devicePass")]
    device_pass: bool,
    #[serde(default, rename = "retainManager")]
    retain_manager: bool,
    #[serde(default, rename = "deviceAccess")]
    device_access: bool,
    #[serde(default, rename = "deviceColor")]
    device_color: bool,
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
    base: Rows,
    // A restored personal record can have the same UUID as an existing
    // remote row. Keep both independent until explicit enrollment.
    #[serde(default)]
    private_collisions: HashSet<Uuid>,
    #[serde(default)]
    owned: Option<BTreeMap<Uuid, String>>,
    #[serde(default)]
    receiving: HashSet<Uuid>,
    #[serde(default)]
    leaving: bool,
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
const EXPIRED: &str = "临时设备合同已到期，配对已清除，本地账号已保留。";
const OFFLINE: &str = "无法连接设备同步服务，本机账号簿仍可使用。";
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
impl Local {
    fn shared(&self, id: &Uuid) -> bool {
        self.base.contains_key(id) && !self.private_collisions.contains(id)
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
    // The primary can administer the team index without changing the steward.
    // Email rebinding and local credential deletion still require the steward.
    fn index_allowed(&self, r: &Portable, unique: bool) -> bool {
        unique
            && self.end().is_none()
            && ((self.primary && self.primary_account_control)
                || self.manager(r) == self.device.to_string())
            && self.claims[&self.group(r)]["pending"]
                .as_array()
                .is_none_or(Vec::is_empty)
    }
    fn can_manage(&self, id: Uuid) -> bool {
        self.shared(&id)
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
    fn performance(&self, d: &Machine) -> Option<crate::usage::BadgeUsage> {
        let data = open(
            &self.key,
            &format!("pass/1/{}/{}", self.book, d.id),
            d.performance.as_deref()?,
        )
        .ok()?;
        serde_json::from_slice(&data).ok()
    }
    fn view(&self) -> Value {
        if self.parked.is_some() {
            let devices:Vec<_>=self.devices.iter().filter(|d|d.id==self.device).map(|d|json!({"id":d.id,"name":d.name,"badge":d.badge,"seen":d.seen,"joined":d.joined,"end":d.end,"primary":false,"suspended":true,"color":d.color})).collect();
            return json!({"protocol":self.protocol,"deviceAccess":true,"deviceColor":self.device_color,"enabled":true,"suspended":true,"end":self.end(),"server":self.server,"device":self.device,"primary":false,"devices":devices,"version":self.version,"last":self.last,"idleManager":self.idle_manager,"accounts":{}});
        }
        let devices: Vec<_> = self
            .devices
            .iter()
            .map(|d| {
                let mut view = json!(d);
                view["performance"] = json!(self.performance(d));
                view
            })
            .collect();
        let mut counts = BTreeMap::<String, usize>::new();
        for r in self.base.values() {
            *counts
                .entry(r.info.email.trim().to_lowercase())
                .or_default() += 1;
        }
        let accounts: BTreeMap<_, _> = self
            .base
            .iter()
            .filter(|(id,_)| self.shared(id))
            .map(|(id, r)| (id, json!({"origin":r.origin,"manager":self.manager(r),"canManage":self.index_allowed(r, counts[&r.info.email.trim().to_lowercase()]==1),
                "candidate":self.intents.get(&self.group(r)).map(|i|i.id),
                "activity":r.activity,"reading":r.reading,"claim":self.claims.get(self.tag("email/",&r.info.email)),
                "personalNumber":self.owned.as_ref().and_then(|owned|owned.get(id))})))
            .collect();
        json!({"protocol":self.protocol,"primaryAccountControl":self.primary_account_control,"enabled":true,"end":self.end(),"server":self.server,"device":self.device,"primary":self.primary,"devices":devices,"retainManager":self.retain_manager,"idleManager":self.idle_manager,"devicePass":self.device_pass,"deviceAccess":self.device_access,"deviceColor":self.device_color,
        "version":self.version,"expires":self.expires,"last":self.last,"accounts":accounts})
    }
    fn update(&mut self, res: &Response) -> Result<()> {
        if res.book != self.book
            || res.device != self.device
            || (self.primary && !res.primary)
            || res.version < self.version
            || !res
                .devices
                .iter()
                .any(|d| d.id == self.device && d.primary == res.primary)
        {
            return Err(BAD.into());
        }
        self.primary = res.primary;
        self.device_access = res.device_access;
        self.device_color = res.device_color;
        self.protocol = res.protocol;
        self.device_pass = res.device_pass;
        self.retain_manager = res.retain_manager;
        self.idle_manager = res.idle_manager;
        self.primary_account_control = self.primary && res.primary_account_control;
        self.claims = res.claims.clone();
        self.intents.retain(|g, intent| {
            intent.completed(&self.claims[g], self.device)
                || self.claims[g]["pending"]
                    .as_array()
                    .is_some_and(|list| list.contains(&json!(self.device)))
        });
        self.devices = res.devices.clone();
        self.expires = res.expires;
        Ok(())
    }
}
fn load(vault: &Vault, path: &Path) -> Result<Option<Local>> {
    let (key, file) = vault.device_store(path)?;
    if !file.try_exists().map_err(|_| BAD)? {
        return Ok(None);
    }
    let mut state: Local = key.read(&file).ok_or(BAD)?;
    if let Some((hash, next)) = state.journal.take() {
        if hash == digest(&vault.book.accounts)? {
            state = *next;
        }
    }
    Ok(Some(state))
}
fn store(vault: &Vault, path: &Path, local: &Local) -> Result<()> {
    let (key, file) = vault.device_store(path)?;
    key.write(&file, local)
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
        out["deviceName"] = label(&entry["manager"]);
    }
    if !entry.is_null() && entry["manager"] != devices["device"] {
        out["deleteLocked"] = json!(true);
    }
    if !entry.is_null() && entry["canManage"] != true {
        out["numberLocked"] = json!(true);
    }
    let r = &entry["reading"];
    if !r.is_null() && r["device"] != devices["device"] {
        out["deviceReading"] = r.clone();
        out["deviceReading"]["name"] = label(&r["device"]);
    }
}
pub fn configured(v: &Vault, p: &Path) -> bool {
    v.device_store(p).is_ok_and(|(_, f)| f.exists())
}
pub fn summary(v: &Vault, p: &Path) -> Value {
    match load(v, p) {
        Ok(Some(s)) => {
            let mut view = s.view();
            if s.parked.is_some() {
                return view;
            }
            for (id, r) in &s.base {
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
struct Response {
    #[serde(default)]
    protocol: u8,
    #[serde(default, rename = "primaryAccountControl")]
    primary_account_control: bool,
    #[serde(default, rename = "devicePass")]
    device_pass: bool,
    #[serde(default, rename = "retainManager")]
    retain_manager: bool,
    #[serde(default, rename = "deviceAccess")]
    device_access: bool,
    #[serde(default, rename = "deviceColor")]
    device_color: bool,
    #[serde(default, rename = "idleManager")]
    idle_manager: bool,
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
async fn request(server: &str, token: &str, body: Value) -> Result<Response> {
    let mut res = crate::team::http_client()?
        .post(format!("{server}/v1/device-books"))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(serde_json::to_vec(&body).map_err(|_| BAD)?)
        .send()
        .await
        .map_err(|_| OFFLINE)?;
    match res.status().as_u16() {
        200 => {}
        410 => return Err(EXPIRED.into()),
        423 if res.content_length().is_some_and(|n| n <= 4096) => {
            let body = res.bytes().await.map_err(|_| OFFLINE)?;
            if serde_json::from_slice::<Value>(&body)
                .is_ok_and(|b| b["error"]["code"] == "suspended")
            {
                return Err(SUSPENDED.into());
            }
            return Err(OFFLINE.into());
        }
        401 => {
            // A reverse proxy sign-in page is not evidence of revocation.
            if res.content_length().is_some_and(|n| n <= 4096) {
                let body = res.bytes().await.map_err(|_| OFFLINE)?;
                if serde_json::from_slice::<Value>(&body)
                    .is_ok_and(|b| b["error"]["code"] == "unauthorized")
                {
                    return Err(REMOVED.into());
                }
            }
            return Err("服务端身份校验失败，未更改本机数据。".into());
        }
        403 => return Err("请检查开通码、配对码有效期或主设备权限。".into()),
        409 => return Err("版本已变化、名称重复或开通码已使用，请检查后重试。".into()),
        413 => return Err("账号簿超过同步容量。".into()),
        429 => return Err("同步操作太频繁，请稍后重试。".into()),
        _ => return Err("服务未开通设备同步或请求无效，请检查地址和输入。".into()),
    }
    let mut bytes = vec![];
    while let Some(part) = res.chunk().await.map_err(|_| BAD)? {
        if bytes.len() + part.len() > 5 * 1024 * 1024 {
            return Err(BAD.into());
        }
        bytes.extend_from_slice(&part);
    }
    serde_json::from_slice(&bytes).map_err(|_| BAD.into())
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
        .map(|a| {
            (
                a.info.id,
                Portable::local(a, s.device, s.base.get(&a.info.id)),
            )
        })
        .collect()
}
fn digest<T: Serialize>(rows: &T) -> Result<[u8; 32]> {
    let data = Zeroizing::new(serde_json::to_vec(rows).map_err(|_| BAD)?);
    Ok(Sha256::digest(&*data).into())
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
fn merge(s: &Local, local: &Rows, remote: &Rows, protected: &HashSet<Uuid>) -> Result<Rows> {
    let mut out = remote.clone();
    for (id, r) in remote {
        if r.info.id != *id
            || r.info.tracked_quota.is_some()
            || !crate::model::validate_email(&r.info.email)
            || r.info.number.trim().is_empty()
            || r.info.number.chars().count() > 32
        {
            return Err(BAD.into());
        }
        // Propagate a deliberate local deletion only against an unchanged row.
        if !local.contains_key(id) && s.shared(id) && s.base.get(id).is_some_and(|b| b.same(r)) {
            out.remove(id);
        }
    }
    for (id, mine) in local {
        let old = s.base.get(id);
        let edited = old.is_none_or(|b| !b.same_core(mine));
        let Some(other) = remote.get(id) else {
            if old.is_none() {
                out.insert(*id, mine.clone());
            }
            continue;
        };
        let changed = old.is_none_or(|b| !b.same_core(other));
        if edited && changed && !mine.same_core(other) {
            // Preserve concurrent edits in an independent, unlinked record.
            let mut copy = other.clone();
            copy.info.id = Uuid::new_v4();
            copy.info.tags.push("同步冲突".into());
            out.insert(copy.info.id, copy);
        }
        let mut row = if edited { mine.clone() } else { other.clone() };
        row.info.team_fingerprint =
            latest_fingerprint(&mine.info.team_fingerprint, &other.info.team_fingerprint);
        if protected.contains(id) && !row.info.email.eq_ignore_ascii_case(&mine.info.email) {
            return Err(format!(
                "{} 在本机有关联记录，请先核对两端的登录邮箱。",
                mine.info.number
            ));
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
        row.origin = other.origin;
        row.activity = other.activity.clone();
        row.reading = [mine, other]
            .iter()
            .filter(|r| r.info.email.eq_ignore_ascii_case(&row.info.email))
            .filter_map(|r| r.reading.clone())
            .max_by_key(|r| r.at);
        out.insert(*id, row);
    }
    for (id, (email, reading)) in &s.pending {
        if !s.shared(id) {
            continue;
        }
        if let Some(r) = out.get_mut(id).filter(|r| {
            r.info.email.eq_ignore_ascii_case(email)
                && r.reading.as_ref().is_none_or(|old| old.at <= reading.at)
        }) {
            r.reading = Some(reading.clone());
        }
    }
    for r in out.values_mut().filter(|r| r.info.availability.blocked()) {
        r.reading = None;
    }
    number(&mut out, remote);
    Ok(out)
}

fn latest_fingerprint(
    mine: &Option<crate::fingerprint::FingerprintRecord>,
    other: &Option<crate::fingerprint::FingerprintRecord>,
) -> Option<crate::fingerprint::FingerprintRecord> {
    match (mine, other) {
        (Some(a), Some(b)) => Some(if a.detected_at >= b.detected_at {
            a.clone()
        } else {
            b.clone()
        }),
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
    a.info.tracked_quota = tracking;
    a.password = original.password.clone();
    a.totp = original.totp.clone();
    a.fingerprint = original.fingerprint.clone();
    a.fingerprint_history = original.fingerprint_history.clone();
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolve {
    account: Uuid,
    source: Uuid,
    manager: String,
    version: i64,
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
        || action.version != s.version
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
    if applying
        && (!pending("pending")
            || (action.manager != s.device.to_string() && !retaining))
    {
        return Err(CHANGED.into());
    }
    if s.end().is_some() && (!applying || !pending("approved") || ids.len() != 1) {
        return Err("请等待审批或由管理设备先处理旧版重复记录。".into());
    }
    if !applying
        && ids.len() == 1
        && (!s.primary && s.manager(current) != s.device.to_string()
            || action.source != keep)
    {
        return Err("仅管理设备或主设备可移交。".into());
    }
    let mut selected = if let Some(a) = candidate.filter(|a| a.info.id == action.source) {
        Portable::local(a, s.device, None)
    } else if ids.contains(&action.source) {
        remote[&action.source].clone()
    } else {
        return Err(CHANGED.into());
    };
    if !same_email(current, &selected) {
        return Err(CHANGED.into());
    }
    selected.info.id = keep;
    selected.info.number = current.info.number.clone();
    selected.origin = current.origin;
    for id in ids {
        let r = merged.remove(&id).ok_or(CHANGED)?;
        if r.reading.as_ref().map(|r| r.at) > selected.reading.as_ref().map(|r| r.at) {
            selected.reading = r.reading;
        }
        for (dev, t) in r.activity {
            let v = selected.activity.entry(dev).or_default();
            *v = (*v).max(t);
        }
    }
    merged.insert(keep, selected);
    let receipt = s.intents.get(&group).and_then(|i| i.receipt);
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
                .or_insert_with(|| Portable::local(active, s.device, None));
        }
        if local.is_some() {
            s.intents.remove(&group);
        }
    }
    s.wire.retain(|id, _| merged.contains_key(id));
    Ok(hidden)
}
fn protected(a: &Account) -> bool {
    a.owner.is_some() || a.link.is_some() || a.desktop.is_some() || !a.desktop_windows.is_empty()
}
struct SyncResult {
    merged: Rows,
    local: Rows,
    hidden: HashSet<Uuid>,
    version: i64,
    conflicts: Vec<Account>,
}

fn apply(v: &mut Vault, state: &AppState, s: &mut Local, result: SyncResult) -> Result<()> {
    let SyncResult {
        merged,
        local,
        hidden,
        version,
        conflicts,
    } = result;
    let mut book = v.book.clone();
    let mut changed = false;
    let mut cancel = vec![];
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
            let mut info = r.info.clone();
            info.team_fingerprint = None;
            a.info = info;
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
    // A previous receive may have committed the vault before its final sync
    // state. Replaying it must not append the same ID twice.
    let present: HashSet<_> = book.accounts.iter().map(|a| a.info.id).collect();
    for (id, r) in &merged {
        if !present.contains(id) && !s.private_collisions.contains(id) {
            book.accounts.push(r.materialize());
            changed = true;
        }
    }
    for mut a in conflicts {
        let mut n = 1;
        while book
            .accounts
            .iter()
            .any(|r| r.info.number.eq_ignore_ascii_case(&a.info.number))
            || s.owned
                .as_ref()
                .is_some_and(|ids| ids.values().any(|v| v.eq_ignore_ascii_case(&a.info.number)))
        {
            a.info.number = format!("GPT-{n:03}");
            n += 1;
        }
        s.owned
            .as_mut()
            .ok_or(BAD)?
            .insert(a.info.id, a.info.number.clone());
        book.accounts.push(a);
        changed = true;
    }
    // Restore absorbed originals when the last shared row is withdrawn.
    let restore: Vec<_> = s
        .saved
        .iter()
        .filter(|(id, a)| {
            !merged.contains_key(id)
                && !merged
                    .values()
                    .any(|r| r.info.email.eq_ignore_ascii_case(&a.info.email))
        })
        .map(|(id, _)| *id)
        .collect();
    for id in restore {
        if let Some(a) = s.saved.remove(&id) {
            if !present.contains(&id) {
                book.accounts.push(a);
                changed = true;
            }
        }
    }
    s.base = merged;
    s.version = version;
    s.receiving.clear();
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
    store(v, &state.path, s)
}
pub fn guard_email(v: &Vault, path: &Path, a: &Account) -> Result<()> {
    let Some(s) = load(v, path)? else {
        return Ok(());
    };
    if !s.shared(&a.info.id) {
        return Ok(());
    }
    let previous = &s.base[&a.info.id];
    let manager = s.manager(previous);
    let idle_primary = s.primary && s.primary_account_control && manager == IDLE_MANAGER;
    if !previous.info.email.eq_ignore_ascii_case(&a.info.email)
        && (!s.can_manage(a.info.id)
            || (manager != s.device.to_string() && !idle_primary)
            || s.base
                .values()
                .any(|r| r.info.email.eq_ignore_ascii_case(&a.info.email)))
    {
        return Err("改绑前请确认管理权，并先处理团队中的同名账号。".into());
    }
    Ok(())
}
pub fn guard_number(v: &Vault, path: &Path, id: Uuid, number: Option<&str>) -> Result<()> {
    let state = load(v, path)?;
    if let Some(s) = &state {
        if number.is_none()
            && s.shared(&id)
            && s.manager(&s.base[&id]) != s.device.to_string()
        {
            return Err("请在设备工作台从团队移除账号，保留各设备的本地记录。".into());
        }
        if s.shared(&id)
            && !s.can_manage(id)
            && s.base
                .get(&id)
                .is_some_and(|a| Some(a.info.number.as_str()) != number)
        {
            return Err("认领完成后，仅主设备或有权限的当前管理设备可改号或从团队移除。".into());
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
        if reason == SUSPENDED {
            // Use the committed membership, even if a push raced a suspension.
            let mut current = unlocked(state, g, |v| load(v, &state.path))?.ok_or(BAD)?;
            park(state, g, &mut current, true)?;
        }
        if !s.primary
            && (reason == REMOVED
                || reason == EXPIRED
                || (reason == OFFLINE && s.end().is_some_and(|end| end <= now())))
        {
            disconnect(state, g, s)?;
            return Err(if reason == REMOVED { REMOVED } else { EXPIRED }.into());
        }
    }
    result
}
async fn sync(state: &AppState, g: u64, s: &mut Local) -> Result<()> {
    sync_selection(state, g, s, &BTreeMap::new(), None).await
}
enum IndexEdit {
    Withdraw(Uuid),
    Renumber(Uuid, String),
}
async fn sync_selection(
    state: &AppState,
    g: u64,
    s: &mut Local,
    selected: &BTreeMap<Uuid, String>,
    edit: Option<IndexEdit>,
) -> Result<()> {
    if s.leaving {
        disconnect(state, g, s)?;
        return Err(LEFT.into());
    }
    let result = sync_inner(state, g, s, selected, edit, None).await;
    expire_on_error(state, g, s, result)
}
async fn sync_inner(
    state: &AppState,
    g: u64,
    s: &mut Local,
    selected: &BTreeMap<Uuid, String>,
    edit: Option<IndexEdit>,
    resolve: Option<&Resolve>,
) -> Result<()> {
    let mut pull = json!({"op":"sync","version":s.version});
    if s.device_pass && s.parked.is_none() {
        let ledger = state
            .usage_cache
            .lock()
            .ok()
            .and_then(|c| c.as_ref()?.ledger(g));
        if let Some(ledger) = ledger {
            let stats = ledger.badge_usage(chrono::Local::now());
            let last = s
                .devices
                .iter()
                .find(|d| d.id == s.device)
                .and_then(|d| s.performance(d));
            if last.as_ref() != Some(&stats) {
                let aad = format!("pass/1/{}/{}", s.book, s.device);
                pull["performance"] = json!(seal(
                    &s.key,
                    &aad,
                    &serde_json::to_vec(&stats).map_err(|_| BAD)?
                )?);
            }
        }
    }
    let mut res = request(&s.server, &s.token, pull).await?;
    s.update(&res)?;
    if s.protocol < 2 && (resolve.is_some() || !selected.is_empty()) {
        return Err("请先升级设备同步服务，再同步本地账号或认领。".into());
    }
    let wire_remote: Rows = if res.version == s.version {
        s.on_wire(&s.base)?
    } else {
        let data = open(
            &s.key,
            &format!("book/1/{}/{}", s.book, res.version),
            res.payload.as_deref().ok_or(BAD)?,
        )?;
        serde_json::from_slice(&data).map_err(|_| BAD)?
    };
    if res
        .registry
        .as_ref()
        .is_some_and(|reg| *reg != s.registry(&wire_remote))
    {
        return Err(BAD.into());
    }
    let inverse = s.wire.iter().map(|(id, wire)| (*wire, *id)).collect();
    let mut remote = remap(wire_remote, &inverse)?;
    if resolve.is_some() && s.version != res.version {
        return Err(CHANGED.into());
    }
    if s.parked.is_some() {
        park(state, g, s, false)?;
    }
    let (mut local, protected_ids, initial, candidate) = unlocked(state, g, |v| {
        let mut emails: HashSet<_> = remote
            .values()
            .map(|r| r.info.email.trim().to_lowercase())
            .collect();
        for (id, version) in selected {
            if s.shared(id) || s.receiving.contains(id) {
                return Err(CHANGED.into());
            }
            let a = crate::get_account(&v.book.accounts, *id)?;
            v.check_edit_version(a, Some(version))?;
            if !emails.insert(a.info.email.trim().to_lowercase())
                || remote.contains_key(id)
                || s.wire.values().any(|wire| wire == id)
            {
                return Err("团队中已有同名账号，已暂缓同步。请刷新并发起认领。".into());
            }
            if let Some(other) = remote.values().find(|r| {
                r.info.number.trim().eq_ignore_ascii_case(a.info.number.trim())
                    && !r.info.email.trim().eq_ignore_ascii_case(a.info.email.trim())
            }) {
                return Err(format!(
                    "{} 的编号 {} 已被团队账号 {} 占用，请先修改编号再同步。",
                    a.info.email, a.info.number, other.info.email
                ));
            }
        }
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
        remember_local(s, &v.book.accounts);
        for a in &v.book.accounts {
            let id = a.info.id;
            if remote.contains_key(&id)
                && (!s.base.contains_key(&id) || s.private_collisions.contains(&id))
                && !s.receiving.contains(&id)
            {
                // A restored vault may already have the server UUID. Stage the team
                // record under a fresh local ID until the user explicitly claims it.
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
            rows(s, &v.book.accounts, selected),
            v.book
                .accounts
                .iter()
                .filter(|a| protected(a))
                .map(|a| a.info.id)
                .collect(),
            digest(&v.book.accounts)?,
            candidate,
        ))
    })?;
    let mut original = local.clone();
    if s.end().is_some() {
        // A change of access may have happened during an offline edit.
        for (id, r) in &remote {
            if let Some(a) = local.get_mut(id) {
                if let Some(old) = s.base.get(id) {
                    a.info.number = old.info.number.clone();
                } else {
                    a.info.number = r.info.number.clone();
                }
            }
        }
    }
    let mut merged = merge(s, &local, &remote, &protected_ids)?;
    // Concurrent edits cannot produce a second shared identity. Keep the
    // alternative as a private conflict copy on this device.
    let mut conflicts = vec![];
    merged.retain(|id, row| {
        if !remote.contains_key(id) && !local.contains_key(id) {
            conflicts.push(row.materialize());
            false
        } else {
            true
        }
    });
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
                if let Some(row) = merged.get_mut(&id).filter(|_| s.shared(&id)) {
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
    if let Some(edit) = edit {
        let id = match &edit {
            IndexEdit::Withdraw(id) | IndexEdit::Renumber(id, _) => *id,
        };
        if !s.can_manage(id) {
            return Err("认领完成后，仅主设备或有权限的当前管理设备可改号或从团队移除。".into());
        }
        if !remote.get(&id).is_some_and(|r| r.same(&s.base[&id])) {
            return Err(CHANGED.into());
        }
        // Apply the number to the proposed snapshot only. A rejected write must
        // not leave an unsynced number in the local vault.
        match edit {
            IndexEdit::Withdraw(_) => {
                merged.remove(&id);
            }
            IndexEdit::Renumber(_, number) => {
                if merged.iter().any(|(other, r)| {
                    *other != id && r.info.number.to_lowercase() == number.to_lowercase()
                }) {
                    return Err("此编号已被占用。".into());
                }
                let row = merged.get_mut(&id).ok_or(CHANGED)?;
                row.info.number = number;
                row.info.updated_at = now();
            }
        }
    }
    if s.end().is_some() {
        for (id, r) in &remote {
            merged.entry(*id).or_insert_with(|| r.clone()).info.number = r.info.number.clone();
        }
        number(&mut merged, &remote);
    }
    let check = |v: &Vault| -> Result<()> {
        if digest(&v.book.accounts)? != initial {
            Err(CHANGED.into())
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
    if resolution.is_some() || res.registry.is_none() || digest(&merged)? != digest(&remote)? {
        let wire = s.on_wire(&merged)?;
        let next = res.version.checked_add(1).ok_or(BAD)?;
        let data = Zeroizing::new(serde_json::to_vec(&wire).map_err(|_| BAD)?);
        let payload = seal(&s.key, &format!("book/1/{}/{next}", s.book), &data)?;
        if payload.len() > 4 * 1024 * 1024 {
            return Err("账号簿超出同步容量，已保留本机记录。".into());
        }
        unlocked(state, g, |v| check(v))?;
        let mut body = json!({"op":"sync","version":res.version,"payload":payload,"registry":s.registry(&wire)});
        if let Some(r) = resolution {
            body["resolve"] = r;
        }
        res = request(&s.server, &s.token, body).await?;
        s.update(&res)?;
        if res.version != next || res.registry.as_ref() != Some(&s.registry(&wire)) {
            return Err(BAD.into());
        }
    }
    unlocked(state, g, |v| {
        check(v)?;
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
    })
}

pub async fn report(state: &AppState, g: u64, id: Uuid, quota: Quota) -> Result<bool> {
    let _guard = state.devices.lock().await;
    let Some(mut s) = unlocked(state, g, |v| {
        let Some(mut s) = load(v, &state.path)? else {
            return Ok(None);
        };
        if !s.shared(&id) {
            return Ok(None);
        }
        let row = crate::get_account(&v.book.accounts, id)?;
        if row.is_manually_unavailable() {
            return Ok(None);
        }
        let Some(at) = row.observation().and_then(|o| o.online_verified_at) else {
            return Ok(None);
        };
        s.pending.insert(
            id,
            (
                row.info.email.clone(),
                Reading {
                    device: s.device,
                    at,
                    quota,
                },
            ),
        );
        store(v, &state.path, &s)?;
        Ok(Some(s))
    })?
    else {
        return Ok(false);
    };
    sync(state, g, &mut s).await?;
    Ok(true)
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
    Sync,
    Publish {
        versions: BTreeMap<Uuid, String>,
    },
    Withdraw {
        account: Uuid,
    },
    Pair {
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
        primary: bool,
        id: Uuid,
        end: Option<u64>,
    },
    Claim {
        account: Uuid,
        local: Uuid,
        version: String,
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
    AdoptTeam {
        account: Uuid,
        team: Uuid,
        version: String,
    },
    ClearClaims {
        #[serde(default)]
        account: Option<Uuid>,
    },
    Remove {
        id: Uuid,
    },
    Detach,
}
#[tauri::command]
pub async fn device_action(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    action: Action,
    generation: u64,
) -> Result<Value> {
    let voluntary = matches!(action, Action::Detach);
    let result = process(&state, action, generation).await;
    if result.as_ref().is_err_and(|e| e == SUSPENDED) {
        crate::credential_window::close_all(&app);
        use tauri::Emitter;
        let _ = app.emit("personal-changed", ());
    }
    match &result {
        Ok(_) if voluntary => notify_disconnect(&app, LEFT),
        Err(reason) if ended(reason) => notify_disconnect(&app, reason),
        _ => {}
    }
    result
}
async fn process(state: &AppState, action: Action, generation: u64) -> Result<Value> {
    let _guard = state.devices.lock().await;
    let current = unlocked(state, generation, |v| load(v, &state.path))?;
    let create = matches!(action, Action::Create { .. });
    let mut issued = None;
    let mut s = match action {
        Action::Create { server, name, code } | Action::Join { server, name, code } => {
            if current.is_some() {
                return Err("当前账号库已经配对。".into());
            }
            let server = crate::team::normalize_server_url(&server)
                .map_err(|_| "请输入有效的 HTTPS 服务地址。")?;
            if server.is_empty() {
                return Err("请输入设备同步服务地址。".into());
            }
            let token = Zeroizing::new(HEXLOWER.encode(&*random()));
            let code = code.trim();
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
            let res = request(&server, &token, body).await?;
            if create && !res.primary {
                return Err(BAD.into());
            }
            let key = if create {
                random()
            } else {
                let bytes = open(
                    &wrap_key(code),
                    &format!("pair/1/{}", res.book),
                    res.wrapped.as_deref().ok_or(BAD)?,
                )?;
                Zeroizing::new(bytes.as_slice().try_into().map_err(|_| BAD)?)
            };
            let s = Local {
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
                base: Rows::new(),
                private_collisions: HashSet::new(),
                owned: Some(BTreeMap::new()),
                receiving: HashSet::new(),
                leaving: false,
                parked: None,
                device_access: res.device_access,
                device_color: res.device_color,
                idle_manager: res.idle_manager,
                wire: BTreeMap::new(),
                saved: BTreeMap::new(),
                intents: BTreeMap::new(),
                protocol: 0,
                primary_account_control: false,
                device_pass: res.device_pass,
                retain_manager: res.retain_manager,
                journal: None,
                claims: Value::Null,
                pending: BTreeMap::new(),
            };
            unlocked(state, generation, |v| store(v, &state.path, &s))?;
            s
        }
        other => {
            let mut s = current.ok_or("请先创建或加入设备空间。")?;
            if s.leaving {
                disconnect(state, generation, &mut s)?;
                return Err(LEFT.into());
            }
            if matches!(other, Action::Detach) {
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
                        return Err("请先保留至少一台其他主设备。".into());
                    }
                    if res.status().is_success()
                        && res.bytes().await.is_ok_and(|b| {
                            serde_json::from_slice::<Value>(&b).is_ok_and(|v| v["left"] == true)
                        })
                    {
                        disconnect(state, generation, &mut s)?;
                        return Ok(Value::Null);
                    }
                }
                if s.primary {
                    return Err("请联网确认其他主设备后再断开。".into());
                }
                disconnect(state, generation, &mut s)?;
                return Ok(Value::Null);
            }
            if s.parked.is_some() && !matches!(other, Action::Sync) {
                return Err(SUSPENDED.into());
            }
            let body = match other {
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
                Action::AdoptTeam { account, team, version } => {
                    if s.shared(&account) || !s.shared(&team) {
                        return Err("只有本机未共享的同邮箱账号可以按团队处理。".into());
                    }
                    unlocked(state, generation, |v| {
                        let mut book = v.book.clone();
                        let local = book
                            .accounts
                            .iter()
                            .find(|a| a.info.id == account)
                            .cloned()
                            .ok_or(CHANGED)?;
                        let shared = book
                            .accounts
                            .iter()
                            .find(|a| a.info.id == team)
                            .cloned()
                            .ok_or(CHANGED)?;
                        v.check_edit_version(&local, Some(&version))?;
                        if !local.info.email.trim().eq_ignore_ascii_case(shared.info.email.trim()) {
                            return Err(CHANGED.into());
                        }
                        let original_number = s
                            .owned
                            .as_ref()
                            .and_then(|owned| owned.get(&account))
                            .cloned()
                            .unwrap_or_else(|| local.info.number.clone());
                        let mut saved = local.clone();
                        saved.info.number = original_number.clone();
                        s.owned
                            .get_or_insert_with(BTreeMap::new)
                            .entry(account)
                            .or_insert(original_number);
                        s.saved.entry(account).or_insert(saved);
                        let group = s.group(&s.base[&team]);
                        s.intents.remove(&group);
                        s.private_collisions.remove(&account);
                        book.accounts.retain(|a| a.info.id != account);
                        store(v, &state.path, &s)?;
                        v.commit(&state.path, book)?;
                        Ok(())
                    })?;
                    return Ok(s.view());
                }
                Action::ClearClaims { account } => {
                    if s.end().is_some() {
                        return Err("临时设备不能清空认领申请。".into());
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
                Action::Publish { versions } if !versions.is_empty() => {
                    sync_selection(state, generation, &mut s, &versions, None).await?;
                    return Ok(s.view());
                }
                Action::Withdraw { account } => {
                    sync_selection(
                        state,
                        generation,
                        &mut s,
                        &BTreeMap::new(),
                        Some(IndexEdit::Withdraw(account)),
                    )
                    .await?;
                    return Ok(s.view());
                }
                Action::Pair { end, primary } if s.primary && (!primary || s.device_access) => {
                    let code = Zeroizing::new(B64.encode(&*random()));
                    let wrapped = seal(&wrap_key(&code), &format!("pair/1/{}", s.book), &*s.key)?;
                    let mut body =
                        json!({"op":"pair","end":end,"ticket":ticket(&code),"wrapped":wrapped});
                    if primary {
                        body["primary"] = json!(true);
                    }
                    issued = Some(code);
                    Some(body)
                }
                Action::Access { id, end, primary }
                    if s.primary && id != s.device && (!primary || s.device_access) =>
                {
                    let mut body = json!({"op":"access","id":id,"end":end});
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
                    unlocked(state, generation, |v| {
                        let a = crate::get_account(&v.book.accounts, local)?;
                        v.check_edit_version(a, Some(&version))?;
                        if !a.info.email.eq_ignore_ascii_case(&base.info.email) {
                            return Err(CHANGED.into());
                        }
                        Ok(())
                    })?;
                    let group = s.group(base);
                    s.intents.insert(
                        group.clone(),
                        Intent {
                            id: local,
                            version,
                            receipt: Some(Uuid::new_v4()),
                        },
                    );
                    Some(json!({"op":"claim","group":group}))
                }
                Action::Retract { account } if s.shared(&account) => {
                    let group = s.group(&s.base[&account]);
                    s.intents.remove(&group);
                    Some(json!({"op":"retract","group":group}))
                }
                Action::Resolve { decision } => {
                    let result = sync_inner(
                        state,
                        generation,
                        &mut s,
                        &BTreeMap::new(),
                        None,
                        Some(&decision),
                    )
                    .await;
                    expire_on_error(state, generation, &mut s, result)?;
                    return Ok(s.view());
                }
                Action::Review {
                    account,
                    id,
                    approve,
                } if s.end().is_none() && s.shared(&account) => Some(
                    json!({"op":"review","group":s.tag("email/",&s.base.get(&account).ok_or(BAD)?.info.email),"id":id,"approve":approve}),
                ),
                Action::Renumber { account, number } if s.end().is_none() => {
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
                    )
                    .await?;
                    return Ok(s.view());
                }
                Action::Cancel if s.primary => Some(json!({"op":"cancel"})),
                Action::Remove { id } if s.primary && id != s.device => {
                    Some(json!({"op":"remove","id":id}))
                }
                Action::Rename { name } => Some(json!({"op":"rename","name":name})),
                Action::Color { color } => {
                    let color = match color.map(|value| value.trim().to_ascii_lowercase()) {
                        Some(value) if !value.is_empty() => {
                            if value.len() != 7
                                || !value.starts_with('#')
                                || !value[1..].bytes().all(|b| b.is_ascii_hexdigit())
                            {
                                return Err("颜色格式应为 #RRGGBB。".into());
                            }
                            Some(value)
                        }
                        _ => None,
                    };
                    Some(json!({"op":"color","color":color}))
                }
                Action::Sync => None,
                _ => return Err("只有主设备可以管理配对。".into()),
            };
            if let Some(body) = body {
                let response = request(&s.server, &s.token, body).await;
                let res = expire_on_error(state, generation, &mut s, response)?;
                s.update(&res)?;
                unlocked(state, generation, |v| store(v, &state.path, &s))?;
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
mod tests {
    use super::*;

    fn fingerprint(at: u64, prediction: &str) -> crate::fingerprint::FingerprintRecord {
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
    fn only_a_matching_receipt_can_finish_an_interrupted_claim() {
        let id = Uuid::new_v4();
        let device = Uuid::new_v4();
        let receipt = Uuid::new_v4();
        let i = Intent {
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
    fn test_local() -> Local {
        Local {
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
            base: Rows::new(),
            private_collisions: HashSet::new(),
            owned: Some(BTreeMap::new()),
            receiving: HashSet::new(),
            leaving: false,
            parked: None,
            device_access: true,
            device_color: false,
            idle_manager: false,
            wire: BTreeMap::new(),
            saved: BTreeMap::new(),
            intents: BTreeMap::new(),
            protocol: 0,
            primary_account_control: false,
            device_pass: false,
            retain_manager: false,
            journal: None,
            claims: Value::Null,
            pending: BTreeMap::new(),
        }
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
        assert_eq!(view["accounts"][id.to_string()]["manager"], json!(IDLE_MANAGER));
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
            account: id,
            source: id,
            manager: IDLE_MANAGER.to_string(),
            version: 1,
        };
        let mut merged = remote.clone();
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
        let out = merge(&s, &local, &remote, &HashSet::new()).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[&id].info.notes, "local");
        assert!(out
            .values()
            .any(|r| r.info.notes == "other" && r.info.number != out[&id].info.number));
        assert!(merge(&s, &Rows::new(), &s.base, &HashSet::new())
            .unwrap()
            .is_empty());
        assert_eq!(
            merge(&s, &Rows::new(), &remote, &HashSet::new())
                .unwrap()
                .len(),
            1
        );
    }
}
