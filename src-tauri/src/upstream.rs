//! Per-account backoff for this client. Keep it outside the encrypted book so
//! lock/unlock and local preference edits do not restart upstream requests.
use crate::codex_proxy::ProxyPlan;
use reqwest::header::{HeaderMap, DATE, RETRY_AFTER};
use std::{collections::HashMap, sync::Mutex, time::Instant};
use uuid::Uuid;

pub(crate) const WAIT: &str = "上游要求等待，已暂停该账号的在线请求。请在账号详情查看可重试时间。";
const DEFAULT_DELAY: u64 = 15 * 60;

#[derive(Default)]
pub(crate) struct Limits(Mutex<HashMap<Uuid, Deadline>>);

struct Deadline {
    started: Instant,
    seconds: u64,
}

impl Deadline {
    fn remaining(&self) -> u64 {
        self.seconds
            .saturating_sub(self.started.elapsed().as_secs())
    }
}

fn delay(status: u16, headers: &HeaderMap, now: i64) -> Option<u64> {
    if status != 429
        && !((status == 403 || (500..600).contains(&status)) && headers.contains_key(RETRY_AFTER))
    {
        return None;
    }
    let date = |value: &str| {
        chrono::DateTime::parse_from_rfc2822(value)
            .ok()
            .map(|v| v.timestamp())
    };
    let seconds = headers
        .get(RETRY_AFTER)
        .and_then(|h| h.to_str().ok())
        .and_then(|raw| {
            let raw = raw.trim();
            if raw.bytes().all(|b| b.is_ascii_digit()) {
                return raw.parse().ok();
            }
            let base = headers
                .get(DATE)
                .and_then(|v| v.to_str().ok())
                .and_then(date)
                .unwrap_or(now);
            Some(date(raw)?.saturating_sub(base).max(0) as u64)
        });
    Some(seconds.filter(|s| *s > 0).unwrap_or(DEFAULT_DELAY))
}

impl Limits {
    fn remaining(&self, id: Uuid) -> u64 {
        let mut waits = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(deadline) = waits.get(&id) else {
            return 0;
        };
        let left = deadline.remaining();
        if left == 0 {
            waits.remove(&id);
        }
        left
    }

    pub(crate) fn retry_at(&self, id: Uuid) -> Option<u64> {
        let left = self.remaining(id);
        (left > 0).then(|| crate::model::now().saturating_add(left))
    }

    pub(crate) fn check(&self, id: Uuid) -> Result<(), &'static str> {
        (self.remaining(id) == 0).then_some(()).ok_or(WAIT)
    }

    pub(crate) fn defer(&self, id: Uuid, seconds: u64) {
        let mut waits = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if waits.get(&id).is_none_or(|old| old.remaining() < seconds) {
            waits.insert(
                id,
                Deadline {
                    started: Instant::now(),
                    seconds,
                },
            );
        }
    }

    pub(crate) fn account<'a>(&'a self, id: Uuid, proxy: &'a ProxyPlan) -> AccountClient<'a> {
        AccountClient {
            limits: self,
            id,
            proxy,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AccountClient<'a> {
    limits: &'a Limits,
    id: Uuid,
    pub(crate) proxy: &'a ProxyPlan,
}

impl AccountClient<'_> {
    pub(crate) fn check(self) -> Result<(), &'static str> {
        self.limits.check(self.id)
    }

    pub(crate) async fn send(
        self,
        request: reqwest::RequestBuilder,
        transport_error: fn(reqwest::Error) -> &'static str,
    ) -> Result<reqwest::Response, &'static str> {
        self.check()?;
        let response = request.send().await.map_err(transport_error)?;
        let status = response.status().as_u16();
        if let Some(seconds) = delay(status, response.headers(), chrono::Utc::now().timestamp()) {
            self.limits.defer(self.id, seconds);
            // Preserve the permission decision as well as the requested delay.
            if status != 403 {
                return Err(WAIT);
            }
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_after_honors_server_time_and_fails_closed_on_invalid_waits() {
        let mut h = HeaderMap::new();
        assert_eq!(delay(429, &h, 0), Some(900));
        assert_eq!(delay(503, &h, 0), None);
        h.insert(RETRY_AFTER, "3600".parse().unwrap());
        for code in [429, 403, 502, 503, 504] {
            assert_eq!(delay(code, &h, 0), Some(3600));
        }
        for code in [200, 302, 401, 404] {
            assert_eq!(delay(code, &h, 0), None);
        }
        h.insert(DATE, "Wed, 21 Oct 2015 07:26:00 GMT".parse().unwrap());
        h.insert(
            RETRY_AFTER,
            "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap(),
        );
        assert_eq!(delay(429, &h, 0), Some(120));
        for bad in ["0", "-4", "not a date"] {
            h.insert(RETRY_AFTER, bad.parse().unwrap());
            assert_eq!(delay(429, &h, 0), Some(900));
        }
    }

    #[test]
    fn late_response_cannot_shorten_wait_and_other_accounts_are_independent() {
        let limits = Limits::default();
        let id = Uuid::new_v4();
        limits.defer(id, 3600);
        limits.defer(id, 60);
        assert!(limits.remaining(id) > 3500);
        assert!(limits.check(Uuid::new_v4()).is_ok());
        assert_eq!(limits.check(id), Err(WAIT));
        limits.0.lock().unwrap().get_mut(&id).unwrap().started -=
            std::time::Duration::from_secs(3601);
        assert!(limits.check(id).is_ok());
        assert!(limits.retry_at(id).is_none());
    }
}
