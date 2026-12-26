//! Persist the intent before touching a managed home. Once an intent exists,
//! logout may already have run. Recovery must never issue it a second time.
use crate::{get_account_mut, model::Account, release_profile, AppState, Vault};
use serde_json::Value;
use std::{fs, io::ErrorKind, path::Path};
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;

pub fn absent(home: &Path) -> bool {
    matches!(fs::symlink_metadata(home), Err(e) if e.kind() == ErrorKind::NotFound)
}

pub fn owned_directory(root: &Path, home: &Path) -> bool {
    fn plain(path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|meta| {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return false;
                } // reparse point
            }
            meta.is_dir() && !meta.is_symlink()
        })
    }
    home.parent() == Some(root)
        && plain(root)
        && plain(home)
        && fs::canonicalize(home)
            .ok()
            .zip(fs::canonicalize(root).ok())
            .is_some_and(|(path, root)| {
                path.parent() == Some(&root) && path.file_name() == home.file_name()
            })
}

pub fn clear_local(root: &Path, home: &Path) -> bool {
    absent(home)
        || (owned_directory(root, home) && crate::vault::remove_dir_all_retry(home).is_ok())
}

#[derive(Clone, Copy)]
struct Intent {
    id: Uuid,
    profile: Uuid,
    nonce: Uuid,
}

pub fn ensure_exclusive(accounts: &[Account], id: Uuid, profile: Uuid) -> Result<(), String> {
    if accounts.iter().any(|other| {
        other.info.id != id
            && other
                .link
                .as_ref()
                .is_some_and(|link| link.profile == profile)
    }) {
        return Err("多个账号指向同一授权目录，已停止清理。".into());
    }
    Ok(())
}

fn prepare(
    vault: &mut Vault,
    path: &Path,
    id: Uuid,
    profile: Uuid,
    recovery: Option<Uuid>,
) -> Result<Intent, String> {
    let mut book = vault.book.clone();
    ensure_exclusive(&book.accounts, id, profile)?;
    let row = get_account_mut(&mut book.accounts, id)?;
    let link = row.link.as_ref().ok_or("这个账号尚未连接。")?;
    if link.profile != profile || link.pending_disconnect != recovery {
        return Err("授权或断开状态已变化，请重新确认。".into());
    }
    // Legacy records may predate plan persistence. Preserve verified data
    // when removing the only local copy of the observation.
    if row.info.plan == crate::model::Plan::Unknown {
        row.info.remember_cli_plan(&link.observation);
    }
    let nonce = recovery.unwrap_or_else(Uuid::new_v4);
    if recovery.is_none() {
        row.info.tracked_quota = row.tracked_quota();
        row.info.review_confirmed = false;
        row.desktop = None;
        row.link.as_mut().unwrap().pending_disconnect = Some(nonce);
        vault.commit(path, book)?;
    }
    Ok(Intent { id, profile, nonce })
}

fn finish(row: &mut Account, intent: Intent) -> bool {
    if row.info.id != intent.id
        || !row.link.as_ref().is_some_and(|link| {
            link.profile == intent.profile && link.pending_disconnect == Some(intent.nonce)
        })
    {
        return false;
    }
    row.link = None;
    row.desktop = None;
    row.desktop_windows.clear();
    true
}

// Access denied and an interrupted logout are both inconclusive. Leave the
// original intent visible for explicit local-only cleanup in Account Details.
pub fn recover(vault: &mut Vault, path: &Path, profiles: &Path) -> Result<(), String> {
    if !vault
        .book
        .accounts
        .iter()
        .any(|row| row.pending_disconnect().is_some())
    {
        return Ok(());
    }
    let mut book = vault.book.clone();
    let mut changed = false;
    for row in &mut book.accounts {
        let Some(nonce) = row.pending_disconnect() else {
            continue;
        };
        let profile = row.link.as_ref().unwrap().profile;
        if absent(&profiles.join(profile.to_string())) {
            let id = row.info.id;
            changed |= finish(row, Intent { id, profile, nonce });
        }
    }
    if changed {
        // If the file is still held read-only, retain the original journal
        // and let the user open the rest of the book while recovery is pending.
        vault
            .commit(path, book)
            .map_err(|_| "无法保存断开结果，已保留待核对状态。请检查账号库的写入权限。")?;
    }
    Ok(())
}

// Run independently of WebView timers. The same durable intent handles
// local edits, incoming freezes and accounts that were blocked before upgrade.
pub async fn drain_blocked(app: AppHandle) {
    let state = app.state::<AppState>();
    let mut previous = Vec::new();
    let mut checked = std::time::Instant::now();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let (links, frozen) = state
            .guard()
            .ok()
            .and_then(|inner| {
                let vault = inner.current.as_ref()?;
                let frozen = vault
                    .book
                    .accounts
                    .iter()
                    .filter(|r| r.info.availability == crate::Availability::Frozen)
                    .map(|r| r.info.id)
                    .collect::<Vec<_>>();
                Some((
                    vault
                        .book
                        .accounts
                        .iter()
                        .filter(|r| r.is_manually_unavailable() && r.pending_disconnect().is_none())
                        .filter_map(|r| Some((r.info.id, r.link.as_ref()?.profile)))
                        .collect::<Vec<_>>(),
                    frozen,
                ))
            })
            .unwrap_or_default();
        if !frozen.is_empty() && (frozen != previous || checked.elapsed().as_secs() >= 30) {
            if let Some(window) = app.get_webview_window("main") {
                let _ = crate::quick_switch::revoke_frozen(&window, &state, None).await;
            }
            checked = std::time::Instant::now();
        }
        previous = frozen;
        for (id, profile) in links {
            let _ =
                disconnect_codex(app.clone(), state.clone(), id, profile, None, Some(true)).await;
        }
    }
}

#[tauri::command]
pub async fn disconnect_codex(
    app: AppHandle,
    state: State<'_, AppState>,
    id: Uuid,
    profile: Uuid,
    recovery: Option<Uuid>,
    blocked_only: Option<bool>,
) -> Result<Value, String> {
    let _job = state.codex_jobs.start(crate::CodexJob::Disconnect(id))?;
    let mut exe = state.guard()?.codex_exe.clone();
    if recovery.is_none()
        && blocked_only != Some(true)
        && !absent(&state.profile(profile))
        && exe.as_ref().is_none_or(|file| !file.is_file())
    {
        exe = crate::resolve_codex_exe(&state).await;
    }
    let (exe, intent, proxy) = {
        let mut inner = state.guard()?;
        if recovery.is_none()
            && blocked_only != Some(true)
            && !absent(&state.profile(profile))
            && exe.as_ref().is_none_or(|file| !file.is_file())
        {
            return Err("请先在设置中恢复 Codex CLI 路径。".into());
        }
        let vault = inner.vault()?;
        if blocked_only == Some(true)
            && !crate::get_account(&vault.book.accounts, id)?.is_manually_unavailable()
        {
            return Ok(state.view(&inner));
        }
        let intent = prepare(vault, &state.path, id, profile, recovery)?;
        if blocked_only != Some(true) {
            vault.activity();
        }
        (exe, intent, vault.book.settings.codex_proxy)
    };
    let _ = app.emit("personal-changed", ());
    let cleared = if recovery.is_some() {
        clear_local(&state.profiles, &state.profile(profile))
    } else {
        release_profile(&state, exe.as_deref(), profile, proxy).await
    };
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    if !cleared {
        return Err("无法确认断开结果，已暂停此账号的检查。请在详情中核对后清理本地关联。".into());
    }
    // A lock/unlock can finish the original intent first. Never detach a new link.
    let mut book = vault.book.clone();
    let row = get_account_mut(&mut book.accounts, id)?;
    if finish(row, intent) {
        book.log_change(
            vault,
            &state.path,
            id,
            &[crate::account_activity::Kind::Disconnect],
            crate::model::now(),
        );
        vault.commit(&state.path, book)?;
        let _ = app.emit("personal-changed", ());
    } else if row.link.is_some() {
        return Err("授权已更改，已保留新的连接。".into());
    }
    Ok(state.view(&inner))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_disconnect_survives_reopen_and_does_not_replay() {
        let root = tempfile::tempdir().unwrap();
        let profiles = root.path().join("codex");
        let path = root.path().join("accounts.vault");
        let password = "synthetic-disconnect";
        let mut vault = Vault::new(password).unwrap();
        let (mut accounts, _) = crate::import::plan(
            "sample@example.com----example----\nsecond@example.com----example----",
            &[],
            &Default::default(),
        )
        .unwrap();
        for row in &mut accounts {
            let profile = Uuid::new_v4();
            fs::create_dir_all(profiles.join(profile.to_string())).unwrap();
            row.link = Some(
                serde_json::from_value(serde_json::json!({
                    "profile": profile, "email": row.info.email,
                    "observation": {"state":"connected","checkedAt":1}
                }))
                .unwrap(),
            );
        }
        let id = accounts[0].info.id;
        let profile = accounts[0].link.as_ref().unwrap().profile;
        let neighbor = accounts[1].link.as_ref().unwrap().profile;
        let home = profiles.join(profile.to_string());
        let other = profiles.join(neighbor.to_string());
        vault.book.accounts = accounts;
        assert!(prepare(&mut vault, &path, id, neighbor, None).is_err());
        fs::write(root.path().join("blocked"), b"file").unwrap();
        assert!(prepare(
            &mut vault,
            &root.path().join("blocked/invalid"),
            id,
            profile,
            None
        )
        .is_err());
        assert!(vault.book.accounts[0].pending_disconnect().is_none());
        let intent = prepare(&mut vault, &path, id, profile, None).unwrap();
        drop(vault);
        for _ in 0..2 {
            let mut vault = Vault::from_file(&path, password).unwrap();
            recover(&mut vault, &path, &profiles).unwrap();
            assert!(vault.book.accounts[0].observation().is_none());
            assert!(vault.book.accounts[0].require_stable_link().is_err());
            assert!(prepare(&mut vault, &path, id, profile, None).is_err());
            assert!(prepare(&mut vault, &path, id, profile, Some(Uuid::new_v4())).is_err());
            assert!(prepare(&mut vault, &path, id, profile, Some(intent.nonce)).is_ok());
            let row = &mut vault.book.accounts[0];
            assert!(!finish(
                row,
                Intent {
                    nonce: Uuid::new_v4(),
                    ..intent
                }
            ));
            assert!(!finish(
                row,
                Intent {
                    profile: neighbor,
                    ..intent
                }
            ));
            assert!(!finish(&mut vault.book.accounts[1], intent));
        }
        assert!(!clear_local(&profiles, root.path()));
        assert!(clear_local(&profiles, &home));
        let mut vault = Vault::from_file(&path, password).unwrap();
        recover(&mut vault, &path, &profiles).unwrap();
        drop(vault);
        let mut vault = Vault::from_file(&path, password).unwrap();
        recover(&mut vault, &path, &profiles).unwrap();
        assert!(vault.book.accounts[0].link.is_none());
        assert!(vault.book.accounts[1].observation().is_some());
        assert!(other.is_dir());
    }
}
