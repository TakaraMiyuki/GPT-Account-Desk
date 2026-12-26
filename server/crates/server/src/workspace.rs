use crate::{
    auth::AuthUser,
    error::ApiError,
    state::{AppState, Change},
};
use account_desk_protocol::{now_seconds, AccountView, EventView, ObservationView, Quota};
use axum::{extract::State, http::StatusCode, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Row, SqliteConnection, SqlitePool};
use std::collections::HashMap;

pub async fn rights(
    pool: &SqlitePool,
    user: &AuthUser,
) -> Result<HashMap<String, i64>, sqlx::Error> {
    Ok(sqlx::query_as::<_,(String,i64)>("SELECT remote_id,level FROM effective_access WHERE user_id=?1 AND team_id=?2 AND EXISTS(SELECT 1 FROM devices WHERE id=?3 AND user_id=?1 AND revoked_at IS NULL)")
 .bind(&user.id).bind(&user.team_id).bind(&user.device_id).fetch_all(pool).await?.into_iter().collect())
}

pub async fn filter_accounts(
    pool: &SqlitePool,
    user: &AuthUser,
    rows: &mut Vec<AccountView>,
) -> Result<(), ApiError> {
    let levels = rights(pool, user).await?;
    rows.retain_mut(|a| {
        let level = *levels.get(&a.remote_id).unwrap_or(&0);
        if level < 3 {
            a.secret = None;
        }
        a.can_delete = level >= 5;
        level > 0
    });
    Ok(())
}

pub async fn redact(
    pool: &SqlitePool,
    user: &AuthUser,
    rows: &mut [EventView],
) -> Result<(), sqlx::Error> {
    if rows.is_empty() {
        return Ok(());
    }
    let levels = rights(pool, user).await?;
    for row in rows {
        if row
            .account_id
            .as_ref()
            .is_some_and(|id| levels.get(id).copied().unwrap_or(0) == 0)
        {
            row.account_id = None;
            row.kind = "snapshot.required".into();
            row.payload = json!({});
        }
    }
    Ok(())
}

pub async fn snapshot(pool: &SqlitePool, user: &AuthUser) -> Result<Value, ApiError> {
    let now = now_seconds();
    sqlx::query("UPDATE devices SET last_seen=? WHERE id=? AND revoked_at IS NULL AND COALESCE(last_seen,0)<?")
 .bind(now).bind(&user.device_id).bind(now-20).execute(pool).await?;
    let mut tx = pool.begin().await?;
    let day_bucket = |seen: Option<i64>| seen.map(|s| s - s.rem_euclid(86_400));
    let can_manage = user.can_manage();
    let members=sqlx::query("SELECT u.id,u.name,u.role,max(d.last_seen) seen,count(d.id) n FROM users u LEFT JOIN devices d ON d.user_id=u.id AND d.revoked_at IS NULL WHERE u.team_id=? AND u.disabled=0 GROUP BY u.id ORDER BY u.created_at,u.id")
 .bind(&user.team_id).fetch_all(&mut *tx).await?.into_iter().map(|r|{
    let seen = if can_manage { day_bucket(r.get::<Option<i64>,_>("seen")) } else { None };
    json!({"id":r.get::<String,_>("id"),"name":r.get::<String,_>("name"),"role":r.get::<String,_>("role"),"seen":seen,"devices":r.get::<i64,_>("n")})
 }).collect::<Vec<_>>();
    let devices=sqlx::query("SELECT d.id,d.user_id,d.label,d.last_seen FROM devices d JOIN users u ON d.user_id=u.id WHERE u.team_id=? AND (u.id=? OR ?) AND d.revoked_at IS NULL AND u.disabled=0")
 .bind(&user.team_id).bind(&user.id).bind(can_manage).fetch_all(&mut *tx).await?.into_iter().map(|r|json!({"id":r.get::<String,_>("id"),"userId":r.get::<String,_>("user_id"),"label":r.get::<String,_>("label"),"seen":day_bucket(r.get::<Option<i64>,_>("last_seen"))})).collect::<Vec<_>>();
    let activity=sqlx::query("SELECT d.user_id,d.id,a.account_id,a.uncertain FROM device_activity a JOIN devices d ON d.id=a.device_id JOIN effective_access e ON e.remote_id=a.account_id AND e.user_id=? WHERE e.team_id=? AND e.level>0 AND d.revoked_at IS NULL AND a.verified_at>=? AND COALESCE(d.last_seen,a.verified_at)>=?")
 .bind(&user.id).bind(&user.team_id).bind(now-180).bind(now-150).fetch_all(&mut *tx).await?.into_iter().map(|r|json!({"userId":r.get::<String,_>("user_id"),"mine":r.get::<String,_>("id")==user.device_id,"accountId":r.get::<String,_>("account_id"),"at":now,"uncertain":r.get::<bool,_>("uncertain"),"seen":Value::Null})).collect::<Vec<_>>();
    let mut directory = serde_json::Map::new();
    for r in sqlx::query("SELECT a.remote_id,a.team_number,a.owner_user_id,a.assignee,a.maintenance,a.team_tag,a.control_version,e.level,
   (SELECT json_group_array(user_id) FROM account_claims WHERE account_id=a.remote_id) claims,
   (SELECT json_group_object(user_id,level) FROM account_access WHERE account_id=a.remote_id) grants
   FROM accounts a JOIN effective_access e ON e.remote_id=a.remote_id AND e.user_id=? WHERE e.team_id=? AND e.level>0 AND a.deleted_at IS NULL ORDER BY a.team_number")
 .bind(&user.id).bind(&user.team_id).fetch_all(&mut *tx).await?{
   let grants=if user.can_manage(){serde_json::from_str::<Value>(r.get("grants")).unwrap_or(json!({}))}else{json!({})};
   directory.insert(r.get("remote_id"),json!({"number":r.get::<i64,_>("team_number"),"author":r.get::<String,_>("owner_user_id"),"assignee":r.get::<Option<String>,_>("assignee"),"maintenance":r.get::<bool,_>("maintenance"),"tag":r.get::<Option<String>,_>("team_tag"),"version":r.get::<i64,_>("control_version"),"level":r.get::<i64,_>("level"),"claims":serde_json::from_str::<Value>(r.get("claims")).unwrap_or(json!([])),"grants":grants}));
 }
    let mut audit = Vec::new();
    let audit_rows = if can_manage {
        sqlx::query(
            "SELECT id,action,actor,target,created_at FROM admin_log WHERE team_id=? ORDER BY id DESC LIMIT 120",
        )
        .bind(&user.team_id)
        .fetch_all(&mut *tx)
        .await?
    } else {
        sqlx::query(
            "SELECT l.id,l.action,l.actor,l.target,l.created_at FROM admin_log l
             WHERE l.team_id=?
               AND l.action NOT LIKE 'access.%'
               AND EXISTS (SELECT 1 FROM effective_access e WHERE e.remote_id=l.target AND e.user_id=? AND e.team_id=? AND e.level>0)
             ORDER BY l.id DESC LIMIT 60",
        )
        .bind(&user.team_id)
        .bind(&user.id)
        .bind(&user.team_id)
        .fetch_all(&mut *tx)
        .await?
    };
    let mut missing_targets = Vec::new();
    for r in audit_rows {
        let target: String = r.get("target");
        if !directory.contains_key(&target) {
            missing_targets.push(target.clone());
        }
        audit.push(json!({"id":r.get::<i64,_>("id"),"action":r.get::<String,_>("action"),"actor":r.get::<String,_>("actor"),"target":target,"at":r.get::<i64,_>("created_at")}));
    }
    let mut audit_targets = serde_json::Map::new();
    if !missing_targets.is_empty() {
        for r in sqlx::query(
            "SELECT a.remote_id, a.team_number, a.label FROM accounts a
             JOIN effective_access e ON e.remote_id=a.remote_id AND e.user_id=?1
             WHERE a.team_id=?2 AND e.level>0 AND a.remote_id IN (SELECT value FROM json_each(?3))",
        )
        .bind(&user.id)
        .bind(&user.team_id)
        .bind(json!(missing_targets).to_string())
        .fetch_all(&mut *tx)
        .await?
        {
            audit_targets.insert(
                r.get("remote_id"),
                json!({
                    "number": r.get::<Option<i64>, _>("team_number"),
                    "label": r.get::<String, _>("label"),
                }),
            );
        }
    }
    // Repeated identical measurements only move this timestamp. They do
    // not produce another history entry or wake all subscribers.
    let verified = sqlx::query_as::<_, (String, i64)>(
        "SELECT e.remote_id,max(o.online_verified_at) FROM effective_access e
         JOIN observations o ON o.account_id=e.remote_id AND o.state='connected'
         AND o.online_verified_at IS NOT NULL AND o.quota_json IS NOT NULL
         WHERE e.user_id=? AND e.team_id=? AND e.level>0 GROUP BY e.remote_id",
    )
    .bind(&user.id)
    .bind(&user.team_id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect::<HashMap<_, _>>();
    let cursor: i64 = sqlx::query_scalar("SELECT coalesce(max(id),0) FROM events WHERE team_id=?")
        .bind(&user.team_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(
        json!({"device":user.device_id,"members":members,"devices":devices,"activity":activity,"directory":directory,"audit":audit,"auditTargets":audit_targets,"cursor":cursor,"time":now,"verified":verified}),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Action {
    kind: String,
    #[serde(default)]
    account_id: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    value: String,
    version: Option<i64>,
    #[serde(default)]
    attempt: String,
}

async fn member(c: &mut SqliteConnection, team: &str, id: &str) -> Result<String, ApiError> {
    sqlx::query_scalar("SELECT role FROM users WHERE id=? AND team_id=? AND disabled=0")
        .bind(id)
        .bind(team)
        .fetch_optional(c)
        .await?
        .ok_or_else(ApiError::forbidden)
}

pub async fn act(
    user: AuthUser,
    State(s): State<AppState>,
    Json(a): Json<Action>,
) -> Result<StatusCode, ApiError> {
    let team = &user.team_id;
    let uid = &user.id;
    let now = now_seconds();
    let mut tx = crate::db::begin_immediate(&s.pool).await?;
    let c = &mut *tx;
    if member(c, team, uid).await? != user.role
        || !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM devices WHERE id=? AND user_id=? AND revoked_at IS NULL)",
        )
        .bind(&user.device_id)
        .bind(uid)
        .fetch_one(&mut *c)
        .await?
    {
        return Err(ApiError::forbidden());
    }
    let manage = user.can_manage();
    let mut subject = a.target.clone();
    let mut hint = Change::Profile;
    let mut also_events = false;
    let mut notify = true;
    let mut log_action: Option<String> = None;
    let role = &user.role;
    let id = &a.account_id;
    let level=sqlx::query_scalar::<_,i64>("SELECT e.level FROM effective_access e JOIN accounts a ON a.remote_id=e.remote_id WHERE e.team_id=? AND e.user_id=? AND e.remote_id=? AND a.deleted_at IS NULL").bind(team).bind(uid).bind(id).fetch_optional(&mut *c).await?.unwrap_or_default();
    match a.kind.as_str() {
        "intent" | "cancel" | "login" | "uncertain" | "logout" => {
            if role == "viewer"
                || (matches!(a.kind.as_str(), "intent" | "login") && !id.is_empty() && level < 2)
                || a.attempt.len() > 64
            {
                return Err(ApiError::forbidden());
            }
            hint = Change::Usage;
            match a.kind.as_str() {
                "intent" if !id.is_empty() && !a.attempt.is_empty() => {
                    sqlx::query("INSERT INTO member_usage(user_id,account_id,marked_at,device_id,attempt) VALUES(?,?,?,?,?) ON CONFLICT(user_id) DO UPDATE SET account_id=excluded.account_id,marked_at=excluded.marked_at,device_id=excluded.device_id,attempt=excluded.attempt")
      .bind(uid).bind(id).bind(now).bind(&user.device_id).bind(&a.attempt).execute(&mut *c).await?;
                }
                "cancel" => {
                    notify = sqlx::query(
                        "DELETE FROM member_usage WHERE user_id=? AND device_id=? AND attempt=?",
                    )
                    .bind(uid)
                    .bind(&user.device_id)
                    .bind(&a.attempt)
                    .execute(&mut *c)
                    .await?
                    .rows_affected()
                        > 0;
                }
                "login" if !id.is_empty() => {
                    let previous = sqlx::query_as::<_, (String, bool)>(
                        "SELECT account_id,uncertain FROM device_activity WHERE device_id=?",
                    )
                    .bind(&user.device_id)
                    .fetch_optional(&mut *c)
                    .await?;
                    sqlx::query("INSERT INTO device_activity(device_id,account_id,verified_at,uncertain) VALUES(?,?,?,0) ON CONFLICT(device_id) DO UPDATE SET account_id=excluded.account_id,verified_at=excluded.verified_at,uncertain=0")
     .bind(&user.device_id).bind(id).bind(now).execute(&mut *c).await?;
                    let cleared=sqlx::query("DELETE FROM member_usage WHERE user_id=? AND account_id=? AND (device_id=? OR device_id IS NULL)").bind(uid).bind(id).bind(&user.device_id).execute(&mut *c).await?.rows_affected();
                    notify =
                        cleared > 0 || previous.as_ref().is_none_or(|(old, bad)| old != id || *bad);
                }
                "uncertain" => {
                    notify = sqlx::query(
                        "UPDATE device_activity SET uncertain=1 WHERE device_id=? AND uncertain=0",
                    )
                    .bind(&user.device_id)
                    .execute(&mut *c)
                    .await?
                    .rows_affected()
                        > 0;
                }
                "logout" => {
                    let count = sqlx::query("DELETE FROM device_activity WHERE device_id=?")
                        .bind(&user.device_id)
                        .execute(&mut *c)
                        .await?
                        .rows_affected();
                    notify=sqlx::query("DELETE FROM member_usage WHERE user_id=? AND (device_id=? OR device_id IS NULL)").bind(uid).bind(&user.device_id).execute(&mut *c).await?.rows_affected()>0||count>0;
                }
                _ => return Err(ApiError::bad_request("登录标记无效")),
            }
        }
        "leave" | "remove" | "role" => {
            if a.kind == "leave" {
                subject.clone_from(uid);
            } else if !manage || uid == &subject {
                return Err(ApiError::forbidden());
            }
            if a.kind == "remove" {
                let target: Option<(String, bool)> =
                    sqlx::query_as("SELECT role,disabled FROM users WHERE team_id=? AND id=?")
                        .bind(team)
                        .bind(&subject)
                        .fetch_optional(&mut *c)
                        .await?;
                let Some((old_role, disabled)) = target else {
                    return Err(ApiError::forbidden());
                };
                if role != "owner" && matches!(old_role.as_str(), "owner" | "admin") {
                    return Err(ApiError::forbidden());
                }
                if disabled {
                    tx.commit().await?;
                    return Ok(StatusCode::NO_CONTENT);
                }
            }
            let old = member(c, team, &subject).await?;
            if a.kind != "leave" && role != "owner" && matches!(old.as_str(), "owner" | "admin") {
                return Err(ApiError::forbidden());
            }
            if old=="owner" && !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM users WHERE team_id=? AND role='owner' AND disabled=0 AND id<>?)").bind(team).bind(&subject).fetch_one(&mut *c).await?{return Err(ApiError::conflict("最后一名所有者请先移交权限。"))}
            let before_log_id: i64 =
                sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM admin_log")
                    .fetch_one(&mut *c)
                    .await?;
            if a.kind == "role" {
                if !matches!(a.value.as_str(), "viewer" | "operator" | "member")
                    && !(role == "owner" && matches!(a.value.as_str(), "admin" | "owner"))
                {
                    return Err(ApiError::forbidden());
                }
                if a.value == old {
                    tx.commit().await?;
                    return Ok(StatusCode::NO_CONTENT);
                }
                sqlx::query("UPDATE users SET role=? WHERE id=?")
                    .bind(&a.value)
                    .bind(&subject)
                    .execute(&mut *c)
                    .await?;
                sqlx::query("DELETE FROM admin_log WHERE id>? AND team_id=? AND actor='cli'")
                    .bind(before_log_id)
                    .bind(team)
                    .execute(&mut *c)
                    .await?;
                log_action = Some(format!("role.{old}.{}", a.value));
            } else {
                sqlx::query("UPDATE users SET disabled=1 WHERE id=?")
                    .bind(&subject)
                    .execute(&mut *c)
                    .await?;
                sqlx::query(
                    "UPDATE devices SET revoked_at=? WHERE user_id=? AND revoked_at IS NULL",
                )
                .bind(now)
                .bind(&subject)
                .execute(&mut *c)
                .await?;
                sqlx::query("UPDATE accounts SET assignee=NULL,control_version=control_version+1 WHERE assignee=?").bind(&subject).execute(&mut *c).await?;
                sqlx::query("DELETE FROM account_access WHERE user_id=?")
                    .bind(&subject)
                    .execute(&mut *c)
                    .await?;
                sqlx::query("DELETE FROM admin_log WHERE id>? AND team_id=? AND actor='cli'")
                    .bind(before_log_id)
                    .bind(team)
                    .execute(&mut *c)
                    .await?;
            }
        }
        "revoke" => {
            let device_row: Option<(String, Option<i64>)> =
                sqlx::query_as("SELECT user_id,revoked_at FROM devices WHERE id=?")
                    .bind(&subject)
                    .fetch_optional(&mut *c)
                    .await?;
            let Some((target, revoked_at)) = device_row else {
                return Err(ApiError::forbidden());
            };
            let target_role: Option<String> =
                sqlx::query_scalar("SELECT role FROM users WHERE team_id=? AND id=?")
                    .bind(team)
                    .bind(&target)
                    .fetch_optional(&mut *c)
                    .await?;
            let Some(old) = target_role else {
                return Err(ApiError::forbidden());
            };
            if subject == user.device_id
                || (target != *uid
                    && (!manage || old == "owner" || (old == "admin" && role != "owner")))
            {
                return Err(ApiError::forbidden());
            }
            if revoked_at.is_some() {
                tx.commit().await?;
                return Ok(StatusCode::NO_CONTENT);
            }
            let before_log_id: i64 =
                sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM admin_log")
                    .fetch_one(&mut *c)
                    .await?;
            sqlx::query("UPDATE devices SET revoked_at=? WHERE id=?")
                .bind(now)
                .bind(&subject)
                .execute(&mut *c)
                .await?;
            sqlx::query("DELETE FROM admin_log WHERE id>? AND team_id=? AND actor='cli'")
                .bind(before_log_id)
                .bind(team)
                .execute(&mut *c)
                .await?;
        }
        "claim" | "withdraw" | "assign" | "access" | "maintenance" | "tag" | "status" => {
            // Check per-action RBAC and required version BEFORE running control_version CAS.
            let allowed = match a.kind.as_str() {
                "claim" | "withdraw" | "tag" => level >= 2,
                "assign" | "access" => level >= 2 && manage,
                "maintenance" | "status" => level >= 4,
                _ => false,
            };
            if !allowed {
                return Err(ApiError::forbidden());
            }
            let version = a
                .version
                .ok_or_else(|| ApiError::bad_request("缺少 version。"))?;
            subject.clone_from(id);
            if a.kind == "claim"
                && sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM account_claims WHERE account_id=? AND user_id=?)",
                )
                .bind(id)
                .bind(uid)
                .fetch_one(&mut *c)
                .await?
            {
                let live_ver: Option<i64> = sqlx::query_scalar(
                    "SELECT control_version FROM accounts WHERE remote_id=? AND team_id=? AND deleted_at IS NULL",
                )
                .bind(id)
                .bind(team)
                .fetch_optional(&mut *c)
                .await?;
                if live_ver == Some(version) {
                    tx.commit().await?;
                    return Ok(StatusCode::NO_CONTENT);
                }
            }
            if sqlx::query("UPDATE accounts SET control_version=control_version+1 WHERE remote_id=? AND team_id=? AND control_version=? AND deleted_at IS NULL")
     .bind(id).bind(team).bind(version).execute(&mut *c).await?.rows_affected()!=1{return Err(ApiError::conflict("归属或权限已变化，请刷新后重试。"))}
            match a.kind.as_str() {
                "claim" => {
                    sqlx::query("INSERT OR IGNORE INTO account_claims VALUES(?,?,?)")
                        .bind(id)
                        .bind(uid)
                        .bind(now)
                        .execute(&mut *c)
                        .await?;
                }
                "withdraw" => {
                    sqlx::query("DELETE FROM account_claims WHERE account_id=? AND user_id=?")
                        .bind(id)
                        .bind(uid)
                        .execute(&mut *c)
                        .await?;
                }
                "assign" => {
                    if !a.target.is_empty() {
                        member(c, team, &a.target).await?;
                    }
                    sqlx::query("UPDATE accounts SET assignee=nullif(?,'') WHERE remote_id=?")
                        .bind(&a.target)
                        .bind(id)
                        .execute(&mut *c)
                        .await?;
                    sqlx::query("DELETE FROM account_claims WHERE account_id=?")
                        .bind(id)
                        .execute(&mut *c)
                        .await?;
                }
                "maintenance" => {
                    sqlx::query("UPDATE accounts SET maintenance=? WHERE remote_id=?")
                        .bind(a.value == "on")
                        .bind(id)
                        .execute(&mut *c)
                        .await?;
                }
                "tag" => {
                    let trimmed = a.value.trim();
                    if trimmed.chars().count() > 5 || trimmed.chars().any(char::is_control) {
                        return Err(ApiError::bad_request("团队标记最多 5 个字。"));
                    }
                    sqlx::query("UPDATE accounts SET team_tag=nullif(?,'') WHERE remote_id=?")
                        .bind(trimmed)
                        .bind(id)
                        .execute(&mut *c)
                        .await?;
                }
                "status" => {
                    let status_val = a.value.trim();
                    let plan: String = sqlx::query_scalar(
                        "SELECT plan FROM accounts WHERE remote_id=? AND team_id=? AND deleted_at IS NULL",
                    )
                    .bind(id)
                    .bind(team)
                    .fetch_optional(&mut *c)
                    .await?
                    .unwrap_or_else(|| "unknown".into());
                    let prev_state_row: Option<String> = sqlx::query_scalar(
                        "SELECT state FROM observations
                         WHERE account_id=? AND team_id=? ORDER BY observed_at DESC, id DESC LIMIT 1",
                    )
                    .bind(id)
                    .bind(team)
                    .fetch_optional(&mut *c)
                    .await?;
                    let prev_quota: Option<(Option<String>, Option<i64>)> = sqlx::query_as(
                        "SELECT quota_json, online_verified_at FROM observations
                         WHERE account_id=? AND team_id=? AND quota_json IS NOT NULL
                         ORDER BY online_verified_at DESC, id DESC LIMIT 1",
                    )
                    .bind(id)
                    .bind(team)
                    .fetch_optional(&mut *c)
                    .await?;
                    let prev_state = prev_state_row
                        .as_deref()
                        .filter(|s| {
                            matches!(
                                *s,
                                "connected" | "reauth" | "unreachable" | "identityMismatch"
                            )
                        })
                        .unwrap_or("connected");
                    let (availability, obs_state) = match status_val {
                        "available" => ("available", "connected"),
                        "reauth" => ("available", "reauth"),
                        "unavailable" => ("unavailable", prev_state),
                        "unchecked" => ("unchecked", "connected"),
                        _ => return Err(ApiError::bad_request("无效的团队状态。")),
                    };
                    let quota_json = prev_quota.as_ref().and_then(|(q, _)| q.clone());
                    let verified_at = prev_quota.as_ref().and_then(|(_, v)| *v);
                    let max_observed: Option<i64> = sqlx::query_scalar(
                        "SELECT MAX(observed_at) FROM observations WHERE account_id = ?1",
                    )
                    .bind(id)
                    .fetch_one(&mut *c)
                    .await?;
                    let obs_at = now
                        .max(max_observed.unwrap_or(now))
                        .min(account_desk_protocol::MAX_TIMESTAMP);
                    sqlx::query(
                        "INSERT INTO observations
                         (account_id, team_id, user_id, observed_at, plan, availability, state, quota_json, online_verified_at, received_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    )
                    .bind(id)
                    .bind(team)
                    .bind(uid)
                    .bind(obs_at)
                    .bind(&plan)
                    .bind(availability)
                    .bind(obs_state)
                    .bind(&quota_json)
                    .bind(verified_at)
                    .bind(now)
                    .execute(&mut *c)
                    .await?;
                    let quota = quota_json
                        .as_deref()
                        .and_then(|raw| serde_json::from_str::<Quota>(raw).ok());
                    let obs_view = ObservationView {
                        observed_at: obs_at,
                        plan,
                        availability: availability.to_owned(),
                        state: obs_state.to_owned(),
                        quota,
                        online_verified_at: verified_at,
                        source_user: user.name.clone(),
                    };
                    let payload = json!({
                        "accountId": id,
                        "observation": obs_view,
                    });
                    sqlx::query(
                        "INSERT INTO events (team_id, kind, account_id, payload_json, created_at)
                         VALUES (?1, 'observation.updated', ?2, ?3, ?4)",
                    )
                    .bind(team)
                    .bind(id)
                    .bind(payload.to_string())
                    .bind(now)
                    .execute(&mut *c)
                    .await?;
                    log_action = Some(format!("status.{status_val}"));
                    also_events = true;
                }
                "access" => {
                    let who = member(c, team, &a.target).await?;
                    let n = a
                        .value
                        .parse::<i64>()
                        .map_err(|_| ApiError::bad_request("无效权限"))?;
                    let max = match who.as_str() {
                        "viewer" => 1,
                        "operator" => 2,
                        "member" => 5,
                        _ => return Err(ApiError::forbidden()),
                    };
                    if !(0..=max).contains(&n) {
                        return Err(ApiError::forbidden());
                    }
                    sqlx::query("INSERT OR REPLACE INTO account_access(account_id,user_id,level) VALUES(?,?,?)").bind(id).bind(&a.target).bind(n).execute(&mut *c).await?;
                }
                _ => return Err(ApiError::forbidden()),
            }
        }
        _ => return Err(ApiError::bad_request("未知操作")),
    }
    if hint != Change::Usage {
        let action = log_action.unwrap_or_else(|| match a.kind.as_str() {
            "assign" => format!("assign.{}", a.target),
            "access" => format!("access.{}.{}", a.target, a.value),
            "maintenance" => format!("maintenance.{}", if a.value == "on" { "on" } else { "off" }),
            "tag" => {
                let trimmed = a.value.trim();
                if trimmed.is_empty() {
                    "tag.clear".into()
                } else {
                    format!("tag.set.{trimmed}")
                }
            }
            "status" => format!("status.{}", a.value.trim()),
            _ => a.kind.clone(),
        });
        sqlx::query(
            "INSERT INTO admin_log(team_id,action,actor,target,created_at) VALUES(?,?,?,?,?)",
        )
        .bind(team)
        .bind(action)
        .bind(uid)
        .bind(subject)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    if notify {
        s.publish(team, hint);
        if also_events {
            s.publish(team, Change::Events);
        }
    }
    Ok(StatusCode::NO_CONTENT)
}
