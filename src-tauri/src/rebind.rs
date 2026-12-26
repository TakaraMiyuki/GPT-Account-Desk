use crate::{
    browser, copy_and_clear, get_account, get_account_mut,
    model::{self, Book, Rebind},
    selected_path, AppState, Vault, LOCKED,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs::File, io::Read};
use std::{process::Stdio, time::Duration};
use tauri::{Manager, State, WebviewWindow};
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
    let mut rows = Vec::new();
    if csv {
        let stripped = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(stripped);
        let mut saw_ambiguous = false;
        for row in reader.byte_records() {
            let row = row.map_err(|_| "无法读取邮箱库，请检查 CSV 格式。")?;
            if row.len() < 4 {
                continue;
            }
            let (Ok(col0), Ok(col1), Ok(col2), Ok(col3)) = (
                std::str::from_utf8(&row[0]),
                std::str::from_utf8(&row[1]),
                std::str::from_utf8(&row[2]),
                std::str::from_utf8(&row[3]),
            ) else {
                continue;
            };
            let email = col0.trim_start_matches('\u{feff}').trim();
            if valid_address(email)
                && [col1, col2, col3]
                    .iter()
                    .all(|value| !value.contains(['\0', '\n', '\r']) && !value.trim().is_empty())
            {
                if col1.contains("----") || col2.contains("----") {
                    saw_ambiguous = true;
                    continue;
                }
                // Password whitespace is significant. Only the final field can contain delimiters.
                rows.push((
                    email.to_lowercase(),
                    Zeroizing::new([email, col1, col2.trim(), col3.trim()].join("----")),
                ));
            }
        }
        if rows.is_empty() && saw_ambiguous {
            return Err("邮箱库中的密码或 clientId 包含分隔符，无法无损导出为 TXT。".into());
        }
    } else {
        let stripped = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let mut saw_non_utf8 = false;
        for raw_line in stripped.split(|&b| b == b'\n') {
            let raw_line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
            let Ok(line) = std::str::from_utf8(raw_line) else {
                saw_non_utf8 = true;
                continue;
            };
            let trimmed = line.trim_start_matches('\u{feff}').trim();
            let parts: Vec<&str> = trimmed.splitn(4, "----").collect();
            if parts.len() != 4
                || !valid_address(parts[0].trim())
                || parts[1..]
                    .iter()
                    .any(|value| value.trim().is_empty() || value.contains(['\0', '\n', '\r']))
            {
                continue;
            }
            let email = parts[0].trim().to_lowercase();
            rows.push((email, Zeroizing::new(trimmed.to_owned())));
        }
        if rows.is_empty() && saw_non_utf8 {
            return Err("请使用 UTF-8 邮箱库。".into());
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
        let mut seen_ids = HashSet::new();
        let ids: Vec<Uuid> = ids
            .into_iter()
            .filter(|id| seen_ids.insert(*id))
            .collect();
        if ids.is_empty() {
            return Err("请先选择要换绑的账号。".into());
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
        let (old_path, new_path) = {
            let mut chosen = None;
            for suffix in 0..100u32 {
                let tag = if suffix == 0 {
                    format!("{stamp}")
                } else {
                    format!("{stamp}-{}", suffix + 1)
                };
                let old_candidate = folder.join(format!("chatgpt-rebind-old-{tag}.txt"));
                let new_candidate = folder.join(format!("chatgpt-rebind-new-{tag}.txt"));
                if !old_candidate.exists() && !new_candidate.exists() {
                    chosen = Some((old_candidate, new_candidate));
                    break;
                }
            }
            chosen.ok_or("同名文件已存在，请重新导出。")?
        };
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
    let stripped = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    if csv {
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .quoting(true)
            .delimiter(b',')
            .from_reader(stripped);
        for record in reader.byte_records() {
            let record = record.ok()?;
            if record.len() < 4 {
                continue;
            }
            let (Ok(c0), Ok(c1), Ok(c2), Ok(c3)) = (
                std::str::from_utf8(&record[0]),
                std::str::from_utf8(&record[1]),
                std::str::from_utf8(&record[2]),
                std::str::from_utf8(&record[3]),
            ) else {
                continue;
            };
            if !c0
                .trim_start_matches('\u{feff}')
                .trim()
                .eq_ignore_ascii_case(email)
            {
                continue;
            }
            let line = [c0.trim_start_matches('\u{feff}'), c1, c2, c3].join("----");
            if let Some(row) = bulk_row(&line, email) {
                return Some(row);
            }
        }
        return None;
    }
    for raw_line in stripped.split(|&b| b == b'\n') {
        let raw_line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        let Ok(line) = std::str::from_utf8(raw_line) else {
            continue;
        };
        let raw = line.trim_start_matches('\u{feff}').trim();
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
        let (bytes, csv) = match read_library(&path) {
            Ok(data) => data,
            Err(_) if remembered && !path.is_file() => {
                let _ = std::fs::remove_file(&config);
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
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
        if choices.is_empty() {
            return Err("这份邮箱库的地址都已使用，请换一份文件。".into());
        }
        if !remembered {
            crate::vault::write_atomic(&config, path.to_str().ok_or("路径编码无效。")?.as_bytes())?;
        }
        Ok(Some(choices))
    })
    .await
    .map_err(|_| "读取邮箱库失败。")?
}

fn check_rebind_version(
    vault: &Vault,
    account: &model::Account,
    version: &str,
) -> Result<(), String> {
    if vault.check_edit_version(account, Some(version)).is_ok() {
        return Ok(());
    }
    if vault.switch_version(account)? == version {
        return Ok(());
    }
    Err(crate::vault::EDIT_CONFLICT.into())
}

fn validate(vault: &Vault, id: Uuid, edit_version: &str, email: &str) -> Result<(), String> {
    let email = email.trim();
    let current = get_account(&vault.book.accounts, id)?;
    current.require_stable_link()?;
    check_rebind_version(vault, current, edit_version)?;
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
    let target_email = target_email.map(|s| s.trim().to_owned());
    let (browser, email, generation, switch_guard) = {
        let mut inner = state.guard()?;
        let vault = inner.vault()?;
        let account = get_account(&vault.book.accounts, id)?;
        check_rebind_version(vault, account, &edit_version)?;
        if let Some(target) = &target_email {
            validate_change(vault, &state.path, id, &edit_version, target)?;
        }
        let email = account.info.email.clone();
        let switch_guard = vault.switch_version(account)?;
        vault.activity();
        (
            vault.book.settings.browser.clone(),
            email,
            inner.generation,
            switch_guard,
        )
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
    let mut baseline: Option<crate::mail::VerificationCode> = None;
    let mut baseline_checked = false;
    if let Some(client) = mailbox.as_mut() {
        if let Ok(Ok(latest)) =
            tokio::time::timeout(Duration::from_secs(8), client.latest_verification_code(8)).await
        {
            baseline_checked = true;
            baseline = latest;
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
            let account = get_account(&vault.book.accounts, id)?;
            account.require_stable_link()?;
            if vault.switch_version(account)? != switch_guard {
                return Err(crate::vault::EDIT_CONFLICT.into());
            }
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
                                account.require_stable_link()?;
                                if vault.switch_version(account)? != switch_guard {
                                    return Err(crate::vault::EDIT_CONFLICT.into());
                                }
                                let bytes = Zeroizing::new(
                                    serde_json::to_vec(account.password.as_str())
                                        .map_err(|_| "无法准备登录信息。")?,
                                );
                                vault.activity();
                                bytes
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
                                account.require_stable_link()?;
                                if vault.switch_version(account)? != switch_guard {
                                    return Err(crate::vault::EDIT_CONFLICT.into());
                                }
                                if account.totp.is_empty() { return Ok("otp_missing"); }
                                let code = model::totp_code(&account.totp, model::now())?;
                                let bytes = Zeroizing::new(
                                    serde_json::to_vec(code.as_str())
                                        .map_err(|_| "无法准备登录信息。")?,
                                );
                                vault.activity();
                                bytes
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
                                    let account = get_account(&vault.book.accounts, id)?;
                                    account.require_stable_link()?;
                                    if vault.switch_version(account)? != switch_guard {
                                        return Err(crate::vault::EDIT_CONFLICT.into());
                                    }
                                    vault.activity();
                                }
                                match client.latest_verification_code(8).await {
                                    Ok(Some(item)) => {
                                        let same_baseline = baseline.as_ref().is_some_and(|base| {
                                            (!base.id.is_empty() && base.id == item.id)
                                                || (base.code == item.code && item.received_at <= base.received_at)
                                        });
                                        let cutoff = if baseline_checked {
                                            started - chrono::Duration::seconds(120)
                                        } else {
                                            started - chrono::Duration::seconds(15)
                                        };
                                        let too_old = item.received_at < cutoff;
                                        if !same_baseline && !too_old {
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
        check_rebind_version(vault, account, &edit_version)?;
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
    Ok(state.view(&inner))
}

#[cfg(test)]
mod tests {
    use super::*;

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

        // BOM single-row TXT, 5-column CSV, GBK header + ASCII row, and mixed ambiguous CSV row.
        assert_eq!(
            first_column(b"\xef\xbb\xbfone@hotmail.com----pw----cid----tok", false).unwrap(),
            ["one@hotmail.com"]
        );
        let five_col = b"\xef\xbb\xbfa@example.org,pw,cid,tok,note\r\nb@example.org,bad----pw,cid,tok,note\r\n";
        let rows = mailbox_rows(five_col, true).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "a@example.org");
        let gbk_header =
            b"\xd3\xca\xcf\xe4----\xc3\xdc\xc2\xeb\r\ngbk@hotmail.com----pw----cid----tok\r\n";
        let rows = mailbox_rows(gbk_header, false).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "gbk@hotmail.com");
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
}
