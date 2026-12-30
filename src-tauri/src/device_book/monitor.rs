//! Live grants are never restored from disk. They are valid only in this
//! unlocked session and use elapsed time, independent of server clock skew.
use super::*;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
pub(super) struct Lease {
    device: Uuid,
    ttl: u64,
}
#[derive(Default)]
pub(crate) struct Schedule {
    manual: BTreeMap<Uuid, Manual>,
    device: Option<Uuid>,
    grants: BTreeMap<Uuid, (Uuid, Instant)>,
    paused: HashSet<Uuid>,
    // A 403 stops background reads locally. Do not initiate a lease handoff
    // in response to an access decision from the upstream service.
    refused: HashSet<Uuid>,
    path: Option<PathBuf>,
    accepted: Option<Instant>,
}

struct Manual {
    token: Uuid,
    wire: Uuid,
    group: String,
    reading: Reading,
}

// A manual refresh grants exactly one sample, not permission to publish the
// account's next observed value. Locking the vault discards unsent samples.
pub(crate) fn manual(inner: &mut crate::Inner, path: &Path, id: Uuid) {
    let Some(v) = inner.current.as_ref() else {
        return;
    };
    let Ok(Some(s)) = load(v, path) else { return };
    let Ok(a) = crate::get_account(&v.book.accounts, id) else {
        return;
    };
    let Some(reading) = Reading::checked(a, s.device, "manual") else {
        return;
    };
    if !s.shared(&id)
        || s.held.contains(&id)
        || s.external()
        || s.parked.is_some()
        || s.leaving
        || s.leave_requested
        || !s.base[&id].info.email.eq_ignore_ascii_case(&a.info.email)
    {
        return;
    }
    inner.monitor.manual.insert(
        id,
        Manual {
            token: Uuid::new_v4(),
            wire: *s.wire.get(&id).unwrap_or(&id),
            group: s.group(&s.base[&id]),
            reading,
        },
    );
}

pub(super) fn prepare(
    state: &AppState,
    g: u64,
    s: &Local,
    local: &mut Rows,
) -> Result<Vec<(Uuid, Uuid)>> {
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != g {
        return Err(LOCKED.into());
    }
    let active = inner.verified_desktop.as_ref().and_then(|v| v.account(g));
    let vault = inner.current.as_ref().ok_or(LOCKED)?;
    Ok(inner
        .monitor
        .collect(s, local, &vault.book.accounts, active))
}

pub(super) fn acknowledge(state: &AppState, g: u64, sent: &[(Uuid, Uuid)]) {
    if let Ok(mut inner) = state.guard() {
        if inner.generation == g {
            inner.monitor.acknowledge(sent);
        }
    }
}

impl Schedule {
    fn collect(
        &self,
        s: &Local,
        local: &mut Rows,
        accounts: &[Account],
        active: Option<Uuid>,
    ) -> Vec<(Uuid, Uuid)> {
        let mut sent = Vec::new();
        for a in accounts {
            let id = a.info.id;
            let Some(row) = local.get_mut(&id) else {
                continue;
            };
            if s.held.contains(&id)
                || a.archived_at.is_some()
                || a.is_manually_unavailable()
                || a.pending_disconnect().is_some()
                || !row.info.email.eq_ignore_ascii_case(&a.info.email)
            {
                continue;
            }
            let mut sample = None;
            if let Some(m) = self.manual.get(&id).filter(|m| {
                m.reading.device == s.device
                    && s.shared(&id)
                    && m.wire == *s.wire.get(&id).unwrap_or(&id)
                    && m.group == s.group(row)
            }) {
                sent.push((id, m.token));
                sample = Some(m.reading.clone());
            }
            if active == Some(id) {
                if let Some(auto) = Reading::checked(a, s.device, "main") {
                    if sample.as_ref().is_none_or(|r| auto.at > r.at) {
                        sample = Some(auto);
                    }
                }
            }
            if let Some(sample) =
                sample.filter(|r| row.reading.as_ref().is_none_or(|old| r.at > old.at))
            {
                row.reading = Some(match row.reading.take() {
                    Some(old) => old.merge(sample),
                    None => sample,
                });
            }
        }
        sent
    }
    fn acknowledge(&mut self, sent: &[(Uuid, Uuid)]) {
        for (id, token) in sent {
            if self.manual.get(id).is_some_and(|m| m.token == *token) {
                self.manual.remove(id);
            }
        }
    }
    pub(crate) fn take_release(
        &mut self,
        vault: Option<&Vault>,
    ) -> Option<impl std::future::Future<Output = ()> + Send + 'static> {
        let path = self.path.take()?;
        let s = load(vault?, &path).ok()??;
        if self.device != Some(s.device) || !s.monitor_leases {
            return None;
        }
        let Local {
            server,
            token,
            version,
            ..
        } = s;
        Some(async move {
            let msg = json!({"op":"sync","version":version,"monitor":{"candidates":[]}});
            let _ =
                tokio::time::timeout(Duration::from_secs(2), request(&server, &token, msg)).await;
        })
    }
    pub(crate) fn annotate(&self, devices: &Value, id: Uuid, out: &mut Value) {
        if let Some(m) = self
            .manual
            .get(&id)
            .filter(|m| devices["device"] == json!(m.reading.device))
        {
            out["manualQuota"] = json!(m.token);
        }
        out["monitorPaused"] = json!(self.paused.contains(&id));
        if self.refused.contains(&id) {
            out["monitorRefused"] = json!(true);
        }
        if devices["monitorLeases"] != true || devices["accounts"][id.to_string()].is_null() {
            return;
        }
        let here = self.device.is_some() && devices["device"] == json!(self.device);
        let grant = self
            .grants
            .get(&id)
            .filter(|(_, end)| here && *end > Instant::now());
        out["monitor"] = json!({"device":grant.map(|g|g.0),
            "until":grant.map(|g|now()+g.1.saturating_duration_since(Instant::now()).as_secs()),
            "mine": grant.is_some_and(|g|Some(g.0)==self.device),
            "name":grant.and_then(|g| devices["devices"].as_array()?.iter().find(|d|d["id"]==json!(g.0))?.get("name"))});
    }
    pub(crate) fn on_refusal(&mut self, id: Uuid, reason: &str) {
        match reason {
            crate::desktop_monitor::REAUTH => {
                self.paused.insert(id);
            }
            crate::desktop_monitor::FORBIDDEN => {
                self.refused.insert(id);
            }
            _ => {}
        }
    }
    pub(crate) fn resume(&mut self, id: Uuid) {
        self.paused.remove(&id);
        self.refused.remove(&id);
    }
    fn owns(&self, device: Uuid, id: Uuid) -> bool {
        self.device == Some(device)
            && self
                .grants
                .get(&id)
                .is_some_and(|(d, end)| *d == device && *end > Instant::now())
    }
}

fn tag(s: &Local, id: Uuid) -> String {
    s.tag("monitor/", &s.wire.get(&id).unwrap_or(&id).to_string())
}

pub(super) fn offer(state: &AppState, generation: u64, s: &Local) -> Result<Value> {
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != generation {
        return Err(LOCKED.into());
    }
    let vault = inner.current.as_ref().ok_or(LOCKED)?;
    let settings = &vault.book.settings;
    let mut candidates = Vec::new();
    let mut active = None;
    if settings.cooperative_monitor
        && settings.desktop_monitor
        && s.parked.is_none()
        && !s.leaving
        && !s.leave_requested
    {
        let foreground = crate::desktop_monitor::current_identity()
            .and_then(|id| {
                crate::desktop_account(&vault.book.accounts, &id)
                    .ok()
                    .flatten()
            })
            .map(|a| a.info.id);
        for a in &vault.book.accounts {
            let id = a.info.id;
            if !s.shared(&id)
                || s.held.contains(&id)
                || inner.monitor.paused.contains(&id)
                || (crate::codex_proxy::ProxyPlan::requires_fixed(&vault.book, id)
                    && !crate::codex_proxy::ProxyPlan::has_fixed(&vault.book, id))
                || a.archived_at.is_some()
                || a.is_manually_unavailable()
                || a.pending_disconnect().is_some()
                || !s.base[&id].info.email.eq_ignore_ascii_case(&a.info.email)
                || settings
                    .auto_refresh_accounts
                    .as_ref()
                    .is_some_and(|set| !set.contains(&id))
            {
                continue;
            }
            if foreground == Some(id) {
                active = Some(tag(s, id));
            } else {
                continue;
            }
            candidates.push(tag(s, id));
        }
    }
    Ok(json!({"candidates":candidates,"active":active}))
}

pub(super) fn accept(
    state: &AppState,
    generation: u64,
    s: &Local,
    leases: &BTreeMap<String, Lease>,
    start: Instant,
) -> Result<()> {
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != generation {
        return Err(LOCKED.into());
    }
    let schedule = &mut inner.monitor;
    if schedule.device == Some(s.device) && schedule.accepted.is_some_and(|t| start < t) {
        return Ok(());
    }
    schedule.accepted = Some(start);
    schedule.device = Some(s.device);
    schedule.path = Some(state.path.clone());
    schedule.grants = s
        .base
        .keys()
        .filter_map(|id| {
            let lease = leases.get(&tag(s, *id))?;
            let end = start + Duration::from_secs(lease.ttl.min(90).saturating_sub(2));
            Some((*id, (lease.device, end)))
        })
        .collect();
    Ok(())
}

pub(crate) fn on_error(state: &AppState, generation: u64, id: Uuid, error: &str) {
    if matches!(
        error,
        crate::desktop_monitor::REAUTH | crate::desktop_monitor::FORBIDDEN
    ) {
        if let Ok(mut inner) = state.guard() {
            if inner.generation == generation {
                inner.monitor.on_refusal(id, error);
            }
        }
    }
}

// Check again at dispatch, including when a webview has an older snapshot.
pub(crate) fn allowed(state: &AppState, generation: u64, id: Uuid) -> Result<bool> {
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != generation {
        return Err(LOCKED.into());
    }
    let v = inner.current.as_ref().ok_or(LOCKED)?;
    let settings = &v.book.settings;
    if !settings.desktop_monitor
        || inner.monitor.paused.contains(&id)
        || inner.monitor.refused.contains(&id)
        || settings
            .auto_refresh_accounts
            .as_ref()
            .is_some_and(|ids| !ids.contains(&id))
    {
        return Ok(false);
    }
    let Some(s) = load(v, &state.path)? else {
        return Ok(true);
    };
    if !s.shared(&id) {
        return Ok(true);
    }
    if s.parked.is_some()
        || s.held.contains(&id)
        || s.leaving
        || s.leave_requested
        || s.end().is_some_and(|end| end <= now())
    {
        return Ok(false);
    }
    Ok(!s.monitor_leases || !settings.cooperative_monitor || inner.monitor.owns(s.device, id))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_main_or_exact_manual_sample_is_sent_and_late_acks_do_not_erase_new_work() {
        use super::super::tests::{subscription_account, test_local};
        let mut s = test_local();
        let mut a = subscription_account();
        let id = a.info.id;
        a.desktop.as_mut().unwrap().quota = Some(Quota {
            windows: vec![],
            status: crate::quota::QuotaStatus::Available,
            reset_cards: None,
            next_card_expiry: None,
            card_expiries: vec![],
            cards_checked_at: None,
            skydive: None,
        });
        s.base.insert(id, s.portable(&a, None));
        let mut schedule = Schedule::default();
        let sample = |schedule: &Schedule, active| {
            let mut rows = s.base.clone();
            let sent = schedule.collect(&s, &mut rows, std::slice::from_ref(&a), active);
            (rows.remove(&id).unwrap().reading, sent)
        };
        assert!(sample(&schedule, None).0.is_none());
        assert!(sample(&schedule, Some(Uuid::new_v4())).0.is_none());
        assert_eq!(
            sample(&schedule, Some(id)).0.unwrap().extensions["source"],
            "main"
        );
        let mut reading = Reading::checked(&a, s.device, "manual").unwrap();
        reading.at = 55;
        schedule.manual.insert(
            id,
            Manual {
                reading,
                group: s.group(&s.base[&id]),
                token: Uuid::new_v4(),
                wire: id,
            },
        );
        let (r, sent) = sample(&schedule, None);
        assert_eq!(r.unwrap().at, 55);
        schedule.manual.get_mut(&id).unwrap().token = Uuid::new_v4();
        schedule.acknowledge(&sent);
        let (r, next) = sample(&schedule, None);
        assert_eq!(r.unwrap().extensions["source"], "manual");
        schedule.acknowledge(&next);
        assert!(sample(&schedule, None).0.is_none());
    }
    #[test]
    fn only_current_device_with_live_grant_can_poll() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let id = Uuid::new_v4();
        let mut schedule = Schedule {
            device: Some(a),
            ..Default::default()
        };
        assert!(!schedule.owns(a, id));
        schedule
            .grants
            .insert(id, (a, Instant::now() + Duration::from_secs(30)));
        assert!(schedule.owns(a, id));
        assert!(!schedule.owns(b, id));
        schedule
            .grants
            .insert(id, (b, Instant::now() + Duration::from_secs(30)));
        assert!(!schedule.owns(a, id));
        schedule.grants.insert(id, (a, Instant::now()));
        assert!(!schedule.owns(a, id));
    }
}
