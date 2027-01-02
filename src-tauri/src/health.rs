//! Local-only history. No requests to Codex or the team service.
mod scan;
use crate::{model::now, vault::Vault, AppState, LOCKED};
pub(crate) use scan::Scanner;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use uuid::Uuid;

const DAY: u64 = 86400;
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
struct Switch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
    id: Uuid,
    // An annotation for the previous account only. Never use it as a confirmed switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manual: Option<Uuid>,
    at: u64,
    end: Option<u64>,
    target: Option<Uuid>,
    team: bool,
    team_number: Option<u64>,
    result: String,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
struct Event {
    at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manual: Option<Uuid>,
    turn: String,
    account: Option<Uuid>,
    basis: String,
    model: String,
    effort: String,
    kind: String,
    delay: Option<f64>,
    short: Option<f64>,
    week: Option<f64>,
    outcome: String,
}
#[derive(Serialize)]
struct HistoryEvent {
    id: String,
    #[serde(flatten)]
    event: Event,
}
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
struct Journal {
    switches: Vec<Switch>,
    // Retain the old field for journal compatibility. The scheduler never reads it.
    #[serde(default)]
    paused: BTreeMap<Uuid, u64>,
    events: BTreeMap<String, Event>,
}
impl Journal {
    fn prune(&mut self, time: u64) {
        self.paused.retain(|_, until| *until > time);
        self.switches
            .retain(|s| s.at >= time.saturating_sub(30 * DAY));
        self.events
            .retain(|_, e| e.at >= time.saturating_sub(7 * DAY));
        if self.switches.len() > 2000 {
            self.switches.drain(..self.switches.len() - 2000);
        }
    }
    fn update<T>(
        vault: &Vault,
        path: &Path,
        change: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, String> {
        let (key, file) = vault.health_store(path)?;
        let mut journal: Self = if file.try_exists().map_err(|_| "无法访问历史记录")? {
            key.read(&file)
                .ok_or("本地历史记录无法读取，已保留原文件")?
        } else {
            Self::default()
        };
        let before = journal.clone();
        journal.prune(now());
        let result = change(&mut journal);
        if before != journal {
            key.write(&file, &journal)?;
        }
        Ok(result)
    }
}

fn change_log<T>(
    state: &AppState,
    generation: u64,
    change: impl FnOnce(&mut Journal) -> T,
) -> Result<T, String> {
    let mut inner = state.guard()?;
    inner.expire();
    if generation != inner.generation {
        return Err(LOCKED.into());
    }
    Journal::update(inner.vault()?, &state.path, change)
}
pub(crate) fn start_switch(
    state: &AppState,
    generation: u64,
    target: Option<Uuid>,
    team_number: Option<u64>,
) -> Option<Uuid> {
    start_login(state, generation, target, team_number, None).ok()
}
pub(crate) fn start_login(
    state: &AppState,
    generation: u64,
    target: Option<Uuid>,
    team_number: Option<u64>,
    mode: Option<&str>,
) -> Result<Uuid, String> {
    change_log(state, generation, |j| {
        let id = Uuid::new_v4();
        j.switches.push(Switch {
            id,
            mode: mode.map(str::to_owned),
            manual: None,
            at: now(),
            end: None,
            target,
            team: target.is_none(),
            team_number,
            result: "pending".into(),
        });
        id
    })
}
pub(crate) fn finish_switch(state: &AppState, generation: u64, id: Option<Uuid>, success: bool) {
    finish_switch_as(
        state,
        generation,
        id,
        if success { "success" } else { "failed" },
    );
}
pub(crate) fn finish_switch_as(
    state: &AppState,
    generation: u64,
    id: Option<Uuid>,
    outcome: &'static str,
) {
    if let Some(id) = id {
        let _ = finish_login(state, generation, id, outcome);
    }
}
pub(crate) fn finish_login(
    state: &AppState,
    generation: u64,
    id: Uuid,
    outcome: &str,
) -> Result<(), String> {
    change_log(state, generation, |j| {
        let row = j
            .switches
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or("未找到登录记录")?;
        row.end = Some(now());
        row.result = outcome.into();
        Ok(())
    })?
}
pub(crate) fn verified(state: &AppState, generation: u64, id: Uuid) {
    let _ = change_log(state, generation, |j| {
        if j.switches
            .last()
            .is_some_and(|s| s.target == Some(id) && s.result == "verified")
        {
            return;
        }
        j.switches.push(Switch {
            id: Uuid::new_v4(),
            mode: None,
            manual: None,
            at: now(),
            end: Some(now()),
            target: Some(id),
            team: false,
            team_number: None,
            result: "verified".into(),
        });
    });
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryTarget {
    Previous(Uuid),
    Event(String),
    Turn { event: String, ids: Vec<String> },
}

impl Journal {
    fn label(
        &mut self,
        target: HistoryTarget,
        account: Option<Uuid>,
        expected: Option<Uuid>,
        exists: impl Fn(Uuid) -> bool,
    ) -> Result<(), String> {
        const GONE: &str = "记录已过期，请刷新历史记录。";
        let manual = match target {
            HistoryTarget::Previous(id) => {
                let i = self.switches.iter().position(|s| s.id == id).ok_or(GONE)?;
                if self.switches[..i]
                    .iter()
                    .rev()
                    .find(|s| s.mode.as_deref() != Some("independent"))
                    .is_some_and(|s| {
                        matches!(
                            s.result.as_str(),
                            "success" | "verified" | "cleanup" | "recovered"
                        )
                    })
                    && account.is_some()
                {
                    return Err("上次账号已有确认记录。".into());
                }
                &mut self.switches[i].manual
            }
            HistoryTarget::Event(key) => {
                let e = self.events.get_mut(&key).ok_or(GONE)?;
                if account.is_some() && e.manual.is_none() && e.account.is_some_and(&exists) {
                    return Err("此条记录已匹配账号，请刷新查看。".into());
                }
                &mut e.manual
            }
            HistoryTarget::Turn { event, mut ids } => {
                let id = account
                    .filter(|id| exists(*id))
                    .ok_or("请选择有效的本地账号。")?;
                let anchor = self.events.get(&event).ok_or(GONE)?;
                if expected.is_some() || anchor.account.is_some() || anchor.manual.is_some() {
                    return Err("当前记录已有账号，请刷新后再试。".into());
                }
                // Check the entire preview before changing anything. Journal::update
                // persists mutations even when a closure returns a nested Err.
                let eligible = self
                    .events
                    .iter()
                    .filter(|(_, e)| {
                        e.turn == anchor.turn && e.account.is_none() && e.manual.is_none()
                    })
                    .map(|(key, _)| key);
                ids.sort_unstable();
                if !eligible.eq(ids.iter()) {
                    return Err("本轮未归属记录已变化，请刷新后重新选择。".into());
                }
                for key in ids {
                    self.events.get_mut(&key).expect("validated event").manual = Some(id);
                }
                return Ok(());
            }
        };
        if *manual != expected {
            return Err("标注已变化，请刷新后再试。".into());
        }
        if account.is_some_and(|id| !exists(id)) {
            return Err("所选账号已移除。".into());
        }
        *manual = account;
        Ok(())
    }
}

#[tauri::command]
pub fn label_history(
    window: WebviewWindow,
    state: State<'_, AppState>,
    generation: u64,
    target: HistoryTarget,
    account: Option<Uuid>,
    expected: Option<Uuid>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在主窗口标注历史记录。".into());
    }
    let mut inner = state.guard()?;
    inner.expire();
    if generation != inner.generation {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    if !crate::usage_commands::default_logs_enabled(&vault.book)
        && !matches!(target, HistoryTarget::Previous(_))
    {
        return Err("默认 Codex 日志已停用。".into());
    }
    Journal::update(vault, &state.path, |j| {
        j.label(target, account, expected, |id| {
            vault.book.accounts.iter().any(|a| a.info.id == id)
        })
    })?
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct FollowUp {
    count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_use: Option<u64>,
}

// Only send summaries for visible logins, never the full per-account ledger.
fn follow_ups(
    switches: &[Switch],
    times: &BTreeMap<Uuid, Vec<u64>>,
    at: u64,
) -> BTreeMap<Uuid, FollowUp> {
    let mut result = BTreeMap::new();
    let mut until = BTreeMap::new();
    let mut rows: Vec<_> = switches
        .iter()
        .filter(|s| s.at <= at && matches!(s.result.as_str(), "success" | "cleanup" | "recovered"))
        .collect();
    rows.sort_by_key(|s| s.at);
    for row in rows.into_iter().rev() {
        let Some(id) = row.target else { continue };
        let end = until.insert(id, row.at).unwrap_or(at.saturating_add(1));
        let entries = times.get(&id).map(Vec::as_slice).unwrap_or_default();
        let first = entries.partition_point(|&t| t < row.at);
        let last = entries.partition_point(|&t| t < end);
        let range = &entries[first..last];
        result.insert(
            row.id,
            FollowUp {
                count: range.len(),
                last_use: range.last().copied(),
            },
        );
    }
    result
}

#[test]
fn history_counts_exclude_failed_logins_other_accounts_and_future_requests() {
    let owner = Uuid::new_v4();
    let row = |at, result: &str| Switch {
        at,
        id: Uuid::new_v4(),
        target: Some(owner),
        result: result.into(),
        manual: None,
        mode: None,
        team: false,
        team_number: None,
        end: None,
    };
    let rows = [
        row(10, "success"),
        row(16, "failed"),
        row(20, "success"),
        row(20, "cleanup"),
    ];
    let times = BTreeMap::from([
        (owner, vec![9, 10, 18, 20, 21, 22]),
        (Uuid::new_v4(), vec![12]),
    ]);
    let counts = follow_ups(&rows, &times, 21);
    assert_eq!(counts.len(), 3);
    assert_eq!(
        counts[&rows[0].id],
        FollowUp {
            count: 2,
            last_use: Some(18)
        }
    );
    assert_eq!(
        counts[&rows[2].id],
        FollowUp {
            count: 0,
            last_use: None
        }
    );
    assert_eq!(
        counts[&rows[3].id],
        FollowUp {
            count: 2,
            last_use: Some(21)
        }
    );
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    #[serde(skip_serializing_if = "Option::is_none")]
    requests: Option<BTreeMap<Uuid, FollowUp>>,
    at: u64,
    warnings: Vec<String>,
    switches: Vec<Switch>,
    events: Vec<HistoryEvent>,
    oldest: Option<u64>,
}
#[tauri::command]
pub async fn read_history(
    window: WebviewWindow,
    app: AppHandle,
    generation: u64,
    include_logs: bool,
    include_usage: Option<bool>,
) -> Result<Report, String> {
    if window.label() != "main" {
        return Err("请在主窗口查看历史记录".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        // Read the local ledger only on request. Never scan log directories here.
        let mut warnings = Vec::new();
        if !include_logs {
            let requests = if include_usage == Some(true) {
                let (key, file) = {
                    let mut inner = state.guard()?;
                    inner.expire();
                    if inner.generation != generation {
                        return Err(LOCKED.into());
                    }
                    inner.vault()?.ledger_store(&state.path)?
                };
                match crate::usage::Ledger::load(&key, &file) {
                    Ok(ledger) => Some(ledger.request_times(now().saturating_sub(30 * DAY))),
                    Err(_) => {
                        warnings.push("用量账本读取失败，暂不展示请求数。".into());
                        None
                    }
                }
            } else {
                None
            };
            let at = now();
            return change_log(&state, generation, |j| Report {
                requests: requests
                    .as_ref()
                    .map(|times| follow_ups(&j.switches, times, at)),
                at,
                warnings,
                switches: j.switches.clone(),
                events: vec![],
                oldest: None,
            });
        }
        let mut scanner = state.health_scan.lock().map_err(|_| "历史记录暂不可用")?;
        let snapshot = || {
            let mut inner = state.guard()?;
            inner.expire();
            if generation != inner.generation {
                return Err::<_, String>(LOCKED.into());
            }
            let book = &inner.vault()?.book;
            Ok((
                crate::usage_commands::default_logs_enabled(book),
                scan::Owners::new(&book.accounts),
            ))
        };
        let time = now();
        let (enabled, owners) = snapshot()?;

        let mut oldest = None;
        let mut events = BTreeMap::new();
        if !enabled {
            *scanner = Scanner::default();
            warnings.push("默认 Codex 日志已停用，未扫描。可在用量统计恢复默认目录。".into());
        } else if let Some(home) = crate::codex::local_home() {
            events = scanner.collect(&home, &owners, time, &mut warnings, &mut oldest);
        } else {
            warnings.push("未找到 Codex 主目录。".into());
        }
        let mut inner = state.guard()?;
        inner.expire();
        if generation != inner.generation {
            return Err(LOCKED.into());
        }
        let vault = inner.vault()?;
        if enabled != crate::usage_commands::default_logs_enabled(&vault.book)
            || owners != scan::Owners::new(&vault.book.accounts)
        {
            return Err("账号信息已变化，请重新读取".into());
        }
        Journal::update(vault, &state.path, |j| {
            for (key, mut event) in events {
                if let Some(old) = j.events.get(&key) {
                    // Keep user labels separate from the source attribution, even on rescan.
                    event.manual = old.manual;
                    // A rotated database can take away the outcome, or a
                    // moved rollout can take away the corroborating sample.
                    if event.outcome.is_empty() {
                        event.outcome.clone_from(&old.outcome);
                    }
                    if event.basis == "unknown"
                        && event.week.is_none()
                        && old
                            .account
                            .is_some_and(|id| vault.book.accounts.iter().any(|a| a.info.id == id))
                    {
                        event.account = old.account;
                        event.basis.clone_from(&old.basis);
                        event.short = old.short;
                        event.week = old.week;
                    }
                }
                j.events.insert(key, event);
            }
            let mut events = if enabled {
                j.events
                    .iter()
                    .map(|(id, event)| HistoryEvent {
                        id: id.clone(),
                        event: event.clone(),
                    })
                    .collect::<Vec<_>>()
            } else {
                vec![]
            };
            events.sort_by_key(|e| std::cmp::Reverse(e.event.at));
            Report {
                requests: None,
                at: time,
                warnings,
                switches: j.switches.clone(),
                events,
                oldest,
            }
        })
    })
    .await
    .map_err(|_| "历史记录读取失败")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_labels_match_the_full_preview_and_leave_other_records_untouched() {
        let id = Uuid::new_v4();
        let prior = Uuid::new_v4();
        let sample = serde_json::json!({"at":100,"turn":"same","account":null,"basis":"unknown",
            "model":"sample","effort":"high","kind":"capacity","outcome":"completed"});
        let mut j: Journal = serde_json::from_value(serde_json::json!({
            "switches":[], "events":{"a":sample,"b":sample,"known":sample,"manual":sample,"other":sample}
        })).unwrap();
        j.events.get_mut("known").unwrap().account = Some(prior);
        j.events.get_mut("manual").unwrap().manual = Some(prior);
        j.events.get_mut("other").unwrap().turn = "different".into();
        j.events.get_mut("b").unwrap().kind = "completed".into();
        let target = |ids: &[&str]| HistoryTarget::Turn {
            event: "a".into(),
            ids: ids.iter().map(|v| v.to_string()).collect(),
        };
        let exists = |v| v == id;
        let before = j.clone();
        for keys in [
            &["a"][..],
            &["a", "other"],
            &["a", "a"],
            &["a", "b", "known"],
            &["a", "b", "manual"],
        ] {
            assert!(j.label(target(keys), Some(id), None, exists).is_err());
            assert!(j == before);
        }
        let both = || target(&["b", "a"]);
        assert!(j.label(both(), None, None, exists).is_err());
        assert!(j.label(both(), Some(prior), None, exists).is_err());
        assert!(j == before);
        j.label(both(), Some(id), None, exists).unwrap();
        for key in ["known", "manual", "other"] {
            assert_eq!(j.events[key], before.events[key]);
        }
        for key in ["a", "b"] {
            assert_eq!(j.events[key].account, None);
            assert_eq!(j.events[key].manual, Some(id));
        }
        assert!(j.label(both(), Some(id), None, exists).is_err());
        j.label(HistoryTarget::Event("b".into()), None, Some(id), exists)
            .unwrap();
        assert_eq!(j.events["a"].manual, Some(id));
        assert_eq!(j.events["b"].manual, None);
    }

    #[test]
    fn manual_labels_are_local_reversible_and_guarded() {
        let id = Uuid::new_v4();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let row = serde_json::json!({"at":123,"turn":"turn","account":null,"basis":"unknown",
            "model":"sample","effort":"high","kind":"capacity","outcome":"interrupted"});
        let mut journal: Journal = serde_json::from_value(serde_json::json!({
            "switches":[
                {"id":first,"at":123,"team":false,"target":id,"result":"success"},
                {"id":second,"at":125,"team":false,"target":id,"result":"failed"}
            ],
            "events":{"one":row,"two":row}
        }))
        .unwrap();
        let exists = |v| v == id;
        let key = || HistoryTarget::Event("one".into());
        assert!(journal
            .label(key(), Some(Uuid::new_v4()), None, exists)
            .is_err());
        journal.label(key(), Some(id), None, exists).unwrap();
        assert_eq!(journal.events["two"].manual, None);
        assert_eq!(journal.events["one"].account, None);
        assert!(journal.label(key(), None, None, exists).is_err());
        journal
            .label(HistoryTarget::Previous(first), Some(id), None, exists)
            .unwrap();
        assert!(journal
            .label(HistoryTarget::Previous(second), Some(id), None, exists)
            .is_err());
        let mut decoded: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        assert_eq!(decoded.switches[0].manual, Some(id));
        assert_eq!(decoded.events["one"].manual, Some(id));
        decoded.label(key(), None, Some(id), exists).unwrap();
        decoded.events.get_mut("one").unwrap().account = Some(id);
        assert!(decoded.label(key(), Some(id), None, exists).is_err());
        assert_eq!(decoded.events["one"].manual, None);
        decoded.prune(31 * DAY);
        assert!(decoded.label(key(), Some(id), None, exists).is_err());
    }
}
