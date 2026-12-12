//! SSE only invalidates cached data. REST owns the cursor, revision checks and imports.
use super::client_builder;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Hint {
    Usage,
    Events,
    Snapshot,
}

// Keep only the event field. Data may be large, split across arbitrary byte
// boundaries, or contain secrets in future protocols. Never buffer the payload.
#[derive(Default)]
struct Decoder {
    prefix: Vec<u8>,
    previous_cr: bool,
    kind: Option<Hint>,
    data: bool,
}

impl Decoder {
    fn feed(&mut self, bytes: &[u8]) -> Option<Hint> {
        let mut pending = None;
        for &byte in bytes {
            let crlf = self.previous_cr && byte == b'\n';
            self.previous_cr = byte == b'\r';
            if crlf {
                continue;
            }
            if !matches!(byte, b'\n' | b'\r') {
                if self.prefix.len() < 64 {
                    self.prefix.push(byte);
                }
                continue;
            }
            if self.prefix.is_empty() {
                if self.data {
                    pending = pending.max(Some(self.kind.unwrap_or(Hint::Events)));
                }
                self.kind = None;
                self.data = false;
            } else if let Some(name) = self.prefix.strip_prefix(b"event:") {
                self.kind = Some(match name.trim_ascii() {
                    b"usage.changed" => Hint::Usage,
                    b"team.changed" | b"snapshot.required" => Hint::Snapshot,
                    _ => Hint::Events,
                });
            } else if self.prefix.starts_with(b"data:") || self.prefix == b"data" {
                self.data = true;
            }
            self.prefix.clear();
        }
        pending
    }
}

#[derive(Default)]
struct Inbox {
    connected: bool,
    pending: Option<Hint>,
}

pub(super) struct Subscription {
    task: JoinHandle<()>,
    inbox: Arc<Mutex<Inbox>>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Subscription {
    pub fn start(
        base: &str,
        token: &str,
        since: i64,
        mut epoch: watch::Receiver<u64>,
    ) -> Option<Self> {
        let request = client_builder()
            // No whole-response timeout. The server sends a heartbeat every 15s.
            .read_timeout(Duration::from_secs(40))
            .build()
            .ok()?
            .get(format!("{base}/v1/stream"))
            .bearer_auth(token)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .header("Last-Event-ID", since.to_string());
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let output = inbox.clone();
        let task = tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = epoch.changed() => {},
                _ = Self::read(request, output) => {}
            }
        });
        Some(Self { task, inbox })
    }

    async fn read(request: reqwest::RequestBuilder, output: Arc<Mutex<Inbox>>) {
        let Ok(Ok(mut response)) =
            tokio::time::timeout(Duration::from_secs(12), request.send()).await
        else {
            return;
        };
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .unwrap_or("");
        if response.status() != reqwest::StatusCode::OK
            || !mime.trim().eq_ignore_ascii_case("text/event-stream")
        {
            return;
        }
        // Re-read the snapshot after subscribing, including ephemeral changes
        // that happened between the REST request and this connection.
        if let Ok(mut inbox) = output.lock() {
            inbox.connected = true;
            inbox.pending = Some(Hint::Snapshot);
        }
        let mut decoder = Decoder::default();
        while let Ok(Some(bytes)) = response.chunk().await {
            if let Some(hint) = decoder.feed(&bytes) {
                if let Ok(mut inbox) = output.lock() {
                    inbox.pending = inbox.pending.max(Some(hint));
                }
            }
        }
    }

    pub fn finished(&self) -> bool {
        self.task.is_finished()
    }

    pub fn take(&self) -> (bool, Option<Hint>) {
        self.inbox
            .lock()
            .map(|mut i| (i.connected, i.pending.take()))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_handle_split_lines_heartbeats_and_coalescing() {
        let mut parser = Decoder::default();
        assert_eq!(parser.feed(b":ping\r\n\r\n"), None);
        assert_eq!(parser.feed(b"event: usage.cha"), None);
        assert_eq!(parser.feed(b"nged\r\ndata:{}\r"), None);
        assert_eq!(parser.feed(b"\n\r\n"), Some(Hint::Usage));
        assert_eq!(
            parser.feed(b"event: account.updated\ndata: {}\n\nevent: usage.changed\ndata: {}\n\n"),
            Some(Hint::Events)
        );
        assert_eq!(
            parser.feed(b"id: 18\nevent: snapshot.required\ndata: {}\n\n"),
            Some(Hint::Snapshot)
        );
        assert_eq!(parser.feed(b"data: "), None);
        assert_eq!(parser.feed(&[b'x'; 128 * 1024]), None);
        assert!(parser.prefix.len() <= 64);
        assert_eq!(parser.feed(b"\n\n"), Some(Hint::Events));
    }
}
