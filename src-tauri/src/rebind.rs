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
            let email = address.trim();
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

fn read_library(path: &std::path::Path) -> Result<(Zeroizing<Vec<u8>>, bool), String> {
    if !path.is_absolute()
        || !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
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

// Return the selected address's full bulk-import line for the inbox helper.
// It stays in memory and is injected only into the matching inbox window.
pub(crate) fn library_line(state_path: &std::path::Path, email: &str) -> Option<Zeroizing<String>> {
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
    if let Some(client) = mailbox.as_mut() {
        if let Ok(Ok(Some(latest))) =
            tokio::time::timeout(Duration::from_secs(8), client.latest_verification_code(8)).await
        {
            baseline_code = Some(latest.code);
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
                            let poll_deadline = tokio::time::Instant::now() + Duration::from_secs(45);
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
                                        let too_old = item.received_at < started - chrono::Duration::seconds(120);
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
    let app = window.app_handle();
    let state = app.state::<AppState>();
    let mut inner = state.guard()?;
    let vault = inner.vault()?;
    validate_change(vault, &state.path, id, &edit_version, &email)?;
    vault.activity();
    copy_and_clear(app.clone(), &email)?;
    Ok(())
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
