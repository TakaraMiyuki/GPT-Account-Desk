//! Non-interactive equivalent of the local report preview. Reuse the same trusted-device
//! entry point as the announcement CLI. Never activate the desktop, sync or write a vault.
use super::*;
use crate::model::{Availability, ConnectionState};
use crate::quota::{Quota, QuotaStatus};

pub(crate) fn report(mode: &str) -> Result<Value> {
    let directory = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .ok_or("账号簿数据目录不可用。")?
        .join("local.accountdesk.vault");
    let path = directory.join("accounts.vault");
    let vault = Vault::from_device(&path, &directory.join("trusted-device.dat"))
        .map_err(|_| "受信任的账号簿登录不可用，请在已解锁的主设备导出。")?;
    let s = load(&vault, &path)?.ok_or("本机没有已配对的团队。")?;
    let at = now();
    let mut input = DailyRequest {
        generation: 0,
        device: s.device,
        version: s.version,
        last_sync: s.last,
        pool: None,
        save: false,
    };
    // Fail closed before touching the usage cache if the current role cannot export.
    build(&s, &input, at)?;
    input.pool = inventory(&s, &vault.book.accounts, at);
    let (eligible, incomplete) = timeline::eligible_accounts(&s);
    let refresh = matches!(mode, "--team-daily-reconcile" | "--team-daily-trial");
    let index = crate::usage_commands::daily_index(&vault, &path, refresh);
    if refresh && index.is_none() {
        return Err("日志来源或索引已变化，请在账号簿刷新用量。".into());
    }
    let at = now();
    let mut local = index
        .as_ref()
        .and_then(|(i, _)| i.closed_day(&eligible, at));
    let unreadable = local.as_ref().is_some_and(|d| d.partial);
    if let Some(d) = &mut local {
        d.partial |= incomplete;
    }
    let mut ledger = None;
    if refresh {
        let (live, _) = index.as_ref().ok_or(CHANGED)?;
        let (key, file) = vault.ledger_store(&path)?;
        let mut book = crate::usage::Ledger::load(&key, &file)?;
        book.ingest(live);
        let joined = s
            .devices
            .iter()
            .find(|d| d.id == s.device)
            .ok_or(CHANGED)?
            .joined;
        if let Some(day) = local.as_mut().filter(|_| !unreadable) {
            day.device_usage = Some(book.device_period(day.end, joined));
        }
        ledger = Some(book);
    }
    let mut result = with_local(&s, &input, at, local.clone())?;
    if mode == "--team-daily-trial" {
        for (row, d) in result["devices"]
            .as_array_mut()
            .ok_or(CHANGED)?
            .iter_mut()
            .zip(report_devices(&s, at))
        {
            let day = if d.id == s.device {
                local.clone()
            } else {
                s.performance(d).and_then(|p| timeline::daily(&p))
            };
            if let Some(day) = day.filter(|x| valid_day(x, end_at(at), at)) {
                if let Some(amount) = day.device_usage {
                    row["deviceUsage"] = metrics(amount);
                    row["deviceScannedAt"] = json!(stamp(day.scanned));
                }
            }
        }
    }
    // Keep a partial primary-device observation separate from the complete totals.
    // Only a labelled local trial may display it if nobody has a full report.
    if let Some(d) = local.filter(|d| d.partial && valid_day(d, end_at(at), at)) {
        if let Some(detail) = partial_evidence(&d, unreadable, incomplete) {
            result["localEvidence"] = detail;
        }
    }
    if matches!(mode, "--team-daily-named" | "--team-daily-trial") {
        name_devices(&mut result, &s, at)?;
    } else if matches!(mode, "--team-daily-check" | "--team-daily-reconcile") {
        let me = s.devices.iter().find(|d| d.id == s.device).ok_or(CHANGED)?;
        let shared = s
            .base
            .keys()
            .filter(|k| s.shared(k))
            .copied()
            .collect::<HashSet<_>>();
        let (live, ids) = index.as_ref().ok_or("用量索引已失效或来源不符。")?;
        let (key, file) = vault.ledger_store(&path)?;
        let book = match ledger {
            Some(book) => book,
            None => crate::usage::Ledger::load(&key, &file)?,
        };
        let ledger = book.report_index_for(live, ids);
        let end = end_at(at);
        let ranges = |idx: &crate::usage::Index| {
            let check = |a, b| idx.check_period(a, b, &eligible, &shared, me.joined);
            let today = (at + 28800) / DAY * DAY - 28800;
            json!({"closed":check(end-DAY,end),"current":check(end,at+1),"today":check(today,at+1)})
        };
        let pass = s.performance(me);
        result = json!({"name":device_name(&me.name)?,"joined":stamp(me.joined),
            "synced":stamp(s.last),"end":stamp(end),"version":pass.as_ref().and_then(timeline::client_version),
            "hasDaily":pass.as_ref().and_then(timeline::daily).is_some(),
            "receiving":s.receiving.len(),"shared":shared.len(),"eligible":eligible.len(),
            "held":s.held.intersection(&shared).count(),"index":ranges(live),"ledger":ranges(&ledger)});
    }
    // Recheck membership and the period if a concurrent desktop sync occurred.
    let check = load(&vault, &path)?.ok_or(CHANGED)?;
    if check.book != s.book
        || check.device != s.device
        || check.version != s.version
        || check.primary != s.primary
        || check.parked.is_some()
        || end_at(now()) != end_at(at)
        || !check
            .devices
            .iter()
            .any(|d| d.id == s.device && d.primary && !d.suspended)
    {
        return Err(CHANGED.into());
    }
    Ok(result)
}

fn name_devices(result: &mut Value, s: &Local, at: u64) -> Result<()> {
    let rows = result["devices"].as_array_mut().ok_or(CHANGED)?;
    if rows.len() != report_devices(s, at).count() {
        return Err(CHANGED.into());
    }
    for (row, d) in rows.iter_mut().zip(report_devices(s, at)) {
        row["displayName"] = json!(device_name(&d.name)?);
        row["primary"] = json!(d.id == s.device);
    }
    Ok(())
}

fn partial_evidence(d: &ClosedDay, unreadable: bool, incomplete: bool) -> Option<Value> {
    let mut totals = Counts::default();
    let mut models = BTreeMap::<String, Counts>::new();
    for (name, &count) in &d.models {
        totals.merge(count);
        models
            .entry(public_model(name).to_owned())
            .or_default()
            .merge(count);
    }
    let mut rows: Vec<_> = models.into_iter().collect();
    rows.sort_by_key(|(_, c)| std::cmp::Reverse(c.1));
    let models: Vec<_> = rows
        .into_iter()
        .map(|(name, c)| json!({"model":name,"usage":metrics(c)}))
        .collect();
    Some(
        json!({"scannedAt":stamp(d.scanned),"incompleteScope":incomplete,"incompleteScan":unreadable,"weeklyInferred":d.weekly_inferred,
        "usage":(totals.0>0).then(||metrics(totals)),"models":models,"hourlyTokens":d.hours,"modelsFolded":d.folded}),
    )
}

fn tier(plan: &str) -> &'static str {
    match plan {
        "team" | "plus" => "plus",
        "prolite"
        | "pro100"
        | "business"
        | "self_serve_business_prolite"
        | "self_serve_business_usage_based" => "business",
        "pro" | "pro200" => "pro200",
        "pro500" | "promax" => "pro500",
        "enterprise" | "ent26" | "enterprise_cbp_automation" | "enterprise_cbp_usage_based" => {
            "enterprise"
        }
        "edu" | "edu_plus" | "edu_pro" => "edu",
        "go" => "go",
        "free" => "free",
        "unknown" => "unknown",
        _ => "other",
    }
}

fn expired(s: &Local, a: &Account, at: u64) -> bool {
    let sub = s.subscription_view(a);
    let desktop = a.desktop.as_ref().filter(|v| {
        v.email
            .as_deref()
            .is_some_and(|e| e.eq_ignore_ascii_case(&a.info.email))
    });
    let check = desktop.and_then(|v| v.subscription_check.as_ref());
    let (free, until) = if let Some(v) = sub {
        (v["check"]["source"] == "free", v["check"]["until"].as_u64())
    } else if let Some(v) = check {
        (v.source == "free", v.until)
    } else {
        (false, desktop.and_then(|v| v.subscription_until))
    };
    if free {
        return false;
    }
    if let Some(t) = until {
        return t <= at;
    }
    let clock = if a.info.subscription_purchase_time.is_empty() {
        "00:00"
    } else {
        a.info.subscription_purchase_time.as_str()
    };
    chrono::NaiveDateTime::parse_from_str(
        &format!("{} {clock}", a.info.subscription_purchase_date),
        "%Y-%m-%d %H:%M",
    )
    .ok()
    .and_then(|v| v.checked_add_days(chrono::Days::new(30)))
    .and_then(|v| v.and_local_timezone(chrono::Local).earliest())
    .is_some_and(|v| v.timestamp() <= at as i64)
}

fn add_capacity(g: &mut Group, quota: Option<&Quota>, at: u64) {
    let Some(q) =
        quota.filter(|q| matches!(q.status, QuotaStatus::Available | QuotaStatus::LimitReached))
    else {
        g.pending += 1;
        return;
    };
    let remaining = |duration| {
        q.windows
            .iter()
            .find(|w| {
                w.duration_minutes == Some(duration)
                    && w.resets_at.is_none_or(|t| t > at)
                    && (0.0..=100.0).contains(&w.used_percent)
            })
            .map(|w| 100.0 - w.used_percent)
    };
    let week = remaining(10080);
    let value = if g.hours == 5 { remaining(300) } else { week };
    if let Some(v) = value {
        g.reported += 1;
        g.remaining += v;
    }
    match (value, week) {
        (Some(v), Some(w)) if q.status == QuotaStatus::Available && v > 0.0 && w > 0.0 => {
            g.ready += 1;
            g.usable += if g.hours == 5 { v.min(w * 6.4) } else { v };
        }
        (Some(_), Some(_)) => (),
        _ => g.pending += 1,
    }
}

fn inventory(s: &Local, accounts: &[Account], at: u64) -> Option<Pool> {
    let mut pool = Pool {
        at,
        total: 0,
        archived: 0,
        frozen: 0,
        disabled: 0,
        free: 0,
        unknown: 0,
        groups: vec![],
    };
    let mut seen = HashSet::new();
    for a in accounts {
        let id = a.info.id;
        if !s.shared(&id) || !seen.insert(id) {
            continue;
        }
        let row = &s.base[&id];
        pool.total += 1;
        if row
            .info
            .team_archive
            .as_ref()
            .is_some_and(|m| m.book == s.book && m.archived_at.is_some())
        {
            pool.archived += 1;
            continue;
        }
        if s.held.contains(&id)
            || a.archived_at.is_some()
            || a.pending_disconnect().is_some()
            || !row.info.email.eq_ignore_ascii_case(&a.info.email)
        {
            pool.unknown += 1;
            continue;
        }
        match a.info.availability {
            Availability::Frozen => {
                pool.frozen += 1;
                continue;
            }
            Availability::Unavailable => {
                pool.disabled += 1;
                continue;
            }
            _ => (),
        }
        let obs = a.observation();
        let remote = row.reading.as_ref().filter(|r| {
            r.device != s.device
                && r.at <= at
                && r.at > 0
                && obs.is_none_or(|o| {
                    !o.identity_unverified
                        && !matches!(o.state, ConnectionState::IdentityMismatch)
                        && r.at > o.online_verified_at.unwrap_or(0)
                        && (matches!(o.state, ConnectionState::Connected)
                            || r.at > o.checked_at
                                && r.quota.status == QuotaStatus::Available
                                && r.quota.windows.iter().any(|w| {
                                    w.used_percent < 100.0
                                        && w.resets_at.is_none_or(|reset| reset > at)
                                }))
                })
        });
        let detected = obs
            .filter(|o| {
                remote.is_none()
                    && !o.identity_unverified
                    && !matches!(o.state, ConnectionState::IdentityMismatch)
            })
            .and_then(|o| o.plan.as_ref())
            .map(|v| v.to_ascii_lowercase())
            .filter(|p| p != "unknown");
        let configured = serde_json::to_value(a.info.plan).ok()?;
        let plan = match detected.as_deref() {
            None if configured == "pro" => "pro",
            _ => tier(detected.as_deref().unwrap_or(configured.as_str()?)),
        };
        if plan == "free" {
            pool.free += 1;
            continue;
        }
        if plan == "unknown" {
            pool.unknown += 1;
            continue;
        }
        let idx = pool
            .groups
            .iter()
            .position(|g| g.plan == plan)
            .unwrap_or_else(|| {
                pool.groups.push(Group {
                    plan: plan.to_owned(),
                    count: 0,
                    ready: 0,
                    pending: 0,
                    expired: 0,
                    reported: 0,
                    remaining: 0.0,
                    usable: 0.0,
                    hours: if plan == "plus" { 5 } else { 168 },
                });
                pool.groups.len() - 1
            });
        let group = &mut pool.groups[idx];
        group.count += 1;
        if expired(s, a, at) {
            group.expired += 1;
            continue;
        }
        let quota = remote.map(|r| &r.quota).or_else(|| {
            obs.filter(|o| {
                matches!(o.state, ConnectionState::Connected)
                    && !o.identity_unverified
                    && o.online_verified_at.is_some_and(|t| t > 0 && t <= at)
            })
            .and_then(|o| o.quota.as_ref())
        });
        add_capacity(group, quota, at);
    }
    pool.groups.sort_by_key(|g| match g.plan.as_str() {
        "plus" => 0,
        "business" => 1,
        "pro200" => 2,
        "pro500" => 3,
        _ => 4,
    });
    (seen.len() == s.base.keys().filter(|id| s.shared(id)).count()).then_some(pool)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_follow_the_report_filter_and_require_explicit_selection() {
        let mut s = crate::device_book::tests::test_local();
        let at = 1798837200;
        s.last = at;
        s.device_pass = true;
        let peer = Uuid::new_v4();
        s.devices = serde_json::from_value(json!([
            {"id":Uuid::new_v4(),"name":"停用","suspended":true,"primary":false,"seen":at},
            {"id":peer,"name":"测试乙","primary":false,"seen":at},
            {"id":peer,"name":"重复","primary":false,"seen":at},
            {"id":s.device,"name":"测试甲","primary":true,"seen":at},
            {"id":Uuid::new_v4(),"name":"新加入","joined":end_at(at),"primary":false,"seen":at}
        ]))
        .unwrap();
        let input = DailyRequest {
            generation: 0,
            device: s.device,
            version: s.version,
            last_sync: at,
            pool: None,
            save: false,
        };
        let mut out = build(&s, &input, at).unwrap();
        assert!(!out.to_string().contains("测试"));
        name_devices(&mut out, &s, at).unwrap();
        assert_eq!(out["devices"].as_array().unwrap().len(), 2);
        assert_eq!(out["devices"][0]["displayName"], "测试乙");
        assert_eq!(out["devices"][1]["displayName"], "测试甲");
        assert_eq!(out["devices"][1]["primary"], true);
        assert!(!out.to_string().contains(&s.device.to_string()));
    }
    #[test]
    fn partial_is_separate_and_never_implies_zero() {
        let mut d = ClosedDay {
            partial: true,
            scanned: 1798837200,
            ..Default::default()
        };
        assert!(partial_evidence(&d, true, false).unwrap()["usage"].is_null());
        d.models
            .insert("gpt-internal-alias".into(), Counts(7, 321, 19, 1));
        let out = partial_evidence(&d, false, true).unwrap();
        assert_eq!(out["usage"]["tokens"], 321);
        assert_eq!(out["models"][0]["model"], "other");
        assert_eq!(out["incompleteScope"], true);
        assert!(!out.to_string().contains("internal"));
    }
    #[test]
    fn local_inventory_filters_and_groups() {
        let mut s = crate::device_book::tests::test_local();
        let mut a = crate::device_book::tests::subscription_account();
        let id = a.info.id;
        a.info.availability = Availability::Frozen;
        s.base.insert(id, Portable::local(&a, s.device, None));
        let other = crate::device_book::tests::subscription_account();
        let pool = inventory(&s, &[a.clone(), a, other], 100).unwrap();
        assert_eq!((pool.total, pool.frozen), (1, 1));
        assert_eq!(tier("prolite"), "business");
        assert_eq!(tier("team"), "plus");
        assert_eq!(tier("custom-private-string"), "other");
    }
}
