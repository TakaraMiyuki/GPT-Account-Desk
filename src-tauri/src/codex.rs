//! Desktop credentials are exchanged in memory. No shell, auth file staging or subprocess.
use crate::{
    login,
    model::{now, ConnectionState, Observation},
    upstream::AccountClient,
};
use data_encoding::BASE64URL_NOPAD;
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{future::Future, path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use zeroize::Zeroizing;

const CLIENT: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const ENDPOINT: &str = "https://auth.openai.com/oauth/token";
const TEMP: &str = "授权服务暂时不可用，请稍后再试。";
const INVALID: &str = "授权响应不完整，未保存。";
pub enum Failure {
    Auth,
    SignedOut,
}
impl Failure {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Auth => "授权已被拒绝，请重新授权。",
            Self::SignedOut => "当前没有可续期的授权，请重新登录。",
        }
    }
}

pub struct Identity {
    pub email: String,
    pub user_id: Option<String>,
    pub workspace_id: Option<String>,
    pub plan: Option<String>,
}

pub fn local_home() -> Option<PathBuf> {
    let path = match std::env::var_os("CODEX_HOME").filter(|value| !value.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => PathBuf::from(std::env::var_os("USERPROFILE")?).join(".codex"),
    };
    path.is_absolute().then_some(path)
}

pub(crate) fn initial_observation(identity: &Identity) -> Observation {
    Observation {
        subscription_until: None,
        subscription_check: None,
        state: ConnectionState::Connected,
        checked_at: now(),
        last_success_at: None,
        online_verified_at: None,
        email: Some(identity.email.clone()),
        user_id: identity.user_id.clone(),
        workspace_id: identity.workspace_id.clone(),
        identity_unverified: identity.user_id.is_none(),
        plan: identity.plan.clone(),
        detail: None,
        quota: None,
    }
}

fn secret() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(bytes.as_mut());
    Zeroizing::new(BASE64URL_NOPAD.encode(bytes.as_ref()))
}

fn authorize_url(redirect: &str, state: &str, verifier: &str) -> Result<url::Url, &'static str> {
    let challenge = BASE64URL_NOPAD.encode(&Sha256::digest(verifier.as_bytes()));
    let mut url =
        url::Url::parse("https://auth.openai.com/oauth/authorize").map_err(|_| INVALID)?;
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", CLIENT),
        ("redirect_uri", redirect),
        (
            "scope",
            "openid profile email offline_access api.connectors.read api.connectors.invoke",
        ),
        ("state", state),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
        ("id_token_add_organizations", "true"),
        ("codex_cli_simplified_flow", "true"),
        ("originator", "account_desk"),
    ]);
    Ok(url)
}

// Ignore unrelated local requests. Only a single exact callback can finish the attempt.
fn callback(
    request: &str,
    host: &str,
    state: &str,
) -> Option<Result<Zeroizing<String>, &'static str>> {
    let mut lines = request.split("\r\n");
    let query = lines
        .next()?
        .strip_prefix("GET /auth/callback?")?
        .strip_suffix(" HTTP/1.1")?;
    if query.contains([' ', '#']) {
        return None;
    }
    let mut hosts = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|line| line.split_once(':'))
        .filter(|(k, _)| k.eq_ignore_ascii_case("host"));
    if hosts.next()?.1.trim() != host || hosts.next().is_some() {
        return None;
    }
    let mut params = std::collections::HashMap::new();
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        if params.insert(k, v).is_some() {
            return None;
        }
    }
    if params.get("state")? != state {
        return None;
    }
    if params.contains_key("error") {
        return Some(Err("浏览器授权未完成。"));
    }
    let code = params.get("code")?;
    (!code.is_empty()).then(|| Ok(Zeroizing::new(code.to_string())))
}

async fn read_request(
    socket: &mut TcpStream,
    host: &str,
    state: &str,
) -> Option<Result<Zeroizing<String>, &'static str>> {
    let mut buf = Zeroizing::new(vec![0; 16384]);
    let mut n = 0;
    loop {
        let count = socket.read(&mut buf[n..]).await.ok()?;
        if count == 0 {
            return None;
        }
        n += count;
        if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            return callback(std::str::from_utf8(&buf[..n]).ok()?, host, state);
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Tokens {
    access_token: Zeroizing<String>,
    id_token: Zeroizing<String>,
    #[serde(default)]
    refresh_token: Option<Zeroizing<String>>,
    #[serde(default)]
    account_id: Option<String>,
}
#[derive(Deserialize)]
struct Existing {
    tokens: Tokens,
}
#[derive(Serialize)]
struct Session {
    auth_mode: &'static str,
    tokens: Tokens,
    last_refresh: String,
}

fn session(mut tokens: Tokens, old: Option<Existing>) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let claims = crate::desktop_monitor::claims(&tokens.access_token).ok_or(INVALID)?;
    let workspace = claims["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(INVALID)?;
    if tokens.account_id.as_ref().is_some_and(|s| s != workspace) {
        return Err(INVALID);
    }
    tokens.account_id = Some(workspace.to_owned());
    if tokens.refresh_token.is_none() {
        tokens.refresh_token = old.and_then(|s| s.tokens.refresh_token);
    }
    if tokens.refresh_token.as_deref().is_none_or(|t| t.is_empty()) {
        return Err(INVALID);
    }
    let raw = Zeroizing::new(
        serde_json::to_vec(&Session {
            auth_mode: "chatgpt",
            tokens,
            last_refresh: chrono::Utc::now().to_rfc3339(),
        })
        .map_err(|_| INVALID)?,
    );
    crate::desktop_monitor::file_identity(&raw).ok_or(INVALID)?;
    Ok(raw)
}

// The authorization-code and refresh grants use different wire formats.
fn token_body(params: &[(&str, &str)]) -> Result<(&'static str, String), &'static str> {
    if params.contains(&("grant_type", "refresh_token")) {
        let fields = params
            .iter()
            .copied()
            .collect::<std::collections::BTreeMap<_, _>>();
        Ok((
            "application/json",
            serde_json::to_string(&fields).map_err(|_| INVALID)?,
        ))
    } else {
        Ok((
            "application/x-www-form-urlencoded",
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(params)
                .finish(),
        ))
    }
}

async fn exchange(net: AccountClient<'_>, params: &[(&str, &str)]) -> Result<Tokens, &'static str> {
    let client = net
        .proxy
        .client(reqwest::Client::builder())?
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(40))
        .build()
        .map_err(|_| TEMP)?;
    let (content_type, body) = token_body(params)?;
    let request = client
        .post(ENDPOINT)
        .header("Content-Type", content_type)
        .body(body);
    let mut response = net.send(request, |_| TEMP).await?;
    if response.status().as_u16() == 403 {
        return Err("授权服务拒绝访问（HTTP 403），请在官方客户端核对账号状态，未自动重试。");
    }
    let mut body = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(|_| TEMP)? {
        if body.len() + chunk.len() > 512 * 1024 {
            return Err(INVALID);
        }
        body.extend_from_slice(&chunk);
    }
    if !response.status().is_success() {
        let denied = response.status().as_u16() == 401
            || (response.status().as_u16() == 400
                && serde_json::from_slice::<serde_json::Value>(&body)
                    .is_ok_and(|v| v["error"] == "invalid_grant"));
        return Err(if denied {
            Failure::Auth.message()
        } else {
            TEMP
        });
    }
    serde_json::from_slice(&body).map_err(|_| INVALID)
}

async fn receive(
    listener: TcpListener,
    host: &str,
    state: &str,
) -> Result<Zeroizing<String>, &'static str> {
    loop {
        let (mut socket, _) = listener.accept().await.map_err(|_| TEMP)?;
        let result = timeout(
            Duration::from_secs(3),
            read_request(&mut socket, host, state),
        )
        .await
        .ok()
        .flatten();
        let reply = if result.is_some() {
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nReturn to Account Desk to check authorization.".as_slice()
        } else {
            b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n"
        };
        let _ = timeout(Duration::from_secs(1), socket.write_all(reply)).await;
        if let Some(result) = result {
            return result;
        }
    }
}

pub async fn stage_desktop<F: Future<Output = Result<(), String>>>(
    net: AccountClient<'_>,
    attempt: &login::Attempt,
    existing: Option<&[u8]>,
    open: impl FnOnce(&str) -> bool,
    fill: Option<impl FnOnce(Zeroizing<String>) -> F>,
) -> Result<Zeroizing<Vec<u8>>, login::Error> {
    net.check()?;
    let mut signal = attempt.subscribe();
    let work = async {
        if let Some(raw) = existing {
            let old: Existing = serde_json::from_slice(raw).map_err(|_| INVALID)?;
            let refresh = old
                .tokens
                .refresh_token
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or(Failure::SignedOut.message())?;
            let tokens = exchange(
                net,
                &[
                    ("grant_type", "refresh_token"),
                    ("client_id", CLIENT),
                    ("refresh_token", refresh),
                ],
            )
            .await?;
            return Ok(session(tokens, Some(old))?);
        }
        let listener = match TcpListener::bind(("127.0.0.1", 1455)).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind(("127.0.0.1", 0))
                .await
                .map_err(|_| "无法启动本机授权回调。")?,
        };
        let host = listener.local_addr().map_err(|_| TEMP)?.to_string();
        let redirect = format!("http://{host}/auth/callback");
        let state = secret();
        let verifier = secret();
        let uri = authorize_url(&redirect, &state, &verifier)?;
        // A copied link could reopen in a browser that ignores the account route.
        let copyable_url = (!net.proxy.is_explicit()).then_some(uri.as_str());
        if !attempt.open(copyable_url, || {
            if fill.is_some() {
                login::Stage::Automating
            } else if open(uri.as_str()) {
                login::Stage::Waiting
            } else {
                login::Stage::Manual
            }
        }) {
            return Err(login::Error::Cancelled);
        }
        if net.proxy.is_explicit() && attempt.stage() == login::Stage::Manual {
            return Err(crate::browser::FIXED_OPEN_FAILED.into());
        }
        let automation = async {
            if let Some(fill) = fill {
                if let Err(error) = fill(Zeroizing::new(uri.to_string())).await {
                    return error;
                }
                attempt.manual();
            }
            std::future::pending::<String>().await
        };
        let code = tokio::select! {
            r=receive(listener,&host,&state)=>r?,
            error=automation=>return Err(error.into()),
        };
        attempt.finishing();
        let tokens = exchange(
            net,
            &[
                ("grant_type", "authorization_code"),
                ("client_id", CLIENT),
                ("code", &code),
                ("redirect_uri", &redirect),
                ("code_verifier", &verifier),
            ],
        )
        .await?;
        Ok(session(tokens, None)?)
    };
    let result = tokio::select! {
        biased;
        _=login::cancelled(&mut signal)=>Err(login::Error::Cancelled),
        r=timeout(Duration::from_secs(180),work)=>r.unwrap_or_else(|_|Err("授权已超时，请重新连接。".into())),
    };
    attempt.finishing();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex_proxy::ProxyPlan;
    #[test]
    fn grant_encoding_and_identity_validation() {
        let (mime, body) =
            token_body(&[("grant_type", "authorization_code"), ("code", "+/=")]).unwrap();
        assert!(mime.ends_with("form-urlencoded"));
        assert!(body.ends_with("code=%2B%2F%3D"));
        let (mime, body) =
            token_body(&[("grant_type", "refresh_token"), ("refresh_token", "test")]).unwrap();
        assert_eq!(mime, "application/json");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["refresh_token"],
            "test"
        );
        let jwt = |payload: serde_json::Value| {
            Zeroizing::new(format!(
                "test.{}.mock",
                BASE64URL_NOPAD.encode(payload.to_string().as_bytes())
            ))
        };
        let tokens = |workspace: &str| Tokens {
            id_token: jwt(
                serde_json::json!({"email":"sample@example.com","https://api.openai.com/auth":{"chatgpt_account_id":workspace}}),
            ),
            access_token: jwt(
                serde_json::json!({"https://api.openai.com/auth":{"chatgpt_user_id":"sample","chatgpt_account_id":"w"}}),
            ),
            account_id: None,
            refresh_token: Some(Zeroizing::new("mock".into())),
        };
        assert!(session(tokens("wrong"), None).is_err());
        let raw = session(tokens("w"), None).unwrap();
        let parsed = crate::desktop_monitor::file_identity(&raw).unwrap();
        assert_eq!(parsed.workspace_id.as_deref(), Some("w"));
        assert_eq!(parsed.email, "sample@example.com");
    }
    #[tokio::test]
    async fn unrelated_callback_cannot_finish_a_loopback_login() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let send = async {
            for (state, status) in [("wrong", "400"), ("valid", "200")] {
                let mut stream = TcpStream::connect(&host).await.unwrap();
                stream.write_all(format!("GET /auth/callback?code=demo&state={state} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes()).await.unwrap();
                let mut reply = String::new();
                stream.read_to_string(&mut reply).await.unwrap();
                assert!(reply.starts_with(&format!("HTTP/1.1 {status}")));
                assert!(!reply.contains("demo"));
            }
        };
        let (_, code) = timeout(Duration::from_secs(5), async {
            tokio::join!(send, receive(listener, &host, "valid"))
        })
        .await
        .unwrap();
        assert_eq!(code.unwrap().as_str(), "demo");
    }
    // These tests both request the preferred callback port. Keep it free
    // between cancellation and the assertion that the listener was dropped.
    static CALLBACK_PORT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn fixed_browser_failure_never_exposes_an_unrouted_fallback_link() {
        let _port = CALLBACK_PORT.lock().await;
        let proxy = ProxyPlan::for_account(
            crate::codex_proxy::Mode::Off,
            Some(&crate::codex_proxy::AccountEgress {
                url: "http://route.test:8080".into(),
                ..Default::default()
            }),
        )
        .unwrap();
        let limits = crate::upstream::Limits::default();
        let net = limits.account(uuid::Uuid::new_v4(), &proxy);
        for automatic in [false, true] {
            let attempt = login::Attempt::new();
            let fill = |_: Zeroizing<String>| async {
                assert!(attempt.url().is_none());
                Err(crate::browser::FIXED_OPEN_FAILED.to_owned())
            };
            let result = timeout(
                Duration::from_secs(3),
                stage_desktop(net, &attempt, None, |_| false, automatic.then_some(fill)),
            )
            .await
            .unwrap();
            assert!(
                matches!(result, Err(login::Error::Failed(msg)) if msg == crate::browser::FIXED_OPEN_FAILED)
            );
            assert!(attempt.url().is_none());
        }
    }

    #[tokio::test]
    async fn cancelling_a_browser_attempt_drops_the_callback_listener() {
        let _port = CALLBACK_PORT.lock().await;
        let attempt = login::Attempt::new();
        let cancel = async {
            loop {
                if let Some(url) = attempt.url() {
                    let uri = url::Url::parse(&url).unwrap();
                    let redirect = uri
                        .query_pairs()
                        .find(|(k, _)| k == "redirect_uri")
                        .unwrap()
                        .1
                        .into_owned();
                    assert!(attempt.cancel());
                    return url::Url::parse(&redirect).unwrap().port().unwrap();
                }
                tokio::task::yield_now().await;
            }
        };
        let proxy = ProxyPlan::from_mode(crate::codex_proxy::Mode::Off).unwrap();
        let limits = crate::upstream::Limits::default();
        let login = stage_desktop(
            limits.account(uuid::Uuid::new_v4(), &proxy),
            &attempt,
            None,
            |_| false,
            None::<fn(Zeroizing<String>) -> std::future::Ready<Result<(), String>>>,
        );
        let (result, port) = timeout(Duration::from_secs(4), async {
            tokio::join!(login, cancel)
        })
        .await
        .unwrap();
        assert!(matches!(result, Err(login::Error::Cancelled)));
        assert!(attempt.url().is_none());
        assert!(TcpListener::bind(("127.0.0.1", port)).await.is_ok());
    }
    #[test]
    fn pkce_is_bound_to_the_loopback_attempt() {
        let verifier = secret();
        let url = authorize_url("http://127.0.0.1:1455/auth/callback", "good", &verifier).unwrap();
        assert!(!url.as_str().contains(verifier.as_str()));
        assert!(url.as_str().contains("code_challenge_method=S256"));
        let request =
            "GET /auth/callback?state=good&code=c%2B1 HTTP/1.1\r\nHost: 127.0.0.1:1455\r\n\r\n";
        let parse = |s: &str| callback(s, "127.0.0.1:1455", "good");
        assert_eq!(parse(request).unwrap().unwrap().as_str(), "c+1");
        for bad in ["other", "good&state=bad", "good&code=x"] {
            assert!(parse(&request.replace("good", bad)).is_none());
        }
        assert!(parse(&request.replace("1455", "1456")).is_none());
        assert!(parse(&request.replace("callback", "other")).is_none());
    }
}
