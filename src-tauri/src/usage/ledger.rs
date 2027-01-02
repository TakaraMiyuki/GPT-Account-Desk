use super::{Identities, Index, ReceiptSummary, Request, Totals};
use crate::vault::UsageCacheKey;
use serde::{Deserialize, Serialize};
use std::{
    collections::{hash_map::Entry, BTreeMap, HashMap},
    path::Path,
};
use uuid::Uuid;

// Keep the original six-field charge readable. Only the encrypted ledger
// holds model names and cache writes, never raw IDs, paths or conversations.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Charge(Option<Uuid>, i64, u64, u64, u64, Option<u128>);

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Detail(String, u64);

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Ledger {
    charges: HashMap<String, Charge>,
    #[serde(default)]
    details: HashMap<String, Detail>,
    // A tentative match never becomes the immutable owner of a charge. Validate
    // it against current, unique weekly evidence on each read, including restores.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    weekly: HashMap<String, (Uuid, u64)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BadgeDay {
    date: String,
    tokens: u64,
    micros: u64,
    priced: u64,
    unpriced: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BadgeUsage {
    micros: u64,
    priced: u64,
    unpriced: u64,
    days: [BadgeDay; 7],
}

impl Ledger {
    pub fn load(key: &UsageCacheKey, path: &Path) -> Result<Self, String> {
        match path.try_exists() {
            Ok(false) => Ok(Self::default()),
            Ok(true) => key
                .read(path)
                .ok_or_else(|| "消费账本无法解密或已损坏，已保留原文件。".into()),
            Err(_) => Err("无法访问消费账本。".into()),
        }
    }

    pub(crate) fn request_times(&self, since: u64) -> BTreeMap<Uuid, Vec<u64>> {
        let mut result = BTreeMap::<Uuid, Vec<u64>>::new();
        for (_, &Charge(owner, ms, ..)) in self.entries() {
            let Some(id) = owner else {
                continue;
            };
            let at = ms.max(0) as u64 / 1000;
            if at >= since {
                result.entry(id).or_default().push(at);
            }
        }
        for times in result.values_mut() {
            times.sort_unstable();
        }
        result
    }

    pub fn ingest(&mut self, index: &Index) -> bool {
        // A persisted analytics index omits deduplication IDs. Only a fresh
        // scan can add charges. Its requests have already been deduplicated.
        if !index.has_event_keys() {
            return false;
        }
        let mut changed = false;
        for request in index.requests.iter() {
            changed |= self.post(request);
        }
        changed
    }

    fn post(&mut self, request: &Request) -> bool {
        let id = data_encoding::BASE64URL_NOPAD.encode(&request.ledger_id);
        let nanos = request
            .estimated_cost
            .map(|cost| (cost * 1_000_000_000.0).round() as u128);
        let changed = self.upsert(
            id.clone(),
            Charge(
                request.account_id.filter(|_| !request.weekly_inferred),
                request.time,
                request.input,
                request.cached_input,
                request.output,
                nanos,
            ),
            Some(Detail(request.model.clone(), request.cache_write)),
        );
        let charge = &self.charges[&id];
        if (charge.1, charge.2, charge.3, charge.4)
            != (
                request.time,
                request.input,
                request.cached_input,
                request.output,
            )
        {
            return changed;
        }
        let proposal = request
            .account_id
            .zip(request.inferred_reset)
            .filter(|_| request.weekly_inferred && charge.0.is_none());
        changed
            | match proposal {
                Some(guess) => self.weekly.insert(id, guess) != Some(guess),
                None => self.weekly.remove(&id).is_some(),
            }
    }

    pub(crate) fn assigned_accounts(&self) -> std::collections::HashSet<Uuid> {
        self.charges
            .values()
            .filter_map(|charge| charge.0)
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.charges.is_empty()
    }

    pub fn merge_backup(&mut self, mut backup: Self) -> bool {
        let mut changed = false;
        for (id, charge) in backup.charges {
            let detail = backup.details.remove(&id);
            if !self.charges.contains_key(&id) && charge.0.is_none() {
                if let Some(guess) = backup.weekly.remove(&id) {
                    self.weekly.insert(id.clone(), guess);
                }
            }
            changed |= self.upsert(id, charge, detail);
        }
        changed
    }

    // Live ingestion and backup imports use the same event identity. Never
    // overwrite confirmed local ownership, quantities, timestamps or prices.
    fn upsert(&mut self, id: String, incoming: Charge, detail: Option<Detail>) -> bool {
        let mut changed = match self.charges.entry(id.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(incoming);
                true
            }
            Entry::Occupied(mut slot) => {
                let Charge(owner, _, input, cached, output, cost) = slot.get_mut();
                let Charge(other, _, new_input, new_cached, new_output, price) = incoming;
                if (*input, *cached, *output) != (new_input, new_cached, new_output) {
                    return false;
                }
                let before = (*owner, *cost);
                *owner = owner.or(other);
                *cost = cost.or(price);
                before != (*owner, *cost)
            }
        };
        if let Some(detail) = detail {
            if let Entry::Vacant(slot) = self.details.entry(id) {
                slot.insert(detail);
                changed = true;
            }
        }
        changed
    }

    // Some recovered history has only second-resolution timestamps. Match
    // these rows one-to-one when original events return. Never coalesce two
    // native events, even if their times and token amounts are identical.
    fn entries(&self) -> impl Iterator<Item = (&String, &Charge)> {
        const LEGACY: &str = "legacy:";
        let signature = |c: &Charge| (c.1.div_euclid(1000), c.2, c.3, c.4);
        let mut pending = BTreeMap::new();
        for (id, charge) in &self.charges {
            if let Some(key) = id.strip_prefix(LEGACY) {
                pending.insert(key, charge);
            }
        }
        if !pending.is_empty() {
            let mut available = HashMap::new();
            for (id, charge) in &self.charges {
                if !id.starts_with(LEGACY) && pending.remove(id.as_str()).is_none() {
                    *available.entry(signature(charge)).or_insert(0usize) += 1;
                }
            }
            pending.retain(|_, charge| {
                !available.get_mut(&signature(charge)).is_some_and(|n| {
                    if *n == 0 {
                        return false;
                    }
                    *n -= 1;
                    true
                })
            });
        }
        self.charges.iter().filter(move |(id, _)| {
            id.strip_prefix(LEGACY)
                .is_none_or(|key| pending.contains_key(key))
        })
    }

    // Never union the live index with the ledger. It has already been posted.
    // Rebuild the same query engine from one canonical row per recorded event.
    fn inferred(&self, id: &str, charge: &Charge, ids: &Identities) -> Option<Uuid> {
        if charge.0.is_some() {
            return None;
        }
        let &(owner, week) = self.weekly.get(id)?;
        let at = u64::try_from(charge.1).ok()? / 1000;
        (week > at && week - at <= 604860 && ids.week_owner(week) == Some(owner)).then_some(owner)
    }
    #[cfg(test)]
    pub fn report_index(&self, live: &Index) -> Index {
        self.report_index_for(live, &Identities::default())
    }
    pub fn report_index_for(&self, live: &Index, ids: &Identities) -> Index {
        let row = |id: &str, charge: &Charge, detail: Option<&Detail>| {
            let Charge(owner, time, input, cached, output, cost) = *charge;
            let guess = self.inferred(id, charge, ids);
            Request {
                effort: String::new(),
                ledger_id: [0; 16],
                time,
                account_id: owner.or(guess),
                weekly_inferred: guess.is_some(),
                inferred_reset: None,
                input,
                cached_input: cached,
                output,
                estimated_cost: cost.map(|n| n as f64 / 1e9),
                model: detail.map_or_else(|| "历史记录（模型未知）".to_owned(), |d| d.0.clone()),
                cache_write: detail.map_or(0, |d| d.1),
            }
        };
        let mut requests: Vec<_> = self
            .entries()
            .map(|(id, c)| row(id, c, self.details.get(id)))
            .collect();
        Index::sort_requests(&mut requests);
        Index {
            requests: std::sync::Arc::new(requests),
            files: live.files,
            inaccessible: live.inaccessible,
            scanned_at: live.scanned_at,
            identities_fingerprint: Default::default(),
            file_cache: Default::default(),
            daily_rollup: Default::default(),
        }
    }

    #[cfg(test)]
    pub fn receipt_summary(&self) -> ReceiptSummary {
        self.receipt_summary_for(&Identities::default())
    }
    pub fn receipt_summary_for(&self, ids: &Identities) -> ReceiptSummary {
        let mut accounts = BTreeMap::<Uuid, Totals>::new();
        let mut unassigned = 0;
        for (key, charge) in self.entries() {
            let Charge(owner, _, input, cached, output, cost) = *charge;
            let guess = self.inferred(key, charge, ids);
            let Some(id) = owner.or(guess) else {
                unassigned += 1;
                continue;
            };
            accounts.entry(id).or_default().merge(&Totals {
                requests: 1,
                weekly_inferred: u64::from(guess.is_some()),
                tokens: input.saturating_add(output),
                input,
                cached_input: cached,
                cost_nanos: cost.unwrap_or_default(),
                priced_requests: u64::from(cost.is_some()),
            });
        }
        ReceiptSummary {
            accounts,
            unassigned,
        }
    }

    // Group by calendar date on the reporting device, including across DST changes.
    pub fn badge_usage(&self, now: chrono::DateTime<chrono::Local>) -> BadgeUsage {
        let first = now.date_naive() - chrono::Duration::days(6);
        let mut stats = BadgeUsage::default();
        for (i, day) in stats.days.iter_mut().enumerate() {
            day.date = (first + chrono::Duration::days(i as i64)).to_string();
        }
        let mut total = 0u128;
        let mut daily = [0u128; 7];
        let until = now.timestamp_millis();
        for (_, &Charge(_, time, input, _, output, cost)) in self.entries() {
            if time > until {
                continue;
            }
            if let Some(nanos) = cost {
                total = total.saturating_add(nanos);
                stats.priced += 1;
            } else {
                stats.unpriced += 1;
            }
            if time < until - 8 * 86_400_000 {
                continue;
            }
            let Some(at) = chrono::DateTime::from_timestamp_millis(time) else {
                continue;
            };
            let offset = (at.with_timezone(&chrono::Local).date_naive() - first).num_days();
            let Some(day) = stats.days.get_mut(offset as usize) else {
                continue;
            };
            day.tokens = day.tokens.saturating_add(input).saturating_add(output);
            if let Some(nanos) = cost {
                let sum = &mut daily[offset as usize];
                *sum = sum.saturating_add(nanos);
                day.priced += 1;
            } else {
                day.unpriced += 1;
            }
        }
        let micros = |nanos: u128| (nanos / 1000).min(u64::MAX as u128) as u64;
        stats.micros = micros(total);
        for (day, nanos) in stats.days.iter_mut().zip(daily) {
            day.micros = micros(nanos);
        }
        stats
    }

    pub fn team_cost_micros(&self, joined: i64) -> u64 {
        let from = joined.saturating_mul(1000);
        let now = chrono::Utc::now().timestamp_millis();
        let nanos = self
            .entries()
            .map(|(_, charge)| charge)
            .filter(|charge| (from..=now).contains(&charge.1))
            .filter_map(|charge| charge.5)
            .fold(0u128, u128::saturating_add);
        (nanos / 1000).min(u64::MAX as u128) as u64
    }

    // Same whole-device scope as the existing badge. No event, owner or model
    // is added to this summary. Never include activity from before joining.
    pub(crate) fn device_period(
        &self,
        end: u64,
        joined: u64,
    ) -> (super::report_day::Counts, [u64; 4]) {
        self.device_window(
            super::report_day::Window {
                end,
                rolling: false,
            },
            joined,
        )
    }

    pub(crate) fn device_window(
        &self,
        window: super::report_day::Window,
        joined: u64,
    ) -> (super::report_day::Counts, [u64; 4]) {
        use super::report_day::Counts;
        let bounds = window.bounds(1000);
        let mut sum = Counts::default();
        let mut mix = [0_u64; 4];
        for (key, c) in self.entries() {
            if c.1 < 0 || !bounds.contains(&(c.1 as u64)) || (c.1 as u64) / 1000 < joined {
                continue;
            }
            let micros = c.5.map_or(0, |n| {
                (n.saturating_add(500) / 1000).min(u64::MAX as u128) as u64
            });
            sum.merge(Counts(
                1,
                c.2.saturating_add(c.4),
                micros,
                u64::from(c.5.is_none()),
            ));
            // Old charges may lack the cache-write field. Their unresolved
            // input stays outside the split, never counted as ordinary input.
            let read = c.3.min(c.2);
            mix[1] = mix[1].saturating_add(read);
            mix[3] = mix[3].saturating_add(c.4);
            if let Some(Detail(_, write)) = self.details.get(key) {
                let write = (*write).min(c.2 - read);
                mix[0] = mix[0].saturating_add(c.2 - read - write);
                mix[2] = mix[2].saturating_add(write);
            }
        }
        (sum, mix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::Vault;

    fn entry(time: i64, cost: Option<f64>) -> Request {
        Request {
            effort: String::new(),
            ledger_id: (time as i128).to_le_bytes(),
            weekly_inferred: false,
            inferred_reset: None,
            time,
            model: "fixture".into(),
            account_id: None,
            input: 111,
            cached_input: 0,
            cache_write: 0,
            output: 22,
            estimated_cost: cost,
        }
    }

    fn posted(rows: &[(i64, Option<Uuid>, Option<f64>)]) -> Ledger {
        let mut ledger = Ledger::default();
        for &(time, owner, cost) in rows {
            let mut req = entry(time, cost);
            req.account_id = owner;
            ledger.post(&req);
        }
        ledger
    }

    #[test]
    fn rolling_device_ledger_uses_exact_millisecond_boundaries() {
        use crate::usage::report_day::{Window, DAY};
        let mut book = Ledger::default();
        let end = 1798888888;
        let hi = (end * 1000) as i64;
        let lo = hi - (DAY * 1000) as i64;
        for t in [lo, lo + 1, hi, hi + 1] {
            book.post(&entry(t, None));
        }
        let (total, mix) = book.device_window(Window::trailing(end), 0);
        assert_eq!(total.0, 2);
        assert_eq!(mix, [222, 0, 0, 44]);
        let (joined, _) = book.device_window(Window::trailing(end), end);
        assert_eq!(joined.0, 1);
    }

    #[test]
    fn device_mix_is_disjoint_and_legacy_input_stays_unclassified() {
        let mut book = Ledger::default();
        let mut r = entry(99000, Some(0.25));
        r.cached_input = 80;
        r.cache_write = 15;
        book.post(&r);
        let (total, mix) = book.device_period(100, 90);
        assert_eq!(total.1, 133);
        assert_eq!(mix, [16, 80, 15, 22]);
        assert_eq!(book.device_period(99, 90).1, [0; 4]);
        book.details.clear();
        assert_eq!(book.device_period(100, 90).1, [0, 80, 0, 22]);
    }

    #[test]
    fn weekly_guesses_are_reversible_across_rescan_and_backup() {
        let mut ids = Identities::default();
        let owner = Uuid::new_v4();
        let peer = Uuid::new_v4();
        let end = 1798837200;
        let time = (end as i64 - 30) * 1000;
        let reset = end + 600;
        ids.add_week(reset, owner);
        let mut ledger = Ledger::default();
        let mut r = entry(time, Some(0.25));
        assert!(ledger.post(&r));
        r.infer(Some((owner, reset)));
        assert!(ledger.post(&r));
        assert!(!ledger.post(&r));
        assert_eq!(ledger.charges.len(), 1);
        assert!(ledger.assigned_accounts().is_empty());
        assert_eq!(
            ledger.receipt_summary_for(&ids).accounts[&owner].weekly_inferred,
            1
        );
        let mut restored = Ledger::default();
        restored
            .merge_backup(serde_json::from_slice(&serde_json::to_vec(&ledger).unwrap()).unwrap());
        let view = restored.report_index_for(&Index::default(), &ids);
        assert!(view.requests[0].weekly_inferred);
        assert_eq!(view.requests[0].account_id, Some(owner));
        assert_eq!(restored.device_period(end, end - 60).0 .1, 133);
        assert_eq!(restored.device_period(end, end - 20).0 .1, 0);
        ids.add_week(reset, peer);
        assert_eq!(restored.receipt_summary_for(&ids).unassigned, 1);
        let mut confirmed = entry(time, Some(0.25));
        confirmed.account_id = Some(peer);
        assert!(restored.post(&confirmed));
        assert!(!restored.post(&r));
        assert_eq!(
            restored.receipt_summary_for(&ids).accounts[&peer].weekly_inferred,
            0
        );
        assert_eq!(restored.device_period(end, end - 60).0 .0, 1);
    }

    #[test]
    fn partial_scan_keeps_old_charges_and_accepts_new_ones() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let log = |n| {
            format!(
                r#"{{"timestamp":"2026-01-01T00:00:00Z","type":"token_usage_record","payload":{{"response_id":"response_{n}","usage":{{"input_tokens":20,"output_tokens":5}}}}}}"#
            )
        };
        let sources = [super::super::Source {
            id: Uuid::new_v4(),
            folder: folder.into(),
            account_id: None,
        }];
        let scan = || Index::scan(&sources, &[], &Default::default());
        let mut ledger = Ledger::default();
        std::fs::write(folder.join("rollout-old.jsonl"), log(1)).unwrap();
        assert!(ledger.ingest(&scan()));
        std::fs::remove_file(folder.join("rollout-old.jsonl")).unwrap();
        std::fs::write(folder.join("rollout-bad.jsonl.zst"), "bad").unwrap();
        std::fs::write(folder.join("rollout-new.jsonl"), log(2)).unwrap();
        let partial = scan();
        assert_eq!(partial.inaccessible, 1);
        assert!(ledger.ingest(&partial));
        assert!(!ledger.ingest(&partial));
        assert_eq!(ledger.entries().count(), 2);
    }

    #[test]
    fn recovered_history_yields_to_original_events_only_once() {
        let mut ledger = Ledger::default();
        let mut req = entry(1234, Some(0.001));
        let exact = data_encoding::BASE64URL_NOPAD.encode(&req.ledger_id);
        for key in [exact.as_str(), "a", "b"] {
            ledger.upsert(
                format!("legacy:{key}"),
                Charge(None, 1000, 111, 0, 22, Some(1_000_000)),
                None,
            );
        }
        let backup = ledger.clone();
        assert_eq!(ledger.receipt_summary().unassigned, 3);
        req.time = 3000;
        ledger.post(&req);
        for time in [1100, 1200] {
            ledger.post(&entry(time, Some(0.001)));
        }
        assert!(!ledger.merge_backup(backup));
        assert_eq!(ledger.receipt_summary().unassigned, 3);
        assert_eq!(ledger.team_cost_micros(0), 3000);
        assert_eq!(ledger.report_index(&Index::default()).requests.len(), 3);
        ledger.post(&entry(1300, Some(0.001)));
        assert_eq!(ledger.receipt_summary().unassigned, 4);
    }

    #[test]
    fn original_six_field_ledger_upgrades_without_reposting() {
        let req = entry(1234, Some(0.001));
        let id = data_encoding::BASE64URL_NOPAD.encode(&req.ledger_id);
        let mut ledger: Ledger = serde_json::from_value(serde_json::json!({
            "charges":{(id):[null,1234,111,0,22,1000000]}
        }))
        .unwrap();
        assert_eq!(
            ledger.report_index(&Index::default()).requests[0].model,
            "历史记录（模型未知）"
        );
        assert!(ledger.post(&req));
        assert!(!ledger.post(&req));
        let report = ledger.report_index(&Index::default());
        assert_eq!(report.requests.len(), 1);
        assert_eq!(report.requests[0].model, "fixture");
        assert!(!ledger.ingest(&report));
    }

    #[test]
    fn badge_distinguishes_lifetime_week_unpriced_and_future() {
        use chrono::{Local, TimeZone};
        let now = Local.with_ymd_and_hms(2026, 12, 17, 12, 0, 0).unwrap();
        let first = Local
            .with_ymd_and_hms(2026, 12, 11, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        let today = now.timestamp_millis();
        let report = posted(&[
            (first - 1, None, Some(0.5)),
            (first, None, Some(0.2)),
            (today - 1, None, None),
            (today, Some(Uuid::new_v4()), Some(0.1)),
            (today + 1, None, Some(9.0)),
        ])
        .badge_usage(now);
        assert_eq!(
            (report.micros, report.priced, report.unpriced),
            (800000, 3, 1)
        );
        assert_eq!(report.days[0].date, "2026-12-11");
        assert_eq!(report.days[0].tokens, 133);
        assert_eq!(report.days[1].tokens, 0);
        assert_eq!(
            (
                report.days[6].tokens,
                report.days[6].micros,
                report.days[6].unpriced
            ),
            (266, 100000, 1)
        );
    }

    #[test]
    fn single_file_backup_restores_on_a_clean_device_and_merges_under_a_different_key() {
        let source_dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let source_path = source_dir.path().join("accounts.vault");
        let dest = target_dir.path().join("accounts.vault");
        let portable = target_dir.path().join("transfer.vault");
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let src = Vault::new("synthetic-source").unwrap();
        let history = posted(&[
            (1, Some(b), Some(9.)),
            (2, Some(a), Some(0.02)),
            (3, Some(a), Some(0.03)),
        ]);
        let (key, path) = src.ledger_store(&source_path).unwrap();
        key.write(&path, &history).unwrap();
        src.export_backup(&source_path, &portable).unwrap();
        assert!(src.export_backup(&source_path, &path).is_err());
        drop(source_dir);
        let (mut incoming, records) = Vault::open_backup(&portable, "synthetic-source").unwrap();
        assert!(history == records);
        let clean_dir = tempfile::tempdir().unwrap();
        let clean = clean_dir.path().join("accounts.vault");
        let book = std::mem::take(&mut incoming.book);
        incoming
            .restore_book(&clean, book, records.clone())
            .unwrap();
        let reopened = Vault::from_file(&clean, "synthetic-source").unwrap();
        let (key, file) = reopened.ledger_store(&clean).unwrap();
        assert!(Ledger::load(&key, &file).unwrap() == history);

        let mut local = Vault::new("synthetic-target").unwrap();
        let original = posted(&[
            (1, Some(a), Some(0.01)),
            (2, None, None),
            (4, Some(b), Some(0.04)),
        ]);
        let (key, file) = local.ledger_store(&dest).unwrap();
        key.write(&file, &original).unwrap();
        local
            .restore_book(&dest, Default::default(), records.clone())
            .unwrap();
        let mut local = Vault::from_file(&dest, "synthetic-target").unwrap();
        let (key, file) = local.ledger_store(&dest).unwrap();
        let merged = Ledger::load(&key, &file).unwrap();
        assert_eq!(merged.charges.len(), 4);
        let report = merged.receipt_summary();
        assert_eq!(report.accounts[&a].cost_nanos, 60_000_000);
        assert_eq!(report.accounts[&b].cost_nanos, 40_000_000);
        assert_eq!(report.unassigned, 0);
        let before = std::fs::read(&file).unwrap();
        local
            .restore_book(&dest, Default::default(), records)
            .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), before);
        let legacy = target_dir.path().join("legacy.vault");
        src.write(&legacy, &src.book).unwrap();
        let (old, empty) = Vault::open_backup(&legacy, "synthetic-source").unwrap();
        assert!(empty.is_empty());
        local.restore_book(&dest, old.book, empty).unwrap();
        assert_eq!(local.ledger_store(&dest).unwrap().1, file);
        assert_eq!(std::fs::read(&file).unwrap(), before);

        let mut damaged = std::fs::read(&portable).unwrap();
        *damaged.last_mut().unwrap() ^= 1;
        std::fs::write(&portable, damaged).unwrap();
        assert!(Vault::open_backup(&portable, "synthetic-source").is_err());
    }

    #[test]
    fn failed_restore_does_not_switch_the_live_ledger_or_overwrite_corrupt_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault = Vault::new("synthetic-rollback").unwrap();
        let blocked = dir.path().join("directory.vault");
        std::fs::create_dir(&blocked).unwrap();
        let before = posted(&[(1, None, Some(0.01))]);
        let extra = posted(&[(2, None, Some(0.02))]);
        let (key, path) = vault.ledger_store(&blocked).unwrap();
        key.write(&path, &before).unwrap();
        assert!(vault
            .restore_book(&blocked, Default::default(), extra.clone())
            .is_err());
        assert_eq!(vault.ledger_store(&blocked).unwrap().1, path);
        assert!(Ledger::load(&key, &path).unwrap() == before);
        let target = dir.path().join("accounts.vault");
        vault.write(&target, &vault.book).unwrap();
        let original = std::fs::read(&target).unwrap();
        std::fs::write(&path, b"corrupt").unwrap();
        assert!(vault
            .restore_book(&target, Default::default(), extra)
            .is_err());
        assert_eq!(std::fs::read(&target).unwrap(), original);
        assert_eq!(std::fs::read(path).unwrap(), b"corrupt");
    }

    #[test]
    fn team_estimate_only_aggregates_post_join_usage() {
        let joined = chrono::Utc::now().timestamp() - 60;
        let mut ledger = Ledger::default();
        for (offset, cost) in [
            (-1, Some(100.0)),
            (0, Some(0.001)),
            (30_000, Some(0.008)),
            (40_000, None),
            (600_000, Some(100.0)),
        ] {
            assert!(ledger.post(&entry(joined * 1000 + offset, cost)));
        }
        assert_eq!(ledger.team_cost_micros(joined), 9000);
        assert_eq!(ledger.team_cost_micros(joined + 1), 8000);
    }

    #[test]
    fn unknown_owner_and_price_resolve_once_without_reposting() {
        let mut ledger = Ledger::default();
        let mut req = entry(10, None);
        let id = Uuid::new_v4();
        assert!(ledger.post(&req));
        assert_eq!(ledger.receipt_summary().unassigned, 1);
        req.account_id = Some(id);
        assert!(ledger.post(&req));
        assert_eq!(ledger.receipt_summary().accounts[&id].priced_requests, 0);
        req.estimated_cost = Some(0.001);
        assert!(ledger.post(&req));
        req.account_id = Some(Uuid::new_v4());
        req.estimated_cost = Some(0.002);
        assert!(!ledger.post(&req));
        let summary = ledger.receipt_summary();
        assert_eq!(summary.unassigned, 0);
        assert_eq!(summary.accounts.len(), 1);
        assert_eq!(summary.accounts[&id].cost_nanos, 1_000_000);
        assert_eq!(summary.accounts[&id].tokens, 133);
    }

    #[test]
    fn encrypted_ledger_survives_index_loss_and_refuses_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new("example-passphrase").unwrap();
        let (key, path) = vault.ledger_store(&dir.path().join("book")).unwrap();
        let mut ledger = Ledger::load(&key, &path).unwrap();
        let mut req = entry(10, Some(0.001));
        let id = Uuid::new_v4();
        req.account_id = Some(id);
        assert!(ledger.post(&req));
        key.write(&path, &ledger).unwrap();
        assert!(vault.usage_cache_key().read::<Ledger>(&path).is_none());
        let mut loaded = Ledger::load(&key, &path).unwrap();
        assert!(!loaded.post(&req));
        assert_eq!(loaded.receipt_summary().accounts[&id].tokens, 133);
        std::fs::write(&path, b"invalid").unwrap();
        assert!(Ledger::load(&key, &path).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"invalid");
    }
}
