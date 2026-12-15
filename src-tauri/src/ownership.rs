use crate::model::{Account, ConnectionState, Observation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner {
    pub user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    pub confirmed_at: u64,
}

pub const DUPLICATE: &str = "此身份 ID 与其他账号重复，已暂停匹配。请核对账号和工作区。";
pub const NO_ID: &str = "仅匹配到邮箱，未返回身份 ID。无法核验身份或归属账号范围内的日志。";
pub const AMBIGUOUS: &str = "返回的身份或工作区不唯一，请确认当前工作区后再检查。";

pub fn compare(
    known: Option<&str>,
    scope: Option<&str>,
    actual: Option<&str>,
    workspace: Option<&str>,
) -> Result<(), &'static str> {
    if known.is_some() && known != actual {
        return Err(if actual.is_none() {
            "本次缺少原身份 ID，已保留旧归属。请核对授权后再检查。"
        } else {
            "同一邮箱返回了不同身份 ID，已保留旧归属。请核对授权，其他身份请另建记录。"
        });
    }
    if scope.is_some() && scope != workspace {
        return Err(if workspace.is_none() {
            "未能核对原工作区，已保留旧归属。请检查工作区后再试。"
        } else {
            "工作区与原绑定不符，已保留旧归属。请切回原工作区再试。"
        });
    }
    Ok(())
}

pub fn validate(
    accounts: &[Account],
    id: Uuid,
    actual: Option<&str>,
    workspace: Option<&str>,
) -> Result<(), &'static str> {
    for row in accounts {
        if row.info.id == id {
            if let Some(owner) = &row.owner {
                compare(
                    Some(&owner.user_id),
                    owner.workspace_id.as_deref(),
                    actual,
                    workspace,
                )?;
            }
            for observation in row
                .desktop
                .iter()
                .chain(row.link.iter().map(|link| &link.observation))
            {
                compare(
                    observation.user_id.as_deref(),
                    observation.workspace_id.as_deref(),
                    actual,
                    workspace,
                )?;
            }
        } else if row
            .owner
            .as_ref()
            .is_some_and(|owner| Some(owner.user_id.as_str()) == actual)
        {
            return Err(DUPLICATE);
        }
    }
    Ok(())
}

pub fn pin(row: &mut Account, verified: &Observation) {
    let (Some(user), Some(confirmed_at)) = (&verified.user_id, verified.online_verified_at) else {
        return;
    };
    if !matches!(verified.state, ConnectionState::Connected)
        || !verified
            .email
            .as_ref()
            .is_some_and(|email| email.eq_ignore_ascii_case(&row.info.email))
    {
        return;
    }
    let owner = row.owner.get_or_insert_with(|| Owner {
        user_id: user.clone(),
        workspace_id: verified.workspace_id.clone(),
        confirmed_at,
    });
    if owner.user_id == *user && owner.workspace_id.is_none() && verified.workspace_id.is_some() {
        owner.workspace_id = verified.workspace_id.clone();
        owner.confirmed_at = confirmed_at;
    }
}

// Migrate legacy encrypted records in memory. Do not write until the user
// performs a normal save. Never pick the latest of two conflicting identities.
pub fn migrate(row: &mut Account) {
    if row.owner.is_some() {
        return;
    }
    let mut observations = row
        .link
        .iter()
        .filter(|link| link.email.eq_ignore_ascii_case(&row.info.email))
        .map(|link| &link.observation)
        .chain(row.desktop.iter())
        .filter(|obs| {
            obs.user_id.is_some()
                && obs.online_verified_at.is_some()
                && obs
                    .email
                    .as_ref()
                    .is_some_and(|email| email.eq_ignore_ascii_case(&row.info.email))
                && !matches!(obs.state, ConnectionState::IdentityMismatch)
        });
    let Some(first) = observations.next() else {
        return;
    };
    if observations.any(|other| {
        first.user_id != other.user_id
            || (first.workspace_id.is_some()
                && other.workspace_id.is_some()
                && first.workspace_id != other.workspace_id)
    }) {
        return;
    }
    row.owner = Some(Owner {
        user_id: first.user_id.clone().unwrap(),
        workspace_id: first.workspace_id.clone(),
        confirmed_at: first.online_verified_at.unwrap(),
    });
}
