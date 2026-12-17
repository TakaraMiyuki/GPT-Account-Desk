use sqlx::{sqlite::SqliteConnectOptions, Connection, SqliteConnection};
use std::{fs, path::Path};

/// VACUUM INTO includes committed WAL pages. Open the copy independently so
/// verification never accidentally checks the live database.
pub async fn verified_copy(
    source: &mut SqliteConnection,
    out: &Path,
    expected: i64,
) -> Result<(), String> {
    let path = out.to_str().ok_or("备份路径不是有效 UTF-8")?;
    sqlx::query("VACUUM INTO ?1")
        .bind(path)
        .execute(source)
        .await
        .map_err(|e| format!("备份失败: {e}"))?;
    let opts = SqliteConnectOptions::new().filename(out).read_only(true);
    let mut copy = SqliteConnection::connect_with(&opts)
        .await
        .map_err(|e| format!("无法读取备份: {e}"))?;
    let check: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut copy)
        .await
        .map_err(|e| format!("备份校验失败: {e}"))?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut copy)
        .await
        .map_err(|e| format!("无法读取备份版本: {e}"))?;
    copy.close().await.map_err(|e| e.to_string())?;
    if check != "ok" || version != expected {
        return Err("备份未通过 SQLite 完整性或版本校验。".into());
    }
    fs::OpenOptions::new()
        .write(true)
        .open(out)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("备份写盘失败: {e}"))?;
    Ok(())
}

/// The caller holds BEGIN IMMEDIATE. A separate connection can read the
/// committed state while competing writers are excluded, even during upgrades
/// initiated by the admin CLI. Do not migrate if the snapshot fails.
pub async fn before_upgrade(
    locked: &mut SqliteConnection,
    version: i64,
    target: i64,
) -> Result<(), String> {
    let path: String =
        sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE name='main'")
            .fetch_one(&mut *locked)
            .await
            .map_err(|e| e.to_string())?;
    if path.is_empty() {
        return Ok(());
    }
    let fresh: bool =
        sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table')")
            .fetch_one(&mut *locked)
            .await
            .map_err(|e| e.to_string())?;
    if fresh && version == 0 {
        return Ok(());
    }
    let file = Path::new(&path);
    let name = format!("pre-v{version}-to-v{target}-{}", uuid::Uuid::new_v4());
    let dir = file.with_file_name(&name);
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(&dir)
        .map_err(|e| format!("无法创建迁移备份目录: {e}"))?;
    let mut source =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(file).read_only(true))
            .await
            .map_err(|e| format!("无法读取迁移前数据库: {e}"))?;
    let tmp = dir.join("unverified.sqlite");
    verified_copy(&mut source, &tmp, version).await?;
    fs::rename(&tmp, dir.join("snapshot.sqlite")).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    for entry in [dir.as_path(), dir.parent().ok_or("无法定位备份目录")?] {
        fs::File::open(entry)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
    }
    tracing::info!("migration_snapshot_verified {name}/snapshot.sqlite");
    Ok(())
}
