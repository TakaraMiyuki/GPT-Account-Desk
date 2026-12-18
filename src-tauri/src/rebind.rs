use crate::{
    browser, copy_and_clear, get_account, get_account_mut,
    model::{self, Book, Rebind},
    selected_path, AppState, Vault, LOCKED,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs::File, io::Read};
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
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

#[tauri::command]
pub fn open_chatgpt_page(
    window: WebviewWindow,
    state: State<AppState>,
    id: Uuid,
    edit_version: String,
    private_window: bool,
    target_email: Option<String>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请从账号详情打开。".into());
    }
    let browser = {
        let mut inner = state.guard()?;
        let vault = inner.vault()?;
        if let Some(target) = target_email {
            validate_change(vault, &state.path, id, &edit_version, &target)?;
        } else {
            vault
                .check_edit_version(get_account(&vault.book.accounts, id)?, Some(&edit_version))?;
        }
        vault.activity();
        vault.book.settings.browser.clone()
    };
    if !browser::open_authorization(&browser, SETTINGS, private_window) {
        return Err("无法打开浏览器，请检查登录浏览器和无痕模式设置。".into());
    }
    Ok(())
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
    vault.commit(&state.path, book)?;
    vault.activity();
    state.cancel_active_login(Some(&[id]));
    Ok(state.view(&inner))
}

#[cfg(test)]
mod tests {
    use super::*;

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
