use super::*;
use axum::{extract::Request as HttpRequest, middleware::Next, response::Response};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{Mutex as Queue, OwnedMutexGuard};

// One FIFO per book. Never wait for the network holding a database transaction.
// These are scheduling hints only. Each commit still checks permissions and CAS.
type Ticket = OwnedMutexGuard<()>;
#[derive(Default)]
pub(crate) struct Writes {
    queues: Mutex<HashMap<String, Weak<Queue<()>>>>,
    reserved: Mutex<HashMap<String, (String, Ticket)>>,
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
            .map_err(|_| ApiError::busy())
    }

    pub(super) fn release_owner(&self, digest: &str) -> Result<(), ApiError> {
        self.reserved
            .lock()
            .map_err(ApiError::internal)?
            .retain(|_, (owner, _)| owner != digest);
        Ok(())
    }

    pub(super) fn reserve(
        self: &Arc<Self>,
        digest: String,
        guard: Ticket,
    ) -> Result<String, ApiError> {
        let token = Uuid::new_v4().to_string();
        self.reserved
            .lock()
            .map_err(ApiError::internal)?
            .insert(token.clone(), (digest, guard));
        let key = token.clone();
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(25)).await;
            if let Some(state) = weak.upgrade() {
                if let Ok(mut held) = state.reserved.lock() {
                    held.remove(&key);
                }
            }
        });
        Ok(token)
    }
    fn take(&self, token: &str, digest: &str) -> Result<Ticket, ApiError> {
        let mut held = self.reserved.lock().map_err(ApiError::internal)?;
        if !held.get(token).is_some_and(|(owner, _)| owner == digest) {
            return Err(deltas::conflict());
        }
        Ok(held.remove(token).ok_or_else(deltas::conflict)?.1)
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
            .take(t.to_str().map_err(|_| deltas::conflict())?, &digest)?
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
