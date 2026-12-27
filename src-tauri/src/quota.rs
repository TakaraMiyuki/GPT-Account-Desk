use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum QuotaStatus {
    Available,
    LimitReached,
    WorkspaceLimited,
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    pub used_percent: f64,
    pub duration_minutes: Option<u32>,
    pub resets_at: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    // Team deltas compare serialized bytes. Keep this extension first and
    // preserve its original key order and number representations verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skydive: Option<Box<serde_json::value::RawValue>>,
    pub windows: Vec<QuotaWindow>,
    pub reset_cards: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cards_checked_at: Option<u64>,
    pub next_card_expiry: Option<u64>,
    #[serde(default)]
    pub card_expiries: Vec<u64>,
    pub status: QuotaStatus,
}

impl Quota {
    pub(crate) fn retain_card_inventory(
        &mut self,
        at: u64,
        previous: &Self,
        previous_at: u64,
    ) -> bool {
        let previous_at = previous.cards_checked_at.unwrap_or(previous_at);
        if previous.reset_cards.is_some()
            && (self.reset_cards.is_none() || self.cards_checked_at.unwrap_or(at) < previous_at)
        {
            self.reset_cards = previous.reset_cards;
            self.cards_checked_at = Some(previous_at);
            self.next_card_expiry = previous.next_card_expiry;
            self.card_expiries.clone_from(&previous.card_expiries);
            return true;
        }
        false
    }
}

// Timestamp, window percentages used, and window reset timestamps.
#[derive(Clone, Deserialize, Serialize)]
pub struct QuotaSample(pub u64, pub f64, pub Option<u64>, pub f64, pub Option<u64>);

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaConsumption {
    pub since: Option<u64>,
    pub short: Option<f64>,
    pub week: Option<f64>,
}

impl QuotaConsumption {
    pub fn fill_missing(&mut self, sample: &QuotaSample) {
        let current = |used, reset: Option<u64>| reset.filter(|at| *at > sample.0).map(|_| used);
        if self.short.is_none() {
            self.short = current(sample.1, sample.2);
        }
        if self.week.is_none() {
            self.week = current(sample.3, sample.4);
        }
        if self.short.is_some() || self.week.is_some() {
            self.since.get_or_insert(sample.0);
        }
    }

    pub fn from_history(history: &[QuotaSample], last: Option<&QuotaSample>) -> Self {
        let mut total = Self::default();
        let mut samples = history.iter().chain(last);
        if let Some(mut previous) = samples.next() {
            for sample in samples {
                total.record(previous, sample);
                previous = sample;
            }
        }
        total
    }

    pub fn record(&mut self, before: &QuotaSample, after: &QuotaSample) {
        if before.0 > after.0 {
            return;
        }
        let delta = |old, reset, used, next_reset| {
            let reset = reset?;
            let next_reset = next_reset?;
            // Timestamps have second precision. Only a positive change in
            // the same active window is meaningful when the times tie.
            if before.0 == after.0 && (reset != next_reset || used <= old) {
                return None;
            }
            if reset == next_reset && after.0 < reset && used >= old {
                Some(used - old)
            } else if before.0 < reset && reset <= after.0 && after.0 < next_reset {
                Some(used)
            } else {
                None
            }
        };
        let short = delta(before.1, before.2, after.1, after.2);
        let week = delta(before.3, before.4, after.3, after.4);
        if short.is_some() || week.is_some() {
            self.since.get_or_insert(before.0);
        }
        if let Some(used) = short {
            self.short = Some(self.short.unwrap_or_default() + used);
        }
        if let Some(used) = week {
            self.week = Some(self.week.unwrap_or_default() + used);
        }
    }
}

fn window_sample(
    observation: &crate::model::Observation,
    require_both: bool,
) -> Option<QuotaSample> {
    let at = observation.online_verified_at?;
    let quota = observation.quota.as_ref()?;
    if !matches!(
        quota.status,
        QuotaStatus::Available | QuotaStatus::LimitReached
    ) {
        return None;
    }
    let short = quota
        .windows
        .iter()
        .find(|window| window.duration_minutes == Some(300));
    let week = quota
        .windows
        .iter()
        .find(|window| window.duration_minutes == Some(10_080));
    if (require_both && (short.is_none() || week.is_none())) || (short.is_none() && week.is_none())
    {
        return None;
    }
    Some(QuotaSample(
        at,
        short.map_or(0.0, |window| window.used_percent),
        short.and_then(|window| window.resets_at),
        week.map_or(0.0, |window| window.used_percent),
        week.and_then(|window| window.resets_at),
    ))
}

pub fn sample(observation: &crate::model::Observation) -> Option<QuotaSample> {
    // Managed history also contributes reset pairs for local log attribution.
    if observation.identity_unverified
        || !matches!(observation.state, crate::model::ConnectionState::Connected)
    {
        return None;
    }
    window_sample(observation, true)
}

pub fn usage_sample(observation: &crate::model::Observation) -> Option<QuotaSample> {
    // Failed refreshes can retain the last verified quota and its original timestamp.
    window_sample(observation, false)
}

pub struct QuotaReport {
    pub plan: Option<String>,
    pub quota: Quota,
}

pub fn reported_plan(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|plan| {
            !plan.is_empty() && !plan.eq_ignore_ascii_case("unknown") && plan.len() <= 60
        })
        .map(str::to_owned)
}

fn window(value: &Value) -> Option<QuotaWindow> {
    let used_percent = value["usedPercent"]
        .as_f64()
        .filter(|percent| *percent >= 0.0)?;
    Some(QuotaWindow {
        used_percent: used_percent.min(100.0),
        duration_minutes: value["windowDurationMins"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n != 0),
        resets_at: timestamp(&value["resetsAt"]),
    })
}

fn timestamp(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| (1..=253_402_300_799).contains(n))
}

// The compatibility bucket can describe another model. Only compare two
// explicitly identified Codex windows with the same duration and reset.
pub fn contradictory_empty_usage(response: &Value) -> bool {
    let main = &response["rateLimitsByLimitId"]["codex"];
    let other = &response["rateLimits"];
    if !other["limitId"]
        .as_str()
        .is_some_and(|v| v.eq_ignore_ascii_case("codex"))
    {
        return false;
    }
    let windows = |v: &Value| {
        [window(&v["primary"]), window(&v["secondary"])]
            .into_iter()
            .flatten()
    };
    let current = windows(main).collect::<Vec<_>>();
    !current.is_empty()
        && current.iter().all(|w| w.used_percent == 0.)
        && windows(other).any(|w| {
            w.used_percent > 0.
                && w.resets_at.is_some()
                && w.duration_minutes.is_some()
                && current
                    .iter()
                    .any(|c| c.duration_minutes == w.duration_minutes && c.resets_at == w.resets_at)
        })
}

pub fn read(response: &Value) -> Option<QuotaReport> {
    let main = &response["rateLimitsByLimitId"]["codex"];
    let fallback = &response["rateLimits"];
    let empty_main = main.is_object()
        && window(&main["primary"]).is_none()
        && window(&main["secondary"]).is_none()
        && main["rateLimitReachedType"].is_null()
        && main["spendControlReached"] != true;
    let explicit_fallback = fallback["limitId"]
        .as_str()
        .is_some_and(|v| v.eq_ignore_ascii_case("codex"))
        && (window(&fallback["primary"]).is_some() || window(&fallback["secondary"]).is_some());
    let bucket = if main.is_object() && !(empty_main && explicit_fallback) {
        main
    } else if fallback.is_object()
        && fallback["limitId"]
            .as_str()
            .is_none_or(|id| id.eq_ignore_ascii_case("codex"))
    {
        fallback
    } else {
        return None;
    };
    let mut windows: Vec<_> = [window(&bucket["primary"]), window(&bucket["secondary"])]
        .into_iter()
        .flatten()
        .collect();
    if windows.iter().all(|entry| entry.duration_minutes.is_some()) {
        windows.sort_by_key(|entry| entry.duration_minutes);
    }

    let credits = &bucket["credits"];
    let extra_credits = credits["hasCredits"] == true || credits["unlimited"] == true;
    let reached = bucket["rateLimitReachedType"]
        .as_str()
        .filter(|kind| !kind.is_empty());
    let status = match reached {
        Some(
            "workspace_owner_credits_depleted"
            | "workspace_member_credits_depleted"
            | "workspace_owner_usage_limit_reached"
            | "workspace_member_usage_limit_reached",
        ) => QuotaStatus::WorkspaceLimited,
        _ if bucket["spendControlReached"] == true => QuotaStatus::WorkspaceLimited,
        Some("rate_limit_reached") => QuotaStatus::LimitReached,
        Some(_) => QuotaStatus::Unknown,
        None if extra_credits => QuotaStatus::Available,
        None if windows.iter().any(|entry| entry.used_percent >= 100.0) => {
            QuotaStatus::LimitReached
        }
        None if !windows.is_empty() => QuotaStatus::Available,
        None => QuotaStatus::Unknown,
    };

    let cards = &response["rateLimitResetCredits"];
    let reset_cards = cards["availableCount"]
        .as_u64()
        .and_then(|count| u32::try_from(count).ok());
    let mut card_expiries: Vec<_> = cards["credits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|card| card["status"] == "available")
        .filter_map(|card| timestamp(&card["expiresAt"]))
        .collect();
    card_expiries.sort_unstable();
    card_expiries.truncate(reset_cards.unwrap_or(0) as usize);
    let next_card_expiry = card_expiries.first().copied();

    let plan = reported_plan(&bucket["planType"]).or_else(|| {
        if fallback["limitId"]
            .as_str()
            .is_none_or(|id| id.eq_ignore_ascii_case("codex"))
        {
            reported_plan(&fallback["planType"])
        } else {
            None
        }
    });
    Some(QuotaReport {
        plan,
        quota: Quota {
            skydive: None,
            windows,
            reset_cards,
            cards_checked_at: None,
            next_card_expiry,
            card_expiries,
            status,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn team_quota_preserves_skydive_wire_format() {
        let legacy = r#"{"windows":[],"resetCards":null,"nextCardExpiry":null,"cardExpiries":[],"status":"available"}"#;
        let extended = r#"{"skydive":{"kind":"fixture","windows":[{"z":1.00,"a":true}],"trial":false,"willReset":true},"windows":[],"resetCards":null,"nextCardExpiry":null,"cardExpiries":[],"status":"available"}"#;
        for packet in [legacy, extended] {
            let quota: Quota = serde_json::from_str(packet).unwrap();
            assert_eq!(serde_json::to_string(&quota).unwrap(), packet);
        }
    }

    #[test]
    fn distinguish_missing_ambiguous_and_valid_full_windows() {
        let mut response = json!({
            "rateLimitsByLimitId":{"codex":{}},
            "rateLimits":{"limitId":"codex","primary":{"windowDurationMins":300,"resetsAt":1900000000,"usedPercent":73}}
        });
        assert_eq!(read(&response).unwrap().quota.windows[0].used_percent, 73.);
        response["rateLimitsByLimitId"]["codex"]["primary"] =
            json!({"windowDurationMins":300,"resetsAt":1900000000,"usedPercent":0});
        assert!(contradictory_empty_usage(&response));
        response["rateLimits"]["primary"]["resetsAt"] = json!(1900000020);
        assert!(!contradictory_empty_usage(&response));
        response["rateLimits"]["primary"]["resetsAt"] = json!(1900000000);
        response["rateLimits"]["limitId"] = json!("another_model");
        assert!(!contradictory_empty_usage(&response));
        assert_eq!(read(&response).unwrap().quota.windows[0].used_percent, 0.);
    }

    #[test]
    fn prefers_the_codex_bucket_and_the_reported_card_count() {
        let report = read(&json!({
            "rateLimits": {"planType":"plus","primary":{"usedPercent":90}},
            "rateLimitsByLimitId": {
                "another_model": {"primary":{"usedPercent":100}},
                "codex": {"planType":"promax","primary":{"usedPercent":22,"windowDurationMins":10080},
                          "secondary":{"usedPercent":12.5,"windowDurationMins":300,"resetsAt":1900000000}}
            },
            "rateLimitResetCredits": {"availableCount":3,"credits":[
                {"status":"consumed","expiresAt":1800000000},
                {"status":"available","expiresAt":1950000000},
                {"status":"available","expiresAt":1900000000}
            ]}
        })).unwrap();
        assert_eq!(report.plan.as_deref(), Some("promax"));
        assert_eq!(report.quota.windows[0].used_percent, 12.5);
        assert_eq!(report.quota.windows[1].duration_minutes, Some(10080));
        assert_eq!(report.quota.status, QuotaStatus::Available);
        assert_eq!(report.quota.reset_cards, Some(3));
        assert_eq!(report.quota.next_card_expiry, Some(1900000000));
        assert_eq!(report.quota.card_expiries, [1900000000, 1950000000]);
    }

    #[test]
    fn distinguishes_exhaustion_and_unknown_fields_from_zero_cards() {
        let read_quota = |bucket, cards| {
            read(&json!({"rateLimits":bucket, "rateLimitResetCredits":cards}))
                .unwrap()
                .quota
        };
        let exhausted = read_quota(
            json!({"primary":{"usedPercent":100}}),
            json!({"availableCount":0}),
        );
        assert_eq!(exhausted.status, QuotaStatus::LimitReached);
        assert_eq!(exhausted.reset_cards, Some(0));
        assert_eq!(
            read_quota(
                json!({"spendControlReached":true,"primary":{"usedPercent":0}}),
                Value::Null
            )
            .status,
            QuotaStatus::WorkspaceLimited
        );
        let unknown = read_quota(json!({"primary":{"usedPercent":-1}}), Value::Null);
        assert_eq!(unknown.status, QuotaStatus::Unknown);
        assert_eq!(unknown.reset_cards, None);
        assert_eq!(
            read_quota(
                json!({"primary":{"usedPercent":100},"credits":{"hasCredits":true}}),
                Value::Null
            )
            .status,
            QuotaStatus::Available
        );
        assert!(read(&json!({"rateLimits":{"limitId":"another_model"}})).is_none());
    }
    #[test]
    fn accumulates_confirmed_window_usage_across_known_resets() {
        let first = QuotaSample(10, 20.0, Some(100), 30.0, Some(400));
        let second = QuotaSample(80, 35.0, Some(100), 33.0, Some(400));
        let third = QuotaSample(110, 4.0, Some(200), 36.0, Some(400));
        let mut total = QuotaConsumption::from_history(&[first, second], Some(&third));
        assert_eq!(
            (total.since, total.short, total.week),
            (Some(10), Some(19.0), Some(6.0))
        );
        let reset_early = QuotaSample(130, 1.0, Some(240), 37.0, Some(400));
        total.record(&third, &reset_early);
        assert_eq!((total.short, total.week), (Some(19.0), Some(7.0)));
    }

    #[test]
    fn counts_same_second_increments_without_replaying_duplicates_or_resets() {
        let first = QuotaSample(10, 17.0, Some(100), 38.0, Some(400));
        let second = QuotaSample(10, 29.0, Some(100), 38.0, Some(400));
        let last = QuotaSample(11, 32.0, Some(100), 40.0, Some(400));
        let mut total = QuotaConsumption::default();
        total.fill_missing(&first);
        total.record(&first, &second);
        assert_eq!(total.short, Some(29.0));
        total.record(&second, &second);
        total.record(&second, &QuotaSample(10, 50.0, Some(200), 30.0, Some(400)));
        total.record(&second, &QuotaSample(9, 60.0, Some(100), 50.0, Some(400)));
        total.record(&second, &last);
        assert_eq!((total.short, total.week), (Some(32.0), Some(40.0)));
    }

    #[test]
    fn seeds_each_window_from_a_verified_reading_and_keeps_existing_totals() {
        let first = QuotaSample(10, 20.0, Some(100), 0.0, None);
        let next = QuotaSample(20, 26.0, Some(100), 4.0, Some(400));
        let mut total = QuotaConsumption::default();
        total.fill_missing(&first);
        assert_eq!(
            (total.since, total.short, total.week),
            (Some(10), Some(20.0), None)
        );
        total.record(&first, &next);
        total.fill_missing(&next);
        assert_eq!(
            (total.since, total.short, total.week),
            (Some(10), Some(26.0), Some(4.0))
        );
    }
}
