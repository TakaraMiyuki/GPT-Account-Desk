use crate::{config::Config, error::ApiError};
use account_desk_protocol::{
    now_seconds, AccountView, CreateAccountRequest, EventView, ObservationUpload, ObservationView,
    Quota, SecretEnvelope, TeamInfo, UpdateAccountRequest,
};
use serde_json::{json, Value};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    Connection, Row, Sqlite, SqlitePool, Transaction,
};
use std::time::Duration;

pub struct TeamRow {
    pub id: String,
    pub name: String,
}

pub struct UserRow {
    pub id: String,
    pub team_id: String,
    pub device_id: String,
    pub role: String,
    pub name: String,
}

pub async fn connect(config: &Config) -> Result<SqlitePool, String> {
    let options = SqliteConnectOptions::new()
        .filename(&config.database)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(5))
        .foreign_keys(true);
    pool_options()
        .max_connections(4)
        .connect_with(options)
        .await
        .map_err(|error| format!("无法打开数据库: {error}"))
}

fn pool_options() -> SqlitePoolOptions {
    SqlitePoolOptions::new().after_release(|conn, _| {
        Box::pin(async move {
            if conn.is_in_transaction() {
                // SQLx runs this hook before its normal ping. Let queued rollback
                // commands finish before deciding whether the connection is dirty.
                conn.ping().await?;
                if conn.is_in_transaction() {
                    tracing::warn!("discarding SQLite connection with an open transaction");
                    return Ok(false);
                }
            }
            Ok(true)
        })
    })
}

pub(crate) async fn begin_immediate(
    pool: &SqlitePool,
) -> sqlx::Result<Transaction<'static, Sqlite>> {
    // Keep waiting for a pool slot cancellable. Once acquired, only the BEGIN
    // handshake is detached: SQLx 0.8.6 awaits lock_handle after acknowledging
    // a custom BEGIN, before Transaction exists to roll back on drop.
    let conn = pool.acquire().await?;
    // Same constructor as Pool::begin_with, taking ownership of the acquired
    // connection. If the caller leaves, Tokio drops the resulting transaction.
    tokio::spawn(Transaction::begin(conn, Some("BEGIN IMMEDIATE".into())))
        .await
        .map_err(|err| sqlx::Error::Protocol(format!("SQLite BEGIN task failed: {err}")))?
}

const MIGRATIONS: &[&str] = &[
    include_str!("../../../migrations/0001_init.sql"),
    include_str!("../../../migrations/0002_account_secrets.sql"),
    include_str!("../../../migrations/0003_team_usage.sql"),
    include_str!("../../../migrations/0004_admin_log.sql"),
    include_str!("../../../migrations/0005_invites.sql"),
    include_str!("../../../migrations/0006_account_aliases.sql"),
    include_str!("../../../migrations/0007_workspace.sql"),
    include_str!("../../../migrations/0008_team_tag.sql"),
    include_str!("../../../migrations/0009_team_grades.sql"),
    include_str!("../../../migrations/0010_device_books.sql"),
    include_str!("../../../migrations/0011_device_roles.sql"),
    include_str!("../../../migrations/0012_device_performance.sql"),
    include_str!("../../../migrations/0013_device_access.sql"),
    include_str!("../../../migrations/0014_device_receipts.sql"),
    include_str!("../../../migrations/0015_device_names.sql"),
    include_str!("../../../migrations/0016_device_color.sql"),
    include_str!("../../../migrations/0017_monitor_leases.sql"),
    include_str!("../../../migrations/0018_announcement.sql"),
    include_str!("../../../migrations/0019_cluster_layout.sql"),
    include_str!("../../../migrations/0020_book_deltas.sql"),
    include_str!("../../../migrations/0021_device_distribution.sql"),
    include_str!("../../../migrations/0022_external_devices.sql"),
    include_str!("../../../migrations/0023_reuse_team_numbers.sql"),
    include_str!("../../../migrations/0024_announcement_history.sql"),
];

pub async fn migrate(pool: &SqlitePool) -> Result<(), String> {
    let current = MIGRATIONS.len() as i64;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await
        .map_err(|e| e.to_string())?;
    if version == current {
        return Ok(());
    }
    let mut tx = begin_immediate(pool).await.map_err(|e| e.to_string())?;
    let mut version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    if !(0..=current).contains(&version) {
        return Err(format!("数据库版本 {version} 与当前服务端不兼容"));
    }
    if version < current {
        crate::backup::before_upgrade(&mut tx, version, current).await?;
    }
    if version == 0 {
        // Pre-versioned v2 databases already contain the five credential columns.
        let columns: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('accounts')
             WHERE name IN ('revision','key_version','identity_key','secret_nonce','secret_ciphertext')"
        ).fetch_one(&mut *tx).await.map_err(|e| e.to_string())?;
        match columns {
            0 => {}
            5 => version = 2,
            _ => {
                return Err(format!(
                    "数据库迁移不完整：accounts 只有 {columns}/5 个凭据列。"
                ))
            }
        }
    }
    // The upstream beta used v14 for colors while local builds used it for
    // receipts. Reconcile the two histories inside the upgrade transaction.
    let upstream_colors = version == 14
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('book_devices') WHERE name='color')",
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    if upstream_colors {
        version = 13;
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
        if upstream_colors && index + 1 == 16 {
            continue;
        }
        sqlx::raw_sql(sql)
            .execute(&mut *tx)
            .await
            .map_err(|e| format!("数据库迁移 {} 失败: {e}", index + 1))?;
    }
    sqlx::query(&format!("PRAGMA user_version = {current}"))
        .execute(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())
}

pub async fn create_team(pool: &SqlitePool, name: &str) -> Result<TeamRow, String> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_seconds();
    sqlx::query("INSERT INTO teams (id, name, created_at) VALUES (?1, ?2, ?3)")
        .bind(&id)
        .bind(name)
        .bind(now)
        .execute(pool)
        .await
        .map_err(|error| format!("创建团队失败: {error}"))?;
    Ok(TeamRow {
        id,
        name: name.to_owned(),
    })
}

pub async fn team_exists(pool: &SqlitePool, team_id: &str) -> Result<bool, String> {
    let value: Option<String> = sqlx::query_scalar("SELECT id FROM teams WHERE id = ?1")
        .bind(team_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| format!("查询团队失败: {error}"))?;
    Ok(value.is_some())
}

pub async fn create_user(
    pool: &SqlitePool,
    team_id: &str,
    name: &str,
    token_hash: &str,
    token_prefix: &str,
) -> Result<String, String> {
    create_user_with_role(pool, team_id, name, token_hash, token_prefix, "member").await
}

pub async fn create_user_with_role(
    pool: &SqlitePool,
    team_id: &str,
    name: &str,
    token_hash: &str,
    token_prefix: &str,
    role: &str,
) -> Result<String, String> {
    let mut tx = begin_immediate(pool).await.map_err(|e| e.to_string())?;
    let id = insert_member(&mut tx, team_id, name, token_hash, token_prefix, role)
        .await
        .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(id)
}

pub(crate) async fn insert_member(
    tx: &mut sqlx::SqliteConnection,
    team_id: &str,
    name: &str,
    token_hash: &str,
    token_prefix: &str,
    role: &str,
) -> Result<String, sqlx::Error> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_seconds();
    sqlx::query(
        "INSERT INTO users (id, team_id, name, token_hash, token_prefix, disabled, created_at, role)
         VALUES (?1, ?2, ?3, 'migrated:' || ?1, '', 0, ?4, ?5)",
    )
    .bind(&id)
    .bind(team_id)
    .bind(name)
    .bind(now)
    .bind(role)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO devices (id,user_id,label,token_hash,token_prefix,created_at)
        VALUES (?1,?1,'默认设备',?2,?3,?4)",
    )
    .bind(&id)
    .bind(token_hash)
    .bind(token_prefix)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    Ok(id)
}

pub async fn find_user_by_hash(
    pool: &SqlitePool,
    token_hash: &str,
) -> Result<Option<UserRow>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT u.id, u.team_id, u.name, u.role, d.id AS device_id FROM users u
        JOIN devices d ON d.user_id = u.id
        WHERE d.token_hash = ?1 AND d.revoked_at IS NULL AND u.disabled = 0",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| UserRow {
        id: row.get("id"),
        device_id: row.get("device_id"),
        role: row.get("role"),
        team_id: row.get("team_id"),
        name: row.get("name"),
    }))
}

pub async fn disable_user(pool: &SqlitePool, user_id: &str) -> Result<bool, String> {
    let result = sqlx::query("UPDATE users SET disabled = 1 WHERE id = ?1")
        .bind(user_id)
        .execute(pool)
        .await
        .map_err(|error| format!("撤销令牌失败: {error}"))?;
    Ok(result.rows_affected() > 0)
}

pub async fn update_user_name(
    pool: &SqlitePool,
    user_id: &str,
    name: &str,
) -> Result<(), ApiError> {
    let result = sqlx::query("UPDATE users SET name = ?1 WHERE id = ?2 AND disabled = 0")
        .bind(name)
        .bind(user_id)
        .execute(pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(ApiError::not_found("成员不存在或已被禁用。"));
    }
    Ok(())
}

pub async fn team_info(
    pool: &SqlitePool,
    team_id: &str,
    user_id: &str,
) -> Result<Option<TeamInfo>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT t.id AS team_id, t.name AS team_name, t.event_floor, u.role, u.id AS user_id, u.name AS user_name
         FROM users u JOIN teams t ON t.id = u.team_id
         WHERE u.id = ?1 AND u.team_id = ?2",
    )
    .bind(user_id)
    .bind(team_id)
    .fetch_optional(pool)
    .await?;
    let now = now_seconds();
    let usage = sqlx::query(
        "SELECT u.id,u.name,m.account_id,m.marked_at FROM member_usage m
         JOIN users u ON u.id=m.user_id JOIN accounts a ON a.remote_id=m.account_id
         WHERE u.team_id=?1 AND a.team_id=?1 AND u.disabled=0 AND a.deleted_at IS NULL
           AND m.marked_at >= ?2
         ORDER BY m.marked_at DESC, u.id",
    )
    .bind(team_id)
    .bind(now - 300)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|row| account_desk_protocol::UsageMark {
        user_id: row.get("id"),
        user_name: row.get("name"),
        account_id: row.get("account_id"),
        marked_at: row.get("marked_at"),
    })
    .collect();
    Ok(row.map(|row| TeamInfo {
        workspace: Value::Null,
        usage,
        role: row.get("role"),
        event_floor: row.get("event_floor"),
        capabilities: vec![
            "memberUsageV1".into(),
            "workspaceV1".into(),
            "secretBatchV1".into(),
            "teamStreamV1".into(),
            "teamInvitesV1".into(),
        ],
        team_id: row.get("team_id"),
        team_name: row.get("team_name"),
        user_id: row.get("user_id"),
        user_name: row.get("user_name"),
        protocol_version: account_desk_protocol::PROTOCOL_VERSION,
    }))
}

// Pre-alias clients need their own original status IDs in both endpoints.
pub async fn legacy_status_ids(
    pool: &SqlitePool,
    team: &str,
    member: &str,
) -> Result<std::collections::HashMap<String, (String, String, String)>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT merged_into, remote_id, label, plan FROM accounts
        WHERE team_id=?1 AND owner_user_id=?2 AND merged_into IS NOT NULL",
    )
    .bind(team)
    .bind(member)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.get("merged_into"),
                (r.get("remote_id"), r.get("label"), r.get("plan")),
            )
        })
        .collect())
}

pub async fn mark_usage(
    pool: &SqlitePool,
    member: &crate::auth::AuthUser,
    account: Option<&str>,
) -> Result<(), ApiError> {
    let mut tx = begin_immediate(pool).await?;
    let valid: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users u JOIN devices d ON d.user_id=u.id
        WHERE u.id=?1 AND u.team_id=?2 AND d.id=?3 AND d.revoked_at IS NULL AND u.disabled=0 AND u.role!='viewer')",
    )
    .bind(&member.id)
    .bind(&member.team_id)
    .bind(&member.device_id)
    .fetch_one(&mut *tx)
    .await?;
    if !valid {
        return Err(ApiError::forbidden());
    }
    if let Some(id) = account {
        let result = sqlx::query(
            "INSERT INTO member_usage (user_id, account_id, marked_at)
            SELECT ?1, remote_id, ?2 FROM accounts WHERE team_id=?3 AND deleted_at IS NULL
              AND remote_id=COALESCE((SELECT merged_into FROM accounts WHERE team_id=?3 AND remote_id=?4),?4)
              AND remote_id IN (SELECT remote_id FROM effective_access WHERE user_id=?1 AND level>=2)
            ON CONFLICT(user_id) DO UPDATE SET account_id=excluded.account_id,marked_at=excluded.marked_at,device_id=NULL,attempt=NULL",
        )
        .bind(&member.id)
        .bind(now_seconds())
        .bind(&member.team_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() == 0 {
            return Err(ApiError::not_found("团队账号不存在。"));
        }
    } else {
        sqlx::query("DELETE FROM member_usage WHERE user_id=?1")
            .bind(&member.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

const ACCOUNT_SELECT: &str = "\
SELECT a.remote_id, a.label, a.plan, u.name AS owner, a.owner_user_id,
       (SELECT json_group_array(old.remote_id) FROM accounts old
          WHERE old.team_id=a.team_id AND old.merged_into=a.remote_id) AS previous_ids,
       a.created_at, a.updated_at,
       a.revision, a.key_version, a.identity_key,
       (a.secret_nonce IS NOT NULL AND a.secret_ciphertext IS NOT NULL) AS has_secret,
       CASE WHEN ?2 THEN a.secret_nonce END AS secret_nonce,
       CASE WHEN ?2 THEN a.secret_ciphertext END AS secret_ciphertext,
       o.observed_at, o.plan AS observation_plan, o.availability, o.state,
       o.quota_json, o.online_verified_at, source.name AS source_user
FROM accounts a
JOIN users u ON u.id = a.owner_user_id
LEFT JOIN observations o ON o.id = COALESCE(
    (SELECT o2.id FROM observations o2 WHERE o2.account_id=a.remote_id AND o2.quota_json IS NOT NULL
      AND o2.online_verified_at IS NOT NULL AND o2.state='connected' AND o2.availability='available'
      AND NOT EXISTS (
          SELECT 1 FROM observations o3
          WHERE o3.account_id=a.remote_id
            AND (o3.state='reauth' OR o3.availability!='available')
            AND (o3.observed_at > o2.observed_at OR (o3.observed_at = o2.observed_at AND o3.id > o2.id))
      )
      ORDER BY o2.online_verified_at DESC, o2.id DESC LIMIT 1),
    (SELECT o2.id FROM observations o2
     WHERE o2.account_id = a.remote_id
       AND (o2.state != 'unreachable' OR o2.quota_json IS NOT NULL OR o2.online_verified_at IS NOT NULL)
     ORDER BY o2.observed_at DESC, o2.id DESC LIMIT 1),
    (SELECT o2.id FROM observations o2 WHERE o2.account_id = a.remote_id
     ORDER BY o2.observed_at DESC, o2.id DESC LIMIT 1)
)
LEFT JOIN users source ON source.id = o.user_id
WHERE a.team_id = ?1 AND a.deleted_at IS NULL";

pub async fn list_accounts(
    pool: &SqlitePool,
    team_id: &str,
    include_secret: bool,
    requester_id: Option<&str>,
) -> Result<Vec<AccountView>, sqlx::Error> {
    let rows = sqlx::query(&format!(
        "{ACCOUNT_SELECT} ORDER BY a.created_at ASC, a.remote_id ASC"
    ))
    .bind(team_id)
    .bind(include_secret)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| row_to_account(row, include_secret, requester_id))
        .collect()
}

pub async fn selected_accounts(
    pool: &SqlitePool,
    team_id: &str,
    user_id: &str,
    ids: &[String],
) -> Result<Vec<AccountView>, sqlx::Error> {
    let rows = sqlx::query(&format!(
        "{ACCOUNT_SELECT} AND a.remote_id IN (SELECT value FROM json_each(?3))"
    ))
    .bind(team_id)
    .bind(true)
    .bind(json!(ids).to_string())
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| row_to_account(row, true, Some(user_id)))
        .collect()
}

fn row_to_account(
    row: sqlx::sqlite::SqliteRow,
    include_secret: bool,
    requester_id: Option<&str>,
) -> Result<AccountView, sqlx::Error> {
    let owner_user_id: String = row.try_get("owner_user_id")?;
    let observed_at: Option<i64> = row.try_get("observed_at")?;
    let latest = if let Some(observed_at) = observed_at {
        let quota_json: Option<String> = row.try_get("quota_json")?;
        let quota = quota_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<Quota>(value).ok());
        Some(ObservationView {
            observed_at,
            plan: row.try_get("observation_plan")?,
            availability: row.try_get("availability")?,
            state: row.try_get("state")?,
            quota,
            online_verified_at: row.try_get("online_verified_at")?,
            source_user: row
                .try_get::<Option<String>, _>("source_user")?
                .unwrap_or_default(),
        })
    } else {
        None
    };
    let nonce: Option<String> = row.try_get("secret_nonce")?;
    let ciphertext: Option<String> = row.try_get("secret_ciphertext")?;
    let has_secret = row.try_get("has_secret")?;
    let secret = if include_secret {
        nonce
            .zip(ciphertext)
            .map(|(nonce, ciphertext)| SecretEnvelope { nonce, ciphertext })
    } else {
        None
    };
    Ok(AccountView {
        remote_id: row.try_get("remote_id")?,
        previous_ids: serde_json::from_str(row.try_get("previous_ids")?)
            .map_err(|e| sqlx::Error::Decode(Box::new(e)))?,
        label: row.try_get("label")?,
        plan: row.try_get("plan")?,
        owner: row.try_get("owner")?,
        can_delete: requester_id.is_some_and(|id| id == owner_user_id),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        revision: row.try_get::<i64, _>("revision")?.max(0) as u64,
        key_version: row
            .try_get::<Option<i64>, _>("key_version")?
            .and_then(|value| u32::try_from(value).ok()),
        identity_key: row.try_get("identity_key")?,
        has_secret,
        secret,
        latest,
    })
}

async fn check_writer(
    tx: &mut Transaction<'_, Sqlite>,
    user: &crate::auth::AuthUser,
) -> Result<(), ApiError> {
    let active=sqlx::query_scalar::<_,bool>(
        "SELECT EXISTS(SELECT 1 FROM users u JOIN devices d ON d.user_id=u.id
         WHERE u.id=? AND u.team_id=? AND d.id=? AND d.revoked_at IS NULL AND u.disabled=0 AND u.role=?)")
        .bind(&user.id).bind(&user.team_id).bind(&user.device_id).bind(&user.role)
        .fetch_one(&mut **tx).await?;
    if !active {
        return Err(ApiError::forbidden());
    }
    Ok(())
}

pub async fn create_account(
    pool: &SqlitePool,
    user: &crate::auth::AuthUser,
    request: &CreateAccountRequest,
    now: i64,
) -> Result<(AccountView, EventView), ApiError> {
    let mut tx = begin_immediate(pool).await?;
    check_writer(&mut tx, user).await?;
    let (team_id, owner_id, owner_name) =
        (user.team_id.as_str(), user.id.as_str(), user.name.as_str());
    let existing: Option<(String, Option<i64>)> =
        sqlx::query("SELECT team_id, deleted_at FROM accounts WHERE remote_id = ?1")
            .bind(&request.remote_id)
            .fetch_optional(&mut *tx)
            .await?
            .map(|row| (row.get("team_id"), row.get("deleted_at")));
    if existing.is_some() {
        // Tombstones intentionally block deterministic remoteId re-creation
        // until retention or an administrator removes the record. Auto-reviving
        // here would let a stale team member undo a deletion.
        return Err(ApiError::conflict("remoteId 已存在或已删除。"));
    }
    let revision = if request.secret.is_some() { 1 } else { 0 };
    let key_version = request.secret.as_ref().and(request.key_version);
    let secret_nonce = request.secret.as_ref().map(|secret| secret.nonce.as_str());
    let secret_ciphertext = request
        .secret
        .as_ref()
        .map(|secret| secret.ciphertext.as_str());
    sqlx::query(
        "INSERT INTO accounts
         (remote_id, team_id, label, plan, owner_user_id, created_at, updated_at, deleted_at,
          revision, key_version, identity_key, secret_nonce, secret_ciphertext)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, NULL, ?7, ?8, ?9, ?10, ?11)",
    )
    .bind(&request.remote_id)
    .bind(team_id)
    .bind(request.label.trim())
    .bind(request.plan.trim())
    .bind(owner_id)
    .bind(now)
    .bind(revision)
    .bind(key_version.map(|value| value as i64))
    .bind(request.identity_key.as_deref())
    .bind(secret_nonce)
    .bind(secret_ciphertext)
    .execute(&mut *tx)
    .await?;

    let view = AccountView {
        remote_id: request.remote_id.clone(),
        previous_ids: Vec::new(),
        label: request.label.trim().to_owned(),
        plan: request.plan.trim().to_owned(),
        owner: owner_name.to_owned(),
        can_delete: true,
        created_at: now,
        updated_at: now,
        revision: revision as u64,
        key_version,
        identity_key: request.identity_key.clone(),
        has_secret: request.secret.is_some(),
        secret: None,
        latest: None,
    };
    sqlx::query(
        "INSERT INTO admin_log(team_id,action,actor,target,created_at)
         VALUES (?1,'account.created',?2,?3,?4)",
    )
    .bind(team_id)
    .bind(owner_id)
    .bind(&request.remote_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let event = insert_event_tx(
        &mut tx,
        team_id,
        "account.created",
        Some(&request.remote_id),
        serde_json::to_value(&view).map_err(ApiError::internal)?,
        now,
    )
    .await?;
    tx.commit().await?;
    Ok((view, event))
}

pub async fn update_account(
    pool: &SqlitePool,
    user: &crate::auth::AuthUser,
    remote_id: &str,
    request: &UpdateAccountRequest,
    now: i64,
) -> Result<(AccountView, EventView), ApiError> {
    let mut tx = begin_immediate(pool).await?;
    check_writer(&mut tx, user).await?;
    let (team_id, requester_id) = (user.team_id.as_str(), user.id.as_str());
    let row = sqlx::query(
        "SELECT label, plan, revision, key_version, identity_key,
                secret_nonce, secret_ciphertext
         FROM accounts
         WHERE remote_id = ?1 AND team_id = ?2 AND deleted_at IS NULL",
    )
    .bind(remote_id)
    .bind(team_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::not_found("账号不存在。"))?;
    if !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM effective_access WHERE user_id=? AND remote_id=? AND level>=4)")
        .bind(requester_id).bind(remote_id).fetch_one(&mut *tx).await? {return Err(ApiError::forbidden());}
    let prev_label: String = row.get("label");
    let prev_plan: String = row.get("plan");
    let label: String = request
        .label
        .as_deref()
        .map(account_desk_protocol::validate_label)
        .transpose()
        .map_err(ApiError::bad_request)?
        .unwrap_or_else(|| prev_label.clone());
    let plan: String = request
        .plan
        .as_deref()
        .map(account_desk_protocol::validate_plan)
        .transpose()
        .map_err(ApiError::bad_request)?
        .unwrap_or_else(|| prev_plan.clone());
    let current_revision: i64 = row.get("revision");
    let current_key_version: Option<i64> = row.get("key_version");
    let (revision, key_version, secret_nonce, secret_ciphertext) = match &request.secret {
        Some(secret) => {
            if request.base_revision != Some(current_revision.max(0) as u64) {
                return Err(ApiError::conflict("账号凭据已被其他成员更新，请先刷新。"));
            }
            let next_key_version = request
                .key_version
                .ok_or_else(|| ApiError::bad_request("缺少 keyVersion。"))?;
            if current_key_version.is_some_and(|v| v > i64::from(next_key_version)) {
                return Err(ApiError::conflict("密钥版本已更新，请先刷新团队设置。"));
            }
            (
                current_revision + 1,
                Some(next_key_version as i64),
                Some(secret.nonce.clone()),
                Some(secret.ciphertext.clone()),
            )
        }
        None => {
            if request
                .key_version
                .is_some_and(|value| Some(i64::from(value)) != current_key_version)
            {
                return Err(ApiError::bad_request(
                    "keyVersion 变更必须同时提供新的加密凭据。",
                ));
            }
            (
                current_revision,
                current_key_version,
                row.get("secret_nonce"),
                row.get("secret_ciphertext"),
            )
        }
    };
    let existing_identity: Option<String> = row.get("identity_key");
    if request.identity_key.is_some()
        && existing_identity.is_some()
        && request.identity_key != existing_identity
        && request.secret.is_none()
    {
        return Err(ApiError::bad_request(
            "修改已有 identityKey 必须同时提供新的加密凭据和 baseRevision。",
        ));
    }
    let identity_key: Option<String> = request.identity_key.clone().or(existing_identity.clone());
    let updated = sqlx::query(
        "UPDATE accounts
         SET label = ?1, plan = ?2, updated_at = ?3, revision = ?4,
             key_version = ?5, identity_key = ?6, secret_nonce = ?7, secret_ciphertext = ?8
         WHERE remote_id = ?9 AND team_id = ?10 AND deleted_at IS NULL AND revision = ?11",
    )
    .bind(&label)
    .bind(&plan)
    .bind(now)
    .bind(revision)
    .bind(key_version)
    .bind(identity_key.as_deref())
    .bind(secret_nonce.as_deref())
    .bind(secret_ciphertext.as_deref())
    .bind(remote_id)
    .bind(team_id)
    .bind(current_revision)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::conflict("账号已被其他成员更新，请先刷新。"));
    }
    if plan != prev_plan {
        sqlx::query(
            "INSERT INTO admin_log(team_id,action,actor,target,created_at)
             VALUES (?1,?2,?3,?4,?5)",
        )
        .bind(team_id)
        .bind(format!("plan.{plan}"))
        .bind(requester_id)
        .bind(remote_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    if label != prev_label || request.secret.is_some() || identity_key != existing_identity {
        sqlx::query(
            "INSERT INTO admin_log(team_id,action,actor,target,created_at)
             VALUES (?1,'account.updated',?2,?3,?4)",
        )
        .bind(team_id)
        .bind(requester_id)
        .bind(remote_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    let payload = json!({
        "remoteId": remote_id,
        "label": label,
        "plan": plan,
        "revision": revision,
        "updatedAt": now,
    });
    let event = insert_event_tx(
        &mut tx,
        team_id,
        "account.updated",
        Some(remote_id),
        payload,
        now,
    )
    .await?;
    let view_row = sqlx::query(&format!("{ACCOUNT_SELECT} AND a.remote_id = ?3"))
        .bind(team_id)
        .bind(false)
        .bind(remote_id)
        .fetch_optional(&mut *tx)
        .await?;
    let mut view = view_row
        .map(|row| row_to_account(row, false, Some(requester_id)))
        .transpose()?
        .ok_or_else(|| ApiError::not_found("账号不存在。"))?;
    let eff_level: i64 =
        sqlx::query_scalar("SELECT level FROM effective_access WHERE user_id=?1 AND remote_id=?2")
            .bind(requester_id)
            .bind(remote_id)
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or(0);
    view.can_delete = eff_level >= 5;
    tx.commit().await?;
    Ok((view, event))
}

pub async fn admin_delete_account(
    pool: &SqlitePool,
    team_id: &str,
    remote_id: &str,
) -> Result<bool, String> {
    match delete_account(pool, team_id, None, remote_id, now_seconds()).await {
        Ok(_) => Ok(true),
        Err(error) if error.status == axum::http::StatusCode::NOT_FOUND => Ok(false),
        Err(error) => Err(error.message),
    }
}

pub async fn delete_account(
    pool: &SqlitePool,
    team_id: &str,
    member: Option<&crate::auth::AuthUser>,
    remote_id: &str,
    now: i64,
) -> Result<EventView, ApiError> {
    let mut tx = begin_immediate(pool).await?;
    sqlx::query(
        "SELECT owner_user_id FROM accounts
         WHERE remote_id = ?1 AND team_id = ?2 AND deleted_at IS NULL",
    )
    .bind(remote_id)
    .bind(team_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::not_found("账号不存在。"))?;
    if let Some(user) = member {
        let role: Option<String> = sqlx::query_scalar(
            "SELECT u.role FROM users u JOIN devices d ON u.id=d.user_id
             WHERE u.id=?1 AND u.team_id=?2 AND d.id=?3 AND u.disabled=0 AND d.revoked_at IS NULL",
        )
        .bind(&user.id)
        .bind(team_id)
        .bind(&user.device_id)
        .fetch_optional(&mut *tx)
        .await?;
        match role.as_deref() {
            Some("admin" | "owner") => {}
            Some("member") if sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM effective_access WHERE user_id=? AND remote_id=? AND level>=5)").bind(&user.id).bind(remote_id).fetch_one(&mut *tx).await? => {}
            _ => return Err(ApiError::forbidden()),
        }
    }
    sqlx::query("UPDATE accounts SET deleted_at = ?1 WHERE remote_id = ?2")
        .bind(now)
        .bind(remote_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO admin_log(team_id,action,actor,target,created_at)
                 VALUES (?1,'account.deleted',?2,?3,?4)",
    )
    .bind(team_id)
    .bind(member.map_or("cli", |user| user.id.as_str()))
    .bind(remote_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let event = insert_event_tx(
        &mut tx,
        team_id,
        "account.deleted",
        Some(remote_id),
        json!({ "remoteId": remote_id }),
        now,
    )
    .await?;
    tx.commit().await?;
    Ok(event)
}

// A member can change a manual status repeatedly without refreshing quota.
// Compare only the tail for each timestamp. Matching any historical row would
// discard the last A of A -> B -> A. Preserve idempotence for whole batches.
type ObservationData = (String, String, String, Option<String>, Option<i64>);

async fn observation_changes(
    tx: &mut Transaction<'_, Sqlite>,
    team_id: &str,
    user_id: &str,
    uploads: &[ObservationUpload],
) -> Result<Vec<Option<ObservationData>>, ApiError> {
    let mut changes = vec![None; uploads.len()];
    let mut groups = std::collections::HashMap::<_, Vec<(usize, ObservationData)>>::new();
    for (index, row) in uploads.iter().enumerate() {
        let data = (
            row.plan.trim().to_owned(),
            row.availability.clone(),
            row.state.clone(),
            row.quota
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(ApiError::internal)?,
            row.online_verified_at,
        );
        let group = groups
            .entry((&row.account_id, row.observed_at))
            .or_default();
        if group.last().is_none_or(|(_, last)| *last != data) {
            group.push((index, data));
        }
    }
    for ((account, time), group) in groups {
        let history = sqlx::query_as::<_, ObservationData>(
            "SELECT plan, availability, state, quota_json, online_verified_at
             FROM observations WHERE account_id=?1 AND observed_at=?2 AND team_id=?3 AND user_id=?4
             ORDER BY id DESC LIMIT ?5",
        )
        .bind(account)
        .bind(time)
        .bind(team_id)
        .bind(user_id)
        .bind(group.len() as i64)
        .fetch_all(&mut **tx)
        .await?;
        if history.iter().rev().eq(group.iter().map(|(_, data)| data)) {
            continue;
        }
        for (position, (index, data)) in group.into_iter().enumerate() {
            if position != 0 || history.first() != Some(&data) {
                changes[index] = Some(data);
            }
        }
    }
    Ok(changes)
}

pub async fn insert_observations(
    pool: &SqlitePool,
    user: &crate::auth::AuthUser,
    uploads: &[ObservationUpload],
    now: i64,
) -> Result<Vec<EventView>, ApiError> {
    let mut tx = begin_immediate(pool).await?;
    check_writer(&mut tx, user).await?;
    let (team_id, user_id, user_name) =
        (user.team_id.as_str(), user.id.as_str(), user.name.as_str());
    let mut events = Vec::with_capacity(uploads.len());
    // Resolve inside the same write transaction and before replay detection.
    let aliases: std::collections::HashMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT remote_id,merged_into FROM accounts WHERE team_id=?1 AND merged_into IS NOT NULL",
    )
    .bind(team_id)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();
    let mut uploads = std::borrow::Cow::Borrowed(uploads);
    if uploads
        .iter()
        .any(|row| aliases.contains_key(&row.account_id))
    {
        for row in uploads.to_mut() {
            if let Some(target) = aliases.get(&row.account_id) {
                row.account_id.clone_from(target);
            }
        }
    }
    let changes = observation_changes(&mut tx, team_id, user_id, &uploads).await?;
    for (upload, change) in uploads.iter().zip(changes) {
        let exists: Option<String> = sqlx::query_scalar(
            "SELECT remote_id FROM accounts
             WHERE remote_id = ?1 AND team_id = ?2 AND deleted_at IS NULL",
        )
        .bind(&upload.account_id)
        .bind(team_id)
        .fetch_optional(&mut *tx)
        .await?;
        if exists.is_none() {
            return Err(ApiError::not_found(format!(
                "共享账号 {} 不存在。",
                upload.account_id
            )));
        }
        if !sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM effective_access WHERE user_id=? AND remote_id=? AND level>=2)").bind(user_id).bind(&upload.account_id).fetch_one(&mut *tx).await? {return Err(ApiError::forbidden());}
        let Some((plan, availability, state, quota_json, verified_at)) = change else {
            continue;
        };
        // Older clients submit an empty failure on every sync for every unlinked
        // account. Only keep it if the team has no observation at all.
        if state == "unreachable"
            && quota_json.is_none()
            && verified_at.is_none()
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM observations WHERE account_id=?1)",
            )
            .bind(&upload.account_id)
            .fetch_one(&mut *tx)
            .await?
        {
            continue;
        }
        if state == "connected" && quota_json.is_some() && verified_at.is_some() {
            let refreshed=sqlx::query("UPDATE observations SET observed_at=?,online_verified_at=?,received_at=?
                WHERE id=(SELECT id FROM observations WHERE account_id=? ORDER BY observed_at DESC,id DESC LIMIT 1)
                AND user_id=? AND plan=? AND availability=? AND state='connected' AND quota_json=? AND online_verified_at<?")
                .bind(upload.observed_at).bind(verified_at).bind(now).bind(&upload.account_id).bind(user_id).bind(&plan).bind(&availability).bind(&quota_json).bind(verified_at).execute(&mut *tx).await?;
            if refreshed.rows_affected() > 0 {
                continue;
            }
        }
        sqlx::query(
            "INSERT INTO observations
             (team_id, account_id, user_id, observed_at, plan, availability, state,
              quota_json, online_verified_at, received_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .bind(team_id)
        .bind(&upload.account_id)
        .bind(user_id)
        .bind(upload.observed_at)
        .bind(&plan)
        .bind(&availability)
        .bind(&state)
        .bind(quota_json)
        .bind(verified_at)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let view = ObservationView {
            observed_at: upload.observed_at,
            plan,
            availability,
            state,
            quota: upload.quota.clone(),
            online_verified_at: upload.online_verified_at,
            source_user: user_name.to_owned(),
        };
        let event = insert_event_tx(
            &mut tx,
            team_id,
            "observation.updated",
            Some(&upload.account_id),
            json!({ "accountId": upload.account_id, "observation": view }),
            now,
        )
        .await?;
        events.push(event);
    }
    tx.commit().await?;
    Ok(events)
}

pub async fn list_events(
    pool: &SqlitePool,
    team_id: &str,
    since: i64,
    limit: i64,
) -> Result<Vec<EventView>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, kind, account_id, payload_json, created_at
         FROM events WHERE team_id = ?1 AND id > ?2
         ORDER BY id ASC LIMIT ?3",
    )
    .bind(team_id)
    .bind(since)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| EventView {
            id: row.get("id"),
            kind: row.get("kind"),
            account_id: row.get("account_id"),
            payload: serde_json::from_str(row.get::<&str, _>("payload_json"))
                .unwrap_or(Value::Null),
            created_at: row.get("created_at"),
        })
        .collect())
}

async fn insert_event_tx(
    tx: &mut Transaction<'_, Sqlite>,
    team_id: &str,
    kind: &str,
    account_id: Option<&str>,
    payload: Value,
    now: i64,
) -> Result<EventView, sqlx::Error> {
    let payload_json = serde_json::to_string(&payload).unwrap_or_else(|_| "null".into());
    let result = sqlx::query(
        "INSERT INTO events (team_id, kind, account_id, payload_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(team_id)
    .bind(kind)
    .bind(account_id)
    .bind(&payload_json)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(EventView {
        id: result.last_insert_rowid(),
        kind: kind.to_owned(),
        account_id: account_id.map(str::to_owned),
        payload,
        created_at: now,
    })
}

pub async fn retention(pool: &SqlitePool, retention_days: u32) -> Result<(), sqlx::Error> {
    let now = now_seconds();
    let observation_cutoff = now.saturating_sub(i64::from(retention_days) * 86_400);
    let event_cutoff = now.saturating_sub(30 * 86_400);
    sqlx::query("DELETE FROM team_invites WHERE expires_at < ?1 OR revoked_at < ?1")
        .bind(now.saturating_sub(3600))
        .execute(pool)
        .await?;
    let tombstone_cutoff = now.saturating_sub(30 * 86_400);
    sqlx::query(
        "DELETE FROM observations
         WHERE observed_at < ?1
           AND id NOT IN (
               SELECT kept_id FROM (
                   SELECT COALESCE(
                       (SELECT o2.id FROM observations o2
                        WHERE o2.account_id = a.remote_id
                          AND o2.quota_json IS NOT NULL
                          AND o2.online_verified_at IS NOT NULL
                          AND o2.state = 'connected'
                          AND o2.availability = 'available'
                          AND NOT EXISTS (
                              SELECT 1 FROM observations o3
                              WHERE o3.account_id = a.remote_id
                                AND (o3.state = 'reauth' OR o3.availability != 'available')
                                AND (o3.observed_at > o2.observed_at OR (o3.observed_at = o2.observed_at AND o3.id > o2.id))
                          )
                        ORDER BY o2.online_verified_at DESC, o2.id DESC LIMIT 1),
                       (SELECT o2.id FROM observations o2
                        WHERE o2.account_id = a.remote_id
                          AND (o2.state != 'unreachable' OR o2.quota_json IS NOT NULL OR o2.online_verified_at IS NOT NULL)
                        ORDER BY o2.observed_at DESC, o2.id DESC LIMIT 1),
                       (SELECT o2.id FROM observations o2
                        WHERE o2.account_id = a.remote_id
                        ORDER BY o2.observed_at DESC, o2.id DESC LIMIT 1)
                   ) AS kept_id
                   FROM accounts a
                   WHERE a.deleted_at IS NULL
               )
               WHERE kept_id IS NOT NULL
           )",
    )
    .bind(observation_cutoff)
    .execute(pool)
    .await?;
    let mut tx = begin_immediate(pool).await?;
    // Expired K2 devices remain as membership records, but must no longer
    // pin encrypted copies against the book's distribution capacity. A paused
    // device with an active contract still has its grants.
    let expired = sqlx::query(
        "DELETE FROM book_grants WHERE device IN
         (SELECT id FROM book_devices WHERE external=1 AND deadline<=?)",
    )
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if expired.rows_affected() > 0 {
        sqlx::query(
            "DELETE FROM book_copies WHERE (book,account) NOT IN
             (SELECT d.book,g.account FROM book_grants g JOIN book_devices d ON d.id=g.device)",
        )
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE teams SET event_floor=MAX(event_floor,COALESCE(
        (SELECT MAX(id) FROM events WHERE events.team_id=teams.id AND created_at < ?1),0))",
    )
    .bind(event_cutoff)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM events WHERE created_at < ?1")
        .bind(event_cutoff)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM admin_log WHERE created_at < ?1")
        .bind(event_cutoff)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    sqlx::query(
        "DELETE FROM observations WHERE account_id IN (
            SELECT remote_id FROM accounts
            WHERE deleted_at IS NOT NULL AND deleted_at < ?1
         )",
    )
    .bind(tombstone_cutoff)
    .execute(pool)
    .await?;
    sqlx::query("DELETE FROM accounts WHERE deleted_at IS NOT NULL AND deleted_at < ?1 AND merged_into IS NULL")
        .bind(tombstone_cutoff)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn schema_version(pool: &SqlitePool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await
}

#[cfg(test)]
mod transaction_tests;

#[cfg(test)]
mod upgrade_tests {
    use super::*;

    #[tokio::test]
    async fn v14_device_names_keep_valid_names_and_resolve_duplicates_per_book() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for migration in &MIGRATIONS[..14] {
            sqlx::raw_sql(migration).execute(&pool).await.unwrap();
        }
        for book in ["a", "b"] {
            sqlx::query("INSERT INTO device_books(id,enrollment,changed) VALUES(?,?,0)")
                .bind(book)
                .bind(book)
                .execute(&pool)
                .await
                .unwrap();
            for (i, label) in [
                "设备02",
                "1234567890123",
                "五个中文字",
                "书房电脑",
                "😀😀😀",
                "工作站ABC",
            ]
            .iter()
            .enumerate()
            {
                let id = format!("{book}{i}");
                sqlx::query("INSERT INTO book_devices(id,book,label,auth,principal,seen,badge) VALUES(?,?,?,?,0,0,?)")
                    .bind(&id).bind(book).bind(label).bind(&id).bind(i as i64+1).execute(&pool).await.unwrap();
            }
        }
        for _ in 0..2 {
            sqlx::raw_sql(MIGRATIONS[14]).execute(&pool).await.unwrap();
            for book in ["a", "b"] {
                let names: Vec<String> = sqlx::query_scalar(
                    "SELECT label FROM book_devices WHERE book=? ORDER BY badge",
                )
                .bind(book)
                .fetch_all(&pool)
                .await
                .unwrap();
                assert_eq!(
                    names,
                    [
                        "设备02",
                        "设备01",
                        "设备03",
                        "书房电脑",
                        "😀😀😀",
                        "工作站ABC"
                    ]
                );
            }
        }
    }

    #[tokio::test]
    async fn only_schema_21_deadlines_migrate_to_external() {
        for version in [20, 21] {
            let dir = tempfile::tempdir().unwrap();
            let config = Config {
                device_setup_hash: None,
                bind: "127.0.0.1:0".into(),
                database: dir.path().join("team.sqlite"),
                token_pepper: "cd".repeat(32),
                retention_days: 7,
            };
            let pool = connect(&config).await.unwrap();
            for migration in &MIGRATIONS[..version] {
                sqlx::raw_sql(migration).execute(&pool).await.unwrap();
            }
            sqlx::raw_sql(&format!("INSERT INTO device_books(id,enrollment,changed) VALUES('b','b',0);
              INSERT INTO book_devices(id,book,label,auth,principal,seen,badge,deadline) VALUES('d','b','qa','x',0,0,1,1234567890);
              INSERT INTO book_invitations(issuer,ticket,wrapped,expires,deadline,principal) VALUES('d','t','w',1,1234567890,0);
              PRAGMA user_version={version};")).execute(&pool).await.unwrap();
            migrate(&pool).await.unwrap();
            for table in ["book_devices", "book_invitations"] {
                let external: bool = sqlx::query_scalar(&format!("SELECT external FROM {table}"))
                    .fetch_one(&pool)
                    .await
                    .unwrap();
                assert_eq!(external, version == 21);
            }
        }
    }

    #[tokio::test]
    async fn number_reuse_upgrades_keep_team_boundaries_and_deleted_history() {
        for version in [18, 22] {
            let dir = tempfile::tempdir().unwrap();
            let config = Config {
                device_setup_hash: None,
                bind: "127.0.0.1:0".into(),
                database: dir.path().join("team.sqlite"),
                token_pepper: "cd".repeat(32),
                retention_days: 7,
            };
            let pool = connect(&config).await.unwrap();
            for migration in &MIGRATIONS[..version] {
                sqlx::raw_sql(migration).execute(&pool).await.unwrap();
            }
            sqlx::query(&format!("PRAGMA user_version = {version}"))
                .execute(&pool)
                .await
                .unwrap();
            sqlx::raw_sql(
                "INSERT INTO teams(id,name,created_at) VALUES ('a','A',0),('b','B',0);
                 INSERT INTO users(id,team_id,name,token_hash,token_prefix,created_at)
                   VALUES ('u','a','A','fake-a','a',0),('v','b','B','fake-b','b',0);
                 INSERT INTO accounts(remote_id,team_id,label,plan,owner_user_id,created_at,updated_at)
                   VALUES ('old','a','old','free','u',0,0),('live','a','live','free','u',0,0);
                 UPDATE accounts SET deleted_at=1 WHERE remote_id='old';",
            ).execute(&pool).await.unwrap();
            migrate(&pool).await.unwrap();
            migrate(&pool).await.unwrap();
            sqlx::raw_sql(
                "INSERT INTO accounts(remote_id,team_id,label,plan,owner_user_id,created_at,updated_at)
                   VALUES ('new-a','a','test','free','u',2,2),('new-b','b','test','free','v',2,2),
                          ('next-a','a','test','free','u',2,2);",
            ).execute(&pool).await.unwrap();
            let rows: Vec<(String, i64, String)> = sqlx::query_as(
                "SELECT remote_id,team_number,assignee FROM accounts ORDER BY remote_id",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            assert_eq!(
                rows,
                [
                    ("live".into(), 2, "u".into()),
                    ("new-a".into(), 1, "u".into()),
                    ("new-b".into(), 1, "v".into()),
                    ("next-a".into(), 3, "u".into()),
                    ("old".into(), 1, "u".into()),
                ]
            );
            let error = sqlx::query("UPDATE accounts SET deleted_at=NULL WHERE remote_id='old'")
                .execute(&pool)
                .await
                .unwrap_err();
            assert!(error.as_database_error().unwrap().is_unique_violation());
        }
    }

    #[tokio::test]
    async fn announcement_upgrade_preserves_the_last_ciphertext_and_book_revision() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        for sql in &MIGRATIONS[..23] {
            sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        }
        let text = r#"{"id":"test","publisher":"owner","at":42,"ciphertext":"opaque"}"#;
        sqlx::query("INSERT INTO device_books(id,enrollment,changed,version,announcement) VALUES('book','qa',0,17,?)")
            .bind(text).execute(&pool).await.unwrap();
        sqlx::raw_sql(MIGRATIONS[23]).execute(&pool).await.unwrap();
        let row:(String,String,i64,i64)=sqlx::query_as("SELECT a.root,a.envelope,b.announcement_epoch,b.version FROM book_announcements a JOIN device_books b ON b.id=a.book").fetch_one(&pool).await.unwrap();
        assert_eq!(row, ("test".into(), text.into(), 1, 17));
    }

    #[tokio::test]
    async fn both_v14_layouts_upgrade_without_losing_their_data() {
        for upstream in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let config = Config {
                device_setup_hash: None,
                bind: "127.0.0.1:0".into(),
                database: dir.path().join("team.sqlite"),
                token_pepper: "cd".repeat(32),
                retention_days: 7,
            };
            let pool = connect(&config).await.unwrap();
            for migration in MIGRATIONS[..13]
                .iter()
                .chain([&MIGRATIONS[if upstream { 15 } else { 13 }]])
            {
                sqlx::raw_sql(migration).execute(&pool).await.unwrap();
            }
            sqlx::raw_sql("INSERT INTO device_books(id,enrollment,changed) VALUES('b','b',0);
              INSERT INTO book_devices(id,book,label,auth,principal,seen,badge) VALUES('d','b','name-is-too-long','x',1,0,1);
              PRAGMA user_version=14;").execute(&pool).await.unwrap();
            if upstream {
                sqlx::query("UPDATE book_devices SET color='#123456'")
                    .execute(&pool)
                    .await
                    .unwrap();
            } else {
                sqlx::query("INSERT INTO book_leave_receipts VALUES('fixture',1)")
                    .execute(&pool)
                    .await
                    .unwrap();
            }
            migrate(&pool).await.unwrap();
            migrate(&pool).await.unwrap();
            assert_eq!(schema_version(&pool).await.unwrap(), 24);
            let (name, color): (String, Option<String>) =
                sqlx::query_as("SELECT label,color FROM book_devices")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(name, "设备01");
            assert_eq!(color.as_deref(), upstream.then_some("#123456"));
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM book_leave_receipts")
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(count, if upstream { 0 } else { 1 });
        }
    }

    #[tokio::test]
    async fn v8_snapshot_restores_committed_wal_and_can_be_upgraded_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config {
            device_setup_hash: None,
            bind: "127.0.0.1:0".into(),
            database: dir.path().join("team.sqlite"),
            token_pepper: "cd".repeat(32),
            retention_days: 7,
        };
        let pool = connect(&config).await.unwrap();
        for migration in &MIGRATIONS[..8] {
            sqlx::raw_sql(migration).execute(&pool).await.unwrap();
        }
        sqlx::query("PRAGMA user_version = 8")
            .execute(&pool)
            .await
            .unwrap();
        let team = create_team(&pool, "Upgrade QA").await.unwrap();
        create_user_with_role(&pool, &team.id, "Owner", "synthetic-hash", "QA", "owner")
            .await
            .unwrap();
        migrate(&pool).await.unwrap();
        migrate(&pool).await.unwrap();
        assert_eq!(schema_version(&pool).await.unwrap(), 24);
        let copies: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("pre-v8-to-v24-")
            })
            .collect();
        assert_eq!(copies.len(), 1);
        let snapshot = copies[0].path().join("snapshot.sqlite");
        config.database = dir.path().join("restore.sqlite");
        std::fs::copy(snapshot, &config.database).unwrap();
        let restored = connect(&config).await.unwrap();
        assert_eq!(schema_version(&restored).await.unwrap(), 8);
        assert_eq!(
            find_user_by_hash(&restored, "synthetic-hash")
                .await
                .unwrap()
                .unwrap()
                .team_id,
            team.id
        );
        migrate(&restored).await.unwrap();
        assert_eq!(schema_version(&restored).await.unwrap(), 24);
        assert!(!crate::grades::enabled(&restored, &team.id).await.unwrap());
    }
}
