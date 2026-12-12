use reqwest::{header, redirect, Client};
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

const RELEASES: &str = "https://github.com/TakaraMiyuki/GPT-Account-Desk/releases/latest";
const TAG_PAGE: &str = "https://github.com/TakaraMiyuki/GPT-Account-Desk/releases/tag/";
const API: &str = "https://api.github.com/repos/TakaraMiyuki/GPT-Account-Desk/releases";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const EXE: &str = "Account Desk.exe";
const DLL: &str = "WebView2Loader.dll";
const MAX_ZIP: usize = 96 * 1024 * 1024;
const MAX_BINARY: u64 = 160 * 1024 * 1024;
const NETWORK_ERROR: &str = "无法连接 GitHub 获取更新，请稍后重试。";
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

fn published_version(release: &Release, current: &Version) -> Option<Version> {
    let version = Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
    (!release.draft
        && !release.prerelease
        && version.pre.is_empty()
        && version.cmp_precedence(current).is_gt())
    .then_some(version)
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

fn github_client() -> Result<Client, String> {
    Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(180))
        .user_agent(concat!("AccountDesk/", env!("CARGO_PKG_VERSION")))
        .redirect(redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5
                && attempt.url().scheme() == "https"
                && attempt.url().port_or_known_default() == Some(443)
                && matches!(
                    attempt.url().host_str(),
                    Some(
                        "api.github.com"
                            | "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                            | "github-releases.githubusercontent.com"
                    )
                )
            {
                attempt.follow()
            } else {
                attempt.error("unexpected GitHub asset redirect")
            }
        }))
        .build()
        .map_err(|_| NETWORK_ERROR.into())
}

async fn read_body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    if !response.status().is_success() {
        return Err(format!(
            "GitHub 返回 HTTP {}，请稍后重试。",
            response.status().as_u16()
        ));
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK_ERROR)? {
        if chunk.len() > limit - data.len() {
            return Err("下载内容超过预期大小。".into());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

async fn latest(client: &Client) -> Result<Release, String> {
    let response = client
        .get(format!("{API}/latest"))
        .header(header::ACCEPT, "application/vnd.github+json")
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|_| NETWORK_ERROR)?;
    if matches!(response.status().as_u16(), 403 | 429) {
        // The public latest-release link resolves without using the REST API quota.
        // Only API metadata supplies the asset digest required for in-app installation.
        let limited = format!(
            "GitHub 更新接口返回 HTTP {}，暂时无法确认最新版本。可打开发布页查看。",
            response.status().as_u16()
        );
        let page = client
            .head(RELEASES)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|_| limited.clone())?;
        let tag = page.url().as_str().strip_prefix(TAG_PAGE);
        let tag = tag
            .filter(|tag| page.status().is_success() && stable_tag(tag))
            .ok_or(limited)?;
        return Ok(Release {
            tag_name: tag.to_owned(),
            prerelease: false,
            draft: false,
            body: Some("GitHub 更新接口暂不可用。已通过正式发布页确认版本，可点击「打开 GitHub 发布页」下载 Windows x64 安装包。".into()),
            assets: Vec::new(),
        });
    }
    let body = read_body(response, 512 * 1024).await?;
    serde_json::from_slice(&body).map_err(|_| "无法识别 GitHub 发布信息。".into())
}

fn stable_tag(tag: &str) -> bool {
    tag.strip_prefix('v')
        .and_then(|value| Version::parse(value).ok())
        .is_some_and(|version| version.pre.is_empty())
}

async fn download_package(client: &Client, asset: &Asset, digest: &str) -> Result<Vec<u8>, String> {
    let response = client
        .get(format!("{API}/assets/{}", asset.id))
        .header(header::ACCEPT, "application/octet-stream")
        .send()
        .await
        .map_err(|_| NETWORK_ERROR)?;
    let data = read_body(response, asset.size).await?;
    if data.len() != asset.size
        || !format!("{:x}", Sha256::digest(&data)).eq_ignore_ascii_case(digest)
    {
        return Err("更新包 SHA-256 校验失败，现有程序未替换。".into());
    }
    Ok(data)
}

#[tauri::command]
pub async fn check_update() -> Result<UpdateInfo, String> {
    let release = latest(&github_client()?).await?;
    let current = Version::parse(CURRENT).expect("Cargo version is valid");
    let available = published_version(&release, &current).map(|version| Available {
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
pub fn open_update_page() -> Result<(), String> {
    open::that(RELEASES).map_err(|_| "无法打开 GitHub 发布页。".into())
}

#[tauri::command]
pub async fn install_update(
    app: tauri::AppHandle,
    updater: State<'_, Updater>,
    state: State<'_, crate::AppState>,
    version: String,
) -> Result<(), String> {
    let _installation = updater.0.try_lock().map_err(|_| "更新已经在进行中。")?;
    let executable = std::env::current_exe().map_err(|_| "无法定位当前程序。")?;
    let directory = executable.parent().ok_or("无法定位安装目录。")?;
    if !executable.is_file() || !directory.join(DLL).is_file() {
        return Err("当前目录缺少程序文件，请从 GitHub 发布页手动升级。".into());
    }
    let work = tempfile::Builder::new()
        .prefix(".account-desk-update-")
        .tempdir_in(directory)
        .map_err(|_| "安装目录不可写，请从 GitHub 发布页手动升级。")?;

    let client = github_client()?;
    let release = latest(&client).await?;
    let current = Version::parse(CURRENT).expect("Cargo version is valid");
    if published_version(&release, &current).is_none_or(|latest| latest.to_string() != version) {
        return Err("最新版本已变化，请重新检查更新。".into());
    }
    let (asset, digest) =
        update_asset(&release).ok_or("此版本没有可校验的更新包，请从发布页手动升级。")?;
    let data = download_package(&client, asset, digest).await?;
    let path = work.path().to_owned();
    tauri::async_runtime::spawn_blocking(move || stage_package(data, &path))
        .await
        .map_err(|_| "更新包准备被中断。")??;

    let _codex = state
        .codex_jobs
        .try_lock()
        .map_err(|_| "Codex 操作尚未完成，请稍后更新。")?;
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
            published_version(&release, &current).unwrap().to_string(),
            "0.2.10"
        );
        assert!(update_asset(&release).is_some());
        release.assets[0].digest = None;
        assert!(update_asset(&release).is_none());
        release.prerelease = true;
        assert!(published_version(&release, &current).is_none());
        release.prerelease = false;
        assert!(published_version(&release, &Version::parse("0.3.0").unwrap()).is_none());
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
    #[ignore = "checks the public Windows release, including when the API is rate-limited"]
    async fn resolves_the_public_stable_version() {
        let release = latest(&github_client().unwrap()).await.unwrap();
        assert!(stable_tag(&release.tag_name));
        assert!(!release.draft && !release.prerelease);
        println!("Latest public release: {}", release.tag_name);
    }

    #[tokio::test]
    #[ignore = "downloads the current public Windows release from GitHub"]
    async fn downloads_and_verifies_the_public_package() {
        let client = github_client().unwrap();
        let release = latest(&client).await.unwrap();
        let (asset, digest) = update_asset(&release).unwrap();
        let bytes = download_package(&client, asset, digest).await.unwrap();
        stage_package(bytes, tempfile::tempdir().unwrap().path()).unwrap();
    }
}
