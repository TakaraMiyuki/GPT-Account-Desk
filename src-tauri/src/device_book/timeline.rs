//! Additional encrypted device-pass data. Never include URLs, paths, raw
//! errors, prompts, credentials, response IDs, or an individual request log.
use super::*;
use crate::usage::team_day::Day;
use std::sync::Mutex;

const PASS_BYTES: usize = 2048 / 4 * 3 - 28; // base64, nonce and GCM tag
const MAX_PLAIN: usize = 16384;
const KEEP: usize = 24;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Connected,
    Recovered,
    SyncError,
    Upgrade,
    Distribute,
    Access,
    Freeze,
    Resume,
    Remove,
    Rename,
    Switch,
    Reverted,
    Unconfirmed,
    Cleanup,
    Failed,
    Authorized,
    Revoked,
    LoginEnded,
}
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub(crate) struct Signal {
    at: u64,
    kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    counts: Option<(usize, usize)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diagnosis: Option<Diagnosis>,
}

// Capture values from the very same round. Never correlate a separate
// session export by timestamp or forward the server's error text.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Diagnosis {
    operation: String,
    phase: String,
    stage: String,
    duration_ms: u64,
    requests: usize,
    http: Option<u16>,
    retry: Option<String>,
    conflicts: usize,
    reconnects: usize,
}

impl Signal {
    fn new(kind: Kind) -> Self {
        Self {
            at: now(),
            kind,
            target: None,
            account: None,
            counts: None,
            detail: None,
            diagnosis: None,
        }
    }
    pub(super) fn failure(
        reason: &str,
        stats: &RoundStats,
        operation: &'static str,
        duration_ms: u64,
        retry: Option<&'static str>,
    ) -> Self {
        let mut row = Self::new(Kind::SyncError);
        row.detail = Some(diagnostics::outcome(Some(reason)).into());
        row.diagnosis = Some(Diagnosis {
            operation: operation.into(),
            phase: stats.phase.into(),
            stage: stats.stage.into(),
            duration_ms,
            requests: stats.requests,
            http: stats.http,
            retry: retry.map(Into::into),
            conflicts: stats.conflicts,
            reconnects: stats.reconnects,
        });
        row
    }
}

#[derive(Default)]
struct Session {
    key: Option<(u64, Uuid)>,
    connected: Option<bool>,
    last_contact: Option<std::time::Instant>,
    missed_heartbeats: u8,
    signals: Vec<Signal>,
}
#[derive(Default)]
pub(crate) struct Journal(Mutex<Session>);

impl Session {
    fn push(&mut self, signal: Signal) {
        self.signals.insert(0, signal);
        self.signals.truncate(KEEP);
    }
}
impl Journal {
    fn update(&self, g: u64, device: Uuid, edit: impl FnOnce(&mut Session)) {
        if let Ok(mut session) = self.0.lock() {
            if session.key.is_some_and(|(generation, _)| generation > g) {
                return;
            }
            if session.key != Some((g, device)) {
                *session = Session {
                    key: Some((g, device)),
                    ..Default::default()
                };
            }
            edit(&mut session)
        }
    }
    // Return whether to suppress a transient heartbeat warning. Both the
    // shared timeline and the UI use this decision, never the raw log.
    pub(super) fn observe(
        &self,
        g: u64,
        device: Uuid,
        signal: Option<Signal>,
        failure: Option<Signal>,
        network_started: Option<std::time::Instant>,
    ) -> bool {
        let mut quiet = false;
        self.update(g, device, |session| {
            if let Some(started) = network_started {
                let ok = failure.is_none();
                let transient = failure
                    .as_ref()
                    .and_then(|row| row.diagnosis.as_ref())
                    .is_some_and(|d| d.operation == "heartbeat" && d.retry.is_some());
                if ok {
                    session.last_contact = Some(std::time::Instant::now());
                    session.missed_heartbeats = 0;
                } else if transient {
                    // A sync can finish while an older heartbeat is still waiting.
                    if session
                        .last_contact
                        .is_some_and(|contact| contact > started)
                    {
                        quiet = true;
                        return;
                    }
                    session.missed_heartbeats = session.missed_heartbeats.saturating_add(1);
                    if session.missed_heartbeats < 3 {
                        quiet = true;
                        return;
                    }
                } else {
                    session.missed_heartbeats = 0;
                }
                if session.connected != Some(ok) {
                    let row = failure.unwrap_or_else(|| {
                        Signal::new(if session.connected.is_some() {
                            Kind::Recovered
                        } else {
                            Kind::Connected
                        })
                    });
                    session.push(row);
                    session.connected = Some(ok);
                }
            }
            if let Some(mut signal) = signal {
                signal.at = now();
                session.push(signal);
            }
        });
        quiet
    }
    pub(super) fn read(&self, g: u64, id: Uuid) -> Vec<Signal> {
        self.0
            .lock()
            .ok()
            .filter(|s| s.key == Some((g, id)))
            .map(|s| s.signals.clone())
            .unwrap_or_default()
    }
}

pub(super) fn action(action: &Action) -> Option<Signal> {
    let (kind, target) = match action {
        Action::Distribute {
            id,
            expected,
            accounts,
            ..
        } => {
            let before: HashSet<_> = expected.iter().collect();
            let after: HashSet<_> = accounts.iter().collect();
            let mut row = Signal::new(Kind::Distribute);
            row.target = Some(*id);
            row.counts = Some((
                after.difference(&before).count(),
                before.difference(&after).count(),
            ));
            return Some(row);
        }
        Action::Access { id, .. } => (Kind::Access, Some(*id)),
        Action::Suspend { id, suspended } => (
            if *suspended {
                Kind::Freeze
            } else {
                Kind::Resume
            },
            Some(*id),
        ),
        Action::Remove { id } => (Kind::Remove, Some(*id)),
        Action::Rename { .. } => (Kind::Rename, None),
        Action::RenameDevice { id, .. } => (Kind::Rename, Some(*id)),
        _ => return None,
    };
    let mut row = Signal::new(kind);
    row.target = target;
    Some(row)
}

pub(crate) fn desktop(state: &AppState, g: u64, id: Uuid, kind: Kind) {
    // Associate only an eligible, current team account, using the team ID.
    let _ = unlocked(state, g, |v| {
        if let Some(s) = load(v, &state.path)?
            .filter(|s| s.parked.is_none() && !s.leaving && s.shared(&id) && !s.held.contains(&id))
        {
            let mut row = Signal::new(kind);
            row.account = Some(*s.wire.get(&id).unwrap_or(&id));
            state
                .team_activity
                .update(g, s.device, |session| session.push(row));
        }
        Ok(())
    });
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Pulse {
    version: String,
    day: Option<Day>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    daily: Option<crate::usage::report_day::ClosedDay>,
    // A fixed-period badge cannot be reinterpreted as a trailing snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rolling: Option<crate::usage::report_day::ClosedDay>,
    // Keep one overlapping minute so a later heartbeat cannot erase the
    // common cutoff while the primary waits for a slower peer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_rolling: Option<crate::usage::report_day::ClosedDay>,
    signals: Vec<Signal>,
    // External members cannot write shared account rows. Their own recent
    // results travel with the pass and never grant write access to the book.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tests: Vec<(Uuid, Event)>,
    trimmed: bool,
}

pub(super) fn daily(report: &DeviceReport) -> Option<crate::usage::report_day::ClosedDay> {
    decode(report)?.daily
}
pub(super) fn rolling_days(
    report: &DeviceReport,
) -> impl Iterator<Item = crate::usage::report_day::ClosedDay> {
    let data = decode(report).unwrap_or_default();
    [data.rolling, data.previous_rolling].into_iter().flatten()
}

pub(super) fn client_version(report: &DeviceReport) -> Option<String> {
    let version = decode(report)?.version;
    semver::Version::parse(&version)
        .ok()
        .map(|v| format!("{}.{}.{}", v.major, v.minor, v.patch))
}

#[cfg(test)]
pub(super) fn rolling_fixture(day: crate::usage::report_day::ClosedDay) -> DeviceReport {
    rolling_pair(day, None)
}

#[cfg(test)]
pub(super) fn rolling_pair(
    day: crate::usage::report_day::ClosedDay,
    previous: Option<crate::usage::report_day::ClosedDay>,
) -> DeviceReport {
    let mut r = DeviceReport::default();
    fit(
        Pulse {
            rolling: Some(day),
            previous_rolling: previous,
            ..Default::default()
        },
        &mut r,
    );
    r
}

#[cfg(test)]
pub(super) fn report_fixture(day: crate::usage::report_day::ClosedDay) -> DeviceReport {
    let mut report = DeviceReport::default();
    fit(
        Pulse {
            daily: Some(day),
            ..Default::default()
        },
        &mut report,
    );
    report
}

fn decode(report: &DeviceReport) -> Option<Pulse> {
    let bytes = B64.decode(report.timeline.as_ref()?.as_bytes()).ok()?;
    let data = zstd::bulk::decompress(&bytes, MAX_PLAIN).ok()?;
    serde_json::from_slice(&data).ok()
}

// Trimming the optional extension must never fail a normal sync. Preserve
// totals and the newest detail on each side before dropping the extension.
fn fit(mut data: Pulse, report: &mut DeviceReport) {
    data.trimmed |= data.signals.len() > KEEP;
    data.signals.truncate(KEEP);
    if let Some(day) = &mut data.day {
        day.rows.truncate(12);
    }
    let Ok(base) = serde_json::to_vec(&report) else {
        return;
    };
    let available = PASS_BYTES.saturating_sub(base.len() + r#","timeline":"""#.len());
    'compress: loop {
        let Ok(raw) = serde_json::to_vec(&data) else {
            return;
        };
        if raw.len() <= MAX_PLAIN {
            let Ok(bytes) = zstd::bulk::compress(&raw, 1) else {
                return;
            };
            let encoded = B64.encode(&bytes);
            if encoded.len() <= available {
                report.timeline = Some(encoded);
                return;
            }
        }
        let rows = data.day.as_ref().map_or(0, |d| d.rows.len());
        // Retain the chart while dropping old detail. Under pressure give it up
        // before dropping the latest activity or folding small model totals.
        if rows <= 4 && data.signals.len() <= 6 && data.tests.len() <= 2 {
            // Trim old detail before sacrificing either total on busy devices.
            for day in [&mut data.previous_rolling, &mut data.rolling]
                .into_iter()
                .flatten()
            {
                if day.hours.take().is_some() || (day.models.len() > 3 && day.fold()) {
                    continue 'compress;
                }
            }
            if let Some(day) = &mut data.daily {
                if day.device_tokens.take().is_some()
                    || day.hours.take().is_some()
                    || (day.models.len() > 3 && day.fold())
                {
                    continue;
                }
            }
        }
        if data.tests.len() > rows.max(data.signals.len()).max(1) {
            data.tests.pop();
        } else if rows <= 1
            && data.signals.len() <= 2
            && data.tests.len() <= 1
            && data.previous_rolling.is_some()
        {
            let day = data.previous_rolling.as_mut().unwrap();
            if !day.fold() && day.device_tokens.take().is_none() {
                data.previous_rolling = None;
            }
        } else if rows <= 1
            && data.signals.len() <= 2
            && data.tests.len() <= 1
            && data.rolling.is_some()
        {
            let day = data.rolling.as_mut().unwrap();
            if day.device_tokens.take().is_none() && !day.fold() {
                data.rolling = None;
            }
        } else if rows <= 1
            && data.signals.len() <= 2
            && data.tests.len() <= 1
            && data.daily.is_some()
        {
            if !data.daily.as_mut().unwrap().fold() {
                data.daily = None;
            }
        } else if data.signals.len() > rows.max(2) || rows == 0 && !data.signals.is_empty() {
            data.signals.pop();
        } else if let Some(day) = data.day.as_mut().filter(|_| rows > 0) {
            day.rows.pop();
        } else if !data.tests.is_empty() {
            data.tests.pop();
        } else {
            return;
        }
        data.trimmed = true;
    }
}

fn local_id(s: &Local, wire: Uuid) -> Option<Uuid> {
    let id = s
        .wire
        .iter()
        .find_map(|(id, w)| (*w == wire).then_some(*id))
        .unwrap_or(wire);
    (s.shared(&id) && !s.held.contains(&id) && *s.wire.get(&id).unwrap_or(&id) == wire)
        .then_some(id)
}

pub(super) fn view(
    s: &Local,
    device: &Machine,
    report: &DeviceReport,
    tests: &mut BTreeMap<Uuid, Vec<Event>>,
    live: &[Signal],
) -> Value {
    let mut data = match decode(report) {
        Some(data) => data,
        None if device.id == s.device && !live.is_empty() => Pulse::default(),
        None => return Value::Null,
    };
    // An outage cannot publish its own report. Show this session's signals
    // locally before the next successful upload, without duplicating echoes.
    if device.id == s.device && !live.is_empty() {
        data.merge_signals(live.to_vec());
        data.signals.truncate(KEEP);
    }
    for (wire, event) in std::mem::take(&mut data.tests) {
        if device.suspended
            || !is_external(device, s.distribution, s.external_devices)
            || event.actor != Some(device.id)
            || event.kind != crate::account_activity::Kind::Fingerprint
            || (device.id != s.device
                && !s
                    .grants
                    .get(&device.id)
                    .is_some_and(|ids| ids.contains(&wire)))
        {
            continue;
        }
        if let Some(id) = local_id(s, wire) {
            tests.entry(id).or_default().push(event);
        }
    }
    if let Some(day) = &mut data.day {
        day.rows.retain_mut(|row| {
            if let Some(id) = local_id(s, row.account) {
                row.account = id;
                true
            } else {
                false
            }
        });
    }
    data.signals.retain_mut(|row| {
        if let Some(wire) = row.account {
            row.account = local_id(s, wire);
            return row.account.is_some();
        }
        true
    });
    // The daily aggregate has its own access-checked command, not a UI timeline row.
    data.daily = None;
    data.rolling = None;
    data.previous_rolling = None;
    json!(data)
}

impl Pulse {
    fn merge_signals(&mut self, mut signals: Vec<Signal>) {
        signals.append(&mut self.signals);
        signals.sort_by_key(|e| std::cmp::Reverse(e.at));
        for signal in signals {
            if !self.signals.contains(&signal) {
                self.signals.push(signal);
            }
        }
    }
}

pub(super) fn eligible_accounts(s: &Local) -> (BTreeMap<Uuid, (Uuid, u64)>, bool) {
    let joined = s
        .devices
        .iter()
        .find(|d| d.id == s.device)
        .map_or(0, |d| d.joined);
    let eligible = s
        .base
        .iter()
        .filter_map(|(id, row)| {
            if !s.shared(id) || s.held.contains(id) {
                return None;
            }
            let since = s.claims[&s.group(row)]["introduced"].as_u64()?.max(joined);
            Some((*id, (*s.wire.get(id).unwrap_or(id), since)))
        })
        .collect::<BTreeMap<_, _>>();
    let missing_scope = !s.receiving.is_empty()
        || s.base
            .keys()
            .any(|id| s.shared(id) && !eligible.contains_key(id));
    (eligible, missing_scope)
}

pub(super) fn attach(
    state: &AppState,
    g: u64,
    s: &Local,
    last: &DeviceReport,
    report: &mut DeviceReport,
    presence_only: bool,
) {
    let mut pulse = decode(last).unwrap_or_default();
    pulse.tests.clear();
    if s.external() {
        pulse.tests = unlocked(state, g, |v| {
            let mut tests = vec![];
            for (id, history) in &v.book.history {
                if !s.shared(id) || s.held.contains(id) {
                    continue;
                }
                let wire = *s.wire.get(id).unwrap_or(id);
                tests.extend(
                    history
                        .iter()
                        .rev()
                        .filter(|e| {
                            e.actor == Some(s.device)
                                && e.kind == crate::account_activity::Kind::Fingerprint
                                && e.verdict.is_some()
                                && now().saturating_sub(e.at) < 7 * 86400
                        })
                        .take(6)
                        .map(|e| (wire, e.clone())),
                );
            }
            tests.sort_by_key(|(_, e)| std::cmp::Reverse((e.at, e.id)));
            tests.truncate(6);
            Ok(tests)
        })
        .unwrap_or_default();
    }
    let mut signals = state.team_activity.read(g, s.device);
    let version = env!("CARGO_PKG_VERSION");
    if !pulse.version.is_empty() && pulse.version != version {
        let mut update = Signal::new(Kind::Upgrade);
        update.detail = Some(version.into());
        signals.push(update);
    }
    pulse.version = version.into();
    if let Some(previous) = last
        .login
        .as_ref()
        .filter(|old| report.login.as_ref().is_none_or(|new| new.wire != old.wire))
    {
        let mut ended = Signal::new(Kind::LoginEnded);
        ended.account = Some(previous.wire);
        signals.push(ended);
    }
    pulse.merge_signals(signals);
    pulse.signals.retain(|item| {
        item.account.is_none_or(|wire| local_id(s, wire).is_some())
            && now().saturating_sub(item.at) < 7 * 86400
    });
    let at = now();
    let end = at / 60 * 60;
    if !presence_only || pulse.rolling.as_ref().is_none_or(|day| day.end != end) {
        let (eligible, missing_scope) = eligible_accounts(s);
        if let Ok(cache) = state.usage_cache.lock() {
            if let Some(cache) = cache.as_ref() {
                if !presence_only {
                    if let Some(day) = cache.team_day(g, &eligible) {
                        pulse.day = Some(day);
                        pulse.trimmed = false;
                    }
                    if let Some(mut day) = cache.closed_day(g, &eligible, now()) {
                        if !day.partial {
                            if let (Some(me), Some(ledger)) =
                                (s.devices.iter().find(|m| m.id == s.device), cache.ledger(g))
                            {
                                let (usage, mix) = ledger.device_period(day.end, me.joined);
                                day.device_usage = Some(usage);
                                day.device_tokens = Some(mix);
                            }
                        }
                        day.partial |= missing_scope;
                        pulse.daily = Some(day);
                    }
                }
                let rolling = |cutoff| {
                    let mut day = cache.rolling_day(g, &eligible, cutoff, at)?;
                    if !day.partial {
                        if let (Some(me), Some(ledger)) =
                            (s.devices.iter().find(|m| m.id == s.device), cache.ledger(g))
                        {
                            let window = crate::usage::report_day::Window::trailing(day.end);
                            let (usage, mix) = ledger.device_window(window, me.joined);
                            day.device_usage = Some(usage);
                            day.device_tokens = Some(mix);
                        }
                    }
                    day.partial |= missing_scope;
                    Some(day)
                };
                if let Some(current) = rolling(end) {
                    pulse.rolling = Some(current);
                    pulse.previous_rolling = rolling(end - 60);
                }
            }
        }
    }
    if let Some(day) = &mut pulse.day {
        day.rows.retain(|row| local_id(s, row.account).is_some());
    }
    // Never forward an old period indefinitely on heartbeat-only clients.
    if pulse
        .daily
        .as_ref()
        .is_some_and(|d| d.end != crate::usage::report_day::end_at(now()))
    {
        pulse.daily = None;
    }
    for item in [&mut pulse.rolling, &mut pulse.previous_rolling] {
        if item
            .as_ref()
            .is_some_and(|d| d.end > at || at - d.end > 120)
        {
            *item = None;
        }
    }
    fit(pulse, report);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn heartbeat_emits_two_recent_windows_only_from_current_session() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let mut s = super::super::tests::test_local();
        s.device_pass = true;
        let at = now();
        s.devices = serde_json::from_value(json!([{
            "id":s.device,"name":"fixture","primary":true,"joined":at-172800,"seen":at
        }]))
        .unwrap();
        let source = tempfile::tempdir().unwrap();
        let entry = |time: u64| {
            json!({
            "timestamp":chrono::DateTime::from_timestamp(time as i64,0).unwrap().to_rfc3339(),
            "type":"token_usage_record",
            "payload":{"response_id":format!("fixture-{time}"),"usage":{"input_tokens":20,"output_tokens":5}}
        }).to_string()
        };
        std::fs::write(
            source.path().join("rollout-fixture.jsonl"),
            [entry(at - 100000), entry(at - 300)].join("\n"),
        )
        .unwrap();
        *state.usage_cache.lock().unwrap() = Some(crate::usage_commands::Cache::badge_fixture(
            9,
            source.path(),
        ));
        let mut report = DeviceReport::default();
        attach(&state, 9, &s, &DeviceReport::default(), &mut report, true);
        let days = rolling_days(&report).collect::<Vec<_>>();
        assert_eq!(days.len(), 2);
        assert_eq!(days[0].end, days[1].end + 60);
        assert_eq!(days[0].end % 60, 0);
        assert!(daily(&report).is_none());
        for day in days {
            let usage = day.device_usage.unwrap();
            assert_eq!((usage.0, usage.1), (1, 25));
            assert!(day.models.is_empty());
        }
        let mut stale = DeviceReport::default();
        attach(&state, 10, &s, &DeviceReport::default(), &mut stale, true);
        assert_eq!(rolling_days(&stale).count(), 0);
    }

    #[test]
    fn external_test_only_appears_for_assigned_account_and_reporting_actor() {
        use super::super::tests::{fingerprint, subscription_account, test_local};
        let mut s = test_local();
        let a = subscription_account();
        let id = a.info.id;
        let wire = Uuid::new_v4();
        let peer = Uuid::new_v4();
        s.base.insert(id, Portable::local(&a, s.device, None));
        s.wire.insert(id, wire);
        s.distribution = true;
        let mut machine: Machine = serde_json::from_value(
            json!({"id":peer,"name":"external","primary":false,"external":true,"seen":now()}),
        )
        .unwrap();
        let event = Event {
            id: Uuid::new_v4(),
            kind: crate::account_activity::Kind::Fingerprint,
            actor: Some(peer),
            at: now(),
            verdict: Some((&fingerprint(now(), "test-model")).into()),
        };
        let mut forged = event.clone();
        forged.actor = Some(s.device);
        forged.id = Uuid::new_v4();
        let mut report = DeviceReport::default();
        fit(
            Pulse {
                tests: vec![(wire, event.clone()), (wire, forged)],
                ..Default::default()
            },
            &mut report,
        );
        machine.performance = Some(
            seal(
                &s.key,
                &format!("pass/1/{}/{peer}", s.book),
                &serde_json::to_vec(&report).unwrap(),
            )
            .unwrap(),
        );
        s.devices.push(machine);
        let edits = |s: &Local| s.view()["accounts"][id.to_string()]["edits"].clone();
        assert_eq!(edits(&s), json!([]));
        s.grants.insert(peer, vec![wire]);
        assert_eq!(edits(&s), json!([event]));
        s.held.insert(id);
        assert_eq!(edits(&s), json!([]));
    }
    #[test]
    fn populated_pass_hides_peer_details_after_withdrawal_or_role_change() {
        use super::super::tests::{subscription_account, test_local};
        let mut space = test_local();
        let peer = Uuid::new_v4();
        let account = subscription_account();
        let id = account.info.id;
        let wire = Uuid::new_v4();
        space.base.insert(id, Portable::local(&account, peer, None));
        space.wire.insert(id, wire);
        let at = now();
        let days = (11..18).map(|i| json!({"date":format!("2026-12-{i}"),"tokens":123456789,"micros":987654321,"priced":1234,"unpriced":10})).collect::<Vec<_>>();
        let mut report = DeviceReport {
            archive_and_skydive: true,
            usage: Some(
                serde_json::from_value(
                    json!({"days":days,"micros":9999999999u64,"priced":10000,"unpriced":70}),
                )
                .unwrap(),
            ),
            login: Some(DesktopLogin {
                wire,
                group: space.group(&space.base[&id]),
                at,
            }),
            ..Default::default()
        };
        let totals = json!({"requests":769,"tokens":98765432,"micros":217836518,"unpriced":3,"first":at-3600,"last":at});
        let mut row = totals.clone();
        row["account"] = json!(wire);
        row["model"] = json!("gpt-6.2-sol");
        row["effort"] = json!("high");
        let mut day = totals;
        for (k,v) in json!({"date":"2026-12-17","scanned":at,"minutes":32,"accounts":1,"groups":1,"partial":false,"rows":[row]}).as_object().unwrap() {
            day[k] = v.clone();
        }
        let mut switch = Signal::new(Kind::Switch);
        switch.account = Some(wire);
        fit(
            Pulse {
                version: env!("CARGO_PKG_VERSION").into(),
                day: Some(serde_json::from_value(day).unwrap()),
                daily: None,
                rolling: Some(Default::default()),
                previous_rolling: Some(Default::default()),
                signals: vec![switch, Signal::new(Kind::Connected)],
                tests: vec![],
                trimmed: false,
            },
            &mut report,
        );
        let encrypted = seal(
            &space.key,
            &format!("pass/1/{}/{peer}", space.book),
            &serde_json::to_vec(&report).unwrap(),
        )
        .unwrap();
        assert!(encrypted.len() <= 2048);
        let mut machine: Machine =
            serde_json::from_value(json!({"id":peer,"name":"peer","primary":false,"seen":at}))
                .unwrap();
        machine.performance = Some(encrypted);
        space.devices.push(machine);
        let timeline = space.view()["devices"][0]["timeline"].clone();
        assert!(timeline.get("rolling").is_none());
        assert!(timeline.get("previous_rolling").is_none());
        assert_eq!(timeline["day"]["rows"][0]["account"], json!(id));
        assert_eq!(timeline["signals"][0]["account"], json!(id));
        space.held.insert(id);
        let hidden = space.view()["devices"][0]["timeline"].clone();
        assert_eq!(hidden["day"]["rows"], json!([]));
        assert!(!hidden.to_string().contains(&id.to_string()));
        space.held.clear();
        space.private_collisions.insert(id);
        assert_eq!(
            space.view()["devices"][0]["timeline"]["day"]["rows"],
            json!([])
        );
        space.devices.push(
            serde_json::from_value(
                json!({"id":space.device,"name":"self","primary":false,"external":true,"seen":at}),
            )
            .unwrap(),
        );
        assert!(space.view()["devices"][0]["timeline"].is_null());
    }
    #[test]
    fn bounded_pass_roundtrips_without_breaking_badge_or_old_clients() {
        let usage = crate::usage::BadgeUsage::default();
        let mut report = DeviceReport {
            usage: Some(usage.clone()),
            archive_and_skydive: true,
            login: Some(DesktopLogin {
                wire: Uuid::new_v4(),
                group: "a".repeat(64),
                at: now(),
            }),
            ..Default::default()
        };
        assert!(decode(&report).is_none());
        let mut data = Pulse {
            version: "fixture".into(),
            daily: Some(crate::usage::report_day::ClosedDay {
                end: 1798837200,
                scanned: 1798837220,
                models: (0..8)
                    .map(|i| {
                        (
                            format!("gpt-5.{i}"),
                            crate::usage::report_day::Counts(1, 100 + i, 1, 0),
                        )
                    })
                    .collect(),
                hours: Some([0; 24]),
                ..Default::default()
            }),
            signals: (0..24)
                .map(|_| {
                    let mut s = Signal::new(Kind::Switch);
                    s.account = Some(Uuid::new_v4());
                    s
                })
                .collect(),
            ..Default::default()
        };
        let mut rolling = data.daily.clone().unwrap();
        rolling.end += 120;
        rolling.scanned += 120;
        rolling.device_usage = Some(crate::usage::report_day::Counts(12, 1437, 0, 12));
        rolling.device_tokens = Some([184, 1000, 12, 241]);
        rolling.model_cache = rolling
            .models
            .keys()
            .map(|name| (name.clone(), 64))
            .collect();
        let mut prior = rolling.clone();
        prior.end -= 60;
        data.previous_rolling = Some(prior);
        data.rolling = Some(rolling);
        fit(data, &mut report);
        let bytes = serde_json::to_vec(&report).unwrap();
        assert!(seal(&random(), "test", &bytes).unwrap().len() <= 2048);
        assert_eq!(
            serde_json::from_slice::<crate::usage::BadgeUsage>(&bytes).unwrap(),
            usage
        );
        let decoded = decode(&serde_json::from_slice(&bytes).unwrap()).unwrap();
        let rolling = decoded.rolling.as_ref().unwrap();
        assert_eq!(decoded.previous_rolling.as_ref().unwrap().end, 1798837260);
        assert_eq!(rolling.end, 1798837320);
        assert_eq!(rolling.device_usage.unwrap().1, 1437);
        assert_eq!(rolling.model_cache.values().sum::<u64>(), 512);
        assert_eq!(rolling.models.values().map(|c| c.1).sum::<u64>(), 828);
        assert_eq!(
            decoded
                .daily
                .as_ref()
                .unwrap()
                .models
                .values()
                .map(|c| c.1)
                .sum::<u64>(),
            828
        );
        assert!(!decoded.signals.is_empty());
        assert!(decoded.trimmed);
        report.timeline = Some("not-a-frame".into());
        assert!(decode(&report).is_none());
    }
    #[test]
    fn failure_context_is_scoped_and_deduplicated_after_upload() {
        let s = super::super::tests::test_local();
        let mut machine: Machine = serde_json::from_value(
            json!({"id":s.device,"name":"local","primary":true,"seen":now()}),
        )
        .unwrap();
        let stats = RoundStats {
            phase: "pull",
            stage: "httpResponse",
            requests: 2,
            http: Some(503),
            ..Default::default()
        };
        let failure = Signal::failure(
            GATEWAY_FAILED,
            &stats,
            "scheduledSync",
            935,
            Some("network"),
        );
        let live = vec![failure.clone()];
        let mut report = DeviceReport::default();
        let read = |d: &Machine, r: &DeviceReport| view(&s, d, r, &mut BTreeMap::new(), &live);
        let local = read(&machine, &report);
        assert_eq!(local["signals"][0]["diagnosis"]["http"], 503);
        machine.id = Uuid::new_v4();
        assert!(read(&machine, &report).is_null());
        let legacy = serde_json::from_value(json!({
            "kind":"syncError","at":now()-15,"detail":"upload_timeout"
        }))
        .unwrap();
        fit(
            Pulse {
                signals: vec![failure, legacy],
                ..Default::default()
            },
            &mut report,
        );
        let peer = read(&machine, &report);
        assert_eq!(peer["signals"][0], local["signals"][0]);
        assert!(peer["signals"][1]["diagnosis"].is_null());
        machine.id = s.device;
        assert_eq!(read(&machine, &report)["signals"], peer["signals"]);
    }
    #[test]
    fn heartbeat_noise_stays_local_until_three_consecutive_retries() {
        use std::time::{Duration, Instant};
        let journal = Journal::default();
        let id = Uuid::new_v4();
        let timeout = |started| {
            let failure = Signal::failure(
                PULL_TIMEOUT,
                &RoundStats::default(),
                "heartbeat",
                20_000,
                Some("network"),
            );
            journal.observe(2, id, None, Some(failure), Some(started))
        };
        let contact = || journal.observe(2, id, None, None, Some(Instant::now()));
        assert!(timeout(Instant::now()));
        assert!(timeout(Instant::now()));
        assert!(journal.read(2, id).is_empty());
        let stale = Instant::now() - Duration::from_millis(1);
        contact();
        assert!(timeout(stale));
        assert!(timeout(Instant::now()));
        assert!(timeout(Instant::now()));
        assert_eq!(journal.read(2, id)[0].kind, Kind::Connected);
        assert!(!timeout(Instant::now()));
        assert!(!timeout(Instant::now()));
        assert_eq!(journal.read(2, id).len(), 2);
        assert_eq!(journal.read(2, id)[0].kind, Kind::SyncError);
        contact();
        assert_eq!(journal.read(2, id)[0].kind, Kind::Recovered);
        assert!(timeout(Instant::now()));
        let denied = Signal::failure(SUSPENDED, &RoundStats::default(), "heartbeat", 10, None);
        assert!(!journal.observe(2, id, None, Some(denied), Some(Instant::now())));
        assert_eq!(journal.read(2, id)[0].kind, Kind::SyncError);
        // A new unlock has its own streak.
        assert!(timeout(Instant::now()));
        assert!(timeout(Instant::now()));
        let failure = Signal::failure(
            PULL_TIMEOUT,
            &RoundStats::default(),
            "heartbeat",
            20_000,
            Some("network"),
        );
        assert!(journal.observe(3, id, None, Some(failure), Some(Instant::now())));
        assert!(journal.read(3, id).is_empty());
    }
    #[test]
    fn session_scopes_failures_and_never_records_raw_error() {
        let journal = Journal::default();
        let id = Uuid::new_v4();
        for _ in 0..3 {
            let failure = Signal::failure("secret", &RoundStats::default(), "sync", 250, None);
            journal.observe(2, id, None, Some(failure), Some(std::time::Instant::now()));
        }
        journal.observe(2, id, None, None, Some(std::time::Instant::now()));
        let rows = journal.read(2, id);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, Kind::Recovered);
        assert!(!serde_json::to_string(&rows).unwrap().contains("secret"));
        assert!(journal.read(3, id).is_empty());
        assert!(journal.read(2, Uuid::new_v4()).is_empty());
    }
}
