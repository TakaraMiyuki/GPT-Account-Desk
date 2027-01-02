//! User-initiated, local-only team statement. Never serialize a device, account,
//! timeline or raw log, even to the dialog preview.
use super::*;
use crate::usage::report_day::{
    end_at, public_model, ClosedDay, Counts, Window as ReportWindow, DAY,
};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
pub(crate) mod command;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DailyRequest {
    generation: u64,
    device: Uuid,
    version: i64,
    last_sync: u64,
    pool: Option<Pool>,
    save: bool,
}

// Only the numeric output of the dashboard's accountPool calculation is accepted.
// No frontend-provided strings, filenames, events or usage values are written verbatim.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pool {
    at: u64,
    total: u32,
    archived: u32,
    frozen: u32,
    disabled: u32,
    free: u32,
    unknown: u32,
    groups: Vec<Group>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Group {
    plan: String,
    count: u32,
    ready: u32,
    expired: u32,
    pending: u32,
    reported: u32,
    #[serde(default)]
    estimated: u32,
    #[serde(default)]
    estimated_usable: f64,
    remaining: f64,
    usable: f64,
    hours: u32,
}

impl Pool {
    fn valid(&self, accounts: usize, archived: usize, at: u64) -> bool {
        let mut seen = HashSet::new();
        let mut count = [
            self.archived,
            self.frozen,
            self.disabled,
            self.free,
            self.unknown,
        ]
        .into_iter()
        .map(u64::from)
        .sum::<u64>();
        for g in &self.groups {
            if !matches!(
                g.plan.as_str(),
                "go" | "plus"
                    | "business"
                    | "pro200"
                    | "pro500"
                    | "pro"
                    | "enterprise"
                    | "edu"
                    | "other"
            ) || !seen.insert(&g.plan)
                || g.hours != if g.plan == "plus" { 5 } else { 168 }
                || g.count == 0
                || g.ready as u64 + g.pending as u64 + g.expired as u64 > g.count as u64
                || g.reported as u64 + g.estimated as u64 + g.expired as u64 > g.count as u64
                || g.estimated > g.pending
                || (g.hours != 5 && g.estimated != 0)
                || !(0.0..=g.estimated as f64 * 100.0).contains(&g.estimated_usable)
                || g.ready > g.reported
                || g.usable > g.ready as f64 * 100.0
                || !(0.0..=g.reported as f64 * 100.0).contains(&g.remaining)
                || !(0.0..=g.remaining + 0.000001).contains(&g.usable)
            {
                return false;
            }
            count += u64::from(g.count);
        }
        count == u64::from(self.total)
            && self.total as usize == accounts
            && self.archived as usize == archived
            && self.at <= at
            && at - self.at <= 300
    }
}

fn stamp(seconds: u64) -> String {
    chrono::DateTime::from_timestamp(seconds as i64, 0)
        .unwrap()
        .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
        .to_rfc3339()
}
fn metrics(c: Counts) -> Value {
    json!({"requests":c.0,"tokens":c.1,"costMicrosUsd":c.2,"unpriced":c.3})
}

fn activity(s: &Local, window: ReportWindow) -> Vec<Value> {
    use crate::account_activity::Kind;
    let mut changes = vec![];
    let mut seen = HashSet::new();
    for (index, (id, row)) in s.base.iter().filter(|(id, _)| s.shared(id)).enumerate() {
        if s.held.contains(id) {
            continue;
        }
        let alias = index + 1;
        let mut record = |time: u64, event: Uuid, label: &'static str| {
            if window.bounds(1).contains(&time) && seen.insert(event) {
                changes.push((time, alias, label));
            }
        };
        if let Some(m) = row.info.team_archive.as_ref().filter(|m| m.book == s.book) {
            if let Some(time) = m.archived_at {
                record(time, m.change, "archived");
            }
        }
        for e in row.visible_history(false, vec![]) {
            let label = match e.kind {
                Kind::Email => "emailUpdated",
                Kind::Rebind => "rebindUpdated",
                Kind::Plan => "planEdited",
                Kind::Available => "available",
                Kind::Unavailable => "unavailable",
                Kind::Frozen => "frozen",
                Kind::Unchecked => "unchecked",
                _ => continue,
            };
            record(e.at, e.id, label);
        }
    }
    changes.sort_unstable_by(|a, b| b.cmp(a));
    changes.dedup();
    changes
        .into_iter()
        .take(4)
        .map(|(at, n, kind)| {
            json!({
                "at":stamp(at),"alias":format!("A-{n:02}"),"kind":kind
            })
        })
        .collect()
}

fn valid_day(day: &ClosedDay, end: u64, at: u64) -> bool {
    day.end == end
        && day.scanned >= end
        && day.scanned <= at
        && day.models.len() <= 8
        && day.weekly_inferred as u128 <= day.models.values().map(|c| c.0 as u128).sum::<u128>()
        && day.device_usage.is_none_or(|c| {
            c.0 <= 1_000_000_000
                && c.1 <= 1_000_000_000_000_000
                && c.2 <= 1_000_000_000_000_000
                && c.3 <= c.0
                && (c.0 > 0 || c == Counts::default())
        })
        && day.models.values().all(|c| {
            c.0 > 0
                && c.3 <= c.0
                && c.0 <= 1_000_000_000
                && c.1 <= 1_000_000_000_000_000
                && c.2 <= 1_000_000_000_000_000
        })
}

fn build(s: &Local, input: &DailyRequest, at: u64) -> Result<Value> {
    with_local(s, input, at, None)
}

fn report_devices(s: &Local, at: u64, window: ReportWindow) -> impl Iterator<Item = &Machine> {
    let end = window.bounds(1).end;
    let mut seen = HashSet::new();
    s.devices.iter().filter(move |d| {
        !d.suspended && d.joined < end && d.end.is_none_or(|t| t > at) && seen.insert(d.id)
    })
}

fn validate_scope(s: &Local, input: &DailyRequest, at: u64) -> Result<()> {
    validate_window_scope(s, input, at, ReportWindow::closed(at))
}

fn validate_window_scope(
    s: &Local,
    input: &DailyRequest,
    at: u64,
    window: ReportWindow,
) -> Result<()> {
    if !s.primary
        || s.external()
        || !s.device_pass
        || s.parked.is_some()
        || s.leaving
        || s.leave_requested
        || s.expires.is_some_and(|e| e <= at)
        || !s
            .devices
            .iter()
            .any(|d| d.id == s.device && d.primary && !d.suspended && d.end.is_none_or(|e| e > at))
    {
        return Err("请在已启用设备工牌的团队主设备上导出。".into());
    }
    if input.device != s.device
        || input.version != s.version
        || input.last_sync != s.last
        || (!window.rolling && s.last < window.end)
        || s.last > at
        || at - s.last > 1800
    {
        return Err("请完成一次团队同步，再重新预览日报。".into());
    }
    if let Some(pool) = &input.pool {
        let shared = s.base.iter().filter(|(id, _)| s.shared(id));
        let archived = shared
            .clone()
            .filter(|(_, r)| {
                r.info
                    .team_archive
                    .as_ref()
                    .is_some_and(|m| m.book == s.book && m.archived_at.is_some())
            })
            .count();
        if !pool.valid(shared.count(), archived, at) {
            return Err("账号池数据已变化，请同步后重新生成。".into());
        }
    }

    Ok(())
}

fn with_local(s: &Local, input: &DailyRequest, at: u64, local: Option<ClosedDay>) -> Result<Value> {
    with_window(s, input, at, local, ReportWindow::closed(at))
}

fn synced_day(s: &Local, d: &Machine, window: ReportWindow) -> Option<ClosedDay> {
    let report = s.performance(d)?;
    if window.rolling {
        timeline::rolling_days(&report).find(|day| day.end == window.end)
    } else {
        timeline::daily(&report)
    }
}

#[derive(Default)]
struct ModelTotals(BTreeMap<String, (Counts, Option<u64>)>);

impl ModelTotals {
    fn add_day(&mut self, day: &ClosedDay) -> Counts {
        let mut subtotal = Counts::default();
        for (name, &counts) in &day.models {
            let (sum, read) = self
                .0
                .entry(public_model(name).into())
                .or_insert((Counts::default(), Some(0)));
            sum.merge(counts);
            subtotal.merge(counts);
            // Only show a count when it covers the same requests as the total.
            let part = day
                .model_cache
                .get(name)
                .copied()
                .filter(|&n| n <= counts.1);
            *read = read.zip(part).map(|(a, b)| a.saturating_add(b));
        }
        subtotal
    }

    fn rows(self) -> Vec<Value> {
        let mut ranked: Vec<_> = self.0.into_iter().collect();
        ranked.sort_by_key(|(_, (c, _))| std::cmp::Reverse(c.1));
        ranked
            .into_iter()
            .map(|(model, (c, read))| {
                let mut row = json!({"model":model,"usage":metrics(c)});
                if let Some(n) = read {
                    row["cacheReadTokens"] = json!(n);
                }
                row
            })
            .collect()
    }
}

fn with_window(
    s: &Local,
    input: &DailyRequest,
    at: u64,
    mut local: Option<ClosedDay>,
    window: ReportWindow,
) -> Result<Value> {
    validate_window_scope(s, input, at, window)?;
    let end = window.end;
    if end < DAY || end > at || (window.rolling && at - end > 180) {
        return Err(CHANGED.into());
    }
    let mut devices = vec![];
    let mut models = ModelTotals::default();
    let mut total = Counts::default();
    let mut hours = Some([0u64; 24]);
    let mut covered = 0;
    let mut folded = false;
    for d in report_devices(s, at, window) {
        let alias = format!("D-{:02}", devices.len() + 1);
        let synced = synced_day(s, d, window);
        let source = if d.id == s.device {
            local
                .take()
                .filter(|current| {
                    !synced.as_ref().is_some_and(|old| {
                        valid_day(old, end, at)
                            && !old.partial
                            && (current.partial
                                || !valid_day(current, end, at)
                                || old.scanned > current.scanned)
                    })
                })
                .or(synced)
        } else {
            synced
        };
        let Some(day) = source else {
            devices.push(json!({"alias":alias,"status":"missing"}));
            continue;
        };
        if !valid_day(&day, end, at) || day.partial {
            let status = if day.end != end {
                "outOfPeriod"
            } else if day.partial {
                "partial"
            } else {
                "invalid"
            };
            devices.push(json!({"alias":alias,"status":status}));
            continue;
        }
        let subtotal = models.add_day(&day);
        if let (Some(all), Some(local)) = (
            &mut hours,
            day.hours
                .filter(|h| h.iter().map(|&n| n as u128).sum::<u128>() == subtotal.1 as u128),
        ) {
            for (a, b) in all.iter_mut().zip(local) {
                *a = a.saturating_add(b);
            }
        } else {
            hours = None;
        }
        folded |= day.folded;
        total.merge(subtotal);
        covered += 1;
        let mut row = json!({"alias":alias,"status":"ok","scannedAt":stamp(day.scanned),"usage":metrics(subtotal)});
        if day.weekly_inferred > 0 {
            row["weeklyInferred"] = json!(day.weekly_inferred);
        }
        devices.push(row);
    }
    let rows = models.rows();
    let period = if window.rolling {
        json!({"mode":"rolling24h","startExclusive":stamp(end-DAY),"endInclusive":stamp(end),"timeZone":"Asia/Shanghai"})
    } else {
        json!({"start":stamp(end-DAY),"endExclusive":stamp(end),"timeZone":"Asia/Shanghai"})
    };
    Ok(json!({
        "schemaVersion":2, "scope":"team-accounts", "generatedAt":stamp(at),
        "period":period,
        "coveredDevices":covered, "expectedDevices":devices.len(), "devices":devices,
        "usage":(covered>0).then(||metrics(total)), "models":rows, "modelsFolded":folded,
        "hourlyTokens":hours.filter(|_|covered>0),"pool":input.pool,"events":activity(s,window)
    }))
}

#[tauri::command]
pub(crate) async fn team_daily(
    window: tauri::WebviewWindow,
    app: AppHandle,
    request: DailyRequest,
) -> Result<Value> {
    if window.label() != "main" {
        return Err("请在主窗口导出日报。".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let read = |v: &mut Vault| {
            let s = load(v, &state.path)?.ok_or("请先加入团队。")?;
            build(&s, &request, now())
        };
        let report = unlocked(&state, request.generation, read)?;
        if !request.save {
            return Ok(report);
        }
        if report["usage"].is_null() {
            return Err("没有完成本期扫描的设备，请刷新用量后同步。".into());
        }
        let day = &report["period"]["start"].as_str().ok_or(BAD)?[..10];
        let selection = crate::selected_path(
            app.dialog()
                .file()
                .add_filter("团队日报", &["json"])
                .set_file_name(format!("Account-Desk-{day}.json"))
                .blocking_save_file(),
        )?;
        let Some(path) = selection else {
            return Ok(Value::Null);
        };
        if path
            .extension()
            .is_none_or(|e| !e.eq_ignore_ascii_case("json"))
        {
            return Err("请保存为 .json 文件。".into());
        }
        // A dialog may outlive the unlock, membership, sync scope or 05:00 boundary.
        unlocked(&state, request.generation, |v| {
            let latest = read(v)?;
            if latest["period"] != report["period"] || latest["devices"] != report["devices"] {
                return Err("统计范围已更新，请重新预览。".into());
            }
            let bytes = serde_json::to_vec_pretty(&latest).map_err(|_| BAD)?;
            crate::vault::write_atomic(&path, &bytes)
                .map_err(|_| "无法写入日报，请选择其他目录。")?;
            Ok(latest)
        })
    })
    .await
    .map_err(|_| "无法生成团队日报。")?
}

#[cfg(test)]
mod tests {
    use super::super::tests::{subscription_account, test_local};
    use super::*;
    fn machine(s: &Local, id: Uuid, day: Option<ClosedDay>) -> Machine {
        let mut machine:Machine=serde_json::from_value(json!({
            "id":id,"primary":id==s.device,"name":"private-machine","seen":s.last,"joined":s.last-2*DAY
        })).unwrap();
        if let Some(day) = day {
            let report = timeline::report_fixture(day);
            let sealed = seal(
                &s.key,
                &format!("pass/1/{}/{id}", s.book),
                &serde_json::to_vec(&report).unwrap(),
            )
            .unwrap();
            assert!(sealed.len() <= 2048);
            machine.performance = Some(sealed);
        }
        machine
    }
    fn setup() -> (Local, DailyRequest, u64) {
        let mut s = test_local();
        let at = chrono::DateTime::parse_from_rfc3339("2027-01-02T05:10:00+08:00")
            .unwrap()
            .timestamp() as u64;
        s.last = at - 30;
        s.device_pass = true;
        let input = DailyRequest {
            generation: 1,
            device: s.device,
            version: s.version,
            last_sync: s.last,
            pool: None,
            save: false,
        };
        let mut hourly = [0; 24];
        hourly[23] = 100;
        let d = ClosedDay {
            end: end_at(at),
            scanned: at - 60,
            models: BTreeMap::from([
                ("gpt-6.2-sol".into(), Counts(2, 95, 999, 0)),
                ("gpt-private-server".into(), Counts(1, 5, 0, 1)),
            ]),
            hours: Some(hourly),
            ..Default::default()
        };
        let me = machine(&s, s.device, Some(d.clone()));
        s.devices = vec![
            me.clone(),
            me,
            machine(&s, Uuid::new_v4(), Some(d.clone())),
            machine(&s, Uuid::new_v4(), None),
            machine(
                &s,
                Uuid::new_v4(),
                Some(ClosedDay {
                    partial: true,
                    ..d.clone()
                }),
            ),
            machine(
                &s,
                Uuid::new_v4(),
                Some(ClosedDay {
                    end: d.end - DAY,
                    ..d.clone()
                }),
            ),
            Machine {
                suspended: true,
                ..machine(&s, Uuid::new_v4(), Some(d.clone()))
            },
            Machine {
                joined: d.end,
                ..machine(&s, Uuid::new_v4(), Some(d.clone()))
            },
        ];
        (s, input, at)
    }

    #[test]
    fn roundtrip_deduplicates_filters_and_redacts() {
        let (s, input, at) = setup();
        let out = build(&s, &input, at).unwrap();
        assert_eq!(out["period"]["start"], "2027-01-01T05:00:00+08:00");
        assert_eq!(out["period"]["endExclusive"], "2027-01-02T05:00:00+08:00");
        assert_eq!(out["expectedDevices"], 5);
        assert_eq!(out["coveredDevices"], 2);
        assert_eq!(out["usage"], metrics(Counts(6, 200, 1998, 2)));
        assert_eq!(out["models"][0]["model"], "gpt-6.2-sol");
        assert_eq!(out["models"][1]["model"], "other");
        assert_eq!(out["models"][1]["usage"]["unpriced"], 2);
        assert_eq!(out["hourlyTokens"][23], 200);
        assert_eq!(out["devices"][2]["status"], "missing");
        assert_eq!(out["devices"][3]["status"], "partial");
        assert_eq!(out["devices"][4]["status"], "outOfPeriod");
        let raw = out.to_string();
        assert!(
            !raw.contains("private")
                && !raw.contains(&s.device.to_string())
                && !raw.contains(&s.book.to_string())
        );
        assert_eq!(out, build(&s, &input, at).unwrap());
    }

    #[test]
    fn rolling_uses_a_common_fresh_cutoff_and_never_a_legacy_total() {
        let (mut s, input, at) = setup();
        let mut day = timeline::daily(&s.performance(&s.devices[0]).unwrap()).unwrap();
        let latest = command::rolling_cutoff(&s, at + 21, at + 20).unwrap();
        assert_eq!(latest.end, at + 20);
        let empty = with_window(&s, &input, at + 21, None, latest).unwrap();
        assert_eq!(empty["coveredDevices"], 0);
        assert!(empty["usage"].is_null());
        assert!(command::rolling_cutoff(&s, at + 181, at).is_err());
        day.end = at;
        day.scanned = at;
        let id = s.devices[2].id;
        let report = timeline::rolling_fixture(day.clone());
        assert!(timeline::daily(&report).is_none());
        s.devices[2].performance = Some(
            seal(
                &s.key,
                &format!("pass/1/{}/{id}", s.book),
                &serde_json::to_vec(&report).unwrap(),
            )
            .unwrap(),
        );
        let common = command::rolling_cutoff(&s, at + 21, at + 20).unwrap();
        assert_eq!(common.end, at);
        let out = with_window(&s, &input, at + 21, Some(day), common).unwrap();
        assert_eq!(out["period"]["mode"], "rolling24h");
        assert_eq!(out["period"]["startExclusive"], stamp(at - DAY));
        assert_eq!(out["period"]["endInclusive"], stamp(at));
        assert_eq!(out["coveredDevices"], 2);
        assert_eq!(out["usage"]["requests"], 6);
        assert_eq!(
            command::rolling_cutoff(&s, at + 125, at + 124).unwrap().end,
            at + 124
        );
    }

    #[test]
    fn recheck_export_scope_and_prefer_valid_complete_daily() {
        let (mut s, input, at) = setup();
        s.devices.truncate(1);
        let complete = build(&s, &input, at).unwrap();
        let mut invalid = timeline::daily(&s.performance(&s.devices[0]).unwrap()).unwrap();
        invalid.scanned = at + 1;
        let out = with_local(&s, &input, at, Some(invalid.clone())).unwrap();
        assert_eq!(out, complete);
        let mut valid = invalid.clone();
        valid.scanned = at - 60;
        s.devices[0] = machine(&s, s.device, Some(invalid));
        assert_eq!(with_local(&s, &input, at, Some(valid)).unwrap(), complete);
        s.last += 1;
        assert!(validate_scope(&s, &input, at).is_err());
        s.last = input.last_sync;
        s.device_pass = false;
        assert!(validate_scope(&s, &input, at).is_err());
        s.device_pass = true;
        s.leave_requested = true;
        assert!(validate_scope(&s, &input, at).is_err());
    }

    #[test]
    fn incomplete_or_unauthorized_never_becomes_zero_usage() {
        let (mut s, mut input, at) = setup();
        s.devices.truncate(1);
        s.devices[0].performance = None;
        let out = build(&s, &input, at).unwrap();
        assert!(out["usage"].is_null() && out["hourlyTokens"].is_null());
        assert!(build(&s, &input, at + 1801).is_err());
        s.devices[0].suspended = true;
        assert!(build(&s, &input, at).is_err());
        s.devices[0].suspended = false;
        s.primary = false;
        assert!(build(&s, &input, at).is_err());
        s.primary = true;
        input.device = Uuid::new_v4();
        assert!(build(&s, &input, at).is_err());
    }

    #[test]
    fn event_scope_and_pool_allowlist() {
        use crate::account_activity::Kind;
        let (mut s, mut input, at) = setup();
        let end = end_at(at);
        let a = subscription_account();
        let id = a.info.id;
        let mut p = Portable::local(&a, s.device, None);
        p.events = [
            (0, Kind::Email),
            (1, Kind::Notes),
            (3, Kind::Rebind),
            (8, Kind::Frozen),
            (12, Kind::Plan),
            (15, Kind::Available),
            (DAY + 1, Kind::Email),
        ]
        .into_iter()
        .map(|(ago, kind)| Event {
            actor: Some(s.device),
            id: Uuid::new_v4(),
            at: end - ago,
            kind,
            verdict: None,
        })
        .collect();
        p.info.team_archive = Some(TeamArchive {
            book: s.book,
            revision: 1,
            change: Uuid::new_v4(),
            archived_at: Some(end - 2),
            reason: Some("private".into()),
        });
        s.base.insert(id, p);
        let pool = json!({"at":at,"total":1,"archived":1,"frozen":0,"disabled":0,"free":0,"unknown":0,"groups":[]});
        input.pool = Some(serde_json::from_value(pool.clone()).unwrap());
        let out = build(&s, &input, at).unwrap();
        let events = out["events"].as_array().unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(events[0]["kind"], "archived");
        assert_eq!(events[1]["kind"], "rebindUpdated");
        assert_eq!(events[3]["kind"], "planEdited");
        let live = activity(&s, ReportWindow::trailing(end));
        assert_eq!(live.len(), 4);
        assert_eq!(live[0]["kind"], "emailUpdated");
        assert_eq!(live[0]["at"], stamp(end));
        assert_eq!(live[3]["kind"], "frozen");
        assert!(activity(&s, ReportWindow::trailing(end + DAY)).is_empty());
        assert!(!out.to_string().contains("private") && !out.to_string().contains(&id.to_string()));
        s.held.insert(id);
        assert!(activity(&s, ReportWindow::closed(at)).is_empty());
        let mut invalid = pool;
        invalid["email"] = json!("private");
        assert!(serde_json::from_value::<Pool>(invalid).is_err());
        input.pool.as_mut().unwrap().archived = 0;
        assert!(build(&s, &input, at).is_err());
    }

    // Offline contract check. Generate the dashboard fixture with tools/team-daily-test.mjs first.
    #[test]
    #[ignore = "writes an isolated sample for the report renderer"]
    fn export_daily_example() {
        use crate::account_activity::Kind;
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.qa/team-daily");
        let (mut s, mut input, at) = setup();
        let end = end_at(at);
        let mut pool: Pool =
            serde_json::from_slice(&std::fs::read(dir.join("pool.json")).unwrap()).unwrap();
        pool.at = at;
        input.pool = Some(pool);
        s.devices.clear();
        for (i, models) in [
            vec![("gpt-6.2-sol", Counts(246, 7420000, 18960000, 0))],
            vec![("gpt-6.2-astra", Counts(187, 5260000, 14320000, 0))],
            vec![
                ("gpt-6.2-sol", Counts(90, 3000000, 7900000, 0)),
                ("gpt-5.6", Counts(31, 680000, 1780000, 0)),
            ],
            vec![("gpt-5.6", Counts(58, 2060000, 5400000, 0))],
            vec![],
        ]
        .into_iter()
        .enumerate()
        {
            let id = if i == 0 { s.device } else { Uuid::new_v4() };
            let tokens = models.iter().map(|(_, c)| c.1).sum::<u64>();
            let cumulative = [
                0, 1, 2, 5, 26, 83, 192, 220, 234, 285, 324, 446, 509, 532, 574, 694, 780, 845,
                912, 957, 982, 992, 994, 999, 1000,
            ];
            let daily = ClosedDay {
                end,
                scanned: at - 60,
                models: models.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
                hours: Some(std::array::from_fn(|h| {
                    tokens / 1000 * (cumulative[h + 1] - cumulative[h])
                })),
                ..Default::default()
            };
            s.devices.push(machine(&s, id, Some(daily)));
        }
        s.devices.push(machine(&s, Uuid::new_v4(), None));
        let mut account = subscription_account();
        for n in 1..=40 {
            let id = Uuid::from_u128(n);
            account.info.id = id;
            let mut row = Portable::local(&account, s.device, None);
            if n > 36 {
                row.info.team_archive = Some(TeamArchive {
                    book: s.book,
                    revision: 1,
                    change: Uuid::new_v4(),
                    archived_at: Some(if n == 38 {
                        end - 2 * 3600 - 18 * 60
                    } else {
                        end - 2 * DAY
                    }),
                    reason: Some("private-reason".into()),
                });
            }
            for (alias, ago, kind) in [
                (8, 5 * 3600 + 34 * 60, Kind::Rebind),
                (36, 10 * 3600 + 43 * 60, Kind::Plan),
                (33, 12 * 3600 + 52 * 60, Kind::Frozen),
            ] {
                if alias == n {
                    row.events.push(Event {
                        id: Uuid::new_v4(),
                        actor: Some(s.device),
                        kind,
                        at: end - ago,
                        verdict: None,
                    });
                }
            }
            s.base.insert(id, row);
        }
        let out = build(&s, &input, at).unwrap();
        assert_eq!(
            out["usage"],
            metrics(Counts(612, 18_420_000, 48_360_000, 0))
        );
        assert_eq!(out["models"].as_array().unwrap().len(), 3);
        assert_eq!(out["events"].as_array().unwrap().len(), 4);
        assert!(out["hourlyTokens"].is_array());
        let text = serde_json::to_string_pretty(&out).unwrap();
        assert!(!text.contains("private") && !text.contains('@'));
        crate::vault::write_atomic(&dir.join("report.json"), text.as_bytes()).unwrap();
    }
}
