use crate::{error::ApiError, state::AppState};
use axum::{
    extract::FromRequestParts,
    http::{header::AUTHORIZATION, request::Parts},
};
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;
use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

type HmacSha256 = Hmac<Sha256>;

pub fn hash_token(pepper: &[u8], token: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(pepper).expect("HMAC accepts any key length");
    mac.update(token.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

pub fn generate_token() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    format!(
        "acb_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

#[derive(Clone, Debug)]
pub struct AuthUser {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub device_id: String,
    pub role: String,
}

impl AuthUser {
    pub fn can_manage(&self) -> bool {
        matches!(self.role.as_str(), "admin" | "owner")
    }
    pub fn require_member(&self) -> Result<(), ApiError> {
        if self.role == "member" || self.can_manage() {
            Ok(())
        } else {
            Err(ApiError::forbidden())
        }
    }
}

#[derive(Default)]
pub struct RateLimiter {
    attempts: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl RateLimiter {
    pub fn allow(&self, user_id: &str) -> bool {
        self.allow_with_limit(user_id, 120)
    }

    pub fn allow_authenticated(&self, user_id: &str) -> bool {
        self.allow_with_limit(user_id, 600)
    }

    pub fn allow_with_limit(&self, key: &str, limit: usize) -> bool {
        let now = Instant::now();
        let window = Duration::from_secs(60);
        let Ok(mut attempts) = self.attempts.lock() else {
            return false;
        };
        if attempts.len() > 1024 {
            attempts.retain(|_, q| {
                while q
                    .front()
                    .is_some_and(|seen| now.duration_since(*seen) > window)
                {
                    q.pop_front();
                }
                !q.is_empty()
            });
        }
        let queue = attempts.entry(key.to_owned()).or_default();
        while queue
            .front()
            .is_some_and(|seen| now.duration_since(*seen) > window)
        {
            queue.pop_front();
        }
        if queue.len() >= limit {
            return false;
        }
        queue.push_back(now);
        true
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(ApiError::unauthorized)?;
        let hash = hash_token(&state.pepper, token);
        let user = crate::db::find_user_by_hash(&state.pool, &hash)
            .await
            .map_err(ApiError::internal)?
            .ok_or_else(ApiError::unauthorized)?;
        if !state.rate_limit.allow_authenticated(&user.device_id) {
            return Err(ApiError::rate_limited());
        }
        // An enabled workspace has exactly one filtered snapshot. No legacy
        // directory, credential, observation, event or role routes remain reachable.
        if crate::grades::enabled(&state.pool, &user.team_id).await? {
            let p = parts.uri.path();
            if !matches!(
                p,
                "/v1/team" | "/v1/stream" | "/v1/grades" | "/v1/me" | "/v1/invites"
            ) && !p.starts_with("/v1/invites/")
            {
                return Err(ApiError::forbidden());
            }
            if !matches!(p, "/v1/team" | "/v1/grades" | "/v1/stream") {
                let grade:Option<i64>=sqlx::query_scalar("SELECT grade FROM users WHERE id=? AND disabled=0 AND (contract_end IS NULL OR contract_end>?)")
                .bind(&user.id).bind(account_desk_protocol::now_seconds()).fetch_optional(&state.pool).await?;
                if grade.is_none_or(|g| p != "/v1/me" && g < 7) {
                    return Err(ApiError::forbidden());
                }
            }
        }
        Ok(Self {
            id: user.id,
            team_id: user.team_id,
            name: user.name,
            role: user.role,
            device_id: user.device_id,
        })
    }
}
