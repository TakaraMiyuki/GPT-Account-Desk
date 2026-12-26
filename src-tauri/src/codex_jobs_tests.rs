use super::{Job::*, Jobs};
use crate::{login, AppState, Vault};
use std::sync::Arc;
use uuid::Uuid;

#[test]
fn account_jobs_exclude_only_conflicting_work() {
    let jobs = Jobs::default();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let actions = [
        Refresh,
        Fingerprint,
        Remove,
        Connect,
        Disconnect,
        Desktop,
        Outgoing,
        Cleanup,
    ];
    for start in actions {
        let _held = jobs.start(start(a)).unwrap();
        for next in actions {
            assert!(
                jobs.start(next(a)).is_err(),
                "{:?} vs {:?}",
                start(a),
                next(a)
            );
            let share_browser = matches!(start(a), Connect(_) | Desktop(_))
                && matches!(next(b), Connect(_) | Desktop(_));
            assert_eq!(
                jobs.start(next(b)).is_err(),
                share_browser,
                "{:?} vs {:?}",
                start(a),
                next(b)
            );
        }
    }
}

#[test]
fn restore_and_install_are_exclusive_in_both_directions() {
    let jobs = Jobs::default();
    let id = Uuid::new_v4();
    for exclusive in [Restore, Install] {
        for task in [
            RefreshBatch,
            Refresh(id),
            Fingerprint(id),
            Remove(id),
            Connect(id),
            Disconnect(id),
            Desktop(id),
            Outgoing(id),
            Cleanup(id),
            Restore,
            Install,
        ] {
            let held = jobs.start(task).unwrap();
            assert!(jobs.start(exclusive).is_err());
            drop(held);
            let _held = jobs.start(exclusive).unwrap();
            assert!(jobs.start(task).is_err());
        }
    }
}

#[tokio::test]
async fn cancelling_a_spawned_check_releases_its_account() {
    let jobs = Jobs::default();
    let id = Uuid::new_v4();
    let held = jobs.start(Refresh(id)).unwrap();
    let task = tokio::spawn(async move {
        let _held = held;
        std::future::pending::<()>().await;
    });
    assert!(jobs.start(Remove(id)).is_err());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(jobs.start(Remove(id)).is_ok());
}

#[test]
fn independent_cleanup_cannot_cancel_or_clear_another_login() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new(dir.path()).unwrap();
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
    let _login = state
        .register_login(first, a, Arc::new(login::Attempt::new()))
        .unwrap();
    let cleanup = state
        .register_login(second, b, Arc::new(login::Attempt::new()))
        .unwrap();
    assert!(state
        .register_login(first, b, Arc::new(login::Attempt::new()))
        .is_err());
    state.cancel_active_login(Some(&[b]));
    assert!(state.pending_login(second).unwrap().stage() == login::Stage::Cancelling);
    drop(cleanup);
    assert!(state.pending_login(second).is_none());
    assert!(state.pending_login(first).unwrap().stage() == login::Stage::Starting);
    state.cancel_active_login(None);
    assert!(state.pending_login(first).unwrap().stage() == login::Stage::Cancelling);
}

#[tokio::test]
async fn deletion_during_a_batch_persists_and_late_samples_cannot_restore_the_row() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new(dir.path()).unwrap();
    let password = "synthetic-local-vault";
    let mut vault = Vault::new(password).unwrap();
    let (mut rows, _) = crate::import::plan(
        "active@example.com----mock----\nlocal@example.com----mock----\nfinished@example.com----mock----",
        &[], &Default::default()).unwrap();
    let (active, local, finished) = (rows[0].info.id, rows[1].info.id, rows[2].info.id);
    for i in [0, 2] {
        rows[i].link = Some(
            serde_json::from_value(serde_json::json!({
                "profile":Uuid::new_v4(), "email":rows[i].info.email,
                "observation":{"state":"connected","checkedAt":1}
            }))
            .unwrap(),
        );
    }
    let mut late = std::collections::HashMap::new();
    for i in [0, 2] {
        let row = &rows[i];
        let obs = crate::codex::initial_observation(&crate::codex::Identity {
            email: row.info.email.clone(),
            user_id: Some("same-user".into()),
            workspace_id: Some("same-workspace".into()),
            plan: None,
        });
        late.insert(
            row.info.id,
            (
                row.info.email.clone(),
                row.link.as_ref().unwrap().profile,
                obs,
            ),
        );
    }
    vault.book.accounts = rows;
    vault.book.last_desktop = Some(local);
    vault.book.settings.auto_refresh_accounts = Some([active, local].into_iter().collect());
    {
        let mut inner = state.guard().unwrap();
        inner.current = Some(vault);
        inner.codex_exe = None;
    }
    let _batch = state.codex_jobs.start(RefreshBatch).unwrap();
    assert!(state.codex_jobs.start(RefreshBatch).is_err());
    let checking = state.codex_jobs.start(Refresh(active)).unwrap();
    let testing = state.codex_jobs.start(Fingerprint(finished)).unwrap();
    assert!(crate::remove_from_book(&state, active)
        .await
        .unwrap_err()
        .contains("检查额度"));
    assert!(crate::remove_from_book(&state, finished)
        .await
        .unwrap_err()
        .contains("指纹测试"));
    assert!(crate::remove_from_book(&state, local).await.unwrap()["warning"].is_null());
    drop(testing);
    assert!(crate::remove_from_book(&state, finished)
        .await
        .unwrap_err()
        .contains("CLI 路径"));
    // A fake executable path suffices because there is no on-disk CLI home.
    state.guard().unwrap().codex_exe = Some(state.path.clone());
    crate::remove_from_book(&state, finished).await.unwrap();
    drop(checking);
    crate::commit_refresh_results(&state, state.guard().unwrap().vault().unwrap(), late).unwrap();
    let book = Vault::from_file(&state.path, password).unwrap().book;
    assert_eq!(book.accounts.len(), 1);
    assert_eq!(book.accounts[0].info.id, active);
    assert!(matches!(
        book.accounts[0].link.as_ref().unwrap().observation.state,
        crate::ConnectionState::Connected
    ));
    assert!(book.last_desktop.is_none());
    assert!(!book.settings.refresh_selected(local));
}
