use crate::codex_proxy::Mode;
use std::{
    ffi::OsStr,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};
use tempfile::TempDir;
use tokio::{io::AsyncWriteExt, process::Command};
use windows_sys::Win32::System::JobObjects::*;

const MANIFEST: &str = include_str!("fingerprint_runtime/package.json");
const LOCK: &str = include_str!("fingerprint_runtime/package-lock.json");
const ENTRY: &str = "node_modules/lmfpd/bin/fpd.js";
// Wait for the parent to place Node in the job before loading the entry.
const START_GATE: &str = "
const { pathToFileURL } = require('node:url');
process.stdin.once('data', () => {
    process.stdin.destroy();
    import(pathToFileURL(process.argv[1]).href).catch(error => {
        console.error(error.message);
        process.exitCode = 1;
    });
});
";

pub(crate) struct Runtime {
    node: PathBuf,
    root: TempDir,
}

impl Runtime {
    pub(crate) async fn install(proxy: Mode) -> Result<Self, String> {
        let (node, npm) = find_node()?;
        let root = tempfile::Builder::new()
            .prefix("account-desk-fingerprint-")
            .tempdir()
            .map_err(|_| "无法准备指纹工具的临时目录。")?;
        let dir = root.path();
        let user_config = dir.join("user.npmrc");
        let global_config = dir.join("global.npmrc");
        std::fs::write(dir.join("package.json"), MANIFEST)
            .and_then(|_| std::fs::write(dir.join("package-lock.json"), LOCK))
            .and_then(|_| std::fs::write(&user_config, ""))
            .and_then(|_| std::fs::write(&global_config, ""))
            .map_err(|_| "无法准备指纹工具的锁定依赖。")?;

        let mut last_err = None;
        for attempt in 0..2 {
            let mut command = node_command(&node, &npm, dir, proxy)?;
            command
                .args([
                    "ci",
                    "--ignore-scripts",
                    "--no-audit",
                    "--no-fund",
                    "--no-bin-links",
                    "--omit=dev",
                    "--registry=https://registry.npmjs.org/",
                    "--userconfig",
                ])
                .arg(&user_config)
                .arg("--globalconfig")
                .arg(&global_config)
                .arg("--cache")
                .arg(dir.join("cache"));
            match tokio::time::timeout(Duration::from_secs(120), run(command)).await {
                Ok(Ok(output)) if output.status.success() && dir.join(ENTRY).is_file() => {
                    return Ok(Self { node, root });
                }
                Ok(Ok(_)) => {
                    last_err = Some("无法安装或校验锁定的指纹工具，请检查 Node.js、npm 和网络。");
                }
                Ok(Err(_)) => {
                    last_err = Some("无法启动隔离的 npm 安装。");
                }
                Err(_) => {
                    last_err = Some("下载锁定的指纹工具超时，请检查 npm 代理。");
                }
            }
            if attempt == 0 {
                let _ = crate::vault::remove_dir_all_retry(&dir.join("node_modules"));
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
        }
        Err(last_err
            .unwrap_or("无法安装或校验锁定的指纹工具，请检查 Node.js、npm 和网络。")
            .into())
    }

    pub(crate) fn command(&self, profile: &Path, proxy: Mode) -> Result<Command, String> {
        let dir = self.root.path();
        let mut command = node_command(&self.node, &dir.join(ENTRY), dir, proxy)?;
        command
            .env("CODEX_HOME", profile)
            .env("FPD_NO_UPDATE_CHECK", "1");
        Ok(command)
    }
}

fn probe_node_dir(directory: &Path) -> Option<(PathBuf, PathBuf)> {
    let node = directory.join("node.exe");
    if !node.is_file() {
        return None;
    }
    let direct_npm = directory.join("node_modules/npm/bin/npm-cli.js");
    if direct_npm.is_file() {
        return Some((node, direct_npm));
    }
    // Resolve symlinks/shims (e.g. nvm-windows, fnm, Scoop) to the real Node install directory.
    if let Ok(real_node) = std::fs::canonicalize(&node) {
        if let Some(real_dir) = real_node.parent() {
            let real_npm = real_dir.join("node_modules/npm/bin/npm-cli.js");
            if real_npm.is_file() {
                return Some((real_node, real_npm));
            }
        }
    }
    None
}

fn find_node() -> Result<(PathBuf, PathBuf), String> {
    let standard = [
        ("ProgramFiles", "nodejs"),
        ("ProgramFiles(x86)", "nodejs"),
        ("LOCALAPPDATA", "Programs/nodejs"),
        ("USERPROFILE", "scoop/apps/nodejs/current"),
        ("USERPROFILE", "scoop/apps/nodejs-lts/current"),
    ]
    .into_iter()
    .filter_map(|(key, suffix)| std::env::var_os(key).map(|base| PathBuf::from(base).join(suffix)))
    .chain(std::env::var_os("NVM_SYMLINK").map(PathBuf::from));
    let mut volta_dirs = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        let volta_root = home.join(".volta/tools/image/node");
        if let Ok(entries) = std::fs::read_dir(&volta_root) {
            let mut dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect();
            dirs.sort();
            dirs.reverse();
            volta_dirs.extend(dirs);
        }
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    standard
        .chain(std::env::split_paths(&path))
        .chain(volta_dirs)
        .filter(|directory| directory.is_absolute())
        .find_map(|directory| probe_node_dir(&directory))
        .ok_or_else(|| "未找到 Node.js 22+ 和随附的 npm。".into())
}

fn node_command(node: &Path, entry: &Path, dir: &Path, proxy: Mode) -> Result<Command, String> {
    let mut command = Command::new(node);
    command
        .args([OsStr::new("-e"), OsStr::new(START_GATE), OsStr::new("--")])
        .arg(entry)
        .current_dir(dir)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .kill_on_drop(true);
    // A native Codex child uses the Windows user profile and standard tools.
    for key in [
        "SystemRoot",
        "WINDIR",
        "ComSpec",
        "PATHEXT",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "ProgramData",
        "ProgramFiles",
        "TEMP",
        "TMP",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let paths = node
        .parent()
        .into_iter()
        .map(Path::to_path_buf)
        .chain(std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("System32")));
    command.env(
        "PATH",
        std::env::join_paths(paths).map_err(|_| "无法准备指纹工具的运行环境。")?,
    );
    proxy.apply_isolated(&mut command)?;
    Ok(command)
}

pub(crate) async fn run(mut command: Command) -> io::Result<Output> {
    // SAFETY: create an unnamed, non-inheritable job and give its sole handle to OwnedHandle.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `limits` is the Windows structure for this job information class.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut child = command.spawn()?;
    let process = child
        .raw_handle()
        .ok_or_else(|| io::Error::other("missing process handle"))?;
    // SAFETY: both handles remain owned throughout this call.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut gate = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing startup pipe"))?;
    gate.write_all(b"\n").await?;
    drop(gate);
    // Dropping this future on cancel or timeout closes the job for the whole process tree.
    child.wait_with_output().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };

    #[test]
    fn all_runtime_packages_use_locked_registry_integrity() {
        let manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        let lock: serde_json::Value = serde_json::from_str(LOCK).unwrap();
        let version = manifest["dependencies"]["lmfpd"].as_str().unwrap();
        assert!(semver::Version::parse(version).is_ok());
        let packages = lock["packages"].as_object().unwrap();
        assert_eq!(packages["node_modules/lmfpd"]["version"], version);
        for (name, entry) in packages.iter().filter(|(name, _)| !name.is_empty()) {
            assert!(
                entry["resolved"]
                    .as_str()
                    .unwrap()
                    .starts_with("https://registry.npmjs.org/"),
                "{name}"
            );
            assert!(
                entry["integrity"].as_str().unwrap().starts_with("sha512-"),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn dropping_the_worker_stops_its_mock_codex_child() {
        let (node, _) = find_node().expect("Node.js with npm is required by the test toolchain");
        let temp = tempfile::tempdir().unwrap();
        let entry = temp.path().join("worker.cjs");
        let marker = temp.path().join("child.pid");
        std::fs::write(
            &entry,
            r#"
const child = require('node:child_process').spawn(process.execPath,
    ['-e', 'setInterval(() => {}, 1000)'], {stdio:'ignore', windowsHide:true});
require('node:fs').writeFileSync(process.argv[2], String(child.pid));
setInterval(() => {}, 1000);
"#,
        )
        .unwrap();
        let mut command = node_command(&node, &entry, temp.path(), Mode::Off).unwrap();
        command.arg(&marker);
        let task = tokio::spawn(run(command));
        let child = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(pid) = std::fs::read_to_string(&marker) {
                    if let Ok(pid) = pid.parse::<u32>() {
                        // SAFETY: the fixture PID refers to its own mock child.
                        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
                        if !handle.is_null() {
                            return unsafe { OwnedHandle::from_raw_handle(handle) };
                        }
                    }
                }
                assert!(
                    !task.is_finished(),
                    "mock runner exited before starting its child"
                );
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        // SAFETY: the owned handle stays open while waiting for process exit.
        assert_eq!(
            unsafe { WaitForSingleObject(child.as_raw_handle(), 3000) },
            WAIT_OBJECT_0
        );
    }
}
