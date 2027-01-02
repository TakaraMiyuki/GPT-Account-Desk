use super::*;
use crate::health::{change_log, finish_switch, start_switch, verified, AppState, Vault};
use rusqlite::params;

#[test]
fn compressed_archive_preserves_history_metadata() {
    let root = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4();
    let path = root.path().join("rollout-test.jsonl.zst");
    let line=serde_json::json!({"type":"session_meta","timestamp":"2026-12-01T12:00:00Z","payload":{"id":id}}).to_string();
    fs::write(&path, zstd::encode_all(line.as_bytes(), 1).unwrap()).unwrap();
    let mut files = HashMap::new();
    let mut missed = false;
    discover(root.path(), 0, 0, &mut files, &mut missed);
    assert!(!missed);
    assert!(files.contains_key(&path));
    assert_eq!(read_file(&path, 0).unwrap().thread, Some(id));
}

#[test]
fn resumed_thread_uses_the_current_sample_and_abstains_on_conflicts() {
    let (a, b, first, id) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let mut owners = Owners::default();
    owners.users.insert(hash("creator"), Some((a, None)));
    owners.windows.push((2000, 3000, b));
    let data = FileData {
        created: 1000,
        first: Some(first),
        user: hash("creator"),
        ..Default::default()
    };
    let mut s = Sample {
        at: 1020,
        short: 2000,
        week: 3000,
        ..Default::default()
    };
    assert_eq!(resolve(&owners, &data, id, s), (Some(b), "pair"));
    assert_eq!(resolve(&owners, &data, first, s), (None, "conflict"));
    s.week = 3015;
    assert_eq!(resolve(&owners, &data, id, s), (Some(b), "week"));
    owners.windows.push((2500, 3016, a));
    assert_eq!(resolve(&owners, &data, id, s), (None, "conflict"));
    s.week = 5000;
    assert_eq!(resolve(&owners, &data, id, s), (None, "unknown"));
    assert_eq!(resolve(&owners, &data, first, s), (Some(a), "fresh"));
    s.week = 3000;
    let mut ctx = Context {
        samples: vec![s],
        ..Default::default()
    };
    assert_eq!(identify(&owners, &data, id, &ctx, 1023, true).0, None);
    assert_eq!(identify(&owners, &data, id, &ctx, 1022, true).0, Some(b));
    ctx.samples.push(Sample { week: 5000, ..s });
    assert_eq!(
        identify(&owners, &data, id, &ctx, 1020, false).1,
        "conflict"
    );
    owners.windows.push((2000, 3000, a));
    owners.windows.sort_unstable_by_key(|w| w.1);
    assert_eq!(resolve(&owners, &data, id, s), (None, "conflict"));
}

#[test]
fn structured_retries_join_to_turns_and_ignore_quoted_errors() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let now = crate::model::now();
    let at = now - 60;
    let (thread, id, acct) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let db = Connection::open(home.join("logs_2.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE logs(ts,ts_nanos,thread_id,level,target,feedback_log_body)")
        .unwrap();
    for (n, kind) in [
        "server_overloaded",
        "server_overloaded",
        "connection_failed",
        "stream",
        "other",
        "server_overloaded",
    ]
    .iter()
    .enumerate()
    {
        let body=format!("model=test-model codex.turn.reasoning_effort=high retrying response stream turn_id={id} request=Sampling retries=1 max_retries=5 delay=353.992s error_kind=\"{kind}\"");
        let target = if n == 5 {
            "unrelated::tool"
        } else {
            "codex_core::responses_retry"
        };
        db.execute(
            "INSERT INTO logs VALUES(?,?,?,'WARN',?,?)",
            params![at, n as i64, thread.to_string(), target, body],
        )
        .unwrap();
    }
    let hist = Connection::open(home.join("thread_history_1.sqlite")).unwrap();
    hist.execute_batch("CREATE TABLE thread_turns(turn_id,thread_id,started_at,completed_at,status,first_user_item_id,error_json)").unwrap();
    hist.execute(
        "INSERT INTO thread_turns VALUES(?,?,?,?,'completed','item',NULL)",
        params![id.to_string(), thread.to_string(), at - 1, at + 1],
    )
    .unwrap();
    for msg in [
        "Selected model is at capacity. Please try a different model.",
        "Unauthorized",
        "usage limit",
        "out of credits",
    ] {
        hist.execute(
            "INSERT INTO thread_turns VALUES(?,?,?,?,'failed','item',?)",
            params![
                Uuid::new_v4().to_string(),
                thread.to_string(),
                at,
                at + 1,
                msg
            ],
        )
        .unwrap();
    }
    let timestamp = chrono::DateTime::from_timestamp(at as i64, 0)
        .unwrap()
        .to_rfc3339();
    let lines = [
        serde_json::json!({"timestamp":timestamp,"type":"session_meta","payload":{"id":thread}}),
        serde_json::json!({"timestamp":timestamp,"type":"event_msg","payload":{"type":"task_started","turn_id":id}}),
        serde_json::json!({"timestamp":timestamp,"type":"event_msg","payload":{"type":"user_message","message":"SECRET server_overloaded"}}),
        serde_json::json!({"timestamp":timestamp,"type":"event_msg","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":300,"resets_at":at+120,"used_percent":25},"secondary":{"window_minutes":10080,"resets_at":at+4000,"used_percent":45}}}}),
    ];
    fs::create_dir(home.join("archived_sessions")).unwrap();
    fs::write(
        home.join(format!("archived_sessions/rollout-{thread}.jsonl")),
        lines.iter().map(|v| format!("{v}\n")).collect::<String>(),
    )
    .unwrap();
    let mut owners = Owners::default();
    owners.windows.push((at + 120, at + 4000, acct));
    let mut scanner = Scanner::default();
    let mut warnings = vec![];
    let events = scanner.collect(home, &owners, now, &mut warnings, &mut None);
    assert!(warnings.is_empty());
    assert_eq!(
        events,
        scanner.collect(home, &owners, now, &mut warnings, &mut None)
    );
    assert_eq!(events.len(), 9);
    assert_eq!(events.values().filter(|e| e.kind == "failed").count(), 3);
    for k in ["completed", "terminal", "connection_failed", "stream"] {
        assert_eq!(events.values().filter(|e| e.kind == k).count(), 1);
    }
    let hits = events
        .values()
        .filter(|e| e.kind == "capacity")
        .collect::<Vec<_>>();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].turn, hits[1].turn);
    assert_eq!(hits[0].outcome, "completed");
    assert_eq!(hits[0].account, Some(acct));
    assert_eq!(hits[0].delay, Some(353.992));
    assert_eq!(hits[0].short, Some(25.));
    let serialized = serde_json::to_string(&events).unwrap();
    assert!(!serialized.contains("SECRET") && !serialized.contains(&thread.to_string()));
}

#[test]
fn missing_dbs_are_reported_and_never_created() {
    let dir = tempfile::tempdir().unwrap();
    let mut warnings = vec![];
    assert!(Scanner::default()
        .collect(
            dir.path(),
            &Owners::default(),
            9999999,
            &mut warnings,
            &mut None
        )
        .is_empty());
    assert_eq!(warnings.len(), 2);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn encrypted_switch_history_is_local_to_the_unlocked_vault() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new(dir.path()).unwrap();
    let mut inner = state.guard().unwrap();
    let vault = Vault::new("Example test only password").unwrap();
    let (_, file) = vault.health_store(&state.path).unwrap();
    inner.current = Some(vault);
    let generation = inner.generation;
    drop(inner);
    let id = Uuid::new_v4();
    verified(&state, generation, id);
    verified(&state, generation, id);
    let task = start_switch(&state, generation, None, Some(37));
    finish_switch(&state, generation, task, true);
    let task = start_switch(&state, generation, Some(id), None);
    finish_switch(&state, generation, task, false);
    change_log(&state, generation, |j| {
        assert_eq!(j.switches.len(), 3);
        assert_eq!(j.switches[0].result, "verified");
        assert_eq!(j.switches[1].team_number, Some(37));
        assert_eq!(j.switches[1].result, "success");
        assert_eq!(j.switches[2].result, "failed");
        j.paused.insert(id, crate::model::now() + 100);
    })
    .unwrap();
    let raw = fs::read(&file).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains(&id.to_string()));
    change_log(&state, generation, |j| {
        assert!(j.paused.contains_key(&id));
        j.prune(crate::model::now() + 31 * DAY);
        assert!(j.paused.is_empty() && j.switches.is_empty());
    })
    .unwrap();
    fs::write(&file, b"corrupt").unwrap();
    assert!(start_switch(&state, generation, Some(id), None).is_none());
    assert_eq!(fs::read(file).unwrap(), b"corrupt");
    state.guard().unwrap().lock();
    assert!(change_log(&state, generation, |_| ()).is_err());
}

#[test]
fn temporary_history_backfill_is_idempotent_and_preserves_repeated_logins() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new(dir.path()).unwrap();
    let mut inner = state.guard().unwrap();
    inner.current = Some(Vault::new("History fixture only").unwrap());
    let g = inner.generation;
    drop(inner);
    let id = Uuid::new_v4();
    let at = crate::model::now() - 500;
    for mode in ["temporary", "independent", "temporary"] {
        let entry = crate::health::start_login(&state, g, Some(id), None, Some(mode)).unwrap();
        crate::health::finish_login(&state, g, entry, "success").unwrap();
    }
    for _ in 0..2 {
        crate::health::recover_login(&state, g, id, at).unwrap();
    }
    change_log(&state, g, |j| {
        assert_eq!(j.switches.len(), 4);
        assert_eq!(j.switches[0].result, "recovered");
        assert_eq!(j.switches[2].mode.as_deref(), Some("independent"));
        assert!(j.has_temporary(id, j.switches[1].at));
    })
    .unwrap();
}
