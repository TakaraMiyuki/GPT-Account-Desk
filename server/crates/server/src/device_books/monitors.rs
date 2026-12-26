//! Per-book scheduling for opaque, team-keyed account tags. The calling sync
//! holds BEGIN IMMEDIATE. A later request cannot observe a partial allocation.
use super::*;
use serde::Serialize;

const TTL: i64 = 90;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    candidates: BTreeSet<String>,
    active: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Pool {
    offers: BTreeMap<String, (i64, Offer)>,
    leases: BTreeMap<String, Lease>,
}

#[derive(Deserialize, Serialize)]
struct Lease {
    device: String,
    until: i64,
    next: String,
}

impl Pool {
    fn allocate(&mut self, caller: &str, offer: Offer, devices: &[Value], now: i64) -> Value {
        let deadline: BTreeMap<_, _> = devices
            .iter()
            .filter(|d| d["suspended"] != true)
            .filter_map(|d| Some((d["id"].as_str()?, d["end"].as_i64().unwrap_or(i64::MAX))))
            .collect();
        if offer.candidates.is_empty() {
            self.offers.remove(caller);
        } else {
            self.offers.insert(caller.into(), (now + TTL, offer));
        }
        self.offers.retain(|id, (until, _)| {
            *until = (*until).min(*deadline.get(id.as_str()).unwrap_or(&0));
            *until > now
        });
        let mut choices: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        let mut load = BTreeMap::new();
        for (device, (_, offer)) in &self.offers {
            load.insert(device.as_str(), 0usize);
            for tag in &offer.candidates {
                choices.entry(tag).or_default().push(device);
            }
        }
        self.leases
            .retain(|tag, _| choices.contains_key(tag.as_str()));
        for lease in self.leases.values() {
            if let Some(count) = load.get_mut(lease.next.as_str()) {
                *count += 1;
            }
        }
        let mut result = BTreeMap::new();
        for (tag, candidates) in choices {
            let old = self.leases.get(tag);
            let planned = old.map(|l| l.next.as_str());
            if let Some(count) = planned.and_then(|p| load.get_mut(p)) {
                *count -= 1;
            }
            // Prefer a current desktop, then keep the existing assignment on
            // ties. Move work only if it actually improves the load balance.
            let preferred = *candidates
                .iter()
                .min_by_key(|&&id| {
                    (
                        self.offers[id].1.active.as_deref() != Some(tag),
                        load[id],
                        Some(id) != planned,
                    )
                })
                .unwrap();
            *load.get_mut(preferred).unwrap() += 1;
            // Do not reissue a live lease just because a preferred peer joined.
            // Stop renewing it and let it drain, even if a response is lost.
            let holder = old.filter(|l| l.until > now && candidates.contains(&l.device.as_str()));
            let (owner, until) = match holder {
                Some(l) if l.device != preferred => {
                    (l.device.clone(), l.until.min(self.offers[&l.device].0))
                }
                _ => (preferred.to_owned(), self.offers[preferred].0),
            };
            result.insert(tag, json!({"device":owner, "ttl":until-now}));
            self.leases.insert(
                tag.into(),
                Lease {
                    device: owner,
                    until,
                    next: preferred.into(),
                },
            );
        }
        json!(result)
    }
}

pub(super) async fn coordinate(
    connection: &mut sqlx::SqliteConnection,
    book: &str,
    device: &str,
    devices: &[Value],
    mut offer: Offer,
    now: i64,
) -> Result<Value, ApiError> {
    if offer.candidates.iter().any(|t| !proof(t))
        || offer.active.as_ref().is_some_and(|a| !proof(a))
    {
        return Err(ApiError::bad_request("监控范围无效。"));
    }
    if offer
        .active
        .as_ref()
        .is_some_and(|a| !offer.candidates.contains(a))
    {
        offer.active = None;
    }
    if offer.candidates.len() > 4096 {
        let active = offer.active.clone();
        let mut trimmed: BTreeSet<String> = offer.candidates.into_iter().take(4096).collect();
        if let Some(a) = active {
            if !trimmed.contains(&a) {
                trimmed.pop_last();
                trimmed.insert(a);
            }
        }
        offer.candidates = trimmed;
    }
    let raw: String = sqlx::query_scalar("SELECT monitors FROM device_books WHERE id=?")
        .bind(book)
        .fetch_one(&mut *connection)
        .await?;
    let mut pool: Pool = serde_json::from_str(&raw).map_err(ApiError::internal)?;
    let result = pool.allocate(device, offer, devices, now);
    let data = serde_json::to_string(&pool).map_err(ApiError::internal)?;
    if data != raw {
        sqlx::query("UPDATE device_books SET monitors=? WHERE id=?")
            .bind(data)
            .bind(book)
            .execute(&mut *connection)
            .await?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn offer(active: Option<&str>) -> Offer {
        Offer {
            candidates: ["x", "y", "z", "w"].map(String::from).into(),
            active: active.map(String::from),
        }
    }
    #[test]
    fn balanced_exclusive_handoff_and_recovery() {
        let devices = [json!({"id":"a"}), json!({"id":"b"})];
        let mut pool = Pool::default();
        pool.allocate("a", offer(None), &devices, 100);
        let b = pool.allocate("b", offer(Some("x")), &devices, 110);
        assert_eq!(b["x"]["device"], "a");
        assert_eq!(b["x"]["ttl"], 80);
        let mut pool: Pool = serde_json::from_value(json!(pool)).unwrap();
        for t in [130, 160, 189] {
            let a = pool.allocate("a", offer(None), &devices, t);
            assert_eq!(a["x"]["ttl"], 190 - t);
            pool.allocate("b", offer(Some("x")), &devices, t);
        }
        let b = pool.allocate("b", offer(Some("x")), &devices, 190);
        assert_eq!(b["x"]["device"], "b");
        assert_eq!(
            b.as_object()
                .unwrap()
                .values()
                .filter(|l| l["device"] == "b")
                .count(),
            2
        );
        let a = pool.allocate("b", Offer::default(), &devices, 191);
        assert!(a.as_object().unwrap().values().all(|l| l["device"] == "a"));
        let b = pool.allocate("b", offer(None), &devices, 280);
        assert!(b.as_object().unwrap().values().all(|l| l["device"] == "b"));
        let stopped = pool.allocate("a", offer(None), &[json!({"id":"a","suspended":true})], 281);
        assert_eq!(stopped, json!({}));
    }
}
