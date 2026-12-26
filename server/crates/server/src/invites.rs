use crate::{
    auth::{self, AuthUser},
    db,
    error::ApiError,
    state::AppState,
};
use account_desk_protocol::{now_seconds, validate_user_name};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Row, SqliteConnection};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/invites", get(list).post(create))
        .route("/v1/invites/{id}", delete(revoke))
        .route("/v1/join", post(join))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    role: String,
    hours: u32,
    max_uses: u32,
}

async fn admin(conn: &mut SqliteConnection, user: &AuthUser) -> Result<(), ApiError> {
    let ok:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users u JOIN devices d ON d.user_id=u.id
        WHERE u.team_id=? AND u.id=? AND d.id=? AND d.revoked_at IS NULL AND u.disabled=0 AND u.role IN ('owner','admin') AND (u.contract_end IS NULL OR u.contract_end>unixepoch()))")
        .bind(&user.team_id).bind(&user.id).bind(&user.device_id).fetch_one(conn).await?;
    if ok {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

async fn audit(
    conn: &mut SqliteConnection,
    team: &str,
    actor: &str,
    action: &str,
    id: &str,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO admin_log(team_id,actor,action,target) VALUES (?,?,?,?)")
        .bind(team)
        .bind(actor)
        .bind(action)
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

async fn create(
    user: AuthUser,
    State(s): State<AppState>,
    Json(o): Json<Options>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if !user.can_manage() {
        return Err(ApiError::forbidden());
    }
    if !matches!(o.role.as_str(), "viewer" | "operator" | "member")
        || !(1..=168).contains(&o.hours)
        || !(1..=10).contains(&o.max_uses)
    {
        return Err(ApiError::bad_request("邀请权限、有效期或次数不合法。"));
    }
    let mut tx = db::begin_immediate(&s.pool).await?;
    admin(&mut tx, &user).await?;
    let now = now_seconds();
    let count:i64=sqlx::query_scalar("SELECT count(*) FROM team_invites WHERE team_id=? AND revoked_at IS NULL AND expires_at>? AND uses<max_uses")
        .bind(&user.team_id).bind(now).fetch_one(&mut *tx).await?;
    if count >= 50 {
        return Err(ApiError::conflict("有效邀请已达上限。"));
    }
    let id = Uuid::new_v4().to_string();
    let code = format!("inv_{}", &auth::generate_token()[4..]);
    // Renewal must not bring an expired invitation back to life.
    let end: Option<i64> = sqlx::query_scalar("SELECT contract_end FROM users WHERE id=?")
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    let expires = (now + i64::from(o.hours) * 3600).min(end.unwrap_or(i64::MAX));
    if expires <= now {
        return Err(ApiError::forbidden());
    }
    sqlx::query("INSERT INTO team_invites(id,team_id,creator,code_hash,role,max_uses,expires_at) VALUES(?,?,?,?,?,?,?)")
        .bind(&id).bind(&user.team_id).bind(&user.id).bind(auth::hash_token(&s.pepper,&code)).bind(&o.role).bind(o.max_uses).bind(expires).execute(&mut *tx).await?;
    audit(&mut tx, &user.team_id, &user.id, "invite.created", &id).await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"id":id,"code":code,"expiresAt":expires})),
    ))
}

async fn list(user: AuthUser, State(s): State<AppState>) -> Result<Json<Vec<Value>>, ApiError> {
    if !user.can_manage() {
        return Err(ApiError::forbidden());
    }
    let rows=sqlx::query("SELECT id,role,uses,max_uses,expires_at FROM team_invites WHERE team_id=? AND revoked_at IS NULL AND expires_at>? AND uses<max_uses ORDER BY rowid DESC")
        .bind(&user.team_id).bind(now_seconds()).fetch_all(&s.pool).await?;
    Ok(Json(rows.iter().map(|r|json!({"id":r.get::<String,_>("id"),"role":r.get::<String,_>("role"),
        "uses":r.get::<i64,_>("uses"),"maxUses":r.get::<i64,_>("max_uses"),"expiresAt":r.get::<i64,_>("expires_at")})).collect()))
}

async fn revoke(
    user: AuthUser,
    State(s): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if !user.can_manage() {
        return Err(ApiError::forbidden());
    }
    let mut tx = db::begin_immediate(&s.pool).await?;
    admin(&mut tx, &user).await?;
    let n = sqlx::query(
        "UPDATE team_invites SET revoked_at=? WHERE id=? AND team_id=? AND revoked_at IS NULL",
    )
    .bind(now_seconds())
    .bind(&id)
    .bind(&user.team_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        let owned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM team_invites WHERE id=? AND team_id=?)",
        )
        .bind(&id)
        .bind(&user.team_id)
        .fetch_one(&mut *tx)
        .await?;
        if owned {
            tx.commit().await?;
            return Ok(StatusCode::NO_CONTENT);
        }
        return Err(ApiError::not_found("邀请不存在或已撤销。"));
    }
    audit(&mut tx, &user.team_id, &user.id, "invite.revoked", &id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Join {
    team_id: String,
    code: String,
    name: String,
    request_id: String,
}

fn invalid() -> ApiError {
    ApiError::not_found("邀请无效、已过期或次数已用完。")
}

async fn join(State(s): State<AppState>, Json(input): Json<Join>) -> Result<Json<Value>, ApiError> {
    if !s.rate_limit.allow("public-join") {
        return Err(ApiError::rate_limited());
    }
    let name = validate_user_name(&input.name).map_err(ApiError::bad_request)?;
    let code = input.code.trim();
    let request = Uuid::parse_str(input.request_id.trim()).map_err(|_| invalid())?;
    let team_uuid = Uuid::parse_str(input.team_id.trim()).map_err(|_| invalid())?;
    let team_id = team_uuid.to_string();
    if request.get_version_num() != 4 || code.len() != 47 || !code.starts_with("inv_") {
        return Err(invalid());
    }
    let code_hash = auth::hash_token(&s.pepper, code);
    // A retry with the same random request ID after a lost response must not consume a second seat.
    let token = format!(
        "acb_{}",
        auth::hash_token(&s.pepper, &format!("invite-v1:{code_hash}:{request}"))
    );
    let hash = auth::hash_token(&s.pepper, &token);
    let mut tx = db::begin_immediate(&s.pool).await?;
    let now = now_seconds();
    let existing: Option<bool> = sqlx::query_scalar("SELECT d.revoked_at IS NULL AND u.disabled=0 AND u.team_id=? AND u.name=? AND d.created_at>=? FROM devices d JOIN users u ON u.id=d.user_id WHERE d.token_hash=?")
        .bind(&team_id).bind(&name).bind(now - 600).bind(&hash).fetch_optional(&mut *tx).await?;
    if existing == Some(false) {
        return Err(invalid());
    }
    if existing == Some(true) {
        // Retry of an already-accepted join within 600s succeeds even if the invite expired right after creation,
        // as long as the invite was not revoked and its creator remains active.
        let still_valid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM team_invites WHERE code_hash=? AND team_id=? AND revoked_at IS NULL AND EXISTS(SELECT 1 FROM users u WHERE u.id=team_invites.creator AND u.disabled=0 AND (u.contract_end IS NULL OR u.contract_end>unixepoch())))")
            .bind(&code_hash).bind(&team_id).fetch_one(&mut *tx).await?;
        if !still_valid {
            return Err(invalid());
        }
        tx.commit().await?;
        return Ok(Json(json!({"teamId":team_id,"token":token})));
    }
    let row = sqlx::query("SELECT id,role,uses,max_uses FROM team_invites WHERE code_hash=? AND team_id=? AND expires_at>? AND revoked_at IS NULL AND EXISTS(SELECT 1 FROM users u WHERE u.id=team_invites.creator AND u.disabled=0 AND (u.contract_end IS NULL OR u.contract_end>unixepoch()))")
        .bind(&code_hash).bind(&team_id).bind(now).fetch_optional(&mut *tx).await?.ok_or_else(invalid)?;
    let id: String = row.get("id");
    let role: String = row.get("role");
    // All new invitations in a graded team start at K0.
    let managed: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM grade_teams WHERE team_id=?)")
            .bind(&team_id)
            .fetch_one(&mut *tx)
            .await?;
    let role = if managed { "member".to_owned() } else { role };
    if row.get::<i64, _>("uses") >= row.get::<i64, _>("max_uses") {
        return Err(invalid());
    }
    let uid = db::insert_member(&mut tx, &team_id, &name, &hash, &token[..12], &role).await?;
    sqlx::query("UPDATE team_invites SET uses=uses+1 WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    audit(&mut tx, &team_id, &uid, "invite.accepted", &id).await?;
    tx.commit().await?;
    Ok(Json(json!({"teamId":team_id,"token":token})))
}
