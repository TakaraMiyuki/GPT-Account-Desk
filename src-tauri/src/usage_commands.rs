use crate::{
    get_account,
    model::{Account, Book, Link},
    usage, AppState, LOCKED,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

pub struct Cache {
    generation: u64,
    stored: Arc<StoredUsage>,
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
            ownership_version: 3,
            selected: selected_sources(book),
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
}

// The nil UUID represents an automatically discovered directory. Only an
// explicit assignment or opt-out is written to the vault.
fn default_source(book: &Book) -> Option<usage::Source> {
    if book.default_usage_disabled {
        return None;
    }
    let folder = crate::codex::local_home()?
        .join("sessions")
        .canonicalize()
        .ok()?;
    if !folder.is_dir()
        || book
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

pub fn selected_sources(book: &Book) -> Vec<usage::Source> {
    let mut selected = book.usage_sources.clone();
    selected.extend(default_source(book));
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
        let sessions = crate::codex::local_home().map(|path| path.join("sessions"));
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
            book.default_usage_disabled = true;
        }
        book.usage_sources.push(usage::Source {
            id: Uuid::new_v4(),
            account_id: account,
            folder,
        });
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
        let mut source = default_source(&book).ok_or("找不到默认日志目录。")?;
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
                    .and_then(|home| home.join("sessions").canonicalize().ok())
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
        for obs in row
            .desktop
            .iter()
            .chain(row.link.iter().map(|link| &link.observation))
        {
            if let Some(pair) = usage::reset_pair(obs) {
                result.add_window(pair, id);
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

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageRead {
    Cached,
    Refresh,
    Force,
}

#[tauri::command]
pub async fn local_usage(
    app: AppHandle,
    query: usage::Query,
    mode: UsageRead,
) -> Result<Option<usage::LocalUsage>, String> {
    read_usage(app, mode, move |index| index.query(&query)).await
}

#[tauri::command]
pub async fn account_usage_totals(
    app: AppHandle,
    mode: UsageRead,
) -> Result<Option<BTreeMap<Uuid, usage::Totals>>, String> {
    read_usage(app, mode, usage::Index::account_totals).await
}

async fn read_usage<T: Send + 'static>(
    app: AppHandle,
    mode: UsageRead,
    read: impl FnOnce(&usage::Index) -> T + Send + 'static,
) -> Result<Option<T>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _scan = if matches!(mode, UsageRead::Cached) {
            None
        } else {
            Some(state.usage_scan.lock().map_err(|_| "无法启动用量扫描。")?)
        };
        let (generation, sources, key) = {
            let mut inner = state.guard()?;
            inner.expire();
            let generation = inner.generation;
            let vault = inner.vault()?;
            (
                generation,
                Sources::for_book(&vault.book),
                vault.usage_cache_key(),
            )
        };
        let cache_file = state.path.with_file_name("usage-index.cache");
        let (previous, persisted) = state
            .usage_cache
            .lock()
            .map_err(|_| "无法读取用量缓存。")?
            .as_ref()
            .filter(|cache| generation == cache.generation && sources == cache.stored.sources)
            .map(|cache| (Some(Arc::clone(&cache.stored)), cache.persisted))
            .unwrap_or((None, true));
        let previous = previous.or_else(|| {
            key.read::<StoredUsage>(&cache_file)
                .filter(|stored| stored.sources == sources)
                .map(Arc::new)
        });

        let mut scanned = false;
        let stored = if matches!(mode, UsageRead::Cached) {
            let Some(stored) = previous.clone() else {
                return Ok(None);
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
                matches!(mode, UsageRead::Refresh)
                    && previous.managed == managed
                    && previous.index.is_recent(Duration::from_secs(60))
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
                if previous.as_ref().is_some_and(|prior| {
                    index.inaccessible > prior.index.inaccessible
                        || prior.managed.iter().any(|source| !managed.contains(source))
                }) {
                    return Err("部分日志暂时无法读取，已保留上次统计。".into());
                }
                scanned = true;
                Arc::new(StoredUsage {
                    sources,
                    managed,
                    index,
                })
            }
        };

        let write_needed = scanned
            && (!persisted
                || !previous.as_ref().is_some_and(|prior| {
                    prior.managed == stored.managed && stored.index.shares_snapshot(&prior.index)
                }));
        {
            let mut inner = state.guard()?;
            inner.expire();
            if inner.generation != generation {
                return Err(LOCKED.into());
            }
            if Sources::for_book(&inner.vault()?.book) != stored.sources {
                return Err("日志来源已变更，请刷新。".into());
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
        let result = read(&stored.index);
        let mut inner = state.guard()?;
        inner.expire();
        if inner.generation != generation {
            return Err(LOCKED.into());
        }
        if Sources::for_book(&inner.vault()?.book) != stored.sources {
            return Err("日志来源已变更，请刷新。".into());
        }
        Ok(Some(result))
    })
    .await
    .map_err(|_| "无法统计 Codex 会话日志。")?
}
