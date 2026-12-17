use super::*;
use std::io::Write;

fn source(dir: &tempfile::TempDir) -> [Source; 1] {
    [Source {
        id: Uuid::nil(),
        account_id: None,
        folder: dir.path().to_owned(),
    }]
}

fn record(id: &str, input: u64, output: u64) -> String {
    serde_json::json!({
        "timestamp": "2026-12-01T01:00:00Z", "type": "token_usage_record",
        "payload": {"response_id": id, "model": "gpt-6.2-astra",
                    "usage": {"input_tokens": input, "output_tokens": output}}
    })
    .to_string()
        + "\n"
}

#[test]
fn compressed_rollouts_keep_event_ids_and_reject_partial_frames() {
    let dir = tempfile::tempdir().unwrap();
    let sources = source(&dir);
    let ids = Identities::default();
    let scan = |prev| Index::scan_with_cache(prev, &sources, &[], &ids);
    let plain = dir.path().join("rollout-test.jsonl");
    let packed = dir.path().join("rollout-test.jsonl.zst");
    let encode = |s: &str| zstd::stream::encode_all(s.as_bytes(), 1).unwrap();
    let counter = serde_json::json!({
        "timestamp":"2026-12-01T02:00:00Z","type":"event_msg","payload":{
            "type":"token_count","info":{"last_token_usage":{"input_tokens":70,"output_tokens":3}}
        }
    })
    .to_string()
        + "\n";
    let body = record("compressed", 100, 1) + &counter;
    fs::write(&plain, &body).unwrap();
    let before = scan(None);
    let mut ledger = Ledger::default();
    assert!(ledger.ingest(&before));
    let mut frames = encode(&body);
    fs::write(&packed, &frames).unwrap();
    let both = scan(Some(&before));
    assert_eq!((both.files, both.requests.len()), (2, 2));
    assert!(!ledger.ingest(&both));
    fs::remove_file(plain).unwrap();
    let archived = scan(Some(&both));
    assert_eq!((archived.files, archived.requests.len()), (1, 2));
    assert!(!ledger.ingest(&archived));
    frames.extend(encode(&record("another", 300, 2)));
    fs::write(&packed, &frames).unwrap();
    let extended = scan(Some(&archived));
    assert_eq!(extended.requests.len(), 3);
    assert_eq!(
        extended
            .requests
            .iter()
            .map(|r| r.input + r.output)
            .sum::<u64>(),
        476
    );
    assert!(ledger.ingest(&extended));
    fs::write(&packed, &frames[..frames.len() - 1]).unwrap();
    let partial = scan(Some(&extended));
    assert_eq!(
        (partial.files, partial.inaccessible, partial.requests.len()),
        (0, 1, 0)
    );
}

#[test]
fn assigned_directory_requires_consistent_scoped_identity_on_full_and_incremental_scans() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-assigned.jsonl");
    let [mut source] = source(&dir);
    source.id = Uuid::from_u128(3);
    let assigned = Uuid::from_u128(1);
    let creator = Uuid::from_u128(2);
    let mut ids = Identities::default();
    ids.add_user("creator_b", creator);
    let meta =
        |user: &str| {
            serde_json::json!({
        "type":"session_meta","payload":{"id":"t1","account_scoped":true,"creator_user_id":user}
    }).to_string() + "\n"
        };
    fs::write(&path, meta("creator_b") + &record("a", 100, 1)).unwrap();
    let scan = |source: &Source, previous| {
        Index::scan_with_cache(previous, std::slice::from_ref(source), &[], &ids)
    };
    let auto = scan(&source, None);
    assert_eq!(auto.account_totals()[&creator].tokens, 101);
    source.account_id = Some(assigned);
    let first = scan(&source, Some(&auto));
    assert!(first.account_totals().is_empty());
    fs::write(
        dir.path().join("rollout-unscoped.jsonl"),
        record("unscoped", 60, 1),
    )
    .unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all((meta("unknown") + &record("b", 40, 1)).as_bytes())
        .unwrap();
    for index in [scan(&source, Some(&first)), scan(&source, None)] {
        let totals = index.account_totals();
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[&assigned].tokens, 61);
        let report = index.query(&Query {
            from: None,
            account: None,
            unassigned: false,
            model: None,
            hourly: false,
            page: 0,
        });
        assert_eq!(report.unassigned.tokens, 142);
        assert_eq!(report.totals.tokens, 203);
    }
}

#[test]
fn rewritten_prefix_with_unchanged_last_record_reassigns_desktop_usage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-x.jsonl");
    let sources = source(&dir);
    let mut ids = Identities::default();
    let at = timestamp_str(Some("2026-12-01T01:00:00Z")).unwrap() as u64 / 1000;
    let a = Uuid::from_u128(11);
    let b = Uuid::from_u128(22);
    ids.add_window((at + 9000, at + 20000), a);
    ids.add_window((at + 9010, at + 20010), b);
    let msg = |n: u64, offset: u64| {
        serde_json::json!({
        "timestamp":"2026-12-01T01:00:00Z", "type":"event_msg",
        "payload":{"type":"token_count", "info":{"last_token_usage":{"input_tokens":n,"output_tokens":1}},
            "rate_limits":{"limit_id":"codex",
                "primary":{"window_minutes":300,"resets_at":at+9000+offset},
                "secondary":{"window_minutes":10080,"resets_at":at+20000+offset}}}
    }).to_string()+"\n"
    };
    let common = serde_json::json!({"type":"turn_context","payload":{"model":"gpt-6.2-astra","cwd":"D:/work/repo/example"}}).to_string()+"\n";
    fs::write(&path, msg(100, 0) + &common).unwrap();
    let first = Index::scan(&sources, &[], &ids);
    assert_eq!(first.account_totals()[&a].input, 100);
    fs::write(&path, msg(900, 10) + &common + &msg(300, 10)).unwrap();
    let next = Index::scan_with_cache(Some(&first), &sources, &[], &ids);
    let totals = next.account_totals();
    assert_eq!(totals.len(), 1);
    assert_eq!(totals[&b].input, 1200);
}

#[test]
fn equal_length_rewrite_preserving_modified_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-x.jsonl");
    let sources = source(&dir);
    let ids = Identities::default();
    let write = |n| {
        fs::write(&path, record("a", n, 1)).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .unwrap();
    };
    write(100);
    std::thread::sleep(Duration::from_millis(40));
    let first = Index::scan(&sources, &[], &ids);
    let repeat = Index::scan_with_cache(Some(&first), &sources, &[], &ids);
    if first.file_cache[0].stamp.changed_ns.is_some() {
        assert!(repeat.shares_snapshot(&first));
    }
    write(900);
    let next = Index::scan_with_cache(Some(&repeat), &sources, &[], &ids);
    assert_eq!(next.requests[0].input, 900);
}

#[test]
fn concurrent_growth_requires_intact_prefix_and_short_reads_fail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-x.jsonl");
    let data = record("a", 100, 1);
    fs::write(&path, &data).unwrap();
    let mut file = File::open(&path).unwrap();
    let stamp = FileStamp::read(&file).unwrap();
    let digest = Sha256::digest(data.as_bytes()).into();
    let mut writer = fs::OpenOptions::new()
        .write(true)
        .append(true)
        .open(&path)
        .unwrap();
    writer.write_all(record("b", 200, 1).as_bytes()).unwrap();
    stamp.validate_read(&mut file, stamp.len, &digest).unwrap();
    assert!(stamp
        .validate_read(&mut file, stamp.len - 1, &digest)
        .is_err());
    fs::write(&path, record("a", 900, 1) + &record("b", 200, 1)).unwrap();
    assert!(stamp.validate_read(&mut file, stamp.len, &digest).is_err());
    drop(writer);
    fs::write(&path, []).unwrap();
    assert!(stamp.validate_read(&mut file, stamp.len, &digest).is_err());
}

#[test]
fn malformed_unknown_fields_reject_the_event() {
    for field in [
        b"\"\xff\"".to_vec(),
        br#""\uD800""#.to_vec(),
        b"1e400".to_vec(),
        format!("{}{}", "[".repeat(129), "]".repeat(129)).into_bytes(),
    ] {
        let mut data = br#"{"timestamp":"2026-12-01T01:00:00Z","type":"token_usage_record","payload":{"usage":{"input_tokens":9999,"output_tokens":1},"ignored":"#.to_vec();
        data.extend(field);
        data.extend_from_slice(b"}}\n");
        assert!(serde_json::from_slice::<RawEvent>(&data).is_err());
    }
}

#[test]
fn counters_and_explicit_records_count_each_response_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-x.jsonl");
    let sources = source(&dir);
    let ids = Identities::default();
    let counter = |last: u64, total: Option<u64>, n: u64| {
        serde_json::json!({
        "timestamp":format!("2026-12-01T01:00:0{n}Z"),"type":"event_msg",
        "payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":last,"output_tokens":1},
            "total_token_usage":total.map(|x|serde_json::json!({"input_tokens":x,"output_tokens":n}))}}
    }).to_string()+"\n"
    };
    for (prefix, suffix, expected) in [
        (
            record("a", 100, 1) + &counter(100, None, 1),
            counter(100, None, 2),
            200,
        ),
        (
            counter(100, Some(100), 1) + &counter(150, None, 2),
            counter(100, Some(350), 3),
            350,
        ),
        (
            counter(100, Some(100), 1) + &record("b", 150, 1) + &counter(150, None, 2),
            counter(100, Some(350), 3),
            350,
        ),
        (
            counter(100, Some(100), 1) + &record("a", 100, 1),
            record("a", 100, 1) + &counter(150, Some(350), 3),
            350,
        ),
        (
            record("a", 100, 1) + &record("b", 150, 1),
            counter(150, None, 1),
            250,
        ),
        (
            counter(100, Some(100), 1) + &record("a", 100, 1),
            counter(100, Some(350), 3),
            350,
        ),
        (
            record("a", 100, 1) + &record("b", 150, 1),
            counter(150, Some(250), 2),
            250,
        ),
    ] {
        fs::write(&path, prefix).unwrap();
        let first = Index::scan(&sources, &[], &ids);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(suffix.as_bytes())
            .unwrap();
        for index in [
            Index::scan_with_cache(Some(&first), &sources, &[], &ids),
            Index::scan(&sources, &[], &ids),
        ] {
            assert_eq!(
                index.requests.iter().map(|r| r.input).sum::<u64>(),
                expected
            );
        }
    }
}

#[test]
fn equal_time_rows_stay_on_the_same_page_after_unrelated_append() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-x.jsonl");
    let sources = source(&dir);
    let ids = Identities::default();
    let data: String = (1..=100).map(|n| record(&n.to_string(), 100, n)).collect();
    fs::write(&path, data).unwrap();
    let first = Index::scan(&sources, &[], &ids);
    let mut query = Query {
        from: None,
        account: None,
        unassigned: false,
        model: None,
        hourly: false,
        page: 0,
    };
    let page: HashSet<_> = first.query(&query).logs.iter().map(|r| r.output).collect();
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"{\"type\":\"other\"}\n")
        .unwrap();
    let second = Index::scan_with_cache(Some(&first), &sources, &[], &ids);
    query.page = 1;
    let next = second.query(&query);
    assert_eq!(next.logs.len(), 50);
    assert!(next.logs.iter().all(|r| !page.contains(&r.output)));
}

#[test]
fn cost_is_independent_of_account_grouping() {
    let mut linear = Totals::default();
    let mut grouped = [Totals::default(), Totals::default()];
    for (a, input) in [(0, 99), (1, 266), (0, 70)] {
        let request = Request::new(
            0,
            "gpt-6.1-terra".into(),
            None,
            Tokens {
                input,
                output: 1,
                ..Default::default()
            },
        );
        linear.add(&request);
        grouped[a].add(&request);
    }
    let [mut first, second] = grouped;
    first.merge(&second);
    assert_eq!(first.cost_nanos, linear.cost_nanos);
    assert_eq!(serde_json::to_value(first).unwrap()["cost"], 0.00045);
}

#[test]
fn partial_tail_is_counted_once_after_completion_without_newline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-tail.jsonl");
    let paths = source(&dir);
    let ids = Identities::default();
    let tail = record("tail", 12, 1);
    let (first, second) = tail.trim_end().split_at(72);
    fs::write(&path, record("first", 10, 1) + first).unwrap();
    let partial = Index::scan(&paths, &[], &ids);
    assert_eq!(partial.requests.len(), 1);
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(second.as_bytes()).unwrap();
    let complete = Index::scan_with_cache(Some(&partial), &paths, &[], &ids);
    assert_eq!(complete.requests.len(), 2);
    writeln!(file).unwrap();
    let terminated = Index::scan_with_cache(Some(&complete), &paths, &[], &ids);
    assert_eq!(terminated.requests.len(), 2);
}
