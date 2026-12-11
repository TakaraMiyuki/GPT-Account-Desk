use super::{
    http_client,
    protocol::{AccountView, CreateAccountRequest, EventView, ObservationBatch, TeamInfo},
    TeamConfig,
};
use crate::AppState;
use serde::Serialize;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

const UPLOAD_INTERVAL: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_secs(5);

pub async fn run(app: AppHandle) {
    let mut last_upload = Instant::now() - UPLOAD_INTERVAL;
    let mut last_poll = Instant::now() - POLL_INTERVAL;
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let state = app.state::<AppState>();
        let generation = {
            let mut inner = match state.guard() {
                Ok(inner) => inner,
                Err(_) => {
                    state.team.stop();
                    continue;
                }
            };
            inner.expire();
            inner.current.as_ref().map(|_| inner.generation)
        };
        let Some(generation) = generation else {
            state.team.stop();
            continue;
        };
        if let Ok(mut inner) = state.guard() {
            inner.expire();
            if let Some(vault) = inner.current.as_mut() {
                state.team.load(vault, generation);
            }
        }
        if !state.team.enabled() {
            continue;
        }
        let config = state.team.config();
        let Some(token) = state.team.token() else {
            state.team.set_error("未配置团队访问令牌。");
            continue;
        };
        if config.server_url.is_empty() || config.team_id.is_empty() {
            continue;
        }
        let requested = state.team.take_request();
        if requested || last_upload.elapsed() >= UPLOAD_INTERVAL {
            last_upload = Instant::now();
            let shares = {
                let mut inner = match state.guard() {
                    Ok(inner) => inner,
                    Err(_) => {
                        state.team.set_error("账号库暂时无法读取。");
                        continue;
                    }
                };
                inner.expire();
                let Some(vault) = inner.current.as_ref() else {
                    continue;
                };
                state.team.shares(&vault.book.accounts)
            };
            if let Err(error) = upload(&state, &config, token.as_str(), shares).await {
                state.team.set_error(error);
            }
        }
        if requested || last_poll.elapsed() >= POLL_INTERVAL {
            last_poll = Instant::now();
            match poll(&state, &config, token.as_str()).await {
                Ok(true) => {
                    let _ = app.emit("team-changed", ());
                }
                Ok(false) => {}
                Err(error) => state.team.set_error(error),
            }
        }
    }
}

async fn upload(
    state: &AppState,
    config: &TeamConfig,
    token: &str,
    shares: Vec<super::Share>,
) -> Result<(), String> {
    if shares.is_empty() {
        return Ok(());
    }
    let client = http_client()?;
    let base = config.server_url.trim_end_matches('/');
    let existing: HashMap<String, AccountView> = state
        .team
        .accounts_snapshot()
        .into_iter()
        .map(|account| (account.remote_id.clone(), account))
        .collect();
    let mut observations = Vec::with_capacity(shares.len());
    for share in shares {
        let current = existing.get(&share.remote_id);
        if current.is_none() {
            let request = CreateAccountRequest {
                remote_id: share.remote_id.clone(),
                label: share.label.clone(),
                plan: share.plan.clone(),
            };
            let response = client
                .post(format!("{base}/v1/accounts"))
                .bearer_auth(token)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body(&request)?)
                .send()
                .await
                .map_err(|error| format!("创建共享账号失败: {error}"))?;
            if !response.status().is_success() && response.status() != reqwest::StatusCode::CONFLICT
            {
                return Err(format!("创建共享账号失败: HTTP {}", response.status()));
            }
        } else if let Some(account) = current {
            if account.label != share.label || account.plan != share.plan {
                let request = serde_json::json!({
                    "label": share.label,
                    "plan": share.plan,
                });
                let response = client
                    .patch(format!("{base}/v1/accounts/{}", share.remote_id))
                    .bearer_auth(token)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body(&request)?)
                    .send()
                    .await
                    .map_err(|error| format!("更新共享账号失败: {error}"))?;
                if !response.status().is_success() {
                    return Err(format!("更新共享账号失败: HTTP {}", response.status()));
                }
            }
        }
        observations.push(share.observation);
    }
    if !observations.is_empty() {
        let batch = ObservationBatch { observations };
        let response = client
            .post(format!("{base}/v1/observations"))
            .bearer_auth(token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body(&batch)?)
            .send()
            .await
            .map_err(|error| format!("上传团队状态失败: {error}"))?;
        if !response.status().is_success() {
            return Err(format!("上传团队状态失败: HTTP {}", response.status()));
        }
    }
    state.team.mark_connected();
    Ok(())
}

async fn poll(state: &AppState, config: &TeamConfig, token: &str) -> Result<bool, String> {
    let client = http_client()?;
    let base = config.server_url.trim_end_matches('/');
    let since = state.team.last_event_id();
    let events_response = client
        .get(format!("{base}/v1/events?since={since}"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| format!("读取团队事件失败: {error}"))?;
    if events_response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("团队访问令牌已失效，请在设置中重新填写。".into());
    }
    if !events_response.status().is_success() {
        return Err(format!(
            "读取团队事件失败: HTTP {}",
            events_response.status()
        ));
    }
    let events_body = events_response
        .text()
        .await
        .map_err(|_| "无法读取团队事件。".to_string())?;
    let events: Vec<EventView> =
        serde_json::from_str(&events_body).map_err(|_| "团队事件格式无法识别。".to_string())?;

    let info_response = client
        .get(format!("{base}/v1/team"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| format!("读取团队信息失败: {error}"))?;
    if !info_response.status().is_success() {
        return Err(format!("读取团队信息失败: HTTP {}", info_response.status()));
    }
    let info_body = info_response
        .text()
        .await
        .map_err(|_| "无法读取团队信息。".to_string())?;
    let info: TeamInfo =
        serde_json::from_str(&info_body).map_err(|_| "团队信息格式无法识别。".to_string())?;

    let need_accounts = !events.is_empty() || state.team.accounts_snapshot().is_empty();
    if need_accounts {
        let accounts_response = client
            .get(format!("{base}/v1/accounts"))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|error| format!("读取共享账号失败: {error}"))?;
        if !accounts_response.status().is_success() {
            return Err(format!(
                "读取共享账号失败: HTTP {}",
                accounts_response.status()
            ));
        }
        let accounts_body = accounts_response
            .text()
            .await
            .map_err(|_| "无法读取共享账号。".to_string())?;
        let accounts: Vec<AccountView> = serde_json::from_str(&accounts_body)
            .map_err(|_| "共享账号格式无法识别。".to_string())?;
        state.team.apply_poll(events, accounts, Some(info));
        Ok(true)
    } else {
        state.team.set_team_info(&info);
        state.team.mark_connected();
        Ok(false)
    }
}

fn body<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|_| "无法编码团队同步请求。".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn mock_server(
        responses: Vec<(&'static str, String)>,
    ) -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for (prefix, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut raw = Vec::new();
                let mut chunk = [0u8; 2048];
                while let Ok(count) = stream.read(&mut chunk) {
                    if count == 0 {
                        break;
                    }
                    raw.extend_from_slice(&chunk[..count]);
                    if raw.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&raw).to_string();
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("")
                    .to_owned();
                seen.lock().unwrap().push(request);
                if !path.starts_with(prefix) {
                    let fallback = format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(fallback.as_bytes());
                    continue;
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (addr, requests)
    }

    fn config(addr: std::net::SocketAddr) -> TeamConfig {
        TeamConfig {
            enabled: true,
            server_url: format!("http://{addr}"),
            team_id: "00000000-0000-4000-8000-0000000000aa".into(),
            device_label: "qa".into(),
            share_all: true,
            auto_import: false,
            excluded: Vec::new(),
        }
    }

    #[tokio::test]
    async fn poll_caches_accounts_and_events() {
        let remote_id = "00000000-0000-4000-8000-0000000000bb";
        let event = serde_json::json!({
            "id": 1,
            "kind": "account.created",
            "accountId": remote_id,
            "payload": { "remoteId": remote_id, "label": "a***@example.com", "plan": "plus" },
            "createdAt": 1
        });
        let account = serde_json::json!({
            "remoteId": remote_id,
            "label": "a***@example.com",
            "plan": "plus",
            "owner": "Alice",
            "createdAt": 1,
            "updatedAt": 1,
            "latest": null
        });
        let team = serde_json::json!({
            "teamId": "00000000-0000-4000-8000-0000000000aa",
            "teamName": "QA",
            "userId": "00000000-0000-4000-8000-0000000000cc",
            "userName": "Alice",
            "protocolVersion": 1
        });
        let (addr, requests) = mock_server(vec![
            ("/v1/events", serde_json::to_string(&vec![event]).unwrap()),
            ("/v1/team", serde_json::to_string(&team).unwrap()),
            (
                "/v1/accounts",
                serde_json::to_string(&vec![account]).unwrap(),
            ),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let state = crate::AppState::new(dir.path()).unwrap();
        let changed = poll(&state, &config(addr), "acb_test").await.unwrap();
        assert!(changed);
        let accounts = state.team.accounts_snapshot();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].remote_id, remote_id);
        assert_eq!(state.team.last_event_id(), 1);
        let view = state.team.view();
        assert!(view.connected);
        assert_eq!(view.team_name.as_deref(), Some("QA"));
        assert_eq!(view.user_name.as_deref(), Some("Alice"));
        assert_eq!(view.accounts.len(), 1);
        let requests = requests.lock().unwrap();
        assert!(requests
            .iter()
            .any(|request| request.contains("/v1/events?since=0")));
        assert!(requests
            .iter()
            .all(|request| request.to_ascii_lowercase().contains("bearer acb_test")));
    }
}
