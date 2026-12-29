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
    device: Option<Uuid>,
    grants: BTreeMap<Uuid, (Uuid, Instant)>,
    paused: HashSet<Uuid>,
    // A 403 stops background reads locally. Do not initiate a lease handoff
    // in response to an access decision from the upstream service.
    refused: HashSet<Uuid>,
    path: Option<PathBuf>,
    accepted: Option<Instant>,
}

impl Schedule {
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
            } else if !crate::quick_switch::has_saved(state, id)
                && !crate::quick_switch::has_instance(state, id)
            {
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
