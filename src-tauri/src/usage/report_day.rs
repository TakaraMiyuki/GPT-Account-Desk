//! Closed 05:00 statements and trailing 24-hour reports. Independent of host time zone.
//! No account keys, names, raw event fields or individual timestamps travel with this rollup.
use super::*;

pub(crate) const DAY: u64 = 86400;

#[derive(Clone, Copy)]
pub(crate) struct Window {
    pub end: u64,
    pub rolling: bool,
}

impl Window {
    pub fn closed(at: u64) -> Self {
        Self {
            end: end_at(at),
            rolling: false,
        }
    }
    pub fn trailing(end: u64) -> Self {
        Self { end, rolling: true }
    }
    // Convert GO's (start,end] to a half-open range at the source precision.
    // Moving a boundary by a whole second would discard fractional requests.
    pub fn bounds(self, units: u64) -> std::ops::Range<u64> {
        let shift = u64::from(self.rolling);
        self.end.saturating_sub(DAY) * units + shift..self.end * units + shift
    }
}

pub(crate) fn end_at(now: u64) -> u64 {
    // 05:00 in Beijing is 21:00 UTC on the preceding date.
    let offset = 21 * 3600;
    now.saturating_sub(offset) / DAY * DAY + offset
}

// Only public model identifiers. Never pass through an arbitrary custom endpoint or alias.
// Recheck on receipt as the sender may have a newer/different list.
pub(crate) fn public_model(name: &str) -> &str {
    if estimate(name, Tokens::default()).is_some()
        || matches!(
            name,
            "gpt-5"
                | "gpt-5-mini"
                | "gpt-5-nano"
                | "gpt-5-codex"
                | "gpt-5.1"
                | "gpt-5.1-codex"
                | "gpt-5.1-codex-max"
                | "gpt-5.1-codex-mini"
                | "gpt-5.2"
                | "gpt-5.2-codex"
                | "gpt-5.3-codex"
                | "gpt-5.3-codex-spark"
                | "gpt-5.4"
                | "gpt-5.4-mini"
                | "gpt-5.4-nano"
                | "gpt-5.5"
                | "gpt-4.1"
                | "gpt-4o"
                | "o3"
                | "o3-mini"
                | "o4-mini"
        )
    {
        name
    } else {
        "other"
    }
}

// Compact on the wire to stay within the original encrypted pass limit.
// Requests, input + output tokens, estimated USD millionths, unpriced requests.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Counts(pub u64, pub u64, pub u64, pub u64);

impl Counts {
    pub fn merge(&mut self, rhs: Self) {
        self.0 = self.0.saturating_add(rhs.0);
        self.1 = self.1.saturating_add(rhs.1);
        self.2 = self.2.saturating_add(rhs.2);
        self.3 = self.3.saturating_add(rhs.3);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ClosedDay {
    pub end: u64,
    pub scanned: u64,
    pub partial: bool,
    pub models: BTreeMap<String, Counts>,
    // Keep the four-field Counts tuple readable by older clients. An absent
    // entry means the cache read count is unknown, not zero.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_cache: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<[u64; 24]>,
    #[serde(default)]
    pub folded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_usage: Option<Counts>,
    // Whole-device token mix only. Older badges omit it. The four disjoint
    // counters are ordinary input, cache read, cache write and output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_tokens: Option<[u64; 4]>,
    #[serde(default, skip_serializing_if = "zero")]
    pub weekly_inferred: u64,
}

fn zero(n: &u64) -> bool {
    *n == 0
}

impl ClosedDay {
    // Fold the smallest model into other, preserving every request, token and cent.
    pub fn fold(&mut self) -> bool {
        let Some(name) = self
            .models
            .iter()
            .filter(|(name, _)| name.as_str() != "other")
            .min_by_key(|(_, c)| c.1)
            .map(|(name, _)| name.clone())
        else {
            return false;
        };
        let removed = self.models.remove(&name).unwrap();
        let had_other = self.models.contains_key("other");
        let other = self
            .model_cache
            .remove("other")
            .or((!had_other).then_some(0));
        if let (Some(other), Some(read)) = (other, self.model_cache.remove(&name)) {
            self.model_cache
                .insert("other".into(), other.saturating_add(read));
        }
        self.models
            .entry("other".into())
            .or_default()
            .merge(removed);
        self.folded = true;
        true
    }
}

impl Index {
    // Local-only reconciliation. No request or account identifiers leave this function.
    pub(crate) fn check_period(
        &self,
        start: u64,
        end: u64,
        eligible: &BTreeMap<Uuid, (Uuid, u64)>,
        shared: &HashSet<Uuid>,
        joined: u64,
    ) -> Value {
        let mut totals = BTreeMap::<&str, (u64, u64)>::new();
        let mut models = BTreeMap::<&str, (u64, u64)>::new();
        for r in self.requests.iter() {
            let at = r.time.div_euclid(1000);
            if at < start as i64 || at >= end as i64 {
                continue;
            }
            let key = match r.account_id {
                None => "unassigned",
                Some(id) if !shared.contains(&id) => "outsideTeam",
                Some(id) => match eligible.get(&id) {
                    None => "unconfirmed",
                    Some(_) if (at as u64) < joined => "beforeJoin",
                    Some((_, since)) if (at as u64) < *since => "beforeShare",
                    Some(_) if r.weekly_inferred => "weeklyInferred",
                    Some(_) => "included",
                },
            };
            let amount = r.input.saturating_add(r.output);
            for row in [
                totals.entry(key).or_default(),
                models.entry(public_model(&r.model)).or_default(),
            ] {
                row.0 += 1;
                row.1 = row.1.saturating_add(amount);
            }
        }
        serde_json::json!({"counts":totals,"models":models,"scanned":self.scanned_at / 1000,"inaccessible":self.inaccessible})
    }

    pub(crate) fn closed_day(
        &self,
        eligible: &BTreeMap<Uuid, (Uuid, u64)>,
        now: u64,
    ) -> Option<ClosedDay> {
        self.window_day(eligible, now, Window::closed(now))
    }

    pub(crate) fn scan_second(&self) -> Option<u64> {
        Some(u64::try_from(self.scanned_at).ok()? / 1000)
    }

    pub(crate) fn window_day(
        &self,
        eligible: &BTreeMap<Uuid, (Uuid, u64)>,
        now: u64,
        window: Window,
    ) -> Option<ClosedDay> {
        let end = window.end;
        end.checked_sub(DAY)?;
        let bounds = window.bounds(1000);
        let scanned = u64::try_from(self.scanned_at).ok()? / 1000;
        if scanned < end || scanned > now {
            return None;
        }
        let mut result = ClosedDay {
            end,
            scanned,
            partial: self.inaccessible > 0,
            ..Default::default()
        };
        let mut hours = [0_u64; 24];
        // The index is deduplicated and sorted newest first. Do not use day.rows
        // here: it is both calendar-day scoped and truncated for the timeline UI.
        for r in self
            .requests
            .iter()
            .take_while(|r| r.time >= bounds.start as i64)
        {
            let at = r.time as u64 / 1000;
            if r.time >= bounds.end as i64
                || !r
                    .account_id
                    .and_then(|id| eligible.get(&id))
                    .is_some_and(|(_, since)| at >= *since)
            {
                continue;
            }
            let tokens = r.input.saturating_add(r.output);
            result.weekly_inferred += u64::from(r.weekly_inferred);
            let hour = &mut hours[((r.time as u64 - bounds.start) / 3_600_000) as usize];
            *hour = hour.saturating_add(tokens);
            let amount = Counts(
                1,
                tokens,
                r.estimated_cost.map_or(0, |n| (n * 1e6).round() as u64),
                u64::from(r.estimated_cost.is_none()),
            );
            let model = public_model(&r.model);
            result.models.entry(model.into()).or_default().merge(amount);
            if window.rolling {
                let read = result.model_cache.entry(model.into()).or_default();
                *read = read.saturating_add(r.cached_input.min(r.input));
            }
        }
        result.hours = Some(hours);
        while result.models.len() > 8 {
            result.fold();
        }
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_midnight_and_team_visibility() {
        let end = DateTime::parse_from_rfc3339("2027-01-02T05:00:00+08:00")
            .unwrap()
            .timestamp() as u64;
        let start = end - DAY;
        assert_eq!(end_at(end - 1), start);
        assert_eq!(end_at(end), end);
        assert_eq!(end_at(end + DAY - 1), end);
        let id = Uuid::new_v4();
        let later = Uuid::new_v4();
        let eligible = BTreeMap::from([(id, (id, start)), (later, (later, end - 1))]);
        let mk = |at, owner, name: &str| {
            Request::new(
                at,
                name.into(),
                owner,
                Tokens {
                    input: 80,
                    cached: 60,
                    output: 20,
                    ..Default::default()
                },
            )
        };
        let last = (end * 1000) as i64;
        let first = (start * 1000) as i64;
        let mut requests = vec![
            mk(last, Some(id), "gpt-5.6"),
            mk(last - 1, Some(id), "gpt-6.2-sol"),
            mk(last - 2000, Some(later), "gpt-5.6"),
            mk(last - 3000, None, "gpt-5.6"),
            mk(last - 4000, Some(Uuid::new_v4()), "gpt-5.6"),
            mk(last - 5 * 3600000, Some(id), "gpt-private-customer"),
            mk(first, Some(id), "gpt-5.6"),
            mk(first - 1, Some(id), "gpt-5.6"),
        ];
        requests.extend((0..16).map(|i| mk(first + 1000 * i + 500, Some(id), "gpt-5.6")));
        requests.sort_by_key(|r| std::cmp::Reverse(r.time));
        let mut idx = Index {
            scanned_at: last - 1,
            requests: Arc::new(requests),
            ..Default::default()
        };
        assert!(idx.closed_day(&eligible, end).is_none());
        idx.scanned_at = last;
        let mut rolling = idx
            .window_day(&eligible, end, Window::trailing(end))
            .unwrap();
        // Exact start is excluded, sub-second data after it and exact end are included.
        assert_eq!(rolling.hours.unwrap()[0], 1600);
        assert_eq!(rolling.hours.unwrap()[23], 200);
        assert_eq!(rolling.hours.unwrap()[18], 100);
        assert_eq!(rolling.model_cache["gpt-5.6"], 17 * 60);
        assert_eq!(rolling.model_cache["gpt-6.2-sol"], 60);
        while rolling.fold() {}
        assert_eq!(
            rolling.model_cache,
            BTreeMap::from([("other".into(), 19 * 60)])
        );
        let off_hour = idx
            .window_day(&eligible, end, Window::trailing(end - 123))
            .unwrap();
        // The shifted window now contains first - 1 ms, but sharing had not begun yet.
        assert_eq!(off_hour.hours.unwrap()[0], 1700);
        let mut shared_earlier = eligible.clone();
        shared_earlier.insert(id, (id, start - 1));
        let earlier = idx
            .window_day(&shared_earlier, end, Window::trailing(end - 123))
            .unwrap();
        assert_eq!(earlier.hours.unwrap()[0], 1800);
        assert_eq!(off_hour.hours.unwrap()[23], 0);
        assert!(idx
            .window_day(&eligible, end + 1, Window::trailing(end + 1))
            .is_none());
        let mut d = idx.closed_day(&eligible, end).unwrap();
        assert!(d.model_cache.is_empty());
        let summary = idx.check_period(start, end, &eligible, &HashSet::from([id, later]), start);
        assert_eq!(summary["counts"]["included"], serde_json::json!([19, 1900]));
        assert_eq!(
            summary["counts"]["beforeShare"],
            serde_json::json!([1, 100])
        );
        assert_eq!(summary["counts"]["unassigned"], serde_json::json!([1, 100]));
        assert_eq!(
            summary["counts"]["outsideTeam"],
            serde_json::json!([1, 100])
        );
        assert!(!summary.to_string().contains("private"));
        assert_eq!(d.models["gpt-5.6"].0, 17);
        assert_eq!(d.models["gpt-6.2-sol"].1, 100);
        assert_eq!(d.models["other"], Counts(1, 100, 0, 1));
        let h = d.hours.unwrap();
        assert_eq!((h[0], h[19], h[23]), (1700, 100, 100));
        let out = serde_json::to_string(&d).unwrap();
        assert!(!out.contains("private") && !out.contains(&id.to_string()));
        while d.fold() {}
        assert_eq!(d.models["other"].0, 19);
        assert_eq!(d.models["other"].1, 1900);
        assert_eq!(d.models["other"].3, 1);
    }
}
