use crate::codex_proxy::ProxyPlan;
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
    if (process.argv[1].endsWith('detector.mjs')) process.stdin.pause(); else process.stdin.destroy();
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
    pub(crate) async fn install(proxy: &ProxyPlan) -> Result<Self, String> {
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

        let mut command = node_command(&node, &npm, dir, Some(proxy))?;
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
        let output = tokio::time::timeout(Duration::from_secs(120), run(command))
            .await
            .map_err(|_| "下载锁定的指纹工具超时，请检查 npm 代理。")?
            .map_err(|_| "无法启动隔离的 npm 安装。")?;
        if !output.status.success() || !dir.join(ENTRY).is_file() {
            return Err("无法安装或校验锁定的指纹工具，请检查 Node.js、npm 和网络。".into());
        }
        std::fs::write(
            dir.join("detector.mjs"),
            include_str!("fingerprint_runtime/detector.mjs"),
        )
        .map_err(|_| "无法准备指纹评分程序。")?;
        Ok(Self { node, root })
    }

    pub(super) async fn score<F, Fut>(
        &self,
        model: &str,
        effort: &str,
        sample: F,
    ) -> Result<Output, String>
    where
        F: FnOnce([String; 3]) -> Fut,
        Fut: std::future::Future<Output = Vec<serde_json::Value>>,
    {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
        let dir = self.root.path();
        let mut command = node_command(&self.node, &dir.join("detector.mjs"), dir, None)?;
        command.args([model, effort]).stderr(Stdio::null());
        let failed = "指纹评分程序未能完成，请检查 Node.js 和工具版本。";
        let (_job, mut child, mut input) = start(command).await.map_err(|_| failed)?;
        let mut output = BufReader::new(child.stdout.take().ok_or(failed)?).take(1024 * 1024);
        let mut line = String::new();
        output.read_line(&mut line).await.map_err(|_| failed)?;
        let prompts: [String; 3] = serde_json::from_str(&line).map_err(|_| failed)?;
        if prompts.iter().any(|p| p.is_empty() || p.len() > 32768) {
            return Err(failed.into());
        }
        let replies = sample(prompts).await;
        let bytes = serde_json::to_vec(&replies).map_err(|_| failed)?;
        input.write_all(&bytes).await.map_err(|_| failed)?;
        drop(input);
        let mut stdout = Vec::new();
        output.read_to_end(&mut stdout).await.map_err(|_| failed)?;
        if output.limit() == 0 {
            return Err(failed.into());
        }
        let status = child.wait().await.map_err(|_| failed)?;
        if !status.success() {
            return Err(failed.into());
        }
        Ok(Output {
            status,
            stdout,
            stderr: vec![],
        })
    }
}

fn find_node() -> Result<(PathBuf, PathBuf), String> {
    let standard = [
        ("ProgramFiles", "nodejs"),
        ("LOCALAPPDATA", "Programs/nodejs"),
    ]
    .into_iter()
    .filter_map(|(key, suffix)| std::env::var_os(key).map(|base| PathBuf::from(base).join(suffix)));
    let path = std::env::var_os("PATH").unwrap_or_default();
    standard
        .chain(std::env::split_paths(&path))
        .filter(|directory| directory.is_absolute())
        .find_map(|directory| {
            let node = directory.join("node.exe");
            let npm = directory.join("node_modules/npm/bin/npm-cli.js");
            (node.is_file() && npm.is_file()).then_some((node, npm))
        })
        .ok_or_else(|| "未找到 Node.js 22+ 和随附的 npm。".into())
}

fn node_command(
    node: &Path,
    entry: &Path,
    dir: &Path,
    proxy: Option<&ProxyPlan>,
) -> Result<Command, String> {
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
    if let Some(proxy) = proxy {
        proxy.apply_isolated(&mut command)?;
    }
    Ok(command)
}

async fn start(
    mut command: Command,
) -> io::Result<(
    OwnedHandle,
    tokio::process::Child,
    tokio::process::ChildStdin,
)> {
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
    Ok((job, child, gate))
}
async fn run(command: Command) -> io::Result<Output> {
    let (_job, child, gate) = start(command).await?;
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
    async fn dropping_the_worker_stops_its_mock_child() {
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
        let mut command = node_command(&node, &entry, temp.path(), None).unwrap();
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
