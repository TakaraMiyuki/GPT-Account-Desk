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
    let state = AppState::new(pool.clone(), pepper, config.retention_days);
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
