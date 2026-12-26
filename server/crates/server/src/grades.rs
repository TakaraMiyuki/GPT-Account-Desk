//! Authoritative, team-scoped permissions for the member workspace.
use crate::{
    auth::AuthUser,
    error::ApiError,
    state::{AppState, Change},
};
use account_desk_protocol::{
    now_seconds, validate_identity_key, validate_label, validate_plan, validate_quota,
    validate_remote_id, Quota,
};
use axum::{extract::State, http::StatusCode, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Row, SqliteConnection, SqlitePool};

pub async fn enabled(pool: &SqlitePool, team: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM grade_teams WHERE team_id=?)")
        .bind(team)
        .fetch_one(pool)
        .await
}

fn cap(grade: i64) -> Option<i64> {
    match grade {
        2 => Some(1),
        3 => Some(3),
        4 => Some(5),
        _ => None,
    }
}
fn valid_grade(grade: i64) -> bool {
    matches!(grade, 0 | 2 | 3 | 4 | 6 | 7)
}

pub async fn snapshot(pool: &SqlitePool, user: &AuthUser) -> Result<Option<Value>, ApiError> {
    if !enabled(pool, &user.team_id).await? {
        return Ok(None);
    }
    let now = now_seconds();
    let team = &user.team_id;
    let uid = &user.id;
    let mut tx = pool.begin().await?;
    let (grade,end):(i64,Option<i64>)=sqlx::query_as("SELECT grade,contract_end FROM users u JOIN devices d ON d.user_id=u.id WHERE u.id=? AND u.team_id=? AND u.disabled=0 AND d.id=? AND d.revoked_at IS NULL")
 .bind(uid).bind(team).bind(&user.device_id).fetch_optional(&mut *tx).await?.ok_or_else(ApiError::unauthorized)?;
    let active = end.is_none_or(|t| t > now);
    let all = active && grade >= 6;
    let admin = active && grade >= 7;
    let mut me = Value::Null;
    let mut members = Vec::new();
    for r in sqlx::query("SELECT u.*,
  (SELECT sum(p.micros) FROM grade_performance p JOIN devices d ON d.id=p.device WHERE d.user_id=u.id) cost,
  (SELECT max(p.reported_at) FROM grade_performance p JOIN devices d ON d.id=p.device WHERE d.user_id=u.id) reported,
  (SELECT count(*) FROM grade_resources a WHERE a.team_id=u.team_id AND a.holder=u.id AND a.archived=0 AND a.unavailable=0) held,
  (SELECT count(*) FROM grade_resources a WHERE a.team_id=u.team_id AND a.holder=u.id) lifetime
  FROM users u WHERE u.team_id=? AND u.disabled=0 AND (u.id=? OR ?) ORDER BY u.badge")
 .bind(team).bind(uid).bind(all).fetch_all(&mut *tx).await?{
  let id:String=r.get("id");
  let g:i64=r.get("grade");
  let mut card=json!({"id":id,"name":r.get::<String,_>("name"),"grade":g,"number":r.get::<i64,_>("badge"),
    "joined":r.get::<i64,_>("created_at"),"end":r.get::<Option<i64>,_>("contract_end"),"cap":cap(g),
    "micros":r.get::<Option<i64>,_>("cost"),"reported":r.get::<Option<i64>,_>("reported"),
    "held":r.get::<i64,_>("held"),"lifetime":r.get::<i64,_>("lifetime")});
  if admin || &id==uid{
   card["requestGrade"]=json!(r.get::<Option<i64>,_>("request_grade"));
   card["requestResource"]=json!(r.get::<bool,_>("request_resource"));
  }
  if &id==uid{me=card.clone()}
  members.push(card);
 }
    let mut resources = Vec::new();
    if active {
        for r in sqlx::query("SELECT a.*,
   (SELECT json_group_array(source_id) FROM grade_sources s WHERE s.resource=a.id AND s.provider=?1) sources,
   (SELECT json_group_array(applicant) FROM grade_claims c WHERE c.resource=a.id AND (?4 OR c.applicant=?1)) claims
   FROM grade_resources a WHERE a.team_id=?2 AND a.archived=0 AND (?3 OR a.holder=?1) ORDER BY a.number")
   .bind(uid).bind(team).bind(all).bind(admin).fetch_all(&mut *tx).await?{
   let mut row=json!({"id":r.get::<String,_>("id"),"label":r.get::<String,_>("label"),"number":r.get::<i64,_>("number"),
   "plan":r.get::<String,_>("plan"),"version":r.get::<i64,_>("version"),"fingerprint":r.get::<String,_>("fingerprint"),
   "unavailable":r.get::<bool,_>("unavailable"),"issuedAt":r.get::<Option<i64>,_>("issued_at"),
   "observedAt":r.get::<Option<i64>,_>("observed_at"),
   "quota":r.get::<Option<String>,_>("quota").and_then(|q|serde_json::from_str::<Quota>(&q).ok()),
   "sources":serde_json::from_str::<Value>(r.get("sources")).unwrap_or(json!([]))});
   if all{
    row["pending"]=json!(r.get::<bool,_>("pending"));
    row["holder"]=json!(r.get::<Option<String>,_>("holder"));
    row["steward"]=json!(r.get::<Option<String>,_>("steward"));
    row["claims"]=serde_json::from_str(r.get("claims")).unwrap_or(json!([]));
    row["observedBy"]=json!(r.get::<Option<String>,_>("observed_by"));
   }
   resources.push(row);
  }
    }
    // If a contributor has been demoted, return only their own opaque source
    // handles for withdrawal. They cannot read a pool record via this list.
    let contributions: Vec<String> = if active && !all {
        sqlx::query_scalar("SELECT s.source_id FROM grade_sources s JOIN grade_resources r ON r.id=s.resource WHERE r.team_id=? AND s.provider=? AND r.archived=0")
            .bind(team).bind(uid).fetch_all(&mut *tx).await?
    } else {
        Vec::new()
    };
    tx.commit().await?;
    Ok(Some(
        json!({"grades":1,"contributions":contributions,"me":me,"members":members,"resources":resources,"active":active,"time":now,"device":user.device_id}),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Action {
    kind: String,
    #[serde(default)]
    target: String,
    #[serde(default)]
    resource: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    fingerprint: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    plan: String,
    value: Option<i64>,
    version: Option<i64>,
    micros: Option<i64>,
    quota: Option<Quota>,
}

async fn member(
    c: &mut SqliteConnection,
    team: &str,
    id: &str,
    allow_expired: bool,
) -> Result<i64, ApiError> {
    sqlx::query_scalar("SELECT grade FROM users WHERE team_id=? AND id=? AND disabled=0 AND (? OR contract_end IS NULL OR contract_end>?)")
 .bind(team).bind(id).bind(allow_expired).bind(now_seconds()).fetch_optional(c).await?.ok_or_else(ApiError::forbidden)
}

async fn publish(c: &mut SqliteConnection, u: &AuthUser, a: &Action) -> Result<(), ApiError> {
    validate_identity_key(&a.fingerprint).map_err(ApiError::bad_request)?;
    validate_remote_id(&a.source).map_err(ApiError::bad_request)?;
    let label = validate_label(&a.label).map_err(ApiError::bad_request)?;
    let plan = validate_plan(&a.plan).map_err(ApiError::bad_request)?;
    if !label.contains("***") {
        return Err(ApiError::bad_request("请使用掩码标签"));
    }
    let existing_source: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT r.team_id,r.fingerprint,r.archived FROM grade_sources s JOIN grade_resources r ON r.id=s.resource WHERE s.provider=? AND s.source_id=?",
    )
    .bind(&u.id)
    .bind(&a.source)
    .fetch_optional(&mut *c)
    .await?;
    if let Some((src_team, src_fp, src_archived)) = existing_source {
        if src_team == u.team_id && src_fp == a.fingerprint && !src_archived {
            // Idempotent retry of the exact same active publish.
            return Ok(());
        }
        return Err(ApiError::conflict("此来源已共享，请先取消原共享。"));
    }
    let existing: Option<(String, bool)> =
        sqlx::query_as("SELECT id,archived FROM grade_resources WHERE team_id=? AND fingerprint=?")
            .bind(&u.team_id)
            .bind(&a.fingerprint)
            .fetch_optional(&mut *c)
            .await?;
    let id = if let Some((id, archived)) = existing {
        // Re-publishing never forgets a previous assignment or clears a manual hold.
        sqlx::query("UPDATE grade_resources SET unavailable=CASE WHEN archived=1 AND holder IS NOT NULL THEN 1 ELSE unavailable END,archived=0,pending=?,steward=?,version=version+1 WHERE id=?")
  .bind(!archived).bind(archived.then_some(&u.id)).bind(&id).execute(&mut *c).await?;
        id
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        let preferred = a.value.unwrap_or(0);
        let number:i64=sqlx::query_scalar("SELECT CASE WHEN ?1 BETWEEN 1 AND 999999 AND NOT EXISTS(SELECT 1 FROM grade_resources WHERE team_id=?2 AND number=?1) THEN ?1 ELSE coalesce(max(number),0)+1 END FROM grade_resources WHERE team_id=?2")
  .bind(preferred).bind(&u.team_id).fetch_one(&mut *c).await?;
        sqlx::query("INSERT INTO grade_resources(id,team_id,fingerprint,label,plan,number,steward) VALUES(?,?,?,?,?,?,?)")
  .bind(&id).bind(&u.team_id).bind(&a.fingerprint).bind(label).bind(plan).bind(number).bind(&u.id).execute(&mut *c).await?;
        id
    };
    if sqlx::query("INSERT OR IGNORE INTO grade_sources VALUES(?,?,?)")
        .bind(&id)
        .bind(&u.id)
        .bind(&a.source)
        .execute(c)
        .await?
        .rows_affected()
        != 1
    {
        return Err(ApiError::conflict("此条记录已经发布。"));
    }
    Ok(())
}

async fn withdraw(
    c: &mut SqliteConnection,
    id: &str,
    uid: &str,
    source: &str,
) -> Result<(), ApiError> {
    let result =
        sqlx::query("DELETE FROM grade_sources WHERE resource=? AND provider=? AND source_id=?")
            .bind(id)
            .bind(uid)
            .bind(source)
            .execute(&mut *c)
            .await?;
    if result.rows_affected() != 1 {
        return Err(ApiError::forbidden());
    }
    sqlx::query("UPDATE grade_resources SET archived=NOT EXISTS(SELECT 1 FROM grade_sources WHERE resource=?),pending=CASE WHEN steward=? THEN 1 ELSE pending END,steward=nullif(steward,?) WHERE id=?")
        .bind(id).bind(uid).bind(uid).bind(id).execute(&mut *c).await?;
    sqlx::query("DELETE FROM grade_claims WHERE resource=? AND (applicant=? OR NOT EXISTS(SELECT 1 FROM grade_sources WHERE resource=?))")
        .bind(id).bind(uid).bind(id).execute(&mut *c).await?;
    Ok(())
}

async fn issue(c: &mut SqliteConnection, team: &str, a: &Action) -> Result<(), ApiError> {
    let g = member(c, team, &a.target, false).await?;
    if g >= 6 {
        return Err(ApiError::bad_request("专员及以上已拥有目录访问权。"));
    }
    if let Some(limit) = cap(g) {
        let count:i64=sqlx::query_scalar("SELECT count(*) FROM grade_resources WHERE team_id=? AND holder=? AND unavailable=0 AND archived=0")
   .bind(team).bind(&a.target).fetch_one(&mut *c).await?;
        if count >= limit {
            return Err(ApiError::conflict("成员持有数量已达上限。"));
        }
    }
    if sqlx::query("UPDATE grade_resources SET holder=?,issued_at=? WHERE id=? AND holder IS NULL AND unavailable=0 AND pending=0")
 .bind(&a.target).bind(now_seconds()).bind(&a.resource).execute(&mut *c).await?.rows_affected()!=1{return Err(ApiError::conflict("已发放、停用或待认领的记录不能发放。"))}
    sqlx::query("UPDATE users SET request_resource=0 WHERE id=?")
        .bind(&a.target)
        .execute(c)
        .await?;
    Ok(())
}

pub async fn act(
    u: AuthUser,
    State(s): State<AppState>,
    Json(a): Json<Action>,
) -> Result<StatusCode, ApiError> {
    let mut tx = crate::db::begin_immediate(&s.pool).await?;
    let c = &mut *tx;
    let now = now_seconds();
    let team = &u.team_id;
    let uid = &u.id;
    let id = &a.resource;
    let kind = a.kind.as_str();
    let value = || a.value.ok_or_else(|| ApiError::bad_request("缺少参数"));
    let (role,managed):(String,bool)=sqlx::query_as("SELECT u.role,EXISTS(SELECT 1 FROM grade_teams g WHERE g.team_id=u.team_id) FROM users u JOIN devices d ON d.user_id=u.id WHERE u.id=? AND u.team_id=? AND u.disabled=0 AND d.id=? AND d.revoked_at IS NULL")
 .bind(uid).bind(team).bind(&u.device_id).fetch_optional(&mut *c).await?.ok_or_else(ApiError::unauthorized)?;
    if !managed {
        if role != "owner" || kind != "activate" {
            return Err(ApiError::forbidden());
        }
        sqlx::query("INSERT INTO grade_teams VALUES(?,?,?)")
            .bind(team)
            .bind(uid)
            .bind(now)
            .execute(&mut *c)
            .await?;
        sqlx::query("UPDATE users SET grade=CASE WHEN id=? THEN 8 WHEN role IN ('owner','admin') THEN 7 ELSE 0 END,role=CASE WHEN id=? THEN 'owner' WHEN role IN ('owner','admin') THEN 'admin' ELSE 'member' END WHERE team_id=? AND disabled=0")
   .bind(uid).bind(uid).bind(team).execute(&mut *c).await?;
        sqlx::query("UPDATE team_invites SET revoked_at=? WHERE team_id=? AND revoked_at IS NULL")
            .bind(now)
            .bind(team)
            .execute(&mut *c)
            .await?;
    } else {
        let grade = member(c, team, uid, kind == "leave").await?;
        let admin = grade >= 7;
        match kind {
            "activate" if grade == 8 => {}
            "publish" if grade >= 6 => publish(c, &u, &a).await?,
            "withdrawOwn" => {
                if let Some(resource) = sqlx::query_scalar::<_, String>("SELECT s.resource FROM grade_sources s JOIN grade_resources r ON s.resource=r.id WHERE s.provider=? AND s.source_id=? AND r.team_id=? AND r.archived=0")
                    .bind(uid).bind(&a.source).bind(team).fetch_optional(&mut *c).await? {
                    withdraw(c, &resource, uid, &a.source).await?;
                    sqlx::query("UPDATE grade_resources SET version=version+1 WHERE id=?")
                        .bind(resource)
                        .execute(&mut *c)
                        .await?;
                }
            }
            "requestGrade" => {
                let n = value()?;
                if n != 0 && (!valid_grade(n) || n <= grade) {
                    return Err(ApiError::bad_request("请选择更高职级"));
                }
                sqlx::query("UPDATE users SET request_grade=nullif(?,0) WHERE id=?")
                    .bind(n)
                    .bind(uid)
                    .execute(&mut *c)
                    .await?;
            }
            "requestResource" if grade < 6 => {
                sqlx::query("UPDATE users SET request_resource=? WHERE id=?")
                    .bind(value()? == 1)
                    .bind(uid)
                    .execute(&mut *c)
                    .await?;
            }
            "grade" | "contract" | "remove" | "declineGrade" | "declineResource" | "leave" => {
                let subject = if kind == "leave" { uid } else { &a.target };
                if kind == "remove" {
                    if !admin || subject == uid {
                        return Err(ApiError::forbidden());
                    }
                    let target: Option<(i64, bool)> = sqlx::query_as(
                        "SELECT grade,disabled FROM users WHERE team_id=? AND id=?",
                    )
                    .bind(team)
                    .bind(subject)
                    .fetch_optional(&mut *c)
                    .await?;
                    match target {
                        Some((8, _)) | None => return Err(ApiError::forbidden()),
                        Some((_, true)) => {
                            // Already disabled concurrently or on retry: idempotent success.
                            tx.commit().await?;
                            return Ok(StatusCode::NO_CONTENT);
                        }
                        Some((_, false)) => {}
                    }
                }
                let old = member(c, team, subject, true).await?;
                if old == 8 || (kind != "leave" && (!admin || subject == uid)) {
                    return Err(ApiError::forbidden());
                }
                match kind {
                    "grade" => {
                        let g = value()?;
                        if !valid_grade(g) {
                            return Err(ApiError::bad_request("职级无效"));
                        }
                        sqlx::query("UPDATE users SET grade=?,role=?,request_grade=NULL,request_resource=CASE WHEN ?>=6 THEN 0 ELSE request_resource END WHERE id=?")
      .bind(g).bind(if g==7{"admin"}else{"member"}).bind(g).bind(subject).execute(&mut *c).await?;
                    }
                    "contract" => {
                        let end = value()?;
                        if !(0..=253402300799).contains(&end) {
                            return Err(ApiError::bad_request("合同日期无效"));
                        }
                        sqlx::query("UPDATE users SET contract_end=nullif(?,0) WHERE id=?")
                            .bind(end)
                            .bind(subject)
                            .execute(&mut *c)
                            .await?;
                        if end != 0 && end <= now {
                            sqlx::query("UPDATE team_invites SET revoked_at=? WHERE creator=? AND revoked_at IS NULL").bind(now).bind(subject).execute(&mut *c).await?;
                        } else if end > now {
                            sqlx::query("UPDATE team_invites SET expires_at=? WHERE creator=? AND revoked_at IS NULL AND expires_at>?")
                                .bind(end).bind(subject).bind(end).execute(&mut *c).await?;
                        }
                    }
                    "declineGrade" => {
                        sqlx::query("UPDATE users SET request_grade=NULL WHERE id=?")
                            .bind(subject)
                            .execute(&mut *c)
                            .await?;
                    }
                    "declineResource" => {
                        sqlx::query("UPDATE users SET request_resource=0 WHERE id=?")
                            .bind(subject)
                            .execute(&mut *c)
                            .await?;
                    }
                    _ => {
                        sqlx::query("UPDATE users SET disabled=1 WHERE id=?")
                            .bind(subject)
                            .execute(&mut *c)
                            .await?;
                        sqlx::query("UPDATE devices SET revoked_at=? WHERE user_id=? AND revoked_at IS NULL").bind(now).bind(subject).execute(&mut *c).await?;
                        sqlx::query("DELETE FROM grade_sources WHERE provider=?")
                            .bind(subject)
                            .execute(&mut *c)
                            .await?;
                        sqlx::query("UPDATE grade_resources SET archived=1,version=version+1 WHERE team_id=? AND archived=0 AND NOT EXISTS(SELECT 1 FROM grade_sources s WHERE s.resource=grade_resources.id)").bind(team).execute(&mut *c).await?;
                    }
                }
                if matches!(kind, "leave" | "remove") || (kind == "grade" && value()? < 6) {
                    sqlx::query("UPDATE grade_resources SET pending=1,steward=NULL,version=version+1 WHERE team_id=? AND steward=?").bind(team).bind(subject).execute(&mut *c).await?;
                    sqlx::query("DELETE FROM grade_claims WHERE applicant=?")
                        .bind(subject)
                        .execute(&mut *c)
                        .await?;
                }
            }
            "check" => {
                if let Some(micros) = a.micros {
                    if !(0..=1_000_000_000_000_000).contains(&micros) {
                        return Err(ApiError::bad_request("绩效金额无效"));
                    }
                    sqlx::query("INSERT INTO grade_performance VALUES(?,?,?) ON CONFLICT(device) DO UPDATE SET micros=max(micros,excluded.micros),reported_at=excluded.reported_at")
    .bind(&u.device_id).bind(micros).bind(now).execute(&mut *c).await?;
                }
                if !id.is_empty() {
                    let quota = a
                        .quota
                        .as_ref()
                        .ok_or_else(|| ApiError::bad_request("缺少核验额度"))?;
                    validate_quota(quota).map_err(ApiError::bad_request)?;
                    let row: Option<(bool, bool, bool)> = sqlx::query_as(
                        "SELECT archived,unavailable,(holder=? OR ?) FROM grade_resources WHERE id=? AND team_id=?",
                    )
                    .bind(uid)
                    .bind(grade >= 6)
                    .bind(id)
                    .bind(team)
                    .fetch_optional(&mut *c)
                    .await?;
                    let Some((archived, unavailable, allowed)) = row else {
                        return Err(ApiError::forbidden());
                    };
                    if !allowed {
                        return Err(ApiError::forbidden());
                    }
                    if !archived && !unavailable {
                        sqlx::query("UPDATE grade_resources SET quota=?,observed_at=?,observed_by=? WHERE id=? AND team_id=?")
                            .bind(json!(quota).to_string())
                            .bind(now)
                            .bind(uid)
                            .bind(id)
                            .bind(team)
                            .execute(&mut *c)
                            .await?;
                    }
                }
            }
            "issue" | "number" | "availability" | "claim" | "assign" | "withdraw" | "archive" => {
                if !admin
                    && kind != "withdraw"
                    && !(grade == 6 && matches!(kind, "claim" | "archive"))
                {
                    return Err(ApiError::forbidden());
                }
                if sqlx::query("UPDATE grade_resources SET version=version+1 WHERE id=? AND team_id=? AND version=? AND archived=0")
   .bind(id).bind(team).bind(a.version).execute(&mut *c).await?.rows_affected()!=1{return Err(ApiError::conflict("目录已更新，请刷新后重试。"))}
                match kind{
   "issue"=>issue(c,team,&a).await?,
   "number"=>{
    let n=value()?;
    if !(1..=999999).contains(&n){return Err(ApiError::bad_request("编号无效"))}
    if sqlx::query("UPDATE OR IGNORE grade_resources SET number=? WHERE id=?").bind(n).bind(id).execute(&mut *c).await?.rows_affected()!=1{return Err(ApiError::conflict("该团队编号已占用。"))}
   }
   "availability"=>{
    if value()?==1 {
     let exceeds:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM grade_resources r JOIN users u ON u.id=r.holder WHERE r.id=? AND r.unavailable=1 AND (SELECT count(*) FROM grade_resources x WHERE x.holder=r.holder AND x.archived=0 AND x.unavailable=0)>=CASE u.grade WHEN 2 THEN 1 WHEN 3 THEN 3 WHEN 4 THEN 5 ELSE 2147483647 END)").bind(id).fetch_one(&mut *c).await?;
     if exceeds{return Err(ApiError::conflict("原持有人的席位已满，暂不能恢复。"))}
    }
    sqlx::query("UPDATE grade_resources SET unavailable=?,quota=NULL,observed_at=NULL,observed_by=NULL WHERE id=?").bind(value()?!=1).bind(id).execute(&mut *c).await?;
   }
   "claim"=>{
    if sqlx::query("INSERT OR IGNORE INTO grade_claims SELECT id,? FROM grade_resources WHERE id=? AND pending=1").bind(uid).bind(id).execute(&mut *c).await?.rows_affected()!=1{return Err(ApiError::conflict("已申请或无需认领。"))}
   }
   "assign"=>{
    if member(c,team,&a.target,false).await?<6{return Err(ApiError::forbidden())}
    sqlx::query("UPDATE grade_resources SET steward=?,pending=0 WHERE id=?").bind(&a.target).bind(id).execute(&mut *c).await?;
    sqlx::query("DELETE FROM grade_claims WHERE resource=?").bind(id).execute(&mut *c).await?;
   }
   "withdraw"=>withdraw(c,id,uid,&a.source).await?,
   _=>{
    if sqlx::query("UPDATE grade_resources SET archived=1 WHERE id=? AND (steward=? OR ?)").bind(id).bind(uid).bind(admin).execute(&mut *c).await?.rows_affected()!=1{return Err(ApiError::forbidden())}
    sqlx::query("DELETE FROM grade_sources WHERE resource=?").bind(id).execute(&mut *c).await?;
    sqlx::query("DELETE FROM grade_claims WHERE resource=?").bind(id).execute(&mut *c).await?;
   }
  }
            }
            _ => return Err(ApiError::forbidden()),
        }
    }
    if kind != "check" {
        sqlx::query(
            "INSERT INTO admin_log(team_id,actor,action,target,created_at) VALUES(?,?,?,?,?)",
        )
        .bind(team)
        .bind(uid)
        .bind(format!("grade.{kind}"))
        .bind(if id.is_empty() { &a.target } else { id })
        .bind(now)
        .execute(&mut *c)
        .await?;
    }
    tx.commit().await?;
    s.publish(team, Change::Profile);
    Ok(StatusCode::NO_CONTENT)
}
