use account_desk_protocol::PROTOCOL_VERSION;
use account_desk_server::{auth, config::Config, db, routes, state::AppState};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpListener;

struct TestServer {
    addr: SocketAddr,
    pool: SqlitePool,
    token: String,
    team_id: String,
    user_id: String,
    _dir: tempfile::TempDir,
}

async fn spawn() -> TestServer {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        device_setup_hash: None,
        bind: "127.0.0.1:0".into(),
        database: dir.path().join("test.sqlite"),
        token_pepper: "ab".repeat(32),
        retention_days: 7,
    };
    let pool = db::connect(&config).await.unwrap();
    db::migrate(&pool).await.unwrap();
    let team = db::create_team(&pool, "Team").await.unwrap();
    let token = auth::generate_token();
    let pepper = config.pepper_bytes().unwrap();
    let hash = auth::hash_token(&pepper, &token);
    let user_id = db::create_user(&pool, &team.id, "Alice", &hash, &token[..12])
        .await
        .unwrap();
    let mut state = AppState::new(pool.clone(), pepper, config.retention_days);
    use sha2::Digest;
    state.enrollment_hash = Some(hex::encode(sha2::Sha256::digest("a".repeat(64))));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, routes::router(state)).await.unwrap();
    });
    TestServer {
        addr,
        pool,
        token,
        team_id: team.id,
        user_id,
        _dir: dir,
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

fn remote_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[tokio::test]
async fn deleted_team_number_is_reused_without_changing_history() {
    let s = spawn().await;
    sqlx::query(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<59)
         INSERT INTO accounts(remote_id,team_id,label,plan,owner_user_id,created_at,updated_at)
         SELECT printf('old-%d',n),?,'test','free',?,0,0 FROM seq ORDER BY n",
    )
    .bind(&s.team_id)
    .bind(&s.user_id)
    .execute(&s.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE accounts SET deleted_at=1 WHERE team_number=58")
        .execute(&s.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO accounts(remote_id,team_id,label,plan,owner_user_id,created_at,updated_at)
         VALUES ('replacement',?,'test','free',?,1,1)",
    )
    .bind(&s.team_id)
    .bind(&s.user_id)
    .execute(&s.pool)
    .await
    .unwrap();
    let numbers: Vec<i64> = sqlx::query_scalar(
        "SELECT team_number FROM accounts WHERE remote_id IN ('old-58','old-59','replacement')
         ORDER BY remote_id",
    )
    .fetch_all(&s.pool)
    .await
    .unwrap();
    assert_eq!(numbers, [58, 59, 58]);
}

#[tokio::test]
async fn invite_is_atomic_scoped_and_retryable() {
    let s = spawn().await;
    let http = client();
    let url = format!("http://{}/v1", s.addr);
    let invite = |role: &str| {
        http.post(format!("{url}/invites"))
            .bearer_auth(&s.token)
            .json(&json!({"role":role,"hours":24,"maxUses":1}))
            .send()
    };
    assert_eq!(invite("member").await.unwrap().status(), 403);
    sqlx::query("UPDATE users SET role='owner'")
        .execute(&s.pool)
        .await
        .unwrap();
    assert_eq!(invite("admin").await.unwrap().status(), 400);
    let issued: Value = invite("operator").await.unwrap().json().await.unwrap();
    let list = http
        .get(format!("{url}/invites"))
        .bearer_auth(&s.token)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!list.contains(issued["code"].as_str().unwrap()));
    let join = |team: &str, request: &str| {
        http.post(format!("{url}/join"))
            .json(&json!({"code":issued["code"],"teamId":team,"name":"Lin","requestId":request}))
            .send()
    };
    let a = remote_id();
    let b = remote_id();
    assert_eq!(join(&remote_id(), &a).await.unwrap().status(), 404);
    let (x, y) = tokio::join!(join(&s.team_id, &a), join(&s.team_id, &b));
    let (x, y) = (x.unwrap(), y.unwrap());
    let (ok, failed, id) = if x.status() == 200 {
        (x, y, a)
    } else {
        (y, x, b)
    };
    assert_eq!(failed.status(), 404);
    let result: Value = ok.json().await.unwrap();
    let retry: Value = join(&s.team_id, &id).await.unwrap().json().await.unwrap();
    assert_eq!(result, retry);
    let info: Value = http
        .get(format!("{url}/team"))
        .bearer_auth(result["token"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info["role"], "operator");
    assert_eq!(info["teamId"], s.team_id);
    assert_ne!(info["userId"], s.user_id);
    let counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM users),(SELECT count(*) FROM devices),(SELECT count(*) FROM admin_log WHERE action='invite.accepted')").fetch_one(&s.pool).await.unwrap();
    assert_eq!(counts, (2, 2, 1));
}

#[tokio::test]
async fn revoked_expired_or_demoted_invitations_cannot_add_members() {
    let s = spawn().await;
    let http = client();
    let url = format!("http://{}/v1", s.addr);
    let other = db::create_team(&s.pool, "Other").await.unwrap();
    let token = auth::generate_token();
    db::create_user_with_role(
        &s.pool,
        &other.id,
        "Other",
        &auth::hash_token(&[0xab; 32], &token),
        "test",
        "owner",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE users SET role='admin' WHERE id=?")
        .bind(&s.user_id)
        .execute(&s.pool)
        .await
        .unwrap();
    for action in ["revoked", "expired", "demoted"] {
        let issue: Value = http
            .post(format!("{url}/invites"))
            .bearer_auth(&s.token)
            .json(&json!({"role":"member","hours":1,"maxUses":2}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let id = issue["id"].as_str().unwrap();
        let revoke = |t: &str| {
            http.delete(format!("{url}/invites/{id}"))
                .bearer_auth(t)
                .send()
        };
        assert_eq!(revoke(&token).await.unwrap().status(), 404);
        match action {
            "revoked" => assert_eq!(revoke(&s.token).await.unwrap().status(), 204),
            "expired" => {
                sqlx::query("UPDATE team_invites SET expires_at=0 WHERE id=?")
                    .bind(id)
                    .execute(&s.pool)
                    .await
                    .unwrap();
            }
            _ => {
                sqlx::query("UPDATE users SET role='member' WHERE id=?")
                    .bind(&s.user_id)
                    .execute(&s.pool)
                    .await
                    .unwrap();
            }
        }
        let join=http.post(format!("{url}/join")).json(&json!({"teamId":s.team_id,"name":"Lin","code":issue["code"],"requestId":remote_id()})).send().await.unwrap();
        assert_eq!(join.status(), 404);
    }
}

#[tokio::test]
async fn merged_ids_redirect_only_status_and_usage() {
    let s = spawn().await;
    let (old, target) = (remote_id(), remote_id());
    create_account(&s, &old).await;
    create_account(&s, &target).await;
    let merge = || {
        sqlx::query("UPDATE accounts SET deleted_at=1,merged_into=? WHERE remote_id=?")
            .bind(&target)
            .bind(&old)
            .execute(&s.pool)
    };
    assert!(merge().await.is_err());
    sqlx::query("UPDATE accounts SET secret_nonce='a',secret_ciphertext='b',identity_key='c',revision=1,key_version=1 WHERE remote_id=?")
        .bind(&target).execute(&s.pool).await.unwrap();
    merge().await.unwrap();
    db::retention(&s.pool, 7).await.unwrap();
    let http = client();
    let url = format!("http://{}/v1", s.addr);
    http.put(format!("{url}/me/usage"))
        .bearer_auth(&s.token)
        .json(&json!({"accountId":old}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let time = account_desk_protocol::now_seconds();
    for (id, accepted) in [(&old, 1), (&target, 0)] {
        let reply = observations(
            &s,
            json!({"observations":[{"accountId":id,"observedAt":time,
            "plan":"plus","availability":"available","state":"connected"}]}),
        )
        .await;
        assert_eq!(reply.json::<Value>().await.unwrap()["accepted"], accepted);
    }
    for (modern, expected) in [(false, &old), (true, &target)] {
        let get = |path: &str| {
            let req = http
                .get(format!("{url}/{path}"))
                .bearer_auth(&s.token)
                .header("user-agent", "AccountDesk/2.0.0");
            if modern {
                req.header("x-account-desk-aliases", "1")
            } else {
                req
            }
        };
        let list: Value = get("accounts").send().await.unwrap().json().await.unwrap();
        let info: Value = get("team").send().await.unwrap().json().await.unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["remoteId"], *expected);
        assert_eq!(list[0]["hasSecret"], modern);
        assert_eq!(list[0]["latest"]["availability"], "available");
        assert_eq!(info["usage"][0]["accountId"], *expected);
        if modern {
            assert_eq!(list[0]["previousIds"], json!([old]));
        }
    }
    assert!(!http
        .delete(format!("{url}/accounts/{old}"))
        .bearer_auth(&s.token)
        .send()
        .await
        .unwrap()
        .status()
        .is_success());
}

#[tokio::test]
async fn usage_is_private_to_team_and_one_per_member_without_exclusion() {
    let s = spawn().await;
    let (a, b) = (remote_id(), remote_id());
    create_account(&s, &a).await;
    create_account(&s, &b).await;
    let bob = auth::generate_token();
    let uid = db::create_user(
        &s.pool,
        &s.team_id,
        "Alice",
        &auth::hash_token(&[0xab; 32], &bob),
        &bob[..12],
    )
    .await
    .unwrap();
    let http = client();
    let mark = |token: &str, id: &str| {
        http.put(format!("http://{}/v1/me/usage", s.addr))
            .bearer_auth(token)
            .json(&json!({"accountId":id}))
            .send()
    };
    let (first, second) = tokio::join!(mark(&s.token, &a), mark(&bob, &a));
    assert_eq!(first.unwrap().status(), 204);
    assert_eq!(second.unwrap().status(), 204);
    let snapshot = || db::team_info(&s.pool, &s.team_id, &s.user_id);
    let usage = snapshot().await.unwrap().unwrap().usage;
    assert_eq!(usage.len(), 2);
    assert!(usage.iter().all(|row| row.account_id == a));
    assert_eq!(mark(&bob, &b).await.unwrap().status(), 204);
    assert_eq!(mark(&bob, &remote_id()).await.unwrap().status(), 404);
    let usage = snapshot().await.unwrap().unwrap().usage;
    assert_eq!(usage.len(), 2);
    assert!(usage
        .iter()
        .any(|row| row.user_id == uid && row.account_id == b));
    let other = spawn().await;
    let other_team = db::create_team(&s.pool, "Isolation").await.unwrap();
    db::create_user(
        &s.pool,
        &other_team.id,
        "Eve",
        &auth::hash_token(&[0xab; 32], &other.token),
        "Eve",
    )
    .await
    .unwrap();
    assert_eq!(mark(&other.token, &a).await.unwrap().status(), 404);
    assert_eq!(mark(&bob, "").await.unwrap().status(), 204);
    assert_eq!(snapshot().await.unwrap().unwrap().usage.len(), 1);
    db::admin_delete_account(&s.pool, &s.team_id, &a)
        .await
        .unwrap();
    assert!(snapshot().await.unwrap().unwrap().usage.is_empty());
    assert_eq!(
        db::list_events(&s.pool, &s.team_id, 0, 100)
            .await
            .unwrap()
            .len(),
        3
    );
    assert_eq!(mark(&bob, &b).await.unwrap().status(), 204);
    db::disable_user(&s.pool, &uid).await.unwrap();
    assert!(snapshot().await.unwrap().unwrap().usage.is_empty());
    assert_eq!(mark(&bob, &a).await.unwrap().status(), 401);
}

#[tokio::test]
async fn old_schema_upgrades_and_devices_revoke_independently() {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::connect(&Config {
        device_setup_hash: None,
        bind: "127.0.0.1:0".into(),
        database: dir.path().join("upgrade.sqlite"),
        token_pepper: "ab".repeat(32),
        retention_days: 7,
    })
    .await
    .unwrap();
    sqlx::raw_sql(include_str!("../../../migrations/0001_init.sql"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../../../migrations/0002_account_secrets.sql"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql("INSERT INTO teams VALUES ('t','QA',1); INSERT INTO users VALUES ('u','t','QA','old','abc',0,1);").execute(&pool).await.unwrap();
    db::migrate(&pool).await.unwrap();
    db::migrate(&pool).await.unwrap();
    assert_eq!(
        db::find_user_by_hash(&pool, "old")
            .await
            .unwrap()
            .unwrap()
            .id,
        "u"
    );
    sqlx::raw_sql("INSERT INTO devices(id,user_id,label,token_hash,token_prefix,revoked_at,created_at) VALUES ('d','u','QA','new','xxx',NULL,1); UPDATE devices SET revoked_at=2 WHERE id='u'").execute(&pool).await.unwrap();
    assert!(db::find_user_by_hash(&pool, "old").await.unwrap().is_none());
    assert_eq!(
        db::find_user_by_hash(&pool, "new")
            .await
            .unwrap()
            .unwrap()
            .id,
        "u"
    );
}

#[tokio::test]
async fn dedup_retains_newest_observation_even_if_received_first() {
    let s = spawn().await;
    let id = remote_id();
    create_account(&s, &id).await;
    let sample = |t: i64, plan: &str| account_desk_protocol::ObservationUpload {
        account_id: id.clone(),
        observed_at: t,
        plan: plan.into(),
        availability: "available".into(),
        state: "connected".into(),
        quota: None,
        online_verified_at: None,
    };
    let writer = auth::AuthUser {
        id: s.user_id.clone(),
        team_id: s.team_id.clone(),
        name: "Alice".into(),
        device_id: sqlx::query_scalar("SELECT id FROM devices WHERE user_id=?")
            .bind(&s.user_id)
            .fetch_one(&s.pool)
            .await
            .unwrap(),
        role: "member".into(),
    };
    let batch = [sample(200, "plus"), sample(200, "pro"), sample(100, "free")];
    for expected in [3, 0] {
        let rows = db::insert_observations(&s.pool, &writer, &batch, 300)
            .await
            .unwrap();
        assert_eq!(rows.len(), expected);
    }
    let placeholder = account_desk_protocol::ObservationUpload {
        state: "unreachable".into(),
        ..sample(400, "free")
    };
    let ignored = db::insert_observations(&s.pool, &writer, &[placeholder], 400)
        .await
        .unwrap();
    assert!(ignored.is_empty());
    // Simulate a placeholder already stored by an older version.
    sqlx::query("INSERT INTO observations (team_id, account_id, user_id, observed_at, plan, availability, state, received_at)
                 VALUES (?1, ?2, ?3, 500, 'free', 'unchecked', 'unreachable', 500)")
        .bind(&s.team_id).bind(&id).bind(&s.user_id).execute(&s.pool).await.unwrap();
    let before = db::list_accounts(&s.pool, &s.team_id, false, None)
        .await
        .unwrap();
    assert_eq!(before[0].latest.as_ref().unwrap().plan, "pro");
    db::retention(&s.pool, 7).await.unwrap();
    let rows = db::list_accounts(&s.pool, &s.team_id, false, None)
        .await
        .unwrap();
    assert_eq!(rows[0].latest.as_ref().unwrap().plan, "pro");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM observations")
            .fetch_one(&s.pool)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn same_timestamp_status_can_return_to_an_earlier_value() {
    let s = spawn().await;
    let id = remote_id();
    create_account(&s, &id).await;
    let time = account_desk_protocol::now_seconds();
    let sample = |status: &str| {
        json!({
            "accountId": id, "observedAt": time, "plan":"plus",
            "availability":status, "state":"connected"
        })
    };
    for (status, expected) in [
        ("available", 1),
        ("available", 0),
        ("unavailable", 1),
        ("available", 1),
        ("available", 0),
    ] {
        let response = observations(&s, json!({"observations":[sample(status)]})).await;
        assert_eq!(response.status(), 200);
        assert_eq!(
            response.json::<Value>().await.unwrap()["accepted"],
            expected
        );
        let rows = db::list_accounts(&s.pool, &s.team_id, false, None)
            .await
            .unwrap();
        assert_eq!(rows[0].latest.as_ref().unwrap().availability, status);
    }
    let round_trip =
        json!({"observations":[sample("unavailable"),sample("available"),sample("unavailable")]});
    for expected in [3, 0] {
        let response = observations(&s, round_trip.clone()).await;
        assert_eq!(
            response.json::<Value>().await.unwrap()["accepted"],
            expected
        );
    }
}

#[tokio::test]
async fn workspace_access_claims_devices_and_leave() {
    let s = spawn().await;
    sqlx::query("UPDATE users SET role='owner'")
        .execute(&s.pool)
        .await
        .unwrap();
    let id = remote_id();
    create_account(&s, &id).await;
    sqlx::query(
        "UPDATE accounts SET secret_nonce='a',secret_ciphertext='b',key_version=1,revision=1",
    )
    .execute(&s.pool)
    .await
    .unwrap();
    let token = auth::generate_token();
    let bob = db::create_user(
        &s.pool,
        &s.team_id,
        "Bob",
        &auth::hash_token(&[0xab; 32], &token),
        &token[..12],
    )
    .await
    .unwrap();
    let http = client();
    let base = format!("http://{}/v1", s.addr);
    let act = |key: &str, body: Value| {
        http.post(format!("{base}/workspace"))
            .bearer_auth(key)
            .json(&body)
            .send()
    };
    let list = || {
        http.get(format!("{base}/accounts?include=secret"))
            .bearer_auth(&token)
            .send()
    };
    let info = || {
        http.get(format!("{base}/team"))
            .bearer_auth(&s.token)
            .send()
    };
    let read = || {
        http.post(format!("{base}/accounts/secrets"))
            .bearer_auth(&token)
            .json(&json!([id]))
            .send()
    };
    let op = |kind: &str, version: i64, value: &str| json!({"kind":kind,"version":version,"target":bob,"accountId":id,"value":value});
    assert_eq!(
        act(&s.token, json!({"kind":"leave"}))
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(act(&token, op("claim", 0, "")).await.unwrap().status(), 204);
    assert_eq!(
        act(&s.token, op("assign", 0, "")).await.unwrap().status(),
        409
    );
    assert_eq!(
        act(&s.token, op("assign", 1, "")).await.unwrap().status(),
        204
    );
    assert_eq!(
        act(&token, op("access", 2, "5")).await.unwrap().status(),
        403
    );
    assert!(read().await.unwrap().json::<Value>().await.unwrap()[0]["secret"].is_null());
    assert!(list().await.unwrap().json::<Value>().await.unwrap()[0]["secret"].is_null());
    assert_eq!(
        act(&s.token, op("access", 2, "3")).await.unwrap().status(),
        204
    );
    assert_eq!(
        read().await.unwrap().json::<Value>().await.unwrap()[0]["secret"]["nonce"],
        "a"
    );
    assert_eq!(
        act(
            &token,
            json!({"kind":"intent","accountId":id,"attempt":"first"})
        )
        .await
        .unwrap()
        .status(),
        204
    );
    assert_eq!(
        act(&token, json!({"kind":"login","accountId":id}))
            .await
            .unwrap()
            .status(),
        204
    );
    let view = info().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(view["usage"], json!([]));
    assert_eq!(view["workspace"]["activity"][0]["accountId"], id);
    assert_eq!(view["workspace"]["directory"][&id]["assignee"], bob);
    assert_eq!(view["workspace"]["members"].as_array().unwrap().len(), 2);
    assert_eq!(
        act(&s.token, op("access", 3, "0")).await.unwrap().status(),
        204
    );
    assert_eq!(
        list().await.unwrap().json::<Value>().await.unwrap(),
        json!([])
    );
    assert_eq!(
        read().await.unwrap().json::<Value>().await.unwrap(),
        json!([])
    );
    assert_eq!(
        act(&token, json!({"kind":"login","accountId":id}))
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        act(&token, json!({"kind":"leave"})).await.unwrap().status(),
        204
    );
    assert_eq!(list().await.unwrap().status(), 401);
    let view = info().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(view["workspace"]["activity"], json!([]));
    assert!(view["workspace"]["directory"][&id]["assignee"].is_null());
    assert_eq!(view["workspace"]["directory"][&id]["number"], 1);
}

#[tokio::test]
async fn incremental_secrets_and_read_only_permissions() {
    let s = spawn().await;
    let id = remote_id();
    create_account(&s, &id).await;
    create_account(&s, &remote_id()).await;
    let http = client();
    let batch = || {
        http.post(format!("http://{}/v1/accounts/secrets", s.addr))
            .bearer_auth(&s.token)
            .json(&json!([id]))
            .send()
    };
    let rows = batch().await.unwrap().json::<Vec<Value>>().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["remoteId"], id);
    sqlx::query("UPDATE users SET role='viewer'")
        .execute(&s.pool)
        .await
        .unwrap();
    assert_eq!(batch().await.unwrap().status(), 403);
    for path in ["accounts?include=secret", "accounts"] {
        let response = http
            .get(format!("http://{}/v1/{path}", s.addr))
            .bearer_auth(&s.token)
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            if path == "accounts" { 200 } else { 403 }
        );
    }
    assert_eq!(
        http.put(format!("http://{}/v1/me/usage", s.addr))
            .bearer_auth(&s.token)
            .json(&json!({"accountId":id}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
}

async fn create_account(server: &TestServer, remote_id: &str) -> Value {
    client()
        .post(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .json(&json!({
            "remoteId": remote_id,
            "label": "a***@example.com",
            "plan": "plus"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn observations(server: &TestServer, values: Value) -> reqwest::Response {
    observations_with_token(server.addr, &server.token, values).await
}

async fn observations_with_token(
    addr: SocketAddr,
    token: &str,
    values: Value,
) -> reqwest::Response {
    client()
        .post(format!("http://{addr}/v1/observations"))
        .bearer_auth(token)
        .json(&values)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn rejects_missing_token() {
    let server = spawn().await;
    let response = client()
        .get(format!("http://{}/v1/team", server.addr))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn team_info_and_account_observation_flow() {
    let server = spawn().await;
    let info: Value = client()
        .get(format!("http://{}/v1/team", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info["teamId"], server.team_id);
    assert_eq!(info["userId"], server.user_id);
    assert_eq!(info["protocolVersion"], PROTOCOL_VERSION);

    let id = remote_id();
    let created = create_account(&server, &id).await;
    assert_eq!(created["remoteId"], id);

    let accounts: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(accounts.len(), 1);
    assert!(accounts[0]["latest"].is_null());

    let observed_at = account_desk_protocol::now_seconds();
    let response = observations(
        &server,
        json!({
            "observations": [{
                "accountId": id,
                "observedAt": observed_at,
                "plan": "plus",
                "availability": "available",
                "state": "connected",
                "quota": {
                    "windows": [{
                        "usedPercent": 42.0,
                        "durationMinutes": 300,
                        "resetsAt": observed_at + 3600
                    }],
                    "resetCards": 1,
                    "nextCardExpiry": observed_at + 7200,
                    "cardExpiries": [observed_at + 7200],
                    "status": "available"
                },
                "onlineVerifiedAt": observed_at
            }]
        }),
    )
    .await;
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    let accounts: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(accounts[0]["latest"]["state"], "connected");

    let latest = &accounts[0]["latest"];
    assert_eq!(latest["observedAt"], observed_at);
    assert_eq!(latest["sourceUser"], "Alice");
    assert_eq!(latest["quota"]["windows"][0]["usedPercent"], 42.0);

    // A newer empty reading or failure cannot replace verified quota.
    let newer = observed_at + 60;
    let response = observations(
        &server,
        json!({
            "observations": [{
                "accountId": id,
                "observedAt": newer,
                "plan": "plus",
                "availability": "available",
                "state": "connected",
                "quota": null,
                "onlineVerifiedAt": newer
            }]
        }),
    )
    .await;
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let newer_observed = observed_at + 30;
    let response = observations(
        &server,
        json!({
            "observations": [{
                "accountId": id,
                "observedAt": newer_observed,
                "plan": "plus",
                "availability": "available",
                "state": "unreachable",
                "quota": null,
                "onlineVerifiedAt": null
            }]
        }),
    )
    .await;
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    let accounts: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(accounts[0]["latest"]["observedAt"], observed_at);
    assert_eq!(
        accounts[0]["latest"]["quota"]["windows"][0]["usedPercent"],
        42.0
    );
    assert_eq!(accounts[0]["latest"]["state"], "connected");

    let events: Vec<Value> = client()
        .get(format!("http://{}/v1/events?since=0", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(events
        .iter()
        .any(|event| event["kind"] == "account.created"));
    assert!(events
        .iter()
        .any(|event| event["kind"] == "observation.updated"));

    let response = client()
        .delete(format!("http://{}/v1/accounts/{id}", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT);
    let accounts: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(accounts.is_empty());
}

#[tokio::test]
async fn rejects_unknown_secret_fields() {
    let server = spawn().await;
    let id = remote_id();
    create_account(&server, &id).await;
    let response = observations(
        &server,
        json!({
            "observations": [{
                "accountId": id,
                "observedAt": account_desk_protocol::now_seconds(),
                "plan": "plus",
                "availability": "available",
                "state": "connected",
                "quota": null,
                "onlineVerifiedAt": null,
                "password": "must-not-cross-the-wire"
            }]
        }),
    )
    .await;
    assert_eq!(response.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn isolates_teams() {
    let server = spawn().await;
    let id = remote_id();
    create_account(&server, &id).await;
    let other_team = db::create_team(&server.pool, "Other").await.unwrap();
    let other_token = auth::generate_token();
    let pepper = hex::decode("ab".repeat(32)).unwrap();
    let hash = auth::hash_token(&pepper, &other_token);
    db::create_user(
        &server.pool,
        &other_team.id,
        "Bob",
        &hash,
        &other_token[..12],
    )
    .await
    .unwrap();
    let accounts: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&other_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(accounts.is_empty());
    let response = observations_with_token(
        server.addr,
        &other_token,
        json!({
            "observations": [{
                "accountId": id,
                "observedAt": account_desk_protocol::now_seconds(),
                "plan": "plus",
                "availability": "available",
                "state": "connected",
                "quota": null,
                "onlineVerifiedAt": null
            }]
        }),
    )
    .await;
    assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn ten_members_can_share_one_marker_target_and_retry_observations() {
    let s = spawn().await;
    let accounts: Vec<String> = (0..100).map(|_| remote_id()).collect();
    for id in &accounts {
        create_account(&s, id).await;
    }
    let mut jobs = tokio::task::JoinSet::new();
    for i in 0..10 {
        let token = auth::generate_token();
        let user = db::create_user_with_role(
            &s.pool,
            &s.team_id,
            &format!("member{i}"),
            &auth::hash_token(&[0xab; 32], &token),
            &token[..12],
            "operator",
        )
        .await
        .unwrap();
        let ids = accounts.clone();
        let addr = s.addr;
        jobs.spawn(async move {
            let http = client();
            let batch = json!({"observations":ids[i*10..i*10+10].iter().map(|id|json!({
                "accountId":id,"observedAt":account_desk_protocol::now_seconds(),"plan":"plus",
                "availability":"available","state":"connected","quota":null,"onlineVerifiedAt":null
            })).collect::<Vec<_>>()});
            for accepted in [10, 0] {
                let response = http
                    .post(format!("http://{addr}/v1/observations"))
                    .bearer_auth(&token)
                    .json(&batch)
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json::<Value>()
                    .await
                    .unwrap();
                assert_eq!(response["accepted"], accepted);
            }
            for account in [&ids[i], &ids[0]] {
                let response = http
                    .put(format!("http://{addr}/v1/me/usage"))
                    .bearer_auth(&token)
                    .json(&json!({"accountId":account}))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), 204, "{user}");
            }
        });
    }
    while let Some(result) = jobs.join_next().await {
        result.unwrap();
    }
    let snapshot = db::team_info(&s.pool, &s.team_id, &s.user_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.usage.len(), 10);
    assert!(snapshot
        .usage
        .iter()
        .all(|row| row.account_id == accounts[0]));
    assert_eq!(
        db::list_events(&s.pool, &s.team_id, 0, 500)
            .await
            .unwrap()
            .len(),
        200
    );
    let rows = db::list_accounts(&s.pool, &s.team_id, false, None)
        .await
        .unwrap();
    assert_eq!(rows.iter().filter(|a| a.latest.is_some()).count(), 100);
}

#[tokio::test]
async fn streams_more_than_one_page_and_disconnects_revoked_devices() {
    let s = spawn().await;
    sqlx::query(
        "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<230)
        INSERT INTO events(team_id,kind,payload_json,created_at)
        SELECT ?1,'test','{}',unixepoch() FROM seq",
    )
    .bind(&s.team_id)
    .execute(&s.pool)
    .await
    .unwrap();
    let mut stream = client()
        .get(format!("http://{}/v1/stream", s.addr))
        .bearer_auth(&s.token)
        .send()
        .await
        .unwrap();
    let mut text = String::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(chunk) = stream.chunk().await.unwrap() {
            text.push_str(std::str::from_utf8(&chunk).unwrap());
            if text.matches("\n\n").count() >= 230 {
                break;
            }
        }
    })
    .await
    .unwrap();
    let ids: Vec<usize> = text
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .map(|v| v.parse().unwrap())
        .collect();
    assert_eq!(ids, (1..=230).collect::<Vec<_>>());
    db::disable_user(&s.pool, &s.user_id).await.unwrap();
    create_account_for_stream(&s).await;
    let next = tokio::time::timeout(Duration::from_secs(7), stream.chunk())
        .await
        .unwrap()
        .unwrap();
    assert!(next.is_none());
}

async fn create_account_for_stream(s: &TestServer) {
    let token = auth::generate_token();
    db::create_user(
        &s.pool,
        &s.team_id,
        "Bob",
        &auth::hash_token(&[0xab; 32], &token),
        &token[..12],
    )
    .await
    .unwrap();
    client()
        .post(format!("http://{}/v1/accounts", s.addr))
        .bearer_auth(token)
        .json(&json!({"remoteId": remote_id(),"label":"test","plan":"plus"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
}

#[tokio::test]
async fn usage_hints_are_transient_scoped_and_do_not_advance_the_cursor() {
    let s = spawn().await;
    let id = remote_id();
    create_account(&s, &id).await;
    let events = db::list_events(&s.pool, &s.team_id, 0, 100).await.unwrap();
    let last = events.last().unwrap().id;
    let other = db::create_team(&s.pool, "Other").await.unwrap();
    let token = auth::generate_token();
    db::create_user(
        &s.pool,
        &other.id,
        "Observer",
        &auth::hash_token(&[0xab; 32], &token),
        &token[..12],
    )
    .await
    .unwrap();
    let http = client();
    let subscribe = |token: &str| {
        http.get(format!("http://{}/v1/stream", s.addr))
            .bearer_auth(token)
            .header("Last-Event-ID", last)
            .send()
    };
    let mut mine = subscribe(&s.token).await.unwrap();
    let mut unrelated = subscribe(&token).await.unwrap();
    let info = db::team_info(&s.pool, &s.team_id, &s.user_id)
        .await
        .unwrap()
        .unwrap();
    assert!(info.capabilities.iter().any(|v| v == "teamStreamV1"));
    for value in [id.as_str(), ""] {
        let result = http
            .put(format!("http://{}/v1/me/usage", s.addr))
            .bearer_auth(&s.token)
            .json(&json!({"accountId":value}))
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), 204);
        let frame = tokio::time::timeout(Duration::from_secs(3), async {
            let mut frame = String::new();
            while !frame.contains("\n\n") {
                let bytes = mine.chunk().await.unwrap().unwrap();
                frame.push_str(std::str::from_utf8(&bytes).unwrap());
            }
            frame
        })
        .await
        .unwrap();
        assert_eq!(frame, "event: usage.changed\ndata: {}\n\n");
    }
    assert!(db::list_events(&s.pool, &s.team_id, last, 100)
        .await
        .unwrap()
        .is_empty());
    assert!(
        tokio::time::timeout(Duration::from_millis(350), unrelated.chunk())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn streams_events() {
    let server = spawn().await;
    let id = remote_id();
    create_account(&server, &id).await;
    let mut response = client()
        .get(format!("http://{}/v1/stream", server.addr))
        .bearer_auth(&server.token)
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let post_client = client();
    let addr = server.addr;
    let token = server.token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = post_client
            .post(format!("http://{addr}/v1/observations"))
            .bearer_auth(token)
            .json(&json!({
                "observations": [{
                    "accountId": id,
                    "observedAt": account_desk_protocol::now_seconds(),
                    "plan": "plus",
                    "availability": "available",
                    "state": "connected",
                    "quota": null,
                    "onlineVerifiedAt": null
                }]
            }))
            .send()
            .await;
    });
    let mut body = String::new();
    let saw_event = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(chunk) = response.chunk().await.unwrap() {
            body.push_str(&String::from_utf8_lossy(&chunk));
            if body.contains("observation.updated") {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    assert!(
        saw_event,
        "SSE body did not contain observation.updated: {body}"
    );
}

#[tokio::test]
async fn stores_encrypted_secrets_identity_and_revision_conflicts() {
    use base64::Engine;
    let server = spawn().await;
    let id = remote_id();
    let identity = "ab".repeat(32);
    let nonce = base64::engine::general_purpose::STANDARD.encode([0u8; 12]);
    let ciphertext = base64::engine::general_purpose::STANDARD.encode(b"opaque-ciphertext");
    let response = client()
        .post(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .json(&json!({
            "remoteId": id,
            "label": "a***@example.com",
            "plan": "plus",
            "identityKey": identity,
            "keyVersion": 1,
            "secret": { "nonce": nonce, "ciphertext": ciphertext }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::CREATED);
    let created: Value = response.json().await.unwrap();
    assert_eq!(created["revision"], 1);
    assert_eq!(created["hasSecret"], true);
    assert_eq!(created["identityKey"], identity);
    assert!(created.get("secret").is_none());
    let duplicate_identity = client()
        .post(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .json(&json!({
            "remoteId": remote_id(),
            "label": "b***@example.com",
            "plan": "plus",
            "identityKey": identity
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate_identity.status(), reqwest::StatusCode::CONFLICT);

    let with_secret: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts?include=secret", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(with_secret.len(), 1);
    assert_eq!(with_secret[0]["secret"]["nonce"], nonce);
    assert_eq!(with_secret[0]["secret"]["ciphertext"], ciphertext);

    let without_secret: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(without_secret[0]["hasSecret"], true);
    assert!(without_secret[0].get("secret").is_none());

    let next_ciphertext = base64::engine::general_purpose::STANDARD.encode(b"opaque-ciphertext-v2");
    let updated = client()
        .patch(format!("http://{}/v1/accounts/{id}", server.addr))
        .bearer_auth(&server.token)
        .json(&json!({
            "baseRevision": 1,
            "keyVersion": 1,
            "secret": { "nonce": nonce, "ciphertext": next_ciphertext }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(updated.status(), reqwest::StatusCode::OK);
    let updated: Value = updated.json().await.unwrap();
    assert_eq!(updated["revision"], 2);

    let member_token = auth::generate_token();
    let member_hash = auth::hash_token(&[0xab; 32], &member_token);
    db::create_user(
        &server.pool,
        &server.team_id,
        "Bob",
        &member_hash,
        &member_token[..12],
    )
    .await
    .unwrap();
    let owner_list: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(owner_list[0]["canDelete"], true);
    let member_list: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&member_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(member_list[0]["canDelete"], false);
    let third_ciphertext =
        base64::engine::general_purpose::STANDARD.encode(b"opaque-ciphertext-v3");
    let denied = client()
        .patch(format!("http://{}/v1/accounts/{id}", server.addr))
        .bearer_auth(&member_token)
        .json(&json!({"plan":"free"}))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 403);
    sqlx::query("INSERT INTO account_access SELECT ?,id,4 FROM users WHERE name='Bob'")
        .bind(&id)
        .execute(&server.pool)
        .await
        .unwrap();
    let member_update = client()
        .patch(format!("http://{}/v1/accounts/{id}", server.addr))
        .bearer_auth(&member_token)
        .json(&json!({
            "baseRevision": 2,
            "keyVersion": 1,
            "secret": { "nonce": nonce, "ciphertext": third_ciphertext }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(member_update.status(), reqwest::StatusCode::OK);
    let member_update: Value = member_update.json().await.unwrap();
    assert_eq!(member_update["revision"], 3);
    let member_delete = client()
        .delete(format!("http://{}/v1/accounts/{id}", server.addr))
        .bearer_auth(&member_token)
        .send()
        .await
        .unwrap();
    assert_eq!(member_delete.status(), reqwest::StatusCode::FORBIDDEN);

    let stale = client()
        .patch(format!("http://{}/v1/accounts/{id}", server.addr))
        .bearer_auth(&server.token)
        .json(&json!({
            "baseRevision": 1,
            "keyVersion": 1,
            "secret": { "nonce": nonce, "ciphertext": next_ciphertext }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status(), reqwest::StatusCode::CONFLICT);

    let duplicate = client()
        .post(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .json(&json!({
            "remoteId": remote_id(),
            "label": "b***@example.com",
            "plan": "plus",
            "identityKey": identity,
            "keyVersion": 1,
            "secret": { "nonce": nonce, "ciphertext": next_ciphertext }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate.status(), reqwest::StatusCode::CONFLICT);

    let deleted = client()
        .delete(format!("http://{}/v1/accounts/{id}", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), reqwest::StatusCode::NO_CONTENT);
    let blocked = client()
        .post(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&server.token)
        .json(&json!({
            "remoteId": id,
            "label": "c***@example.com",
            "plan": "pro",
            "identityKey": "cd".repeat(32),
            "keyVersion": 1,
            "secret": { "nonce": nonce, "ciphertext": base64::engine::general_purpose::STANDARD.encode(b"blocked") }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), reqwest::StatusCode::CONFLICT);
    let visible: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts?include=secret", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(visible.is_empty());
}

#[tokio::test]
async fn updates_display_name_without_changing_identity_or_permissions() {
    let server = spawn().await;
    let renamed = client()
        .patch(format!("http://{}/v1/me", server.addr))
        .bearer_auth(&server.token)
        .json(&json!({"name": "  小明  "}))
        .send()
        .await
        .unwrap();
    assert_eq!(renamed.status(), reqwest::StatusCode::OK);
    let info: Value = renamed.json().await.unwrap();
    assert_eq!(info["userName"], "小明");
    assert_eq!(info["userId"], server.user_id);

    let id = remote_id();
    let account = create_account(&server, &id).await;
    assert_eq!(account["owner"], "小明");
    assert_eq!(account["canDelete"], true);

    for invalid in [
        json!({"name": ""}),
        json!({"name": "x".repeat(41)}),
        json!({"name": "a
b"}),
    ] {
        let response = client()
            .patch(format!("http://{}/v1/me", server.addr))
            .bearer_auth(&server.token)
            .json(&invalid)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
    }

    let member_token = auth::generate_token();
    let member_hash = auth::hash_token(&[0xab; 32], &member_token);
    db::create_user(
        &server.pool,
        &server.team_id,
        "Bob",
        &member_hash,
        &member_token[..12],
    )
    .await
    .unwrap();
    let duplicate_name = client()
        .patch(format!("http://{}/v1/me", server.addr))
        .bearer_auth(&member_token)
        .json(&json!({"name": "小明"}))
        .send()
        .await
        .unwrap();
    assert_eq!(duplicate_name.status(), reqwest::StatusCode::OK);
    let member_list: Vec<Value> = client()
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&member_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(member_list[0]["owner"], "小明");
    assert_eq!(member_list[0]["canDelete"], false);
}

#[tokio::test]
async fn concurrent_writers_wait_before_upload_and_recheck_access() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let request = |id: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(id.repeat(64))
            .header("x-account-desk-delta", "1")
            .json(&body)
    };
    let post = |id: &str, body| request(id, body).send();
    let reserve = |version, count| json!({"op":"prepareSync","version":version,"deltaCount":count});
    let push = |version| json!({"op":"sync","version":version,"deltaCount":0,"registry":{},"payload":"A".repeat(160)});
    let ok = |r: Result<reqwest::Response, reqwest::Error>| async move {
        r.unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let a = ok(post(
        "1",
        json!({"op":"create","name":"A","setup":"a".repeat(64)}),
    )
    .await)
    .await;
    assert_eq!(a["writeTurns"], true);
    ok(post("1", push(0)).await).await;
    ok(post("1",json!({"op":"pair","ticket":"b".repeat(64),"wrapped":"B".repeat(96),"end":account_desk_protocol::now_seconds()+3600})).await).await;
    let b = ok(post("2", json!({"op":"join","name":"B","ticket":"b".repeat(64)})).await).await;
    let first = ok(post("1", reserve(1, 0)).await).await;
    let token = first["writeTurn"].as_str().unwrap();
    let pending = tokio::spawn(post("2", reserve(1, 0)));
    let legacy = tokio::spawn(post("2", json!({"op":"sync","layout":{},"version":1})));
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(!pending.is_finished() && !legacy.is_finished());
    // A heartbeat remains available. A different device cannot spend the ticket.
    let beat = tokio::time::timeout(
        Duration::from_secs(2),
        post("2", json!({"op":"sync","version":1})),
    )
    .await
    .unwrap();
    assert_eq!(ok(beat).await["version"], 1);
    assert_eq!(
        request("2", push(1))
            .header("x-account-desk-turn", token)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        ok(request("1", push(1))
            .header("x-account-desk-turn", token)
            .send()
            .await)
        .await["version"],
        2
    );
    assert_eq!(ok(legacy.await.unwrap()).await["version"], 2);
    let stale = ok(pending.await.unwrap()).await;
    assert_eq!(stale["version"], 2);
    assert!(stale["writeTurn"].is_null());
    assert_eq!(
        request("1", push(2))
            .header("x-account-desk-turn", token)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    let second = ok(post("1", reserve(2, 0)).await).await;
    let waiting = tokio::spawn(post("2", reserve(2, 0)));
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(!waiting.is_finished());
    ok(post(
        "1",
        json!({"op":"suspend","id":b["device"],"suspended":true}),
    )
    .await)
    .await;
    let invalid = request(
        "1",
        json!({"op":"sync","version":2,"payload":"bad","registry":{}}),
    )
    .header("x-account-desk-turn", second["writeTurn"].as_str().unwrap())
    .send()
    .await
    .unwrap();
    assert_eq!(invalid.status(), 400);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), waiting)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .status(),
        423
    );
    assert_eq!(
        ok(post("1", json!({"op":"sync","version":2})).await).await["version"],
        2
    );
}

async fn heartbeat(s: &TestServer, key: &str, body: Value) -> Value {
    client()
        .post(format!("http://{}/v1/device-books", s.addr))
        .bearer_auth(key.repeat(64))
        .header("x-account-desk-distribution", "1")
        .header("x-account-desk-delta", "1")
        .header("x-account-desk-heartbeat", "1")
        .json(&body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn encrypted_delta_cursors_legacy_writes_and_checkpoint_races() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let send = |d: &str, updated: bool, cursor: u32, body: Value| {
        let mut r = client().post(&url).bearer_auth(d.repeat(64));
        if updated {
            r = r
                .header("x-account-desk-delta", "1")
                .header("x-account-desk-samples", cursor);
        }
        r.json(&body).send()
    };
    let a = |body| send("1", true, 0, body);
    let b = |body| send("2", true, 0, body);
    let legacy = |body| send("2", false, 0, body);
    let pull = |v| json!({"op":"sync","version":v});
    let snapshot = |v, count| json!({"op":"sync","version":v,"payload":"A".repeat(160),"registry":{},"deltaCount":count});
    let patch = |v, count, samples| json!({"op":"sync","version":v,"delta":"B".repeat(96),"deltaCount":count,"samples":samples});
    let ok = |response: Result<reqwest::Response, reqwest::Error>| async move {
        response
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    ok(a(json!({"op":"create","name":"A","setup":"a".repeat(64)})).await).await;
    // Even an accidental opt-in on an upload must return the full receipt.
    let first_write = heartbeat(&s, "1", snapshot(0, 0)).await;
    assert_eq!(first_write["version"], 1);
    assert!(first_write["heartbeat"].is_null());
    assert_eq!(first_write["registry"], json!({}));
    let invitation =
        ok(a(json!({"op":"pair","ticket":"b".repeat(64),"wrapped":"C".repeat(96)})).await).await;
    assert!(invitation["expires"].is_number());
    assert!(invitation["payload"].is_null() && invitation["deltaSync"].is_null());
    let joined = ok(legacy(json!({"op":"join","ticket":"b".repeat(64),"name":"B"})).await).await;
    assert_eq!(joined["payload"], "A".repeat(160));
    assert_eq!(a(patch(1, 0, false)).await.unwrap().status(), 409);
    let receipt = ok(a(patch(1, 0, true)).await).await;
    assert_eq!(receipt["version"], 1);
    assert_eq!(receipt["deltaSync"]["count"], 1);
    let presence = heartbeat(&s, "1", pull(0)).await;
    assert_eq!(presence["version"], 1);
    assert_eq!(presence["heartbeat"]["sampleCursor"], 1);
    assert_eq!(presence["heartbeat"]["checkpoint"], false);
    assert_eq!(presence["devices"].as_array().unwrap().len(), 2);
    for field in ["payload", "registry", "claims", "copyTags", "deltaSync"] {
        assert!(presence[field].is_null());
    }
    // Observation patches advance only the count. A stale checkpoint
    // must be refused before the client uploads its snapshot.
    let stale = ok(a(json!({"op":"prepareSync","version":1,"deltaCount":0})).await).await;
    assert_eq!(stale["version"], 1);
    assert_eq!(stale["deltaCount"], 1);
    assert_eq!(stale["writeTurn"], Value::Null);
    assert_eq!(a(snapshot(1, 0)).await.unwrap().status(), 409);
    let seen = ok(send("1", true, 1, pull(1)).await).await;
    assert_eq!(seen["deltaSync"]["entries"], json!([]));
    let old = ok(legacy(pull(0)).await).await;
    assert_eq!(old["payload"], "A".repeat(160));
    assert!(old["deltaSync"].is_null());
    ok(legacy(json!({"op":"sync","version":1,"payload":"D".repeat(160),"registry":{}})).await)
        .await;
    let updated = ok(b(pull(1)).await).await;
    assert_eq!(updated["payload"], "D".repeat(160));
    assert_eq!(
        updated["deltaSync"]["entries"],
        json!([[1, 1, "B".repeat(96)]])
    );
    assert_eq!(updated["deltaSync"]["checkpoint"], true);
    ok(a(snapshot(2, 1)).await).await;
    let mut invalid = patch(3, 0, false);
    invalid["registry"] = json!({"invalid":["",""]});
    assert_eq!(a(invalid).await.unwrap().status(), 409);
    let (first, second) = tokio::join!(a(patch(3, 0, false)), b(patch(3, 0, false)));
    let mut statuses = [
        first.unwrap().status().as_u16(),
        second.unwrap().status().as_u16(),
    ];
    statuses.sort();
    assert_eq!(statuses, [200, 409]);
    ok(a(patch(4, 1, false)).await).await;
    let delta = ok(b(pull(4)).await).await;
    assert!(delta["payload"].is_null());
    assert_eq!(
        delta["deltaSync"]["entries"],
        json!([[2, 4, "B".repeat(96)]])
    );
    let all = ok(b(pull(0)).await).await;
    assert_eq!(all["version"], 5);
    assert_eq!(all["payload"], "A".repeat(160));
    assert_eq!(all["deltaSync"]["entries"].as_array().unwrap().len(), 2);
    let pair = json!({"op":"pair","ticket":"c".repeat(64),"wrapped":"A".repeat(96)});
    assert_eq!(a(pair.clone()).await.unwrap().status(), 409);
    assert_eq!(legacy(pull(3)).await.unwrap().status(), 409);
    assert_eq!(ok(a(pull(5)).await).await["deltaSync"]["checkpoint"], true);
    let presence = heartbeat(&s, "1", pull(0)).await;
    assert_eq!(presence["version"], 5);
    assert_eq!(presence["heartbeat"]["sampleCursor"], 0);
    assert_eq!(presence["heartbeat"]["checkpoint"], true);
    assert!(presence["payload"].is_null() && presence["deltaSync"].is_null());
    ok(a(snapshot(5, 2)).await).await;
    assert_eq!(ok(legacy(pull(3)).await).await["version"], 6);
    ok(b(pull(6)).await).await;
    ok(a(pair).await).await;
    assert_eq!(a(patch(6, 0, false)).await.unwrap().status(), 409);
    let cancelled = ok(a(json!({"op":"cancel"})).await).await;
    assert!(cancelled["expires"].is_null());
    assert!(cancelled["payload"].is_null() && cancelled["deltaSync"].is_null());
    assert_eq!(ok(a(patch(6, 0, false)).await).await["version"], 7);
}

#[tokio::test]
async fn independent_primaries_and_reversible_guest_suspension() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let req = |d: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(d.repeat(64))
            .json(&body)
            .send()
    };
    let pair = |t: &str, p: bool, end: Option<i64>| json!({"op":"pair","ticket":t.repeat(64),"primary":p,"wrapped":"A".repeat(96),"end":end});
    let join = |n: &str| json!({"op":"join","name":n,"ticket":n.repeat(64)});
    let sync = json!({"op":"sync","version":0});
    let a: Value = req(
        "1",
        json!({"op":"create","name":"one","setup":"a".repeat(64)}),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(req("1", json!({"op":"leave"})).await.unwrap().status(), 403);
    assert_eq!(req("1", pair("2", true, None)).await.unwrap().status(), 200);
    let b: Value = req("2", join("2")).await.unwrap().json().await.unwrap();
    assert_eq!(b["primary"], true);
    let retried: Value = req("2", join("2")).await.unwrap().json().await.unwrap();
    assert_eq!(retried["device"], b["device"]);
    assert_eq!(retried["wrapped"], b["wrapped"]);
    assert!(!req("3", join("2")).await.unwrap().status().is_success());
    let created: Value = req(
        "1",
        json!({"op":"create","name":"one","setup":"a".repeat(64)}),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(created["device"], a["device"]);
    for op in ["remove", "suspend"] {
        let mut action = json!({"op":op,"id":a["device"]});
        if op == "suspend" {
            action["suspended"] = json!(true);
        }
        assert_eq!(req("2", action).await.unwrap().status(), 403);
    }
    let end = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 86400;
    assert_eq!(
        req("1", pair("3", false, Some(end)))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        req("2", pair("4", false, None)).await.unwrap().status(),
        200
    );
    let c: Value = req("3", join("3")).await.unwrap().json().await.unwrap();
    let d: Value = req("4", join("4")).await.unwrap().json().await.unwrap();
    let pause = |id: &Value, suspended: bool| json!({"op":"suspend","id":id,"suspended":suspended});
    assert_eq!(
        req("4", pause(&d["device"], true)).await.unwrap().status(),
        403
    );
    assert_eq!(
        req("3", pause(&c["device"], true)).await.unwrap().status(),
        403
    );
    assert_eq!(
        req("4", pause(&c["device"], true)).await.unwrap().status(),
        200
    );
    for op in [
        sync.clone(),
        json!({"op":"rename","name":"x"}),
        json!({"op":"color","color":"#123456"}),
        json!({"op":"sync","version":0,"payload":"A".repeat(96),"registry":{}}),
    ] {
        let denied = req("3", op).await.unwrap();
        assert_eq!(denied.status(), 423);
        assert!(denied
            .json::<Value>()
            .await
            .unwrap()
            .get("devices")
            .is_none());
    }
    assert_eq!(
        req("1", pause(&c["device"], false)).await.unwrap().status(),
        200
    );
    let restored: Value = req("3", sync.clone()).await.unwrap().json().await.unwrap();
    assert_eq!(restored["deviceRolesV2"], true);
    assert_eq!(restored["devices"][2]["id"], d["device"]);
    let lower = json!({"op":"access","id":a["device"],"end":end});
    assert_eq!(req("1", lower.clone()).await.unwrap().status(), 403);
    assert_eq!(req("1", pair("5", true, None)).await.unwrap().status(), 200);
    assert_eq!(req("2", lower).await.unwrap().status(), 200);
    assert!(!req("5", join("5")).await.unwrap().status().is_success());
    let changed: Value = req("1", sync).await.unwrap().json().await.unwrap();
    assert_eq!(changed["primary"], false);
    assert_eq!(
        req("1", pair("6", false, None)).await.unwrap().status(),
        403
    );
    assert_eq!(req("2", json!({"op":"leave"})).await.unwrap().status(), 403);
    assert_eq!(
        req("2", json!({"op":"access","id":a["device"],"primary":true}))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(restored["device"], c["device"]);
    assert_eq!(restored["devices"].as_array().unwrap().len(), 4);
    for _ in 0..2 {
        assert_eq!(req("2", json!({"op":"leave"})).await.unwrap().status(), 200);
    }
    assert_eq!(req("1", json!({"op":"leave"})).await.unwrap().status(), 403);
}

#[tokio::test]
async fn local_claim_commits_once_and_keeps_temporary_approvals() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let req = |d: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(d.repeat(64))
            .json(&body)
            .send()
    };
    let a: Value = req(
        "1",
        json!({"op":"create","name":"Desk","setup":"a".repeat(64)}),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(a["directClaim"], true);
    let mut joined = vec![];
    for key in ["2", "3"] {
        let ticket = key.repeat(64);
        req(
            "1",
            json!({"op":"pair","ticket":ticket,"wrapped":"A".repeat(96)}),
        )
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
        let peer: Value = req(key, json!({"op":"join","ticket":ticket,"name":key}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        joined.push(peer["device"].clone());
    }
    let end = account_desk_protocol::now_seconds() + 900;
    req("1", json!({"op":"access","id":joined[1],"end":end}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let group = "b".repeat(64);
    let mut sync = json!({"op":"sync","version":0,"payload":"A".repeat(160),"registry":{(id.clone()):["a".repeat(64),group]}});
    req("1", sync.clone())
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    sync["version"] = json!(1);
    sync["resolve"] = json!({"group":group,"keep":id,"manager":joined[1],"direct":true,"receipt":uuid::Uuid::new_v4().to_string()});
    assert_eq!(req("3", sync.clone()).await.unwrap().status(), 403);
    assert_eq!(req("2", sync.clone()).await.unwrap().status(), 403);
    req("3", json!({"op":"claim","group":group}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    req(
        "1",
        json!({"op":"review","group":group,"id":joined[1],"approve":true}),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    sync["resolve"]["manager"] = joined[0].clone();
    let result: Value = req("2", sync.clone())
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let claim = &result["claims"][&group];
    assert_eq!(claim["steward"], joined[0]);
    assert_eq!(claim["pending"], json!([joined[1]]));
    assert_eq!(claim["approved"], json!([joined[1]]));
    let history = claim["history"].as_array().unwrap();
    assert!(!history
        .iter()
        .any(|e| e["actor"] == joined[0] && e["kind"] == "request"));
    assert_eq!(
        history.last().unwrap()["receipt"],
        sync["resolve"]["receipt"]
    );
    assert_eq!(req("2", sync.clone()).await.unwrap().status(), 409);
    sync["version"] = result["version"].clone();
    sync["resolve"]["manager"] = a["device"].clone();
    sync["resolve"]["receipt"] = json!(uuid::Uuid::new_v4().to_string());
    let reclaimed: Value = req("1", sync)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reclaimed["claims"][&group]["steward"], a["device"]);
}

#[tokio::test]
async fn cluster_layout_is_optional_and_only_replaces_the_calling_devices_snapshot() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let request = |d: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(d.repeat(64))
            .json(&body)
            .send()
    };
    let create = json!({"op":"create","name":"Desk","setup":"a".repeat(64)});
    let a: Value = request("1", create).await.unwrap().json().await.unwrap();
    let ticket = "b".repeat(64);
    let offer = json!({"op":"pair","ticket":ticket,"wrapped":"A".repeat(96)});
    request("1", offer)
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let b: Value = request("2", json!({"op":"join","name":"Peer","ticket":ticket}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(a["clusterLayouts"], true);
    let sync = |layout: Value| json!({"op":"sync","version":0,"layout":layout});
    let published = request("1", sync(json!({"publish":"A".repeat(96)})))
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(published["version"], a["version"]);
    let peer = request("2", sync(json!({"publish":"B".repeat(96)})))
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(
        peer["layouts"][a["device"].as_str().unwrap()],
        "A".repeat(96)
    );
    assert_eq!(
        peer["layouts"][b["device"].as_str().unwrap()],
        "B".repeat(96)
    );
    let legacy = request("1", json!({"op":"sync","version":0}))
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert!(legacy["layouts"].is_null());
    assert_eq!(
        request("2", sync(json!({"device":a["device"],"clear":true})))
            .await
            .unwrap()
            .status(),
        422
    );
    let cleared = request("2", sync(json!({"clear":true})))
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert!(cleared["layouts"][b["device"].as_str().unwrap()].is_null());
    assert_eq!(
        cleared["layouts"][a["device"].as_str().unwrap()],
        "A".repeat(96)
    );
}

#[tokio::test]
async fn announcement_delivery_follows_the_requesting_client_without_changing_membership() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let http = client();
    let current = "AccountDesk/2.5.0";
    let old = "AccountDesk/2.4.4";
    let request = |device: &str, ua: &str, body: Value| {
        let req = http
            .post(&url)
            .bearer_auth(device.repeat(64))
            .json(&body)
            .header("x-account-desk-delta", "1")
            .header("x-account-desk-distribution", "1");
        if ua.is_empty() {
            req
        } else {
            req.header("user-agent", ua)
        }
    };
    async fn ok(req: reqwest::RequestBuilder) -> Value {
        req.send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    let hidden = |reply: &Value| {
        assert_eq!(reply["announcements"], false);
        assert!(reply["announcement"].is_null());
        assert!(reply["announcementEpoch"].is_null());
        assert!(reply.get("entries").is_none());
        assert!(!reply.to_string().contains(&"B".repeat(96)));
        assert_eq!(reply["version"], 0);
    };
    let create = json!({"op":"create","name":"Desk","setup":"a".repeat(64)});
    ok(request("1", current, create)).await;
    let text = json!({"op":"publishAnnouncement","ciphertext":"B".repeat(96)});
    let first = ok(request("1", current, text.clone())).await;
    assert_eq!(first["announcementEpoch"], 1);
    let ticket = "b".repeat(64);
    ok(request(
        "1",
        current,
        json!({"op":"pair","ticket":ticket,"wrapped":"A".repeat(96)}),
    ))
    .await;
    let joined = ok(request(
        "2",
        old,
        json!({"op":"join","ticket":ticket,"name":"Peer"}),
    ))
    .await;
    hidden(&joined);
    let sync = json!({"op":"sync","version":0});
    let id = remote_id();
    let post = json!({"op":"bulletin","action":{"kind":"post","id":id,"images":[],
        "ciphertext":"B".repeat(96),"document":"C".repeat(96)}});
    let rich = ok(request("1", current, post)).await;
    assert_eq!(rich["latest"]["id"], id);
    for ua in [
        old,
        "",
        "AccountDesk/2.5.0-beta.1",
        "AccountDesk/2.5",
        "Other/3.0.0",
    ] {
        let pull = ok(request("2", ua, sync.clone())).await;
        hidden(&pull);
        assert_eq!(pull["device"], joined["device"]);
        let pulse =
            ok(request("2", ua, sync.clone()).header("x-account-desk-heartbeat", "1")).await;
        assert!(pulse["heartbeat"].is_object());
        hidden(&pulse);
    }
    let list = json!({"op":"bulletin","action":{"kind":"list"}});
    let image =
        json!({"op":"bulletin","action":{"kind":"image","root":id,"id":remote_id(),"part":0}});
    for op in [list.clone(), image, text] {
        assert_eq!(request("1", old, op).send().await.unwrap().status(), 400);
    }
    for ua in [current, "AccountDesk/2.10.0", "AccountDesk/3.0.0"] {
        let upgraded =
            ok(request("2", ua, sync.clone()).header("x-account-desk-heartbeat", "1")).await;
        assert_eq!(upgraded["device"], joined["device"]);
        assert_eq!(upgraded["announcements"], true);
        assert_eq!(upgraded["announcement"], rich["latest"]);
        assert_eq!(upgraded["announcementEpoch"], 2);
    }
    let history = ok(request("2", current, list)).await;
    assert_eq!(history["entries"].as_array().unwrap().len(), 2);
    hidden(&ok(request("2", old, sync)).await);
}

#[tokio::test]
async fn bulletin_revisions_images_and_text_share_one_authorized_history() {
    async fn ok(result: reqwest::Result<reqwest::Response>) -> Value {
        result
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let req = |d: &str, body: Value| {
        client()
            .post(&url)
            .header("user-agent", "AccountDesk/2.5.0")
            .header("x-account-desk-distribution", "1")
            .bearer_auth(d.repeat(64))
            .json(&body)
            .send()
    };
    let call = |d: &str, action: Value| req(d, json!({"op":"bulletin","action":action}));
    let created = ok(req(
        "1",
        json!({"op":"create","name":"Desk","setup":"a".repeat(64)}),
    )
    .await)
    .await;
    assert_eq!(created["announcementEpoch"], 0);
    let ticket = "b".repeat(64);
    ok(req(
        "1",
        json!({"op":"pair","ticket":ticket,"wrapped":"A".repeat(96)}),
    )
    .await)
    .await;
    let peer = ok(req("2", json!({"op":"join","name":"Peer","ticket":ticket})).await).await;
    let legacy = ok(req(
        "1",
        json!({"op":"publishAnnouncement","ciphertext":"A".repeat(96)}),
    )
    .await)
    .await;
    let id = remote_id();
    let image = remote_id();
    let part =
        |n: u8| json!({"kind":"upload","id":image,"part":n,"parts":2,"ciphertext":"B".repeat(96)});
    let read = json!({"kind":"image","id":image,"root":id,"part":0});
    let post = |revision: &str, old: Option<&str>| json!({"kind":"post","id":revision,"replace":old,"images":[image],"document":"C".repeat(96),"ciphertext":"D".repeat(96)});
    assert_eq!(call("2", part(0)).await.unwrap().status(), 403);
    ok(call("1", part(0)).await).await;
    assert_eq!(call("2", read.clone()).await.unwrap().status(), 404);
    assert_eq!(call("1", post(&id, None)).await.unwrap().status(), 400);
    ok(call("1", part(1)).await).await;
    assert_eq!(call("2", post(&id, None)).await.unwrap().status(), 403);
    let sent = ok(call("1", post(&id, None)).await).await;
    assert_eq!(sent["latest"]["id"], id);
    assert_eq!(ok(call("2", read.clone()).await).await["parts"], 2);
    let end = account_desk_protocol::now_seconds() + 3600;
    let guest_ticket = "e".repeat(64);
    ok(req(
        "1",
        json!({"op":"pair","external":true,"end":end,"ticket":guest_ticket,"wrapped":"W".repeat(96)}),
    )
    .await)
    .await;
    let guest = ok(req(
        "3",
        json!({"op":"join","ticket":guest_ticket,"name":"Guest"}),
    )
    .await)
    .await;
    let mut cached = read.clone();
    cached["cached"] = json!(true);
    assert_eq!(ok(call("3", cached.clone()).await).await["ciphertext"], "");
    assert_eq!(
        ok(call("3", json!({"kind":"list"})).await).await["latest"]["id"],
        id
    );
    assert_eq!(call("3", part(1)).await.unwrap().status(), 403);
    ok(req(
        "1",
        json!({"op":"suspend","id":guest["device"],"suspended":true}),
    )
    .await)
    .await;
    assert_eq!(call("3", cached.clone()).await.unwrap().status(), 423);
    assert_eq!(call("1", part(0)).await.unwrap().status(), 409);
    assert_eq!(
        call("1", post(&remote_id(), None)).await.unwrap().status(),
        400
    );
    let pin = json!({"kind":"pin","id":id,"pinned":true});
    assert_eq!(call("2", pin.clone()).await.unwrap().status(), 403);
    ok(call("1", pin).await).await;
    let edit = remote_id();
    ok(call("1", post(&edit, Some(&id))).await).await;
    assert_eq!(
        call("1", post(&remote_id(), Some(&id)))
            .await
            .unwrap()
            .status(),
        409
    );
    let list = json!({"kind":"list"});
    let page = ok(call("2", list.clone()).await).await;
    let entries = page["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["pinned"], true);
    assert_eq!(entries[0]["root"], id);
    assert_eq!(entries[1]["current"], false);
    assert_eq!(entries[2]["message"], legacy["announcement"]);
    let sync = ok(req("2", json!({"op":"sync","version":0})).await).await;
    assert_eq!(sync["announcement"], page["latest"]);
    assert_eq!(sync["version"], 0);
    assert!(sync.get("entries").is_none() && !sync.to_string().contains(&"C".repeat(96)));
    let withdraw = json!({"kind":"withdraw","id":edit});
    assert_eq!(call("2", withdraw.clone()).await.unwrap().status(), 403);
    ok(call("1", withdraw).await).await;
    assert_eq!(call("2", read).await.unwrap().status(), 404);
    assert_eq!(call("2", cached).await.unwrap().status(), 404);
    let left = ok(call("1", list.clone()).await).await;
    assert!(left["latest"].is_null());
    assert_eq!(left["entries"].as_array().unwrap().len(), 1);
    for _ in 0..16 {
        ok(req(
            "1",
            json!({"op":"publishAnnouncement","ciphertext":"A".repeat(96)}),
        )
        .await)
        .await;
    }
    let first = ok(call("2", list.clone()).await).await;
    let last = ok(call("2", json!({"kind":"list","before":first["before"]})).await).await;
    assert_eq!(last["entries"].as_array().unwrap().len(), 1);
    assert_eq!(last["entries"][0]["message"], legacy["announcement"]);
    ok(req(
        "1",
        json!({"op":"access","id":peer["device"],"end":end,"external":false}),
    )
    .await)
    .await;
    ok(req(
        "1",
        json!({"op":"suspend","id":peer["device"],"suspended":true}),
    )
    .await)
    .await;
    assert_eq!(call("2", list).await.unwrap().status(), 423);
}

#[tokio::test]
async fn only_current_k8_can_replace_the_latest_announcement_without_changing_book_revision() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let request = |d: &str, body: Value| {
        client()
            .post(&url)
            .header("user-agent", "AccountDesk/2.5.0")
            .bearer_auth(d.repeat(64))
            .json(&body)
            .send()
    };
    let post = |content: &str| json!({"op":"publishAnnouncement","ciphertext":content});
    let create = json!({"op":"create","name":"Desk","setup":"a".repeat(64)});
    let a: Value = request("1", create).await.unwrap().json().await.unwrap();
    assert_eq!(a["announcements"], true);
    assert!(a["announcement"].is_null());
    assert_eq!(request("1", post("invalid")).await.unwrap().status(), 400);
    assert_eq!(
        request("1", post(&"A".repeat(13000)))
            .await
            .unwrap()
            .status(),
        400
    );
    let first: Value = request("1", post(&"A".repeat(96)))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(first["announcement"]["publisher"], a["device"]);
    let ticket = "b".repeat(64);
    let offer = json!({"op":"pair","ticket":ticket,"wrapped":"A".repeat(96)});
    request("1", offer)
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let b: Value = request("2", json!({"op":"join","name":"Peer","ticket":ticket}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(b["announcement"], first["announcement"]);
    let publish = post(&"B".repeat(96));
    assert_eq!(request("2", publish.clone()).await.unwrap().status(), 403);
    let access = |primary| json!({"op":"access","id":b["device"],"primary":primary});
    request("1", access(true))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let second: Value = request("2", publish.clone())
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(first["announcement"]["id"], second["announcement"]["id"]);
    assert_eq!(second["announcement"]["publisher"], b["device"]);
    request("1", access(false))
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(request("2", publish).await.unwrap().status(), 403);
    for device in ["1", "2"] {
        let sync: Value = request(device, json!({"op":"sync","version":0}))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sync["announcement"], second["announcement"]);
        assert_eq!(sync["version"], 0);
        assert!(sync["payload"].is_null());
    }
}

#[tokio::test]
async fn device_pair_codes_last_ten_minutes_unless_the_contract_ends_first() {
    use account_desk_protocol::now_seconds;
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let request = |token: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(token.repeat(64))
            .json(&body)
            .send()
    };
    let create = json!({"op":"create","name":"Desk","setup":"a".repeat(64)});
    assert_eq!(request("1", create).await.unwrap().status(), 200);
    let issue = |end: Option<i64>| {
        request(
            "1",
            json!({"op":"pair","ticket":"e".repeat(64),
            "wrapped":"A".repeat(96),"end":end,"external":false}),
        )
    };
    let deadline = now_seconds() + 120;
    let short: Value = issue(Some(deadline)).await.unwrap().json().await.unwrap();
    assert_eq!(short["expires"], deadline);
    let join = json!({"op":"join","name":"Notebook","ticket":"e".repeat(64)});
    // Advance only this test database's invitation, without sleeping or changing the clock.
    for (age, status) in [(600, 403), (360, 200)] {
        let before = now_seconds();
        let issued: Value = issue(None).await.unwrap().json().await.unwrap();
        let expires = issued["expires"].as_i64().unwrap();
        assert!((before + 600..=now_seconds() + 600).contains(&expires));
        sqlx::query("UPDATE book_invitations SET expires=expires-?")
            .bind(age)
            .execute(&s.pool)
            .await
            .unwrap();
        assert_eq!(request("2", join.clone()).await.unwrap().status(), status);
    }
    assert_eq!(request("3", join).await.unwrap().status(), 403);
}

#[tokio::test]
async fn device_books_pair_once_sync_equally_and_remove_only_from_primary() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let request = |d: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(d.repeat(64))
            .json(&body)
            .send()
    };
    let create = json!({"op":"create","name":"Desk","setup":"a".repeat(64)});
    let a: Value = request("1", create.clone())
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(a["primary"], true);
    assert_eq!(request("2", create).await.unwrap().status(), 409);
    for name in ["四个汉字", "😀😀😀", "123456789012", "工作站ABC"] {
        assert_eq!(
            request("1", json!({"op":"rename","name":name}))
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            request("1", json!({"op":"rename","name":format!("{name}x")}))
                .await
                .unwrap()
                .status(),
            400
        );
    }
    let offer = json!({"op":"pair","ticket":"e".repeat(64),"wrapped":"A".repeat(96)});
    assert_eq!(request("1", offer.clone()).await.unwrap().status(), 200);
    let join = json!({"op":"join","name":"Notebook","ticket":"e".repeat(64)});
    let b: Value = request("2", join.clone())
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(a["book"], b["book"]);
    assert_eq!(b["primary"], false);
    assert_eq!(request("3", join).await.unwrap().status(), 403);
    assert_eq!(request("2", offer).await.unwrap().status(), 403);
    let update = json!({"op":"sync","version":0,"payload":"A".repeat(160),"registry":{}});
    assert_eq!(request("2", update.clone()).await.unwrap().status(), 200);
    assert_eq!(request("1", update).await.unwrap().status(), 409);
    let pull = json!({"op":"sync","version":0});
    let synced: Value = request("1", pull.clone())
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(synced["payload"], "A".repeat(160));
    assert!(synced["wrapped"].is_null());
    let id1 = uuid::Uuid::new_v4().to_string();
    let id2 = uuid::Uuid::new_v4().to_string();
    let group = "b".repeat(64);
    let mut indexed = json!({"op":"sync","version":1,"payload":"A".repeat(160),"registry":{(id1.clone()):["a".repeat(64),group],(id2.clone()):["c".repeat(64),group]}});
    assert_eq!(request("2", indexed.clone()).await.unwrap().status(), 409);
    // Simulate an existing v11 registry with duplicate rows.
    sqlx::query("UPDATE device_books SET version=2, registry=? WHERE id=?")
        .bind(indexed["registry"].to_string())
        .bind(a["book"].as_str().unwrap())
        .execute(&s.pool)
        .await
        .unwrap();
    let end = account_desk_protocol::now_seconds() + 900;
    let demote = json!({"op":"access","id":b["device"],"end":end});
    assert_eq!(request("2", demote.clone()).await.unwrap().status(), 403);
    assert_eq!(request("1", demote).await.unwrap().status(), 200);
    let claim = json!({"op":"claim","group":group});
    assert_eq!(request("2", claim).await.unwrap().status(), 200);
    let review = json!({"op":"review","group":group,"id":b["device"],"approve":true});
    assert_eq!(request("2", review.clone()).await.unwrap().status(), 403);
    let accepted: Value = request("1", review).await.unwrap().json().await.unwrap();
    assert_eq!(accepted["claims"][&group]["approved"][0], b["device"]);
    indexed["version"] = json!(2);
    indexed["registry"][&id1][0] = json!("c".repeat(64));
    assert_eq!(request("1", indexed.clone()).await.unwrap().status(), 409);
    indexed["registry"][&id1][0] = json!("d".repeat(64));
    assert_eq!(request("2", indexed.clone()).await.unwrap().status(), 403);
    assert_eq!(request("1", indexed.clone()).await.unwrap().status(), 403);
    indexed["registry"][&id1][0] = json!("a".repeat(64));
    indexed["registry"].as_object_mut().unwrap().remove(&id2);
    assert_eq!(request("1", indexed.clone()).await.unwrap().status(), 403);
    indexed["resolve"] = json!({"group":group,"keep":id1,"manager":b["device"]});
    let resolved: Value = request("1", indexed.clone())
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resolved["claims"][&group]["steward"], b["device"]);
    assert_eq!(resolved["claims"][&group]["merged"][0], id2);
    assert_eq!(request("1", indexed).await.unwrap().status(), 409);
    let ask = json!({"op":"claim","group":group});
    assert_eq!(request("2", ask).await.unwrap().status(), 200);
    let receipt = uuid::Uuid::new_v4().to_string();
    let finish = json!({"op":"sync","version":3,"payload":"A".repeat(160),"registry":{(id1.clone()):["a".repeat(64),group]},
          "resolve":{"group":group,"keep":id1,"manager":b["device"],"receipt":receipt}});
    assert_eq!(request("2", finish.clone()).await.unwrap().status(), 403);
    let approve = json!({"op":"review","group":group,"id":b["device"],"approve":true});
    assert_eq!(request("1", approve).await.unwrap().status(), 200);
    let result: Value = request("2", finish)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        result["claims"][&group]["history"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["receipt"],
        receipt
    );
    assert_eq!(result["registry"].as_object().unwrap().len(), 1);
    assert_eq!(result["primaryAccountControl"], false);
    assert_eq!(a["primaryAccountControl"], true);
    // A temporary steward can renumber its own account.
    let mut change = json!({"op":"sync","version":result["version"],"payload":"A".repeat(160),"registry":result["registry"]});
    change["registry"][&id1][0] = json!("f".repeat(64));
    let mut remove_row = change.clone();
    remove_row["registry"] = json!({});
    let edited: Value = request("2", change.clone())
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(edited["claims"][&group]["steward"], b["device"]);
    change["version"] = edited["version"].clone();
    change["registry"][&id1][0] = json!("c".repeat(64));
    remove_row["version"] = edited["version"].clone();
    // Open claims block even the primary until the decision is final.
    assert_eq!(
        request("2", json!({"op":"claim","group":group}))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(request("1", change.clone()).await.unwrap().status(), 403);
    assert_eq!(
        request("1", remove_row.clone()).await.unwrap().status(),
        403
    );
    assert_eq!(
        request("2", json!({"op":"retract","group":group}))
            .await
            .unwrap()
            .status(),
        200
    );
    let result: Value = request("1", change)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["claims"][&group]["steward"], b["device"]);
    let last = result["claims"][&group]["history"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(last["kind"], "number");
    assert_eq!(last["actor"], a["device"]);
    sqlx::query("UPDATE book_devices SET deadline=1 WHERE principal=0")
        .execute(&s.pool)
        .await
        .unwrap();
    assert_eq!(request("2", pull.clone()).await.unwrap().status(), 410);
    let remove = json!({"op":"remove","id":b["device"]});
    assert_eq!(request("2", remove.clone()).await.unwrap().status(), 410);
    assert_eq!(request("1", remove).await.unwrap().status(), 200);
    assert_eq!(request("2", pull.clone()).await.unwrap().status(), 401);
    assert_eq!(
        request("1", json!({"op":"leave"})).await.unwrap().status(),
        403
    );
    let pair = json!({"op":"pair","ticket":"9".repeat(64),"wrapped":"A".repeat(96)});
    assert_eq!(request("1", pair).await.unwrap().status(), 200);
    let join = json!({"op":"join","name":"Notebook","ticket":"9".repeat(64)});
    assert_eq!(request("3", join).await.unwrap().status(), 200);
    // Removing the old device no longer gives its accounts to the primary.
    // Explicitly assign the idle account before testing a retained-manager link.
    let result: Value = request(
        "1",
        json!({"op":"sync","version":result["version"],"registry":result["registry"],
            "payload":"A".repeat(160),"resolve":{"group":group,"keep":id1,"manager":a["device"]}}),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(result["claims"][&group]["steward"], a["device"]);
    // K7 can withdraw a different manager's account, exercised after linking below.
    // Link this device to the current record without transferring stewardship.
    let cipher = "D".repeat(96);
    let metrics = json!({"op":"sync","version":result["version"],"performance":cipher});
    let updated: Value = request("3", metrics)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated["version"], result["version"]);
    assert_eq!(updated["devices"][1]["performance"], cipher);
    assert!(updated["devices"][0]["performance"].is_null());
    let receipt = uuid::Uuid::new_v4().to_string();
    let mut link = json!({"op":"sync","version":result["version"],"registry":result["registry"],"payload":"A".repeat(160),
        "resolve":{"group":group,"keep":id1,"manager":a["device"],"receipt":receipt}});
    assert_eq!(request("3", link.clone()).await.unwrap().status(), 403);
    assert_eq!(
        request("3", json!({"op":"claim","group":group}))
            .await
            .unwrap()
            .status(),
        200
    );
    link["resolve"]["manager"] = b["device"].clone();
    assert_eq!(request("3", link.clone()).await.unwrap().status(), 403);
    link["resolve"]["manager"] = a["device"].clone();
    let result: Value = request("3", link)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["claims"][&group]["steward"], a["device"]);
    assert_eq!(result["claims"][&group]["pending"], json!([]));
    assert_eq!(
        result["claims"][&group]["history"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["kind"],
        "link"
    );
    remove_row["version"] = result["version"].clone();
    let removed: Value = request("3", remove_row)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(removed["registry"], json!({}));
    let left: Value = request("3", json!({"op":"leave"}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(left, json!({"left":true}));
    assert_eq!(request("3", pull.clone()).await.unwrap().status(), 401);
    let fresh: Value = request("1", pull).await.unwrap().json().await.unwrap();
    assert_eq!(fresh["devices"].as_array().unwrap().len(), 1);
    assert_eq!(fresh["version"], removed["version"]);
    assert_eq!(fresh["registry"], json!({}));
}

#[tokio::test]
async fn primary_renames_only_current_subordinates_in_its_book() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let request = |token: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(token.repeat(64))
            .header("x-account-desk-distribution", "1")
            .json(&body)
            .send()
    };
    let ok = |res: Result<reqwest::Response, reqwest::Error>| async move {
        res.unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let main = ok(request(
        "1",
        json!({"op":"create","name":"Main","setup":"a".repeat(64)}),
    )
    .await)
    .await;
    assert_eq!(main["canRenameDevices"], true);
    let change = |id: &Value, before: &str, name: &str| json!({"op":"renameDevice","id":id,"expected":before,"name":name});
    let end = account_desk_protocol::now_seconds() + 3600;
    let mut ids = vec![main["device"].clone()];
    for (token, label, primary, deadline, external) in [
        ("2", "Peer", true, None, false),
        ("3", "Office", false, None, false),
        ("4", "Guest", false, Some(end), false),
        ("5", "Outside", false, Some(end), true),
    ] {
        let ticket = token.repeat(64);
        ok(request("1",json!({"op":"pair","ticket":ticket,"wrapped":"A".repeat(96),"primary":primary,"end":deadline,"external":external})).await).await;
        let member =
            ok(request(token, json!({"op":"join","ticket":ticket,"name":label})).await).await;
        assert_eq!(member["canRenameDevices"], primary);
        ids.push(member["device"].clone());
    }
    for (actor, target) in [("1", 0), ("1", 1), ("3", 3), ("4", 2), ("5", 2)] {
        assert_eq!(
            request(actor, change(&ids[target], "Office", "Other"))
                .await
                .unwrap()
                .status(),
            403
        );
    }
    for (name, status) in [
        ("Main", 409),
        ("五个汉字名", 400),
        (" ", 400),
        ("x\ny", 400),
    ] {
        assert_eq!(
            request("1", change(&ids[2], "Office", name))
                .await
                .unwrap()
                .status(),
            status
        );
    }
    for (i, token, old, new) in [
        (2, "3", "Office", "办公本"),
        (3, "4", "Guest", "临时"),
        (4, "5", "Outside", "外部"),
    ] {
        let updated = ok(request("1", change(&ids[i], old, &format!(" {new} "))).await).await;
        assert_eq!(updated["version"], main["version"]);
        assert_eq!(updated["devices"][0]["name"], "Main");
        let read = ok(request(token, json!({"op":"sync","version":0})).await).await;
        let row = read["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == ids[i])
            .unwrap();
        assert_eq!(row["name"], new);
        assert_eq!(row["badge"], i + 1);
        assert_eq!(row["primary"], false);
        assert_eq!(row["external"], i == 4);
        assert_eq!(row["end"], if i == 2 { Value::Null } else { json!(end) });
    }
    assert_eq!(
        request("2", change(&ids[2], "Office", "Stale"))
            .await
            .unwrap()
            .status(),
        409
    );
    ok(request("3", json!({"op":"rename","name":"Self"})).await).await;
    ok(request(
        "1",
        json!({"op":"access","id":ids[2],"primary":true,"end":null}),
    )
    .await)
    .await;
    assert_eq!(
        request("1", change(&ids[2], "Self", "Other"))
            .await
            .unwrap()
            .status(),
        403
    );
    sqlx::query("UPDATE book_devices SET deadline=1 WHERE id=?")
        .bind(ids[3].as_str().unwrap())
        .execute(&s.pool)
        .await
        .unwrap();
    assert_eq!(
        request("1", change(&ids[3], "临时", "Expired"))
            .await
            .unwrap()
            .status(),
        403
    );
    sqlx::query("INSERT INTO device_books(id,enrollment,changed) VALUES('other','other',1)")
        .execute(&s.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO book_devices(id,book,label,auth,principal,seen,badge) VALUES('foreign','other','Outside','foreign',0,1,1)").execute(&s.pool).await.unwrap();
    assert_eq!(
        request("1", change(&json!("foreign"), "Outside", "Other"))
            .await
            .unwrap()
            .status(),
        403
    );
}

#[tokio::test]
async fn device_color_is_validated_shared_between_devices_and_clearable() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let request = |d: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(d.repeat(64))
            .json(&body)
            .send()
    };
    let a: Value = request(
        "1",
        json!({"op":"create","name":"Desk","setup":"a".repeat(64)}),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(a["deviceColor"], true);
    assert!(a["devices"][0]["color"].is_null());
    let ticket = "b".repeat(64);
    assert_eq!(
        request(
            "1",
            json!({"op":"pair","ticket":ticket,"wrapped":"A".repeat(96)})
        )
        .await
        .unwrap()
        .status(),
        200
    );
    let b: Value = request("2", json!({"op":"join","name":"Notebook","ticket":ticket}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(b["deviceColor"], true);
    assert_eq!(
        request("1", json!({"op":"color","color":"red"}))
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        request("1", json!({"op":"color","color":"#12345"}))
            .await
            .unwrap()
            .status(),
        400
    );
    let updated: Value = request("1", json!({"op":"color","color":"#A1b2C3"}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated["deviceColor"], true);
    let device_a = updated["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == a["device"])
        .unwrap();
    assert_eq!(device_a["color"], "#a1b2c3");
    let device_b = updated["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == b["device"])
        .unwrap();
    assert!(device_b["color"].is_null());
    let pulled: Value = request("2", json!({"op":"sync","version":0}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let seen_a = pulled["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == a["device"])
        .unwrap();
    assert_eq!(seen_a["color"], "#a1b2c3");
    let updated_b: Value = request("2", json!({"op":"color","color":"#ff00aa"}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let seen_b = updated_b["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == b["device"])
        .unwrap();
    assert_eq!(seen_b["color"], "#ff00aa");
    let cleared: Value = request("1", json!({"op":"color","color":null}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let cleared_a = cleared["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == a["device"])
        .unwrap();
    assert!(cleared_a["color"].is_null());
    let cleared_b = cleared["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == b["device"])
        .unwrap();
    assert_eq!(cleared_b["color"], "#ff00aa");
}

#[tokio::test]
async fn device_claims_can_be_cleared_and_resolving_clears_other_applicants() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let request = |d: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(d.repeat(64))
            .json(&body)
            .send()
    };
    let a: Value = request(
        "1",
        json!({"op":"create","name":"Desk","setup":"a".repeat(64)}),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    let mut joined = vec![];
    for (token, name, ticket) in [
        ("2", "Notebook", "b".repeat(64)),
        ("3", "Tablet", "c".repeat(64)),
    ] {
        assert_eq!(
            request(
                "1",
                json!({"op":"pair","ticket":ticket,"wrapped":"A".repeat(96)})
            )
            .await
            .unwrap()
            .status(),
            200
        );
        let joined_device: Value = request(token, json!({"op":"join","name":name,"ticket":ticket}))
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        joined.push(joined_device);
    }
    let group = "d".repeat(64);
    let id = uuid::Uuid::new_v4().to_string();
    let registry = json!({(id.clone()):["a".repeat(64),group.clone()]});
    let seed = json!({"op":"sync","version":0,"payload":"A".repeat(160),"registry":registry});
    assert_eq!(request("1", seed).await.unwrap().status(), 200);
    assert_eq!(
        request("2", json!({"op":"claim","group":group}))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        request("3", json!({"op":"claim","group":group}))
            .await
            .unwrap()
            .status(),
        200
    );
    let cleared: Value = request("1", json!({"op":"clearClaims","group":group}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cleared["clearClaims"], true);
    assert_eq!(cleared["claims"][&group]["pending"], json!([]));
    assert_eq!(cleared["claims"][&group]["approved"], json!([]));
    assert_eq!(
        request("2", json!({"op":"claim","group":group}))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        request("3", json!({"op":"claim","group":group}))
            .await
            .unwrap()
            .status(),
        200
    );
    let cleared_all: Value = request("1", json!({"op":"clearClaims"}))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cleared_all["claims"][&group]["pending"], json!([]));
    assert_eq!(
        request("2", json!({"op":"claim","group":group}))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        request("3", json!({"op":"claim","group":group}))
            .await
            .unwrap()
            .status(),
        200
    );
    let receipt = uuid::Uuid::new_v4().to_string();
    let manager = joined[0]["device"].clone();
    let resolved: Value = request(
        "2",
        json!({"op":"sync","version":1,"payload":"A".repeat(160),"registry":registry,
            "resolve":{"group":group,"keep":id,"manager":manager,"receipt":receipt}}),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(resolved["claims"][&group]["pending"], json!([]));
    assert_eq!(resolved["claims"][&group]["approved"], json!([]));
    assert_eq!(resolved["claims"][&group]["steward"], joined[0]["device"]);
    assert_ne!(resolved["device"], a["device"]);
}

#[tokio::test]
async fn departing_device_releases_only_its_current_accounts_once() {
    for removal in ["leave", "remove", "expire", "downgrade"] {
        let s = spawn().await;
        let url = format!("http://{}/v1/device-books", s.addr);
        let request = |key: &str, body: Value| {
            let response = client()
                .post(&url)
                .bearer_auth(key.repeat(64))
                .json(&body)
                .send();
            async move {
                response
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json::<Value>()
                    .await
                    .unwrap()
            }
        };
        let team = request(
            "1",
            json!({"op":"create","name":"Desk","setup":"a".repeat(64)}),
        )
        .await;
        let ticket = "b".repeat(64);
        request(
            "1",
            json!({"op":"pair","ticket":ticket,"wrapped":"A".repeat(96),
            "primary": removal == "leave"}),
        )
        .await;
        let peer = request("2", json!({"op":"join","name":"Peer","ticket":ticket})).await;
        let groups = ["a".repeat(64), "b".repeat(64), "c".repeat(64)];
        let ids = groups.each_ref().map(|_| uuid::Uuid::new_v4().to_string());
        let mut registry = json!({});
        for (i, group) in groups.iter().enumerate() {
            registry[&ids[i]] = json!([(i + 1).to_string().repeat(64), group]);
        }
        let initial = if removal == "leave" {
            request(
                "1",
                json!({"op":"sync","version":0,"payload":"A".repeat(160),"registry":{}}),
            )
            .await;
            1
        } else {
            0
        };
        let mut sync =
            json!({"op":"sync","version":initial,"payload":"A".repeat(160),"registry":registry});
        request("2", sync.clone()).await;
        // The peer introduced all three but already handed off the last one.
        sync["version"] = json!(initial + 1);
        sync["resolve"] = json!({"group":groups[2],"keep":ids[2],"manager":team["device"]});
        let before = request("1", sync).await;
        for group in &groups[..2] {
            assert_eq!(before["claims"][group]["steward"], peer["device"]);
        }
        let pull = json!({"op":"sync","version":initial + 2});
        let after = match removal {
            "leave" => {
                for _ in 0..2 {
                    assert_eq!(
                        request("2", json!({"op":"leave"})).await,
                        json!({"left":true})
                    );
                }
                // Leave must persist the change before another device syncs.
                let raw: String = sqlx::query_scalar("SELECT claims FROM device_books WHERE id=?")
                    .bind(team["book"].as_str().unwrap())
                    .fetch_one(&s.pool)
                    .await
                    .unwrap();
                let stored: Value = serde_json::from_str(&raw).unwrap();
                assert_eq!(stored[&groups[0]]["steward"], "idle");
                request("1", pull.clone()).await
            }
            "remove" => request("1", json!({"op":"remove","id":peer["device"]})).await,
            "expire" => {
                let end = account_desk_protocol::now_seconds() + 900;
                request("1", json!({"op":"access","id":peer["device"],"end":end})).await;
                let frozen = request(
                    "1",
                    json!({"op":"suspend","id":peer["device"],"suspended":true}),
                )
                .await;
                assert_eq!(frozen["claims"], before["claims"]);
                sqlx::query("UPDATE book_devices SET deadline=1 WHERE id=?")
                    .bind(peer["device"].as_str().unwrap())
                    .execute(&s.pool)
                    .await
                    .unwrap();
                request("1", pull.clone()).await
            }
            "downgrade" => {
                let end = account_desk_protocol::now_seconds() + 900;
                request(
                    "1",
                    json!({"op":"access","id":peer["device"],"end":end,"external":true}),
                )
                .await
            }
            _ => unreachable!(),
        };
        assert_eq!(after["version"], before["version"]);
        assert_eq!(after["registry"], registry);
        assert_eq!(after["claims"][&groups[2]], before["claims"][&groups[2]]);
        let expected = if removal == "downgrade" {
            &team["device"]
        } else {
            &json!("idle")
        };
        for group in &groups[..2] {
            let claim = &after["claims"][group];
            assert_eq!(&claim["steward"], expected);
            let history = claim["history"].as_array().unwrap();
            assert_eq!(history.len(), 2);
            assert_eq!(history[0]["kind"], "publish");
            assert_eq!(history[1]["kind"], "return");
            assert_eq!(history[1]["actor"], peer["device"]);
            assert_eq!(&history[1]["target"], expected);
        }
        assert_eq!(request("1", pull).await["claims"], after["claims"]);
    }
}

#[tokio::test]
async fn device_accounts_can_be_transferred_to_and_from_idle_manager() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let request = |d: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(d.repeat(64))
            .json(&body)
            .send()
    };
    let created: Value = request(
        "1",
        json!({"op":"create","name":"Desk","setup":"a".repeat(64)}),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(created["idleManager"], true);
    assert_eq!(
        request(
            "1",
            json!({"op":"pair","ticket":"b".repeat(64),"wrapped":"A".repeat(96)})
        )
        .await
        .unwrap()
        .status(),
        200
    );
    let joined: Value = request(
        "2",
        json!({"op":"join","name":"Notebook","ticket":"b".repeat(64)}),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    let group = "e".repeat(64);
    let id = uuid::Uuid::new_v4().to_string();
    let registry = json!({(id.clone()):["a".repeat(64),group.clone()]});
    let seed =
        json!({"op":"sync","version":0,"payload":"A".repeat(160),"registry":registry.clone()});
    assert_eq!(request("1", seed).await.unwrap().status(), 200);
    let resolve = |version: i64, manager: &str| {
        json!({"op":"sync","version":version,"payload":"A".repeat(160),"registry":registry.clone(),
            "resolve":{"group":group,"keep":id,"manager":manager}})
    };
    // Simulate an older encrypted book before steward tracking.
    sqlx::query("UPDATE device_books SET claims='{}' WHERE id=?")
        .bind(created["book"].as_str().unwrap())
        .execute(&s.pool)
        .await
        .unwrap();
    let backfill = |version: i64, manager: &Value| json!({"op":"sync","version":version,"legacyManagers":{(id.clone()):manager}});
    let owner = &created["device"];
    let peer = &joined["device"];
    let temporary = json!({"op":"access","id":peer,"end":account_desk_protocol::now_seconds()+900});
    assert_eq!(request("1", temporary).await.unwrap().status(), 200);
    assert_eq!(request("2", backfill(1, peer)).await.unwrap().status(), 403);
    assert_eq!(
        request("1", backfill(0, owner)).await.unwrap().status(),
        409
    );
    assert_eq!(
        request("1", json!({"op":"access","id":peer}))
            .await
            .unwrap()
            .status(),
        200
    );
    for (actor, proposed) in [("2", owner), ("1", peer)] {
        let healed: Value = request(actor, backfill(1, proposed))
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(healed["legacyManagers"], true);
        assert_eq!(&healed["claims"][&group]["steward"], owner);
        assert_eq!(healed["version"], 1);
    }
    // An auxiliary can release another device's account and assign idle accounts.
    let idle: Value = request("2", resolve(1, "idle"))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(idle["claims"][&group]["steward"], "idle");
    assert_eq!(idle["version"], 2);
    // Device cleanup must keep the idle sentinel instead of falling back to the primary.
    let pulled: Value = request("2", backfill(2, peer))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pulled["claims"][&group]["steward"], "idle");
    let second = joined["device"].as_str().unwrap();
    let reassigned: Value = request("2", resolve(2, second))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reassigned["claims"][&group]["steward"], second);
    // The account's current manager can release its own account back to idle.
    let released: Value = request("2", resolve(3, "idle"))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(released["claims"][&group]["steward"], "idle");
    assert_eq!(released["version"], 4);
    let end = account_desk_protocol::now_seconds() + 900;
    let set_role = |end: Option<i64>| json!({"op":"access","id":second,"end":end});
    assert_eq!(
        request("1", set_role(Some(end))).await.unwrap().status(),
        200
    );
    let edit = |version: i64, registry: Value| json!({"op":"sync","version":version,"payload":"A".repeat(160),"registry":registry});
    let renamed = json!({(id.clone()):["b".repeat(64),"d".repeat(64)]});
    // K6 cannot take idle accounts, modify their identifiers or withdraw them.
    for action in [
        resolve(4, second),
        edit(4, renamed.clone()),
        edit(4, json!({})),
    ] {
        assert_eq!(request("2", action).await.unwrap().status(), 403);
    }
    assert_eq!(
        request("1", resolve(4, second)).await.unwrap().status(),
        200
    );
    assert_eq!(
        request("2", resolve(5, created["device"].as_str().unwrap()))
            .await
            .unwrap()
            .status(),
        200
    );
    for action in [
        resolve(6, second),
        edit(6, renamed.clone()),
        edit(6, json!({})),
    ] {
        assert_eq!(request("2", action).await.unwrap().status(), 403);
    }
    assert_eq!(
        request("1", resolve(6, second)).await.unwrap().status(),
        200
    );
    let changed: Value = request("2", edit(7, renamed))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(changed["claims"]["d".repeat(64)]["steward"], second);
    assert_eq!(
        request("2", edit(8, json!({}))).await.unwrap().status(),
        200
    );
    // K7 can change another device's email and number without taking over.
    assert_eq!(
        request("1", edit(9, registry.clone()))
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(request("1", set_role(None)).await.unwrap().status(), 200);
    let updated: Value = request(
        "2",
        edit(10, json!({(id.clone()):["f".repeat(64),"c".repeat(64)]})),
    )
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(
        updated["claims"]["c".repeat(64)]["steward"],
        created["device"]
    );
}

#[tokio::test]
async fn health_is_static_and_ready_checks_the_database() {
    let server = spawn().await;
    for path in ["/healthz", "/readyz"] {
        let response = client()
            .get(format!("http://{}{path}", server.addr))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["protocolVersion"], PROTOCOL_VERSION);
        if path == "/readyz" {
            assert_eq!(body["databaseVersion"], 24);
        } else {
            assert!(body.get("databaseVersion").is_none());
        }
    }
}

#[tokio::test]
async fn sse_live_events_are_scoped_to_the_token_team() {
    let server = spawn().await;
    let other_team = db::create_team(&server.pool, "Other").await.unwrap();
    let other_token = auth::generate_token();
    let other_hash = auth::hash_token(&[0xab; 32], &other_token);
    db::create_user(
        &server.pool,
        &other_team.id,
        "Bob",
        &other_hash,
        &other_token[..12],
    )
    .await
    .unwrap();
    let mut response = client()
        .get(format!("http://{}/v1/stream", server.addr))
        .bearer_auth(&other_token)
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let new_id = remote_id();
    let addr = server.addr;
    let token = server.token.clone();
    let id = new_id.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = client()
            .post(format!("http://{addr}/v1/accounts"))
            .bearer_auth(token)
            .json(&json!({
                "remoteId": id,
                "label": "z***@example.com",
                "plan": "plus"
            }))
            .send()
            .await;
    });
    let mut body = String::new();
    let _ = tokio::time::timeout(Duration::from_millis(1200), async {
        while let Some(chunk) = response.chunk().await.unwrap() {
            body.push_str(&String::from_utf8_lossy(&chunk));
            if body.contains(&new_id) {
                return;
            }
        }
    })
    .await;
    assert!(
        !body.contains(&new_id),
        "team B received team A's SSE event: {body}"
    );
}

#[tokio::test]
async fn team_tag_sync_edit_log_and_admin_parity() {
    let server = spawn().await;
    let id = remote_id();
    create_account(&server, &id).await;

    // Create an admin and a regular member in the same team.
    let admin_token = auth::generate_token();
    let admin_id = db::create_user_with_role(
        &server.pool,
        &server.team_id,
        "Alili",
        &auth::hash_token(&[0xab; 32], &admin_token),
        &admin_token[..12],
        "admin",
    )
    .await
    .unwrap();
    let member_token = auth::generate_token();
    let member_id = db::create_user_with_role(
        &server.pool,
        &server.team_id,
        "Mio",
        &auth::hash_token(&[0xab; 32], &member_token),
        &member_token[..12],
        "member",
    )
    .await
    .unwrap();

    let http = client();
    let ws = |tok: &str| {
        let http = http.clone();
        let addr = server.addr;
        let tok = tok.to_owned();
        async move {
            let body: Value = http
                .get(format!("http://{addr}/v1/team"))
                .bearer_auth(tok)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            body["workspace"].clone()
        }
    };

    // 1. Tag validation: >5 chars rejected with 400.
    let v0 = ws(&admin_token).await["directory"][&id]["version"]
        .as_i64()
        .unwrap();
    let too_long = http
        .post(format!("http://{}/v1/workspace", server.addr))
        .bearer_auth(&admin_token)
        .json(&json!({"kind":"tag","accountId":id,"value":"超过五个字的","version":v0}))
        .send()
        .await
        .unwrap();
    assert_eq!(too_long.status(), reqwest::StatusCode::BAD_REQUEST);

    // 2. Admin sets 5-char CJK tag -> synced to owner AND regular member.
    let set_tag = http
        .post(format!("http://{}/v1/workspace", server.addr))
        .bearer_auth(&admin_token)
        .json(&json!({"kind":"tag","accountId":id,"value":"主力高配号","version":v0}))
        .send()
        .await
        .unwrap();
    assert_eq!(set_tag.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(
        ws(&server.token).await["directory"][&id]["tag"],
        json!("主力高配号")
    );
    assert_eq!(
        ws(&member_token).await["directory"][&id]["tag"],
        json!("主力高配号")
    );

    // 3. Clearing tag syncs null to everyone.
    let v1 = ws(&member_token).await["directory"][&id]["version"]
        .as_i64()
        .unwrap();
    let clear_tag = http
        .post(format!("http://{}/v1/workspace", server.addr))
        .bearer_auth(&member_token)
        .json(&json!({"kind":"tag","accountId":id,"value":"","version":v1}))
        .send()
        .await
        .unwrap();
    assert_eq!(clear_tag.status(), reqwest::StatusCode::NO_CONTENT);
    assert!(ws(&server.token).await["directory"][&id]["tag"].is_null());
    assert!(ws(&admin_token).await["directory"][&id]["tag"].is_null());

    // 4. Admin has full owner-level account edit parity: direct claim (assign), maintenance, status, plan, access, delete.
    let v2 = ws(&admin_token).await["directory"][&id]["version"]
        .as_i64()
        .unwrap();
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(&json!({"kind":"assign","accountId":id,"target":admin_id,"version":v2}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    let v3 = ws(&admin_token).await["directory"][&id]["version"]
        .as_i64()
        .unwrap();
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(&json!({"kind":"status","accountId":id,"value":"reauth","version":v3}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    let v4 = ws(&admin_token).await["directory"][&id]["version"]
        .as_i64()
        .unwrap();
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(&json!({"kind":"maintenance","accountId":id,"value":"on","version":v4}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    assert_eq!(
        http.patch(format!("http://{}/v1/accounts/{id}", server.addr))
            .bearer_auth(&admin_token)
            .json(&json!({"plan":"pro"}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::OK
    );
    let v5 = ws(&admin_token).await["directory"][&id]["version"]
        .as_i64()
        .unwrap();
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(
                &json!({"kind":"access","accountId":id,"target":member_id,"value":"3","version":v5})
            )
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );

    // 5. Team edit log is visible to regular members for accounts they can access.
    let member_audit = ws(&member_token).await["audit"].as_array().unwrap().clone();
    let actions: Vec<&str> = member_audit
        .iter()
        .filter_map(|row| row["action"].as_str())
        .collect();
    for expected in [
        "account.created",
        "tag.set.主力高配号",
        "tag.clear",
        "maintenance.on",
        "status.reauth",
        "plan.pro",
    ] {
        assert!(
            actions.contains(&expected),
            "member team log missing {expected}: {actions:?}"
        );
    }

    // 6. Admin can delete owner's account directly, and deletion is recorded in log.
    assert_eq!(
        http.delete(format!("http://{}/v1/accounts/{id}", server.addr))
            .bearer_auth(&admin_token)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    let after_del = ws(&member_token).await["audit"].as_array().unwrap().clone();
    assert!(after_del
        .iter()
        .any(|row| row["action"] == "account.deleted" && row["target"] == id));
}

#[tokio::test]
async fn redacts_member_presence_and_omits_stale_activity() {
    let server = spawn().await;
    let id = remote_id();
    create_account(&server, &id).await;

    let member_token = auth::generate_token();
    db::create_user_with_role(
        &server.pool,
        &server.team_id,
        "Mio",
        &auth::hash_token(&[0xab; 32], &member_token),
        &member_token[..12],
        "member",
    )
    .await
    .unwrap();

    let http = client();
    // Owner reports active desktop login.
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&server.token)
            .json(&json!({"kind":"login","accountId":id}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );

    // Trigger member snapshot: non-admin must NOT receive any member `seen` timestamps,
    // and live activity must not expose `seen`.
    let member_body: Value = http
        .get(format!("http://{}/v1/team", server.addr))
        .bearer_auth(&member_token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let member_ws = &member_body["workspace"];
    for m in member_ws["members"].as_array().unwrap() {
        assert!(
            m["seen"].is_null(),
            "non-admin member should not receive seen timestamp: {m}"
        );
    }
    let acts = member_ws["activity"].as_array().unwrap();
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["accountId"], id);
    assert!(acts[0]["seen"].is_null());

    // Owner/admin receives only day-bucketed seen timestamps (never minute/second precision).
    let owner_body: Value = http
        .get(format!("http://{}/v1/team", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    for m in owner_body["workspace"]["members"].as_array().unwrap() {
        if let Some(s) = m["seen"].as_i64() {
            assert_eq!(s % 86_400, 0, "admin seen must be day-bucketed, got {s}");
        }
    }

    // Backdate device_activity beyond 180s -> server omits stale activity completely.
    sqlx::query("UPDATE device_activity SET verified_at = verified_at - 600")
        .execute(&server.pool)
        .await
        .unwrap();
    let after_stale: Value = http
        .get(format!("http://{}/v1/team", server.addr))
        .bearer_auth(&member_token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_stale["workspace"]["activity"], json!([]));
}

#[tokio::test]
async fn admin_status_overrides_prior_verified_quota_and_audit_redacts_access() {
    let server = spawn().await;
    let id = remote_id();
    create_account(&server, &id).await;

    let admin_token = auth::generate_token();
    db::create_user_with_role(
        &server.pool,
        &server.team_id,
        "Alili",
        &auth::hash_token(&[0xab; 32], &admin_token),
        &admin_token[..12],
        "admin",
    )
    .await
    .unwrap();
    let member_token = auth::generate_token();
    let member_id = db::create_user_with_role(
        &server.pool,
        &server.team_id,
        "Mio",
        &auth::hash_token(&[0xab; 32], &member_token),
        &member_token[..12],
        "member",
    )
    .await
    .unwrap();

    let http = client();
    let now = account_desk_protocol::now_seconds();

    // Seed a verified connected observation with quota BEFORE admin overrides status.
    assert_eq!(
        http.post(format!("http://{}/v1/observations", server.addr))
            .bearer_auth(&server.token)
            .json(&json!({
                "observations": [{
                    "accountId": id,
                    "observedAt": now - 30,
                    "plan": "plus",
                    "availability": "available",
                    "state": "connected",
                    "onlineVerifiedAt": now - 30,
                    "quota": {
                        "windows": [{"usedPercent": 20.0, "durationMinutes": 300, "resetsAt": now + 3600}],
                        "resetCards": null,
                        "nextCardExpiry": null,
                        "cardExpiries": [],
                        "status": "available"
                    }
                }]
            }))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::OK
    );

    // RBAC checked before CAS: member calling status without version -> 403, admin without version -> 400.
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&member_token)
            .json(&json!({"kind":"status","accountId":id,"value":"reauth"}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(&json!({"kind":"status","accountId":id,"value":"reauth"}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::BAD_REQUEST
    );

    let ws_ver = |tok: &str| {
        let http = http.clone();
        let addr = server.addr;
        let tok = tok.to_owned();
        let id = id.clone();
        async move {
            let b: Value = http
                .get(format!("http://{addr}/v1/team"))
                .bearer_auth(tok)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            b["workspace"]["directory"][&id]["version"]
                .as_i64()
                .unwrap()
        }
    };
    let get_latest = || {
        let http = http.clone();
        let addr = server.addr;
        let tok = admin_token.clone();
        let id = id.clone();
        async move {
            let rows: Vec<Value> = http
                .get(format!("http://{addr}/v1/accounts"))
                .bearer_auth(tok)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            rows.into_iter().find(|r| r["remoteId"] == id).unwrap()["latest"].clone()
        }
    };

    // Admin sets status -> reauth: must NOT be shadowed by prior connected quota!
    let v = ws_ver(&admin_token).await;
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(&json!({"kind":"status","accountId":id,"value":"reauth","version":v}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    let latest = get_latest().await;
    assert_eq!(latest["state"], "reauth");
    assert_eq!(latest["quota"]["windows"][0]["usedPercent"], 20.0);

    // Event payload uses standard { accountId, observation: { ... } } schema.
    let ev: Vec<Value> = http
        .get(format!("http://{}/v1/events?since=0", server.addr))
        .bearer_auth(&admin_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let obs_event = ev
        .iter()
        .rev()
        .find(|e| e["kind"] == "observation.updated")
        .unwrap();
    assert_eq!(obs_event["payload"]["observation"]["state"], "reauth");
    assert_eq!(
        obs_event["payload"]["observation"]["quota"]["windows"][0]["usedPercent"],
        20.0
    );

    // Admin sets status -> unavailable, then back to available.
    let v = ws_ver(&admin_token).await;
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(&json!({"kind":"status","accountId":id,"value":"unavailable","version":v}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    assert_eq!(get_latest().await["availability"], "unavailable");

    let v = ws_ver(&admin_token).await;
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(&json!({"kind":"status","accountId":id,"value":"available","version":v}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    let restored = get_latest().await;
    assert_eq!(restored["availability"], "available");
    assert_eq!(restored["state"], "connected");

    // Admin PATCH returns canDelete == true.
    let patched: Value = http
        .patch(format!("http://{}/v1/accounts/{id}", server.addr))
        .bearer_auth(&admin_token)
        .json(&json!({"plan":"team"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patched["canDelete"], true);

    // Non-admin audit excludes access.* grants, and deleted account info is preserved in auditTargets.
    let v = ws_ver(&admin_token).await;
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(
                &json!({"kind":"access","accountId":id,"target":member_id,"value":"3","version":v})
            )
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    assert_eq!(
        http.delete(format!("http://{}/v1/accounts/{id}", server.addr))
            .bearer_auth(&admin_token)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    let member_team: Value = http
        .get(format!("http://{}/v1/team", server.addr))
        .bearer_auth(&member_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let member_actions: Vec<&str> = member_team["workspace"]["audit"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["action"].as_str())
        .collect();
    assert!(
        !member_actions.iter().any(|a| a.starts_with("access.")),
        "non-admin audit leaked access grant: {member_actions:?}"
    );
    assert!(member_team["workspace"]["auditTargets"][&id]["number"]
        .as_i64()
        .is_some());
}

#[tokio::test]
async fn stale_usage_retention_with_empty_account_and_skewed_status_override() {
    let server = spawn().await;
    let acc1 = remote_id();
    let acc2 = remote_id();
    create_account(&server, &acc1).await;
    create_account(&server, &acc2).await;

    let admin_token = auth::generate_token();
    db::create_user_with_role(
        &server.pool,
        &server.team_id,
        "Admin",
        &auth::hash_token(&[0xab; 32], &admin_token),
        &admin_token[..12],
        "admin",
    )
    .await
    .unwrap();
    let member_token = auth::generate_token();
    db::create_user_with_role(
        &server.pool,
        &server.team_id,
        "Member",
        &auth::hash_token(&[0xab; 32], &member_token),
        &member_token[..12],
        "member",
    )
    .await
    .unwrap();

    let http = client();
    let now = account_desk_protocol::now_seconds();

    // 1) Stale PUT /v1/me/usage (>300s) must be omitted from GET /v1/team.
    http.put(format!("http://{}/v1/me/usage", server.addr))
        .bearer_auth(&member_token)
        .json(&json!({"accountId": acc1}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    sqlx::query("UPDATE member_usage SET marked_at = marked_at - 360")
        .execute(&server.pool)
        .await
        .unwrap();
    let team_info: Value = http
        .get(format!("http://{}/v1/team", server.addr))
        .bearer_auth(&server.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        team_info["usage"].as_array().unwrap().is_empty(),
        "stale PUT /v1/me/usage (>300s) leaked in /v1/team: {team_info}"
    );

    // 2) Retention must still prune expired observations on acc1 even though acc2 has 0 observations.
    let old1 = now - 40 * 86_400;
    let old2 = now - 35 * 86_400;
    for ts in [old1, old2] {
        sqlx::query(
            "INSERT INTO observations (account_id, team_id, user_id, observed_at, plan, availability, state, received_at)
             SELECT ?1, ?2, id, ?3, 'plus', 'available', 'connected', ?3 FROM users WHERE team_id=?2 LIMIT 1",
        )
        .bind(&acc1)
        .bind(&server.team_id)
        .bind(ts)
        .execute(&server.pool)
        .await
        .unwrap();
    }
    db::retention(&server.pool, 30).await.unwrap();
    let remaining: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM observations WHERE account_id=?1")
            .bind(&acc1)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(
        remaining, 1,
        "retention should prune older row even when acc2 has 0 observations"
    );

    // 3) Admin status override beats a clock-skewed future client observation (+120s).
    http.post(format!("http://{}/v1/observations", server.addr))
        .bearer_auth(&server.token)
        .json(&json!({
            "observations": [{
                "accountId": acc1,
                "observedAt": now + 120,
                "plan": "plus",
                "availability": "available",
                "state": "connected",
                "onlineVerifiedAt": now + 120,
                "quota": {
                    "windows": [{"usedPercent": 10.0, "durationMinutes": 300, "resetsAt": now + 3600}],
                    "resetCards": null,
                    "nextCardExpiry": null,
                    "cardExpiries": [],
                    "status": "available"
                }
            }]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let ws: Value = http
        .get(format!("http://{}/v1/team", server.addr))
        .bearer_auth(&admin_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ver = ws["workspace"]["directory"][&acc1]["version"]
        .as_i64()
        .unwrap();
    assert_eq!(
        http.post(format!("http://{}/v1/workspace", server.addr))
            .bearer_auth(&admin_token)
            .json(&json!({"kind":"status","accountId":acc1,"value":"unavailable","version":ver}))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NO_CONTENT
    );
    let accounts: Vec<Value> = http
        .get(format!("http://{}/v1/accounts", server.addr))
        .bearer_auth(&admin_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let row = accounts.iter().find(|r| r["remoteId"] == acc1).unwrap();
    assert_eq!(row["latest"]["availability"], "unavailable");
}

impl TestServer {
    async fn person(&self, name: &str) -> (String, String) {
        let token = auth::generate_token();
        let hash = auth::hash_token(&[0xab; 32], &token);
        let id = db::create_user(&self.pool, &self.team_id, name, &hash, &token[..12])
            .await
            .unwrap();
        (id, token)
    }
    async fn action(&self, token: &str, input: Value) -> u16 {
        let response = client()
            .post(format!("http://{}/v1/grades", self.addr))
            .bearer_auth(token)
            .json(&input)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        if status >= 400 {
            eprintln!(
                "{}: {status} {}",
                input["kind"],
                response.text().await.unwrap()
            );
        }
        status
    }
    async fn roster(&self, token: &str) -> Value {
        client()
            .get(format!("http://{}/v1/team", self.addr))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["workspace"]
            .clone()
    }
    async fn activate(&self) {
        sqlx::query("UPDATE users SET role='owner' WHERE id=?")
            .bind(&self.user_id)
            .execute(&self.pool)
            .await
            .unwrap();
        assert!(self.action(&self.token, json!({"kind":"activate"})).await < 300);
        assert_eq!(self.roster(&self.token).await["me"]["grade"], 8);
    }
}

fn listing(n: usize) -> Value {
    json!({"kind":"publish","label":"a***@example.com","source":remote_id(),"fingerprint":format!("{n:064x}"),"plan":"plus","value":n})
}

#[tokio::test]
async fn invitation_lifetime_follows_shorter_contract_but_never_extends() {
    let s = spawn().await;
    let (id, token) = s.person("Inviter").await;
    s.activate().await;
    assert_eq!(
        s.action(&s.token, json!({"kind":"grade","target":id,"value":7}))
            .await,
        204
    );
    let end = account_desk_protocol::now_seconds() + 1800;
    let contract = |date| json!({"kind":"contract","target":id,"value":date});
    assert_eq!(s.action(&s.token, contract(end)).await, 204);
    let issued: Value = client()
        .post(format!("http://{}/v1/invites", s.addr))
        .bearer_auth(&token)
        .json(&json!({"role":"member","hours":24,"maxUses":2}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(issued["expiresAt"], end);
    for date in [end - 600, 0] {
        assert_eq!(s.action(&s.token, contract(date)).await, 204);
        let expires: i64 = sqlx::query_scalar("SELECT expires_at FROM team_invites WHERE id=?")
            .bind(issued["id"].as_str().unwrap())
            .fetch_one(&s.pool)
            .await
            .unwrap();
        assert_eq!(expires, end - 600);
    }
    assert_eq!(s.action(&s.token, contract(1)).await, 204);
    assert_eq!(s.action(&s.token, contract(0)).await, 204);
    let join = client()
        .post(format!("http://{}/v1/join", s.addr))
        .json(
            &json!({"teamId":s.team_id,"name":"Lin","code":issued["code"],"requestId":remote_id()}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(join.status(), 404);
}

#[tokio::test]
async fn grades_protect_leader_contracts_and_performance() {
    let s = spawn().await;
    let (b, bt) = s.person("Bo").await;
    let (d, dt) = s.person("Di").await;
    s.activate().await;
    let grade = |id: &str, g: i64| json!({"kind":"grade","target":id,"value":g});
    assert!(s.action(&s.token, grade(&b, 7)).await < 300);
    assert!(s.action(&bt, grade(&d, 7)).await < 300);
    assert_eq!(s.action(&bt, grade(&s.user_id, 0)).await, 403);
    assert_eq!(s.action(&bt, grade(&d, 8)).await, 400);
    assert_eq!(
        s.action(&bt, json!({"kind":"contract","target":s.user_id,"value":1}))
            .await,
        403
    );
    assert!(s.action(&bt, grade(&d, 6)).await < 300);
    assert_eq!(s.action(&dt, grade(&b, 0)).await, 403);
    assert!(s.action(&dt, listing(90)).await < 300);
    for amount in [110, 110, 89, 120] {
        assert!(s.action(&dt, json!({"kind":"check","micros":amount})).await < 300);
    }
    let ws = s.roster(&dt).await;
    assert_eq!(ws["me"]["micros"], 120);
    assert_eq!(ws["members"].as_array().unwrap().len(), 3);
    assert!(
        s.action(&bt, json!({"kind":"contract","target":d,"value":1}))
            .await
            < 300
    );
    let frozen = s.roster(&dt).await;
    assert_eq!(frozen["active"], false);
    assert_eq!(frozen["resources"], json!([]));
    assert_eq!(frozen["members"].as_array().unwrap().len(), 1);
    assert_eq!(s.action(&dt, listing(91)).await, 403);
    assert!(
        s.action(&bt, json!({"kind":"contract","target":d,"value":0}))
            .await
            < 300
    );
    assert!(
        s.action(&dt, json!({"kind":"requestGrade","value":7}))
            .await
            < 300
    );
    assert!(s.action(&bt, grade(&d, 7)).await < 300);
    assert_eq!(s.roster(&dt).await["me"]["requestGrade"], Value::Null);
}

#[tokio::test]
async fn issued_directory_is_scoped_atomic_and_non_reclaimable() {
    let s = spawn().await;
    s.activate().await;
    let (b, bt) = s.person("Bo").await;
    let (d, dt) = s.person("Di").await;
    assert!(
        s.action(&s.token, json!({"kind":"grade","target":b,"value":2}))
            .await
            < 300
    );
    assert_eq!(s.action(&bt, listing(3)).await, 403);
    assert!(s.action(&s.token, listing(1)).await < 300);
    assert!(s.action(&s.token, listing(2)).await < 300);
    let ws = s.roster(&s.token).await;
    let id = &ws["resources"][0]["id"];
    let other = &ws["resources"][1]["id"];
    assert_eq!(s.roster(&bt).await["resources"], json!([]));
    assert_eq!(
        client()
            .get(format!("http://{}/v1/accounts", s.addr))
            .bearer_auth(&bt)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let issue = |r: &Value, v: i64, uid: &str| json!({"kind":"issue","resource":r,"target":uid,"version":v});
    let (left, right) = tokio::join!(
        s.action(&s.token, issue(id, 1, &b)),
        s.action(&s.token, issue(id, 1, &b))
    );
    assert!(left.min(right) < 300 && left.max(right) == 409);
    assert_eq!(s.action(&s.token, issue(other, 1, &b)).await, 409);
    assert_eq!(s.action(&s.token, issue(id, 2, &d)).await, 409);
    assert_eq!(s.roster(&dt).await["resources"], json!([]));
    let mine = s.roster(&bt).await;
    assert_eq!(mine["resources"].as_array().unwrap().len(), 1);
    assert_eq!(mine["resources"][0]["id"], *id);
    assert!(!mine.to_string().contains(other.as_str().unwrap()));
    assert!(
        s.action(
            &s.token,
            json!({"kind":"availability","resource":id,"version":2,"value":0})
        )
        .await
            < 300
    );
    assert!(s.action(&s.token, issue(other, 1, &b)).await < 300);
    assert_eq!(
        s.action(
            &s.token,
            json!({"kind":"availability","resource":id,"version":3,"value":1})
        )
        .await,
        409
    );
    assert_eq!(s.roster(&bt).await["me"]["lifetime"], 2);
    assert!(
        s.action(&s.token, json!({"kind":"remove","target":b}))
            .await
            < 300
    );
    assert_eq!(s.action(&s.token, issue(other, 2, &d)).await, 409);
}
#[tokio::test]
async fn duplicate_claims_keep_independent_sources_and_numbers() {
    let s = spawn().await;
    s.activate().await;
    let (b, bt) = s.person("Bo").await;
    assert!(
        s.action(&s.token, json!({"kind":"grade","target":b,"value":6}))
            .await
            < 300
    );
    let first = listing(7);
    assert!(s.action(&s.token, first.clone()).await < 300);
    let second = listing(7);
    assert!(s.action(&bt, second.clone()).await < 300);
    let before = s.roster(&bt).await;
    assert_eq!(before["resources"].as_array().unwrap().len(), 1);
    let r = &before["resources"][0];
    assert_eq!(r["pending"], true);
    assert_eq!(r["sources"], json!([second["source"]]));
    let change = |k: &str, v: i64| json!({"kind":k,"version":v,"resource":r["id"],"target":b,"value":77,"source":second["source"]});
    assert_eq!(s.action(&bt, change("assign", 2)).await, 403);
    assert!(s.action(&bt, change("claim", 2)).await < 300);
    assert!(s.action(&s.token, change("assign", 3)).await < 300);
    assert!(s.action(&s.token, change("number", 4)).await < 300);
    assert!(s.action(&bt, change("withdraw", 5)).await < 300);
    let after = s.roster(&s.token).await;
    assert_eq!(after["resources"][0]["number"], 77);
    assert_eq!(after["resources"][0]["sources"], json!([first["source"]]));
}

#[tokio::test]
async fn demotion_retains_only_withdrawal_handles_and_existing_grants() {
    let s = spawn().await;
    s.activate().await;
    let (id, token) = s.person("Kai").await;
    let change = |grade| json!({"kind":"grade","target":id,"value":grade});
    assert!(s.action(&s.token, change(6)).await < 300);
    let item = listing(23);
    assert!(s.action(&token, item.clone()).await < 300);
    assert!(s.action(&s.token, change(3)).await < 300);
    let mine = s.roster(&token).await;
    assert_eq!(mine["me"]["cap"], 3);
    assert_eq!(mine["resources"], json!([]));
    assert_eq!(mine["contributions"], json!([item["source"]]));
    assert!(!mine
        .to_string()
        .contains(item["fingerprint"].as_str().unwrap()));
    assert!(
        s.action(
            &token,
            json!({"kind":"withdrawOwn","source":item["source"]})
        )
        .await
            < 300
    );
    assert_eq!(s.roster(&s.token).await["resources"], json!([]));
}

#[tokio::test]
async fn graded_caps_and_irreversible_archive() {
    let s = spawn().await;
    s.activate().await;
    let (id, token) = s.person("Han").await;
    assert_eq!(s.roster(&token).await["me"]["cap"], Value::Null);
    assert!(
        s.action(&s.token, json!({"kind":"grade","target":id,"value":4}))
            .await
            < 300
    );
    for n in 1..=6 {
        assert!(s.action(&s.token, listing(n)).await < 300);
        let r = s.roster(&s.token).await["resources"][n - 1].clone();
        let code = s
            .action(
                &s.token,
                json!({"kind":"issue","resource":r["id"],"version":1,"target":id}),
            )
            .await;
        if n == 6 {
            assert_eq!(code, 409)
        } else {
            assert!(code < 300)
        }
    }
    let mine = s.roster(&token).await;
    assert_eq!(mine["me"]["held"], 5);
    let resource = &mine["resources"][0]["id"];
    assert!(
        s.action(
            &s.token,
            json!({"kind":"archive","resource":resource,"version":2})
        )
        .await
            < 300
    );
    assert!(s.action(&s.token, listing(1)).await < 300);
    let after = s.roster(&s.token).await;
    assert_eq!(after["resources"][0]["holder"], id);
    assert_eq!(after["resources"][0]["unavailable"], true);
    assert_eq!(s.roster(&token).await["me"]["held"], 4);
}

#[tokio::test]
async fn k2_only_receives_granted_rows_and_cannot_write_the_book() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let req = |d: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(d.repeat(64))
            .header("x-account-desk-distribution", "1")
            .header("x-account-desk-delta", "1")
            .json(&body)
            .send()
    };
    let ok = |reply: Result<reqwest::Response, reqwest::Error>| async move {
        reply
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let owner = ok(req(
        "1",
        json!({"op":"create","name":"owner","setup":"a".repeat(64)}),
    )
    .await)
    .await;
    let id = uuid::Uuid::new_v4().to_string();
    let hidden = uuid::Uuid::new_v4().to_string();
    let payload = "A".repeat(160);
    let registry = json!({(id.clone()):["a".repeat(64),"b".repeat(64)],(hidden.clone()):["c".repeat(64),"d".repeat(64)]});
    ok(req("1",json!({"op":"sync","version":0,"payload":payload,"registry":registry,"performance":"L".repeat(96),"badgeOnly":"M".repeat(96),"layout":{"publish":"C".repeat(96)}})).await).await;
    let end = account_desk_protocol::now_seconds() + 1200;
    let mut peers = vec![];
    for key in ["2", "3", "4", "5"] {
        let ext = matches!(key, "3" | "4");
        let ticket = key.repeat(64);
        ok(req("1",json!({"op":"pair","ticket":ticket,"wrapped":"B".repeat(96),"external":ext,"end":(key!="2").then_some(end)})).await).await;
        let joined = ok(req(key, json!({"op":"join","name":key,"ticket":ticket})).await).await;
        assert_eq!(joined["externalDevices"], true);
        if ext {
            assert!(joined["payload"].is_null() && joined["deltaSync"].is_null());
            assert_eq!(joined["devices"][0]["performance"], "M".repeat(96));
            assert!(!joined.to_string().contains(&"L".repeat(96)));
            assert_eq!(joined["deliveries"], json!({}));
            assert_eq!(joined["registry"], json!({}));
            assert!(!joined.to_string().contains(&hidden));
        } else {
            assert_eq!(joined["payload"], payload);
        }
        peers.push(joined["device"].clone());
    }
    let pull = json!({"op":"sync","version":-1,"layout":{}});
    let cipher = "D".repeat(128);
    let grant = |d: &Value| {
        json!({"op":"distribute","version":1,"sampleCount":0,"id":d,"expected":[],
        "copies":{(id.clone()):["f".repeat(64),cipher]}})
    };
    assert_eq!(req("1", grant(&peers[3])).await.unwrap().status(), 403);
    assert_eq!(req("5", grant(&peers[1])).await.unwrap().status(), 403);
    assert_eq!(
        req(
            "5",
            json!({"op":"refreshCopies","version":1,"sampleCount":0,"copies":{}})
        )
        .await
        .unwrap()
        .status(),
        403
    );
    assert_eq!(
        req("1", json!({"op":"access","id":peers[2],"external":true}))
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        req("1", json!({"op":"access","id":peers[2]}))
            .await
            .unwrap()
            .status(),
        403
    );
    for op in [
        grant(&peers[2]),
        json!({"op":"sync","version":1,"payload":payload,"registry":registry}),
        json!({"op":"sync","version":1,"delta":"D".repeat(128)}),
        json!({"op":"prepareSync","version":1,"deltaCount":0}),
        json!({"op":"refreshCopies","version":1,"sampleCount":0,"copies":{}}),
        json!({"op":"claim","group":"b".repeat(64)}),
    ] {
        assert_eq!(req("3", op).await.unwrap().status(), 403);
    }
    assert_eq!(
        req("1", grant(&owner["device"])).await.unwrap().status(),
        403
    );
    assert_eq!(req("1", grant(&peers[0])).await.unwrap().status(), 403);
    let mut invalid = grant(&peers[1]);
    invalid["copies"][uuid::Uuid::new_v4().to_string()] = json!(["e".repeat(64), cipher]);
    assert_eq!(req("2", invalid).await.unwrap().status(), 400);
    let g = ok(req("2", grant(&peers[1])).await).await;
    assert_eq!(g["grants"][peers[1].as_str().unwrap()], json!([id]));
    let presence = heartbeat(&s, "2", json!({"op":"sync","version":0})).await;
    assert_eq!(presence["grants"], g["grants"]);
    assert!(presence["copyTags"].is_null() && presence["claims"].is_null());
    assert!(!presence.to_string().contains(&hidden));
    {
        use sha2::{Digest, Sha256};
        let hash = hex::encode(Sha256::digest(g["claims"].to_string()));
        assert_eq!(presence["heartbeat"]["claimsHash"], hash);
    }
    let guest = heartbeat(&s, "3", json!({"op":"sync","version":0})).await;
    assert!(guest["heartbeat"].is_null());
    assert_eq!(guest["deliveries"], json!({(id.clone()):cipher}));
    assert!(!guest.to_string().contains(&hidden));
    assert_eq!(req("1", grant(&peers[1])).await.unwrap().status(), 409);
    assert_eq!(
        ok(req("4", pull.clone()).await).await["deliveries"],
        json!({})
    );
    ok(req("1", grant(&peers[2])).await).await;
    ok(req(
        "1",
        json!({"op":"sync","version":1,"delta":"E".repeat(128),"deltaCount":0}),
    )
    .await)
    .await;
    for action in [
        pull.clone(),
        json!({"op":"rename","name":"guest"}),
        json!({"op":"join","ticket":"3".repeat(64),"name":"3"}),
    ] {
        let r = ok(req("3", action).await).await;
        assert!(
            r["payload"].is_null()
                && r["deltaSync"].is_null()
                && r["layouts"].is_null()
                && r["grants"].is_null()
        );
        assert_eq!(r["deliveries"], json!({(id.clone()):cipher}));
        assert_eq!(r["registry"].as_object().unwrap().len(), 1);
        assert!(!r.to_string().contains(&hidden) && !r.to_string().contains(&"d".repeat(64)));
    }
    let legacy = client()
        .post(&url)
        .bearer_auth("3".repeat(64))
        .json(&pull)
        .send()
        .await
        .unwrap();
    assert_eq!(legacy.status(), 423);
    let cursor = ok(req("3", pull.clone()).await).await["deliveryCursor"]
        .as_str()
        .unwrap()
        .to_string();
    let beat = || {
        client()
            .post(&url)
            .bearer_auth("3".repeat(64))
            .header("x-account-desk-distribution", "1")
            .header("x-account-desk-delivery", &cursor)
            .json(&pull)
            .send()
    };
    let same = ok(beat().await).await;
    assert_eq!(same["deliveryCursor"], cursor);
    assert!(same["deliveries"].is_null());
    let revoke = json!({"op":"distribute","id":peers[1],"version":2,"sampleCount":0,"expected":[id],"copies":{}});
    ok(req("1", revoke).await).await;
    let cleared = ok(beat().await).await;
    assert_ne!(cleared["deliveryCursor"], cursor);
    assert_eq!(cleared["deliveries"], json!({}));
    assert_eq!(
        ok(req("3", pull.clone()).await).await["deliveries"],
        json!({})
    );
    assert_eq!(
        ok(req("4", pull.clone()).await).await["deliveries"][&id],
        cipher
    );
    ok(req(
        "1",
        json!({"op":"access","id":peers[2],"external":false,"end":end}),
    )
    .await)
    .await;
    assert!(ok(req("4", pull.clone()).await).await["payload"].is_string());
    ok(req(
        "1",
        json!({"op":"access","id":peers[2],"external":true,"end":end}),
    )
    .await)
    .await;
    assert_eq!(ok(req("4", pull).await).await["deliveries"], json!({}));
}

#[tokio::test]
async fn retention_drops_expired_k2_grants_but_preserves_other_recipients_and_books() {
    let s = spawn().await;
    sqlx::raw_sql(
        "INSERT INTO device_books(id,enrollment,changed) VALUES('a','a',0),('b','b',0);
         INSERT INTO book_devices(id,book,label,auth,principal,seen,badge,deadline,external,suspended)
         VALUES ('old','a','old','old',0,0,1,1,1,0),
                ('paused','a','paused','paused',0,0,2,4102444800,1,1),
                ('other','b','other','other',0,0,1,4102444800,1,0);
         INSERT INTO book_grants(device,account) VALUES
            ('old','last'),('old','shared'),('paused','shared'),('other','last');
         INSERT INTO book_copies(book,account,tag,ciphertext) VALUES
            ('a','last','t','x'),('a','shared','t','y'),('b','last','t','z');",
    )
    .execute(&s.pool)
    .await
    .unwrap();
    for _ in 0..2 {
        db::retention(&s.pool, 7).await.unwrap();
        let grants: Vec<String> =
            sqlx::query_scalar("SELECT device FROM book_grants ORDER BY device")
                .fetch_all(&s.pool)
                .await
                .unwrap();
        assert_eq!(grants, ["other", "paused"]);
        let copies: Vec<String> =
            sqlx::query_scalar("SELECT ciphertext FROM book_copies ORDER BY book")
                .fetch_all(&s.pool)
                .await
                .unwrap();
        assert_eq!(copies, ["y", "z"]);
    }
}

#[tokio::test]
async fn device_retries_and_external_pairing() {
    let s = spawn().await;
    let url = format!("http://{}/v1/device-books", s.addr);
    let req = |token_char: &str, body: Value| {
        client()
            .post(&url)
            .bearer_auth(token_char.repeat(64))
            .header("x-account-desk-distribution", "1")
            .header("x-account-desk-turns", "1")
            .header("x-account-desk-delta", "1")
            .json(&body)
            .send()
    };
    let ok = |res: Result<reqwest::Response, reqwest::Error>| async move {
        let res = res.unwrap();
        let status = res.status();
        let text = res.text().await.unwrap();
        assert_eq!(status, 200, "body: {text}");
        serde_json::from_str::<Value>(&text).unwrap()
    };

    // Setup primary + push initial version 1 + delta
    ok(req(
        "1",
        json!({"op":"create","name":"main","setup":"a".repeat(64)}),
    )
    .await)
    .await;
    let id = uuid::Uuid::new_v4().to_string();
    let reg = json!({(id.clone()):["b".repeat(64),"c".repeat(64)]});
    ok(req(
        "1",
        json!({"op":"sync","version":0,"payload":"P".repeat(96),"registry":reg}),
    )
    .await)
    .await;
    ok(req(
        "1",
        json!({"op":"sync","version":1,"delta":"D".repeat(96),"deltaCount":0}),
    )
    .await)
    .await;

    // PrepareSync retry from same device does NOT self-deadlock
    let t1 = ok(req("1", json!({"op":"prepareSync","version":2,"deltaCount":1})).await).await;
    assert!(t1["writeTurn"].is_string());
    let t2 = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        req("1", json!({"op":"prepareSync","version":2,"deltaCount":1})),
    )
    .await
    .unwrap();
    let t2 = ok(t2).await;
    assert!(t2["writeTurn"].is_string());
    assert_ne!(t1["writeTurn"], t2["writeTurn"]);

    // Pair external K2 succeeds even with pending deltas (no 409 PAIR_CHECKPOINT)
    let now = account_desk_protocol::now_seconds();
    let end = now + 3600;
    let paired = ok(req(
        "1",
        json!({"op":"pair","external":true,"end":end,"ticket":"2".repeat(64),"wrapped":"W".repeat(96)}),
    )
    .await)
    .await;
    assert!(paired["expires"].is_number());
    assert!(paired["payload"].is_null() && paired["deltaSync"].is_null());
    let k2 = ok(req(
        "2",
        json!({"op":"join","ticket":"2".repeat(64),"name":"guest-k2"}),
    )
    .await)
    .await;
    let k2_id = k2["device"].as_str().unwrap().to_string();

    for _ in 0..2 {
        ok(req("1", json!({"op":"suspend","id":k2_id,"suspended":true})).await).await;
    }
    assert_eq!(
        req(
            "1",
            json!({"op":"refreshCopies","version":1,"sampleCount":0,"copies":{}})
        )
        .await
        .unwrap()
        .status(),
        409
    );

    // Monitors gracefully drop missing active instead of returning 400
    let mon = ok(req(
        "1",
        json!({"op":"sync","version":2,"monitor":{"candidates":["a".repeat(64)],"active":"b".repeat(64)}}),
    )
    .await)
    .await;
    assert!(mon["version"].as_i64().unwrap() >= 2);

    // Remove is idempotent for already removed device
    ok(req("1", json!({"op":"remove","id":k2_id})).await).await;
    ok(req("1", json!({"op":"remove","id":k2_id})).await).await;

    let empty_obs = observations(&s, json!({"observations":[]})).await;
    assert_eq!(empty_obs.status(), 200);
    let empty_body: Value = empty_obs.json().await.unwrap();
    assert_eq!(empty_body["accepted"], 0);
}
