use crate::AppState;
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::Serialize;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::{State, WebviewWindow};
use zeroize::Zeroizing;

const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const GRAPH_BASE: &str = "https://graph.microsoft.com/v1.0";
const GRAPH_SCOPE: &str = "https://graph.microsoft.com/.default";
const ADDRESS_MISMATCH: &str = "邮箱授权与所选地址不匹配，请检查邮箱库。";
const MAIL_DENIED: &str = "没有读取邮件的权限，请检查 Mail.Read 授权或选择手动换绑。";
const AUTH_INVALID: &str = "邮箱授权已失效，请重新获取邮箱库凭证。";
const MAX_BODY_CHARS: usize = 20_000;
const MAX_PREVIEW_CHARS: usize = 300;
pub(crate) const PREFLIGHT_TIMEOUT: &str =
    "暂时无法确认新邮箱能否收件：连接 Microsoft 邮箱服务超时，请稍后重试或更换邮箱。";

#[derive(Debug)]
pub(crate) struct MailError {
    pub(crate) fatal: bool,
    pub(crate) folder_unavailable: bool,
    pub(crate) message: String,
}

impl MailError {
    fn transient(message: &str) -> Self {
        Self {
            fatal: false,
            folder_unavailable: false,
            message: message.to_owned(),
        }
    }

    fn folder_unavailable(message: &str) -> Self {
        Self {
            fatal: false,
            folder_unavailable: true,
            message: message.to_owned(),
        }
    }

    fn fatal(message: &str) -> Self {
        Self {
            fatal: true,
            folder_unavailable: false,
            message: message.to_owned(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMessageView {
    pub id: String,
    pub folder: String,
    pub sender: String,
    pub subject: String,
    pub received_at: Option<String>,
    pub preview: String,
    pub body: String,
    pub verification_code: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxView {
    pub email: String,
    pub messages: Vec<MailMessageView>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxCheck {
    pub status: &'static str,
    pub message: String,
}

pub(crate) fn preflight_error_message(error: &MailError) -> String {
    if error.fatal {
        format!("无法自动收件：{}", error.message)
    } else {
        format!("暂时无法确认新邮箱能否收件：{}请稍后重试。", error.message)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VerificationCode {
    pub(crate) code: String,
    pub(crate) received_at: DateTime<Utc>,
}

struct ParsedMessage {
    view: MailMessageView,
    received_utc: Option<DateTime<Utc>>,
    openai: bool,
}

pub(crate) struct GraphMailbox {
    email: String,
    client_id: String,
    refresh_token: Zeroizing<String>,
    http: reqwest::Client,
    token_url: String,
    graph_base: String,
    token: Option<(Zeroizing<String>, Instant)>,
}

fn mailbox_addresses(value: &serde_json::Value) -> Vec<&str> {
    let primary = value["mail"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let aliases = value["proxyAddresses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|alias| alias.as_str()?.split_once(':'))
        .filter(|(kind, _)| kind.eq_ignore_ascii_case("smtp"))
        .map(|(_, address)| address.trim())
        .filter(|s| !s.is_empty());
    primary.into_iter().chain(aliases).collect()
}

fn mailbox_address_matches(value: &serde_json::Value, email: &str) -> bool {
    mailbox_addresses(value)
        .into_iter()
        .any(|address| address.eq_ignore_ascii_case(email))
}

impl GraphMailbox {
    pub(crate) fn from_line(line: &str) -> Option<Self> {
        let parts: Vec<&str> = line.trim().splitn(4, "----").collect();
        if parts.len() < 4 {
            return None;
        }
        let email = parts[0].trim();
        let client_id = parts[2].trim();
        let refresh_token = parts[3].trim();
        if email.is_empty() || client_id.is_empty() || refresh_token.is_empty() {
            return None;
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .user_agent(format!("AccountDesk/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .ok()?;
        Some(Self {
            email: email.to_owned(),
            client_id: client_id.to_owned(),
            refresh_token: Zeroizing::new(refresh_token.to_owned()),
            http,
            token_url: TOKEN_URL.to_owned(),
            graph_base: GRAPH_BASE.to_owned(),
            token: None,
        })
    }

    async fn ensure_token(&mut self, force: bool) -> Result<String, MailError> {
        if !force {
            if let Some((token, expires)) = &self.token {
                if Instant::now() < *expires {
                    return Ok(token.as_str().to_owned());
                }
            }
        }
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &self.client_id)
            .append_pair("grant_type", "refresh_token")
            .append_pair("refresh_token", self.refresh_token.as_str())
            .append_pair("scope", GRAPH_SCOPE)
            .finish();
        let response = self
            .http
            .post(&self.token_url)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .header(reqwest::header::ACCEPT, "application/json")
            .body(form)
            .send()
            .await
            .map_err(|_| MailError::transient("无法连接 Microsoft 登录服务。"))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|_| MailError::transient("无法读取 Microsoft 登录响应。"))?;
        if status == reqwest::StatusCode::BAD_REQUEST || status == reqwest::StatusCode::UNAUTHORIZED
        {
            return Err(MailError::fatal(AUTH_INVALID));
        }
        if !status.is_success() {
            return Err(MailError::transient("Microsoft 登录服务暂时不可用。"));
        }
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| MailError::transient("Microsoft 登录返回了无法识别的数据。"))?;
        let access = value
            .get("access_token")
            .and_then(|item| item.as_str())
            .filter(|token| !token.is_empty())
            .ok_or_else(|| MailError::transient("Microsoft 登录响应缺少令牌。"))?;
        self.verify_address(access).await?;
        let expires_in = value
            .get("expires_in")
            .and_then(|item| item.as_u64())
            .unwrap_or(3600)
            .max(180);
        self.token = Some((
            Zeroizing::new(access.to_owned()),
            Instant::now() + Duration::from_secs(expires_in.saturating_sub(60)),
        ));
        Ok(access.to_owned())
    }

    async fn verify_address(&self, token: &str) -> Result<(), MailError> {
        let response = self
            .http
            .get(format!(
                "{}/me?$select=mail,proxyAddresses",
                self.graph_base
            ))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| MailError::transient("无法核对 Microsoft 邮箱归属。"))?;
        if matches!(
            response.status(),
            reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
        ) {
            // Mail.Read does not grant access to the user's profile. Require the
            // same inbox for both routes, since a shared folder can also be readable.
            let own = self.inbox_id(token, None).await?;
            let selected = self.inbox_id(token, Some(&self.email)).await?;
            return if own == selected {
                Ok(())
            } else {
                Err(MailError::fatal(ADDRESS_MISMATCH))
            };
        }
        if !response.status().is_success() {
            return Err(MailError::transient(
                "Microsoft Graph 暂时无法核对邮箱归属。",
            ));
        }
        let value: serde_json::Value = serde_json::from_slice(
            &response
                .bytes()
                .await
                .map_err(|_| MailError::transient("无法读取 Microsoft 邮箱资料。"))?,
        )
        .map_err(|_| MailError::transient("Microsoft 邮箱资料格式无效。"))?;
        if !value.is_object()
            || (!value["mail"].is_null() && !value["mail"].is_string())
            || (!value["proxyAddresses"].is_null() && !value["proxyAddresses"].is_array())
        {
            return Err(MailError::transient("Microsoft 邮箱资料格式无效。"));
        }
        if mailbox_addresses(&value).is_empty() {
            // Personal consumer accounts may return HTTP 200 with empty mail/proxyAddresses;
            // fall back to the same two-route inbox ID check used for 401/403.
            let own = self.inbox_id(token, None).await?;
            let selected = self.inbox_id(token, Some(&self.email)).await?;
            return if own == selected {
                Ok(())
            } else {
                Err(MailError::fatal(ADDRESS_MISMATCH))
            };
        }
        if !mailbox_address_matches(&value, &self.email) {
            return Err(MailError::fatal(ADDRESS_MISMATCH));
        }
        Ok(())
    }

    async fn inbox_id(&self, token: &str, address: Option<&str>) -> Result<String, MailError> {
        let mut url = url::Url::parse(&self.graph_base).expect("valid Graph endpoint");
        {
            let mut path = url.path_segments_mut().expect("hierarchical Graph URL");
            if let Some(email) = address {
                path.push("users").push(email);
            } else {
                path.push("me");
            }
            path.extend(["mailFolders", "inbox"]);
        }
        url.set_query(Some("$select=id"));
        let response = self
            .http
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| MailError::transient("无法连接 Microsoft Graph。"))?;
        match response.status() {
            reqwest::StatusCode::UNAUTHORIZED => return Err(MailError::fatal(AUTH_INVALID)),
            reqwest::StatusCode::FORBIDDEN if address.is_none() => {
                return Err(MailError::fatal(MAIL_DENIED))
            }
            reqwest::StatusCode::BAD_REQUEST
            | reqwest::StatusCode::FORBIDDEN
            | reqwest::StatusCode::NOT_FOUND => {
                return Err(MailError::fatal(
                    "无法通过收件箱核对所选地址，请使用邮箱主地址或选择手动换绑。",
                ));
            }
            status if !status.is_success() => {
                return Err(MailError::transient("暂时无法核对收件箱。"))
            }
            _ => {}
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|_| MailError::transient("无法读取收件箱信息。"))?;
        serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|value| {
                value["id"]
                    .as_str()
                    .filter(|id| !id.trim().is_empty())
                    .map(str::to_owned)
            })
            .ok_or_else(|| MailError::transient("未能获取有效的收件箱标识。"))
    }

    async fn folder_messages(
        &mut self,
        folder: &str,
        top: usize,
    ) -> Result<Vec<serde_json::Value>, MailError> {
        let top = top.clamp(1, 50);
        let url = format!(
            "{}/me/mailFolders/{folder}/messages?$top={top}&$orderby=receivedDateTime%20desc&$select=id,subject,from,receivedDateTime,bodyPreview,body", self.graph_base
        );
        for attempt in 0..2 {
            let token = self.ensure_token(attempt > 0).await?;
            let response = self
                .http
                .get(&url)
                .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
                .header(reqwest::header::ACCEPT, "application/json")
                .send()
                .await
                .map_err(|_| MailError::transient("无法连接 Microsoft Graph。"))?;
            let status = response.status();
            match status {
                reqwest::StatusCode::UNAUTHORIZED if attempt == 0 => continue,
                reqwest::StatusCode::UNAUTHORIZED => return Err(MailError::fatal(AUTH_INVALID)),
                reqwest::StatusCode::FORBIDDEN => return Err(MailError::fatal(MAIL_DENIED)),
                _ => {}
            }
            let text = response
                .text()
                .await
                .map_err(|_| MailError::transient("无法读取 Microsoft Graph 响应。"))?;
            if !status.is_success() {
                if status == reqwest::StatusCode::NOT_FOUND || status.is_server_error() {
                    return Err(MailError::folder_unavailable(
                        "Microsoft Graph 暂时无法读取邮箱。",
                    ));
                }
                return Err(MailError::transient("Microsoft Graph 暂时无法读取邮箱。"));
            }
            let value: serde_json::Value = serde_json::from_str(&text)
                .map_err(|_| MailError::transient("Microsoft Graph 返回了无法识别的数据。"))?;
            return value
                .get("value")
                .and_then(|items| items.as_array())
                .cloned()
                .ok_or_else(|| MailError::transient("Microsoft Graph 未返回邮件列表。"));
        }
        Err(MailError::transient("Microsoft Graph 暂时无法读取邮箱。"))
    }

    async fn fetch_recent_parsed(&mut self, top: usize) -> Result<Vec<ParsedMessage>, MailError> {
        self.ensure_token(false).await?;
        let mut messages = Vec::new();
        for item in self.folder_messages("inbox", top).await? {
            if let Some(message) = parse_message(&item, "inbox") {
                messages.push(message);
            }
        }
        match self.folder_messages("junkemail", top).await {
            Ok(items) => {
                for item in items {
                    if let Some(message) = parse_message(&item, "junkemail") {
                        messages.push(message);
                    }
                }
            }
            Err(error) if error.folder_unavailable => {}
            Err(error) => return Err(error),
        }
        messages.sort_by(|left, right| right.received_utc.cmp(&left.received_utc));
        Ok(messages)
    }

    /// Used by the protocol-rebind preflight: inbox and junk must both be
    /// readable and neither may contain recent OpenAI mail.
    pub(crate) async fn is_clean_for_rebind(&mut self, top: usize) -> Result<bool, MailError> {
        let messages = self.fetch_recent_parsed(top).await?;
        Ok(!messages.iter().any(|message| message.openai))
    }

    pub(crate) async fn fetch_messages(
        &mut self,
        top: usize,
    ) -> Result<Vec<MailMessageView>, MailError> {
        Ok(self
            .fetch_recent_parsed(top)
            .await?
            .into_iter()
            .map(|message| message.view)
            .collect())
    }

    pub(crate) async fn verify_receivable(&mut self) -> Result<(), MailError> {
        self.ensure_token(false).await?;
        self.folder_messages("inbox", 1).await?;
        match self.folder_messages("junkemail", 1).await {
            Ok(_) => Ok(()),
            Err(error) if error.folder_unavailable => Ok(()),
            Err(error) => Err(error),
        }
    }

    // Login cannot rely on the inbox preview's loose subject/sender heuristic.
    pub(crate) async fn login_code_since(
        &mut self,
        since: DateTime<Utc>,
    ) -> Result<Option<Zeroizing<String>>, MailError> {
        let messages = self.fetch_recent_parsed(8).await?;
        Ok(messages
            .into_iter()
            .find_map(|message| login_code(message, since)))
    }

    pub(crate) async fn latest_verification_code(
        &mut self,
        top: usize,
    ) -> Result<Option<VerificationCode>, MailError> {
        let messages = self.fetch_recent_parsed(top).await?;
        for message in messages {
            if !message.openai {
                continue;
            }
            let Some(code) = message.view.verification_code else {
                continue;
            };
            let Some(received_at) = message.received_utc else {
                continue;
            };
            return Ok(Some(VerificationCode { code, received_at }));
        }
        Ok(None)
    }
}

fn login_code(message: ParsedMessage, since: DateTime<Utc>) -> Option<Zeroizing<String>> {
    let received = message.received_utc?;
    if received < since || received > Utc::now() {
        return None;
    }
    let (_, domain) = message.view.sender.split_once('@')?;
    let domain = domain.to_ascii_lowercase();
    if !["openai.com", "chatgpt.com"].iter().any(|base| {
        domain == *base
            || domain
                .strip_suffix(base)
                .is_some_and(|prefix| prefix.ends_with('.'))
    }) {
        return None;
    }
    // Inbox previews can highlight a bare number. Automatic submission requires
    // an explicit label and agreement between the subject and message body.
    let text = otp_text(&message.view.subject, &message.view.body);
    let mut candidate = None;
    for pattern in otp_patterns() {
        for captures in pattern.captures_iter(&text) {
            let code = captures.get(1)?.as_str();
            if candidate.is_some_and(|previous| previous != code) {
                return None;
            }
            candidate = Some(code);
        }
    }
    Some(Zeroizing::new(candidate?.to_owned()))
}

fn normalize_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_owned();
    }
    value.chars().take(limit).collect()
}

fn strip_html(raw: &str) -> String {
    static SCRIPT: OnceLock<Regex> = OnceLock::new();
    static STYLE: OnceLock<Regex> = OnceLock::new();
    static TAGS: OnceLock<Regex> = OnceLock::new();
    let script = SCRIPT
        .get_or_init(|| Regex::new(r"(?is)<script[^>]*>.*?</script>").expect("valid script regex"));
    let style = STYLE
        .get_or_init(|| Regex::new(r"(?is)<style[^>]*>.*?</style>").expect("valid style regex"));
    let tags = TAGS.get_or_init(|| Regex::new(r"(?s)<[^>]+>").expect("valid tag regex"));
    let without_scripts = script.replace_all(raw, " ");
    let without_styles = style.replace_all(&without_scripts, " ");
    let without_tags = tags.replace_all(&without_styles, " ");
    let decoded = without_tags
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    normalize_whitespace(&decoded)
}

fn otp_patterns() -> &'static [Regex; 2] {
    static PATTERNS: OnceLock<[Regex; 2]> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            Regex::new(
                r"(?i)(?:verification\s*code|security\s*code|one[-\s]?time\s*(?:passcode|code|password)|passcode|pin\s*code|otp|confirm(?:ation)?\s*code|login\s*code|auth(?:entication)?\s*code|chatgpt\s+code|验证码|校验码|动态码|安全代码|登录码|确认码)(?:\s*(?:is|for\s+[a-z0-9\s]{1,20}?is|为|是))?[^0-9A-Za-z]{0,24}([0-9]{6})(?:[^0-9]|$)",
            )
            .expect("valid otp regex"),
            Regex::new(
                r"(?i)(?:^|[^0-9])([0-9]{6})\s*(?:is\s+your\s+(?:verification|security|login|confirmation|one[-\s]?time|chatgpt)\s+code|为您的验证码|是您的验证码)",
            )
            .expect("valid otp regex"),
        ]
    })
}

fn otp_text(subject: &str, body: &str) -> String {
    static URLS: OnceLock<Regex> = OnceLock::new();
    let combined = format!("{subject}\n{body}");
    let urls = URLS.get_or_init(|| Regex::new(r"(?i)https?://\S+").expect("valid url regex"));
    match urls.replace_all(&combined, " ") {
        std::borrow::Cow::Borrowed(_) => combined,
        std::borrow::Cow::Owned(clean) => clean,
    }
}

fn extract_otp(subject: &str, body: &str) -> Option<String> {
    static SIX: OnceLock<Regex> = OnceLock::new();
    let without_urls = otp_text(subject, body);
    for pattern in otp_patterns() {
        if let Some(captures) = pattern.captures(&without_urls) {
            if let Some(code) = captures.get(1) {
                return Some(code.as_str().to_owned());
            }
        }
    }
    let six = SIX.get_or_init(|| Regex::new(r"[0-9]{6}").expect("valid digit regex"));
    for matched in six.find_iter(&without_urls) {
        let bytes = without_urls.as_bytes();
        let start = matched.start();
        let end = matched.end();
        if (start > 0 && bytes[start - 1].is_ascii_digit())
            || (end < bytes.len() && bytes[end].is_ascii_digit())
            || (start > 0 && bytes[start - 1] == b'#')
        {
            continue;
        }
        return Some(matched.as_str().to_owned());
    }
    None
}

fn parse_message(item: &serde_json::Value, folder: &str) -> Option<ParsedMessage> {
    let sender = item
        .pointer("/from/emailAddress/address")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    let subject = item
        .get("subject")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    let received_at = item
        .get("receivedDateTime")
        .and_then(|value| value.as_str())
        .map(str::to_owned);
    let received_utc = received_at
        .as_deref()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc));
    let content_type = item
        .pointer("/body/contentType")
        .and_then(|value| value.as_str())
        .unwrap_or("text");
    let raw_body = item
        .pointer("/body/content")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    let body = if content_type.eq_ignore_ascii_case("html") {
        strip_html(raw_body)
    } else {
        normalize_whitespace(raw_body)
    };
    let mut preview = normalize_whitespace(
        item.get("bodyPreview")
            .and_then(|value| value.as_str())
            .unwrap_or_default(),
    );
    if preview.is_empty() {
        preview = truncate_chars(&body, MAX_PREVIEW_CHARS);
    } else {
        preview = truncate_chars(&preview, MAX_PREVIEW_CHARS);
    }
    let sender_lower = sender.to_ascii_lowercase();
    let subject_lower = subject.to_ascii_lowercase();
    let openai = sender_lower.contains("openai")
        || sender_lower.ends_with("@chatgpt.com")
        || sender_lower.ends_with(".chatgpt.com")
        || subject_lower.contains("chatgpt")
        || subject_lower.contains("openai");
    let verification_code = if openai {
        extract_otp(&subject, &body)
    } else {
        None
    };
    let view = MailMessageView {
        id: item
            .get("id")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_owned(),
        folder: folder.to_owned(),
        sender,
        subject,
        received_at,
        preview,
        body: truncate_chars(&body, MAX_BODY_CHARS),
        verification_code,
    };
    Some(ParsedMessage {
        view,
        received_utc,
        openai,
    })
}

#[tauri::command]
pub async fn fetch_mailbox(
    window: WebviewWindow,
    state: State<'_, AppState>,
    email: String,
) -> Result<MailboxView, String> {
    if window.label() != "main" {
        return Err("请从账号簿主窗口读取邮箱。".into());
    }
    let email = email.trim();
    if !crate::rebind::valid_address(email) {
        return Err("请检查邮箱地址。".into());
    }
    let row = {
        crate::rebind::library_line(&state.path, email)
            .ok_or_else(|| "该地址在邮箱库中没有完整整行凭证，无法本地读取邮件。".to_string())?
    };
    let mut mailbox = GraphMailbox::from_line(row.as_str())
        .ok_or_else(|| "邮箱库中的整行凭证格式无效。".to_string())?;
    let messages = mailbox
        .fetch_messages(10)
        .await
        .map_err(|error| error.message)?;
    Ok(MailboxView {
        email: email.to_owned(),
        messages,
    })
}

pub(crate) async fn inspect_mailbox(
    state_path: &std::path::Path,
    email: &str,
) -> Result<MailboxCheck, String> {
    let email = email.trim();
    if !crate::rebind::valid_address(email) {
        return Err("请检查邮箱地址。".into());
    }
    let Some(row) = crate::rebind::library_line(state_path, email) else {
        return Ok(MailboxCheck {
            status: "manual",
            message: "邮箱库中没有该地址的完整凭证，无法自动预检收件；请确保能手动查收验证码。"
                .into(),
        });
    };
    let Some(mut mailbox) = GraphMailbox::from_line(row.as_str()) else {
        return Ok(MailboxCheck {
            status: "invalid",
            message: "邮箱库中的整行凭证格式无效，无法用于收件。".into(),
        });
    };
    match tokio::time::timeout(Duration::from_secs(25), mailbox.verify_receivable()).await {
        Ok(Ok(())) => Ok(MailboxCheck {
            status: "ok",
            message: "邮箱可正常收件（收件箱与垃圾箱均可读取）。".into(),
        }),
        Ok(Err(error)) => Ok(MailboxCheck {
            status: if error.fatal {
                "invalid"
            } else {
                "unavailable"
            },
            message: preflight_error_message(&error),
        }),
        Err(_) => Ok(MailboxCheck {
            status: "unavailable",
            message: PREFLIGHT_TIMEOUT.into(),
        }),
    }
}

#[tauri::command]
pub async fn check_rebind_mailbox(
    window: WebviewWindow,
    state: State<'_, AppState>,
    email: String,
) -> Result<MailboxCheck, String> {
    if window.label() != "main" {
        return Err("请从账号簿主窗口检查邮箱。".into());
    }
    inspect_mailbox(&state.path, &email).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: (&str, u16, &str) = (
        "/token",
        200,
        r#"{"access_token":"mock","scope":"Mail.Read"}"#,
    );
    const PROFILE: &str = "/me?$select=mail,proxyAddresses";
    const OWN: &str = "/me/mailFolders/inbox?$select=id";
    const SELECTED: &str = "/users/user@hotmail.com/mailFolders/inbox?$select=id";
    const INBOX: &str = "/me/mailFolders/inbox/messages?";
    const JUNK: &str = "/me/mailFolders/junkemail/messages?";
    const ID: &str = r#"{"id":"folder-A"}"#;
    const EMPTY: &str = r#"{"value":[]}"#;

    fn mock_mailbox(responses: &[(&'static str, u16, &str)]) -> GraphMailbox {
        let (addr, _) = crate::test_http::mock_server(
            responses
                .iter()
                .map(|&(path, status, body)| (path, status, body.to_owned()))
                .collect(),
        );
        let mut client =
            GraphMailbox::from_line("user@hotmail.com----pw----client-id----mock").unwrap();
        client.http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        client.graph_base = format!("http://{addr}");
        client.token_url = format!("http://{addr}/token");
        client
    }

    #[test]
    fn login_requires_an_unambiguous_labeled_code_even_for_known_senders() {
        let since = "2024-01-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let message = |subject: &str, body: &str| {
            parse_message(
                &serde_json::json!({
                    "from":{"emailAddress":{"address":"test@openai.com"}},
                    "receivedDateTime":"2024-01-01T00:00:01Z",
                    "subject":subject,"body":{"content":body}
                }),
                "inbox",
            )
            .unwrap()
        };
        let invoice = message("Invoice 123456", "Payment received");
        assert_eq!(invoice.view.verification_code.as_deref(), Some("123456"));
        assert!(login_code(invoice, since).is_none());
        let subject = "Your ChatGPT code is 012345";
        assert!(login_code(message(subject, "验证码为 654321"), since).is_none());
        assert!(login_code(message("登录码", "https://example.test/123456"), since).is_none());
        assert_eq!(
            login_code(message(subject, "验证码为 012345"), since)
                .unwrap()
                .as_str(),
            "012345"
        );
    }

    #[tokio::test]
    async fn login_uses_only_fresh_codes_from_the_expected_domain() {
        let mut client = mock_mailbox(&[
            TOKEN,
            (PROFILE, 200, r#"{"mail":"user@hotmail.com"}"#),
            (
                INBOX,
                200,
                r#"{"value":[
                {"from":{"emailAddress":{"address":"x@notopenai.com"}},
                 "subject":"Your ChatGPT code is 999999","receivedDateTime":"2024-01-01T00:00:03Z"},
                {"from":{"emailAddress":{"address":"x@openai.com.example.org"}},
                 "subject":"Your ChatGPT code is 888888","receivedDateTime":"2024-01-01T00:00:02Z"},
                {"from":{"emailAddress":{"address":"x@openai.com"}},
                 "subject":"Your ChatGPT code is 777777","receivedDateTime":"2024-01-01T00:00:00Z"}
            ]}"#,
            ),
            (
                JUNK,
                200,
                r#"{"value":[
                {"from":{"emailAddress":{"address":"noreply@tm.openai.com"}},
                 "subject":"Your ChatGPT code is 012345","receivedDateTime":"2024-01-01T00:00:01Z"}
            ]}"#,
            ),
            (
                INBOX,
                200,
                r#"{"value":[
                {"from":{"emailAddress":{"address":"x@openai.com"}},
                 "subject":"Your ChatGPT code is 777777","receivedDateTime":"2024-01-01T00:00:00Z"}
            ]}"#,
            ),
            (JUNK, 200, EMPTY),
        ]);
        let since = "2024-01-01T00:00:01Z".parse::<DateTime<Utc>>().unwrap();
        let code = client.login_code_since(since).await.unwrap().unwrap();
        assert_eq!(code.as_str(), "012345");
        assert!(client.login_code_since(since).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn mail_only_access_checks_both_folders_and_reads_a_new_code() {
        let mut client = mock_mailbox(&[
            TOKEN,
            (PROFILE, 403, "{}"),
            (OWN, 200, ID),
            (SELECTED, 200, ID),
            (INBOX, 200, EMPTY),
            (JUNK, 200, EMPTY),
            (INBOX, 200, EMPTY),
            (
                JUNK,
                200,
                r#"{"value":[{
                "id":"m1","from":{"emailAddress":{"address":"noreply@tm.openai.com"}},
                "subject":"Your ChatGPT verification code is 123456","receivedDateTime":"2026-12-17T14:46:00Z"
            }]}"#,
            ),
        ]);
        client.verify_receivable().await.unwrap();
        assert_eq!(
            client
                .latest_verification_code(8)
                .await
                .unwrap()
                .unwrap()
                .code,
            "123456"
        );
    }

    #[tokio::test]
    async fn mail_only_access_requires_the_same_nonempty_inbox_id() {
        for (status, body, reason) in [
            (200, r#"{"id":"folder-B"}"#, ADDRESS_MISMATCH),
            (200, r#"{"id":""}"#, "收件箱标识"),
            (404, "{}", "无法通过收件箱核对"),
            (403, "{}", "无法通过收件箱核对"),
        ] {
            let mut client = mock_mailbox(&[
                TOKEN,
                (PROFILE, 403, "{}"),
                (OWN, 200, ID),
                (SELECTED, status, body),
            ]);
            assert!(client
                .fetch_messages(1)
                .await
                .unwrap_err()
                .message
                .contains(reason));
        }
    }

    #[tokio::test]
    async fn explicit_profile_mismatch_and_transient_errors_do_not_fall_back() {
        for (status, reason) in [(200, ADDRESS_MISMATCH), (503, "暂时无法核对邮箱归属")] {
            let mut client =
                mock_mailbox(&[TOKEN, (PROFILE, status, r#"{"mail":"other@hotmail.com"}"#)]);
            assert!(client
                .verify_receivable()
                .await
                .unwrap_err()
                .message
                .contains(reason));
        }
    }

    #[tokio::test]
    async fn mail_authorization_and_message_list_are_still_required() {
        for (status, reason) in [(401, AUTH_INVALID), (403, MAIL_DENIED)] {
            let mut client = mock_mailbox(&[TOKEN, (PROFILE, 401, "{}"), (OWN, status, "{}")]);
            assert_eq!(
                client.verify_receivable().await.unwrap_err().message,
                reason
            );
        }
        for (status, reason) in [(403, MAIL_DENIED), (200, "未返回邮件列表")] {
            let mut client = mock_mailbox(&[
                TOKEN,
                (PROFILE, 200, r#"{"mail":"user@hotmail.com"}"#),
                (INBOX, 200, EMPTY),
                (JUNK, status, "{}"),
            ]);
            assert!(client
                .verify_receivable()
                .await
                .unwrap_err()
                .message
                .contains(reason));
        }
    }

    #[tokio::test]
    async fn refreshed_tokens_must_match_the_address_again() {
        let mut client = mock_mailbox(&[
            TOKEN,
            (PROFILE, 401, "{}"),
            (OWN, 200, ID),
            (SELECTED, 200, ID),
            (INBOX, 401, "{}"),
            TOKEN,
            (PROFILE, 403, "{}"),
            (OWN, 200, ID),
            (SELECTED, 200, r#"{"id":"different"}"#),
        ]);
        assert_eq!(
            client.verify_receivable().await.unwrap_err().message,
            ADDRESS_MISMATCH
        );
    }

    #[test]
    fn mailbox_owner_requires_a_primary_or_smtp_alias_match() {
        let profile = serde_json::json!({
            "mail":"owner@hotmail.com",
            "proxyAddresses":["SMTP:owner@hotmail.com","smtp:alias@outlook.com","SIP:chat@outlook.com"],
            "userPrincipalName":"different@hotmail.com",
            "otherMails":["contact@outlook.com"]
        });
        assert!(mailbox_address_matches(&profile, "OWNER@hotmail.com"));
        assert!(mailbox_address_matches(&profile, "alias@outlook.com"));
        for address in [
            "other@hotmail.com",
            "chat@outlook.com",
            "different@hotmail.com",
            "contact@outlook.com",
        ] {
            assert!(!mailbox_address_matches(&profile, address));
        }
        assert!(!mailbox_address_matches(
            &serde_json::json!({}),
            "owner@hotmail.com"
        ));
    }

    #[test]
    fn parses_account_line_without_exposing_secrets() {
        let mailbox =
            GraphMailbox::from_line("user@hotmail.com----pw----client-id----token----extra")
                .unwrap();
        assert_eq!(mailbox.email, "user@hotmail.com");
        assert_eq!(mailbox.client_id, "client-id");
        assert_eq!(mailbox.refresh_token.as_str(), "token----extra");
        assert!(GraphMailbox::from_line("user@hotmail.com----pw").is_none());
        assert!(GraphMailbox::from_line("user@hotmail.com----pw----cid----").is_none());
    }

    #[test]
    fn describes_preflight_auth_and_transient_errors() {
        let fatal = MailError::fatal(AUTH_INVALID);
        assert!(preflight_error_message(&fatal).contains("无法自动收件"));
        let transient = MailError::transient("无法连接 Microsoft 登录服务。");
        let message = preflight_error_message(&transient);
        assert!(message.contains("暂时无法确认新邮箱能否收件"));
        assert!(message.ends_with("请稍后重试。"));
    }

    #[test]
    fn extracts_otp_from_subject_body_and_ignores_color_values() {
        assert_eq!(
            extract_otp("你的 ChatGPT 验证码为 994325", "").as_deref(),
            Some("994325")
        );
        assert_eq!(
            extract_otp("Your ChatGPT verification code is 123456", "").as_deref(),
            Some("123456")
        );
        assert_eq!(
            extract_otp("", "color #123456 and code: 654321").as_deref(),
            Some("654321")
        );
        assert_eq!(extract_otp("", "date 2026-12-17"), None);
    }

    #[test]
    fn parses_graph_message_and_html_body() {
        let item = serde_json::json!({
            "id": "m-1",
            "subject": "你的 ChatGPT 验证码为 994325",
            "from": { "emailAddress": { "address": "noreply@tm.openai.com" } },
            "receivedDateTime": "2026-12-17T14:46:00Z",
            "bodyPreview": "验证码 994325",
            "body": { "contentType": "html", "content": "<style>.x{color:#123456}</style><p>你的 <b>验证码</b> 为 994325</p>" }
        });
        let parsed = parse_message(&item, "inbox").unwrap();
        assert_eq!(parsed.view.folder, "inbox");
        assert_eq!(parsed.view.sender, "noreply@tm.openai.com");
        assert_eq!(parsed.view.verification_code.as_deref(), Some("994325"));
        assert_eq!(parsed.view.body, "你的 验证码 为 994325");
        assert!(parsed.received_utc.is_some());
        assert!(parsed.openai);

        let other = serde_json::json!({
            "id": "m-2",
            "subject": "Your TikTok analytics",
            "from": { "emailAddress": { "address": "service.tiktok.com" } },
            "receivedDateTime": "2026-12-17T15:00:00Z",
            "body": { "contentType": "text", "content": "code 999999" }
        });
        let parsed = parse_message(&other, "junkemail").unwrap();
        assert_eq!(parsed.view.verification_code, None);
        assert!(!parsed.openai);
    }

    #[tokio::test]
    async fn empty_profile_falls_back_to_inbox_id_and_tolerates_junkemail_503() {
        let mut client = mock_mailbox(&[
            TOKEN,
            (PROFILE, 200, r#"{"mail":null,"proxyAddresses":[]}"#),
            (OWN, 200, ID),
            (SELECTED, 200, ID),
            (
                INBOX,
                200,
                r#"{"value":[{
                    "id":"m-chatgpt",
                    "from":{"emailAddress":{"address":"noreply@chatgpt.com"}},
                    "subject":"Your verification code",
                    "receivedDateTime":"2026-12-17T14:46:00Z",
                    "body":{"contentType":"text","content":"Visit https://cdn.openai.com/999888/logo.png - Your ChatGPT verification code is 654321."}
                }]}"#,
            ),
            (JUNK, 503, "Service Unavailable"),
        ]);
        let found = client.latest_verification_code(8).await.unwrap().unwrap();
        assert_eq!(found.code, "654321");
    }
}
