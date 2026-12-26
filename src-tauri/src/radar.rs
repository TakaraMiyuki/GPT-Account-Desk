use crate::{model::now, vault::write_atomic, AppState};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, time::Duration};
use tauri::State;
use tokio::sync::Mutex;
use url::Url;

const PAGE: &str = "https://prodclub.ai/radar";
const FEED: &str = "https://prodclub.ai/api/v1/radar/codex";
const MAX_BYTES: usize = 512 * 1024;

#[derive(Deserialize, Serialize)]
struct Reset {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    announced_at: String,
    #[serde(default)]
    scheduled_for: Option<String>,
    #[serde(default)]
    observed: bool,
    url: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Stats {
    avg_interval_days: Option<f64>,
    last_reset_at: Option<String>,
    total: u32,
}

#[derive(Deserialize, Serialize)]
struct Watch {
    level: String,
    expires_at: String,
    chance_percent: Option<f64>,
}

#[derive(Deserialize, Serialize)]
struct Feed {
    fetched_at: String,
    latest_reset: Option<Reset>,
    scheduled_reset: Option<Reset>,
    resets: Vec<Reset>,
    stats: Stats,
    watch: Option<Watch>,
}

#[derive(Deserialize)]
struct Envelope {
    data: Feed,
}

#[derive(Deserialize, Serialize)]
pub struct Snapshot {
    checked_at: u64,
    data: Feed,
}

pub struct RadarStore {
    path: PathBuf,
    // Record failures too, so repeated dashboard navigation cannot hammer the source.
    attempt: Mutex<Option<(u64, Option<String>)>>,
}

impl RadarStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            attempt: Mutex::new(None),
        }
    }

    fn read(&self) -> Option<Snapshot> {
        let bytes = fs::read(&self.path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    async fn sync(&self, manual: bool) -> Result<Snapshot, String> {
        let mut attempt = self.attempt.lock().await;
        let minimum = if manual { 60 } else { 300 };
        let cached = self.read();
        let time = now();
        if let Some((at, failure)) = attempt.as_ref() {
            let cooldown = if manual && (failure.is_some() || cached.is_none()) {
                3
            } else {
                minimum
            };
            if time.saturating_sub(*at) < cooldown {
                match failure {
                    Some(error) => return Err(error.clone()),
                    None => {
                        if let Some(snapshot) = cached {
                            return Ok(snapshot);
                        }
                    }
                }
            }
        }
        if let Some(snapshot) = cached {
            if time.saturating_sub(snapshot.checked_at) < minimum {
                return Ok(snapshot);
            }
        }
        let result = self.fetch().await;
        *attempt = Some((now(), result.as_ref().err().cloned()));
        result
    }

    async fn fetch(&self) -> Result<Snapshot, String> {
        let client = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .user_agent(concat!("AccountDesk/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| "无法初始化重置雷达连接。")?;
        let mut response = client
            .get(FEED)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| "无法连接 ProdClub 重置雷达。")?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "读取重置雷达数据失败。")?
        {
            if chunk.len() > MAX_BYTES - bytes.len() {
                return Err("重置雷达响应超过大小限制。".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let mut data = serde_json::from_slice::<Envelope>(&bytes)
            .map_err(|_| "无法识别重置雷达数据。")?
            .data;
        data.resets.sort_by_cached_key(|entry| {
            std::cmp::Reverse(chrono::DateTime::parse_from_rfc3339(&entry.announced_at).ok())
        });
        let snapshot = Snapshot {
            checked_at: now(),
            data,
        };
        let saved = serde_json::to_vec(&snapshot).map_err(|_| "无法编码重置雷达数据。")?;
        write_atomic(&self.path, &saved).map_err(|_| "无法保存重置雷达缓存。")?;
        Ok(snapshot)
    }
}

#[tauri::command]
pub fn read_radar(state: State<'_, AppState>) -> Option<Snapshot> {
    state.radar.read()
}

#[tauri::command]
pub async fn sync_radar(state: State<'_, AppState>, manual: bool) -> Result<Snapshot, String> {
    state.radar.sync(manual).await
}

#[tauri::command]
pub fn open_radar_source(url: Option<String>) -> Result<(), String> {
    let address = url.as_deref().unwrap_or(PAGE);
    if address != PAGE
        && !Url::parse(address).is_ok_and(|url| {
            url.scheme() == "https"
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && matches!(
                    url.host_str(),
                    Some("x.com" | "twitter.com" | "www.x.com" | "www.twitter.com")
                )
                && url.path_segments().is_some_and(|mut parts| {
                    parts.next().is_some_and(|name| !name.is_empty())
                        && parts.next() == Some("status")
                        && parts.next().is_some_and(|id| {
                            !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
                        })
                        && parts.next().is_none()
                })
        })
    {
        return Err("公告原文链接格式不受支持。".into());
    }
    open::that_detached(address).map_err(|_| "无法打开公告来源。".into())
}
