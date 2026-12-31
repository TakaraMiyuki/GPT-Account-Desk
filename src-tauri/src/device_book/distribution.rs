use super::*;

pub(super) type Grants = BTreeMap<Uuid, Vec<Uuid>>;
type Copies = BTreeMap<Uuid, [String; 2]>;
pub(super) const LIMITED: &str = "K2 仅可使用由 K7 或 K8 分发的团队账号。";

fn aad(book: Uuid, account: Uuid) -> String {
    format!("distribution/1/{book}/{account}")
}

fn copy(
    s: &Local,
    id: Uuid,
    row: &Portable,
    previous: Option<&String>,
) -> Result<Option<[String; 2]>> {
    let bytes = Zeroizing::new(serde_json::to_vec(row).map_err(|_| BAD)?);
    let tag = s.tag("distribution/", &HEXLOWER.encode(&Sha256::digest(&*bytes)));
    if Some(&tag) == previous {
        return Ok(None);
    }
    Ok(Some([tag, seal(&s.key, &aad(s.book, id), &bytes)?]))
}

pub(super) fn view(s: &Local) -> Grants {
    let inverse: BTreeMap<_, _> = s.wire.iter().map(|(id, w)| (*w, *id)).collect();
    s.grants
        .iter()
        .map(|(device, ids)| {
            (
                *device,
                ids.iter()
                    .map(|id| inverse.get(id).copied().unwrap_or(*id))
                    .collect(),
            )
        })
        .collect()
}

pub(super) fn distribute(
    s: &Local,
    target: Uuid,
    version: i64,
    expected: Vec<Uuid>,
    accounts: Vec<Uuid>,
) -> Result<Value> {
    if s.end().is_some()
        || !s.external_devices
        || !s.distribution
        || !s
            .devices
            .iter()
            .any(|d| d.id == target && d.external && d.end.is_some_and(|end| end > now()))
    {
        return Err("请确认同步服务支持分发，并选择合同有效的 K2 设备。".into());
    }
    let wire = |id: &Uuid| s.wire.get(id).copied().unwrap_or(*id);
    let mut copies = Copies::new();
    if version != s.version {
        return Err(CHANGED.into());
    }
    for id in accounts {
        if !s.shared(&id) || s.held.contains(&id) {
            return Err(CHANGED.into());
        }
        let mut row = s.base.get(&id).ok_or(CHANGED)?.clone();
        row.info.id = wire(&id);
        copies.insert(row.info.id, copy(s, row.info.id, &row, None)?.ok_or(BAD)?);
    }
    Ok(
        json!({"op":"distribute","id":target,"version":version,"sampleCount":s.sample_count,
        "expected":expected.iter().map(wire).collect::<Vec<_>>(),"copies":copies}),
    )
}

// Reconcile against the acknowledged wire rows. This also repairs missed
// refreshes (lost responses, older permanent clients) on an ordinary pull.
pub(super) async fn refresh(
    client: &reqwest::Client,
    s: &Local,
    res: &Response,
    rows: &Rows,
) -> Result<()> {
    let Some(tags) = &res.copy_tags else {
        return Ok(());
    };
    if tags.is_empty() {
        return Ok(());
    }
    let wire = s.on_wire(rows)?;
    let mut copies = Copies::new();
    for (id, tag) in tags {
        if let Some(value) = copy(s, *id, wire.get(id).ok_or(BAD)?, tag.as_ref())? {
            copies.insert(*id, value);
        }
    }
    if copies.is_empty() {
        return Ok(());
    }
    let reply: Value = exchange(
        client,
        &s.server,
        &s.token,
        json!({"op":"refreshCopies","version":res.version,
        "sampleCount":res.delta_sync.as_ref().map_or(0,delta::Head::cursor),"copies":copies}),
        RequestMode::Normal,
    )
    .await?;
    if reply["refreshed"] != true {
        return Err(BAD.into());
    }
    Ok(())
}

pub(super) fn decode(s: &Local, res: &Response) -> Result<Rows> {
    if !res.distribution || res.payload.is_some() || res.delta_sync.is_some() {
        return Err(BAD.into());
    }
    let mut rows = Rows::new();
    for (id, cipher) in res.deliveries.as_ref().ok_or(BAD)? {
        let plain = open(&s.key, &aad(s.book, *id), cipher)?;
        let row: Portable = serde_json::from_slice(&plain).map_err(|_| BAD)?;
        if row.info.id != *id
            || row
                .info
                .team_archive
                .as_ref()
                .is_some_and(|m| !m.valid_for(s.book))
        {
            return Err(BAD.into());
        }
        rows.insert(*id, row);
    }
    if res.registry.as_ref() != Some(&s.registry(&rows)) {
        return Err(BAD.into());
    }
    Ok(rows)
}

// Never merge the subset into the shared book or keep a withdrawn team row
// as a private conflict copy, even when the row has a local login.
pub(super) fn receive(state: &AppState, g: u64, s: &mut Local, res: &Response) -> Result<()> {
    let decoded = decode(s, res);
    let allowed = decoded.as_ref().cloned().unwrap_or_default();
    let inverse = s.wire.iter().map(|(id, w)| (*w, *id)).collect();
    let mut remote = remap(allowed, &inverse)?;
    unlocked(state, g, |v| {
        remember_local(s, &v.book.accounts);
        let owned = s.owned.as_ref().ok_or(BAD)?;
        for a in &v.book.accounts {
            let id = a.info.id;
            if !s.shared(&id) && remote.contains_key(&id) {
                let mut row = remote.remove(&id).ok_or(BAD)?;
                let fresh = Uuid::new_v4();
                row.info.id = fresh;
                remote.insert(fresh, row);
                let wire = s.wire.remove(&id).unwrap_or(id);
                s.wire.insert(fresh, wire);
            }
        }
        let revoked: HashSet<_> = s
            .base
            .keys()
            .filter(|id| s.shared(id) && !remote.contains_key(id))
            .copied()
            .collect();
        let hidden: HashSet<_> = revoked
            .iter()
            .filter(|id| !owned.contains_key(id))
            .copied()
            .collect();
        // Capture only the active desktop while the previous assignments and
        // local ownership checks are still available, including parked rows.
        if decoded.is_ok() && !hidden.is_empty() {
            if let Some(identity) = crate::quick_switch::default_file_identity() {
                if let Some(parked) = &s.parked {
                    let mut rows = v.book.accounts.clone();
                    rows.extend_from_slice(parked);
                    remember_withdrawal(s, &rows, &hidden, &identity);
                } else {
                    remember_withdrawal(s, &v.book.accounts, &hidden, &identity);
                }
            }
        }
        let mut local = rows(s, &v.book.accounts, &BTreeMap::new());
        if let Some(parked) = &s.parked {
            local.extend(rows(s, parked, &BTreeMap::new()));
        }
        s.held.clear();
        for a in v.book.accounts.iter().chain(s.parked.iter().flatten()) {
            let id = a.info.id;
            if protected(a)
                && remote
                    .get(&id)
                    .is_some_and(|row| !row.info.email.eq_ignore_ascii_case(&a.info.email))
            {
                s.held.insert(id);
                local.remove(&id);
            }
        }
        s.intents.clear();
        s.sample_count = 0;
        s.private_collisions.clear();
        s.wire.retain(|id, _| remote.contains_key(id));
        s.delivery_cursor = decoded
            .is_ok()
            .then(|| res.delivery_cursor.clone())
            .flatten();
        if !revoked.is_empty() {
            state.clear_clipboard(None);
            state.cancel_active_login(Some(&revoked.iter().copied().collect::<Vec<_>>()));
        }
        apply(
            v,
            state,
            s,
            SyncResult {
                merged: remote,
                local,
                hidden,
                version: res.version,
                conflicts: Rows::new(),
            },
        )
    })?;
    state.clear_usage_cache();
    if !res.distribution {
        return Err("请先升级团队同步服务，K2 已停止接收整本账号。".into());
    }
    decoded.map(|_| ())
}
