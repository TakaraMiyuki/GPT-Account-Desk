use super::*;
use sqlx::SqliteConnection;

pub type Copies = BTreeMap<String, [String; 2]>;

pub(super) async fn remove_orphans(db: &mut SqliteConnection, book: &str) -> Result<(), ApiError> {
    sqlx::query(
        "DELETE FROM book_copies WHERE book=? AND NOT EXISTS (
        SELECT 1 FROM book_grants g JOIN book_devices d ON d.id=g.device
        WHERE d.book=book_copies.book AND g.account=book_copies.account)",
    )
    .bind(book)
    .execute(db)
    .await?;
    Ok(())
}

pub(super) async fn prune(
    db: &mut SqliteConnection,
    book: &str,
    old: &Registry,
    next: &Registry,
) -> Result<(), ApiError> {
    for (id, tags) in old {
        if !next.contains_key(id) {
            sqlx::query("DELETE FROM book_grants WHERE account=? AND device IN (SELECT id FROM book_devices WHERE book=?)")
                .bind(id).bind(book).execute(&mut *db).await?;
        }
        if next.get(id) != Some(tags) {
            sqlx::query("DELETE FROM book_copies WHERE book=? AND account=?")
                .bind(book)
                .bind(id)
                .execute(&mut *db)
                .await?;
        }
    }
    Ok(())
}

pub(super) async fn replace(
    db: &mut SqliteConnection,
    book: &str,
    id: &str,
    now: i64,
    expected: BTreeSet<String>,
    accounts: &Copies,
) -> Result<(), ApiError> {
    let suspended: bool = sqlx::query_scalar(
        "SELECT suspended FROM book_devices WHERE book=? AND id=? AND deadline>? AND external=1 AND principal=0",
    )
    .bind(book)
    .bind(id)
    .bind(now)
    .fetch_optional(&mut *db)
    .await?
    .ok_or_else(ApiError::forbidden)?;
    let prior = sqlx::query_scalar::<_, String>("SELECT account FROM book_grants WHERE device=?")
        .bind(id)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect::<BTreeSet<_>>();
    if prior != expected {
        return Err(deltas::conflict());
    }
    if suspended && accounts.keys().any(|a| !prior.contains(a)) {
        return Err(ApiError::forbidden());
    }
    sqlx::query("DELETE FROM book_grants WHERE device=?")
        .bind(id)
        .execute(&mut *db)
        .await?;
    for account in accounts.keys() {
        sqlx::query("INSERT INTO book_grants(device,account) VALUES(?,?)")
            .bind(id)
            .bind(account)
            .execute(&mut *db)
            .await?;
    }
    remove_orphans(db, book).await
}

// Refresh can replace encrypted data but can never create a grant.
pub(super) async fn refresh(
    db: &mut SqliteConnection,
    book: &str,
    index: Option<&Registry>,
    copies: Copies,
) -> Result<(), ApiError> {
    for (account, [tag, cipher]) in copies {
        if !proof(&tag) || !index.is_some_and(|r| r.contains_key(&account)) {
            return Err(ApiError::bad_request("分发账号不在团队索引中。"));
        }
        envelope(&cipher, 4 * 1024 * 1024)?;
        sqlx::query("INSERT INTO book_copies(book,account,tag,ciphertext)
            SELECT ?1,?2,?3,?4 WHERE EXISTS(SELECT 1 FROM book_grants g JOIN book_devices d ON d.id=g.device WHERE d.book=?1 AND g.account=?2)
            ON CONFLICT(book,account) DO UPDATE SET tag=excluded.tag,ciphertext=excluded.ciphertext")
            .bind(book).bind(&account).bind(tag).bind(cipher).execute(&mut *db).await?;
    }
    let size: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(length(ciphertext)),0) FROM book_copies WHERE book=?",
    )
    .bind(book)
    .fetch_one(db)
    .await?;
    if size > 4608 * 1024 {
        return Err(ApiError::new(
            axum::http::StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "分发账号超出容量。",
        ));
    }
    Ok(())
}

pub(super) async fn manager_view(
    db: &mut SqliteConnection,
    book: &str,
    now: i64,
    include_tags: bool,
) -> Result<(Value, Value), ApiError> {
    let mut grants = BTreeMap::<String, Vec<String>>::new();
    let mut tags = BTreeMap::new();
    let query = if include_tags {
        "SELECT g.device,g.account,c.tag FROM book_grants g JOIN book_devices d ON d.id=g.device
         LEFT JOIN book_copies c ON c.book=d.book AND c.account=g.account
         WHERE d.book=? AND d.external=1 AND d.deadline>? ORDER BY g.account"
    } else {
        "SELECT g.device,g.account,NULL FROM book_grants g JOIN book_devices d ON d.id=g.device
         WHERE d.book=? AND d.external=1 AND d.deadline>? ORDER BY g.account"
    };
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(query)
        .bind(book)
        .bind(now)
        .fetch_all(db)
        .await?;
    for (device, id, tag) in rows {
        if include_tags {
            tags.insert(id.clone(), tag);
        }
        grants.entry(device).or_default().push(id);
    }
    Ok((
        json!(grants),
        if include_tags {
            json!(tags)
        } else {
            Value::Null
        },
    ))
}

pub(super) async fn receive(
    db: &mut SqliteConnection,
    book: &str,
    device: &str,
) -> Result<BTreeMap<String, String>, ApiError> {
    let rows: Vec<(String,String)> = sqlx::query_as(
        "SELECT g.account,c.ciphertext FROM book_grants g JOIN book_copies c ON c.account=g.account AND c.book=? WHERE g.device=?")
        .bind(book).bind(device).fetch_all(db).await?;
    Ok(rows.into_iter().collect())
}
