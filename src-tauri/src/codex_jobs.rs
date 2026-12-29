//! Reserve only the resources a command uses. The registry mutex is never
//! held during vault access, process I/O, or an await.
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    Browser,
    Restore,
    Install,
    FreshCleanup,
    Refresh(Uuid),
    Fingerprint(Uuid),
    Subscription(Uuid),
    Disconnect(Uuid),
    Remove(Uuid),
    Desktop(Uuid),
    Cleanup(Uuid),
    Outgoing(Uuid),
    Identity(Uuid),
    Routing(Uuid),
}

impl Job {
    fn account(self) -> Option<Uuid> {
        match self {
            Self::Refresh(id)
            | Self::Fingerprint(id)
            | Self::Subscription(id)
            | Self::Disconnect(id)
            | Self::Remove(id)
            | Self::Desktop(id)
            | Self::Cleanup(id)
            | Self::Outgoing(id)
            | Self::Identity(id)
            | Self::Routing(id) => Some(id),
            Self::Browser | Self::Restore | Self::Install | Self::FreshCleanup => None,
        }
    }

    fn conflict(self, requested: Self) -> Option<&'static str> {
        use Job::*;
        match (self, requested) {
            (FreshCleanup, _) => Some("正在清理本机 Codex 授权，请稍后再试。"),
            (_, FreshCleanup) => Some("仍有账号任务在运行，请等任务结束后再清理授权。"),
            (Restore, _) => Some("正在恢复账号库，请在恢复完成后重试。"),
            (Install, _) => Some("正在安装应用更新，请稍后再试。"),
            (_, Restore) => Some("仍有账号任务在运行，请在任务结束后恢复备份。"),
            (_, Install) => Some("仍有账号任务在运行，请在任务结束后安装更新。"),
            (Refresh(_), Fingerprint(_) | Subscription(_))
            | (Fingerprint(_), Refresh(_) | Subscription(_))
            | (Subscription(_), Refresh(_) | Fingerprint(_)) => None,
            // Interactive logins share browser automation. Local cleanup does not.
            (Browser | Desktop(_), Browser | Desktop(_)) => {
                Some("已有登录或桌面授权操作正在进行，请稍后再试。")
            }
            (Browser, _) | (_, Browser) => None,
            _ if self.account() != requested.account() => None,
            // A successful routing edit cancels the old fingerprint task.
            // A desktop launch, logout or rollback must keep its route until done.
            (Fingerprint(_), Routing(_)) => None,
            (Routing(_), _) => Some("正在保存此账号的出口或身份，请稍后重试。"),
            (Refresh(_), _) => Some("此账号正在检查额度，请在检查完成后重试。"),
            (Fingerprint(_), _) => Some("此账号正在运行指纹测试，请等待完成或先取消测试。"),
            (Subscription(_), _) => Some("此账号正在查询订阅，请稍后再试。"),
            (Disconnect(_), _) => Some("此账号正在清理旧关联，请稍后再试。"),
            (Remove(_), _) => Some("此账号正在删除，请稍后再试。"),
            (Desktop(_) | Cleanup(_) | Outgoing(_), _) => {
                Some("此账号正在处理桌面授权或换号，请稍后再试。")
            }
            (Identity(_), _) => Some("此账号正在重置设备身份，请稍后再试。"),
        }
    }
}

use tokio::sync::watch;

#[derive(Debug)]
struct Active {
    job: Job,
    interrupt: Option<watch::Sender<bool>>,
}

#[derive(Default)]
pub(crate) struct Jobs(Arc<Mutex<Vec<Active>>>);

#[derive(Debug)]
#[must_use = "keep the reservation until the job finishes"]
pub(crate) struct Reservation {
    active: Arc<Mutex<Vec<Active>>>,
    job: Job,
    interrupt: Option<watch::Receiver<bool>>,
}

impl Jobs {
    pub(crate) fn start(&self, job: Job) -> Result<Reservation, &'static str> {
        self.reserve(job, false).map(|(reservation, _)| reservation)
    }

    // Reserve first so another tick cannot reclaim the account. Interrupt only
    // read-only HTTP, then let any synchronous validation/commit finish before
    // touching credentials. A real conflict must leave all readers untouched.
    pub(crate) async fn foreground(&self, job: Job) -> Result<Reservation, &'static str> {
        let (reservation, readers) = self.reserve(job, true)?;
        for reader in &readers {
            reader.send_replace(true);
        }
        for reader in readers {
            reader.closed().await;
        }
        Ok(reservation)
    }

    fn reserve(
        &self,
        job: Job,
        foreground: bool,
    ) -> Result<(Reservation, Vec<watch::Sender<bool>>), &'static str> {
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut readers = Vec::new();
        for running in active.iter() {
            if let Some(reason) = running.job.conflict(job) {
                if foreground && matches!(job, Job::Desktop(_) | Job::Outgoing(_) | Job::Routing(_))
                {
                    if let Some(tx) = &running.interrupt {
                        readers.push(tx.clone());
                        continue;
                    }
                }
                return Err(reason);
            }
        }
        let (tx, rx) = if matches!(job, Job::Refresh(_) | Job::Subscription(_)) {
            let (tx, rx) = watch::channel(false);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        active.push(Active { job, interrupt: tx });
        Ok((
            Reservation {
                active: self.0.clone(),
                job,
                interrupt: rx,
            },
            readers,
        ))
    }
}

impl Reservation {
    pub(crate) async fn read<T>(
        &mut self,
        work: impl std::future::Future<Output = T>,
    ) -> Option<T> {
        let signal = self
            .interrupt
            .as_mut()
            .expect("only quota and subscription reads can yield");
        tokio::select! {
            biased;
            _ = signal.wait_for(|flag| *flag) => None,
            value = work => Some(value),
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        active.retain(|entry| entry.job != self.job);
    }
}

#[cfg(test)]
#[path = "codex_jobs_tests.rs"]
mod tests;
