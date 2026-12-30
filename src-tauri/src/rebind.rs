use crate::{
    browser,
    codex_proxy::Mode,
    copy_and_clear, get_account, get_account_mut,
    model::{self, Book, Rebind},
    selected_path, AppState, Vault, LOCKED,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex as StdMutex},
};
use std::{process::Stdio, time::Duration};
use tauri::{Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};
use uuid::Uuid;
use zeroize::Zeroizing;

const SETTINGS: &str = "https://chatgpt.com/settings/account";
const MAX_FILE: u64 = 8 * 1024 * 1024;

pub(crate) fn fingerprint(email: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(email.to_lowercase().as_bytes()))
}

pub(crate) fn valid_address(email: &str) -> bool {
    if !model::validate_email(email) || email.contains("----") {
        return false;
    }
    let Some((name, domain)) = email.split_once('@') else {
        return false;
    };
    name.bytes()
        .all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_{}|~-".contains(&c))
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && domain.contains('.')
        && domain.split('.').all(|part| {
            !part.is_empty()
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

fn occupied(book: &Book) -> HashSet<String> {
    book.accounts
        .iter()
        .flat_map(|a| {
            [
                Some(&a.info.email),
                Some(&a.info.previous_email),
                a.link.as_ref().map(|link| &link.email),
                a.link
                    .as_ref()
                    .and_then(|link| link.observation.email.as_ref()),
                a.desktop.as_ref().and_then(|obs| obs.email.as_ref()),
            ]
        })
        .flatten()
        .map(|s| s.trim().to_lowercase())
        .collect()
}

fn first_column(bytes: &[u8], csv: bool) -> Result<Vec<String>, String> {
    let mut emails = Vec::new();
    // Only the first field leaves the file reader. Other columns may be private.
    let mut records = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .quoting(csv)
        .delimiter(if csv { b',' } else { b'\t' })
        .from_reader(bytes);
    for record in records.byte_records() {
        let record = record.map_err(|_| "未能读取邮箱库，请检查文件格式。")?;
        let Some(first) = record.get(0) else { continue };
        let field = if csv {
            first
        } else {
            let first = first.trim_ascii_start();
            let end = first
                .iter()
                .position(|c| matches!(c, b',' | b';' | b' '))
                .unwrap_or(first.len());
            let end = first[..end]
                .windows(4)
                .position(|w| w == b"----")
                .unwrap_or(end);
            &first[..end]
        };
        if let Ok(address) = std::str::from_utf8(field) {
            let email = address.trim_start_matches('\u{feff}').trim();
            if valid_address(email) {
                emails.push(email.to_owned());
            }
        }
    }
    Ok(emails)
}

fn available(book: &Book, mut emails: Vec<String>) -> Vec<String> {
    let mut seen = occupied(book);
    emails.retain(|s| {
        seen.insert(s.to_lowercase()) && !book.retired_email_hashes.contains(&fingerprint(s))
    });
    emails
}

fn is_local_disk_path(path: &std::path::Path) -> bool {
    path.is_absolute()
        && matches!(
            path.components().next(),
            Some(std::path::Component::Prefix(p))
                if matches!(
                    p.kind(),
                    std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
                )
        )
}

fn read_library(path: &std::path::Path) -> Result<(Zeroizing<Vec<u8>>, bool), String> {
    if !is_local_disk_path(path) {
        return Err("请选择本机磁盘上的邮箱库。".into());
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "txt" | "csv") || !path.is_file() {
        return Err("找不到邮箱库，请重新选择 TXT 或 CSV 文件。".into());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(path)
        .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(|_| "无法读取邮箱库，请检查文件权限。")?;
    if bytes.len() as u64 > MAX_FILE {
        return Err("邮箱库超过 8 MB，请拆分文件。".into());
    }
    Ok((bytes, ext == "csv"))
}

fn first_library_address(line: &str) -> &str {
    let line = line.trim_start();
    let mut end = line.len();
    for (index, ch) in line.char_indices() {
        if matches!(ch, ',' | ';' | ' ' | '\t') {
            end = index;
            break;
        }
    }
    if let Some(index) = line[..end].find("----") {
        end = index;
    }
    line[..end].trim()
}

fn bulk_row(line: &str, email: &str) -> Option<Zeroizing<String>> {
    let parts: Vec<&str> = line.split("----").collect();
    if parts.len() < 4 {
        return None;
    }
    let first = parts[0].trim().trim_matches('"');
    let refresh = parts[3..].join("----");
    let refresh = refresh.trim().trim_matches('"');
    if first.eq_ignore_ascii_case(email) && !refresh.is_empty() {
        Some(Zeroizing::new(line.to_owned()))
    } else {
        None
    }
}

fn mailbox_rows(bytes: &[u8], csv: bool) -> Result<Vec<(String, Zeroizing<String>)>, String> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut rows = Vec::new();
    if csv {
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(bytes);
        for row in reader.records() {
            let row = row.map_err(|_| "无法读取邮箱库，请检查 CSV 格式。")?;
            if row.len() != 4 {
                continue;
            }
            let email = row[0].trim();
            if valid_address(email)
                && row
                    .iter()
                    .skip(1)
                    .all(|value| !value.contains(['\0', '\n', '\r']))
                && row.iter().skip(1).all(|value| !value.trim().is_empty())
            {
                if row[1].contains("----") || row[2].contains("----") {
                    return Err("邮箱库中的密码或 clientId 包含分隔符，无法无损导出为 TXT。".into());
                }
                // Password whitespace is significant. Only the final field can contain delimiters.
                rows.push((
                    email.to_lowercase(),
                    Zeroizing::new([email, &row[1], row[2].trim(), row[3].trim()].join("----")),
                ));
            }
        }
    } else {
        let text = std::str::from_utf8(bytes).map_err(|_| "请使用 UTF-8 邮箱库。")?;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let parts: Vec<&str> = line.trim().splitn(4, "----").collect();
            if parts.len() != 4
                || !valid_address(parts[0].trim())
                || parts[1..]
                    .iter()
                    .any(|value| value.trim().is_empty() || value.contains(['\0', '\n', '\r']))
            {
                continue;
            }
            let email = parts[0].trim().to_lowercase();
            rows.push((email, Zeroizing::new(line.trim().to_owned())));
        }
    }
    let mut seen = HashSet::new();
    rows.retain(|(address, _)| seen.insert(address.clone()));
    Ok(rows)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RebindBatchExport {
    pub count: usize,
    pub old_file: String,
    pub new_file: String,
}

#[tauri::command]
pub async fn export_rebind_batch(
    window: WebviewWindow,
    ids: Vec<Uuid>,
    vault_generation: u64,
) -> Result<Option<RebindBatchExport>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if window.label() != "main" {
            return Err("请在账号簿主窗口操作。".into());
        }
        let app = window.app_handle();
        if ids.is_empty() {
            return Err("请先选择要换绑的账号。".into());
        }
        let wanted: HashSet<Uuid> = ids.iter().copied().collect();
        if wanted.len() != ids.len() {
            return Err("选择列表中有重复账号，请重新选择。".into());
        }
        // Ask before reading credentials. Never hold the vault lock across native dialogs.
        let allowed = app.dialog()
            .message(format!("将为当前列表中选中的 {} 个账号生成两个明文 TXT 文件。\n\n原账号文件包含邮箱、密码和 2FA 原始密钥。\n目标邮箱文件包含邮箱、密码、clientId 和 refreshToken。\n\n仅保存到可信的本机目录。导出不会预留邮箱，重复导出可能使用相同地址。", ids.len()))
            .title("批量换绑导出")
            .parent(&window)
            .kind(tauri_plugin_dialog::MessageDialogKind::Warning)
            .buttons(tauri_plugin_dialog::MessageDialogButtons::OkCancelCustom(
                "选择保存目录".into(), "取消".into(),
            ))
            .blocking_show();
        if !allowed {
            return Ok(None);
        }
        let Some(folder) = app
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("选择批量换绑导出目录")
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        let folder = folder.into_path().map_err(|_| "请选择本机文件夹。")?;
        if !folder.is_dir() || !is_local_disk_path(&folder) {
            return Err("请选择有效的本机文件夹。".into());
        }
        let state = app.state::<AppState>();
        let config = state.path.with_file_name("mail-library-path.txt");
        let library_path = std::fs::read_to_string(&config)
            .map_err(|_| "请先在邮箱换绑界面选择包含四列凭据的邮箱库。")?;
        let library_path = std::path::PathBuf::from(library_path.trim());
        let (bytes, csv) = read_library(&library_path)?;
        let candidates = mailbox_rows(&bytes, csv)?;
        let mut inner = state.guard()?;
        if inner.generation != vault_generation {
            return Err(LOCKED.into());
        }
        let vault = inner.vault()?;
        let accounts = ids
            .into_iter()
            .map(|id| get_account(&vault.book.accounts, id))
            .collect::<Result<Vec<_>, _>>()?;
        let used = occupied(&vault.book);
        let mut pairs = Vec::with_capacity(accounts.len());
        let mut candidate_index = 0;
        for account in accounts {
            account.require_stable_link()?;
            if account.archived_at.is_some() {
                return Err("所选账号已归档，请重新选择。".into());
            }
            crate::device_book::guard_desktop(vault, &state.path, account.info.id)?;
            if account.password.is_empty() || account.totp.is_empty() {
                return Err(format!(
                    "{} 缺少密码或 2FA 密钥，无法导出。",
                    account.info.email
                ));
            }
            if account.password.contains(['\0', '\r', '\n'])
                || account.totp.contains(['\0', '\r', '\n'])
                || account.info.email.contains("----")
            {
                return Err("账号信息含有无法按行导出的字符，请核对后重试。".into());
            }
            let mut selected = None;
            while candidate_index < candidates.len() {
                let (email, row) = &candidates[candidate_index];
                candidate_index += 1;
                if used.contains(email) {
                    continue;
                }
                if validate_change(
                    vault,
                    &state.path,
                    account.info.id,
                    &vault.edit_version(account)?,
                    email,
                )
                .is_ok()
                {
                    selected = Some(row);
                    break;
                }
            }
            let Some(row) = selected else {
                return Err("可用的新邮箱凭据少于所选账号，或其中存在重复/团队权限冲突。".into());
            };
            let old_line = format!(
                "{}----{}----{}",
                account.info.email,
                account.password.as_str(),
                account.totp.as_str()
            );
            pairs.push((Zeroizing::new(old_line), row));
        }
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f");
        let old_path = folder.join(format!("chatgpt-rebind-old-{stamp}.txt"));
        let new_path = folder.join(format!("chatgpt-rebind-new-{stamp}.txt"));
        let old_text = Zeroizing::new(pairs
            .iter()
            .map(|(old_line, _)| old_line.as_str())
            .collect::<Vec<_>>()
            .join("\r\n")
            + "\r\n");
        let new_text = Zeroizing::new(pairs
            .iter()
            .map(|(_, row)| row.as_str())
            .collect::<Vec<_>>()
            .join("\r\n")
            + "\r\n");
        if old_path.exists() || new_path.exists() {
            return Err("同名文件已存在，请重新导出。".into());
        }
        crate::vault::write_atomic(&old_path, old_text.as_bytes())?;
        if let Err(error) = crate::vault::write_atomic(&new_path, new_text.as_bytes()) {
            std::fs::remove_file(&old_path).map_err(|_| format!("导出未完成，请手动删除残留的明文文件 {}",old_path.display()))?;
            return Err(error);
        }
        vault.activity();
        Ok(Some(RebindBatchExport {
            count: pairs.len(),
            old_file: old_path.to_string_lossy().into_owned(),
            new_file: new_path.to_string_lossy().into_owned(),
        }))
    })
    .await
    .map_err(|_| "批量导出任务失败。")?
}

// Return the selected address's full bulk-import line for the inbox helper.
// It stays in memory and is injected only into the matching inbox window.
pub(crate) fn library_line(state_path: &std::path::Path, email: &str) -> Option<Zeroizing<String>> {
    let email = email.trim();
    if !valid_address(email) {
        return None;
    }
    let config = state_path.with_file_name("mail-library-path.txt");
    let recorded = std::fs::read_to_string(config).ok()?;
    let path = std::path::PathBuf::from(recorded.trim());
    let (bytes, csv) = read_library(&path).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if csv {
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .quoting(true)
            .delimiter(b',')
            .from_reader(text.as_bytes());
        for record in reader.records() {
            let record = record.ok()?;
            if record.len() != 4
                || !record
                    .get(0)
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case(email))
            {
                continue;
            }
            let fields: Vec<&str> = record.iter().collect();
            let line = fields.join("----");
            if let Some(row) = bulk_row(&line, email) {
                return Some(row);
            }
        }
        return None;
    }
    for line in text.lines() {
        let raw = line.trim();
        if raw.is_empty() || !first_library_address(raw).eq_ignore_ascii_case(email) {
            continue;
        }
        if let Some(row) = bulk_row(raw, email) {
            return Some(row);
        }
    }
    None
}

#[tauri::command]
pub async fn choose_rebind_file(
    window: WebviewWindow,
    remembered: bool,
    all: bool,
) -> Result<Option<Vec<String>>, String> {
    if window.label() != "main" {
        return Err("请在主窗口选择邮箱库。".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let app = window.app_handle();
        let state = app.state::<AppState>();
        let generation = {
            let mut inner = state.guard()?;
            inner.vault()?.activity();
            inner.generation
        };
        let config = state.path.with_file_name("mail-library-path.txt");
        let path = if remembered {
            match std::fs::read_to_string(&config) {
                Ok(text) => std::path::PathBuf::from(text.trim()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(_) => return Err("无法读取邮箱库路径，请重新选择。".into()),
            }
        } else {
            let Some(path) = selected_path(
                app.dialog()
                    .file()
                    .set_parent(&window)
                    .add_filter("邮箱库", &["txt", "csv"])
                    .set_title("选择邮箱库")
                    .blocking_pick_file(),
            )?
            else {
                return Ok(None);
            };
            path
        };
        let (bytes, csv) = read_library(&path)?;
        let emails = first_column(&bytes, csv)?;
        if emails.is_empty() {
            return Err("第一列未找到有效邮箱，请检查文件格式并使用 UTF-8 编码。".into());
        }
        let mut inner = state.guard()?;
        if inner.generation != generation {
            return Err(LOCKED.into());
        }
        let vault = inner.vault()?;
        vault.activity();
        let choices = if all {
            available(&Book::default(), emails)
        } else {
            available(&vault.book, emails)
        };
        if !remembered {
            crate::vault::write_atomic(&config, path.to_str().ok_or("路径编码无效。")?.as_bytes())?;
        }
        if choices.is_empty() {
            return Err("这份邮箱库的地址都已使用，请换一份文件。".into());
        }
        Ok(Some(choices))
    })
    .await
    .map_err(|_| "读取邮箱库失败。")?
}

fn validate(vault: &Vault, id: Uuid, edit_version: &str, email: &str) -> Result<(), String> {
    let current = get_account(&vault.book.accounts, id)?;
    current.require_stable_link()?;
    vault.check_edit_version(current, Some(edit_version))?;
    if !valid_address(email) {
        return Err("请检查新邮箱的格式。".into());
    }
    if occupied(&vault.book).contains(&email.to_lowercase())
        || vault
            .book
            .retired_email_hashes
            .contains(&fingerprint(email))
    {
        return Err("该地址已用于当前或历史登录邮箱，请重新选择。".into());
    }
    Ok(())
}

fn validate_change(
    vault: &Vault,
    path: &std::path::Path,
    id: Uuid,
    version: &str,
    email: &str,
) -> Result<(), String> {
    let email = email.trim();
    validate(vault, id, version, email)?;
    let mut proposed = get_account(&vault.book.accounts, id)?.clone();
    proposed.info.email = email.to_owned();
    crate::device_book::guard_email(vault, path, &proposed)
}

#[derive(Default)]
pub struct PageJob(std::sync::Mutex<Option<(Uuid, tokio::sync::oneshot::Sender<()>)>>);

struct TempScript(std::path::PathBuf);

impl Drop for TempScript {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[tauri::command]
pub fn cancel_chatgpt_page(
    window: WebviewWindow,
    job: State<'_, PageJob>,
    request_id: Uuid,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请从账号详情取消。".into());
    }
    let mut current = job.0.lock().map_err(|_| "无法取消自动操作。")?;
    if current.as_ref().is_some_and(|(id, _)| *id == request_id) {
        if let Some((_, stop)) = current.take() {
            let _ = stop.send(());
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn open_chatgpt_page(
    job: State<'_, PageJob>,
    request_id: Uuid,
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
    edit_version: String,
    private_window: bool,
    target_email: Option<String>,
    manual: bool,
) -> Result<&'static str, String> {
    if window.label() != "main" {
        return Err("请从账号详情打开。".into());
    }
    let (stop, cancelled) = tokio::sync::oneshot::channel();
    {
        let mut current = job.0.lock().map_err(|_| "无法启动自动操作。")?;
        if current.is_some() {
            return Err("已有邮箱设置任务正在进行。".into());
        }
        *current = Some((request_id, stop));
    }
    // Dropping the worker also terminates its kill_on_drop helper, never the browser.
    let result = tokio::select! {
        biased;
        _ = cancelled => Ok("cancelled"),
        result = run_settings_page(&window, state, id, edit_version, private_window, target_email, manual) => result,
    };
    let mut current = job.0.lock().map_err(|_| "无法清理自动操作。")?;
    if current.as_ref().is_some_and(|(id, _)| *id == request_id) {
        *current = None;
    }
    result
}

async fn run_settings_page(
    _window: &WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
    edit_version: String,
    private_window: bool,
    target_email: Option<String>,
    manual: bool,
) -> Result<&'static str, String> {
    let (browser, email, generation) = {
        let mut inner = state.guard()?;
        let vault = inner.vault()?;
        let account = get_account(&vault.book.accounts, id)?;
        vault.check_edit_version(account, Some(&edit_version))?;
        if let Some(target) = &target_email {
            validate_change(vault, &state.path, id, &edit_version, target)?;
        }
        let email = account.info.email.clone();
        vault.activity();
        (vault.book.settings.browser.clone(), email, inner.generation)
    };
    // Validate the selected address in either mode. In manual mode the browser
    // helper only opens the editor and never receives the new address.
    let target_email = target_email.filter(|_| !manual);
    let mut mailbox = match target_email.as_deref() {
        Some(address) => match library_line(&state.path, address) {
            Some(row) => Some(
                crate::mail::GraphMailbox::from_line(row.as_str())
                    .ok_or_else(|| "邮箱库中的整行凭证格式无效，无法用于收件。".to_string())?,
            ),
            None => None,
        },
        None => None,
    };
    if let Some(client) = mailbox.as_mut() {
        match tokio::time::timeout(Duration::from_secs(25), client.verify_receivable()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(crate::mail::preflight_error_message(&error)),
            Err(_) => return Err(crate::mail::PREFLIGHT_TIMEOUT.into()),
        }
    }
    let mut baseline_code = None;
    let mut baseline_checked = false;
    if let Some(client) = mailbox.as_mut() {
        if let Ok(Ok(latest)) =
            tokio::time::timeout(Duration::from_secs(8), client.latest_verification_code(8)).await
        {
            baseline_checked = true;
            baseline_code = latest.map(|item| item.code);
        }
    }
    let auto_code = mailbox.is_some();
    if !browser::open_authorization(&browser, SETTINGS, private_window) {
        return Err("无法打开浏览器，请检查登录浏览器和无痕模式设置。".into());
    }
    let Some(program) = browser::selected_browser(&browser) else {
        return Ok("manual");
    };
    let Some(system) = std::env::var_os("SystemRoot") else {
        return Ok("manual");
    };
    let powershell =
        std::path::PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = concat!(
        include_str!("login_field.ps1"),
        "\n",
        include_str!("open_email_settings.ps1")
    );
    let script_path =
        std::env::temp_dir().join(format!("account-desk-mail-{}.ps1", Uuid::new_v4()));
    let mut script_bytes = Vec::with_capacity(script.len() + 3);
    script_bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    script_bytes.extend_from_slice(script.as_bytes());
    if std::fs::write(&script_path, script_bytes).is_err() {
        return Ok("manual");
    }
    let _temp_script = TempScript(script_path.clone());
    let mut child = match Command::new(powershell)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return Ok("manual"),
    };
    let payload = Zeroizing::new(
        serde_json::json!({
            "browser": program,
            "email": email,
            "targetEmail": target_email,
            "autoCode": auto_code,
        })
        .to_string()
            + "\n",
    );
    let Some(mut input) = child.stdin.take() else {
        return Ok("manual");
    };
    if input.write_all(payload.as_bytes()).await.is_err() {
        return Ok("manual");
    }
    let mut output = BufReader::new(child.stdout.take().ok_or("无法连接登录窗口。")?).lines();
    let mut expected = Some("password");
    // Initial navigation, verification controls, password page and submit, authenticator challenge and startup.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(270);
    loop {
        if let Some(status) = child.try_wait().map_err(|_| "请在账号页手动点邮箱。")? {
            return Ok(match status.code() {
                Some(0) => "clicked",
                Some(3) => "prefilled",
                Some(4) => "continued",
                Some(5) => "password_selected",
                Some(6) => "password_filled",
                Some(7) => "password_submitted",
                Some(8) => "focus_lost",
                Some(9) => "redirect_stopped",
                Some(10) => "option_timeout",
                Some(11) => "option_failed",
                Some(12) => "otp_filled",
                Some(13) => "otp_timeout",
                Some(14) => "otp_field",
                Some(15) => "otp_existing",
                Some(16) => "otp_write",
                Some(17) => "account_timeout",
                Some(18) => "editor_timeout",
                Some(19) => "pencil_stopped",
                Some(20) => "target_filled",
                Some(21) => "target_existing",
                Some(22) => "target_failed",
                Some(23) => "target_sent",
                Some(24) => "target_send_failed",
                Some(25) => "verify_clicked",
                Some(26) => "verify_timeout",
                Some(27) => "verify_failed",
                Some(28) => "inbox_code_timeout",
                Some(29) => "verify_existing",
                _ => "manual",
            });
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok("manual");
        }
        {
            let mut inner = state.guard()?;
            if generation != inner.generation {
                return Err(LOCKED.into());
            }
            let vault = inner.vault()?;
            vault
                .check_edit_version(get_account(&vault.book.accounts, id)?, Some(&edit_version))?;
        }
        tokio::select! {
            line = output.next_line(), if expected.is_some() => {
                if let Ok(Some(step)) = line {
                    if Some(step.as_str()) != expected { return Ok("manual"); }
                    match step.as_str() {
                        "password" => {
                            expected = Some("otp");
                            let mut wire = {
                                let mut inner = state.guard()?;
                                if generation != inner.generation { return Err(LOCKED.into()); }
                                let vault = inner.vault()?;
                                let account = get_account(&vault.book.accounts, id)?;
                                vault.check_edit_version(account, Some(&edit_version))?;
                                Zeroizing::new(serde_json::to_vec(account.password.as_str()).map_err(|_| "无法准备登录信息。")?)
                            };
                            wire.push(b'\n');
                            if input.write_all(&wire).await.is_err() { return Ok("continued"); }
                        }
                        "otp" => {
                            expected = if auto_code { Some("mail_code") } else { None };
                            let remaining = 30 - model::now() % 30;
                            if remaining <= 5 {
                                tokio::time::sleep(Duration::from_secs(remaining)).await;
                            }
                            let mut wire = {
                                let mut inner = state.guard()?;
                                if generation != inner.generation { return Err(LOCKED.into()); }
                                let vault = inner.vault()?;
                                let account = get_account(&vault.book.accounts, id)?;
                                vault.check_edit_version(account, Some(&edit_version))?;
                                if account.totp.is_empty() { return Ok("otp_missing"); }
                                Zeroizing::new(serde_json::to_vec(model::totp_code(&account.totp, model::now())?.as_str()).map_err(|_| "无法准备登录信息。")?)
                            };
                            wire.push(b'\n');
                            if input.write_all(&wire).await.is_err() { return Ok("otp_write"); }
                        }
                        "mail_code" => {
                            expected = None;
                            let Some(client) = mailbox.as_mut() else { return Ok("inbox_code_timeout"); };
                            let started = chrono::Utc::now();
                            let poll_deadline = (tokio::time::Instant::now() + Duration::from_secs(90)).min(deadline);
                            let mut found: Option<String> = None;
                            loop {
                                {
                                    let mut inner = state.guard()?;
                                    if generation != inner.generation { return Err(LOCKED.into()); }
                                    let vault = inner.vault()?;
                                    vault.check_edit_version(get_account(&vault.book.accounts, id)?, Some(&edit_version))?;
                                }
                                match client.latest_verification_code(8).await {
                                    Ok(Some(item)) => {
                                        let same = baseline_code.as_deref() == Some(item.code.as_str());
                                        let too_old = item.received_at < started - chrono::Duration::seconds(if baseline_checked {120} else {15});
                                        if !same && !too_old {
                                            found = Some(item.code);
                                            break;
                                        }
                                    }
                                    Ok(None) => {}
                                    Err(error) => {
                                        if error.fatal { return Ok("inbox_code_timeout"); }
                                    }
                                }
                                if tokio::time::Instant::now() >= poll_deadline { break; }
                                tokio::time::sleep(Duration::from_millis(2200)).await;
                            }
                            let Some(code) = found else { return Ok("inbox_code_timeout"); };
                            let mut wire = Zeroizing::new(serde_json::to_vec(code.as_str()).map_err(|_| "无法准备邮箱验证码。")?);
                            wire.push(b'\n');
                            if input.write_all(&wire).await.is_err() { return Ok("inbox_code_timeout"); }
                        }
                        _ => return Ok("manual"),
                    }
                } else { expected = None; }
            }
            _ = tokio::time::sleep(Duration::from_millis(300)) => {}
        }
    }
}

#[tauri::command]
pub fn prepare_rebind(
    window: WebviewWindow,
    id: Uuid,
    edit_version: String,
    email: String,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在主窗口操作。".into());
    }
    let email = email.trim().to_owned();
    let app = window.app_handle();
    let state = app.state::<AppState>();
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    validate_change(vault, &state.path, id, &edit_version, &email)?;
    vault.activity();
    copy_and_clear(app.clone(), &email)?;
    Ok(())
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CopyField {
    CurrentEmail,
    CurrentPassword,
    TotpKey,
    MailPassword,
    ClientId,
    RefreshToken,
}

// Only accept the selected address and a single unambiguous four-column record.
// Keep CSV quoting intact and allow separators inside the last TXT field.
fn mailbox_field(
    bytes: &[u8],
    csv: bool,
    email: &str,
    field: CopyField,
) -> Result<Zeroizing<String>, String> {
    let column = match field {
        CopyField::MailPassword => 1,
        CopyField::ClientId => 2,
        CopyField::RefreshToken => 3,
        _ => return Err("请选择新邮箱字段。".into()),
    };
    let mut value = None;
    let mut visit = |parts: &[&str]| -> Result<(), String> {
        if parts.len() != 4 || !parts[0].trim().eq_ignore_ascii_case(email) {
            return Ok(());
        }
        if value.is_some() {
            return Err("邮箱库中有多条该邮箱的凭据，请先核对并去重。".into());
        }
        let text = if column == 1 {
            parts[column]
        } else {
            parts[column].trim()
        };
        if text.trim().is_empty() || text.contains(['\0', '\n', '\r']) {
            return Err("该邮箱未保存此字段或内容无效。".into());
        }
        value = Some(Zeroizing::new(text.to_owned()));
        Ok(())
    };
    if csv {
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(bytes);
        for row in reader.records() {
            let row = row.map_err(|_| "无法读取邮箱库，请检查 CSV 格式。")?;
            if row.len() == 4 {
                visit(&[&row[0], &row[1], &row[2], &row[3]])?;
            }
        }
    } else {
        let text = std::str::from_utf8(bytes).map_err(|_| "请使用 UTF-8 邮箱库。")?;
        for line in text.trim_start_matches('\u{feff}').lines() {
            if first_library_address(line).eq_ignore_ascii_case(email) {
                visit(&line.splitn(4, "----").collect::<Vec<_>>())?;
            }
        }
    }
    value.ok_or_else(|| "邮箱库中没有此地址的四列凭据，请核对目标邮箱。".into())
}

#[tauri::command]
pub async fn copy_rebind_field(
    window: WebviewWindow,
    id: Uuid,
    edit_version: String,
    vault_generation: u64,
    email: String,
    field: CopyField,
) -> Result<bool, String> {
    if window.label() != "main" {
        return Err("请在账号簿主窗口操作。".into());
    }
    let app = window.app_handle();
    let state = app.state::<AppState>();
    let target = matches!(
        field,
        CopyField::MailPassword | CopyField::ClientId | CopyField::RefreshToken
    );
    let check = |vault: &Vault| -> Result<(), String> {
        let account = get_account(&vault.book.accounts, id)?;
        vault.check_edit_version(account, Some(&edit_version))?;
        if account.archived_at.is_some() {
            return Err("账号已归档，请重新选择。".into());
        }
        account.require_stable_link()?;
        crate::device_book::guard_desktop(vault, &state.path, id)?;
        if target {
            validate_change(vault, &state.path, id, &edit_version, &email)?;
        }
        if matches!(field, CopyField::TotpKey) {
            crate::device_book::guard_rebind_key(vault, &state.path, id)?;
        }
        Ok(())
    };
    let address = {
        let mut inner = state.guard()?;
        if inner.generation != vault_generation {
            return Err(LOCKED.into());
        }
        let vault = inner.vault()?;
        check(vault)?;
        if target {
            email.clone()
        } else {
            get_account(&vault.book.accounts, id)?.info.email.clone()
        }
    };
    let warning = match field {
        CopyField::TotpKey => Some("2FA 密钥可持续生成验证码。"),
        CopyField::RefreshToken => Some("refreshToken 可用于持续访问已授权的邮箱数据。"),
        _ => None,
    };
    if let Some(warning) = warning {
        let allowed = app
            .dialog()
            .message(format!("{address}\n\n{warning}只粘贴到你信任的位置。"))
            .title("确认复制敏感信息")
            .parent(&window)
            .kind(tauri_plugin_dialog::MessageDialogKind::Warning)
            .buttons(tauri_plugin_dialog::MessageDialogButtons::OkCancelCustom(
                "复制".into(),
                "取消".into(),
            ))
            .blocking_show();
        if !allowed {
            return Ok(false);
        }
    }
    // Don't hold the vault lock during a dialog or an external file read.
    let mail_value = if target {
        let config = state.path.with_file_name("mail-library-path.txt");
        let path = std::fs::read_to_string(config).map_err(|_| "请先选择邮箱库。")?;
        let (bytes, csv) = read_library(std::path::Path::new(path.trim()))?;
        Some(mailbox_field(&bytes, csv, &email, field)?)
    } else {
        None
    };
    let mut inner = state.guard()?;
    if inner.generation != vault_generation {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    check(vault)?;
    let account = get_account(&vault.book.accounts, id)?;
    let value = match field {
        CopyField::CurrentEmail => account.info.email.as_str(),
        CopyField::CurrentPassword => account.password.as_str(),
        CopyField::TotpKey => account.totp.as_str(),
        _ => mail_value.as_deref().ok_or("无法读取邮箱凭据。")?.as_str(),
    };
    if value.is_empty() {
        return Err("当前账号未保存该字段。".into());
    }
    copy_and_clear(app.clone(), value)?;
    vault.activity();
    Ok(true)
}

/// Preflight candidate mailboxes with Account Desk's own Rust Graph reader
/// (same code as the local inbox). The helper then receives an already checked
/// list and does not have to probe the whole library sequentially.
async fn scan_clean_protocol_mailboxes(
    state_path: &std::path::Path,
    used: &HashSet<String>,
    retired: &std::collections::BTreeSet<String>,
    max_try: usize,
) -> Result<Vec<String>, String> {
    let config = state_path.with_file_name("mail-library-path.txt");
    let library_path =
        std::fs::read_to_string(&config).map_err(|_| "请先选择邮箱库。".to_string())?;
    let library_path = std::path::PathBuf::from(library_path.trim());
    let (bytes, csv) = read_library(&library_path)?;
    let rows = mailbox_rows(&bytes, csv)?;
    let mut jobs: Vec<(String, String)> = Vec::new();
    for (email, line) in rows {
        if used.contains(&email.to_lowercase()) || retired.contains(&fingerprint(&email)) {
            continue;
        }
        jobs.push((email, line.to_string()));
        if jobs.len() >= 96 {
            break;
        }
    }
    if jobs.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    let mut cursor = 0;
    while cursor < jobs.len() && found.len() < max_try {
        let end = (cursor + 12).min(jobs.len());
        let semaphore = Arc::new(tokio::sync::Semaphore::new(6));
        let mut set = tokio::task::JoinSet::new();
        for (offset, (email, line)) in jobs[cursor..end].iter().cloned().enumerate() {
            let permit = semaphore
                .clone()
                .acquire_owned()
                .await
                .map_err(|_| "无法创建邮箱预检任务。".to_string())?;
            let index = cursor + offset;
            set.spawn(async move {
                let _permit = permit;
                let Some(mut mailbox) = crate::mail::GraphMailbox::from_line(&line) else {
                    return None;
                };
                match mailbox.is_clean_for_rebind(15).await {
                    Ok(true) => Some((index, email, line)),
                    _ => None,
                }
            });
        }
        while let Some(result) = set.join_next().await {
            if let Ok(Some(item)) = result {
                found.push(item);
            }
        }
        cursor = end;
    }
    found.sort_by_key(|(index, _, _)| *index);
    Ok(found
        .into_iter()
        .take(max_try)
        .map(|(_, _, line)| line)
        .collect())
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RebindReview {
    pub(crate) old_email: String,
    pub(crate) new_email: String,
    pub(crate) reported_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<String>,
}

fn rebind_review_path(state_path: &std::path::Path) -> std::path::PathBuf {
    state_path.with_file_name("rebind-review.json")
}

/// Local-only markers for a reported remote rebind whose account-book save
/// could not be confirmed. They contain email addresses but no credentials
/// and are never synchronized to the team.
pub(crate) fn pending_rebind_reviews(
    state_path: &std::path::Path,
) -> BTreeMap<String, RebindReview> {
    std::fs::read(rebind_review_path(state_path))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_rebind_reviews(
    state_path: &std::path::Path,
    reviews: &BTreeMap<String, RebindReview>,
) -> Result<(), String> {
    let data = serde_json::to_vec(reviews).map_err(|_| "无法序列化换绑核对记录。".to_string())?;
    crate::vault::write_atomic(&rebind_review_path(state_path), &data)
}

fn mark_rebind_review(
    state_path: &std::path::Path,
    id: Uuid,
    old_email: &str,
    new_email: &str,
    reason: &str,
) -> Result<(), String> {
    let mut reviews = pending_rebind_reviews(state_path);
    reviews.insert(
        id.to_string(),
        RebindReview {
            old_email: old_email.to_string(),
            new_email: new_email.to_string(),
            reported_at: model::now(),
            reason: Some(reason.to_string()),
        },
    );
    write_rebind_reviews(state_path, &reviews)
}

fn clear_rebind_review(state_path: &std::path::Path, id: Uuid) -> Result<(), String> {
    let mut reviews = pending_rebind_reviews(state_path);
    if reviews.remove(&id.to_string()).is_some() {
        write_rebind_reviews(state_path, &reviews)?;
    }
    Ok(())
}

// The distributed client embeds a self-contained helper executable. During
// development/test it still prefers the Python checkout unless an explicit
// absolute override is supplied. Never search ancestor directories.
const EMBEDDED_HELPER: &[u8] = include_bytes!("../embedded/account-desk-helper.exe");
static EMBEDDED_HELPER_PATH: LazyLock<Result<PathBuf, String>> = LazyLock::new(|| {
    embedded_helper_cache().and_then(|base| materialize_helper_in(&base, EMBEDDED_HELPER))
});

#[derive(Debug)]
enum HelperLaunch {
    Python { dir: PathBuf, script: PathBuf },
    Bundled { exe: PathBuf },
}

impl HelperLaunch {
    fn commands(&self, mode: &str) -> Vec<Command> {
        match self {
            HelperLaunch::Bundled { exe } => {
                let mut command = Command::new(exe);
                command
                    .arg("--mode")
                    .arg(mode)
                    .arg("--stdin")
                    .current_dir(exe.parent().unwrap_or_else(|| Path::new(".")))
                    .env("PYTHONIOENCODING", "utf-8");
                vec![command]
            }
            HelperLaunch::Python { dir, script } => {
                let mut candidates = Vec::new();
                if let Ok(python) = std::env::var("ACCOUNT_DESK_PYTHON") {
                    if !python.trim().is_empty() {
                        candidates.push(python);
                    }
                }
                candidates.push("python".to_string());
                candidates.push("py".to_string());
                candidates
                    .into_iter()
                    .map(|python| {
                        let mut command = Command::new(python);
                        command
                            .arg(script)
                            .arg("--stdin")
                            .current_dir(dir)
                            .env("PYTHONIOENCODING", "utf-8");
                        command
                    })
                    .collect()
            }
        }
    }
}

fn configured_helper(configured: Option<PathBuf>, key: &str) -> Result<Option<PathBuf>, String> {
    match configured {
        Some(path) if path.is_absolute() && path.is_file() => Ok(Some(path)),
        Some(_) => Err(format!("{key} 必须是存在的助手文件的绝对路径。")),
        None => Ok(None),
    }
}

fn checkout_helper(filename: &str) -> Option<PathBuf> {
    #[cfg(any(test, debug_assertions))]
    {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
        let script = root.join("gpt-rebind-helper").join(filename);
        return script.is_file().then_some(script);
    }
    #[cfg(not(any(test, debug_assertions)))]
    {
        let _ = filename;
        None
    }
}

fn embedded_helper_cache() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("AccountDesk")
        .join("helper");
    std::fs::create_dir_all(&base).map_err(|error| format!("无法创建内置助手目录：{error}"))?;
    Ok(base)
}

fn materialize_helper_in(base: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let hash = data_encoding::HEXLOWER.encode(&Sha256::digest(bytes)[..8]);
    let target = base.join(format!("account-desk-helper-{hash}.exe"));
    if let Ok(existing) = std::fs::read(&target) {
        if existing.as_slice() == bytes {
            return Ok(target);
        }
    }
    let temp = base.join(format!(
        ".account-desk-helper-{}-{}.tmp",
        std::process::id(),
        Uuid::new_v4()
    ));
    std::fs::write(&temp, bytes).map_err(|error| format!("无法写入内置助手：{error}"))?;
    if let Err(error) = std::fs::rename(&temp, &target) {
        let _ = std::fs::remove_file(&temp);
        if let Ok(existing) = std::fs::read(&target) {
            if existing.as_slice() == bytes {
                return Ok(target);
            }
        }
        return Err(format!("无法释放内置助手：{error}"));
    }
    Ok(target)
}

fn resolve_helper(key: &str, filename: &str) -> Result<HelperLaunch, String> {
    if let Some(script) = configured_helper(std::env::var_os(key).map(PathBuf::from), key)? {
        let is_exe = script
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("exe"));
        if is_exe {
            return Ok(HelperLaunch::Bundled { exe: script });
        }
        let dir = script.parent().ok_or("助手路径无效。")?.to_owned();
        return Ok(HelperLaunch::Python { dir, script });
    }
    if let Some(script) = checkout_helper(filename) {
        let dir = script.parent().ok_or("助手路径无效。")?.to_owned();
        return Ok(HelperLaunch::Python { dir, script });
    }
    let exe = EMBEDDED_HELPER_PATH
        .as_ref()
        .map(PathBuf::clone)
        .map_err(Clone::clone)?;
    Ok(HelperLaunch::Bundled { exe })
}

fn resolve_protocol_helper() -> Result<HelperLaunch, String> {
    resolve_helper("ACCOUNT_DESK_REBIND_HELPER", "rebind_helper.py")
}

fn protocol_rebind_error(value: &Value) -> String {
    let code = value.get("code").and_then(Value::as_str).unwrap_or("");
    let message = value.get("message").and_then(Value::as_str).unwrap_or("");
    match code {
        "login_challenge_required" => "该账号登录被邮箱验证码挑战拦住（login_challenge）。换出口节点或频繁重试会提高触发概率，建议固定节点冷却后再试。".into(),
        "login_challenge_timeout" => "该账号登录要求邮箱验证码，但当前登录邮箱没有在时限内收到验证码。".into(),
        "login_challenge_invalid" => "该账号登录要求的邮箱验证码校验未通过。".into(),
        "account_deactivated" => "该账号已被停用或删除（account_deactivated）。".into(),
        "reauth_required" => "登录态不是近期登录（reauth_required），请重试。".into(),
        "not_eligible" => "该账号当前不具备换绑邮箱资格。".into(),
        "challenge_start_failed" => "OpenAI 暂时无法发起登录挑战，请稍后再试。".into(),
        "rate_limited" => "触发频率限制（429），请稍后再试。".into(),
        "cooldown_24h" => format!("本次换绑被暂缓 24 小时（安全冷却）：{message}"),
        "challenge_blocked" => "被 Cloudflare 拦截，请更换网络或代理后重试。".into(),
        "no_candidate_mailbox" | "no_available_mailbox" => "邮箱库里没有可用且未被占用的新邮箱。".into(),
        "email_already_linked" => "该邮箱已绑定其他 OpenAI 账号，已停止换绑。".into(),
        "new_mailbox_unusable" => "指定邮箱不可用：无法通过 Microsoft Graph 读取收件箱，请检查邮箱密码、clientId 和 refreshToken。".into(),
        "mailbox_mismatch" => "凭据对应的邮箱与指定目标地址不一致，已停止换绑。".into(),
        "code_timeout" => "新邮箱在限定时间内没有收到验证码。".into(),
        "invalid_credentials" => "邮箱或密码错误。".into(),
        _ => format!("协议换绑失败（{code}）：{message}"),
    }
}

#[derive(Clone, serde::Serialize)]
struct SpecifiedMailbox {
    email: String,
    password: String,
    client_id: String,
    refresh_token: String,
}

/// Parse exactly one pasted `email----password----clientId----refreshToken`
/// record. Errors never echo any part of the pasted secret.
fn parse_specified_mailbox(text: &str) -> Result<SpecifiedMailbox, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let Some(line) = lines.next() else {
        return Err("请粘贴一条指定邮箱记录。".into());
    };
    if lines.next().is_some() {
        return Err("一次只能指定一条邮箱记录，请只保留一行。".into());
    }
    let mut parts = line.splitn(4, "----");
    let (Some(email), Some(password), Some(client_id), Some(refresh_token)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(
            "记录格式不完整：需要邮箱、邮箱密码、clientId、refreshToken 四段，用四个半角连字符分隔。"
                .into(),
        );
    };
    let mailbox = SpecifiedMailbox {
        email: email.trim().to_owned(),
        password: password.trim().to_owned(),
        client_id: client_id.trim().to_owned(),
        refresh_token: refresh_token.trim().to_owned(),
    };
    if mailbox.email.is_empty()
        || mailbox.password.is_empty()
        || mailbox.client_id.is_empty()
        || mailbox.refresh_token.is_empty()
    {
        return Err(
            "记录中的字段不能为空：邮箱、邮箱密码、clientId 和 refreshToken 都必须填写。".into(),
        );
    }
    if !valid_address(&mailbox.email) {
        return Err("邮箱地址格式不正确。".into());
    }
    if [
        &mailbox.password,
        &mailbox.client_id,
        &mailbox.refresh_token,
    ]
    .iter()
    .any(|value| value.contains(['\0', '\r', '\n']))
    {
        return Err("记录中包含无效字符。".into());
    }
    Ok(mailbox)
}

/// Explicit target addresses may not be the current login, any address already
/// in use by an account record, or a retired historical address.
fn specified_target_conflict(book: &Book, current_email: &str, email: &str) -> Result<(), String> {
    if email.eq_ignore_ascii_case(current_email) {
        return Err("目标邮箱与当前账号的登录邮箱相同，不能换绑。".into());
    }
    if occupied(book).contains(&email.to_lowercase()) {
        return Err("目标邮箱已被账号簿中的账号占用或曾用，已停止换绑。".into());
    }
    if book.retired_email_hashes.contains(&fingerprint(email)) {
        return Err("目标邮箱曾用于历史登录，已停用，不能用于换绑。".into());
    }
    Ok(())
}

static PROTOCOL_CANCELS: LazyLock<StdMutex<HashMap<Uuid, Arc<tokio::sync::Notify>>>> =
    LazyLock::new(|| StdMutex::new(HashMap::new()));

struct ProtocolCancelGuard(Uuid);

impl Drop for ProtocolCancelGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = PROTOCOL_CANCELS.lock() {
            map.remove(&self.0);
        }
    }
}

async fn run_protocol_rebind_helper(
    window: &WebviewWindow,
    id: Uuid,
    proxy_mode: Mode,
    request: &str,
) -> Result<Value, String> {
    let window = window.clone();
    let launch = resolve_protocol_helper()?;
    let mut child = None;
    let mut launch_error = String::new();
    for mut command in launch.commands("rebind") {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .kill_on_drop(true);
        if let Err(error) = proxy_mode.apply_isolated(&mut command) {
            launch_error = format!("无法应用账号簿的代理设置：{error}");
            continue;
        }
        match command.spawn() {
            Ok(process) => {
                child = Some(process);
                break;
            }
            Err(error) => launch_error = error.to_string(),
        }
    }
    let mut child = child.ok_or_else(|| format!("无法启动协议换绑助手：{launch_error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(request.as_bytes())
            .await
            .map_err(|_| "无法把请求写入协议换绑助手。".to_string())?;
    }
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法读取协议换绑助手输出。".to_string())?;
    let cancel = Arc::new(tokio::sync::Notify::new());
    {
        let mut map = PROTOCOL_CANCELS
            .lock()
            .map_err(|_| "无法登记协议换绑任务。".to_string())?;
        map.insert(id, cancel.clone());
    }
    let _cancel_guard = ProtocolCancelGuard(id);
    let mut reader = BufReader::new(stdout).lines();
    let mut result: Option<Value> = None;
    let mut cancelled = false;
    loop {
        tokio::select! {
            _ = cancel.notified() => {
                if result.is_some() {
                    break;
                }
                cancelled = true;
                let _ = child.kill().await;
                break;
            }
            line = reader.next_line() => {
                match line {
                    Ok(Some(line)) => {
                        let line = line.trim();
                        if line.is_empty() {
                            continue;
                        }
                        if let Ok(value) = serde_json::from_str::<Value>(line) {
                            let is_result =
                                value.get("type").and_then(Value::as_str) == Some("result");
                            if is_result {
                                result = Some(value.clone());
                            }
                            let mut payload = value;
                            if let Value::Object(map) = &mut payload {
                                // The UI never needs a rotated mailbox token; keep
                                // it out of WebView progress events.
                                map.remove("mailbox_refresh_token");
                                map.insert(
                                    "id".to_string(),
                                    Value::String(id.to_string()),
                                );
                            }
                            let _ = window.emit("protocol-rebind-progress", payload);
                            if is_result {
                                break;
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }
    if cancelled {
        let _ = child.kill().await;
    }
    let _ = child.wait().await;
    if cancelled {
        return Err("已取消协议换绑".into());
    }
    match result {
        Some(value) if value.get("ok").and_then(Value::as_bool) == Some(true) => Ok(value),
        Some(value) => Err(protocol_rebind_error(&value)),
        None => Err("协议换绑助手没有返回结果。".into()),
    }
}

#[tauri::command]
pub fn cancel_protocol_rebind(window: WebviewWindow, id: Uuid) -> bool {
    if window.label() != "main" {
        return false;
    }
    if let Ok(map) = PROTOCOL_CANCELS.lock() {
        if let Some(cancel) = map.get(&id) {
            cancel.notify_one();
            return true;
        }
    }
    false
}

#[tauri::command]
pub fn check_protocol_target(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
    email: String,
    vault_generation: u64,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在主窗口检查目标邮箱。".into());
    }
    let email = email.trim();
    if !valid_address(email) {
        return Err("邮箱地址格式不正确。".into());
    }
    let mut inner = state.guard()?;
    if inner.generation != vault_generation {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    let account = get_account(&vault.book.accounts, id)?;
    if account.archived_at.is_some() {
        return Err("账号已归档，无法换绑。".into());
    }
    specified_target_conflict(&vault.book, &account.info.email, email)
}

#[tauri::command]
pub async fn protocol_rebind_email(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
    vault_generation: u64,
    specified_mailbox: Option<String>,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err("请在主窗口执行协议换绑。".into());
    }
    let specified = specified_mailbox
        .as_deref()
        .map(parse_specified_mailbox)
        .transpose()?;
    let (old_email, password, totp, proxy_mode, used, retired) = {
        let mut inner = state.guard()?;
        if inner.generation != vault_generation {
            return Err(LOCKED.into());
        }
        let vault = inner.vault()?;
        let account = get_account(&vault.book.accounts, id)?;
        if account.archived_at.is_some() {
            return Err("账号已归档，无法换绑。".into());
        }
        if account.password.is_empty() || account.totp.is_empty() {
            return Err("账号缺少密码或 2FA 密钥，无法协议换绑。".into());
        }
        if let Some(mailbox) = &specified {
            specified_target_conflict(&vault.book, &account.info.email, &mailbox.email)?;
        }
        (
            account.info.email.clone(),
            Zeroizing::new(account.password.to_string()),
            Zeroizing::new(account.totp.to_string()),
            vault.book.settings.codex_proxy,
            occupied(&vault.book),
            vault.book.retired_email_hashes.clone(),
        )
    };
    if let Some(review) = pending_rebind_reviews(&state.path).get(&id.to_string()) {
        if old_email.eq_ignore_ascii_case(&review.new_email) {
            let _ = clear_rebind_review(&state.path, id);
        } else {
            return Err(format!(
                "该账号上次协议换绑待核对（{} → {}），请先在换绑窗口核对网页邮箱和账号簿记录。",
                review.old_email, review.new_email
            ));
        }
    }
    let library = {
        let config = state.path.with_file_name("mail-library-path.txt");
        std::fs::read_to_string(&config)
            .ok()
            .map(|path| path.trim().to_string())
            .filter(|path| !path.is_empty())
    };
    let new_mailboxes = if specified.is_none() {
        let library = library.clone().ok_or_else(|| {
            "请先在换绑界面选择邮箱库（助手要从邮箱库挑新邮箱并收验证码）。".to_string()
        })?;
        if !Path::new(&library).is_file() {
            return Err("找不到邮箱库，请重新选择 TXT 或 CSV 文件。".into());
        }
        let found = scan_clean_protocol_mailboxes(&state.path, &used, &retired, 12).await?;
        if found.is_empty() {
            return Err("邮箱库里没有可用且近期无 OpenAI 记录的新邮箱。".into());
        }
        Some(found)
    } else {
        None
    };
    let mut request = serde_json::json!({
        "email": old_email,
        "password": password.as_str(),
        "totp_secret": totp.as_str(),
        "proxy": proxy_mode.effective_proxy_url().unwrap_or_default(),
        "locale": "en-US",
        "timeout": 40,
        "code_timeout": 120
    });
    if let Some(mailbox) = &specified {
        request["new_mailbox"] =
            serde_json::to_value(mailbox).map_err(|_| "无法构建协议换绑请求。".to_string())?;
        if let Some(library) = &library {
            request["mail_library_path"] = Value::String(library.clone());
        }
        request["mail_library_max_try"] = serde_json::json!(1);
    } else {
        request["mail_library_path"] = Value::String(library.unwrap_or_default());
        request["new_mailboxes"] = serde_json::json!(new_mailboxes.unwrap_or_default());
        request["mail_library_max_try"] = serde_json::json!(12);
    }
    let request_text =
        serde_json::to_string(&request).map_err(|_| "无法构建协议换绑请求。".to_string())?;

    let result =
        run_protocol_rebind_helper(&window, id, proxy_mode, &Zeroizing::new(request_text)).await?;
    if let Some(mailbox) = &specified {
        let reported = result
            .get("new_email")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if !reported.eq_ignore_ascii_case(&mailbox.email) {
            let _ = mark_rebind_review(
                &state.path,
                id,
                &old_email,
                reported,
                "助手返回的新邮箱与指定目标不一致",
            );
            return Err("LOCAL_RECONCILIATION_REQUIRED".to_string());
        }
    }
    // Never present a local failure after reported remote success as safe to retry.
    match save_reported_change(&state, id, vault_generation, &old_email, &result) {
        Ok(view) => {
            let _ = clear_rebind_review(&state.path, id);
            Ok(view)
        }
        Err(reason) => {
            let new_email = result
                .get("new_email")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let _ = mark_rebind_review(&state.path, id, &old_email, &new_email, &reason);
            Err("LOCAL_RECONCILIATION_REQUIRED".to_string())
        }
    }
}

fn save_reported_change(
    state: &AppState,
    id: Uuid,
    vault_generation: u64,
    old_email: &str,
    result: &Value,
) -> Result<Value, String> {
    let new_email = result
        .get("new_email")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if !valid_address(&new_email) {
        return Err("协议换绑助手返回的新邮箱无效。".into());
    }

    let mut inner = state.guard()?;
    if inner.generation != vault_generation {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    let current = get_account(&vault.book.accounts, id)?.info.email.clone();
    if current != old_email {
        return Err("账号邮箱在换绑期间已变化，请刷新后重试。".into());
    }
    let mut book = vault.book.clone();
    update_book(&mut book, id, new_email)?;
    book.log_change(
        vault,
        &state.path,
        id,
        &[crate::account_activity::Kind::Email],
        crate::model::now(),
    );
    vault.commit(&state.path, book)?;
    vault.activity();
    state.cancel_active_login(Some(&[id]));
    Ok(state.view(&inner))
}

/// Clear a persisted reconciliation marker after the user compared the real
/// web login email with the account book.
#[tauri::command]
pub fn confirm_rebind_review(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在主窗口确认换绑核对。".into());
    }
    clear_rebind_review(&state.path, id)
}

fn update_book(book: &mut Book, id: Uuid, email: String) -> Result<(), String> {
    let row = get_account_mut(&mut book.accounts, id)?;
    let old = std::mem::replace(&mut row.info.email, email);
    let retired = if row.info.previous_email.is_empty() {
        row.info.previous_email = old;
        None
    } else {
        Some(fingerprint(&old))
    };
    row.info.rebind = Rebind::Changed;
    row.info.rebind_date = chrono::Local::now().format("%Y-%m-%d").to_string();
    row.info.updated_at = model::now();
    // Preserve the original Codex link identity until the user reconnects.
    row.info.review_confirmed = false;
    row.info.tracked_quota = None;
    row.desktop = None;
    row.desktop_windows.clear();
    if let Some(hash) = retired {
        book.retired_email_hashes.insert(hash);
    }
    Ok(())
}

#[tauri::command]
pub fn record_rebind(
    window: WebviewWindow,
    state: State<AppState>,
    id: Uuid,
    edit_version: String,
    email: String,
    vault_generation: u64,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err("请在主窗口确认换绑。".into());
    }
    let email = email.trim().to_owned();
    let mut inner = state.guard()?;
    if inner.generation != vault_generation {
        return Err(LOCKED.into());
    }
    let vault = inner.vault()?;
    validate_change(vault, &state.path, id, &edit_version, &email)?;
    let mut book = vault.book.clone();
    update_book(&mut book, id, email)?;
    book.log_change(
        vault,
        &state.path,
        id,
        &[crate::account_activity::Kind::Email],
        crate::model::now(),
    );
    vault.commit(&state.path, book)?;
    vault.activity();
    state.cancel_active_login(Some(&[id]));
    let _ = clear_rebind_review(&state.path, id);
    Ok(state.view(&inner))
}

fn resolve_codex_export_helper() -> Result<HelperLaunch, String> {
    resolve_helper("ACCOUNT_DESK_CODEX_EXPORT_HELPER", "codex_export_helper.py")
}

fn codex_export_error(value: &Value) -> String {
    let code = value.get("code").and_then(Value::as_str).unwrap_or("");
    let message = value.get("message").and_then(Value::as_str).unwrap_or("");
    match code {
        "login_challenge_required" => "协议登录被邮箱验证码挑战拦住，无法导出 Codex JSON。".into(),
        "login_challenge_timeout" => {
            "登录要求邮箱验证码，但当前登录邮箱没有在时限内收到验证码。".into()
        }
        "login_challenge_invalid" => "登录要求的邮箱验证码校验未通过。".into(),
        "account_deactivated" => "账号已停用或删除，无法导出 Codex JSON。".into(),
        "rate_limited" => "触发频率限制（429），请稍后再试。".into(),
        "workspace_missing" | "workspace_select_failed" => {
            "账号要求选择工作区，但当前响应没有可用工作区。".into()
        }
        "consent_required" => "Codex OAuth 出现未处理的授权确认页。".into(),
        "token_exchange_failed" => "Codex OAuth 换取 token 失败。".into(),
        _ => format!("导出 Codex JSON 失败（{code}）：{message}"),
    }
}

async fn run_codex_export_helper(
    proxy_mode: Mode,
    request: &str,
    stage: impl Fn(u8),
) -> Result<Value, String> {
    stage(5);
    let launch = resolve_codex_export_helper()?;
    stage(6);
    let mut child = None;
    let mut launch_error = String::new();
    for mut command in launch.commands("codex-export") {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .kill_on_drop(true);
        if let Err(error) = proxy_mode.apply_isolated(&mut command) {
            launch_error = format!("无法应用账号簿的代理设置：{error}");
            continue;
        }
        match command.spawn() {
            Ok(process) => {
                child = Some(process);
                break;
            }
            Err(error) => launch_error = error.to_string(),
        }
    }
    let mut child = child.ok_or_else(|| format!("无法启动 Codex JSON 导出助手：{launch_error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(request.as_bytes())
            .await
            .map_err(|_| "无法把请求写入 Codex JSON 导出助手。".to_string())?;
    }
    stage(7);
    let output = child
        .wait_with_output()
        .await
        .map_err(|_| "等待 Codex JSON 导出助手结束失败。".to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut result: Option<Value> = None;
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            if value.get("type").and_then(Value::as_str) == Some("result") {
                result = Some(value);
            }
        }
    }
    match result {
        Some(value) if value.get("ok").and_then(Value::as_bool) == Some(true) => Ok(value),
        Some(value) => Err(codex_export_error(&value)),
        None => Err("Codex JSON 导出助手没有返回结果。".into()),
    }
}

/// One-click protocol login + Codex OAuth export for an account.
///
/// The exported JSON is saved under `data/codex-auth/<number>_auth.json` and
/// also imported into the encrypted per-account desktop cache so Account
/// Desk's existing “一键切换” can use it immediately.
fn saved_json_dir(vault: &Path) -> Result<Option<PathBuf>, String> {
    match std::fs::read_to_string(vault.with_file_name("codex-json-dir.txt")) {
        Ok(raw) => {
            let path = PathBuf::from(raw);
            Ok((is_local_disk_path(&path) && path.is_dir()).then_some(path))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("无法读取本机 JSON 目录设置。".into()),
    }
}

pub(crate) fn ensure_json_dir(
    window: &WebviewWindow,
    vault: &Path,
    change: bool,
) -> Result<Option<PathBuf>, String> {
    let current = saved_json_dir(vault)?;
    if !change && current.is_some() {
        return Ok(current);
    }
    let initial = current.unwrap_or_else(|| vault.with_file_name("codex-auth"));
    let mut picker = window
        .dialog()
        .file()
        .set_parent(window)
        .set_title("设置 Codex JSON 导入和导出目录（请选择本机私密文件夹）");
    if initial.is_dir() {
        picker = picker.set_directory(initial);
    }
    let Some(dir) = selected_path(picker.blocking_pick_folder())? else {
        return Ok(None);
    };
    if !is_local_disk_path(&dir) || !dir.is_dir() {
        return Err("请选择有效的本机文件夹。".into());
    }
    let path = dir.to_str().ok_or("无法保存该路径，请更换文件夹。")?;
    crate::vault::write_atomic(&vault.with_file_name("codex-json-dir.txt"), path.as_bytes())
        .map_err(|_| "无法保存本机 JSON 目录设置。")?;
    Ok(Some(dir))
}

#[tauri::command]
pub async fn codex_json_dir(
    window: WebviewWindow,
    state: State<'_, AppState>,
    choose: bool,
) -> Result<Option<PathBuf>, String> {
    if window.label() != "main" {
        return Err("请在主窗口设置 JSON 目录。".into());
    }
    if choose {
        ensure_json_dir(&window, &state.path, true)
    } else {
        saved_json_dir(&state.path)
    }
}

#[tauri::command]
pub async fn export_codex_auth(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
    vault_generation: u64,
    progress: tauri::ipc::Channel<u8>,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err("请在主窗口导出 Codex JSON。".into());
    }
    let Some(output_dir) = ensure_json_dir(&window, &state.path, false)? else {
        return Ok(Value::Null);
    };
    // Only stage numbers cross the progress channel, never helper payloads.
    let stage = |step: u8| {
        let _ = progress.send(step);
    };
    let (email, password, totp, number, workspace_kind, owner_workspace, proxy_mode) = {
        let mut inner = state.guard()?;
        if inner.generation != vault_generation {
            return Err(LOCKED.into());
        }
        let vault = inner.vault()?;
        let account = get_account(&vault.book.accounts, id)?;
        if account.archived_at.is_some() {
            return Err("账号已归档，无法导出 Codex JSON。".into());
        }
        (
            account.info.email.clone(),
            Zeroizing::new(account.password.to_string()),
            Zeroizing::new(account.totp.to_string()),
            account.info.number.clone(),
            if matches!(account.info.plan, model::Plan::Team) {
                "organization"
            } else {
                "personal"
            },
            account
                .owner
                .as_ref()
                .and_then(|owner| owner.workspace_id.clone())
                .unwrap_or_default(),
            vault.book.settings.codex_proxy,
        )
    };
    let library = std::fs::read_to_string(state.path.with_file_name("mail-library-path.txt"))
        .map(|value| value.trim().to_string())
        .unwrap_or_default();
    stage(1);

    let stem: String = number
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem = if stem.is_empty() {
        id.to_string()
    } else {
        stem
    };
    let output_path = output_dir.join(format!("{stem}_auth.json"));
    stage(2);
    // Prefer an existing local authorization: exporting should not repeat a
    // protocol login when this account is already authorized on this machine.
    if let Some((bytes, plan)) = crate::quick_switch::read_matching_cached_auth(&state, id, &email)
    {
        stage(9);
        std::fs::write(&output_path, &bytes)
            .map_err(|_| "写入 Codex auth.json 失败。".to_string())?;
        return Ok(serde_json::json!({
            "type": "result",
            "ok": true,
            "code": "codex_auth_exported",
            "message": "已从本机已保存的 Codex 授权直接导出",
            "email": email,
            "plan": plan,
            "output_path": output_path.to_string_lossy(),
            "imported": true,
            "source": "local_cache",
        }));
    }
    stage(3);
    if let Some(home) = crate::codex::local_home() {
        if let Ok(bytes) = std::fs::read(home.join("auth.json")) {
            if let Some(identity) = crate::desktop_monitor::file_identity(&bytes) {
                if identity.email.eq_ignore_ascii_case(&email) {
                    stage(9);
                    std::fs::write(&output_path, &bytes)
                        .map_err(|_| "写入 Codex auth.json 失败。".to_string())?;
                    let _ = crate::quick_switch::import_cached_auth(&state, id, &bytes);
                    return Ok(serde_json::json!({
                        "type": "result",
                        "ok": true,
                        "code": "codex_auth_exported",
                        "message": "已从本机当前 Codex 登录直接导出",
                        "email": email,
                        "plan": identity.plan,
                        "output_path": output_path.to_string_lossy(),
                        "imported": true,
                        "source": "local_current",
                    }));
                }
            }
        }
    }
    stage(4);
    if password.is_empty() || totp.is_empty() {
        return Err("账号没有本机 Codex 授权，且缺少密码或 2FA 密钥，无法协议登录导出。".into());
    }
    let request = serde_json::json!({
        "email": email,
        "password": password.as_str(),
        "totp_secret": totp.as_str(),
        "mail_library_path": library,
        "proxy": proxy_mode.effective_proxy_url().unwrap_or_default(),
        "locale": "en-US",
        "timeout": 40,
        "code_timeout": 120,
        "output_path": output_path.to_string_lossy(),
        "preferred_workspace_kind": workspace_kind,
        "preferred_workspace_id": owner_workspace,
    });
    let request_text = serde_json::to_string(&request)
        .map_err(|_| "无法构建 Codex JSON 导出请求。".to_string())?;
    let result = run_codex_export_helper(proxy_mode, &Zeroizing::new(request_text), &stage).await?;
    stage(8);
    let result_email = result.get("email").and_then(Value::as_str).unwrap_or("");
    if !result_email.eq_ignore_ascii_case(&email) {
        return Err("导出的 Codex 凭证邮箱与账号当前邮箱不一致。".into());
    }
    stage(9);
    let auth_bytes =
        std::fs::read(&output_path).map_err(|_| "导出成功但读取 auth.json 失败。".to_string())?;
    crate::quick_switch::import_cached_auth(&state, id, &auth_bytes)?;
    let mut out = result;
    if let Value::Object(map) = &mut out {
        map.insert("imported".into(), Value::Bool(true));
        map.insert("source".into(), Value::String("protocol".into()));
        map.insert(
            "output_path".into(),
            Value::String(output_path.to_string_lossy().into_owned()),
        );
    }
    Ok(out)
}

/// Export a portable Codex `auth.json` from the account's already-saved
/// per-account desktop authorization. Other Codex clients can use the file
/// directly by placing it in their own `CODEX_HOME`.
#[tauri::command]
pub async fn export_codex_auth_file(
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: Uuid,
) -> Result<String, String> {
    if window.label() != "main" {
        return Err("请在主窗口导出通用 Codex auth.json。".into());
    }
    let Some(output_dir) = ensure_json_dir(&window, &state.path, false)? else {
        return Ok(String::new());
    };
    let number = {
        let mut inner = state.guard()?;
        let vault = inner.vault()?;
        get_account(&vault.book.accounts, id)?.info.number.clone()
    };
    let bytes = crate::quick_switch::read_cached_auth(&state, id).map_err(|_| {
        "该账号尚无已保存的 Codex 授权，请先点「导出 Codex JSON」完成协议导出或浏览器授权。"
            .to_string()
    })?;

    let stem: String = number
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem = if stem.is_empty() {
        id.to_string()
    } else {
        stem
    };
    let output_path = output_dir.join(format!("{stem}_auth.json"));
    std::fs::write(&output_path, &bytes)
        .map_err(|_| "写入通用 Codex auth.json 失败。".to_string())?;
    Ok(output_path.to_string_lossy().into_owned())
}

/// Open the portable Codex auth.json output folder in Windows Explorer.
#[tauri::command]
pub fn open_codex_auth_folder(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在主窗口打开导出文件夹。".into());
    }
    let output_dir = saved_json_dir(&state.path)?.ok_or("请先设置 JSON 导入和导出目录。")?;
    std::process::Command::new("explorer.exe")
        .arg(&output_dir)
        .spawn()
        .map_err(|_| "无法打开资源管理器。".to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_directory_is_explicit_local_and_rechecked() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let target = root.join("历史 JSON");
        std::fs::create_dir_all(&target).unwrap();
        let vault = root.join("accounts.vault");
        assert_eq!(saved_json_dir(&vault).unwrap(), None);
        std::fs::write(root.join("codex-json-dir.txt"), target.to_str().unwrap()).unwrap();
        assert_eq!(saved_json_dir(&vault).unwrap().as_ref(), Some(&target));
        std::fs::remove_dir(&target).unwrap();
        assert_eq!(saved_json_dir(&vault).unwrap(), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn persisted_rebind_review_roundtrips_and_clears() {
        let dir =
            std::env::temp_dir().join(format!("account-desk-rebind-review-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let vault = dir.join("accounts.vault");
        let id = Uuid::new_v4();
        assert!(pending_rebind_reviews(&vault).is_empty());
        mark_rebind_review(&vault, id, "old@example.com", "new@example.com", "LOCKED").unwrap();
        let reviews = pending_rebind_reviews(&vault);
        let review = reviews.get(&id.to_string()).unwrap();
        assert_eq!(review.old_email, "old@example.com");
        assert_eq!(review.new_email, "new@example.com");
        assert!(review.reported_at > 0);
        clear_rebind_review(&vault, id).unwrap();
        assert!(pending_rebind_reviews(&vault).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn specified_mailbox_parser_accepts_one_complete_record_without_echoing_input() {
        let parsed = parse_specified_mailbox(
            "\u{feff} new@example.org ---- pw-123 ---- cid-456 ---- rt-789 \r\n",
        )
        .unwrap();
        assert_eq!(parsed.email, "new@example.org");
        assert_eq!(parsed.password, "pw-123");
        assert_eq!(parsed.client_id, "cid-456");
        assert_eq!(parsed.refresh_token, "rt-789");

        let with_separator_in_token =
            parse_specified_mailbox("new@example.org----pw----cid----part1----part2").unwrap();
        assert_eq!(with_separator_in_token.refresh_token, "part1----part2");

        for bad in [
            "",
            "new@example.org----pw----cid",
            "new@example.org----pw----------rt",
            "new@example.org----pw----cid----",
            "not-an-email----pw----cid----rt",
            "new@example.org----pw----cid----rt\nsecond@example.org----pw----cid----rt",
        ] {
            let error = parse_specified_mailbox(bad)
                .err()
                .expect("invalid record must be rejected");
            assert!(!error.is_empty());
            assert!(!error.contains("pw-123"));
            assert!(!error.contains("second@example.org"));
        }
        assert!(parse_specified_mailbox("new@example.org----pw----cid")
            .err()
            .expect("incomplete record must be rejected")
            .contains("四段"));
    }

    #[test]
    fn specified_target_rejects_current_occupied_and_retired_addresses() {
        let mut vault = Vault::new("synthetic-only-test").unwrap();
        let (accounts, _) = crate::import::plan(
            "one@example.org----mock----JBSWY3DPEHPK3PXP\nother@example.org----mock----JBSWY3DPEHPK3PXP",
            &[],
            &Default::default(),
        )
        .unwrap();
        vault.book.accounts = accounts;
        let current = &vault.book.accounts[0];
        assert!(
            specified_target_conflict(&vault.book, &current.info.email, "one@example.org")
                .unwrap_err()
                .contains("当前账号")
        );
        assert!(
            specified_target_conflict(&vault.book, &current.info.email, "other@example.org")
                .unwrap_err()
                .contains("占用")
        );
        let mut book = vault.book.clone();
        book.accounts[0].info.previous_email = "prev@example.org".into();
        assert!(
            specified_target_conflict(&book, &current.info.email, "prev@example.org")
                .unwrap_err()
                .contains("占用")
        );
        book.retired_email_hashes
            .insert(fingerprint("retired@example.org"));
        assert!(
            specified_target_conflict(&book, &current.info.email, "retired@example.org")
                .unwrap_err()
                .contains("停用")
        );
        assert!(specified_target_conflict(&book, &current.info.email, "fresh@example.org").is_ok());
    }

    #[test]
    fn helper_override_requires_an_existing_absolute_file() {
        let root = tempfile::tempdir().unwrap();
        let script = root.path().join("helper.py");
        std::fs::write(&script, "").unwrap();
        assert_eq!(configured_helper(None, "KEY").unwrap(), None);
        assert!(configured_helper(Some(PathBuf::from("relative.py")), "KEY").is_err());
        assert!(configured_helper(Some(root.path().join("missing")), "KEY").is_err());
        assert_eq!(
            configured_helper(Some(script.clone()), "KEY").unwrap(),
            Some(script)
        );
    }

    #[test]
    fn embedded_helper_materializes_verifies_and_repairs() {
        let root = tempfile::tempdir().unwrap();
        assert!(EMBEDDED_HELPER.starts_with(b"MZ"));
        let first = materialize_helper_in(root.path(), EMBEDDED_HELPER).unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), EMBEDDED_HELPER);
        let second = materialize_helper_in(root.path(), EMBEDDED_HELPER).unwrap();
        assert_eq!(first, second);
        std::fs::write(&first, b"corrupt").unwrap();
        let repaired = materialize_helper_in(root.path(), EMBEDDED_HELPER).unwrap();
        assert_eq!(repaired, first);
        assert_eq!(std::fs::read(&repaired).unwrap(), EMBEDDED_HELPER);
    }

    #[tokio::test]
    async fn embedded_helper_executes_both_modes_without_python() {
        let root = tempfile::tempdir().unwrap();
        let exe = materialize_helper_in(root.path(), EMBEDDED_HELPER).unwrap();
        let launch = HelperLaunch::Bundled { exe };
        for mode in ["rebind", "codex-export"] {
            let mut command = launch.commands(mode).remove(0);
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            let mut child = command.spawn().expect("spawn embedded helper");
            child.stdin.take().unwrap().write_all(b"{}").await.unwrap();
            let output = child.wait_with_output().await.unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(stdout.contains("\"invalid_request\""), "{mode}: {stdout}");
        }
    }

    #[test]
    fn bundled_protocol_helper_is_available_in_the_checkout() {
        match resolve_protocol_helper().expect("protocol helper") {
            HelperLaunch::Python { dir, script } => {
                assert_eq!(script.file_name().unwrap(), "rebind_helper.py");
                assert!(dir.join("rebind_core.py").is_file());
                assert!(dir.join("engine").join("protocol_login.py").is_file());
                assert!(dir.join("requirements.txt").is_file());
            }
            HelperLaunch::Bundled { exe } => assert!(exe.is_file()),
        }
    }

    #[test]
    fn copy_only_one_matching_mailbox_field() {
        use CopyField::*;
        let txt = b"other@test.org----other----other----other\r\nA@test.org----p@ss----client----refresh----tail";
        for (field, expected) in [
            (MailPassword, "p@ss"),
            (ClientId, "client"),
            (RefreshToken, "refresh----tail"),
        ] {
            assert_eq!(
                mailbox_field(txt, false, "a@test.org", field)
                    .unwrap()
                    .as_str(),
                expected
            );
        }
        let csv = b"email,password,id,token\r\na@test.org,\"pw,---- x\",client,token";
        assert_eq!(
            mailbox_field(csv, true, "A@test.org", MailPassword)
                .unwrap()
                .as_str(),
            "pw,---- x"
        );
        assert_eq!(
            mailbox_field(csv, true, "a@test.org", ClientId)
                .unwrap()
                .as_str(),
            "client"
        );
        assert!(mailbox_field(txt, false, "missing@test.org", ClientId).is_err());
        assert!(mailbox_field(txt, false, "a@test.org", TotpKey).is_err());
        assert!(mailbox_field(
            b"a@test.org----pw----id----",
            false,
            "a@test.org",
            RefreshToken
        )
        .is_err());
        assert!(mailbox_field(
            b"a@test.org,pw,id,token\nA@test.org,pw2,id,token",
            true,
            "a@test.org",
            MailPassword
        )
        .is_err());
    }

    #[test]
    fn batch_csv_preserves_password_spaces_and_rejects_ambiguous_fields() {
        let rows = mailbox_rows(b"a@example.org,\"  test  \",id,token----tail", true).unwrap();
        assert_eq!(
            rows[0].1.as_str(),
            "a@example.org----  test  ----id----token----tail"
        );
        assert!(mailbox_rows(b"a@example.org,test----value,id,token", true).is_err());
        assert!(mailbox_rows(b"a@example.org,test,client----id,token", true).is_err());
    }

    #[test]
    fn mailbox_rows_deduplicate_addresses_and_keep_first_valid_credentials() {
        let txt = b"a@test.org----pw----client----refresh----tail\r\nbad@test----pw----client\r\nA@test.org----pw2----client2----refresh2";
        let rows = mailbox_rows(txt, false).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "a@test.org");
        assert_eq!(
            rows[0].1.as_str(),
            "a@test.org----pw----client----refresh----tail"
        );
        let csv = b"a@test.org,pw,client,refresh\r\ninvalid,pw,client,refresh\r\n A@test.org ,other,id,token";
        let rows = mailbox_rows(csv, true).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1.as_str(), "a@test.org----pw----client----refresh");
    }

    #[test]
    fn returns_matching_bulk_row_without_other_rows() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("accounts.vault");
        let library = dir.path().join("library.txt");
        std::fs::write(
            &library,
            "\u{feff}卡密导出\r\nA@hotmail.com----pw----client----token----extra\r\na@hotmail.com----pw2----client2----token2\r\nplain@icloud.com\r\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("mail-library-path.txt"),
            library.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(
            library_line(&state, "a@hotmail.com").unwrap().as_str(),
            "A@hotmail.com----pw----client----token----extra"
        );
        assert_eq!(
            library_line(&state, "A@HOTMAIL.COM").unwrap().as_str(),
            "A@hotmail.com----pw----client----token----extra"
        );
        assert!(library_line(&state, "plain@icloud.com").is_none());
        assert!(library_line(&state, "missing@hotmail.com").is_none());
        std::fs::write(
            &library,
            "first@hotmail.com\r\nfirst@hotmail.com----pw----client----token\r\n",
        )
        .unwrap();
        assert_eq!(
            library_line(&state, "first@hotmail.com").unwrap().as_str(),
            "first@hotmail.com----pw----client----token"
        );
    }

    #[test]
    fn extracts_only_first_column_in_file_order() {
        let txt = b"\xef\xbb\xbfHEADER\r\n  One@hotmail.com----ignore----other@test.com----tail\r\none@hotmail.com\r\n  two@icloud.com\tnone\ninvalid\n";
        let emails = available(&Book::default(), first_column(txt, false).unwrap());
        assert_eq!(emails, ["One@hotmail.com", "two@icloud.com"]);
        let csv = b"Email,ignored\r\n\"a+b@live.com\",\"one,\nother@example.org\"\r\nBAD,skip@icloud.com\r\n";
        assert_eq!(first_column(csv, true).unwrap(), ["a+b@live.com"]);
        for bad in [
            "a@b.example----private",
            "a@b.example:private",
            "a@b.example|extra",
            "a@b.example@c",
            "a@b.",
        ] {
            assert!(!valid_address(bad));
        }
    }

    #[test]
    fn keeps_first_email_and_credentials_across_rebinds() {
        let mut vault = Vault::new("synthetic-only-test").unwrap();
        let (accounts, _) = crate::import::plan(
            "one@example.org----mock----JBSWY3DPEHPK3PXP\nother@example.org----mock----",
            &[],
            &Default::default(),
        )
        .unwrap();
        vault.book.accounts = accounts;
        let id = vault.book.accounts[0].info.id;
        let version = vault.edit_version(&vault.book.accounts[0]).unwrap();
        assert!(validate(&vault, id, &version, "OTHER@example.org").is_err());
        assert!(validate(&vault, id, &version, "two@example.org").is_ok());
        update_book(&mut vault.book, id, "two@example.org".into()).unwrap();
        assert!(validate(&vault, id, &version, "three@example.org").is_err());
        update_book(&mut vault.book, id, "three@example.org".into()).unwrap();
        let row = &vault.book.accounts[0];
        assert_eq!(row.info.previous_email, "one@example.org");
        assert_eq!(row.info.email, "three@example.org");
        assert!(matches!(row.info.rebind, Rebind::Changed));
        assert_eq!(
            row.info.rebind_date,
            chrono::Local::now().format("%Y-%m-%d").to_string()
        );
        assert_eq!(row.password.as_str(), "mock");
        assert_eq!(row.totp.as_str(), "JBSWY3DPEHPK3PXP");
        let restored: Book =
            serde_json::from_slice(&serde_json::to_vec(&vault.book).unwrap()).unwrap();
        assert_eq!(
            available(
                &restored,
                vec![
                    "one@example.org".into(),
                    "TWO@example.org".into(),
                    "three@example.org".into(),
                    "free@example.org".into()
                ]
            ),
            ["free@example.org"]
        );
    }

    #[test]
    fn bundled_codex_export_helper_is_available_in_the_checkout() {
        match resolve_codex_export_helper().expect("codex export helper") {
            HelperLaunch::Python { dir, script } => {
                assert_eq!(script.file_name().unwrap(), "codex_export_helper.py");
                assert!(dir.join("rebind_core.py").is_file());
                assert!(dir.join("engine").join("protocol_login.py").is_file());
                assert!(dir.join("requirements.txt").is_file());
            }
            HelperLaunch::Bundled { exe } => assert!(exe.is_file()),
        }
    }
}
