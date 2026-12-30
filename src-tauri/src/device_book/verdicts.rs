//! Keep the legacy event shape intact for delta digests. Older clients retain
//! opaque Portable extensions when editing a row, including this bounded index.
use super::*;
use crate::account_activity::Kind;

const KEY: &str = "fingerprintResults";

impl Portable {
    // Older local books recorded event IDs separately from their last 50
    // tests. Only the original device can repair one of its own shared events.
    pub(super) fn merge_local_history(&mut self, device: Uuid, a: &Account, events: &[Event]) {
        self.merge_history(
            events
                .iter()
                .filter(|e| e.actor == Some(device))
                .cloned()
                .map(|mut e| {
                    if e.kind == Kind::Fingerprint
                        && e.verdict.is_none()
                        && !events.iter().any(|other| {
                            other.kind == Kind::Fingerprint && other.at == e.at && other.id != e.id
                        })
                    {
                        let mut matches = a
                            .fingerprint_history
                            .iter()
                            .filter(|fp| fp.detected_at == e.at);
                        if let (Some(record), None) = (matches.next(), matches.next()) {
                            e.verdict = Some(record.into());
                        }
                    }
                    e
                }),
        );
    }
    pub(super) fn visible_history(&self, held: bool, more: Vec<Event>) -> Vec<Event> {
        if held {
            return vec![];
        }
        let mut events = self.history();
        combine(&mut events, more, 64);
        events
            .into_iter()
            .rev()
            .filter(|e| e.actor.is_some())
            .collect()
    }
    pub(super) fn history(&self) -> Vec<Event> {
        let mut events = self.events.clone();
        let mut latest = self.info.team_fingerprint.as_ref();
        if let Some(record) = latest {
            if events
                .iter()
                .filter(|e| e.kind == Kind::Fingerprint && e.at == record.detected_at)
                .count()
                != 1
            {
                latest = None;
            }
        }
        for event in events.iter_mut().filter(|e| e.kind == Kind::Fingerprint) {
            event.verdict = self
                .extensions
                .get(KEY)
                .and_then(|values| values.get(event.id.to_string()))
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .or_else(|| latest.filter(|r| r.detected_at == event.at).map(Into::into));
        }
        events
    }
    pub(super) fn merge_history(&mut self, events: impl IntoIterator<Item = Event>) {
        let mut rows = self.history();
        combine(&mut rows, events, 64);
        let mut values = serde_json::Map::new();
        for event in &mut rows {
            if let Some(verdict) = event.verdict.take() {
                values.insert(event.id.to_string(), json!(verdict));
            }
        }
        self.events = rows;
        if values.is_empty() {
            self.extensions.remove(KEY);
        } else {
            self.extensions
                .insert(KEY.to_owned(), Value::Object(values));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{subscription_account, test_local};
    use super::*;
    #[test]
    fn legacy_repair_requires_local_actor_and_unambiguous_snapshot() {
        let mut a = subscription_account();
        let device = Uuid::new_v4();
        let mut row = Portable::local(&a, device, None);
        let event = Event {
            id: Uuid::new_v4(),
            at: 123,
            actor: Some(device),
            kind: Kind::Fingerprint,
            verdict: None,
        };
        a.fingerprint_history
            .push(super::super::tests::fingerprint(123, "old"));
        row.merge_local_history(Uuid::new_v4(), &a, std::slice::from_ref(&event));
        assert!(row.history().is_empty());
        a.fingerprint_history
            .push(super::super::tests::fingerprint(123, "ambiguous"));
        row.merge_local_history(device, &a, std::slice::from_ref(&event));
        assert!(row.history()[0].verdict.is_none());
        a.fingerprint_history.pop();
        row.merge_local_history(device, &a, &[event]);
        assert_eq!(
            row.history()[0].verdict,
            Some((&a.fingerprint_history[0]).into())
        );
    }
    #[test]
    fn same_second_tests_are_bound_to_event_ids_across_devices_and_legacy_writes() {
        let mut space = test_local();
        let a = subscription_account();
        let id = a.info.id;
        let base = space.portable(&a, None);
        space.base.insert(id, base.clone());
        let event = |actor, label| Event {
            id: Uuid::new_v4(),
            at: 123,
            actor: Some(actor),
            kind: Kind::Fingerprint,
            verdict: Some((&super::super::tests::fingerprint(123, label)).into()),
        };
        let one = event(space.device, "model-one");
        let two = event(Uuid::new_v4(), "model-two");
        let mut mine = base.clone();
        let mut other = base;
        mine.merge_history([one.clone()]);
        other.merge_history([two.clone()]);
        let merged = merge(
            &space,
            &BTreeMap::from([(id, mine)]),
            &BTreeMap::from([(id, other)]),
            &HashSet::new(),
        )
        .unwrap();
        let wire = json!(merged.shared[&id]);
        assert!(wire["events"][0].get("verdict").is_none());
        let mut legacy: Portable = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(wire, json!(legacy));
        let mut duplicate = one.clone();
        duplicate.verdict = None;
        legacy.merge_history([duplicate]);
        let rows = legacy.history();
        assert_eq!(rows.len(), 2);
        assert!(rows.contains(&one) && rows.contains(&two));
        assert!(!wire[KEY].to_string().contains("reason"));
    }
}
