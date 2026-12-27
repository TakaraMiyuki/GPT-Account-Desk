//! Ordered encrypted patches over a v1 snapshot. In mixed teams only monotonic
//! observations can travel outside the snapshot understood by older clients.
use super::*;

#[derive(Deserialize)]
pub(super) struct Head {
    snapshot: i64,
    pub count: i64,
    entries: Vec<(i64, i64, String)>,
    pub samples: bool,
    mixed: bool,
    remaining: usize,
    pub checkpoint: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    group: String,
    introduced: Option<u64>,
    reading: Option<Reading>,
    subscription: Option<TeamSubscription>,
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

// Older clients read a snapshot without one or both optional extensions.
// Only accept a whole, known wire schema. Never skip either exact root check.
#[derive(Default)]
struct Extensions {
    archive: Option<crate::model::TeamArchive>,
    sky: Option<Box<serde_json::value::RawValue>>,
}

fn has_extensions(rows: &Rows) -> bool {
    rows.values().any(|r| {
        r.info.team_archive.is_some()
            || r.reading
                .as_ref()
                .is_some_and(|v| v.quota.skydive.is_some())
    })
}

fn match_schema(
    rows: &mut Rows,
    before: [u8; 32],
    saved: &mut BTreeMap<Uuid, Extensions>,
) -> Result<()> {
    if digest(rows)? == before {
        return Ok(());
    }
    if !has_extensions(rows) {
        return Err(BAD.into());
    }
    for (archive, sky) in [(true, true), (true, false), (false, true)] {
        let mut legacy = rows.clone();
        let mut extras = BTreeMap::new();
        for (id, row) in &mut legacy {
            let mut ext = Extensions::default();
            if archive {
                ext.archive = row.info.team_archive.take();
            }
            if sky {
                ext.sky = row.reading.as_mut().and_then(|r| r.quota.skydive.take());
            }
            if ext.archive.is_some() || ext.sky.is_some() {
                extras.insert(*id, ext);
            }
        }
        if !extras.is_empty() && digest(&legacy)? == before {
            *rows = legacy;
            for (id, ext) in extras {
                let keep = saved.entry(id).or_default();
                if ext.archive.is_some() {
                    keep.archive = ext.archive;
                }
                if ext.sky.is_some() {
                    keep.sky = ext.sky;
                }
            }
            return Ok(());
        }
    }
    Err(BAD.into())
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

    fn apply(
        self,
        s: &Local,
        rows: &mut Rows,
        samples: bool,
        saved: &mut BTreeMap<Uuid, Extensions>,
    ) -> Result<()> {
        if samples != self.roots.is_none()
            || samples && (!self.put.is_empty() || !self.remove.is_empty())
        {
            return Err(BAD.into());
        }
        if let Some((before, _)) = self.roots {
            match_schema(rows, before, saved)?;
        }
        for id in self.remove {
            saved.remove(&id);
            rows.remove(&id).ok_or(BAD)?;
        }
        for (id, row) in self.put {
            if row.info.id != id {
                return Err(BAD.into());
            }
            // A deleted or rebound account must never inherit old metadata.
            if !rows
                .get(&id)
                .is_some_and(|r| r.info.email.eq_ignore_ascii_case(&row.info.email))
            {
                saved.remove(&id);
            } else if row.reading.is_none() {
                if let Some(ext) = saved.get_mut(&id) {
                    ext.sky = None;
                }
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
    pub fn restore(&self, s: &Local, reply: &Response) -> Result<Rows> {
        let version = reply.version;
        if !(0..=64).contains(&self.count)
            || self.snapshot < 0
            || self
                .snapshot
                .checked_add(if self.samples { 0 } else { self.count })
                != Some(version)
            || version < s.version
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
            if s.version < self.snapshot {
                return Err(BAD.into());
            }
            let cursor = if self.samples {
                s.sample_count
            } else {
                s.version - self.snapshot
            };
            (s.on_wire(&s.base)?, cursor)
        };
        if !(0..=self.count).contains(&cursor) || self.entries.len() as i64 != self.count - cursor {
            return Err(BAD.into());
        }
        let mut saved = BTreeMap::new();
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
            patch.apply(s, &mut rows, self.samples, &mut saved)?;
        }
        // Reattach only after replay. A newer explicit value always wins.
        for (id, ext) in saved {
            if let Some(row) = rows.get_mut(&id) {
                if row.info.team_archive.is_none() {
                    row.info.team_archive = ext.archive.filter(|m| m.book == s.book);
                }
                if let Some(v) = &mut row.reading {
                    if v.quota.skydive.is_none() {
                        v.quota.skydive = ext.sky;
                    }
                }
            }
        }
        Ok(rows)
    }

    // Exact roots written with extensions cannot be replayed by beta.4.
    // Keep the codec available for existing chains and mixed sample deltas.
    pub fn needs_snapshot(&self, old: &Rows, new: &Rows) -> bool {
        !self.mixed && (has_extensions(old) || has_extensions(new))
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
