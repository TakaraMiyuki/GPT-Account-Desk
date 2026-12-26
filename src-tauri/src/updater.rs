use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Cursor, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tauri::State;

const RELEASES: &str = "https://github.com/TakaraMiyuki/GPT-Account-Desk/releases";
const ATOM: &str = "https://github.com/TakaraMiyuki/GPT-Account-Desk/releases.atom";
const API: &str = "repos/TakaraMiyuki/GPT-Account-Desk/releases";
const MISSING_CLI: &str =
    "未找到 GitHub CLI。请安装 gh 并运行 gh auth login --hostname github.com，然后重新检查更新。";
const LOGIN_REQUIRED: &str =
    "请运行 gh auth login --hostname github.com 登录有仓库访问权限的 GitHub 账号。";
const ACCESS_ERROR: &str =
    "无法访问 GitHub 发布。请确认仓库为公开，或运行 gh auth login --hostname github.com 登录有权限的账号。";
const NETWORK_ERROR: &str = "连接 GitHub 超时或中断，请检查网络和系统代理后重试。";
const RATE_LIMIT: &str = "GitHub 请求次数已达上限，请稍后重试。";
const CLI_ERROR: &str = "GitHub CLI 请求失败。请运行 gh auth status 检查登录状态，或稍后重试。";
const TOO_LARGE: &str = "下载内容超过预期大小。";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const EXE: &str = "Account Desk.exe";
const DLL: &str = "WebView2Loader.dll";
const MAX_ZIP: usize = 96 * 1024 * 1024;
const MAX_BINARY: u64 = 160 * 1024 * 1024;
const INVALID_PACKAGE: &str = "发布包内容不符合 Windows x64 更新格式。";

#[derive(Default)]
pub struct Updater(tokio::sync::Mutex<()>);

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    state: String,
    size: usize,
    digest: Option<String>,
    #[serde(default)]
    browser_download_url: Option<String>,
    #[serde(skip)]
    direct: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    current_version: &'static str,
    available: Option<Available>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Available {
    version: String,
    notes: String,
    can_install: bool,
}

fn beta(version: &Version) -> bool {
    version
        .pre
        .as_str()
        .strip_prefix("beta.")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn published_version(release: &Release, current: &Version, include_beta: bool) -> Option<Version> {
    let version = Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
    let eligible = if release.prerelease {
        include_beta && beta(&version)
    } else {
        version.pre.is_empty()
    };
    (!release.draft && eligible && version.cmp_precedence(current).is_gt()).then_some(version)
}

// The first item is not necessarily the highest version (backports, server tags).
fn newest(
    releases: Vec<Release>,
    current: &Version,
    include_beta: bool,
) -> Option<(Version, Release)> {
    releases
        .into_iter()
        .filter_map(|r| published_version(&r, current, include_beta).map(|v| (v, r)))
        .max_by(|a, b| a.0.cmp_precedence(&b.0))
}

fn update_asset(release: &Release) -> Option<(&Asset, &str)> {
    let expected = format!("Account-Desk-{}-windows-x64.zip", release.tag_name);
    let asset = release.assets.iter().find(|asset| {
        asset.name == expected
            && asset.state == "uploaded"
            && asset.id != 0
            && (1..=MAX_ZIP).contains(&asset.size)
    })?;
    let digest = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    (digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some((asset, digest))
}

fn gh_executable() -> Result<PathBuf, String> {
    // Prefer the standard installation. Never search the app's working directory implicitly.
    let standard = ["ProgramFiles", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(|var| {
            let root = PathBuf::from(std::env::var_os(var)?);
            Some(root.join(if var == "ProgramFiles" {
                "GitHub CLI"
            } else {
                "Programs/GitHub CLI"
            }))
        });
    let path = std::env::var_os("PATH").unwrap_or_default();
    standard
        .chain(std::env::split_paths(&path))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("gh.exe"))
        .find(|file| file.is_file())
        .ok_or_else(|| MISSING_CLI.to_owned())
}

fn https_proxy(servers: &str) -> Option<String> {
    let (scheme_hint, address) = if servers.contains('=') {
        let mut https = None;
        let mut socks = None;
        for entry in servers.split(';') {
            let Some((scheme, value)) = entry.split_once('=') else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            if scheme.trim().eq_ignore_ascii_case("https") {
                https = Some(("http", value));
            } else if scheme.trim().eq_ignore_ascii_case("socks") {
                socks = Some(("socks5", value));
            }
        }
        https.or(socks)?
    } else {
        let trimmed = servers.trim();
        if trimmed.is_empty() {
            return None;
        }
        ("http", trimmed)
    };
    let proxy = if address.contains("://") {
        address.to_owned()
    } else {
        format!("{scheme_hint}://{address}")
    };
    let parsed = url::Url::parse(&proxy).ok()?;
    (matches!(parsed.scheme(), "http" | "https" | "socks5")
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.path().trim_matches('/').is_empty()
        && parsed.query().is_none()
        && parsed.fragment().is_none())
    .then_some(proxy)
}

fn system_proxy() -> Option<String> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    if ["HTTPS_PROXY", "https_proxy"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|v| !v.to_string_lossy().trim().is_empty()))
    {
        return None;
    }
    let settings = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
        .ok()?;
    if settings.get_value::<u32, _>("ProxyEnable").ok()? == 0 {
        return None;
    }
    https_proxy(&settings.get_value::<String, _>("ProxyServer").ok()?)
}

// gh may include signed download URLs in errors. Return only fixed, sanitized messages.
fn gh_failure(code: Option<i32>, stderr: &[u8]) -> &'static str {
    let message = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if code == Some(4) || message.contains("gh auth login") || message.contains("http 401") {
        LOGIN_REQUIRED
    } else if message.contains("http 429") || message.contains("rate limit") {
        RATE_LIMIT
    } else if message.contains("http 403") || message.contains("http 404") {
        ACCESS_ERROR
    } else if [
        "timeout",
        "timed out",
        "eof",
        "connection reset",
        "connection refused",
        "proxyconnect",
        "tls:",
        "x509",
        "wsarecv",
        "wsasend",
        "network is unreachable",
        "connectex",
        "http 502",
        "http 503",
        "http 504",
        "no such host",
    ]
    .iter()
    .any(|needle| message.contains(needle))
    {
        NETWORK_ERROR
    } else {
        CLI_ERROR
    }
}

async fn run_gh(
    mut command: tokio::process::Command,
    limit: usize,
) -> Result<Vec<u8>, &'static str> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "无法启动 GitHub CLI，请检查 gh 安装。")?;
    async fn read_pipe(
        pipe: impl tokio::io::AsyncRead + Unpin,
        limit: usize,
        overflow: &'static str,
    ) -> Result<Vec<u8>, &'static str> {
        let mut data = Vec::new();
        pipe.take(limit as u64 + 1)
            .read_to_end(&mut data)
            .await
            .map_err(|_| CLI_ERROR)?;
        if data.len() > limit {
            return Err(overflow);
        }
        Ok(data)
    }
    async fn read_diagnostic(
        mut pipe: impl tokio::io::AsyncRead + Unpin,
        limit: usize,
    ) -> Result<Vec<u8>, &'static str> {
        let mut data = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = pipe.read(&mut buf).await.map_err(|_| CLI_ERROR)?;
            if n == 0 {
                break;
            }
            if data.len() < limit {
                let take = (limit - data.len()).min(n);
                data.extend_from_slice(&buf[..take]);
            }
        }
        Ok(data)
    }
    let (data, diagnostic) = tokio::try_join!(
        read_pipe(child.stdout.take().ok_or(CLI_ERROR)?, limit, TOO_LARGE),
        read_diagnostic(child.stderr.take().ok_or(CLI_ERROR)?, 16 * 1024)
    )?;
    let status = child.wait().await.map_err(|_| CLI_ERROR)?;
    if !status.success() {
        return Err(gh_failure(status.code(), &diagnostic));
    }
    Ok(data)
}

// Only retry the API via gh's native direct route for a local Windows proxy.
// Asset redirects keep using the proxy. Never override an explicit HTTPS_PROXY.
fn retry_no_proxy(proxy: &str, existing: &str) -> Option<String> {
    let parsed = url::Url::parse(proxy).ok()?;
    let local = match parsed.host()? {
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
        url::Host::Domain(name) => name == "localhost",
    };
    local.then(|| {
        if existing.is_empty() {
            "api.github.com".into()
        } else {
            format!("{existing},api.github.com")
        }
    })
}

async fn gh_get(
    endpoint: &str,
    accept: &str,
    limit: usize,
    seconds: u64,
) -> Result<Vec<u8>, String> {
    let gh = gh_executable()?;
    let proxy = system_proxy();
    for attempt in 0..3 {
        let mut command = tokio::process::Command::new(&gh);
        command
            .current_dir(gh.parent().ok_or(MISSING_CLI)?)
            .args([
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                "--header",
                accept,
                endpoint,
            ])
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_PAGER", "cat")
            .env_remove("GH_DEBUG")
            .env_remove("GH_FORCE_TTY")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN");
        if let Some(proxy) = &proxy {
            command.env("HTTPS_PROXY", proxy);
            if attempt == 1 {
                let existing = std::env::var("NO_PROXY").unwrap_or_default();
                if let Some(exclusions) = retry_no_proxy(proxy, &existing) {
                    command.env("NO_PROXY", exclusions);
                }
            }
        }
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let result = tokio::time::timeout(Duration::from_secs(seconds), run_gh(command, limit))
            .await
            .unwrap_or(Err(NETWORK_ERROR));
        match result {
            Err(NETWORK_ERROR) if attempt < 2 => {
                tokio::time::sleep(Duration::from_secs(1 << attempt)).await
            }
            other => return other.map_err(str::to_owned),
        }
    }
    unreachable!()
}

fn web_client(seconds: u64, bypass_proxy: bool) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(10))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(seconds))
        .user_agent(format!("AccountDesk/{}", CURRENT));
    let builder = if bypass_proxy {
        builder.no_proxy()
    } else {
        crate::codex_proxy::Mode::Auto
            .quota_client(builder)
            .map_err(|_| NETWORK_ERROR.to_owned())?
    };
    builder.build().map_err(|_| NETWORK_ERROR.to_owned())
}

async fn read_limited_response(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err(TOO_LARGE.to_owned());
    }
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| NETWORK_ERROR.to_owned())?
    {
        if data.len().saturating_add(chunk.len()) > limit {
            return Err(TOO_LARGE.to_owned());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

async fn web_get(url: &str, accept: &str, limit: usize, seconds: u64) -> Result<Vec<u8>, String> {
    for attempt in 0..2 {
        let direct = attempt == 1
            && std::env::var_os("ALL_PROXY").is_none()
            && std::env::var_os("HTTP_PROXY").is_none()
            && system_proxy().is_some_and(|proxy| retry_no_proxy(&proxy, "").is_some());
        let client = web_client(seconds, direct)?;
        let response = match client
            .get(url)
            .header(reqwest::header::ACCEPT, accept)
            .send()
            .await
        {
            Ok(response) => response,
            Err(_) if attempt == 0 => continue,
            Err(_) => return Err(NETWORK_ERROR.to_owned()),
        };
        let status = response.status();
        if status.is_success() {
            return read_limited_response(response, limit).await;
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(RATE_LIMIT.to_owned());
        }
        if matches!(
            status,
            reqwest::StatusCode::UNAUTHORIZED
                | reqwest::StatusCode::FORBIDDEN
                | reqwest::StatusCode::NOT_FOUND
        ) {
            return Err(ACCESS_ERROR.to_owned());
        }
        if status.is_server_error() && attempt == 0 {
            continue;
        }
        return Err(NETWORK_ERROR.to_owned());
    }
    Err(NETWORK_ERROR.to_owned())
}

fn decode_entities(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

fn html_to_text(html: &str) -> String {
    let block = regex::Regex::new(r"(?i)</(?:p|div|h[1-6]|li|ul|ol|tr|pre|blockquote)>|<br\s*/?>")
        .expect("valid block regex");
    let spaced = block.replace_all(html, "\n");
    let tags = regex::Regex::new(r"(?is)<[^>]*>").expect("valid tag regex");
    let text = tags.replace_all(&spaced, "");
    let text = decode_entities(&text);
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

// The repository is public. If the GitHub CLI is missing, logged out, or
// fails, read the public releases Atom feed and download assets from
// github.com directly so anonymous API rate limits cannot block updates.
async fn web_releases() -> Result<Vec<Release>, String> {
    let body = web_get(
        ATOM,
        "application/atom+xml, application/xml;q=0.9, */*;q=0.8",
        4 * 1024 * 1024,
        20,
    )
    .await?;
    let xml = String::from_utf8(body).map_err(|_| "无法识别 GitHub 发布信息。")?;
    parse_feed(&xml)
}

fn parse_feed(xml: &str) -> Result<Vec<Release>, String> {
    let entry =
        regex::Regex::new(r"(?s)<entry>(.*?)</entry>").map_err(|_| "无法识别 GitHub 发布信息。")?;
    let id = regex::Regex::new(r"<id>tag:github\.com,2008:Repository/\d+/([^<]+)</id>")
        .map_err(|_| "无法识别 GitHub 发布信息。")?;
    let content = regex::Regex::new(r"(?s)<content[^>]*>(.*?)</content>")
        .map_err(|_| "无法识别 GitHub 发布信息。")?;
    let mut releases = Vec::new();
    for item in entry.captures_iter(xml) {
        let block = &item[1];
        let Some(tag) = id
            .captures(block)
            .and_then(|capture| capture.get(1))
            .map(|capture| capture.as_str().trim())
        else {
            continue;
        };
        let Some(version) = tag
            .strip_prefix('v')
            .and_then(|value| Version::parse(value).ok())
        else {
            continue;
        };
        let body = content
            .captures(block)
            .and_then(|capture| capture.get(1))
            .map(|capture| html_to_text(&decode_entities(capture.as_str())))
            .filter(|text| !text.is_empty());
        releases.push(Release {
            tag_name: tag.to_owned(),
            prerelease: !version.pre.is_empty(),
            draft: false,
            body,
            assets: Vec::new(),
        });
    }
    if releases.is_empty() {
        return Err("无法识别 GitHub 发布信息。".into());
    }
    Ok(releases)
}

async fn attach_web_asset(release: &mut Release) -> Result<(), String> {
    let tag = release.tag_name.clone();
    let name = format!("Account-Desk-{tag}-windows-x64.zip");
    let sums = web_get(
        &format!("{RELEASES}/download/{tag}/SHA256SUMS-{tag}.txt"),
        "text/plain, */*",
        64 * 1024,
        15,
    )
    .await?;
    let sums = String::from_utf8(sums).map_err(|_| "无法识别发布校验信息。")?;
    let digest = package_digest(&sums, &name)?;
    release.assets.push(Asset {
        id: 1,
        name: name.clone(),
        state: "uploaded".into(),
        size: MAX_ZIP,
        digest: Some(digest),
        browser_download_url: Some(format!("{RELEASES}/download/{tag}/{name}")),
        direct: true,
    });
    Ok(())
}

fn package_digest(sums: &str, name: &str) -> Result<String, String> {
    let mut digest = None;
    for line in sums.lines() {
        let mut fields = line.split_whitespace();
        let (Some(hash), Some(file)) = (fields.next(), fields.next()) else {
            continue;
        };
        if file.strip_prefix('*').unwrap_or(file) != name {
            continue;
        }
        if fields.next().is_some()
            || hash.len() != 64
            || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            || digest.is_some()
        {
            return Err("发布校验文件中的安装包摘要无效或重复。".into());
        }
        digest = Some(format!("sha256:{hash}"));
    }
    digest.ok_or_else(|| "发布校验文件缺少 Windows 安装包摘要。".to_string())
}

async fn latest() -> Result<Release, String> {
    let body = gh_get(
        &format!("{API}/latest"),
        "Accept: application/vnd.github+json",
        512 * 1024,
        15,
    )
    .await?;
    serde_json::from_slice(&body).map_err(|_| "无法识别 GitHub 发布信息。".into())
}

async fn candidate_gh(
    current: &Version,
    include_beta: bool,
) -> Result<Option<(Version, Release)>, String> {
    let releases = if include_beta {
        let body = gh_get(
            &format!("{API}?per_page=50"),
            "Accept: application/vnd.github+json",
            4 * 1024 * 1024,
            15,
        )
        .await?;
        serde_json::from_slice(&body).map_err(|_| "无法识别 GitHub 发布信息。")?
    } else {
        vec![latest().await?]
    };
    Ok(newest(releases, current, include_beta))
}

async fn candidate(
    current: &Version,
    include_beta: bool,
) -> Result<Option<(Version, Release)>, String> {
    match candidate_gh(current, include_beta).await {
        Ok(found) => Ok(found),
        Err(_) => {
            let releases = web_releases().await?;
            let Some((version, mut release)) = newest(releases, current, include_beta) else {
                return Ok(None);
            };
            let _ = attach_web_asset(&mut release).await;
            Ok(Some((version, release)))
        }
    }
}

async fn download_package(asset: &Asset, digest: &str) -> Result<Vec<u8>, String> {
    let accept = "application/octet-stream, */*";
    let data = if asset.direct {
        let url = asset
            .browser_download_url
            .as_deref()
            .ok_or("发布包缺少下载地址。")?;
        web_get(url, accept, MAX_ZIP, 90).await?
    } else {
        match gh_get(
            &format!("{API}/assets/{}", asset.id),
            "Accept: application/octet-stream",
            asset.size,
            90,
        )
        .await
        {
            Ok(data) => data,
            Err(_) => {
                let url = asset
                    .browser_download_url
                    .as_deref()
                    .ok_or_else(|| NETWORK_ERROR.to_owned())?;
                web_get(url, accept, MAX_ZIP, 90).await?
            }
        }
    };
    if data.len() > MAX_ZIP
        || (!asset.direct && data.len() != asset.size)
        || !format!("{:x}", Sha256::digest(&data)).eq_ignore_ascii_case(digest)
    {
        return Err("更新包 SHA-256 校验失败，现有程序未替换。".into());
    }
    Ok(data)
}

#[tauri::command]
pub async fn check_update(include_beta: bool) -> Result<UpdateInfo, String> {
    let current = Version::parse(CURRENT).expect("Cargo version is valid");
    let available = candidate(&current, include_beta)
        .await?
        .map(|(version, release)| Available {
            version: version.to_string(),
            notes: release
                .body
                .as_deref()
                .unwrap_or_default()
                .chars()
                .take(10_000)
                .collect(),
            can_install: update_asset(&release).is_some(),
        });
    Ok(UpdateInfo {
        current_version: CURRENT,
        available,
    })
}

#[tauri::command]
pub fn open_update_page(version: Option<String>, include_beta: bool) -> Result<(), String> {
    let url = match version.and_then(|v| Version::parse(&v).ok()) {
        Some(v) => format!("{RELEASES}/tag/v{v}"),
        None if include_beta => RELEASES.to_owned(),
        None => format!("{RELEASES}/latest"),
    };
    open::that(url).map_err(|_| "无法打开 GitHub 发布页。".into())
}

#[tauri::command]
pub async fn install_update(
    app: tauri::AppHandle,
    updater: State<'_, Updater>,
    state: State<'_, crate::AppState>,
    version: String,
    include_beta: bool,
) -> Result<(), String> {
    let _installation = updater.0.try_lock().map_err(|_| "更新已经在进行中。")?;
    // Pre-check before downloading up to 96 MB so we do not waste bandwidth during active Codex work.
    {
        let _check = state.codex_jobs.start(crate::CodexJob::Install)?;
    }
    let executable = std::env::current_exe().map_err(|_| "无法定位当前程序。")?;
    let directory = executable.parent().ok_or("无法定位安装目录。")?;
    if !executable.is_file() || !directory.join(DLL).is_file() {
        return Err("当前目录缺少程序文件，请从 GitHub 发布页手动升级。".into());
    }
    let work = tempfile::Builder::new()
        .prefix(".account-desk-update-")
        .tempdir_in(directory)
        .map_err(|_| "安装目录不可写，请从 GitHub 发布页手动升级。")?;

    let current = Version::parse(CURRENT).expect("Cargo version is valid");
    let Some((latest_version, release)) = candidate(&current, include_beta).await? else {
        return Err("版本信息已变化，请重新检查更新。".into());
    };
    if latest_version.to_string() != version {
        return Err("最新版本已变化，请重新检查更新。".into());
    }
    let (asset, digest) =
        update_asset(&release).ok_or("此版本没有可校验的更新包，请从发布页手动升级。")?;
    let data = download_package(asset, digest).await?;
    let path = work.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || stage_package(data, &path))
        .await
        .map_err(|_| "更新包准备被中断。")??;

    let _codex = state.codex_jobs.start(crate::CodexJob::Install)?;
    launch_helper(&executable, work.path())?;
    let _ = work.keep();
    app.exit(0);
    Ok(())
}

fn stage_package(data: Vec<u8>, path: &Path) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| INVALID_PACKAGE)?;
    if archive.len() != 2 {
        return Err(INVALID_PACKAGE.into());
    }
    for name in [EXE, DLL] {
        let entry = archive.by_name(name).map_err(|_| INVALID_PACKAGE)?;
        let size = entry.size();
        if !entry.is_file() || !(1..=MAX_BINARY).contains(&size) {
            return Err(INVALID_PACKAGE.into());
        }
        let target = path.join(name);
        let mut file = File::create_new(&target).map_err(|_| "无法准备更新文件。")?;
        let count = io::copy(&mut entry.take(size + 1), &mut file).map_err(|_| INVALID_PACKAGE)?;
        file.flush().map_err(|_| "无法准备更新文件。")?;
        if count != size || !windows_x64(&target).unwrap_or(false) {
            return Err(INVALID_PACKAGE.into());
        }
    }
    Ok(())
}

fn windows_x64(path: &Path) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    if &dos[..2] != b"MZ" {
        return Ok(false);
    }
    let offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]);
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut pe = [0; 6];
    file.read_exact(&mut pe)?;
    Ok(pe == *b"PE\0\0\x64\x86")
}

#[cfg(windows)]
fn launch_helper(executable: &Path, stage: &Path) -> Result<(), String> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let windows = std::env::var_os("SystemRoot").ok_or("系统缺少 Windows PowerShell。")?;
    let powershell = PathBuf::from(windows).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut args = std::env::args_os().skip(1);
    let data_dir = if args.next().is_some_and(|arg| arg == "--data-dir") {
        let path = args
            .next()
            .and_then(|part| part.into_string().ok())
            .ok_or("无法保留自定义账号库路径，请手动升级。")?;
        Some(path)
    } else {
        None
    };
    let job = serde_json::json!({"executable": executable, "pid": std::process::id(), "dataDir": data_dir});
    fs::write(stage.join("job.json"), job.to_string()).map_err(|_| "无法保存更新计划。")?;
    let script: Vec<_> = include_str!("apply-update.ps1")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    Command::new(powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &data_encoding::BASE64.encode(&script),
        ])
        .env("ACCOUNT_DESK_UPDATE_STAGE", stage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|_| "无法启动 Windows 更新程序，请手动升级。")?;
    Ok(())
}

#[cfg(not(windows))]
fn launch_helper(_: &Path, _: &Path) -> Result<(), String> {
    Err("客户端内更新适用于 Windows x64。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_filters_other_products_and_respects_beta_preference() {
        let xml = r#"<feed>
            <entry><id>tag:github.com,2008:Repository/1/server-v9.0.0</id></entry>
            <entry><id>tag:github.com,2008:Repository/1/v2.3.6-beta.1</id></entry>
            <entry><id>tag:github.com,2008:Repository/1/v2.3.5</id><content type="html">&lt;p&gt;更新说明&lt;/p&gt;</content></entry></feed>"#;
        let current = Version::parse("2.3.4").unwrap();
        let (_, stable) = newest(parse_feed(xml).unwrap(), &current, false).unwrap();
        assert_eq!(stable.tag_name, "v2.3.5");
        assert_eq!(stable.body.as_deref(), Some("更新说明"));
        assert_eq!(
            newest(parse_feed(xml).unwrap(), &current, true)
                .unwrap()
                .1
                .tag_name,
            "v2.3.6-beta.1"
        );
        assert!(parse_feed("<feed/>").is_err());
    }

    #[test]
    fn checksum_requires_the_exact_archive_name() {
        let hash = "a".repeat(64);
        let sums = format!("{hash} *other.zip\n{hash}  app.zip\n");
        assert_eq!(
            package_digest(&sums, "app.zip").unwrap(),
            format!("sha256:{hash}")
        );
        assert!(package_digest(&sums, "missing.zip").is_err());
        assert!(package_digest("bad app.zip", "app.zip").is_err());
        for malformed in [
            format!("{hash} app.zip trailing"),
            format!("{hash} **app.zip"),
            format!("{hash} app.zip\n{} *app.zip", "b".repeat(64)),
        ] {
            assert!(package_digest(&malformed, "app.zip").is_err());
        }
    }

    #[tokio::test]
    #[ignore = "downloads a public release into a temporary directory"]
    async fn verifies_public_package_without_gh() {
        let (_, mut release) =
            newest(web_releases().await.unwrap(), &Version::new(0, 0, 0), false).unwrap();
        attach_web_asset(&mut release).await.unwrap();
        let (asset, digest) = update_asset(&release).unwrap();
        let bytes = download_package(asset, digest).await.unwrap();
        stage_package(bytes, tempfile::tempdir().unwrap().path()).unwrap();
    }

    #[test]
    fn private_release_failures_hide_cli_output() {
        assert_eq!(gh_failure(Some(4), b""), LOGIN_REQUIRED);
        assert_eq!(gh_failure(Some(1), b"HTTP 401"), LOGIN_REQUIRED);
        assert_eq!(gh_failure(Some(1), b"Not Found (HTTP 404)"), ACCESS_ERROR);
        assert_eq!(gh_failure(Some(1), b"HTTP 403"), ACCESS_ERROR);
        assert_eq!(
            gh_failure(Some(1), b"Get signed-url?secret=fixture: EOF"),
            NETWORK_ERROR
        );
        assert_eq!(
            gh_failure(
                Some(1),
                b"proxyconnect tcp: dial tcp 127.0.0.1:7897: connect: connection refused"
            ),
            NETWORK_ERROR
        );
        assert_eq!(
            gh_failure(
                Some(1),
                b"tls: first record does not look like a TLS handshake"
            ),
            NETWORK_ERROR
        );
        assert_eq!(gh_failure(Some(1), b"secret=fixture"), CLI_ERROR);
        assert_ne!(
            gh_failure(Some(1), b"API rate limit exceeded (HTTP 403)"),
            ACCESS_ERROR
        );
    }

    #[test]
    fn proxy_selection_uses_only_the_https_route() {
        assert_eq!(
            https_proxy("127.0.0.1:7897").as_deref(),
            Some("http://127.0.0.1:7897")
        );
        assert_eq!(
            https_proxy("http=localhost:1;https=localhost:2").as_deref(),
            Some("http://localhost:2")
        );
        assert_eq!(
            https_proxy("socks=127.0.0.1:1080").as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
        assert_eq!(https_proxy("http=localhost:1"), None);
        assert_eq!(https_proxy("http://name:pass@localhost:1"), None);
    }

    #[test]
    fn network_retry_only_excludes_the_api_for_loopback_proxies() {
        assert_eq!(
            retry_no_proxy("http://127.0.0.1:7897", "localhost").as_deref(),
            Some("localhost,api.github.com")
        );
        assert_eq!(
            retry_no_proxy("http://[::1]:7897", "").as_deref(),
            Some("api.github.com")
        );
        assert_eq!(retry_no_proxy("http://proxy.example.com:8080", ""), None);
    }

    #[tokio::test]
    async fn gh_pipes_preserve_binary_and_reject_excess_or_failed_responses() {
        let node = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("node.exe"))
            .find(|file| file.is_file())
            .unwrap();
        let command = |script: &str| {
            let mut child = tokio::process::Command::new(&node);
            child.args(["-e", script]);
            #[cfg(windows)]
            child.creation_flags(0x08000000);
            child
        };
        let binary = "process.stdout.write(Buffer.from([0,255,10,13]))";
        assert_eq!(run_gh(command(binary), 4).await.unwrap(), [0, 255, 10, 13]);
        assert_eq!(run_gh(command(binary), 3).await, Err(TOO_LARGE));
        let fail = "process.stdout.write('oops');console.error('HTTP 404');process.exitCode=1";
        assert_eq!(run_gh(command(fail), 10).await, Err(ACCESS_ERROR));
    }

    #[test]
    fn chooses_only_newer_stable_releases_and_verified_portable_assets() {
        let mut release: Release = serde_json::from_value(serde_json::json!({
            "tag_name": "v0.2.10", "prerelease": false, "draft": false,
            "assets": [{
                "id": 123, "name": "Account-Desk-v0.2.10-windows-x64.zip",
                "state": "uploaded", "size": 25, "digest": format!("sha256:{}", "a".repeat(64))
            }]
        }))
        .unwrap();
        let current = Version::parse("0.2.9").unwrap();
        assert_eq!(
            published_version(&release, &current, false)
                .unwrap()
                .to_string(),
            "0.2.10"
        );
        assert!(update_asset(&release).is_some());
        release.assets[0].digest = None;
        assert!(update_asset(&release).is_none());
        release.prerelease = true;
        assert!(published_version(&release, &current, false).is_none());
        release.prerelease = false;
        assert!(published_version(&release, &Version::parse("0.3.0").unwrap(), false).is_none());
    }

    #[test]
    fn beta_updates_follow_semver_and_return_to_stable() {
        let release = |tag: &str, prerelease, draft| Release {
            tag_name: tag.into(),
            prerelease,
            draft,
            body: None,
            assets: vec![],
        };
        let current = Version::parse("2.2.0-beta.2").unwrap();
        let stable = Version::parse("2.1.1").unwrap();
        let list = || {
            vec![
                release("v2.2.0-beta.1", true, false),
                release("v2.2.0-beta.2", true, false),
                release("v2.2.0-beta.3", true, false),
                release("v2.2.0-beta.10", true, false),
                release("v2.2.0-beta.11", true, true),
                release("v2.2.0-beta.12", false, false),
                release("v2.2.0-rc.1", true, false),
                release("server-v3.0.0", false, false),
                release("v3.0.0", true, false),
            ]
        };
        assert!(newest(list(), &stable, false).is_none());
        assert!(newest(list(), &current, false).is_none());
        assert_eq!(
            newest(list(), &stable, true).unwrap().0.to_string(),
            "2.2.0-beta.10"
        );
        assert!(newest(vec![release("v2.1.1", false, false)], &current, false).is_none());
        assert_eq!(
            newest(vec![release("v2.2.0", false, false)], &current, false)
                .unwrap()
                .0
                .to_string(),
            "2.2.0"
        );
        assert!(newest(vec![release("v2.2.0-beta.2", true, false)], &current, true).is_none());
        assert_eq!(
            newest(list(), &current, true).unwrap().0.to_string(),
            "2.2.0-beta.10"
        );
        let mut all = list();
        all.push(release("v2.2.0", false, false));
        assert_eq!(newest(all, &current, true).unwrap().0.to_string(), "2.2.0");
    }

    #[test]
    fn extracts_only_the_expected_x64_program_files() {
        use zip::write::SimpleFileOptions;
        let make_zip = |second, machine: [u8; 2]| {
            let mut binary = [0; 70];
            binary[..2].copy_from_slice(b"MZ");
            binary[60] = 64;
            binary[64..68].copy_from_slice(b"PE\0\0");
            binary[68..].copy_from_slice(&machine);
            let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for name in [EXE, second] {
                output
                    .start_file(name, SimpleFileOptions::default())
                    .unwrap();
                output.write_all(&binary).unwrap();
            }
            output.finish().unwrap().into_inner()
        };
        let good = tempfile::tempdir().unwrap();
        assert!(stage_package(make_zip(DLL, [0x64, 0x86]), good.path()).is_ok());
        let wrong_name = tempfile::tempdir().unwrap();
        assert!(stage_package(
            make_zip("../WebView2Loader.dll", [0x64, 0x86]),
            wrong_name.path()
        )
        .is_err());
        let wrong_machine = tempfile::tempdir().unwrap();
        assert!(stage_package(make_zip(DLL, [0x4c, 0x01]), wrong_machine.path()).is_err());
    }

    #[tokio::test]
    #[ignore = "checks published beta upgrade via GitHub CLI"]
    async fn published_beta_reaches_earlier_beta_and_verifies_package() {
        let earlier = Version::parse("2.2.0-beta.2").unwrap();
        let (v, r) = candidate(&earlier, true)
            .await
            .unwrap()
            .expect("published beta");
        assert_eq!(v.to_string(), CURRENT);
        assert!(r.prerelease);
        let (asset, digest) = update_asset(&r).unwrap();
        let data = download_package(asset, digest).await.unwrap();
        stage_package(data, tempfile::tempdir().unwrap().path()).unwrap();
    }

    #[tokio::test]
    #[ignore = "requires gh access to the private Windows release"]
    async fn resolves_the_private_stable_version() {
        let release = latest().await.unwrap();
        assert!(Version::parse(release.tag_name.strip_prefix('v').unwrap())
            .unwrap()
            .pre
            .is_empty());
        assert!(!release.draft && !release.prerelease);
        println!("Latest private release: {}", release.tag_name);
    }

    #[tokio::test]
    #[ignore = "downloads the current private Windows release from GitHub"]
    async fn downloads_and_verifies_the_private_package() {
        let release = latest().await.unwrap();
        let (asset, digest) = update_asset(&release).unwrap();
        let bytes = download_package(asset, digest).await.unwrap();
        stage_package(bytes, tempfile::tempdir().unwrap().path()).unwrap();
    }
}
