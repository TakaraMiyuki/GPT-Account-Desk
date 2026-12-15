use crate::{
    auth::AuthUser,
    error::ApiError,
    state::{AppState, Change},
};
use account_desk_protocol::{now_seconds, AccountView, EventView};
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
    let members=sqlx::query("SELECT u.id,u.name,u.role,max(d.last_seen) seen,count(d.id) n FROM users u LEFT JOIN devices d ON d.user_id=u.id AND d.revoked_at IS NULL WHERE u.team_id=? AND u.disabled=0 GROUP BY u.id ORDER BY u.created_at,u.id")
 .bind(&user.team_id).fetch_all(&mut *tx).await?.into_iter().map(|r|json!({"id":r.get::<String,_>("id"),"name":r.get::<String,_>("name"),"role":r.get::<String,_>("role"),"seen":r.get::<Option<i64>,_>("seen"),"devices":r.get::<i64,_>("n")})).collect::<Vec<_>>();
    let devices=sqlx::query("SELECT d.id,d.user_id,d.label,d.last_seen FROM devices d JOIN users u ON d.user_id=u.id WHERE u.team_id=? AND (u.id=? OR ?) AND d.revoked_at IS NULL AND u.disabled=0")
 .bind(&user.team_id).bind(&user.id).bind(user.can_manage()).fetch_all(&mut *tx).await?.into_iter().map(|r|json!({"id":r.get::<String,_>("id"),"userId":r.get::<String,_>("user_id"),"label":r.get::<String,_>("label"),"seen":r.get::<Option<i64>,_>("last_seen")})).collect::<Vec<_>>();
    let activity=sqlx::query("SELECT d.user_id,d.id,a.account_id,a.verified_at,a.uncertain,d.last_seen FROM device_activity a JOIN devices d ON d.id=a.device_id JOIN effective_access e ON e.remote_id=a.account_id AND e.user_id=? WHERE e.team_id=? AND e.level>0 AND d.revoked_at IS NULL")
 .bind(&user.id).bind(&user.team_id).fetch_all(&mut *tx).await?.into_iter().map(|r|json!({"userId":r.get::<String,_>("user_id"),"mine":r.get::<String,_>("id")==user.device_id,"accountId":r.get::<String,_>("account_id"),"at":r.get::<i64,_>("verified_at"),"uncertain":r.get::<bool,_>("uncertain"),"seen":r.get::<Option<i64>,_>("last_seen")})).collect::<Vec<_>>();
    let mut directory = serde_json::Map::new();
    for r in sqlx::query("SELECT a.remote_id,a.team_number,a.owner_user_id,a.assignee,a.maintenance,a.control_version,e.level,
   (SELECT json_group_array(user_id) FROM account_claims WHERE account_id=a.remote_id) claims,
   (SELECT json_group_object(user_id,level) FROM account_access WHERE account_id=a.remote_id) grants
   FROM accounts a JOIN effective_access e ON e.remote_id=a.remote_id AND e.user_id=? WHERE e.team_id=? AND e.level>0 AND a.deleted_at IS NULL ORDER BY a.team_number")
 .bind(&user.id).bind(&user.team_id).fetch_all(&mut *tx).await?{
   let grants=if user.can_manage(){serde_json::from_str::<Value>(r.get("grants")).unwrap_or(json!({}))}else{json!({})};
   directory.insert(r.get("remote_id"),json!({"number":r.get::<i64,_>("team_number"),"author":r.get::<String,_>("owner_user_id"),"assignee":r.get::<Option<String>,_>("assignee"),"maintenance":r.get::<bool,_>("maintenance"),"version":r.get::<i64,_>("control_version"),"level":r.get::<i64,_>("level"),"claims":serde_json::from_str::<Value>(r.get("claims")).unwrap_or(json!([])),"grants":grants}));
 }
    let mut audit = Vec::new();
    if user.can_manage() {
        for r in sqlx::query("SELECT id,action,actor,target,created_at FROM admin_log WHERE team_id=? ORDER BY id DESC LIMIT 30").bind(&user.team_id).fetch_all(&mut *tx).await?{
   audit.push(json!({"id":r.get::<i64,_>("id"),"action":r.get::<String,_>("action"),"actor":r.get::<String,_>("actor"),"target":r.get::<String,_>("target"),"at":r.get::<i64,_>("created_at")}));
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
        json!({"device":user.device_id,"members":members,"devices":devices,"activity":activity,"directory":directory,"audit":audit,"cursor":cursor,"time":now,"verified":verified}),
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
    let mut tx = s.pool.begin_with("BEGIN IMMEDIATE").await?;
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
    let mut notify = true;
    let role = &user.role;
    let id = &a.account_id;
    let level=sqlx::query_scalar::<_,i64>("SELECT e.level FROM effective_access e JOIN accounts a ON a.remote_id=e.remote_id WHERE e.team_id=? AND e.user_id=? AND e.remote_id=? AND a.deleted_at IS NULL").bind(team).bind(uid).bind(id).fetch_optional(&mut *c).await?.unwrap_or_default();
    match a.kind.as_str() {
        "intent" | "cancel" | "login" | "uncertain" | "logout" => {
            if role == "viewer" || (!id.is_empty() && level < 2) || a.attempt.len() > 64 {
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
            let old = member(c, team, &subject).await?;
            if a.kind != "leave" && role != "owner" && matches!(old.as_str(), "owner" | "admin") {
                return Err(ApiError::forbidden());
            }
            if old=="owner" && !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM users WHERE team_id=? AND role='owner' AND disabled=0 AND id<>?)").bind(team).bind(&subject).fetch_one(&mut *c).await?{return Err(ApiError::conflict("最后一名所有者请先移交权限。"))}
            if a.kind == "role" {
                if !matches!(a.value.as_str(), "viewer" | "operator" | "member")
                    && !(role == "owner" && matches!(a.value.as_str(), "admin" | "owner"))
                {
                    return Err(ApiError::forbidden());
                }
                sqlx::query("UPDATE users SET role=? WHERE id=?")
                    .bind(&a.value)
                    .bind(&subject)
                    .execute(&mut *c)
                    .await?;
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
            }
        }
        "revoke" => {
            let target: String =
                sqlx::query_scalar("SELECT user_id FROM devices WHERE id=? AND revoked_at IS NULL")
                    .bind(&subject)
                    .fetch_optional(&mut *c)
                    .await?
                    .ok_or_else(ApiError::forbidden)?;
            let old = member(c, team, &target).await?;
            if subject == user.device_id
                || (target != *uid
                    && (!manage || old == "owner" || (old == "admin" && role != "owner")))
            {
                return Err(ApiError::forbidden());
            }
            sqlx::query("UPDATE devices SET revoked_at=? WHERE id=?")
                .bind(now)
                .bind(&subject)
                .execute(&mut *c)
                .await?;
        }
        "claim" | "withdraw" | "assign" | "access" | "maintenance" => {
            if level < 2 {
                return Err(ApiError::forbidden());
            }
            subject.clone_from(id);
            if sqlx::query("UPDATE accounts SET control_version=control_version+1 WHERE remote_id=? AND team_id=? AND control_version=? AND deleted_at IS NULL")
     .bind(id).bind(team).bind(a.version).execute(&mut *c).await?.rows_affected()!=1{return Err(ApiError::conflict("归属或权限已变化，请刷新后重试。"))}
            match a.kind.as_str() {
                "claim" => {
                    sqlx::query("INSERT INTO account_claims VALUES(?,?,?)")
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
                "assign" if manage => {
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
                "maintenance" if level >= 4 => {
                    sqlx::query("UPDATE accounts SET maintenance=? WHERE remote_id=?")
                        .bind(a.value == "on")
                        .bind(id)
                        .execute(&mut *c)
                        .await?;
                }
                "access" if manage => {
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
        let action = match a.kind.as_str() {
            "assign" => format!("assign.{}", a.target),
            "access" => format!("access.{}.{}", a.target, a.value),
            "maintenance" => format!("maintenance.{}", if a.value == "on" { "on" } else { "off" }),
            _ => a.kind.clone(),
        };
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
    }
    Ok(StatusCode::NO_CONTENT)
}
