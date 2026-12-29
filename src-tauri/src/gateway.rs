//! Local, session-scoped Responses gateway. No account data in layout or logs.
use crate::{get_account, now, AppState, ConnectionState, LOCKED};
use http_body_util::{combinators::UnsyncBoxBody, BodyExt, Full, Limited, StreamBody};
use hyper::{
    body::{Bytes, Frame, Incoming},
    service::service_fn,
    Request, Response,
};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    convert::Infallible,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Manager, WebviewWindow};
use tokio::{net::TcpListener, sync::oneshot, task::JoinSet};
use uuid::Uuid;
use zeroize::Zeroizing;

type Reply = Response<UnsyncBoxBody<Bytes, reqwest::Error>>;
type Credentials = Arc<dyn Fn(Uuid) -> Result<Login, String> + Send + Sync>;

#[derive(Deserialize)]
struct Login {
    tokens: Tokens,
}
#[derive(Deserialize)]
struct Tokens {
    access_token: Zeroizing<String>,
    account_id: String,
}

type Principal = (String, String);

#[cfg(test)]
pub(crate) fn eligible(state: &AppState, generation: u64, id: Uuid) -> bool {
    login(state, generation, id).is_ok()
}

fn login(state: &AppState, generation: u64, id: Uuid) -> Result<(Principal, Login), String> {
    let version = {
        let mut inner = state.guard()?;
        inner.expire();
        if inner.generation != generation {
            return Err(LOCKED.into());
        }
        let vault = inner.vault()?;
        let row = get_account(&vault.book.accounts, id)?;
        if let Some(obs) = row.observation() {
            if obs.identity_unverified
                || matches!(
                    obs.state,
                    ConnectionState::Reauth | ConnectionState::IdentityMismatch
                )
                || obs.quota.as_ref().is_some_and(|q| {
                    matches!(
                        q.status,
                        crate::quota::QuotaStatus::LimitReached
                            | crate::quota::QuotaStatus::WorkspaceLimited
                    ) || q
                        .windows
                        .iter()
                        .any(|w| w.used_percent >= 100.0 && w.resets_at.is_none_or(|t| t > now()))
                })
            {
                return Err("请先核验授权和额度。".into());
            }
        }
        vault.probe_version(row)?
    };
    // Reuse desktop identity, workspace, permission and vault-generation checks.
    let raw = crate::quick_switch::fingerprint_auth(state, id, generation, &version)?;
    let auth: Login = serde_json::from_slice(&raw).map_err(|_| "本机授权不可用。")?;
    if auth.tokens.access_token.is_empty() || auth.tokens.account_id.is_empty() {
        return Err("授权不完整。".into());
    }
    let identity = crate::desktop_monitor::file_identity(&raw).ok_or("无法核验本机身份。")?;
    let user = identity.user_id.ok_or("缺少用户标识。")?;
    Ok(((user, auth.tokens.account_id.clone()), auth))
}

#[derive(Default)]
struct Routing {
    cursor: usize,
    bound: HashMap<String, Uuid>,
    cooling: HashMap<Uuid, u64>,
    requests: u64,
    recent: VecDeque<Value>,
}
impl Routing {
    fn order(&mut self, ids: &[Uuid], session: Option<&str>, rotate: bool) -> Vec<Uuid> {
        self.cooling.retain(|_, until| *until > now());
        if let Some(id) = session.and_then(|s| self.bound.get(s)) {
            return vec![*id]
                .into_iter()
                .filter(|i| !self.cooling.contains_key(i))
                .collect();
        }
        let mut order = ids.to_vec();
        if rotate {
            order.rotate_left(self.cursor);
            self.cursor = (self.cursor + 1) % ids.len();
        }
        order.retain(|id| !self.cooling.contains_key(id));
        order
    }
    fn record(&mut self, id: Option<Uuid>, code: u16) {
        self.recent
            .push_front(json!({"time":now(),"id":id,"code":code}));
        self.recent.truncate(12);
    }
}
struct Gateway {
    ids: Vec<Uuid>,
    port: u16,
    rotate: bool,
    key: Zeroizing<String>,
    routing: Mutex<Routing>,
    credentials: Credentials,
    client: reqwest::Client,
    #[cfg(test)]
    endpoint: Option<String>,
}
pub(crate) struct Running {
    service: Arc<Gateway>,
    // Dropping the sender shuts down the listener and its connection tasks.
    stop: oneshot::Sender<()>,
}

#[tauri::command]
pub async fn cluster_gateway(
    app: AppHandle,
    window: WebviewWindow,
    generation: u64,
    action: String,
    ids: Option<Vec<Uuid>>,
    port: Option<u16>,
    rotate: Option<bool>,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err(LOCKED.into());
    }
    let state = app.state::<AppState>();
    let proxy = {
        let mut inner = state.guard()?;
        inner.expire();
        if inner.generation != generation {
            return Err(LOCKED.into());
        }
        let proxy = inner.vault()?.book.settings.codex_proxy;
        if inner.gateway.as_ref().is_some_and(|g| g.stop.is_closed()) {
            inner.gateway = None;
        }
        match action.as_str() {
            "stop" => {
                inner.gateway = None;
                return Ok(Value::Null);
            }
            "copy" => {
                let g = inner.gateway.as_ref().ok_or("服务已停止。")?;
                crate::copy_and_clear(app.clone(), &g.service.key)?;
                return Ok(Value::Null);
            }
            "status" => {
                let Some(g) = inner.gateway.as_ref() else {
                    return Ok(Value::Null);
                };
                let s = &g.service;
                let r = s.routing.lock().map_err(|_| "无法读取服务状态。")?;
                return Ok(
                    json!({"ids":s.ids,"port":s.port,"rotate":s.rotate,"requests":r.requests,
                    "recent":r.recent,"cooling":r.cooling.values().filter(|t|**t>now()).count()}),
                );
            }
            "start" if inner.gateway.is_none() => (),
            _ => return Err("请先停止现有服务。".into()),
        }
        proxy
    };
    let ids = ids.unwrap_or_default();
    if ids.is_empty() || ids.len() > 64 || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Err("请选择 1 至 64 个不同的本机账号。".into());
    }
    let port = port
        .filter(|p| *p >= 1024)
        .ok_or("端口范围为 1024 至 65535。")?;
    let host = app.clone();
    let pool = ids.clone();
    let principals = tauri::async_runtime::spawn_blocking(move || {
        let mut principals = HashMap::new();
        for (index, id) in pool.into_iter().enumerate() {
            let (principal, _) =
                login(&host.state::<AppState>(), generation, id).map_err(|_| {
                    format!(
                        "第 {} 个账号不可用，请检查本机授权、管理权限和额度。",
                        index + 1
                    )
                })?;
            principals.insert(id, principal);
        }
        Ok::<_, String>(principals)
    })
    .await
    .map_err(|_| "核验账号失败。")??;
    // A reused row ID must never grant an existing client a different identity.
    let host = app.clone();
    let credentials: Credentials = Arc::new(move |id| {
        let (principal, auth) = login(&host.state::<AppState>(), generation, id)?;
        if principals.get(&id) != Some(&principal) {
            return Err("账号身份已变更。".into());
        }
        Ok(auth)
    });
    let client = proxy
        .quota_client(reqwest::Client::builder())?
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|_| "创建网络客户端失败。")?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|_| "端口被占用或不可用，请更换端口。")?;
    let service = Arc::new(Gateway {
        ids,
        port,
        rotate: rotate.unwrap_or(true),
        client,
        credentials,
        routing: Mutex::default(),
        key: Zeroizing::new(format!(
            "ad-{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        )),
        #[cfg(test)]
        endpoint: None,
    });
    let (stop, rx) = oneshot::channel();
    let mut inner = state.guard()?;
    inner.expire();
    if inner.generation != generation || inner.gateway.is_some() {
        return Err("账号库或服务状态已变化。".into());
    }
    inner.gateway = Some(Running {
        service: service.clone(),
        stop,
    });
    tauri::async_runtime::spawn(serve(listener, service, rx));
    Ok(Value::Null)
}

async fn serve(listener: TcpListener, service: Arc<Gateway>, mut stop: oneshot::Receiver<()>) {
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _=&mut stop=>break,
            Some(_)=tasks.join_next(),if !tasks.is_empty()=>(),
            result=listener.accept(),if tasks.len()<16=>{
                let Ok((socket,_))=result else{break};
                let g=service.clone();
                tasks.spawn(async move{
                    let api=service_fn(move|req|{let g=g.clone();async move{Ok::<_,Infallible>(handle(g,req).await)}});
                    let _=hyper::server::conn::http1::Builder::new().keep_alive(false)
                        .timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(Duration::from_secs(10))
                        .serve_connection(TokioIo::new(socket),api).await;
                });
            }
        }
    }
    tasks.shutdown().await;
}

fn error(code: u16, message: &str) -> Reply {
    let body = Full::new(Bytes::from(
        json!({"error":{"message":message}}).to_string(),
    ))
    .map_err(|e| match e {})
    .boxed_unsync();
    Response::builder()
        .status(code)
        .header("content-type", "application/json")
        .body(body)
        .unwrap()
}

async fn handle(g: Arc<Gateway>, req: Request<Incoming>) -> Reply {
    let h = req.headers();
    if h.contains_key("origin")
        || h.get("host").and_then(|v| v.to_str().ok())
            != Some(format!("127.0.0.1:{}", g.port).as_str())
    {
        return error(403, "仅接受本机客户端");
    }
    if h.get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        != Some(g.key.as_str())
    {
        return error(401, "本地密钥无效");
    }
    if req.method() != "POST" || req.uri().path() != "/v1/responses" {
        return error(404, "仅支持 POST /v1/responses");
    }
    if h.contains_key("x-codex-turn-state") || h.contains_key("content-encoding") {
        return error(400, "请发送未压缩的完整对话");
    }
    let session = h
        .get("session_id")
        .or_else(|| h.get("x-session-id"))
        .and_then(|s| s.to_str().ok())
        .map(str::to_owned);
    let Ok(Ok(raw)) = tokio::time::timeout(
        Duration::from_secs(20),
        Limited::new(req.into_body(), 8 * 1024 * 1024).collect(),
    )
    .await
    else {
        return error(413, "请求超时或超过 8 MiB");
    };
    let Ok(mut body) = serde_json::from_slice::<Value>(&raw.to_bytes()) else {
        return error(400, "无效 JSON");
    };
    if body["model"].as_str().is_none_or(str::is_empty)
        || !body["input"].is_array()
        || body["stream"] != true
        || !body["previous_response_id"].is_null()
        || !body["conversation"].is_null()
        || body["background"] == true
    {
        return error(
            400,
            "需要 model、完整 input 数组和 stream=true，不支持增量续接",
        );
    }
    body["store"] = json!(false);
    if body["instructions"].is_null() {
        body["instructions"] = json!("")
    }
    let session = session.or_else(|| body["prompt_cache_key"].as_str().map(str::to_owned));
    if session
        .as_ref()
        .is_some_and(|s| s.is_empty() || s.len() > 256)
    {
        return error(400, "会话标识无效");
    }
    let order = {
        let mut r = g.routing.lock().unwrap();
        r.requests += 1;
        r.order(&g.ids, session.as_deref(), g.rotate)
    };
    for id in order {
        let get = g.credentials.clone();
        let Ok(Ok(login)) = tokio::task::spawn_blocking(move || get(id)).await else {
            continue;
        };
        if let Some(s) = &session {
            let mut r = g.routing.lock().unwrap();
            if r.bound.get(s).is_some_and(|old| *old != id) {
                return error(409, "会话已绑定，请重试");
            }
            if !r.bound.contains_key(s) && r.bound.len() >= 2048 {
                return error(503, "会话数已达上限");
            }
            r.bound.insert(s.clone(), id);
        }
        let endpoint = "https://chatgpt.com/backend-api/codex/responses";
        #[cfg(test)]
        let endpoint = g.endpoint.as_deref().unwrap_or(endpoint);
        // Only construct known headers. Never forward local keys, cookies or routing hints.
        let result = g
            .client
            .post(endpoint)
            .bearer_auth(login.tokens.access_token.as_str())
            .header("ChatGPT-Account-Id", login.tokens.account_id)
            .header("Accept", "text/event-stream")
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await;
        let Ok(up) = result else {
            g.routing.lock().unwrap().record(Some(id), 502);
            return error(502, "上游连接失败，未重放请求");
        };
        let code = up.status().as_u16();
        if code != 200
            || !up
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("text/event-stream"))
        {
            let code = if code >= 400 { code } else { 502 };
            let mut r = g.routing.lock().unwrap();
            if matches!(code, 401 | 403 | 429 | 503) {
                let delay = up
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                    .unwrap_or(60);
                r.cooling.insert(id, now() + delay.clamp(1, 86400));
            }
            r.record(Some(id), code);
            return error(code, "上游拒绝请求或响应格式不支持，请检查授权、额度及模型");
        }
        g.routing.lock().unwrap().record(Some(id), 200);
        let stream = futures_util::stream::try_unfold(up, |mut res| async move {
            Ok::<_, reqwest::Error>(res.chunk().await?.map(|chunk| (Frame::data(chunk), res)))
        });
        return Response::builder()
            .header("content-type", "text/event-stream")
            .header("cache-control", "no-store")
            .body(StreamBody::new(stream).boxed_unsync())
            .unwrap();
    }
    g.routing.lock().unwrap().record(None, 503);
    error(503, "账号不可用或冷却中，请稍后重试")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn pinned_sessions_never_silently_move() {
        let ids = [Uuid::new_v4(), Uuid::new_v4()];
        let mut r = Routing::default();
        assert_eq!(r.order(&ids, None, true), ids);
        assert_eq!(r.order(&ids, None, true), [ids[1], ids[0]]);
        r.bound.insert("one".into(), ids[0]);
        r.cooling.insert(ids[0], now() + 60);
        assert!(r.order(&ids, Some("one"), true).is_empty());
        assert_eq!(r.order(&ids, None, false), [ids[1]]);
        r.cooling.insert(ids[0], 0);
        assert_eq!(r.order(&ids, Some("one"), true), [ids[0]]);
    }

    #[tokio::test]
    async fn loopback_auth_stream_routing_and_shutdown() {
        let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/responses", up.local_addr().unwrap());
        let mock = tokio::spawn(async move {
            for (index, expected) in ["alpha", "alpha", "beta"].into_iter().enumerate() {
                let (mut sock, _) = up.accept().await.unwrap();
                let mut raw = Vec::new();
                loop {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(end) = raw.windows(4).position(|v| v == b"\r\n\r\n") {
                        if let Ok(v) = serde_json::from_slice::<Value>(&raw[end + 4..]) {
                            assert_eq!(v["store"], false);
                            break;
                        }
                    }
                }
                let request = String::from_utf8(raw).unwrap().to_ascii_lowercase();
                assert!(request.contains(&format!("authorization: bearer {expected}")));
                assert!(!request.contains("local-secret") && !request.contains("cookie:"));
                if index == 2 {
                    sock.write_all(b"HTTP/1.1 429 Busy\r\nContent-Length: 6\r\n\r\nsecret")
                        .await
                        .unwrap();
                } else {
                    sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: 1\n\n").await.unwrap();
                    sock.write_all(b"data: 2\n\n").await.unwrap();
                }
            }
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let g = Arc::new(Gateway {
            ids: vec![a, b],
            port,
            rotate: true,
            client: client.clone(),
            routing: Mutex::default(),
            key: Zeroizing::new("local-secret".into()),
            endpoint: Some(endpoint),
            credentials: Arc::new(move |id| {
                Ok(Login {
                    tokens: Tokens {
                        access_token: Zeroizing::new(if id == a {
                            "alpha".into()
                        } else {
                            "beta".into()
                        }),
                        account_id: id.to_string(),
                    },
                })
            }),
        });
        let (stop, rx) = oneshot::channel();
        let server = tokio::spawn(serve(listener, g.clone(), rx));
        let post = || {
            client
                .post(format!("http://127.0.0.1:{port}/v1/responses"))
                .header("cookie", "never")
                .body(r#"{"model":"test","input":[],"stream":true}"#)
        };
        assert_eq!(post().send().await.unwrap().status(), 401);
        let send = || post().bearer_auth("local-secret");
        assert_eq!(
            send()
                .header("Origin", "https://example.org")
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        assert_eq!(send().body("{}").send().await.unwrap().status(), 400);
        for _ in 0..2 {
            let reply = send().header("session_id", "one").send().await.unwrap();
            assert_eq!(reply.text().await.unwrap(), "data: 1\n\ndata: 2\n\n");
        }
        let rejected = send().send().await.unwrap();
        assert_eq!(rejected.status(), 429);
        assert!(!rejected.text().await.unwrap().contains("secret"));
        mock.await.unwrap();
        assert!(g.routing.lock().unwrap().cooling.contains_key(&b));
        drop(stop);
        server.await.unwrap();
        assert!(send().send().await.is_err());
    }
}
