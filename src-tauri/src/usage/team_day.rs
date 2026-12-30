//! Bounded rollup for the reporting device's calendar day. Never serialize
//! request IDs, source paths, conversation text or unassigned charges.
use super::*;

pub(super) fn effort(value: Option<&str>) -> &str {
    match value {
        Some(v @ ("none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")) => v,
        _ => "",
    }
}

#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Totals {
    pub requests: u64,
    pub tokens: u64,
    pub micros: u64,
    pub unpriced: u64,
    pub first: u64,
    pub last: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Bucket {
    pub account: Uuid,
    pub model: String,
    pub effort: String,
    #[serde(flatten)]
    pub totals: Totals,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Day {
    pub date: String,
    pub scanned: u64,
    pub minutes: usize,
    pub accounts: usize,
    pub partial: bool,
    pub groups: usize,
    #[serde(flatten)]
    pub totals: Totals,
    pub rows: Vec<Bucket>,
}

impl Totals {
    fn add(&mut self, r: &Request, at: u64) {
        self.requests += 1;
        self.tokens = self.tokens.saturating_add(r.input).saturating_add(r.output);
        if let Some(cost) = r.estimated_cost {
            self.micros = self.micros.saturating_add((cost * 1e6).round() as u64);
        } else {
            self.unpriced += 1;
        }
        if self.first == 0 || at < self.first {
            self.first = at;
        }
        self.last = self.last.max(at);
    }
}

impl Index {
    pub(crate) fn team_day(
        &self,
        eligible: &BTreeMap<Uuid, (Uuid, u64)>,
        now: DateTime<Local>,
    ) -> Option<Day> {
        let date = now.date_naive();
        let scan = DateTime::from_timestamp_millis(self.scanned_at)?;
        if scan.with_timezone(&Local).date_naive() != date || scan > now {
            return None;
        }
        let mut minutes = HashSet::new();
        let mut accounts = HashSet::new();
        let mut groups = BTreeMap::new();
        let mut totals = Totals::default();
        // Index is deduplicated and newest first. Count distinct minute slots,
        // not wall time between unrelated requests or concurrent sessions.
        for r in self
            .requests
            .iter()
            .take_while(|r| r.time >= self.scanned_at - 2 * 86400000)
        {
            if r.time > self.scanned_at {
                continue;
            }
            let Some(&(wire, since)) = r.account_id.and_then(|id| eligible.get(&id)) else {
                continue;
            };
            let Some(stamp) = DateTime::from_timestamp_millis(r.time) else {
                continue;
            };
            let at = stamp.timestamp().max(0) as u64;
            if at < since || stamp.with_timezone(&Local).date_naive() != date {
                continue;
            }
            accounts.insert(wire);
            minutes.insert(at / 60);
            totals.add(r, at);
            let model = match r.model.as_str() {
                m if m.len() <= 48
                    && (m.starts_with("gpt-")
                        || m.starts_with("codex-")
                        || m.starts_with("o3")
                        || m.starts_with("o4"))
                    && m.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) =>
                {
                    m
                }
                _ => "",
            };
            groups
                .entry((wire, model, effort(Some(&r.effort))))
                .or_insert_with(Totals::default)
                .add(r, at);
        }
        let mut rows = groups
            .into_iter()
            .map(|((account, model, effort), totals)| Bucket {
                account,
                model: model.into(),
                effort: effort.into(),
                totals,
            })
            .collect::<Vec<_>>();
        rows.sort_by_key(|row| std::cmp::Reverse(row.totals.last));
        let groups = rows.len();
        rows.truncate(12);
        Some(Day {
            date: date.to_string(),
            scanned: scan.timestamp() as u64,
            minutes: minutes.len(),
            accounts: accounts.len(),
            partial: self.inaccessible > 0,
            groups,
            totals,
            rows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    #[test]
    fn team_day_excludes_private_old_future_and_unknown_requests() {
        let now = Local.with_ymd_and_hms(2026, 12, 28, 12, 0, 0).unwrap();
        let id = Uuid::new_v4();
        let wire = Uuid::new_v4();
        let allowed = BTreeMap::from([(id, (wire, now.timestamp() as u64 - 300))]);
        let request = |offset: i64, owner| {
            Request::new(
                now.timestamp_millis() + offset * 1000,
                "gpt-6.2-sol".into(),
                owner,
                Tokens {
                    input: 40,
                    cached: 30,
                    output: 10,
                    ..Default::default()
                },
            )
            .with_effort("high")
        };
        let mut unknown = request(-72, Some(id));
        unknown.estimated_cost = None;
        unknown.model = "private/path".into();
        unknown.effort = "private".into();
        let idx = Index {
            scanned_at: now.timestamp_millis(),
            requests: Arc::new(vec![
                request(1, Some(id)),
                request(-1, None),
                request(-2, Some(Uuid::new_v4())),
                request(-3, Some(id)),
                request(-10, Some(id)),
                unknown,
                request(-450, Some(id)),
                request(-86400, Some(id)),
            ]),
            ..Default::default()
        };
        let d = idx.team_day(&allowed, now).unwrap();
        assert_eq!(
            (
                d.accounts,
                d.minutes,
                d.totals.requests,
                d.totals.tokens,
                d.totals.unpriced
            ),
            (1, 2, 3, 150, 1)
        );
        assert_eq!(
            (d.rows[0].account, d.rows[0].effort.as_str()),
            (wire, "high")
        );
        assert!(!serde_json::to_string(&d).unwrap().contains("private"));
        assert!(idx
            .team_day(&allowed, now + chrono::Duration::days(1))
            .is_none());
    }
}
