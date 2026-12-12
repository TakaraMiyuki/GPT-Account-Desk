use crate::{auth, config::Config, db, routes, state::AppState};
use clap::{Parser, Subcommand};
use sqlx::SqlitePool;
use std::{path::PathBuf, time::Duration};
use tokio::net::TcpListener;

#[derive(Parser)]
#[command(
    name = "account-desk-server",
    version,
    about = "Account Desk team sync server"
)]
pub struct Cli {
    #[arg(long, default_value = "server.toml", global = true)]
    pub config: PathBuf,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    Serve,
    Admin {
        #[command(subcommand)]
        command: AdminCommand,
    },
}

#[derive(Subcommand)]
pub enum AdminCommand {
    #[command(name = "team-create")]
    TeamCreate {
        #[arg(long)]
        name: String,
    },
    #[command(name = "token-create")]
    TokenCreate {
        #[arg(long)]
        team: String,
        #[arg(long)]
        name: String,
        #[arg(long, default_value="member", value_parser=["viewer","operator","member","admin","owner"])]
        role: String,
    },
    #[command(name = "token-revoke")]
    TokenRevoke {
        #[arg(long)]
        user: String,
    },
    DeviceCreate {
        #[arg(long)]
        user: String,
        #[arg(long)]
        label: String,
    },
    DeviceList {
        #[arg(long)]
        team: String,
    },
    DeviceRevoke {
        #[arg(long)]
        device: String,
    },
    MemberRole {
        #[arg(long)]
        user: String,
        #[arg(long, value_parser=["viewer","operator","member","admin","owner"])]
        role: String,
    },
    Diagnostics,
    Audit {
        #[arg(long)]
        team: String,
    },
    #[command(name = "account-list")]
    AccountList {
        #[arg(long)]
        team: String,
    },
    #[command(name = "account-delete")]
    AccountDelete {
        #[arg(long)]
        team: String,
        #[arg(long = "remote-id")]
        remote_id: String,
    },
    #[command(name = "db-backup")]
    DbBackup {
        #[arg(long)]
        out: PathBuf,
    },
}

pub async fn run() -> Result<(), String> {
    let cli = Cli::parse();
    let config = Config::load(&cli.config)?;
    if matches!(
        cli.command,
        Command::Admin {
            command: AdminCommand::DbBackup { .. }
                | AdminCommand::Diagnostics
                | AdminCommand::Audit { .. }
        }
    ) && !config.database.is_file()
    {
        return Err("未找到现有服务端数据库，已停止。".into());
    }
    let pool = db::connect(&config).await?;
    // A pre-upgrade snapshot must keep the original schema and token records.
    if !matches!(
        cli.command,
        Command::Admin {
            command: AdminCommand::DbBackup { .. }
        }
    ) {
        db::migrate(&pool).await?;
    }
    match cli.command {
        Command::Serve => serve(&config, pool).await,
        Command::Admin { command } => admin(&config, pool, command).await,
    }
}

async fn serve(config: &Config, pool: SqlitePool) -> Result<(), String> {
    let pepper = config.pepper_bytes()?;
    let state = AppState::new(pool.clone(), pepper, config.retention_days);
    let retention_pool = pool.clone();
    let retention_days = config.retention_days;
    tokio::spawn(async move {
        loop {
            if let Err(error) = db::retention(&retention_pool, retention_days).await {
                tracing::warn!(%error, "retention cleanup failed");
            }
            tokio::time::sleep(Duration::from_secs(6 * 60 * 60)).await;
        }
    });
    let metrics_pool = pool.clone();
    tokio::spawn(async move {
        let mut previous = None;
        loop {
            match sqlx::query_scalar::<_, i64>(
                "SELECT page_count*page_size FROM pragma_page_count(),pragma_page_size()",
            )
            .fetch_one(&metrics_pool)
            .await
            {
                Ok(bytes) => {
                    let growth_bytes = bytes - previous.unwrap_or(bytes);
                    tracing::info!(database_bytes = bytes, growth_bytes, "SQLite storage");
                    previous = Some(bytes);
                }
                Err(error) => tracing::warn!(%error,"database size unavailable"),
            }
            tokio::time::sleep(Duration::from_secs(900)).await;
        }
    });
    let app = routes::router(state);
    let listener = TcpListener::bind(&config.bind)
        .await
        .map_err(|error| format!("无法监听 {}: {error}", config.bind))?;
    tracing::info!(bind = %config.bind, "account-desk-server listening");
    axum::serve(listener, app)
        .await
        .map_err(|error| format!("服务器退出: {error}"))
}

async fn admin(config: &Config, pool: SqlitePool, command: AdminCommand) -> Result<(), String> {
    match command {
        AdminCommand::TeamCreate { name } => {
            let name = name.trim();
            if name.is_empty() {
                return Err("团队名称不能为空。".into());
            }
            let team = db::create_team(&pool, name).await?;
            println!("team_id: {}", team.id);
            println!("team_name: {}", team.name);
        }
        AdminCommand::TokenCreate { team, name, role } => {
            if !db::team_exists(&pool, &team).await? {
                return Err("团队不存在。".into());
            }
            let name = name.trim();
            if name.is_empty() {
                return Err("成员名称不能为空。".into());
            }
            let token = auth::generate_token();
            let pepper = config.pepper_bytes()?;
            let hash = auth::hash_token(&pepper, &token);
            let prefix = token.get(..12).unwrap_or(&token);
            let user_id =
                db::create_user_with_role(&pool, &team, name, &hash, prefix, &role).await?;
            println!("user_id: {user_id}");
            println!("token: {token}");
            println!("注意：token 只显示这一次，请立即保存。");
        }
        AdminCommand::TokenRevoke { user } => {
            if db::disable_user(&pool, &user).await? {
                println!("已撤销 user_id: {user}");
            } else {
                return Err("未找到该成员。".into());
            }
        }
        AdminCommand::DeviceCreate { user, label } => {
            let label = account_desk_protocol::validate_user_name(&label)?;
            let token = auth::generate_token();
            let hash = auth::hash_token(&config.pepper_bytes()?, &token);
            let id = uuid::Uuid::new_v4().to_string();
            let result = sqlx::query(
                "INSERT INTO devices(id,user_id,label,token_hash,token_prefix,created_at)
                SELECT ?1,id,?2,?3,?4,unixepoch() FROM users WHERE id=?5 AND disabled=0",
            )
            .bind(&id)
            .bind(label)
            .bind(hash)
            .bind(&token[..12])
            .bind(user)
            .execute(&pool)
            .await
            .map_err(|e| e.to_string())?;
            if result.rows_affected() == 0 {
                return Err("成员不存在或已停用。".into());
            }
            println!("device_id: {id}\ntoken: {token}");
        }
        AdminCommand::DeviceList { team } => {
            type DeviceRow = (String, String, String, String, String, i64);
            let devices = sqlx::query_as::<_,DeviceRow>(
                "SELECT u.id,u.name,u.role,d.id,d.label,(u.disabled OR d.revoked_at IS NOT NULL)
                 FROM users u JOIN devices d ON u.id=d.user_id WHERE u.team_id=?1 ORDER BY u.id,d.created_at",
            )
            .bind(team).fetch_all(&pool).await.map_err(|e|e.to_string())?;
            for (user, name, role, device, label, disabled) in devices {
                println!("user={user} {name} {role} device={device} {label} disabled={disabled}");
            }
        }
        AdminCommand::DeviceRevoke { device } => {
            let result = sqlx::query(
                "UPDATE devices SET revoked_at=unixepoch() WHERE id=?1 AND revoked_at IS NULL",
            )
            .bind(device)
            .execute(&pool)
            .await
            .map_err(|e| e.to_string())?;
            if result.rows_affected() == 0 {
                return Err("设备不存在或已撤销。".into());
            }
        }
        AdminCommand::MemberRole { user, role } => {
            let result = sqlx::query("UPDATE users SET role=?1 WHERE id=?2 AND disabled=0")
                .bind(role)
                .bind(user)
                .execute(&pool)
                .await
                .map_err(|e| e.to_string())?;
            if result.rows_affected() == 0 {
                return Err("成员不存在或已停用。".into());
            }
        }
        AdminCommand::Audit { team } => {
            let rows=sqlx::query_as::<_,(i64,String,String,String)>(
                "SELECT created_at,action,actor,target FROM admin_log WHERE team_id=?1 ORDER BY id DESC LIMIT 100"
            ).bind(team).fetch_all(&pool).await.map_err(|e|e.to_string())?;
            for (at, action, actor, target) in rows {
                println!("at={at} action={action} actor={actor} target={target}");
            }
        }
        AdminCommand::Diagnostics => {
            type Counts = (i64, i64, i64, i64, Option<i64>);
            let (bytes,events,observations,marks,last_event)=sqlx::query_as::<_,Counts>(
                "SELECT page_count*page_size,(SELECT COUNT(*) FROM events),(SELECT COUNT(*) FROM observations),
                 (SELECT COUNT(*) FROM member_usage),(SELECT MAX(created_at) FROM events)
                 FROM pragma_page_count(),pragma_page_size()",
            )
            .fetch_one(&pool).await.map_err(|e|e.to_string())?;
            println!("database_bytes={bytes} events={events} observations={observations} usage_marks={marks} last_event={last_event:?}");
        }
        AdminCommand::AccountList { team } => {
            let accounts = db::list_accounts(&pool, &team, false, None)
                .await
                .map_err(|error| format!("查询失败: {error}"))?;
            for account in accounts {
                let latest = account
                    .latest
                    .as_ref()
                    .map(|observation| {
                        format!(
                            "observed={} state={} quota={}",
                            observation.observed_at,
                            observation.state,
                            observation
                                .quota
                                .as_ref()
                                .map(|quota| quota.windows.len())
                                .unwrap_or(0)
                        )
                    })
                    .unwrap_or_else(|| "no observation".into());
                println!(
                    "{} label={} plan={} owner={} revision={} key_version={:?} identity={} has_secret={} latest={}",
                    account.remote_id,
                    account.label,
                    account.plan,
                    account.owner,
                    account.revision,
                    account.key_version,
                    account.identity_key.as_deref().unwrap_or("-"),
                    account.has_secret,
                    latest
                );
            }
        }
        AdminCommand::AccountDelete { team, remote_id } => {
            if db::admin_delete_account(&pool, &team, &remote_id).await? {
                println!("已删除共享账号: {remote_id}");
            } else {
                return Err("未找到该共享账号。".into());
            }
        }
        AdminCommand::DbBackup { out } => {
            let path = out.to_str().ok_or("备份路径不是有效 UTF-8")?.to_owned();
            sqlx::query("VACUUM INTO ?1")
                .bind(&path)
                .execute(&pool)
                .await
                .map_err(|error| format!("备份失败: {error}"))?;
            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&out)
                .read_only(true);
            let copy = sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .map_err(|e| format!("无法读取备份: {e}"))?;
            let check: String = sqlx::query_scalar("PRAGMA integrity_check")
                .fetch_one(&copy)
                .await
                .map_err(|e| format!("备份校验失败: {e}"))?;
            copy.close().await;
            if check != "ok" {
                return Err("备份未通过 SQLite 完整性校验。".into());
            }
            println!("backup: {path}");
        }
    }
    Ok(())
}
