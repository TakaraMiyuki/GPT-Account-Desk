use crate::{
    get_account,
    model::{Account, Book, Link},
    usage, AppState, LOCKED,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, sync::Arc, time::Duration};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

// Only explicit reconciliation may rescan the configured sources. Never persist
// from a second process alongside the running desktop.
pub(crate) fn daily_index(
    vault: &crate::Vault,
    path: &Path,
    refresh: bool,
) -> Option<(usage::Index, usage::Identities)> {
    let cache = vault
        .usage_cache_key()
        .read::<StoredUsage>(&path.with_file_name("usage-index.cache"))?;
    let sources = Sources::for_book(&vault.book);
    if !refresh {
        return (cache.sources == sources).then_some((cache.index, sources.identities));
    }
    if cache.sources.selected != sources.selected || cache.sources.profiles != sources.profiles {
        return None;
    }
    let index = usage::Index::try_scan_with_cache(
        None,
        &sources.selected,
        &cache.managed,
        &sources.identities,
    )
    .ok()?;
    Some((index, sources.identities))
}

impl Cache {
    #[cfg(test)]
    pub(crate) fn badge_fixture(generation: u64, folder: &Path) -> Self {
        let selected = vec![usage::Source {
            id: Uuid::new_v4(),
            account_id: None,
            folder: folder.into(),
        }];
        let index = usage::Index::scan(&selected, &[], &Default::default());
        let mut ledger = usage::Ledger::default();
        ledger.ingest(&index);
        Self {
            generation,
            stored: Arc::new(StoredUsage {
                sources: Sources {
                    ownership_version: 7,
                    selected,
                    profiles: vec![],
                    identities: Default::default(),
                },
                managed: vec![],
                index,
                report: Default::default(),
            }),
            ledger: Some(Arc::new(ledger)),
            persisted: true,
        }
    }

    pub(crate) fn rolling_day(
        &self,
        generation: u64,
        eligible: &std::collections::BTreeMap<Uuid, (Uuid, u64)>,
        end: u64,
        at: u64,
    ) -> Option<usage::report_day::ClosedDay> {
        if self.generation != generation {
            return None;
        }
        let i = &self.stored.index;
        if end > at || at - end > 120 {
            return None;
        }
        i.window_day(eligible, at, usage::report_day::Window::trailing(end))
    }

    pub(crate) fn closed_day(
        &self,
        generation: u64,
        eligible: &std::collections::BTreeMap<Uuid, (Uuid, u64)>,
        now: u64,
    ) -> Option<usage::report_day::ClosedDay> {
        if self.generation != generation {
            return None;
        }
        self.stored.index.closed_day(eligible, now)
    }

    pub(crate) fn team_day(
        &self,
        generation: u64,
        eligible: &std::collections::BTreeMap<Uuid, (Uuid, u64)>,
    ) -> Option<usage::team_day::Day> {
        if self.generation != generation {
            return None;
        }
        self.stored.index.team_day(eligible, chrono::Local::now())
    }
    pub(crate) fn ledger(&self, g: u64) -> Option<Arc<usage::Ledger>> {
        if self.generation == g {
            self.ledger.clone()
        } else {
            None
        }
    }

    pub(crate) fn activity(&self, g: u64) -> Option<std::collections::BTreeMap<Uuid, u64>> {
        (self.generation == g).then(|| self.stored.index.last_by_account())
    }
}
pub struct Cache {
    generation: u64,
    stored: Arc<StoredUsage>,
    ledger: Option<Arc<usage::Ledger>>,
    persisted: bool,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Sources {
    // Invalidate caches that used the last observed identity or folder fallback.
    ownership_version: u8,
    selected: Vec<usage::Source>,
    profiles: Vec<(Uuid, Uuid)>,
    identities: usage::Identities,
}

impl Sources {
    fn for_book(book: &Book) -> Self {
        let mut profiles = book
            .accounts
            .iter()
            .filter_map(|row| linked_account(row).map(|link| (row.info.id, link.profile)))
            .collect::<Vec<_>>();
        profiles.sort_unstable();
        Self {
            // Cached indexes from before v5 omit compressed rollouts.
            ownership_version: 7,
            selected: scan_sources(book, crate::codex::local_home().as_deref()),
            profiles,
            identities: known_identities(&book.accounts),
        }
    }
}

#[derive(Deserialize, Serialize)]
struct StoredUsage {
    sources: Sources,
    managed: Vec<usage::Source>,
    index: usage::Index,
    #[serde(skip)]
    report: std::sync::OnceLock<usage::Index>,
}

// The nil UUID represents an automatically discovered directory. Only an
// explicit assignment or opt-out is written to the vault.
fn default_folder(home: &Path) -> Option<std::path::PathBuf> {
    ["sessions", "archived_sessions"]
        .into_iter()
        .find_map(|name| home.join(name).canonicalize().ok().filter(|p| p.is_dir()))
}

fn default_source(book: &Book, home: &Path) -> Option<usage::Source> {
    if book.default_usage_disabled {
        return None;
    }
    let folder = default_folder(home)?;
    if book
        .usage_sources
        .iter()
        .any(|source| same_or_nested(&source.folder, &folder))
    {
        return None;
    }
    Some(usage::Source {
        id: Uuid::nil(),
        account_id: None,
        folder,
    })
}

// An explicit assignment replaces auto-discovery but still enables the default logs.
pub fn default_logs_enabled(book: &Book) -> bool {
    !book.default_usage_disabled
        || crate::codex::local_home()
            .and_then(|home| default_folder(&home))
            .is_some_and(|folder| book.usage_sources.iter().any(|s| s.folder == folder))
}

pub fn selected_sources(book: &Book) -> Vec<usage::Source> {
    let mut selected = book.usage_sources.clone();
    selected.extend(crate::codex::local_home().and_then(|home| default_source(book, &home)));
    selected
}

// Show a single default source in settings. Its archive follows removal and
// reconnect, but a manual assignment for sessions alone must not label archives.
fn scan_sources(book: &Book, home: Option<&Path>) -> Vec<usage::Source> {
    let mut selected = book.usage_sources.clone();
    let Some(home) = home else { return selected };
    selected.extend(default_source(book, home));
    let Ok(sessions) = home.join("sessions").canonicalize() else {
        return selected;
    };
    if !selected.iter().any(|s| s.folder == sessions) {
        return selected;
    }
    if let Ok(folder) = home.join("archived_sessions").canonicalize() {
        if folder.is_dir() && !selected.iter().any(|s| same_or_nested(&s.folder, &folder)) {
            selected.push(usage::Source {
                id: Uuid::nil(),
                account_id: None,
                folder,
            });
        }
    }
    selected
}

fn linked_account(row: &Account) -> Option<&Link> {
    row.link.as_ref().filter(|link| {
        link.pending_disconnect.is_none() && row.info.email.eq_ignore_ascii_case(&link.email)
    })
}

pub fn managed_sources(state: &AppState, accounts: &[Account]) -> Vec<usage::Source> {
    let Ok(profiles_root) = state.profiles.canonicalize() else {
        return Vec::new();
    };
    let mut sources = Vec::new();
    for row in accounts {
        let Some(link) = linked_account(row) else {
            continue;
        };
        let profile = profiles_root.join(link.profile.to_string());
        for name in ["sessions", "archived_sessions"] {
            let Ok(folder) = profile.join(name).canonicalize() else {
                continue;
            };
            if folder.starts_with(&profile) && folder.is_dir() {
                sources.push(usage::Source {
                    id: link.profile,
                    account_id: Some(row.info.id),
                    folder,
                });
            }
        }
    }
    sources.sort_unstable_by(|left, right| left.folder.cmp(&right.folder));
    sources
}

#[tauri::command]
pub async fn add_usage_source(
    app: AppHandle,
    account: Option<Uuid>,
    use_default: bool,
) -> Result<Option<Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let generation = {
            let mut inner = state.guard()?;
            inner.vault()?;
            inner.generation
        };
        let sessions = crate::codex::local_home().and_then(|home| default_folder(&home));
        let path = if use_default {
            sessions
                .filter(|path| path.is_dir())
                .ok_or("未找到默认 Codex 日志目录，请手动选择。")?
        } else {
            let mut picker = app.dialog().file().set_title("选择 Codex 会话日志目录");
            if let Some(sessions) = sessions.filter(|path| path.is_dir()) {
                picker = picker.set_directory(sessions);
            }
            let Some(selected) = picker.blocking_pick_folder() else {
                return Ok(None);
            };
            selected.into_path().map_err(|_| "请选择本机文件夹。")?
        };
        let folder = path.canonicalize().map_err(|_| "无法访问该日志目录。")?;
        let mut inner = state.guard()?;
        inner.expire();
        if generation != inner.generation {
            return Err(LOCKED.into());
        }
        let vault = inner.vault()?;
        if let Some(id) = account {
            get_account(&vault.book.accounts, id)?;
        }
        let mut book = vault.book.clone();
        if book
            .usage_sources
            .iter()
            .any(|source| same_or_nested(&source.folder, &folder))
        {
            return Err("该目录和现有日志来源重叠，请先移除原来源。".into());
        }
        if use_default {
            book.default_usage_disabled = account.is_some();
        }
        if !use_default || account.is_some() {
            book.usage_sources.push(usage::Source {
                id: Uuid::new_v4(),
                account_id: account,
                folder,
            });
        }
        vault.commit(&state.path, book)?;
        vault.activity();
        state.clear_usage_cache();
        Ok(Some(state.view(&inner)))
    })
    .await
    .map_err(|_| "无法选择 Codex 日志文件夹。")?
}

fn same_or_nested(left: &Path, right: &Path) -> bool {
    let left = left.to_string_lossy().to_ascii_lowercase();
    let right = right.to_string_lossy().to_ascii_lowercase();
    let left = Path::new(&left);
    let right = Path::new(&right);
    left.starts_with(right) || right.starts_with(left)
}

#[tauri::command]
pub fn assign_usage_source(
    state: State<AppState>,
    id: Uuid,
    account: Option<Uuid>,
) -> Result<Value, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    if let Some(id) = account {
        get_account(&vault.book.accounts, id)?;
    }
    let mut book = vault.book.clone();
    if id.is_nil() {
        let mut source = crate::codex::local_home()
            .and_then(|home| default_source(&book, &home))
            .ok_or("找不到默认日志目录。")?;
        source.id = Uuid::new_v4();
        source.account_id = account;
        book.default_usage_disabled = true;
        book.usage_sources.push(source);
    } else {
        let source = book
            .usage_sources
            .iter_mut()
            .find(|source| source.id == id)
            .ok_or("找不到该日志来源。")?;
        source.account_id = account;
    }
    vault.commit(&state.path, book)?;
    vault.activity();
    state.clear_usage_cache();
    Ok(state.view(&inner))
}

#[tauri::command]
pub fn remove_usage_source(state: State<AppState>, id: Uuid) -> Result<Value, String> {
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    let mut book = vault.book.clone();
    if id.is_nil()
        || book.usage_sources.iter().any(|s| {
            s.id == id
                && crate::codex::local_home()
                    .and_then(|home| default_folder(&home))
                    .as_ref()
                    == Some(&s.folder)
        })
    {
        book.default_usage_disabled = true;
    }
    book.usage_sources.retain(|source| source.id != id);
    vault.commit(&state.path, book)?;
    vault.activity();
    state.clear_usage_cache();
    Ok(state.view(&inner))
}

fn known_identities(accounts: &[Account]) -> usage::Identities {
    let mut result = usage::Identities::default();
    for row in accounts {
        if let Some(owner) = &row.owner {
            result
                .users
                .entry(owner.user_id.clone())
                .and_modify(|current| *current = None)
                .or_insert(Some((row.info.id, owner.workspace_id.clone())));
        }
        if row.link.is_some() && linked_account(row).is_none() {
            continue;
        }
        let id = row.info.id;
        for &pair in &row.desktop_windows {
            result.add_window(pair, id);
        }
        for &week in &row.desktop_weeks {
            result.add_week(week, id);
        }
        for obs in row
            .desktop
            .iter()
            .chain(row.link.iter().map(|link| &link.observation))
        {
            if let Some(pair) = usage::reset_pair(obs) {
                result.add_window(pair, id);
            } else if let Some(week) = usage::weekly_reading(obs) {
                if row.owner.as_ref().is_some_and(|anchor| {
                    obs.user_id.as_ref() == Some(&anchor.user_id)
                        && obs.workspace_id == anchor.workspace_id
                }) && obs
                    .email
                    .as_deref()
                    .is_some_and(|e| e.eq_ignore_ascii_case(&row.info.email))
                {
                    result.add_week(week, id);
                } else {
                    result.block_week(week);
                }
            }
        }
        if let Some(link) = &row.link {
            for sample in &link.quota_history {
                if let (Some(short), Some(week)) = (sample.2, sample.4) {
                    result.add_window((short, week), id);
                }
            }
        }
    }
    result
}

#[test]
fn desktop_archive_respects_opt_out_and_explicit_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let mut book = Book::default();
    let archive = home.join("archived_sessions");
    std::fs::create_dir(&archive).unwrap();
    let archive = archive.canonicalize().unwrap();
    assert_eq!(scan_sources(&book, Some(home))[0].folder, archive);
    assert!(usage::desktop_folders(Some(home)).contains(&archive));
    std::fs::create_dir(home.join("sessions")).unwrap();
    let auto = scan_sources(&book, Some(home));
    assert_eq!(auto.len(), 2);
    assert_eq!(auto[1].folder, archive);
    book.default_usage_disabled = true;
    assert!(scan_sources(&book, Some(home)).is_empty());
    let mut manual = auto[0].clone();
    manual.id = Uuid::new_v4();
    manual.account_id = Some(Uuid::new_v4());
    book.usage_sources.push(manual);
    let reconnected = scan_sources(&book, Some(home));
    assert_eq!(reconnected.len(), 2);
    assert_eq!(reconnected[1].account_id, None);
    book.usage_sources.push(usage::Source {
        id: Uuid::new_v4(),
        account_id: Some(Uuid::new_v4()),
        folder: archive,
    });
    assert_eq!(scan_sources(&book, Some(home)), book.usage_sources);
}

#[test]
fn encrypted_owner_survives_quarantine_and_duplicate_owners_are_ambiguous() {
    let (mut rows, _) = crate::import::plan(
        "one@example.com----example----\ntwo@example.com----example----",
        &[],
        &Default::default(),
    )
    .unwrap();
    let id = rows[0].info.id;
    let observation = serde_json::from_value(serde_json::json!({
        "state":"connected","email":rows[0].info.email,"checkedAt":1,"onlineVerifiedAt":1,"userId":"first","workspaceId":"one"
    })).unwrap();
    crate::ownership::pin(&mut rows[0], &observation);
    assert!(
        crate::ownership::validate(&rows, rows[1].info.id, Some("first"), Some("one")).is_err()
    );
    let mut changed = observation;
    changed.user_id = Some("other".into());
    crate::ownership::pin(&mut rows[0], &changed);
    assert_eq!(
        known_identities(&rows).users["first"],
        Some((id, Some("one".to_owned())))
    );
    let directory = tempfile::tempdir().unwrap();
    let mut vault = crate::Vault::new("synthetic-owner").unwrap();
    vault.book.accounts = rows;
    let path = directory.path().join("vault");
    vault.write(&path, &vault.book).unwrap();
    let mut rows = crate::Vault::from_file(&path, "synthetic-owner")
        .unwrap()
        .book
        .accounts;
    assert_eq!(
        known_identities(&rows).users["first"],
        Some((id, Some("one".to_owned())))
    );
    rows[1].owner = rows[0].owner.clone();
    assert_eq!(known_identities(&rows).users["first"], None);
}

#[test]
fn single_week_survives_rollover_and_never_replaces_a_verified_pair() {
    let (mut rows, _) = crate::import::plan(
        "one@example.com----example----\ntwo@example.com----example----",
        &[],
        &Default::default(),
    )
    .unwrap();
    let obs = |at: u64, week: u64| {
        serde_json::from_value::<crate::model::Observation>(serde_json::json!({
        "state":"connected","email":"one@example.com","userId":"qa","workspaceId":"scope","checkedAt":at,"onlineVerifiedAt":at,
        "quota":{"status":"available","windows":[{"durationMinutes":10080,"resetsAt":week,"usedPercent":10}]}
    })).unwrap()
    };
    let row = &mut rows[0];
    let at = 1700000000;
    let week = at + 3600;
    let mut untrusted = obs(at, week);
    untrusted.identity_unverified = true;
    crate::ownership::pin(row, &untrusted);
    assert!(row.desktop_weeks.is_empty());
    crate::ownership::pin(row, &obs(at, week));
    crate::ownership::pin(row, &obs(at + 1, week));
    crate::ownership::pin(row, &obs(week + 1, week + 604800));
    assert_eq!(row.desktop_weeks, vec![week, week + 604800]);
    assert!(row.desktop_windows.is_empty());
    let id = row.info.id;
    let data = serde_json::to_value(&rows).unwrap();
    let mut previous = data.clone();
    previous[0].as_object_mut().unwrap().remove("desktopWeeks");
    assert!(serde_json::from_value::<Vec<Account>>(previous).unwrap()[0]
        .desktop_weeks
        .is_empty());
    let mut restored = serde_json::from_value::<Vec<Account>>(data).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let source = usage::Source {
        id: Uuid::nil(),
        folder: dir.path().to_owned(),
        account_id: None,
    };
    let msg = serde_json::json!({"type":"event_msg","timestamp":"2023-11-14T22:13:20Z","payload":{
        "type":"token_count","info":{"last_token_usage":{"input_tokens":100,"output_tokens":5}},
        "rate_limits":{"limit_id":"codex","primary":{"window_minutes":10080,"resets_at":week}}
    }});
    std::fs::write(dir.path().join("rollout-usage.jsonl"), format!("{msg}\n")).unwrap();
    let scan = |rows: &[Account]| {
        let ids = known_identities(rows);
        let index = usage::Index::scan(std::slice::from_ref(&source), &[], &ids);
        let mut ledger = usage::Ledger::default();
        ledger.ingest(&index);
        serde_json::to_value(ledger.receipt_summary_for(&ids)).unwrap()
    };
    assert_eq!(
        scan(&restored)["accounts"][id.to_string()]["weeklyInferred"],
        1
    );
    restored[1].desktop_windows.push((at + 600, week));
    assert_eq!(scan(&restored)["unassigned"], 1);
}

#[test]
fn receipt_keeps_verified_pairs_after_chart_rollover_but_rejects_ambiguity() {
    use serde_json::json;
    let (mut rows, _) = crate::import::plan(
        "first@example.com----example----\nsecond@example.com----example----",
        &[],
        &Default::default(),
    )
    .unwrap();
    let id = rows[0].info.id;
    let at = 1_700_000_000u64;
    let old = (at + 600, at + 32_000);
    let verified = |n: u64| {
        serde_json::from_value::<crate::model::Observation>(json!({
            "state":"connected","email":"first@example.com","userId":"owner","checkedAt":at+n,
            "onlineVerifiedAt":at+n,"quota":{"status":"available","windows":[
                {"durationMinutes":300,"usedPercent":10,"resetsAt":old.0+n},
                {"durationMinutes":10080,"usedPercent":12,"resetsAt":old.1+n}
            ]}
        }))
        .unwrap()
    };
    rows[0].link = Some(
        serde_json::from_value(json!({
            "profile":Uuid::new_v4(),"email":"first@example.com","observation":verified(86400),
            "quotaHistory":[[at,10,old.0,12,old.1]]
        }))
        .unwrap(),
    );
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("vault");
    let mut vault = crate::Vault::new("synthetic-receipt").unwrap();
    vault.book.accounts = rows;
    vault.write(&path, &vault.book).unwrap();
    let mut rows = crate::Vault::from_file(&path, "synthetic-receipt")
        .unwrap()
        .book
        .accounts;
    let later = verified(120 * 86400);
    crate::ownership::pin(&mut rows[0], &later);
    crate::ownership::pin(&mut rows[0], &later);
    let mut unverified = verified(121 * 86400);
    unverified.identity_unverified = true;
    assert!(crate::quota::sample(&unverified).is_none());
    crate::ownership::pin(&mut rows[0], &unverified);
    rows[0].record_desktop(later.clone());
    let link = rows[0].link.as_mut().unwrap();
    link.quota_history.clear();
    link.observation = later;
    assert_eq!(rows[0].desktop_windows.len(), 3);
    let source = usage::Source {
        id: Uuid::nil(),
        account_id: None,
        folder: folder.path().to_owned(),
    };
    let msg = json!({"type":"event_msg","timestamp":"2023-11-14T22:13:20Z","payload":{
        "type":"token_count","info":{"last_token_usage":{"input_tokens":1000,"output_tokens":100}},
        "rate_limits":{"limit_id":"codex","primary":{"window_minutes":300,"resets_at":old.0},
          "secondary":{"window_minutes":10080,"resets_at":old.1}}}});
    std::fs::write(
        folder.path().join("rollout-old.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"type":"turn_context","payload":{"model":"gpt-6.3-astra"}}),
            msg
        ),
    )
    .unwrap();
    let scan = |rows: &[Account]| {
        let index = usage::Index::scan(std::slice::from_ref(&source), &[], &known_identities(rows));
        let mut ledger = usage::Ledger::default();
        ledger.ingest(&index);
        serde_json::to_value(ledger.receipt_summary()).unwrap()
    };
    let report = scan(&rows);
    assert_eq!(report["accounts"][id.to_string()]["cost"], 0.012);
    assert_eq!(report["unassigned"], 0);
    rows[1].desktop_windows.push(old);
    let ambiguous = scan(&rows);
    assert_eq!(ambiguous["accounts"], json!({}));
    assert_eq!(ambiguous["unassigned"], 1);
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageRead {
    Cached,
    Refresh,
    Force,
    // Internal only. A previous-minute scan is too old even if less than 60s old.
    #[serde(skip)]
    Badge {
        generation: u64,
        end: u64,
    },
}

pub(crate) async fn refresh_badge(app: AppHandle, generation: u64, end: u64) {
    // Use the normal incremental scanner and its single-writer lock. A scan
    // failure must not prevent the heartbeat or make an old reading look new.
    let _ = read_usage(app, UsageRead::Badge { generation, end }, |_, _| {
        Ok(Some(()))
    })
    .await;
}

#[tauri::command]
pub async fn local_usage(
    app: AppHandle,
    query: usage::Query,
    mode: UsageRead,
) -> Result<Option<usage::LocalUsage>, String> {
    read_usage(app, mode, move |stored, ledger| {
        let ledger = ledger?;
        Ok(stored.map(|s| {
            s.report
                .get_or_init(|| ledger.report_index_for(&s.index, &s.sources.identities))
                .query(&query)
        }))
    })
    .await
}

#[tauri::command]
pub async fn account_usage_totals(
    app: AppHandle,
    mode: UsageRead,
) -> Result<Option<usage::ReceiptSummary>, String> {
    read_usage(app, mode, |stored, ledger| {
        let ids = stored.map(|s| &s.sources.identities);
        Ok(Some(ledger?.receipt_summary_for(
            ids.unwrap_or(&usage::Identities::default()),
        )))
    })
    .await
}

pub(crate) async fn team_total(app: AppHandle, joined: i64) -> Result<Option<u64>, String> {
    read_usage(app, UsageRead::Refresh, move |_, ledger| {
        Ok(Some(ledger?.team_cost_micros(joined)))
    })
    .await
}

async fn read_usage<T: Send + 'static>(
    app: AppHandle,
    mode: UsageRead,
    read: impl FnOnce(Option<&StoredUsage>, Result<&usage::Ledger, String>) -> Result<Option<T>, String>
        + Send
        + 'static,
) -> Result<Option<T>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _scan = if matches!(mode, UsageRead::Cached) {
            None
        } else {
            Some(state.usage_scan.lock().map_err(|_| "无法启动用量扫描。")?)
        };
        let (generation, sources, key, (ledger_key, ledger_path)) = {
            let mut inner = state.guard()?;
            inner.expire();
            let generation = inner.generation;
            if matches!(mode, UsageRead::Badge { generation: expected, .. } if generation != expected) {
                return Err(LOCKED.into());
            }
            let vault = inner.vault()?;
            (
                generation,
                Sources::for_book(&vault.book),
                vault.usage_cache_key(),
                vault.ledger_store(&state.path)?,
            )
        };
        let cache_file = state.path.with_file_name("usage-index.cache");
        let (previous, persisted, history) = state
            .usage_cache
            .lock()
            .map_err(|_| "无法读取用量缓存。")?
            .as_ref()
            .filter(|cache| generation == cache.generation && sources == cache.stored.sources)
            .map(|cache| {
                (
                    Some(Arc::clone(&cache.stored)),
                    cache.persisted,
                    cache.ledger.clone(),
                )
            })
            .unwrap_or((None, true, None));
        let ledger_missing = history.is_none();
        let mut ledger = history
            .map(Ok)
            .unwrap_or_else(|| usage::Ledger::load(&ledger_key, &ledger_path).map(Arc::new));
        let previous = previous.or_else(|| {
            key.read::<StoredUsage>(&cache_file)
                .filter(|stored| stored.sources == sources)
                .map(Arc::new)
        });

        let mut scanned = false;
        let stored = if matches!(mode, UsageRead::Cached) {
            let Some(stored) = previous.clone() else {
                let result = read(None, ledger.as_deref().map_err(Clone::clone));
                let mut inner = state.guard()?;
                inner.expire();
                if inner.generation != generation {
                    return Err(LOCKED.into());
                }
                return result;
            };
            stored
        } else {
            let managed = {
                let mut inner = state.guard()?;
                inner.expire();
                if inner.generation != generation {
                    return Err(LOCKED.into());
                }
                managed_sources(&state, &inner.vault()?.book.accounts)
            };
            if let Some(previous) = previous.as_ref().filter(|previous| {
                (match mode {
                    UsageRead::Badge { end, .. } => previous.index.scan_second().is_some_and(|t| t >= end),
                    UsageRead::Refresh => previous.index.is_recent(Duration::from_secs(60)),
                    _ => false,
                })
                    && previous.index.has_event_keys()
                    && !ledger_missing
                    && previous.managed == managed
            }) {
                Arc::clone(previous)
            } else {
                let index = usage::Index::try_scan_with_cache(
                    previous
                        .as_deref()
                        .filter(|_| !matches!(mode, UsageRead::Force))
                        .map(|stored| &stored.index),
                    &sources.selected,
                    &managed,
                    &sources.identities,
                )
                .map_err(|_| "日志在扫描期间发生变化，本次未更新统计，请稍后重试。".to_string())?;
                // The append-only ledger retains charges missing from a partial scan.
                // Do not reject new charges from healthy sources on every future scan.
                scanned = true;
                Arc::new(StoredUsage {
                    sources,
                    managed,
                    index,
                    report: Default::default(),
                })
            }
        };

        let write_needed = scanned
            && (!persisted
                || !previous.as_ref().is_some_and(|prior| {
                    prior.managed == stored.managed && stored.index.shares_snapshot(&prior.index)
                }));
        // The scan mutex serializes writers. A cache hit, lock or source removal
        // must never truncate the independent account history.
        let ledger_changed = scanned
            && (write_needed || ledger_missing)
            && ledger
                .as_mut()
                .is_ok_and(|history| Arc::make_mut(history).ingest(&stored.index));
        {
            let mut inner = state.guard()?;
            inner.expire();
            if inner.generation != generation {
                return Err(LOCKED.into());
            }
            if Sources::for_book(&inner.vault()?.book) != stored.sources {
                return Err("日志来源已变更，请刷新。".into());
            }
            if ledger_changed {
                if let Ok(history) = &ledger {
                    if ledger_key.write(&ledger_path, history.as_ref()).is_err() {
                        // Never report uncommitted charges. The next scan retries from disk.
                        ledger = Err("无法保存消费账本，已保留上次入账记录。".into());
                    }
                }
            }
            let mut cache = state.usage_cache.lock().map_err(|_| "无法保存用量缓存。")?;
            if scanned
                || cache.as_ref().is_none_or(|cache| {
                    cache.generation != generation || cache.stored.sources != stored.sources
                })
            {
                *cache = Some(Cache {
                    generation,
                    stored: Arc::clone(&stored),
                    ledger: ledger.as_ref().ok().cloned(),
                    persisted: !write_needed,
                });
            }
        }
        // Retry failed writes on a later scan, even if its files are unchanged.
        if write_needed && key.write(&cache_file, stored.as_ref()).is_ok() {
            let mut cache = state.usage_cache.lock().map_err(|_| "无法保存用量缓存。")?;
            if let Some(current) = cache.as_mut().filter(|c| Arc::ptr_eq(&c.stored, &stored)) {
                current.persisted = true;
            }
        }
        let result = read(Some(&stored), ledger.as_deref().map_err(Clone::clone));
        let mut inner = state.guard()?;
        inner.expire();
        if inner.generation != generation {
            return Err(LOCKED.into());
        }
        if Sources::for_book(&inner.vault()?.book) != stored.sources {
            return Err("日志来源已变更，请刷新。".into());
        }
        result
    })
    .await
    .map_err(|_| "无法统计 Codex 会话日志。")?
}
