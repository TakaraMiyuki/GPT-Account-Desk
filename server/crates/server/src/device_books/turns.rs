use super::*;
use axum::{extract::Request as HttpRequest, middleware::Next, response::Response};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as Queue, OwnedMutexGuard};

// One FIFO per book. Never wait for the network holding a database transaction.
// These are scheduling hints only. Each commit still checks permissions and CAS.
type Ticket = OwnedMutexGuard<()>;
const EXPIRED_TTL: Duration = Duration::from_secs(300);
const EXPIRED_LIMIT: usize = 4096;

#[derive(Default)]
pub(crate) struct Writes {
    queues: Mutex<HashMap<String, Weak<Queue<()>>>>,
    reserved: Mutex<HashMap<String, (String, Ticket)>>,
    expired: Mutex<HashMap<String, (String, Instant)>>,
}

impl Writes {
    pub(super) async fn acquire(&self, book: &str) -> Result<Ticket, ApiError> {
        let queue = {
            let mut queues = self.queues.lock().map_err(ApiError::internal)?;
            queues.retain(|_, q| q.strong_count() != 0);
            let slot = queues.entry(book.to_owned()).or_default();
            let queue = slot.upgrade().unwrap_or_default();
            *slot = Arc::downgrade(&queue);
            queue
        };
        tokio::time::timeout(Duration::from_secs(150), queue.lock_owned())
            .await
            .map_err(|_| {
                ApiError::new(
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    "busy",
                    "其他设备正在同步，请稍后重试。",
                )
            })
    }

    pub(super) fn release_owner(&self, digest: &str) {
        if let Ok(mut held) = self.reserved.lock() {
            held.retain(|_, (owner, _)| owner != digest);
        }
    }

    pub(super) fn reserve(
        self: &Arc<Self>,
        digest: String,
        guard: Ticket,
    ) -> Result<String, ApiError> {
        self.reserve_for(digest, guard, Duration::from_secs(25))
    }

    pub(crate) fn reserve_for(
        self: &Arc<Self>,
        digest: String,
        guard: Ticket,
        ttl: Duration,
    ) -> Result<String, ApiError> {
        let token = Uuid::new_v4().to_string();
        self.reserved
            .lock()
            .map_err(ApiError::internal)?
            .insert(token.clone(), (digest, guard));
        let key = token.clone();
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            if let Some(state) = weak.upgrade() {
                let owner = state
                    .reserved
                    .lock()
                    .ok()
                    .and_then(|mut held| held.remove(&key).map(|(owner, _)| owner));
                if let Some(owner) = owner {
                    if let Ok(mut expired) = state.expired.lock() {
                        let now = Instant::now();
                        expired.retain(|_, (_, at)| now.duration_since(*at) < EXPIRED_TTL);
                        if expired.len() >= EXPIRED_LIMIT {
                            if let Some(oldest) = expired
                                .iter()
                                .min_by_key(|(_, (_, at))| *at)
                                .map(|(k, _)| k.clone())
                            {
                                expired.remove(&oldest);
                            }
                        }
                        expired.insert(key, (owner, now));
                    }
                }
            }
        });
        Ok(token)
    }

    async fn take_or_reacquire(
        &self,
        book: &str,
        token: &str,
        digest: &str,
    ) -> Result<Ticket, ApiError> {
        {
            let mut held = self.reserved.lock().map_err(ApiError::internal)?;
            if let Some((owner, _)) = held.get(token) {
                if owner != digest {
                    return Err(deltas::conflict());
                }
                return Ok(held.remove(token).ok_or_else(deltas::conflict)?.1);
            }
        }
        let was_own_expired = {
            let mut expired = self.expired.lock().map_err(ApiError::internal)?;
            let now = Instant::now();
            expired.retain(|_, (_, at)| now.duration_since(*at) < EXPIRED_TTL);
            if expired.get(token).is_some_and(|(owner, _)| owner == digest) {
                expired.remove(token);
                true
            } else {
                false
            }
        };
        if was_own_expired {
            // Proxy/slow-network request buffering can exceed the 25s reservation TTL.
            // Re-enter the book queue cleanly and let version/deltaCount CAS validate data.
            return self.acquire(book).await;
        }
        Err(deltas::conflict())
    }
}

pub(super) async fn book_for(state: &AppState, digest: &str) -> Result<Option<String>, ApiError> {
    Ok(sqlx::query_scalar("SELECT book FROM book_devices WHERE auth=? AND suspended=0 AND (deadline IS NULL OR deadline>?)")
        .bind(digest).bind(now_seconds()).fetch_optional(&state.pool).await?)
}

#[derive(Clone)]
pub(crate) struct Admitted(pub String);

// Claim the ticket as soon as headers arrive, before axum buffers the body.
// Old clients sending large snapshots join the same queue without a preflight.
pub(crate) async fn admit(
    State(state): State<AppState>,
    mut req: HttpRequest,
    next: Next,
) -> Result<Response, ApiError> {
    let h = req.headers();
    let token = h.get("x-account-desk-turn");
    let large = h
        .get("content-length")
        .and_then(|v| v.to_str().ok()?.parse::<usize>().ok())
        .is_some_and(|n| n >= 128 * 1024);
    if token.is_none() && !large {
        return Ok(next.run(req).await);
    }
    let digest = auth_digest(&state, h)?;
    let Some(book) = book_for(&state, &digest).await? else {
        // The handler distinguishes expired, suspended and revoked devices.
        return Ok(next.run(req).await);
    };
    let _ticket = if let Some(t) = token {
        state
            .writes
            .take_or_reacquire(&book, t.to_str().map_err(|_| deltas::conflict())?, &digest)
            .await?
    } else {
        state.writes.acquire(&book).await?
    };
    req.extensions_mut().insert(Admitted(book));
    tokio::time::timeout(Duration::from_secs(190), next.run(req))
        .await
        .map_err(|_| {
            ApiError::new(
                axum::http::StatusCode::GATEWAY_TIMEOUT,
                "timeout",
                "同步上传超时。",
            )
        })
}
