//! Reserve only the resources a command uses. The registry mutex is never
//! held during vault access, process I/O, or an await.
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    Restore,
    Install,
    RefreshBatch,
    Refresh(Uuid),
    Fingerprint(Uuid),
    Connect(Uuid),
    Disconnect(Uuid),
    Remove(Uuid),
    Desktop(Uuid),
    Cleanup(Uuid),
    Outgoing(Uuid),
}

impl Job {
    fn account(self) -> Option<Uuid> {
        match self {
            Self::Refresh(id)
            | Self::Fingerprint(id)
            | Self::Connect(id)
            | Self::Disconnect(id)
            | Self::Remove(id)
            | Self::Desktop(id)
            | Self::Cleanup(id)
            | Self::Outgoing(id) => Some(id),
            Self::RefreshBatch | Self::Restore | Self::Install => None,
        }
    }

    fn conflict(self, requested: Self) -> Option<&'static str> {
        use Job::*;
        match (self, requested) {
            (Restore, _) => Some("正在恢复账号库，请在恢复完成后重试。"),
            (Install, _) => Some("正在安装应用更新，请稍后再试。"),
            (_, Restore) => Some("仍有账号任务在运行，请在任务结束后恢复备份。"),
            (_, Install) => Some("仍有账号任务在运行，请在任务结束后安装更新。"),
            (RefreshBatch, RefreshBatch) => Some("已有额度检查正在进行，请稍后再试。"),
            (RefreshBatch, _) | (_, RefreshBatch) => None,
            // Interactive logins share browser automation. Local cleanup does not.
            (Connect(_) | Desktop(_), Connect(_) | Desktop(_)) => {
                Some("已有登录或桌面授权操作正在进行，请稍后再试。")
            }
            _ if self.account() != requested.account() => None,
            (Refresh(_), _) => Some("此账号正在检查额度，请在检查完成后重试。"),
            (Fingerprint(_), _) => Some("此账号正在运行指纹测试，请等待完成或先取消测试。"),
            (Connect(_), _) => Some("此账号正在登录，请等待完成或先取消登录。"),
            (Disconnect(_), _) => Some("此账号正在断开 CLI 连接，请稍后再试。"),
            (Remove(_), _) => Some("此账号正在删除，请稍后再试。"),
            (Desktop(_) | Cleanup(_) | Outgoing(_), _) => {
                Some("此账号正在处理桌面授权或换号，请稍后再试。")
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Jobs(Arc<Mutex<Vec<Job>>>);

// Owned so a spawned CLI check keeps its reservation even if its caller
// drops the JoinSet. Cancellation and every error path release it via Drop.
#[derive(Debug)]
#[must_use = "keep the reservation until the job finishes"]
pub(crate) struct Reservation {
    active: Arc<Mutex<Vec<Job>>>,
    job: Job,
}

impl Jobs {
    pub(crate) fn start(&self, job: Job) -> Result<Reservation, &'static str> {
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(reason) = active.iter().find_map(|running| running.conflict(job)) {
            return Err(reason);
        }
        active.push(job);
        Ok(Reservation {
            active: self.0.clone(),
            job,
        })
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        active.retain(|job| *job != self.job);
    }
}

#[cfg(test)]
#[path = "codex_jobs_tests.rs"]
mod tests;
