//! Ordered encrypted patches over a v1 snapshot. In mixed teams only monotonic
//! observations can travel outside the snapshot understood by older clients.
use super::*;

#[derive(Deserialize)]
pub(super) struct Head {
    snapshot: i64,
    pub count: i64,
    #[serde(default)]
    entries: Vec<(i64, i64, String)>,
    pub samples: bool,
    mixed: bool,
    // No advertised capacity means snapshot-only writes.
    #[serde(default)]
    remaining: usize,
    #[serde(default)]
    pub checkpoint: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Sample {
    group: String,
    introduced: Option<u64>,
    reading: Option<Reading>,
    subscription: Option<TeamSubscription>,
    #[serde(default)]
    activity: BTreeMap<Uuid, u64>,
}

impl Sample {
    fn merge(self, s: &Local, row: &mut Portable) {
        if self.group != s.group(row)
            || self.introduced != s.claims[&self.group]["introduced"].as_u64()
        {
            return;
        }
        if let Some(reading) = self.reading.filter(|_| !row.info.availability.blocked()) {
            row.reading = Some(match row.reading.take() {
                Some(old) if old.at >= reading.at => reading.merge(old),
                Some(old) => old.merge(reading),
                None => reading,
            });
        }
        if let Some(sub) = self.subscription {
            row.info.team_subscription = newest_subscription(
                std::iter::once(&sub).chain(row.info.team_subscription.as_ref()),
            )
            .cloned();
        }
        for (device, at) in self.activity {
            let old = row.activity.entry(device).or_default();
            *old = (*old).max(at);
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    // A legacy writer can replace the snapshot without reading observations.
    // Only the mergeable sample format may survive such a replacement.
    roots: Option<([u8; 32], [u8; 32])>,
    put: Rows,
    remove: Vec<Uuid>,
    observations: BTreeMap<Uuid, Sample>,
}

fn requires_new_reader(row: &Portable) -> bool {
    row.info.team_archive.is_some()
        || row
            .reading
            .as_ref()
            .is_some_and(|r| r.quota.skydive.is_some())
}

// Both releases advertise delta v1. Exact patches depend on the serializer
// of every row, including unchanged ones. K2 only receives individual copies.
pub(super) fn needs_snapshot(s: &Local, before: &Rows, after: &Rows) -> bool {
    before
        .values()
        .chain(after.values())
        .any(requires_new_reader)
        && s.devices.iter().any(|peer| {
            peer.id != s.device
                && !is_external(peer, s.distribution, s.external_devices)
                && !s.performance(peer).is_some_and(|p| p.archive_and_skydive)
        })
}

impl Patch {
    fn between(s: &Local, old: &Rows, new: &Rows, samples: bool) -> Result<Option<Self>> {
        let mut patch = Self {
            roots: if samples {
                None
            } else {
                Some((digest(old)?, digest(new)?))
            },
            put: Rows::new(),
            remove: old
                .keys()
                .filter(|id| !new.contains_key(id))
                .copied()
                .collect(),
            observations: BTreeMap::new(),
        };
        for (id, row) in new {
            if let Some(prev) = old.get(id) {
                if digest(prev)? == digest(row)? {
                    continue;
                }
                let group = s.group(row);
                let sample = Sample {
                    introduced: s.claims[&group]["introduced"].as_u64(),
                    group,
                    reading: if digest(&row.reading)? != digest(&prev.reading)? {
                        row.reading.clone()
                    } else {
                        None
                    },
                    subscription: if digest(&row.info.team_subscription)?
                        != digest(&prev.info.team_subscription)?
                    {
                        row.info.team_subscription.clone()
                    } else {
                        None
                    },
                    activity: row
                        .activity
                        .iter()
                        .filter(|(k, v)| prev.activity.get(k) != Some(v))
                        .map(|(k, v)| (*k, *v))
                        .collect(),
                };
                let mut check = prev.clone();
                sample.clone().merge(s, &mut check);
                if digest(&check)? == digest(row)? {
                    patch.observations.insert(*id, sample);
                    continue;
                }
            }
            if samples {
                return Ok(None);
            }
            patch.put.insert(*id, row.clone());
        }
        if samples && (!patch.remove.is_empty() || patch.observations.is_empty()) {
            return Ok(None);
        }
        Ok(Some(patch))
    }

    fn apply(self, s: &Local, rows: &mut Rows, samples: bool) -> Result<()> {
        if samples != self.roots.is_none()
            || samples && (!self.put.is_empty() || !self.remove.is_empty())
        {
            return Err(BAD.into());
        }
        if let Some((before, _)) = self.roots {
            if digest(rows)? != before {
                return self.apply_beta4(s, rows, before);
            }
        }
        self.apply_body(s, rows, samples)
    }

    // Only after authenticating the encrypted patch. Beta.4 serializes neither
    // teamArchive nor skydive. Require both exact roots in that same schema.
    fn apply_beta4(self, s: &Local, rows: &mut Rows, before: [u8; 32]) -> Result<()> {
        if !rows.values().any(requires_new_reader)
            || self.put.values().any(requires_new_reader)
            || self.observations.values().any(|o| {
                o.reading
                    .as_ref()
                    .is_some_and(|r| r.quota.skydive.is_some())
            })
        {
            return Err(BAD.into());
        }
        let mut legacy = rows.clone();
        for row in legacy.values_mut() {
            row.info.team_archive = None;
            if let Some(r) = &mut row.reading {
                r.quota.skydive = None;
            }
        }
        if digest(&legacy)? != before {
            return Err(BAD.into());
        }
        self.apply_body(s, &mut legacy, false)?;
        // Preserve only fields the older editor could not see. Never attach
        // an old allowance to a different observation or a changed identity.
        for (id, next) in &mut legacy {
            if let Some(old) = rows.get(id).filter(|r| same_email(r, next)) {
                next.info.team_archive.clone_from(&old.info.team_archive);
                if let (Some(prior), Some(current)) = (&old.reading, &mut next.reading) {
                    if prior.device == current.device && prior.at == current.at {
                        current.quota.skydive.clone_from(&prior.quota.skydive);
                    }
                }
            }
        }
        *rows = legacy;
        let _ = ROUND.try_with(|r| {
            r.borrow_mut().changes.insert("beta4");
        });
        Ok(())
    }

    fn apply_body(self, s: &Local, rows: &mut Rows, samples: bool) -> Result<()> {
        for id in self.remove {
            rows.remove(&id).ok_or(BAD)?;
        }
        for (id, row) in self.put {
            if row.info.id != id {
                return Err(BAD.into());
            }
            rows.insert(id, row);
        }
        for (id, sample) in self.observations {
            if let Some(row) = rows.get_mut(&id) {
                if samples {
                    sample.merge(s, row);
                } else {
                    // Exact patches must not depend on today's claims, clock or status.
                    if let Some(r) = sample.reading {
                        row.reading = Some(r);
                    }
                    if let Some(sub) = sample.subscription {
                        row.info.team_subscription = Some(sub);
                    }
                    row.activity.extend(sample.activity);
                }
            }
        }
        if let Some((_, after)) = self.roots {
            if digest(rows)? != after {
                return Err(BAD.into());
            }
        }
        Ok(())
    }
}

fn aad(book: Uuid, base: i64, seq: i64, samples: bool) -> String {
    format!("book-delta/1/{book}/{base}/{seq}/{samples}")
}

impl Head {
    pub fn cursor(&self) -> i64 {
        if self.samples {
            self.count
        } else {
            0
        }
    }
    pub fn restore(
        &self,
        s: &Local,
        reply: &Response,
        previous: Option<VerifiedPull>,
    ) -> Result<Rows> {
        let version = reply.version;
        let (known, samples) = previous
            .as_ref()
            .map_or((s.version, s.sample_count), |p| (p.version, p.samples));
        if !(0..=64).contains(&self.count)
            || self.snapshot < 0
            || self
                .snapshot
                .checked_add(if self.samples { 0 } else { self.count })
                != Some(version)
            || version < known
            || self.remaining > 512 * 1024
        {
            return Err(BAD.into());
        }
        let (mut rows, mut cursor) = if let Some(cipher) = &reply.payload {
            let plain = open(
                &s.key,
                &format!("book/1/{}/{}", s.book, self.snapshot),
                cipher,
            )?;
            (serde_json::from_slice(&plain).map_err(|_| BAD)?, 0)
        } else {
            if known < self.snapshot {
                return Err(BAD.into());
            }
            let cursor = if self.samples {
                samples
            } else {
                known - self.snapshot
            };
            let rows = match previous {
                Some(p) => p.rows,
                None => s.on_wire(&s.base)?,
            };
            (rows, cursor)
        };
        if !(0..=self.count).contains(&cursor) || self.entries.len() as i64 != self.count - cursor {
            return Err(BAD.into());
        }
        for (seq, base, cipher) in &self.entries {
            cursor += 1;
            if *seq != cursor
                || *base < 1
                || *base > version
                || (!self.samples && *base != self.snapshot + (cursor - 1))
            {
                return Err(BAD.into());
            }
            let plain = open(&s.key, &aad(s.book, *base, *seq, self.samples), cipher)?;
            let patch: Patch = serde_json::from_slice(&plain).map_err(|_| BAD)?;
            patch.apply(s, &mut rows, self.samples)?;
        }
        Ok(rows)
    }

    pub fn encode(
        &self,
        s: &Local,
        version: i64,
        old: &Rows,
        new: &Rows,
        full_len: usize,
    ) -> Result<Option<String>> {
        if self.checkpoint || self.remaining == 0 || version <= 0 {
            return Ok(None);
        }
        let Some(patch) = Patch::between(s, old, new, self.mixed)? else {
            return Ok(None);
        };
        let bytes = Zeroizing::new(serde_json::to_vec(&patch).map_err(|_| BAD)?);
        if bytes.len() >= full_len {
            return Ok(None);
        }
        let cipher = seal(
            &s.key,
            &aad(s.book, version, self.count + 1, self.mixed),
            &bytes,
        )?;
        Ok((cipher.len() <= self.remaining).then_some(cipher))
    }
    pub fn mixed(&self) -> bool {
        self.mixed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn beta4_delta_roundtrip_preserves_new_fields_and_requires_both_roots() {
        let mut s = super::super::tests::test_local();
        let a = super::super::tests::subscription_account();
        let id = a.info.id;
        let mut row = s.portable(&a, None);
        row.reading = Some(
            serde_json::from_value(json!({"at":10,"device":s.device,"quota":{
                "windows":[],"resetCards":null,"nextCardExpiry":null,"status":"available"
            }}))
            .unwrap(),
        );
        let old = BTreeMap::from([(id, row.clone())]);
        let mut edited = old.clone();
        edited.get_mut(&id).unwrap().info.notes = "old peer edit".into();
        let patch = || Patch::between(&s, &old, &edited, false).unwrap().unwrap();
        row.info.team_archive = Some(TeamArchive {
            book: s.book,
            change: Uuid::new_v4(),
            revision: 1,
            archived_at: Some(10),
            reason: None,
        });
        row.reading.as_mut().unwrap().quota.skydive = Some(crate::quota::SkydiveQuota::Shared);
        let current = BTreeMap::from([(id, row)]);
        let mut rows = current.clone();
        patch().apply(&s, &mut rows, false).unwrap();
        assert_eq!(rows[&id].info.notes, "old peer edit");
        assert!(rows[&id].info.team_archive.is_some());
        assert!(rows[&id].reading.as_ref().unwrap().quota.skydive.is_some());
        for end in [false, true] {
            let mut bad = patch();
            let roots = bad.roots.as_mut().unwrap();
            if end {
                roots.1[0] ^= 1;
            } else {
                roots.0[0] ^= 1;
            }
            let mut unchanged = current.clone();
            assert!(bad.apply(&s, &mut unchanged, false).is_err());
            assert_eq!(digest(&current).unwrap(), digest(&unchanged).unwrap());
        }
        let peer = Uuid::new_v4();
        s.devices.push(
            serde_json::from_value(json!({"id":peer,"name":"QA","primary":true,"seen":10}))
                .unwrap(),
        );
        assert!(needs_snapshot(&s, &current, &rows));
        assert!(!needs_snapshot(&s, &old, &edited));
        let report = DeviceReport {
            archive_and_skydive: true,
            ..Default::default()
        };
        s.devices[0].performance = Some(
            seal(
                &s.key,
                &format!("pass/1/{}/{}", s.book, peer),
                &serde_json::to_vec(&report).unwrap(),
            )
            .unwrap(),
        );
        assert!(!needs_snapshot(&s, &current, &rows));
    }
}
