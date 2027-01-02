use crate::{device_book, AppState, Vault};
use std::{
    ffi::{c_void, OsString},
    io::{self, Write},
    path::PathBuf,
};
use zeroize::Zeroizing;

const COMMAND: &str = "--renumber-team";
const ANNOUNCE: &str = "--announce-team";
const USAGE: &str = "Account Desk.exe --renumber-team [--apply] [--data-dir <绝对路径>]\nAccount Desk.exe --announce-team <UTF-8 文本或 Markdown 文件> [--image <图片文件>]... [--apply] [--data-dir <绝对路径>]";

type Handle = *mut c_void;
#[link(name = "kernel32")]
extern "system" {
    fn AttachConsole(process: u32) -> i32;
    fn GetStdHandle(kind: u32) -> Handle;
    fn GetConsoleMode(handle: Handle, mode: *mut u32) -> i32;
    fn SetConsoleMode(handle: Handle, mode: u32) -> i32;
}

struct ConsoleMode(Handle, u32);
impl Drop for ConsoleMode {
    fn drop(&mut self) {
        // SAFETY: the borrowed standard input handle belongs to this process.
        unsafe { SetConsoleMode(self.0, self.1) };
    }
}

fn read_password() -> Result<Zeroizing<String>, String> {
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const ENABLE_LINE_INPUT: u32 = 0x0002;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    // SAFETY: the standard handle is borrowed and mode points to a valid integer.
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut mode = 0;
    if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
        return Err("请从交互式 PowerShell 窗口运行，以便安全输入账号簿主密码。".into());
    }
    if unsafe { SetConsoleMode(handle, (mode | ENABLE_LINE_INPUT) & !ENABLE_ECHO_INPUT) } == 0 {
        return Err("无法关闭控制台密码回显。".into());
    }
    let restore = ConsoleMode(handle, mode);
    eprint!("账号簿主密码（输入不显示）：");
    let _ = io::stderr().flush();
    let mut password = Zeroizing::new(String::new());
    let result = io::stdin().read_line(&mut password);
    drop(restore);
    eprintln!();
    result.map_err(|_| "无法读取账号簿主密码。")?;
    let end = password.trim_end_matches(['\r', '\n']).len();
    password.truncate(end);
    if password.is_empty() {
        return Err("未输入账号簿主密码。".into());
    }
    Ok(password)
}

#[derive(Default)]
struct Options {
    directory: Option<PathBuf>,
    pictures: Vec<PathBuf>,
    apply: bool,
}

fn parse(
    args: impl IntoIterator<Item = OsString>,
    markdown: bool,
) -> Result<Option<Options>, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help") => return Ok(None),
            Some("--apply") if !options.apply => options.apply = true,
            Some("--image") if markdown && options.pictures.len() < 9 => {
                let file = args
                    .next()
                    .filter(|p| !p.is_empty() && !p.to_string_lossy().starts_with("--"))
                    .ok_or("--image 需要图片文件路径。")?;
                options.pictures.push(PathBuf::from(file));
            }
            Some("--image") => return Err("仅 Markdown 公告可用 --image，最多 9 张图片。".into()),
            Some("--data-dir") if options.directory.is_none() => {
                options.directory = Some(
                    args.next()
                        .map(PathBuf::from)
                        .filter(|p| p.is_absolute())
                        .ok_or("数据目录须为完整路径。")?,
                );
            }
            _ => return Err(format!("用法：{USAGE}")),
        }
    }
    Ok(Some(options))
}

fn is_markdown(file: &std::path::Path) -> bool {
    file.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md"))
}

fn execute(options: Options, announcement: Option<PathBuf>) -> Result<(), String> {
    let directory = options
        .directory
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(|root| PathBuf::from(root).join("local.accountdesk.vault"))
        })
        .ok_or("无法定位账号簿的数据目录。")?;
    if !directory.join("accounts.vault").is_file() {
        return Err("该目录没有账号库。".into());
    }
    if let Some(file) = announcement {
        use std::io::Read;
        let mut bytes = Vec::new();
        let markdown = is_markdown(&file);
        let limit = if markdown { 32768 } else { 8192 };
        std::fs::File::open(file)
            .and_then(|file| file.take(limit + 4).read_to_end(&mut bytes))
            .map_err(|_| "无法读取公告，请检查文件路径及 UTF-8 编码。")?;
        if bytes.len() >= limit as usize + 4 {
            return Err(format!("公告文件过大，正文最多 {limit} 字节。"));
        }
        let text =
            String::from_utf8(bytes).map_err(|_| "无法读取公告，请检查文件路径及 UTF-8 编码。")?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let path = directory.join("accounts.vault");
        let vault = Vault::from_device(&path, &directory.join("trusted-device.dat"))
            .or_else(|_| Vault::from_file(&path, &read_password()?))?;
        return tauri::async_runtime::block_on(device_book::publish_announcement(
            &vault,
            &path,
            text,
            markdown,
            &options.pictures,
            options.apply,
        ));
    }
    let state = AppState::open(&directory, false)?;
    let needs_password = state.guard()?.current.is_none();
    if needs_password {
        let password = read_password()?;
        state.guard()?.current = Some(Vault::from_file(&state.path, &password)?);
    }
    let mut count = 0;
    tauri::async_runtime::block_on(device_book::compact_team_numbers(
        &state,
        options.apply,
        |version, plan| {
            println!("团队同步版本 {version} · {} 个编号待调整", plan.len());
            for (_, old, new) in plan {
                println!("{old} → {new}");
            }
            count = plan.len();
        },
    ))?;
    if count > 0 {
        if options.apply {
            println!("已同步 {count} 个团队编号。");
        } else {
            println!("这是预览。加 --apply 可提交整批改号。");
        }
    }
    Ok(())
}

pub(crate) fn run() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    let announce = match args.next()?.to_str()? {
        mode @ ("--team-daily"
        | "--team-daily-named"
        | "--team-daily-check"
        | "--team-daily-reconcile"
        | "--team-daily-trial"
        | "--team-daily-rolling"
        | "--team-daily-scheduled") => {
            // This subcommand has no path, password, stdin, network or mutation options.
            let scheduled = mode == "--team-daily-scheduled";
            let cutoff = if scheduled {
                args.next().and_then(|s| s.to_str()?.parse::<u64>().ok())
            } else {
                None
            };
            let result = if args.next().is_some() || (scheduled && cutoff.is_none()) {
                Err("用法：Account Desk.exe --team-daily".to_owned())
            } else {
                device_book::daily::command::report(mode, cutoff)
            };
            return Some(match result {
                Ok(report) => {
                    if serde_json::to_writer(io::stdout().lock(), &report).is_ok() {
                        0
                    } else {
                        1
                    }
                }
                Err(error) => {
                    eprintln!("{error}");
                    1
                }
            });
        }
        COMMAND => false,
        ANNOUNCE => true,
        _ => return None,
    };
    // SAFETY: attach this GUI executable to its invoking terminal in command-line mode only.
    unsafe { AttachConsole(u32::MAX) };
    let mut args = args.peekable();
    let file = if announce
        && args
            .peek()
            .is_some_and(|name| !name.to_string_lossy().starts_with("--"))
    {
        args.next().map(PathBuf::from)
    } else {
        None
    };
    let result = match parse(args, file.as_deref().is_some_and(is_markdown)) {
        Ok(Some(_)) if announce && file.is_none() => Err(format!("用法：{USAGE}")),
        Ok(Some(options)) => execute(options, file),
        Ok(None) => {
            println!("{USAGE}");
            Ok(())
        }
        Err(error) => Err(error),
    };
    Some(match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    })
}
