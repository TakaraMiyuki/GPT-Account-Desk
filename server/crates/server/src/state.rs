use crate::auth::RateLimiter;
use sqlx::SqlitePool;
use std::sync::Arc;
use tokio::sync::broadcast;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Events,
    Usage,
    Profile,
}

#[derive(Clone)]
pub struct AppState {
    pub enrollment_hash: Option<String>,
    pub pool: SqlitePool,
    pub pepper: Arc<[u8]>,
    pub events: broadcast::Sender<(String, Change)>,
    pub rate_limit: Arc<RateLimiter>,
    pub(crate) writes: Arc<crate::device_books::turns::Writes>,
    pub retention_days: u32,
}

impl AppState {
    pub fn new(pool: SqlitePool, pepper: Vec<u8>, retention_days: u32) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            enrollment_hash: None,
            pool,
            pepper: Arc::from(pepper.into_boxed_slice()),
            events,
            rate_limit: Arc::new(RateLimiter::default()),
            writes: Arc::default(),
            retention_days,
        }
    }

    pub fn publish(&self, team_id: &str, change: Change) {
        let _ = self.events.send((team_id.to_owned(), change));
    }
}
