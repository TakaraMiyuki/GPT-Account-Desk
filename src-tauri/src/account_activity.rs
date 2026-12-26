//! Local history lives in the encrypted book. Only typed events recorded while
//! a row is shared can travel in that team's encrypted payload.
use crate::{
    model::{now, Account, Availability, Book},
    AppState, Vault, LOCKED,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Created,
    Password,
    Email,
    TwoFactor,
    Tags,
    Notes,
    Plan,
    Subscription,
    Rebind,
    Available,
    Unavailable,
    Frozen,
    Unchecked,
    Login,
    Disconnect,
    DesktopVerified,
    Fingerprint,
    Archived,
    Restored,
    PersonalNumber,
    #[serde(other)]
    Other,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Event {
    pub id: Uuid,
    pub at: u64,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<Uuid>,
}

pub fn combine(events: &mut Vec<Event>, more: impl IntoIterator<Item = Event>, limit: usize) {
    events.extend(more);
    events.sort_by_key(|e| (e.at, e.id));
    events.dedup_by_key(|e| e.id);
    events.drain(..events.len().saturating_sub(limit));
}

impl Book {
    pub fn log_change(&mut self, v: &Vault, path: &Path, id: Uuid, kinds: &[Kind], at: u64) {
        if kinds.is_empty() {
            return;
        }
        let actor = crate::device_book::event_actors(v, path);
        self.append_events(id, actor(id), kinds, at);
    }

    pub fn append_events(&mut self, id: Uuid, actor: Option<Uuid>, kinds: &[Kind], at: u64) {
        let history = self.history.entry(id).or_default();
        combine(
            history,
            kinds.iter().map(|&kind| Event {
                id: Uuid::new_v4(),
                at,
                kind,
                actor: match kind {
                    Kind::Archived | Kind::Restored | Kind::PersonalNumber | Kind::Created => None,
                    _ => actor,
                },
            }),
            500,
        );
    }
    pub fn desktop_seen(&mut self, v: &Vault, path: &Path, id: Uuid) {
        if self.last_desktop != Some(id) {
            self.last_desktop = Some(id);
            self.log_change(v, path, id, &[Kind::DesktopVerified], now());
        }
    }
}
pub fn status(a: Availability) -> Kind {
    match a {
        Availability::Available => Kind::Available,
        Availability::Unavailable => Kind::Unavailable,
        Availability::Frozen => Kind::Frozen,
        Availability::Unchecked => Kind::Unchecked,
    }
}
pub fn diff(before: Option<&Account>, after: &Account) -> Vec<Kind> {
    let Some(old) = before else {
        return vec![Kind::Created];
    };
    let (a, b) = (&old.info, &after.info);
    let mut changes = vec![];
    for (changed, kind) in [
        (a.email != b.email, Kind::Email),
        (old.password != after.password, Kind::Password),
        (
            old.totp != after.totp || (old.totp.is_empty() && a.two_factor != b.two_factor),
            Kind::TwoFactor,
        ),
        (
            a.availability != b.availability || a.freeze_until != b.freeze_until,
            status(b.availability),
        ),
        (a.plan != b.plan, Kind::Plan),
        (a.tags != b.tags, Kind::Tags),
        (a.notes != b.notes, Kind::Notes),
        (
            a.rebind != b.rebind
                || a.rebind_date != b.rebind_date
                || a.previous_email != b.previous_email,
            Kind::Rebind,
        ),
        (
            a.subscription_purchase_date != b.subscription_purchase_date
                || a.subscription_purchase_time != b.subscription_purchase_time,
            Kind::Subscription,
        ),
    ] {
        if changed {
            changes.push(kind)
        }
    }
    changes
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorOptions {
    pub presets: Vec<String>,
    pub personal_number: Option<String>,
    pub previous_number: Option<String>,
    pub vault_generation: u64,
}
impl EditorOptions {
    pub fn apply(&self, book: &mut Book) -> Result<(), String> {
        let mut normalized = Vec::with_capacity(self.presets.len());
        for raw in &self.presets {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || normalized
                    .iter()
                    .any(|item: &String| item.eq_ignore_ascii_case(trimmed))
            {
                continue;
            }
            if !crate::model::valid_tag(trimmed, &book.tag_presets) || trimmed.contains([',', '，'])
            {
                return Err("最多保存 100 个预设，每个限 18 个 UTF-8 字节且不能含逗号。".into());
            }
            normalized.push(trimmed.to_owned());
        }
        if normalized.len() > 100 {
            return Err("最多保存 100 个预设，每个限 18 个 UTF-8 字节且不能含逗号。".into());
        }
        book.tag_presets = normalized;
        Ok(())
    }
}
#[tauri::command]
pub fn account_history(
    state: tauri::State<'_, AppState>,
    id: Uuid,
    vault_generation: u64,
) -> Result<Vec<Event>, String> {
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != vault_generation {
        return Err(LOCKED.into());
    }
    let v = inner.vault()?;
    crate::get_account(&v.book.accounts, id)?;
    let mut events = v.book.history.get(&id).cloned().unwrap_or_default();
    combine(
        &mut events,
        crate::device_book::team_events(v, &state.path, id)?,
        600,
    );
    Ok(events)
}
