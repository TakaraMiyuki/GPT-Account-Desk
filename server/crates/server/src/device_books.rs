mod announcements;
mod deltas;
mod distribution;
mod monitors;
pub(crate) mod turns;
use crate::{auth::hash_token, error::ApiError, state::AppState};
use account_desk_protocol::now_seconds;
use axum::{extract::State, http::HeaderMap, Json};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
type Registry = BTreeMap<String, [String; 2]>;
const IDLE_MANAGER: &str = "idle";
const PAIR_CODE_LIFETIME_SECS: i64 = 10 * 60;
#[derive(Default, serde::Serialize, Deserialize)]
struct Claim {
    steward: Option<String>,
    pending: BTreeSet<String>,
    #[serde(default)]
    approved: BTreeSet<String>,
    #[serde(default)]
    history: Vec<Value>,
    #[serde(default)]
    introduced: Option<i64>,
    #[serde(default)]
    merged: BTreeSet<String>,
}
impl Claim {
    fn return_to(&mut self, now: i64, target: &str) {
        if let Some(previous) = self.steward.replace(target.to_owned()) {
            self.log(now, "return", &previous, Some(target));
        }
    }

    fn log(&mut self, at: i64, kind: &str, actor: &str, target: Option<&str>) {
        self.history
            .push(json!({"at":at,"kind":kind,"actor":actor,"target":target}));
        if self.history.len() > 64 {
            self.history.remove(0);
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resolution {
    group: String,
    keep: String,
    manager: String,
    receipt: Option<String>,
    #[serde(default)]
    direct: bool,
}
fn contains(reg: &Registry, tag: &str) -> bool {
    reg.values().any(|p| p[1] == tag)
}
type Claims = BTreeMap<String, Claim>;

async fn save_claims(
    db: &mut sqlx::SqliteConnection,
    book: &str,
    raw: &str,
    claims: &Claims,
) -> Result<(), ApiError> {
    let encoded = serde_json::to_string(claims).map_err(ApiError::internal)?;
    if encoded != raw {
        sqlx::query("UPDATE device_books SET claims=? WHERE id=?")
            .bind(encoded)
            .bind(book)
            .execute(db)
            .await?;
    }
    Ok(())
}

fn duplicate(reg: &Registry, tag: &str) -> bool {
    reg.values().filter(|pair| pair[1] == tag).take(2).count() == 2
}
fn check_end(end: Option<i64>, now: i64) -> Result<(), ApiError> {
    if end.is_some_and(|e| e <= now || e > 253402300799) {
        return Err(ApiError::bad_request("合同到期时间无效。"));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutSync {
    publish: Option<String>,
    #[serde(default)]
    clear: bool,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Create {
        setup: String,
        name: String,
    },
    Join {
        ticket: String,
        name: String,
    },
    Pair {
        ticket: String,
        wrapped: String,
        #[serde(default)]
        primary: bool,
        external: Option<bool>,
        end: Option<i64>,
    },
    Cancel,
    Leave,
    Suspend {
        id: String,
        suspended: bool,
    },
    Access {
        id: String,
        #[serde(default)]
        primary: bool,
        external: Option<bool>,
        end: Option<i64>,
    },
    Claim {
        group: String,
    },
    Retract {
        group: String,
    },
    ClearClaims {
        #[serde(default)]
        group: Option<String>,
    },
    Review {
        group: String,
        id: String,
        approve: bool,
    },
    Remove {
        id: String,
    },
    RenameDevice {
        id: String,
        expected: String,
        name: String,
    },
    Rename {
        name: String,
    },
    Color {
        #[serde(default)]
        color: Option<String>,
    },
    Bulletin {
        action: announcements::Action,
    },
    PublishAnnouncement {
        ciphertext: String,
    },
    Distribute {
        id: String,
        version: i64,
        #[serde(rename = "sampleCount")]
        sample_count: i64,
        expected: BTreeSet<String>,
        copies: distribution::Copies,
    },
    RefreshCopies {
        version: i64,
        #[serde(rename = "sampleCount")]
        sample_count: i64,
        copies: distribution::Copies,
    },
    PrepareSync {
        version: i64,
        #[serde(rename = "deltaCount")]
        delta_count: i64,
    },
    Sync {
        version: i64,
        payload: Option<String>,
        delta: Option<String>,
        #[serde(default)]
        samples: bool,
        #[serde(rename = "deltaCount")]
        delta_count: Option<i64>,
        registry: Option<Registry>,
        #[serde(default, rename = "legacyManagers")]
        legacy_managers: Option<BTreeMap<String, String>>,
        resolve: Option<Box<Resolution>>,
        performance: Option<String>,
        #[serde(rename = "badgeOnly")]
        badge_only: Option<String>,
        layout: Option<LayoutSync>,
        monitor: Option<monitors::Offer>,
    },
}

fn label(name: &str) -> Result<&str, ApiError> {
    let name = name.trim();
    if name.is_empty() || name.len() > 12 || name.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "设备名称须为 1 至 12 个 UTF-8 字节。",
        ));
    }
    Ok(name)
}
async fn rename_device(
    db: &mut sqlx::SqliteConnection,
    book: &str,
    id: &str,
    name: &str,
    now: i64,
) -> Result<(), ApiError> {
    let next = label(name)?;
    // Reclaim an expired label in the same transaction as the rename.
    sqlx::query("UPDATE book_devices SET label='expired-device-'||id WHERE book=? AND deadline<=? AND label=?")
        .bind(book).bind(now).bind(next).execute(&mut *db).await?;
    let changed = sqlx::query("UPDATE OR IGNORE book_devices SET label=? WHERE book=? AND id=?")
        .bind(next)
        .bind(book)
        .bind(id)
        .execute(db)
        .await?;
    if changed.rows_affected() != 1 {
        return Err(ApiError::conflict("设备名称已存在。"));
    }
    Ok(())
}

fn envelope(text: &str, limit: usize) -> Result<(), ApiError> {
    if text.len() > limit || !B64.decode(text).is_ok_and(|data| data.len() >= 29) {
        return Err(ApiError::bad_request("加密包损坏或过大。"));
    }
    Ok(())
}
fn proof(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())
}
fn device_color(color: Option<String>) -> Result<Option<String>, ApiError> {
    match color.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) => {
            let value = value.to_ascii_lowercase();
            if value.len() == 7
                && value.starts_with('#')
                && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
            {
                Ok(Some(value))
            } else {
                Err(ApiError::bad_request("颜色格式应为 #RRGGBB。"))
            }
        }
    }
}

fn auth_digest(state: &AppState, headers: &HeaderMap) -> Result<String, ApiError> {
    let key = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .filter(|s| proof(s))
        .ok_or_else(ApiError::unauthorized)?;
    Ok(hash_token(&state.pepper, &format!("personal-v1:{key}")))
}

pub async fn handle(
    State(state): State<AppState>,
    headers: HeaderMap,
    admitted: Option<axum::Extension<turns::Admitted>>,
    Json(action): Json<Request>,
) -> Result<Json<Value>, ApiError> {
    let digest = auth_digest(&state, &headers)?;
    let prepare = matches!(&action, Request::PrepareSync { .. });
    if prepare && admitted.is_some() {
        return Err(ApiError::bad_request("重复申请上传。"));
    }
    let write = prepare
        || matches!(
            &action,
            Request::Sync {
                payload: Some(_),
                ..
            } | Request::Sync { delta: Some(_), .. }
        );
    let mut queued = None;
    // A legacy client's full sync pull includes a layout offer. Hold that
    // pull behind a slow writer so it starts from the committed revision.
    // Heartbeats and control operations never wait on the write queue.
    let legacy_pull = !headers.contains_key("x-account-desk-turns")
        && matches!(
            &action,
            Request::Sync {
                layout: Some(_),
                ..
            }
        );
    if admitted.is_none() && (write || legacy_pull) {
        if prepare {
            // Release any stale reservation held by this same device so a retry after local edit never self-deadlocks 25s.
            state.writes.release_owner(&digest)?;
        }
        if let Some(book) = turns::book_for(&state, &digest).await? {
            queued = Some((book.clone(), state.writes.acquire(&book).await?));
        }
    }
    let now = now_seconds();
    let mut tx = if matches!(&action,Request::Bulletin{action} if action.read_only()) {
        state.pool.begin().await?
    } else {
        crate::db::begin_immediate(&state.pool).await?
    };
    let current: Option<(String, String, bool)> =
        sqlx::query_as("SELECT id,book,principal FROM book_devices WHERE auth=?")
            .bind(&digest)
            .fetch_optional(&mut *tx)
            .await?;
    if matches!(&action, Request::Join { .. } | Request::Leave) {
        sqlx::query("DELETE FROM book_join_receipts WHERE expires<=?")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM book_leave_receipts WHERE expires<=?")
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    if current.is_none()
        && matches!(&action, Request::Leave)
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM book_leave_receipts WHERE auth=? AND expires>?)",
        )
        .bind(&digest)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?
    {
        tx.commit().await?;
        return Ok(Json(json!({"left":true})));
    }
    let mut wrapped = None::<String>;
    let mut known = -1;
    let mut backfill = None;
    let (device, book, principal) = if let Some(device) = current {
        if let Request::Join { ticket, .. } = &action {
            wrapped = sqlx::query_scalar(
                "SELECT wrapped FROM book_join_receipts WHERE device=? AND ticket=? AND expires>?",
            )
            .bind(&device.0)
            .bind(hash_token(&state.pepper, ticket))
            .bind(now)
            .fetch_optional(&mut *tx)
            .await?;
        }
        device
    } else {
        if !state.rate_limit.allow("device-enrollment") {
            return Err(ApiError::rate_limited());
        }
        let device = Uuid::new_v4().to_string();
        let (book, name, primary, deadline, external) = match &action {
            Request::Create { setup, name } => {
                let hash = hex::encode(Sha256::digest(setup.as_bytes()));
                if !proof(setup) || state.enrollment_hash.as_ref() != Some(&hash) {
                    return Err(ApiError::forbidden());
                }
                let id = Uuid::new_v4().to_string();
                let created = sqlx::query(
                    "INSERT OR IGNORE INTO device_books(id,enrollment,changed) VALUES(?,?,?)",
                )
                .bind(&id)
                .bind(hash)
                .bind(now)
                .execute(&mut *tx)
                .await?;
                if created.rows_affected() == 0 {
                    return Err(ApiError::conflict("该开通码已使用。"));
                }
                (id, label(name)?, true, None, false)
            }
            Request::Join { ticket, name } if proof(ticket) => {
                let hash = hash_token(&state.pepper, ticket);
                let (id, box_,end,primary,external): (String,String,Option<i64>,bool,bool)=sqlx::query_as(
                    "SELECT d.book,i.wrapped,i.deadline,i.principal,i.external FROM book_invitations i JOIN book_devices d ON d.id=i.issuer WHERE d.principal=1 AND i.ticket=? AND i.expires>? AND (i.deadline IS NULL OR i.deadline>?)"
                ).bind(&hash).bind(now).bind(now).fetch_optional(&mut *tx).await?.ok_or_else(ApiError::forbidden)?;
                sqlx::query("DELETE FROM book_invitations WHERE ticket=?")
                    .bind(hash)
                    .execute(&mut *tx)
                    .await?;
                wrapped = Some(box_);
                (id, label(name)?, primary, end, external)
            }
            _ => return Err(ApiError::unauthorized()),
        };
        // Keep an expired token distinguishable from a live token, but release its name.
        sqlx::query("UPDATE book_devices SET label='expired-device-'||id WHERE book=? AND deadline<=? AND label=?")
            .bind(&book).bind(now).bind(name).execute(&mut *tx).await?;
        let badge: i64 = sqlx::query_scalar(
            "UPDATE device_books SET last_badge=last_badge+1 WHERE id=? RETURNING last_badge",
        )
        .bind(&book)
        .fetch_one(&mut *tx)
        .await?;
        let added=sqlx::query("INSERT OR IGNORE INTO book_devices(id,book,auth,label,principal,seen,deadline,joined,badge,external) VALUES(?,?,?,?,?,?,?,?,?,?)")
            .bind(&device).bind(&book).bind(&digest).bind(name).bind(primary).bind(now).bind(deadline).bind(now).bind(badge).bind(external).execute(&mut *tx).await?;
        if added.rows_affected() == 0 {
            return Err(ApiError::conflict("设备名称已存在。"));
        }
        if let (Request::Join { ticket, .. }, Some(value)) = (&action, &wrapped) {
            sqlx::query(
                "INSERT INTO book_join_receipts(device,ticket,wrapped,expires) VALUES(?,?,?,?)",
            )
            .bind(&device)
            .bind(hash_token(&state.pepper, ticket))
            .bind(value)
            .bind(now + 86400)
            .execute(&mut *tx)
            .await?;
        }
        (device, book, primary)
    };
    let (deadline, suspended, restricted): (Option<i64>, bool, bool) =
        sqlx::query_as("SELECT deadline,suspended,external FROM book_devices WHERE id=?")
            .bind(&device)
            .fetch_one(&mut *tx)
            .await?;
    if deadline.is_some_and(|e| e <= now) {
        return Err(ApiError::new(
            axum::http::StatusCode::GONE,
            "expired",
            "设备合同已到期。",
        ));
    }
    if suspended && !matches!(action, Request::Leave) {
        return Err(ApiError::new(
            axum::http::StatusCode::LOCKED,
            "suspended",
            "团队库访问已冻结。",
        ));
    }
    let supports_announcements = announcements::supported(&headers);
    if !supports_announcements
        && matches!(
            action,
            Request::Bulletin { .. } | Request::PublishAnnouncement { .. }
        )
    {
        return Err(ApiError::bad_request(
            "团队公告需要账号簿 v2.5.0 或更高版本。",
        ));
    }
    if let Request::Bulletin { action } = action {
        if !state.rate_limit.allow(&device) {
            return Err(ApiError::rate_limited());
        }
        let reply = announcements::handle(
            &mut tx,
            &book,
            &device,
            principal && deadline.is_none() && !restricted,
            now,
            action,
        )
        .await?;
        tx.commit().await?;
        return Ok(Json(reply));
    }
    // Authorization follows the authenticated membership on every operation,
    // including join retries, heartbeats, and requests with a forged cursor.
    // dev.19 used a deadline alone to create restricted invitations.
    // Do not silently grant full access if that client still requests one.
    let external_flag = |end: Option<i64>, external: Option<bool>| -> Result<bool, ApiError> {
        if external == Some(true) && end.is_none()
            || end.is_some()
                && external.is_none()
                && headers.contains_key("x-account-desk-distribution")
        {
            return Err(ApiError::bad_request(
                "请升级客户端并确认 K6 或 K2 权限和合同。",
            ));
        }
        Ok(external.unwrap_or(false))
    };
    if restricted {
        match &action {
            Request::Join { .. }
            | Request::Leave
            | Request::Rename { .. }
            | Request::Color { .. } => {}
            Request::Sync {
                payload: None,
                delta: None,
                registry: None,
                resolve: None,
                legacy_managers: None,
                ..
            } => {}
            _ => return Err(ApiError::forbidden()),
        }
        if matches!(action, Request::Sync { .. } | Request::Join { .. })
            && !headers
                .get("x-account-desk-distribution")
                .is_some_and(|v| v == "1")
        {
            // Older clients understand suspension and park their full cached vault.
            return Err(ApiError::new(
                axum::http::StatusCode::LOCKED,
                "suspended",
                "请升级客户端以接收分发账号。",
            ));
        }
    }
    let capable = headers
        .get("x-account-desk-delta")
        .is_some_and(|v| v == "1");
    if matches!(
        action,
        Request::Sync { .. } | Request::Create { .. } | Request::Join { .. }
    ) {
        sqlx::query("UPDATE book_devices SET delta_v1=? WHERE id=? AND delta_v1!=?")
            .bind(capable)
            .bind(&device)
            .bind(capable)
            .execute(&mut *tx)
            .await?;
    }
    let mut head = deltas::Head::load(&mut tx, &book, now).await?;
    if admitted
        .as_ref()
        .is_some_and(|axum::Extension(turns::Admitted(id))| id != &book)
        || queued.as_ref().is_some_and(|(id, _)| *id != book)
    {
        return Err(ApiError::forbidden());
    }
    if let Request::PrepareSync {
        version,
        delta_count,
    } = &action
    {
        if !capable {
            return Err(ApiError::bad_request("请先协商增量同步。"));
        }
        if !state.rate_limit.allow(&device) {
            return Err(ApiError::rate_limited());
        }
        if *version != head.version || *delta_count != head.count {
            return Ok(Json(
                json!({"book":book,"device":device,"version":head.version,"deltaCount":head.count,"writeTurn":null}),
            ));
        }
        let (_, ticket) = queued.ok_or_else(deltas::conflict)?;
        tx.commit().await?;
        let turn = state.writes.reserve(digest, ticket)?;
        return Ok(Json(
            json!({"book":book,"device":device,"version":version,"deltaCount":delta_count,"writeTurn":turn}),
        ));
    }
    if !restricted && !capable && head.has_rows() && matches!(action, Request::Sync { .. }) {
        // A downgrade or newly paired old client needs a compatible checkpoint.
        // Never give it a stale snapshot tagged with the latest version.
        tx.commit().await?;
        return Err(deltas::conflict());
    }
    let (index, raw, message, mut epoch): (Option<String>, String, Option<String>, i64) =
        sqlx::query_as(
            "SELECT registry,claims,CASE WHEN ? THEN announcement END,announcement_epoch FROM device_books WHERE id=?",
        )
        .bind(supports_announcements)
        .bind(&book)
        .fetch_one(&mut *tx)
        .await?;
    let mut registry: Option<Registry> = index
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(ApiError::internal)?;
    let mut claims: Claims = serde_json::from_str(&raw).map_err(ApiError::internal)?;
    if !state.rate_limit.allow(&device) {
        return Err(ApiError::rate_limited());
    }
    let mut announcement: Option<Value> = message
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(ApiError::internal)?;
    let mut monitor = None;
    let mut read_layouts = false;
    let mut heartbeat = false;
    let invitation = matches!(&action, Request::Pair { .. } | Request::Cancel);
    let sample_cursor = if head.has_rows() { 0 } else { head.count };
    match action {
        Request::Distribute {
            id,
            version,
            sample_count,
            expected,
            copies,
        } if deadline.is_none() => {
            if version != head.version || sample_count != sample_cursor {
                return Err(deltas::conflict());
            }
            distribution::replace(&mut tx, &book, &id, now, expected, &copies).await?;
            distribution::refresh(&mut tx, &book, registry.as_ref(), copies).await?;
            known = version;
        }
        Request::RefreshCopies {
            version,
            sample_count,
            copies,
        } if deadline.is_none() => {
            if version != head.version || sample_count != sample_cursor {
                return Err(deltas::conflict());
            }
            distribution::refresh(&mut tx, &book, registry.as_ref(), copies).await?;
            tx.commit().await?;
            return Ok(Json(json!({"refreshed":true})));
        }
        Request::PublishAnnouncement { ciphertext } if principal => {
            envelope(&ciphertext, 12 * 1024)?;
            let latest = json!({
                "id": Uuid::new_v4().to_string(), "publisher": device,
                "at": now, "ciphertext": ciphertext
            });
            epoch = announcements::append(&mut tx, &book, &latest, None, None, &[]).await?;
            announcement = Some(latest);
        }
        Request::Create { .. } if principal => {}
        Request::Join { .. } if wrapped.is_some() => {}
        Request::Pair {
            ticket,
            wrapped,
            end,
            primary,
            external,
        } if principal && proof(&ticket) && !(primary && end.is_some()) => {
            check_end(end, now)?;
            let external = external_flag(end, external)?;
            envelope(&wrapped, 512)?;
            if !external && head.has_rows() {
                return Err(ApiError::conflict("配对前需要合并增量记录。"));
            }
            let expires = (now + PAIR_CODE_LIFETIME_SECS).min(end.unwrap_or(i64::MAX));
            sqlx::query("INSERT INTO book_invitations(issuer,ticket,wrapped,expires,deadline,principal,external) VALUES(?,?,?,?,?,?,?) ON CONFLICT(issuer) DO UPDATE SET ticket=excluded.ticket,wrapped=excluded.wrapped,expires=excluded.expires,deadline=excluded.deadline,principal=excluded.principal,external=excluded.external")
                .bind(&device).bind(hash_token(&state.pepper,&ticket)).bind(wrapped).bind(expires).bind(end).bind(primary).bind(external)
                .execute(&mut *tx).await?;
        }
        Request::Cancel if principal => {
            sqlx::query("DELETE FROM book_invitations WHERE issuer=?")
                .bind(&device)
                .execute(&mut *tx)
                .await?;
        }
        Request::Leave => {
            let deleted=sqlx::query("DELETE FROM book_devices WHERE book=? AND id=? AND (principal=0 OR EXISTS(SELECT 1 FROM book_devices WHERE book=? AND principal=1 AND id<>?))")
                .bind(&book).bind(&device).bind(&book).bind(&device).execute(&mut *tx).await?;
            if deleted.rows_affected() != 1 {
                return Err(ApiError::forbidden());
            }
            distribution::remove_orphans(&mut tx, &book).await?;
            // Leave returns before normal sync cleanup. Commit ownership and the
            // receipt together, even when no remaining device is online.
            for claim in claims.values_mut() {
                claim.pending.remove(&device);
                claim.approved.remove(&device);
                if claim.steward.as_ref() == Some(&device) {
                    claim.return_to(now, IDLE_MANAGER);
                }
            }
            save_claims(&mut tx, &book, &raw, &claims).await?;
            sqlx::query("INSERT OR REPLACE INTO book_leave_receipts(auth,expires) VALUES(?,?)")
                .bind(&digest)
                .bind(now + 86400)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(Json(json!({"left":true})));
        }
        Request::Suspend { id, suspended } if deadline.is_none() => {
            let changed = sqlx::query(
                "UPDATE book_devices SET suspended=? WHERE book=? AND id=? AND principal=0 AND deadline>?",
            )
            .bind(suspended)
            .bind(&book)
            .bind(&id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            if changed.rows_affected() != 1 {
                let target: Option<(bool, Option<i64>)> = sqlx::query_as(
                    "SELECT principal,deadline FROM book_devices WHERE book=? AND id=?",
                )
                .bind(&book)
                .bind(&id)
                .fetch_optional(&mut *tx)
                .await?;
                match target {
                    Some((true, _)) | Some((_, None)) => return Err(ApiError::forbidden()),
                    // Already expired or removed: suspending is idempotent, unsuspending reports changed state.
                    _ if suspended => {}
                    _ => return Err(ApiError::conflict("设备列表已变化，请刷新后重试。")),
                }
            }
        }
        Request::Remove { id } if principal => {
            let deleted =
                sqlx::query("DELETE FROM book_devices WHERE id=? AND book=? AND principal=0")
                    .bind(&id)
                    .bind(&book)
                    .execute(&mut *tx)
                    .await?;
            if deleted.rows_affected() != 1 {
                let is_principal: Option<bool> =
                    sqlx::query_scalar("SELECT principal FROM book_devices WHERE id=? AND book=?")
                        .bind(&id)
                        .bind(&book)
                        .fetch_optional(&mut *tx)
                        .await?;
                if is_principal == Some(true) {
                    return Err(ApiError::forbidden());
                }
                // Already removed concurrently or via Leave: idempotent success.
            } else {
                distribution::remove_orphans(&mut tx, &book).await?;
            }
        }
        Request::Rename { name } => {
            rename_device(&mut tx, &book, &device, &name, now).await?;
        }
        Request::RenameDevice { id, expected, name }
            if principal && deadline.is_none() && id != device =>
        {
            // Caller and target roles are read inside the same immediate transaction.
            let current: String = sqlx::query_scalar(
                "SELECT label FROM book_devices WHERE book=? AND id=? AND principal=0 AND (deadline IS NULL OR deadline>?)",
            )
            .bind(&book).bind(&id).bind(now).fetch_optional(&mut *tx).await?
            .ok_or_else(ApiError::forbidden)?;
            if current != expected {
                return Err(ApiError::conflict("设备名称已变化。"));
            }
            rename_device(&mut tx, &book, &id, &name, now).await?;
        }
        Request::Color { color } => {
            let color = device_color(color)?;
            let changed = sqlx::query("UPDATE book_devices SET color=? WHERE id=? AND book=?")
                .bind(color)
                .bind(&device)
                .bind(&book)
                .execute(&mut *tx)
                .await?;
            if changed.rows_affected() != 1 {
                return Err(ApiError::forbidden());
            }
        }
        Request::Access {
            id,
            end,
            primary,
            external,
        } if principal && id != device && !(primary && end.is_some()) => {
            check_end(end, now)?;
            let explicit = external.is_some();
            let external = external_flag(end, external)?;
            let changed=sqlx::query("UPDATE book_devices SET deadline=?,principal=?,external=? WHERE book=? AND id=? AND suspended=0 AND (deadline IS NULL OR deadline>?) AND (external=0 OR ?)")
            .bind(end).bind(primary).bind(external).bind(&book).bind(&id).bind(now).bind(explicit).execute(&mut *tx).await?;
            if changed.rows_affected() != 1 {
                return Err(ApiError::forbidden());
            }
            if !external {
                sqlx::query("DELETE FROM book_grants WHERE device=?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
                distribution::remove_orphans(&mut tx, &book).await?;
            } else {
                sqlx::query("UPDATE book_devices SET cluster_layout=NULL WHERE id=?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
            }
            // A demoted issuer must not retain an outstanding pairing ticket.
            if !primary {
                sqlx::query("DELETE FROM book_invitations WHERE issuer=?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        Request::Claim { group } => {
            if !registry.as_ref().is_some_and(|r| contains(r, &group)) {
                return Err(ApiError::conflict("认领数据已变化。"));
            }
            let c = claims.entry(group).or_default();
            if c.pending.insert(device.clone()) {
                c.log(now, "request", &device, None);
            }
        }
        Request::Retract { group } => {
            if let Some(c) = claims.get_mut(&group) {
                if c.pending.remove(&device) {
                    c.approved.remove(&device);
                    c.log(now, "cancel", &device, None);
                }
            }
        }
        Request::ClearClaims { group } if deadline.is_none() => {
            for (tag, c) in claims.iter_mut() {
                if group.as_ref().is_some_and(|wanted| wanted != tag) {
                    continue;
                }
                if c.pending.is_empty() && c.approved.is_empty() {
                    continue;
                }
                c.pending.clear();
                c.approved.clear();
                c.log(now, "cancel", &device, None);
            }
        }
        Request::Review { group, id, approve } if deadline.is_none() && device != id => {
            if !approve {
                if let Some(c) = claims.get_mut(&group) {
                    if c.pending.remove(&id) {
                        c.approved.remove(&id);
                        c.log(now, "reject", &device, Some(&id));
                    }
                }
            } else {
                let c = claims
                    .get_mut(&group)
                    .ok_or_else(|| ApiError::conflict("认领数据已变化。"))?;
                if !c.pending.contains(&id) {
                    return Err(ApiError::conflict("认领数据已变化。"));
                }
                if c.approved.insert(id.clone()) {
                    c.log(now, "approve", &device, Some(&id));
                }
            }
        }
        Request::Sync {
            version,
            payload,
            delta,
            samples,
            delta_count,
            registry: proposed,
            legacy_managers,
            resolve,
            performance,
            badge_only,
            layout,
            monitor: offer,
        } => {
            if !restricted {
                monitor = offer;
                // Opt in only for a presence pull. Old servers ignore the header.
                // K2 must still receive any changed or revoked deliveries.
                heartbeat = capable
                    && headers
                        .get("x-account-desk-heartbeat")
                        .is_some_and(|v| v == "1")
                    && payload.is_none()
                    && delta.is_none()
                    && delta_count.is_none()
                    && proposed.is_none()
                    && legacy_managers.is_none()
                    && resolve.is_none()
                    && layout.is_none();
            }
            known = version;
            if samples && delta.is_none()
                || delta.is_some()
                    && (payload.is_some()
                        || !capable
                        || registry.is_none()
                        || legacy_managers.is_some())
            {
                return Err(ApiError::bad_request("增量参数无效。"));
            }
            if capable
                && (delta.is_some() || payload.is_some())
                && delta_count.unwrap_or(0) != head.count
            {
                return Err(deltas::conflict());
            }
            if let Some(cipher) = &delta {
                envelope(cipher, deltas::LIMIT)?;
                if !head.accepts(version, samples, cipher.len()) {
                    return Err(deltas::conflict());
                }
                if samples && (proposed.is_some() || resolve.is_some()) {
                    return Err(ApiError::bad_request("观测更新不能更改账号索引。"));
                }
                head.append(&mut tx, &book, samples, cipher).await?;
            }
            if legacy_managers.is_some() {
                if deadline.is_some()
                    || payload.is_some()
                    || proposed.is_some()
                    || resolve.is_some()
                {
                    return Err(ApiError::forbidden());
                }
                backfill = legacy_managers;
            }
            if let Some(layout) = layout.filter(|_| !restricted) {
                read_layouts = true;
                if let Some(ref cipher) = layout.publish {
                    envelope(cipher, 48 * 1024)?;
                }
                if layout.clear || layout.publish.is_some() {
                    sqlx::query("UPDATE book_devices SET cluster_layout=? WHERE book=? AND id=?")
                        .bind(if layout.clear { None } else { layout.publish })
                        .bind(&book)
                        .bind(&device)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            if let Some(cipher) = performance {
                envelope(&cipher, 2048)?;
                if let Some(value) = &badge_only {
                    envelope(value, 2048)?;
                }
                sqlx::query(
                    "UPDATE book_devices SET performance=?,badge_only=? WHERE book=? AND id=?",
                )
                .bind(cipher)
                .bind(badge_only)
                .bind(&book)
                .bind(&device)
                .execute(&mut *tx)
                .await?;
            }
            if payload.is_some() || (delta.is_some() && !samples) {
                if let Some(cipher) = &payload {
                    envelope(cipher, 4 * 1024 * 1024)?;
                }
                let next = proposed
                    .or_else(|| delta.as_ref().and(registry.clone()))
                    .ok_or_else(|| ApiError::bad_request("请升级客户端。"))?;
                let mut numbers = BTreeSet::new();
                if next.iter().any(|(id, [n, g])| {
                    Uuid::parse_str(id).is_err()
                        || !proof(n)
                        || !proof(g)
                        || !numbers.insert(n.to_ascii_lowercase())
                }) {
                    return Err(ApiError::conflict("账号编号重复或索引无效。"));
                }
                if deadline.is_some() && registry.is_none() {
                    return Err(ApiError::forbidden());
                }
                let can_manage = |claim: Option<&Claim>| {
                    deadline.is_none() || claim.and_then(|c| c.steward.as_ref()) == Some(&device)
                };
                let empty = Registry::new();
                let old = registry.as_ref().unwrap_or(&empty);
                // Keep the history and the steward when the manager changes an email.
                for (id, [_, g]) in &next {
                    if let Some([_, prev]) = old.get(id).filter(|p| p[1] != *g) {
                        if contains(old, g)
                            || duplicate(old, prev)
                            || !can_manage(claims.get(prev))
                            || claims.get(prev).is_some_and(|c| !c.pending.is_empty())
                        {
                            return Err(ApiError::forbidden());
                        }
                        let mut moved = claims.remove(prev).unwrap_or_default();
                        moved.log(now, "email", &device, None);
                        claims.insert(g.clone(), moved);
                    }
                }
                let mut groups = BTreeMap::<&str, usize>::new();
                for pair in next.values() {
                    *groups.entry(&pair[1]).or_default() += 1;
                }
                for (id, [n, g]) in &next {
                    // A v10 payload can arrive without an index. Its first index
                    // describes existing records, including any historical duplicates.
                    if registry.is_some()
                        && groups[g.as_str()] > 1
                        && old.get(id).is_none_or(|prev| prev[1] != *g)
                    {
                        return Err(ApiError::conflict("已有同名账号，请先认领。"));
                    }
                    // A new book can lose its first publisher before any legacy
                    // backfill. Never infer ownership for a pre-existing snapshot.
                    if (registry.is_some() || (version == 0 && groups[g.as_str()] == 1))
                        && !old.contains_key(id)
                        && !contains(old, g)
                    {
                        let c = claims.entry(g.clone()).or_default();
                        c.introduced = Some(now);
                        c.steward = Some(device.clone());
                        c.log(now, "publish", &device, None);
                    }
                    if old.get(id).is_some_and(|p| p[0] != *n) {
                        let c = claims.entry(g.clone()).or_default();
                        if duplicate(old, g) || !c.pending.is_empty() || !can_manage(Some(c)) {
                            return Err(ApiError::forbidden());
                        }
                        c.log(now, "number", &device, None);
                    }
                }
                for (id, [_, g]) in old {
                    // Rebinding was authorized above and moved the claim to the new tag.
                    if next.contains_key(id) {
                        continue;
                    }
                    if resolve.as_ref().is_some_and(|r| r.group == *g) {
                        continue;
                    }
                    if duplicate(old, g)
                        || !can_manage(claims.get(g))
                        || claims.get(g).is_some_and(|c| !c.pending.is_empty())
                    {
                        return Err(ApiError::forbidden());
                    }
                }
                if let Some(Resolution {
                    group,
                    keep,
                    manager,
                    receipt,
                    direct,
                }) = resolve.map(|item| *item)
                {
                    if old.get(&keep).is_none_or(|p| p[1] != group)
                        || old.get(&keep) != next.get(&keep)
                        || groups.get(group.as_str()) != Some(&1)
                        || old
                            .iter()
                            .any(|(id, p)| p[1] == group && id != &keep && next.contains_key(id))
                    {
                        return Err(ApiError::conflict("认领数据已变化。"));
                    }
                    let c = claims.entry(group.clone()).or_default();
                    let legacy = duplicate(old, &group);
                    // Idle is a valid manager sentinel: the account belongs to no device.
                    let idle = manager == IDLE_MANAGER;
                    let active: bool = idle
                        || sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM book_devices WHERE book=? AND id=? AND external=0 AND (deadline IS NULL OR deadline>?))")
                            .bind(&book)
                            .bind(&manager)
                            .bind(now)
                            .fetch_one(&mut *tx)
                            .await?;
                    // Permanent devices can commit a reviewed local duplicate in this
                    // transaction. A temporary device always needs a recorded approval.
                    if direct && (deadline.is_some() || receipt.is_none()) {
                        return Err(ApiError::forbidden());
                    }
                    let claiming = direct || c.pending.contains(&device);
                    // A candidate may link to the existing steward, never assign a third party.
                    let retaining = manager != device
                        && manager != IDLE_MANAGER
                        && receipt.is_some()
                        && claiming
                        && c.steward.as_ref() == Some(&manager);
                    let permitted = if legacy {
                        deadline.is_none() && !direct && receipt.is_none()
                    } else if claiming {
                        (deadline.is_none() || c.approved.contains(&device))
                            && (manager == device || retaining)
                    } else {
                        receipt.is_none() && c.pending.is_empty() && can_manage(Some(c))
                    };
                    if !active || !permitted {
                        return Err(ApiError::forbidden());
                    }
                    c.merged.extend(
                        old.iter()
                            .filter(|(id, p)| p[1] == group && **id != keep)
                            .map(|(id, _)| id.clone()),
                    );
                    c.log(
                        now,
                        if retaining {
                            "link"
                        } else if legacy {
                            "merge"
                        } else if claiming {
                            "claim"
                        } else {
                            "transfer"
                        },
                        &device,
                        Some(&manager),
                    );
                    if let Some(receipt) = receipt {
                        if Uuid::parse_str(&receipt).is_err()
                            || !claiming
                            || (device != manager && !retaining)
                        {
                            return Err(ApiError::forbidden());
                        }
                        if let Some(event) = c.history.last_mut() {
                            event["receipt"] = json!(receipt);
                        }
                    }
                    c.steward = Some(manager);
                    if direct {
                        c.pending.remove(&device);
                        c.approved.remove(&device);
                    } else {
                        c.pending.clear();
                        c.approved.clear();
                    }
                }
                distribution::prune(&mut tx, &book, old, &next).await?;
                let encoded = serde_json::to_string(&next).map_err(ApiError::internal)?;
                registry = Some(next);
                if payload.is_some() && capable && head.count > 0 {
                    sqlx::query("DELETE FROM book_deltas WHERE book=?")
                        .bind(&book)
                        .execute(&mut *tx)
                        .await?;
                }
                let changed=sqlx::query("UPDATE device_books SET payload=COALESCE(?,payload), registry=?, version=version+1, changed=? WHERE id=? AND version=?")
                    .bind(payload).bind(encoded).bind(now).bind(&book).bind(version).execute(&mut *tx).await?;
                if changed.rows_affected() == 0 {
                    return Err(ApiError::conflict("另一台设备刚完成同步，请重试。"));
                }
                known += 1;
                head = deltas::Head::load(&mut tx, &book, now).await?;
            }
        }
        _ => return Err(ApiError::forbidden()),
    }
    sqlx::query("UPDATE book_devices SET seen=? WHERE id=? AND seen<?")
        .bind(now)
        .bind(&device)
        .bind(now - 30)
        .execute(&mut *tx)
        .await?;
    // The issuer only updates invitation and device metadata. A joining
    // device still needs the account data for its initial sync.
    let include_book = !heartbeat && !restricted && !invitation;
    let (version,payload,changed,expires):(i64,Option<String>,i64,Option<i64>)=sqlx::query_as("SELECT version,CASE WHEN ? AND version>0 THEN payload END,changed,(SELECT expires FROM book_invitations WHERE issuer=?) FROM device_books WHERE id=?")
        .bind(include_book && (known < head.snapshot() || known > head.version) && (!head.has_rows() || capable)).bind(&device).bind(&book).fetch_one(&mut *tx).await?;
    let delta_sync = if capable && include_book {
        let cursor = headers
            .get("x-account-desk-samples")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        Some(head.response(&mut tx, &book, known, cursor).await?)
    } else {
        None
    };
    let devices=sqlx::query("SELECT id,label,principal,external,seen,deadline,joined,badge,CASE WHEN ? AND id<>? THEN badge_only ELSE performance END AS performance,suspended,color FROM book_devices WHERE book=? AND (deadline IS NULL OR deadline>?) ORDER BY principal DESC,deadline IS NOT NULL,external,badge")
        .bind(restricted).bind(&device).bind(&book).bind(now).fetch_all(&mut *tx).await?.iter().map(|r|json!({"external":r.get::<bool,_>("external"),"suspended":r.get::<bool,_>("suspended"),"performance":r.get::<Option<String>,_>("performance"),"end":r.get::<Option<i64>,_>("deadline"),"badge":r.get::<i64,_>("badge"),"joined":r.get::<i64,_>("joined"),"id":r.get::<String,_>("id"),"name":r.get::<String,_>("label"),"primary":r.get::<bool,_>("principal"),"seen":r.get::<i64,_>("seen"),"color":r.get::<Option<String>,_>("color")})).collect::<Vec<_>>();
    let eligible = |id: &str| {
        devices
            .iter()
            .any(|d| d["id"] == id && d["external"] != true)
    };
    let primary_id = devices
        .iter()
        .find(|d| d["primary"] == true)
        .and_then(|d| d["id"].as_str());
    // Pre-registry books have no server-side steward. Only a permanent client
    // can recover the displayed manager from a verified, decrypted snapshot.
    if let (Some(assignments), Some(index)) = (backfill, &registry) {
        if known != version {
            return Err(ApiError::conflict("另一台设备刚完成同步，请重试。"));
        }
        let mut unique = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        for [_, tag] in index.values() {
            if !unique.insert(tag) {
                duplicates.insert(tag);
            }
        }
        for (id, manager) in assignments {
            let Some([_, tag]) = index.get(&id) else {
                continue;
            };
            if duplicates.contains(tag) || !eligible(&manager) {
                continue;
            }
            let claim = claims.entry(tag.clone()).or_default();
            if claim.steward.is_none() && claim.pending.is_empty() {
                claim.steward = Some(manager);
            }
        }
    }
    // Avoid scanning the whole registry once per claim on every heartbeat.
    let valid_tags: BTreeSet<_> = registry
        .iter()
        .flat_map(|r| r.values().map(|[_, tag]| tag))
        .collect();
    claims.retain(|tag, c| {
        c.pending.retain(|id| eligible(id));
        c.approved.retain(|id| c.pending.contains(id));
        if let Some(id) = c
            .steward
            .as_deref()
            .filter(|&id| id != IDLE_MANAGER && !eligible(id))
        {
            // A downgrade to K2 keeps the device in the team. Preserve the
            // existing handoff in that case only, never on removal or expiry.
            let target = if devices
                .iter()
                .any(|d| d["id"] == id && d["external"] == true)
            {
                primary_id.unwrap_or(IDLE_MANAGER)
            } else {
                IDLE_MANAGER
            };
            c.return_to(now, target);
        }
        valid_tags.contains(tag)
    });
    save_claims(&mut tx, &book, &raw, &claims).await?;
    let leases = if let Some(offer) = monitor {
        Some(monitors::coordinate(&mut tx, &book, &device, &devices, offer, now_seconds()).await?)
    } else {
        None
    };
    let layouts = if read_layouts {
        let rows: Vec<(String,String)> = sqlx::query_as(
            "SELECT id,cluster_layout FROM book_devices WHERE book=? AND suspended=0 AND (deadline IS NULL OR deadline>?) AND cluster_layout IS NOT NULL"
        ).bind(&book).bind(now).fetch_all(&mut *tx).await?;
        // Bound metadata independently of the account book response.
        (rows.iter().map(|(_, v)| v.len()).sum::<usize>() <= 512 * 1024)
            .then(|| rows.into_iter().collect::<BTreeMap<_, _>>())
    } else {
        None
    };
    let mut delivery_cursor = None;
    let (grants, tags, deliveries) = if restricted {
        let rows = distribution::receive(&mut tx, &book, &device).await?;
        let index = registry.get_or_insert_with(Registry::new);
        index.retain(|id, _| rows.contains_key(id));
        claims.retain(|tag, _| contains(index, tag));
        for claim in claims.values_mut() {
            claim.merged.clear();
            claim.pending.clear();
            claim.approved.clear();
        }
        // A heartbeat may reuse its verified subset. Grant changes do not
        // advance the global book version, so compare the actual envelopes.
        let mut hash = Sha256::new();
        for (id, cipher) in &rows {
            hash.update(id.as_bytes());
            hash.update(cipher.as_bytes());
        }
        let cursor = hex::encode(hash.finalize());
        let same = headers
            .get("x-account-desk-delivery")
            .is_some_and(|h| h == cursor.as_str());
        delivery_cursor = Some(cursor);
        (
            Value::Null,
            Value::Null,
            if same { Value::Null } else { json!(rows) },
        )
    } else if deadline.is_some() {
        // K6 participates in full book sync but cannot inspect or edit K2 grants.
        (Value::Null, Value::Null, Value::Null)
    } else {
        let (grants, tags) = distribution::manager_view(&mut tx, &book, now, !heartbeat).await?;
        (grants, tags, Value::Null)
    };
    tx.commit().await?;
    // Claims may change without a book revision. Compare a canonical digest
    // after releasing the write lock, without sending the entire history.
    let (claims, hint) = if heartbeat {
        let mut canonical = json!(claims);
        canonical.sort_all_objects();
        let bytes = serde_json::to_vec(&canonical).map_err(ApiError::internal)?;
        registry = None;
        (
            None,
            Some(
                json!({"sampleCursor":sample_cursor,"checkpoint":head.checkpoint(),
                    "claimsHash":hex::encode(Sha256::digest(bytes))}),
            ),
        )
    } else {
        (Some(claims), None)
    };
    let mut reply = json!({"externalDevices":true,"distribution":true,"deliveryCursor":delivery_cursor,"grants":grants,"copyTags":tags,"deliveries":deliveries,
        "protocol":2,"clusterLayouts":!restricted,"layouts":layouts,
        "announcements":supports_announcements,"announcementEpoch":supports_announcements.then_some(epoch),"announcement":announcement,
        "monitorLeases":!restricted,"leases":leases,"directClaim":true,"deviceAccess":true,"devicePass":true,"deviceColor":true,"canRenameDevices":principal && deadline.is_none() && !restricted,"clearClaims":true,"retainManager":true,"idleManager":true,"deviceRolesV2":true,"legacyManagers":true,"primaryAccountControl":principal,"registry":registry,"claims":claims,"book":book,"device":device,"primary":principal,"devices":devices,"version":version,
        "writeTurns":capable && !restricted,"deltaSync":delta_sync,"wrapped":wrapped,"payload":payload,"changed":changed,"expires":expires.filter(|t|*t>now && principal)});
    if let Some(hint) = hint {
        reply["heartbeat"] = hint;
    }
    Ok(Json(reply))
}
