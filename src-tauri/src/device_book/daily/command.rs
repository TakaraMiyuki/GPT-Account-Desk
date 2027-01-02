//! Non-interactive equivalent of the local report preview. Reuse the same trusted-device
//! entry point as the announcement CLI. Never activate the desktop, sync or write a vault.
use super::*;
use crate::model::{Availability, ConnectionState};
use crate::quota::{Quota, QuotaStatus};

// Private diagnostics only. Reuse the roster filter, without exposing names,
// identifiers, individual requests or account information from a badge.
fn badge_sources(s: &Local, at: u64) -> Vec<Value> {
    report_devices(s, at, ReportWindow::trailing(at))
        .enumerate()
        .map(|(index, d)| {
            let pass = s.performance(d);
            let summary = |day: ClosedDay| {
                json!({"end":day.end,"scanned":day.scanned,"partial":day.partial,
                    "device":day.device_usage.is_some(),"hours":day.hours.is_some()})
            };
            json!({
                "alias": format!("D-{:02}", index + 1),
                "primary": d.id == s.device,
                "seen": d.seen,
                "version": pass.as_ref().and_then(timeline::client_version),
                "calendar": pass.as_ref().is_some_and(|p| p.usage.is_some()),
                "daily": pass.as_ref().and_then(timeline::daily).map(summary),
                "rolling": pass.as_ref().and_then(|p| timeline::rolling_days(p).next()).map(summary),
            })
        })
        .collect()
}

// Use the fresh local scan unless a recently synced peer supplies an aligned
// minute. Recompute the primary at that exact cutoff. Never shift old totals.
pub(super) fn rolling_cutoff(s: &Local, at: u64, scanned: u64) -> Result<ReportWindow> {
    if scanned < DAY || scanned > at || at - scanned > 180 {
        return Err(CHANGED.into());
    }
    let mut supported = BTreeMap::<u64, (usize, usize)>::new();
    let local = ReportWindow::trailing(scanned);
    for d in report_devices(s, at, local).filter(|d| d.id != s.device) {
        let Some(pass) = s.performance(d) else {
            continue;
        };
        let mut seen = HashSet::new();
        for day in timeline::rolling_days(&pass) {
            if seen.insert(day.end)
                && day.end % 60 == 0
                && day.end <= scanned
                && at - day.end <= 120
                && d.joined <= day.end
                && valid_day(&day, day.end, at)
                && (!day.partial || day.device_usage.is_some())
            {
                let counts = supported.entry(day.end).or_default();
                counts.0 += usize::from(day.device_usage.is_some());
                counts.1 += usize::from(!day.partial);
            }
        }
    }
    Ok(ReportWindow::trailing(
        supported
            .into_iter()
            .max_by_key(|&(end, (devices, team))| (devices, team, end))
            .map_or(scanned, |(end, _)| end),
    ))
}

// Only wait for active rolling clients. Legacy fixed-day badges never qualify.
fn pending_peer(s: &Local, at: u64, end: u64) -> bool {
    report_devices(s, at, ReportWindow::trailing(end))
        .filter(|d| d.id != s.device && at.saturating_sub(d.seen) <= 120)
        .any(|d| {
            let Some(pass) = s.performance(d) else {
                return false;
            };
            let mut capable = false;
            for day in timeline::rolling_days(&pass) {
                capable = true;
                if valid_day(&day, end, at) && day.device_usage.is_some() {
                    return false;
                }
            }
            capable
                || timeline::client_version(&pass)
                    .and_then(|v| semver::Version::parse(&v).ok())
                    .is_some_and(|v| v >= semver::Version::new(2, 6, 2))
        })
}

pub(crate) fn report(mode: &str, cutoff: Option<u64>) -> Result<Value> {
    let started = now();
    if cutoff.is_some_and(|end| end % 60 != 0 || end > started || started - end > 120) {
        return Err(CHANGED.into());
    }
    let directory = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .ok_or("账号簿数据目录不可用。")?
        .join("local.accountdesk.vault");
    let path = directory.join("accounts.vault");
    let open = || {
        Vault::from_device(&path, &directory.join("trusted-device.dat"))
            .map_err(|_| "受信任的账号簿登录不可用，请在已解锁的主设备导出。")
    };
    let rolling = mode == "--team-daily-rolling" || cutoff.is_some();
    let mut identity = None;
    let (vault, s, mut input) = loop {
        let vault = open()?;
        let s = load(&vault, &path)?.ok_or("本机没有已配对的团队。")?;
        let at = now();
        if *identity.get_or_insert((s.book, s.device)) != (s.book, s.device) {
            return Err(CHANGED.into());
        }
        let input = DailyRequest {
            generation: 0,
            device: s.device,
            version: s.version,
            last_sync: s.last,
            pool: None,
            save: false,
        };
        if rolling {
            validate_window_scope(&s, &input, at, ReportWindow::trailing(cutoff.unwrap_or(at)))?;
        } else {
            validate_scope(&s, &input, at)?;
        }
        // Two asynchronously phased heartbeats carry a badge from a peer
        // through the server to the primary. Never move the scheduled cutoff.
        if cutoff.is_some_and(|end| at >= end && at - end < 75 && pending_peer(&s, at, end)) {
            drop(s);
            drop(vault);
            std::thread::sleep(std::time::Duration::from_secs(4));
            continue;
        }
        break (vault, s, input);
    };
    let (eligible, incomplete) = timeline::eligible_accounts(&s);
    let refresh = rolling || matches!(mode, "--team-daily-reconcile" | "--team-daily-trial");
    let index = crate::usage_commands::daily_index(&vault, &path, refresh);
    if refresh && index.is_none() {
        return Err("日志来源或索引已变化，请在账号簿刷新用量。".into());
    }
    let at = now();
    input.pool = inventory(&s, &vault.book.accounts, at);
    let window = if rolling {
        let scan = index
            .as_ref()
            .and_then(|(i, _)| i.scan_second())
            .ok_or(CHANGED)?;
        if let Some(end) = cutoff {
            if scan < end || scan > at {
                return Err(CHANGED.into());
            }
            ReportWindow::trailing(end)
        } else {
            rolling_cutoff(&s, at, scan)?
        }
    } else {
        ReportWindow::closed(at)
    };
    let mut local = index
        .as_ref()
        .and_then(|(i, _)| i.window_day(&eligible, at, window));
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
            let (usage, mix) = book.device_window(window, joined);
            day.device_usage = Some(usage);
            day.device_tokens = Some(mix);
        }
        ledger = Some(book);
    }
    let mut result = with_window(&s, &input, at, local.clone(), window)?;
    if rolling || mode == "--team-daily-trial" {
        device_totals(&mut result, &s, at, window, local.as_ref())?;
    }
    // Keep a partial primary-device observation separate from the complete totals.
    // Only a labelled local trial may display it if nobody has a full report.
    if let Some(d) = local.filter(|d| d.partial && valid_day(d, window.end, at)) {
        if let Some(detail) = partial_evidence(&d, unreadable, incomplete) {
            result["localEvidence"] = detail;
        }
    }
    if rolling || matches!(mode, "--team-daily-named" | "--team-daily-trial") {
        name_devices(&mut result, &s, at, window)?;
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
        // Only the private reconciliation includes dashboard-scope counters.
        // The group export above never includes personal account balances.
        let dashboard = dashboard_inventory(
            &s,
            &vault.book.accounts,
            input.pool.as_ref().map_or(at, |p| p.at),
        );
        result = json!({"name":device_name(&me.name)?,"joined":stamp(me.joined),
            "badgeSources":badge_sources(&s, at),
            "dashboardPool":dashboard.map(|p|p.groups),"teamPool":input.pool.as_ref().map(|p|&p.groups),
            "synced":stamp(s.last),"end":stamp(end),"version":pass.as_ref().and_then(timeline::client_version),
            "hasDaily":pass.as_ref().and_then(timeline::daily).is_some(),
            "receiving":s.receiving.len(),"shared":shared.len(),"eligible":eligible.len(),
            "held":s.held.intersection(&shared).count(),"index":ranges(live),"ledger":ranges(&ledger)});
    }
    // Recheck membership and the period if a concurrent desktop sync occurred.
    let check = load(&vault, &path)?.ok_or(CHANGED)?;
    let finished = now();
    if check.book != s.book
        || (!rolling && end_at(finished) != end_at(at))
        || (rolling && finished.saturating_sub(window.end) > 180)
    {
        return Err(CHANGED.into());
    }
    validate_window_scope(&check, &input, finished, window)?;
    Ok(result)
}

fn device_totals(
    result: &mut Value,
    s: &Local,
    at: u64,
    window: ReportWindow,
    local: Option<&ClosedDay>,
) -> Result<()> {
    for (row, d) in result["devices"]
        .as_array_mut()
        .ok_or(CHANGED)?
        .iter_mut()
        .zip(report_devices(s, at, window))
    {
        let day = if d.id == s.device {
            local.cloned()
        } else {
            synced_day(s, d, window)
        };
        if let Some(day) = day.filter(|x| valid_day(x, window.end, at)) {
            if let Some(amount) = day.device_usage {
                row["deviceUsage"] = metrics(amount);
                if let Some([input, read, write, output]) = day.device_tokens.filter(|parts| {
                    parts.iter().map(|&n| n as u128).sum::<u128>() <= amount.1 as u128
                }) {
                    row["deviceUsage"]["tokenMix"] = json!({
                        "input":input,"cacheRead":read,"cacheWrite":write,"output":output
                    });
                }
                row["deviceScannedAt"] = json!(stamp(day.scanned));
            }
        }
    }
    Ok(())
}

fn name_devices(result: &mut Value, s: &Local, at: u64, window: ReportWindow) -> Result<()> {
    let rows = result["devices"].as_array_mut().ok_or(CHANGED)?;
    if rows.len() != report_devices(s, at, window).count() {
        return Err(CHANGED.into());
    }
    for (row, d) in rows.iter_mut().zip(report_devices(s, at, window)) {
        row["displayName"] = json!(device_name(&d.name)?);
        row["primary"] = json!(d.id == s.device);
    }
    Ok(())
}

fn partial_evidence(d: &ClosedDay, unreadable: bool, incomplete: bool) -> Option<Value> {
    let mut models = ModelTotals::default();
    let totals = models.add_day(d);
    let models = models.rows();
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

fn add_capacity(g: &mut Group, reading: Option<(&Quota, u64)>, at: u64) {
    let Some((q, verified)) = reading
        .filter(|(q, _)| matches!(q.status, QuotaStatus::Available | QuotaStatus::LimitReached))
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
    } else if g.hours == 5 {
        // Mirror currentQuota() in pool-health.ts. A passed short reset with
        // a live weekly reading is an estimate, never a verified account.
        if let Some(w) = week.filter(|&w| {
            q.windows.iter().any(|win| {
                win.duration_minutes == Some(300)
                    && win.resets_at.is_some_and(|t| verified < t && t <= at)
                    && (q.status == QuotaStatus::Available || win.used_percent >= 100.0 || w <= 0.0)
            })
        }) {
            g.estimated += 1;
            g.estimated_usable += (w * 6.4).min(100.0);
        }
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
    pool_totals(s, accounts, at, PoolScope::Team)
}

fn dashboard_inventory(s: &Local, accounts: &[Account], at: u64) -> Option<Pool> {
    pool_totals(s, accounts, at, PoolScope::LocalDashboard)
}

#[derive(PartialEq, Eq)]
enum PoolScope {
    Team,
    LocalDashboard,
}

fn pool_totals(s: &Local, accounts: &[Account], at: u64, scope: PoolScope) -> Option<Pool> {
    let team = scope == PoolScope::Team;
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
        if (team && !s.shared(&id)) || (!team && a.archived_at.is_some()) || !seen.insert(id) {
            continue;
        }
        let row = s.base.get(&id).filter(|_| s.shared(&id));
        pool.total += 1;
        if team
            && row?
                .info
                .team_archive
                .as_ref()
                .is_some_and(|m| m.book == s.book && m.archived_at.is_some())
        {
            pool.archived += 1;
            continue;
        }
        if team
            && (s.held.contains(&id)
                || a.archived_at.is_some()
                || a.pending_disconnect().is_some()
                || !row?.info.email.eq_ignore_ascii_case(&a.info.email))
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
        let remote = row.and_then(|r| r.reading.as_ref()).filter(|r| {
            r.device != s.device
                && !s.held.contains(&id)
                && a.pending_disconnect().is_none()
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
                    estimated: 0,
                    estimated_usable: 0.0,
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
        let quota = remote.map(|r| (&r.quota, r.at)).or_else(|| {
            obs.filter(|o| {
                matches!(o.state, ConnectionState::Connected)
                    && !o.identity_unverified
                    && o.online_verified_at.is_some_and(|t| t > 0 && t <= at)
            })
            .and_then(|o| Some((o.quota.as_ref()?, o.online_verified_at?)))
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
    (!team || seen.len() == s.base.keys().filter(|id| s.shared(id)).count()).then_some(pool)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scheduled_four_devices_align_across_heartbeats_without_double_counting() {
        let mut s = crate::device_book::tests::test_local();
        let end = chrono::DateTime::parse_from_rfc3339("2027-01-02T22:00:00+08:00")
            .unwrap()
            .timestamp() as u64;
        let at = end + 72;
        s.last = end - 270;
        s.device_pass = true;
        let input = DailyRequest {
            generation: 0,
            device: s.device,
            version: s.version,
            last_sync: s.last,
            pool: None,
            save: false,
        };
        let day = |end, n, partial| ClosedDay {
            end,
            scanned: end + 4,
            partial,
            models: BTreeMap::from([("gpt-5.6".into(), Counts(n, n * 80, n, 0))]),
            model_cache: BTreeMap::from([("gpt-5.6".into(), n * 60)]),
            device_usage: Some(Counts(n, n * 100, n, 0)),
            device_tokens: Some([10 * n, 80 * n, 0, 10 * n]),
            ..Default::default()
        };
        let machine = |id, report: DeviceReport| -> Machine {
            let cipher = seal(
                &s.key,
                &format!("pass/1/{}/{id}", s.book),
                &serde_json::to_vec(&report).unwrap(),
            )
            .unwrap();
            assert!(cipher.len() <= 2048);
            serde_json::from_value(json!({"id":id,"name":"fixture","primary":id==s.device,
                "seen":end,"joined":end-2*DAY,"performance":cipher}))
            .unwrap()
        };
        let old = machine(
            Uuid::new_v4(),
            timeline::report_fixture(day(end_at(end), 999, false)),
        );
        let early = machine(
            Uuid::new_v4(),
            timeline::rolling_pair(day(end + 60, 50, false), Some(day(end, 2, false))),
        );
        let mid = machine(
            Uuid::new_v4(),
            timeline::rolling_pair(day(end, 3, false), Some(day(end - 60, 40, false))),
        );
        let late = machine(Uuid::new_v4(), timeline::rolling_fixture(day(end, 4, true)));
        s.devices = vec![
            machine(s.device, DeviceReport::default()),
            early.clone(),
            early,
            mid,
            late,
            old,
        ];
        assert!(pending_peer(&s, end + 2, end));
        assert!(!pending_peer(&s, at, end));
        let window = rolling_cutoff(&s, at, at).unwrap();
        assert_eq!(window.end, end);
        let local = day(end, 1, false);
        let mut out = with_window(&s, &input, at, Some(local.clone()), window).unwrap();
        device_totals(&mut out, &s, at, window, Some(&local)).unwrap();
        assert_eq!(out["period"]["startExclusive"], "2027-01-01T22:00:00+08:00");
        assert_eq!(out["period"]["endInclusive"], "2027-01-02T22:00:00+08:00");
        assert_eq!(out["expectedDevices"], 5);
        assert_eq!(out["coveredDevices"], 3);
        assert_eq!(out["usage"]["requests"], 6);
        assert_eq!(out["models"][0]["usage"]["tokens"], 480);
        assert_eq!(out["models"][0]["cacheReadTokens"], 360);
        let rows = out["devices"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .filter_map(|r| r["deviceUsage"]["tokens"].as_u64())
                .collect::<Vec<_>>(),
            [100, 200, 300, 400]
        );
        assert_eq!(rows[3]["status"], "partial");
        assert_eq!(rows[3]["deviceUsage"]["tokenMix"]["cacheRead"], 320);
        assert_eq!(rows[4]["status"], "missing");
        assert!(rows[4]["deviceUsage"].is_null());
        assert!(out.get("badgeSources").is_none());
        assert!(!serde_json::to_string(&badge_sources(&s, at))
            .unwrap()
            .contains("fixture"));
        assert_eq!(
            rolling_cutoff(&s, end + 190, end + 190).unwrap().end,
            end + 190
        );
        assert!(!pending_peer(&s, end + 190, end + 180));
    }

    #[test]
    fn short_reset_estimates_do_not_inflate_verified_accounts() {
        let empty = || {
            serde_json::from_value::<Group>(json!({"plan":"plus","hours":5,"ready":0,
            "count":1,"pending":0,"expired":0,"reported":0,"remaining":0,"usable":0}))
            .unwrap()
        };
        let q: Quota = serde_json::from_value(json!({"status":"available","windows":[
            {"durationMinutes":300,"resetsAt":200,"usedPercent":25},
            {"durationMinutes":10080,"resetsAt":300,"usedPercent":95}]}))
        .unwrap();
        let mut before = empty();
        add_capacity(&mut before, Some((&q, 100)), 199);
        assert_eq!(
            (
                before.reported,
                before.remaining,
                before.usable,
                before.estimated
            ),
            (1, 75.0, 32.0, 0)
        );
        let mut reset = empty();
        add_capacity(&mut reset, Some((&q, 100)), 200);
        assert_eq!(
            (
                reset.reported,
                reset.ready,
                reset.pending,
                reset.estimated,
                reset.estimated_usable
            ),
            (0, 0, 1, 1, 32.0)
        );
        for (at, verified) in [(300, 100), (210, 200)] {
            let mut missing = empty();
            add_capacity(&mut missing, Some((&q, verified)), at);
            assert_eq!(
                (missing.reported, missing.estimated, missing.pending),
                (0, 0, 1)
            );
        }
    }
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
        name_devices(&mut out, &s, at, ReportWindow::closed(at)).unwrap();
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
        assert!(out["models"][0].get("cacheReadTokens").is_none());
        d.model_cache.insert("gpt-internal-alias".into(), 174);
        assert_eq!(
            partial_evidence(&d, false, true).unwrap()["models"][0]["cacheReadTokens"],
            174
        );
        assert_eq!(out["incompleteScope"], true);
        assert!(!out.to_string().contains("internal"));
    }
    #[test]
    fn model_reads_require_complete_coverage() {
        let mut day = ClosedDay {
            models: BTreeMap::from([("gpt-5.6".into(), Counts(1, 100, 1, 0))]),
            model_cache: BTreeMap::from([("gpt-5.6".into(), 0)]),
            ..Default::default()
        };
        let mut complete = ModelTotals::default();
        complete.add_day(&day);
        assert_eq!(complete.rows()[0]["cacheReadTokens"], 0);
        for missing in [BTreeMap::new(), BTreeMap::from([("gpt-5.6".into(), 101)])] {
            let mut totals = ModelTotals::default();
            day.model_cache = missing;
            totals.add_day(&day);
            day.model_cache.insert("gpt-5.6".into(), 50);
            totals.add_day(&day);
            let rows = totals.rows();
            assert_eq!(rows[0]["usage"]["tokens"], 200);
            assert!(rows[0].get("cacheReadTokens").is_none());
        }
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
