use super::*;
use sqlx::{sqlite::SqliteTransactionManager, TransactionManager};

// A single slot forces the next request to reuse the affected connection.
// The default single-thread test runtime cannot run the spawned BEGIN until
// this task yields, so dropping the waiter here doesn't rely on timing.
#[tokio::test]
async fn cancelled_begin_releases_the_writer_and_reuses_the_connection() {
    let pool = pool_options()
        .max_connections(1)
        .test_before_acquire(false)
        .acquire_timeout(Duration::from_secs(3))
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    sqlx::query("CREATE TEMP TABLE marker (value INTEGER)")
        .execute(&mut *conn)
        .await
        .unwrap();
    conn.return_to_pool().await;

    for _ in 0..32 {
        assert_eq!(pool.num_idle(), 1);
        let mut request = Box::pin(begin_immediate(&pool));
        assert!(futures_util::poll!(&mut request).is_pending());
        assert_eq!(pool.num_idle(), 0);
        drop(request);

        // The TEMP table disappears if the pool discards the connection.
        let mut tx = begin_immediate(&pool).await.unwrap();
        sqlx::query("INSERT INTO marker VALUES (1)")
            .execute(&mut *tx)
            .await
            .unwrap();
        drop(tx);
        let mut conn = pool.acquire().await.unwrap();
        assert!(!conn.is_in_transaction());
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM marker")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(count, 0);
        conn.return_to_pool().await;
    }
}

#[tokio::test]
async fn orphaned_begin_is_discarded_before_the_next_request() {
    let dir = tempfile::tempdir().unwrap();
    let options = SqliteConnectOptions::new()
        .filename(dir.path().join("team.sqlite"))
        .create_if_missing(true)
        .busy_timeout(Duration::from_secs(2));
    let pool = pool_options()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(3))
        .connect_with(options.clone())
        .await
        .unwrap();

    // Recreate the exact post-ack state without racing the SQLite worker:
    // the writer lock and depth exist, but no Transaction owns the rollback.
    let mut conn = pool.acquire().await.unwrap();
    SqliteTransactionManager::begin(&mut conn, Some("BEGIN IMMEDIATE".into()))
        .await
        .unwrap();
    assert!(conn.is_in_transaction());
    drop(conn);

    let next = pool.acquire().await.unwrap();
    assert!(!next.is_in_transaction());
    // An independent writer also needs to be able to take the file lock.
    let mut other = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap();
    other
        .begin_with("BEGIN IMMEDIATE")
        .await
        .unwrap()
        .commit()
        .await
        .unwrap();
    drop(next);
    begin_immediate(&pool)
        .await
        .unwrap()
        .commit()
        .await
        .unwrap();
}
