use crate::auth::RateLimiter;
use account_desk_protocol::EventView;
use sqlx::SqlitePool;
use std::sync::Arc;
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct PublishedEvent {
    pub team_id: String,
    pub event: EventView,
}

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub pepper: Arc<[u8]>,
    pub events: broadcast::Sender<PublishedEvent>,
    pub rate_limit: Arc<RateLimiter>,
    pub retention_days: u32,
}

impl AppState {
    pub fn new(pool: SqlitePool, pepper: Vec<u8>, retention_days: u32) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            pool,
            pepper: Arc::from(pepper.into_boxed_slice()),
            events,
            rate_limit: Arc::new(RateLimiter::default()),
            retention_days,
        }
    }

    pub fn publish(&self, team_id: &str, event: EventView) {
        let _ = self.events.send(PublishedEvent {
            team_id: team_id.to_owned(),
            event,
        });
    }
}
