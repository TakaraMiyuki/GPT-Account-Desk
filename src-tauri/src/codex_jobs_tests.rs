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
        Subscription,
        Disconnect,
        Desktop,
        Outgoing,
        Cleanup,
        Identity,
        Routing,
    ];
    for start in actions {
        let _held = jobs.start(start(a)).unwrap();
        for next in actions {
            assert!(
                jobs.start(next(a)).is_err()
                    == (!matches!((start(a), next(a)), (Fingerprint(_), Routing(_)))
                        && (start(a) == next(a)
                            || ![start(a), next(a)].iter().all(|j| matches!(
                                j,
                                Refresh(_) | Fingerprint(_) | Subscription(_)
                            )))),
                "{:?} vs {:?}",
                start(a),
                next(a)
            );
            let share_browser = matches!(start(a), Desktop(_)) && matches!(next(b), Desktop(_));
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
            Browser,
            Refresh(id),
            Fingerprint(id),
            Remove(id),
            Subscription(id),
            Disconnect(id),
            Desktop(id),
            Outgoing(id),
            Cleanup(id),
            Identity(id),
            Routing(id),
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
async fn deletion_during_a_batch_persists_and_removes_legacy_owned_data() {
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
    let old_home = state.profile(rows[2].link.as_ref().unwrap().profile);
    std::fs::create_dir_all(&old_home).unwrap();
    std::fs::write(old_home.join("auth.json"), b"synthetic").unwrap();
    vault.book.accounts = rows;
    vault.book.last_desktop = Some(local);
    vault.book.settings.auto_refresh_accounts = Some([active, local].into_iter().collect());
    {
        let mut inner = state.guard().unwrap();
        inner.current = Some(vault);
    }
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
    crate::remove_from_book(&state, finished).await.unwrap();
    assert!(!old_home.exists());
    drop(checking);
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

#[test]
fn authorization_while_testing_other_accounts_and_shared_browser() {
    let jobs = Jobs::default();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let _probe = jobs.start(Fingerprint(a)).unwrap();
    let _sample = jobs.start(Refresh(a)).unwrap();
    let login = jobs.start(Desktop(b)).unwrap();
    assert!(jobs.start(Browser).is_err());
    assert!(jobs.start(Refresh(b)).is_err());
    drop(login);
    let _team = jobs.start(Browser).unwrap();
    assert!(jobs.start(Desktop(b)).is_err());
    assert!(jobs.start(Remove(b)).is_ok());
}

#[tokio::test]
async fn foreground_drains_both_readers_without_waiting_for_network_or_affecting_other_accounts() {
    let jobs = Jobs::default();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    for action in [Desktop(a), Outgoing(a), Routing(a)] {
        let mut quota = jobs.start(Refresh(a)).unwrap();
        let mut plan = jobs.start(Subscription(a)).unwrap();
        let mut unrelated = jobs.start(Refresh(b)).unwrap();
        let task = async {
            tokio::join!(
                jobs.foreground(action),
                async move { quota.read(std::future::pending::<()>()).await },
                async move { plan.read(std::future::pending::<()>()).await }
            )
        };
        let (held, q, p) = tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .unwrap();
        let held = held.unwrap();
        assert_eq!((q, p), (None, None));
        assert_eq!(unrelated.read(async { 42 }).await, Some(42));
        for new in [
            Refresh(a),
            Subscription(a),
            Cleanup(a),
            Remove(a),
            Install,
            Restore,
        ] {
            assert!(jobs.start(new).is_err());
        }
        drop(held);
        assert!(jobs.start(Refresh(a)).is_ok());
    }
}

#[tokio::test]
async fn foreground_conflict_never_cancels_reads_or_a_paid_probe() {
    let jobs = Jobs::default();
    let a = Uuid::new_v4();
    let mut quota = jobs.start(Refresh(a)).unwrap();
    let _probe = jobs.start(Fingerprint(a)).unwrap();
    for job in [Desktop(a), Outgoing(a), Remove(a), Cleanup(a)] {
        assert!(jobs.foreground(job).await.is_err());
        assert_eq!(quota.read(async { true }).await, Some(true));
    }
}
