//! Team-scoped, opaque messages. Never attach history or media to a sync response.
use super::{envelope, ApiError, Uuid};
use axum::http::{header::USER_AGENT, HeaderMap};
use semver::Version;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Row, SqliteConnection};
use std::collections::BTreeSet;

// The 2.5.0 desktop already sends its version on every team request. Check
// each request, including after an upgrade or downgrade on the same device.
// This selects the response format, never the device's access rights.
pub(super) fn supported(headers: &HeaderMap) -> bool {
    headers
        .get(USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("AccountDesk/"))
        .and_then(|version| Version::parse(version).ok())
        .is_some_and(|version| version >= Version::new(2, 5, 0))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    List {
        before: Option<i64>,
    },
    Image {
        id: String,
        root: String,
        part: u8,
        #[serde(default)]
        cached: bool,
    },
    Upload {
        id: String,
        part: u8,
        parts: u8,
        ciphertext: String,
    },
    Post {
        id: String,
        replace: Option<String>,
        ciphertext: String,
        document: String,
        images: Vec<String>,
    },
    Pin {
        id: String,
        pinned: bool,
    },
    Withdraw {
        id: String,
    },
}

impl Action {
    pub(super) fn read_only(&self) -> bool {
        matches!(self, Self::List { .. } | Self::Image { .. })
    }
}

fn stale() -> ApiError {
    ApiError::conflict("公告已变更，请刷新后重新核对。")
}

fn validate_id(id: &str) -> Result<(), ApiError> {
    if !Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id && !u.is_nil()) {
        return Err(ApiError::bad_request("公告或附件编号无效。"));
    }
    Ok(())
}

async fn current(
    db: &mut SqliteConnection,
    book: &str,
    id: &str,
) -> Result<(String, bool), ApiError> {
    sqlx::query_as("SELECT root,pinned FROM book_announcements WHERE book=? AND id=? AND current=1")
        .bind(book)
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(stale)
}

// Text and rich posts update the notification and history in the same transaction.
pub(super) async fn append(
    db: &mut SqliteConnection,
    book: &str,
    latest: &Value,
    document: Option<&str>,
    replace: Option<&str>,
    images: &[String],
) -> Result<i64, ApiError> {
    let id = latest["id"].as_str().ok_or_else(stale)?;
    validate_id(id)?;
    let publisher = latest["publisher"].as_str().ok_or_else(stale)?;
    if images.len() > 9 || images.iter().collect::<BTreeSet<_>>().len() != images.len() {
        return Err(ApiError::bad_request("每篇公告最多 9 张不重复的图片。"));
    }
    if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM book_announcements WHERE book=? AND id=?)",
    )
    .bind(book)
    .bind(id)
    .fetch_one(&mut *db)
    .await?
    {
        return Err(stale());
    }
    let (root, pinned) = if let Some(old) = replace {
        let existing = current(db, book, old).await?;
        sqlx::query("UPDATE book_announcements SET current=0,pinned=0 WHERE book=? AND id=?")
            .bind(book)
            .bind(old)
            .execute(&mut *db)
            .await?;
        existing
    } else {
        (id.to_owned(), false)
    };
    for image in images {
        validate_id(image)?;
        // A revision may keep an existing image from the same post, or adopt
        // a completed upload owned by the authenticated publisher.
        let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM book_announcement_images WHERE book=? AND id=? AND (root=? OR (root IS NULL AND publisher=?))")
            .bind(book).bind(image).bind(&root).bind(publisher).fetch_one(&mut *db).await?;
        let complete=sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM book_announcement_images WHERE book=? AND id=? AND part=0 AND parts=?)")
            .bind(book).bind(image).bind(count).fetch_one(&mut *db).await?;
        if !complete {
            return Err(ApiError::bad_request("公告图片未上传完整。"));
        }
        sqlx::query(
            "UPDATE book_announcement_images SET root=? WHERE book=? AND id=? AND root IS NULL",
        )
        .bind(&root)
        .bind(book)
        .bind(image)
        .execute(&mut *db)
        .await?;
    }
    let encoded = latest.to_string();
    sqlx::query(
        "INSERT INTO book_announcements(book,id,root,envelope,document,pinned) VALUES(?,?,?,?,?,?)",
    )
    .bind(book)
    .bind(id)
    .bind(root)
    .bind(&encoded)
    .bind(document)
    .bind(pinned)
    .execute(&mut *db)
    .await?;
    Ok(sqlx::query_scalar("UPDATE device_books SET announcement=?,announcement_epoch=announcement_epoch+1 WHERE id=? RETURNING announcement_epoch")
        .bind(encoded).bind(book).fetch_one(db).await?)
}

pub(super) async fn handle(
    db: &mut SqliteConnection,
    book: &str,
    device: &str,
    admin: bool,
    now: i64,
    action: Action,
) -> Result<Value, ApiError> {
    if !admin && !action.read_only() {
        return Err(ApiError::forbidden());
    }
    let mut reply = json!({"book":book,"device":device});
    match action {
        Action::List { before } => {
            // Even a page of maximum-size documents fits the desktop response cap.
            let rows=sqlx::query("SELECT seq,root,envelope,document,current,pinned FROM book_announcements WHERE book=? AND seq<? ORDER BY seq DESC LIMIT 17")
                .bind(book).bind(before.unwrap_or(i64::MAX)).fetch_all(&mut *db).await?;
            let mut entries = Vec::new();
            for row in rows.iter().take(16) {
                let message: Value =
                    serde_json::from_str(row.get("envelope")).map_err(ApiError::internal)?;
                entries.push(json!({"root":row.get::<String,_>("root"),"message":message,
                    "document":row.get::<Option<String>,_>("document"),"current":row.get::<bool,_>("current"),"pinned":row.get::<bool,_>("pinned")}));
            }
            if rows.len() > 16 {
                reply["before"] = json!(rows[15].get::<i64, _>("seq"));
            }
            reply["entries"] = json!(entries);
        }
        Action::Image {
            id,
            root,
            part,
            cached,
        } => {
            let (parts,ciphertext):(i64,String)=sqlx::query_as("SELECT parts,CASE WHEN ? THEN '' ELSE ciphertext END FROM book_announcement_images WHERE book=? AND id=? AND root=? AND part=?")
                .bind(cached).bind(book).bind(&id).bind(&root).bind(part).fetch_optional(db).await?.ok_or_else(||ApiError::not_found("图片已不可用。"))?;
            reply["parts"] = json!(parts);
            reply["ciphertext"] = Value::String(ciphertext);
            return Ok(reply);
        }
        Action::Upload {
            id,
            part,
            parts,
            ciphertext,
        } => {
            validate_id(&id)?;
            // 2.5 MiB per authenticated part, including the nonce and tag before base64.
            envelope(&ciphertext, 3_495_291)?;
            if !(1..=2).contains(&parts) || part >= parts {
                return Err(ApiError::bad_request("图片分块无效。"));
            }
            sqlx::query(
                "DELETE FROM book_announcement_images WHERE book=? AND root IS NULL AND created<?",
            )
            .bind(book)
            .bind(now - 86400)
            .execute(&mut *db)
            .await?;
            let existing:Option<(String,u8,Option<String>)>=sqlx::query_as("SELECT publisher,parts,root FROM book_announcement_images WHERE book=? AND id=? LIMIT 1")
                .bind(book).bind(&id).fetch_optional(&mut *db).await?;
            if existing
                .is_some_and(|(owner, n, root)| owner != device || n != parts || root.is_some())
            {
                return Err(stale());
            }
            let staged: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM book_announcement_images WHERE book=? AND root IS NULL",
            )
            .bind(book)
            .fetch_one(&mut *db)
            .await?;
            if staged >= 72 {
                return Err(ApiError::bad_request("待发布图片过多，请稍后重试。"));
            }
            sqlx::query("INSERT INTO book_announcement_images(book,id,part,parts,publisher,created,ciphertext) VALUES(?,?,?,?,?,?,?) ON CONFLICT(book,id,part) DO UPDATE SET ciphertext=excluded.ciphertext,created=excluded.created")
                .bind(book).bind(id).bind(part).bind(parts).bind(device).bind(now).bind(ciphertext).execute(db).await?;
            reply["uploaded"] = json!(true);
            return Ok(reply);
        }
        Action::Post {
            id,
            replace,
            ciphertext,
            document,
            images,
        } => {
            envelope(&ciphertext, 12 * 1024)?;
            envelope(&document, 96 * 1024)?;
            let latest = json!({"id":id,"publisher":device,"at":now,"ciphertext":ciphertext});
            append(
                db,
                book,
                &latest,
                Some(&document),
                replace.as_deref(),
                &images,
            )
            .await?;
        }
        Action::Pin { id, pinned } => {
            current(db, book, &id).await?;
            sqlx::query("UPDATE book_announcements SET pinned=? WHERE book=? AND id=?")
                .bind(pinned)
                .bind(book)
                .bind(id)
                .execute(&mut *db)
                .await?;
            sqlx::query(
                "UPDATE device_books SET announcement_epoch=announcement_epoch+1 WHERE id=?",
            )
            .bind(book)
            .execute(&mut *db)
            .await?;
        }
        Action::Withdraw { id } => {
            let (root, _) = current(db, book, &id).await?;
            sqlx::query("DELETE FROM book_announcement_images WHERE book=? AND root=?")
                .bind(book)
                .bind(&root)
                .execute(&mut *db)
                .await?;
            sqlx::query("DELETE FROM book_announcements WHERE book=? AND root=?")
                .bind(book)
                .bind(&root)
                .execute(&mut *db)
                .await?;
            // Do not re-announce an older message to existing clients.
            sqlx::query("UPDATE device_books SET announcement_epoch=announcement_epoch+1,announcement=CASE WHEN json_extract(announcement,'$.id')=? THEN NULL ELSE announcement END WHERE id=?")
                .bind(id).bind(book).execute(&mut *db).await?;
        }
    }
    let (epoch, raw): (i64, Option<String>) =
        sqlx::query_as("SELECT announcement_epoch,announcement FROM device_books WHERE id=?")
            .bind(book)
            .fetch_one(db)
            .await?;
    reply["epoch"] = json!(epoch);
    reply["latest"] = raw
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(ApiError::internal)?
        .unwrap_or(Value::Null);
    Ok(reply)
}
