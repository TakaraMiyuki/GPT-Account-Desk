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

// Only an explicit replacement login may move a pinned account between a
// personal and a team workspace. Never use this in polling or cached switches.
// The caller operates on a copy of the book and commits only after validation.
pub fn reconcile_login(
    rows: &mut [Account],
    id: Uuid,
    verified: &Observation,
) -> Result<bool, &'static str> {
    let user = verified.user_id.as_deref();
    let workspace = verified.workspace_id.as_deref();
    let Err(conflict) = validate(rows, id, user, workspace) else {
        return Ok(false);
    };
    let row = rows.iter().find(|a| a.info.id == id).ok_or(conflict)?;
    let (Some(user), Some(workspace), Some(at)) = (user, workspace, verified.online_verified_at)
    else {
        return Err(conflict);
    };
    if user.is_empty()
        || workspace.is_empty()
        || verified.identity_unverified
        || !matches!(verified.state, ConnectionState::Connected)
        || !verified
            .email
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(&row.info.email))
        || rows.iter().any(|a| {
            a.info.id != id
                && (a.info.email.eq_ignore_ascii_case(&row.info.email)
                    || a.owner.as_ref().is_some_and(|x| x.user_id == user))
        })
    {
        return Err(conflict);
    }
    let owner = row.owner.as_ref().ok_or(conflict)?;
    let old = owner.workspace_id.as_deref().ok_or(conflict)?;
    if owner.user_id != user || old == workspace || at < owner.confirmed_at {
        return Err(conflict);
    }
    let mut old_team = false;
    let mut old_personal = false;
    let personal = |plan: Option<&str>| {
        matches!(
            plan,
            Some(
                "free"
                    | "plus"
                    | "go"
                    | "pro"
                    | "prolite"
                    | "promax"
                    | "pro100"
                    | "pro200"
                    | "pro500"
            )
        )
    };
    for prior in row
        .desktop
        .iter()
        .chain(row.link.iter().map(|l| &l.observation))
    {
        if prior.user_id.as_deref() != Some(user)
            || prior.workspace_id.as_deref() != Some(old)
            || prior.online_verified_at.is_some_and(|checked| checked > at)
            || !prior
                .email
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(&row.info.email))
        {
            return Err(conflict);
        }
        old_team |= crate::model::team_plan(prior.plan.as_deref());
        old_personal |= personal(prior.plan.as_deref());
    }
    if old_team == old_personal
        || !(old_team && personal(verified.plan.as_deref())
            || old_personal && crate::model::team_plan(verified.plan.as_deref()))
    {
        return Err(conflict);
    }
    if row.link.is_some() {
        return Err("旧版关联仍绑定原工作区。请先在账号详情中清理旧关联，再授权新工作区。");
    }
    let row = rows.iter_mut().find(|a| a.info.id == id).ok_or(conflict)?;
    retain_usage_windows(row);
    row.desktop = None;
    row.owner = Some(Owner {
        user_id: user.into(),
        workspace_id: Some(workspace.into()),
        confirmed_at: at,
    });
    Ok(true)
}

pub fn pin(row: &mut Account, verified: &Observation) {
    let (Some(user), Some(confirmed_at)) = (&verified.user_id, verified.online_verified_at) else {
        return;
    };
    if verified.identity_unverified
        || !matches!(verified.state, ConnectionState::Connected)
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
    if owner.user_id == *user && owner.workspace_id == verified.workspace_id {
        if let Some(pair) = crate::usage::reset_pair(verified) {
            if !row.desktop_windows.contains(&pair) {
                row.desktop_windows.push(pair);
            }
        } else if let Some(week) = crate::usage::weekly_reading(verified) {
            if !row.desktop_weeks.contains(&week) {
                row.desktop_weeks.push(week);
            }
        }
    }
}

// Older clients used the rolling chart as the only record of managed reset
// pairs. Preserve its remaining evidence before the next refresh prunes it.
pub fn retain_usage_windows(row: &mut Account) {
    let (Some(link), Some(owner)) = (&row.link, &row.owner) else {
        return;
    };
    let obs = &link.observation;
    if link.pending_disconnect.is_some()
        || !link.email.eq_ignore_ascii_case(&row.info.email)
        || obs.identity_unverified
        || matches!(obs.state, ConnectionState::IdentityMismatch)
        || obs.user_id.as_ref() != Some(&owner.user_id)
        || obs.workspace_id != owner.workspace_id
    {
        return;
    }
    row.desktop_windows
        .extend(link.quota_history.iter().filter_map(|s| Some((s.2?, s.4?))));
    row.desktop_windows.extend(crate::usage::reset_pair(obs));
    row.desktop_windows.sort_unstable();
    row.desktop_windows.dedup();
    row.desktop_weeks.extend(crate::usage::weekly_reading(obs));
    row.desktop_weeks.sort_unstable();
    row.desktop_weeks.dedup();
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
                && !obs.identity_unverified
                && obs
                    .email
                    .as_ref()
                    .is_some_and(|email| email.eq_ignore_ascii_case(&row.info.email))
                && !matches!(obs.state, ConnectionState::IdentityMismatch)
        });
    let Some(mut best) = observations.next() else {
        return;
    };
    for other in observations {
        if best.user_id != other.user_id
            || (best.workspace_id.is_some()
                && other.workspace_id.is_some()
                && best.workspace_id != other.workspace_id)
        {
            return;
        }
        // The older CLI may have omitted the workspace in just one source.
        // Keep the confirmed scope together with its own verification time.
        if best.workspace_id.is_none() && other.workspace_id.is_some() {
            best = other;
        }
    }
    row.owner = Some(Owner {
        user_id: best.user_id.clone().unwrap(),
        workspace_id: best.workspace_id.clone(),
        confirmed_at: best.online_verified_at.unwrap(),
    });
}

#[test]
fn legacy_profiles_keep_the_verified_scope_and_reject_conflicts() {
    use serde_json::json;
    let (mut rows, _) =
        crate::import::plan("one@example.com----example----", &[], &Default::default()).unwrap();
    let row = &mut rows[0];
    let email = &row.info.email;
    row.link = Some(serde_json::from_value(json!({
        "profile":Uuid::new_v4(),"email":email,
        "observation":{"state":"connected","email":email,"checkedAt":20,"onlineVerifiedAt":20,"userId":"first"}
    })).unwrap());
    row.desktop = Some(
        serde_json::from_value(json!({
            "state":"connected","email":email,"checkedAt":10,"onlineVerifiedAt":10,
            "userId":"first","workspaceId":"one"
        }))
        .unwrap(),
    );
    migrate(row);
    let owner = row.owner.take().unwrap();
    assert_eq!(owner.workspace_id.as_deref(), Some("one"));
    assert_eq!(owner.confirmed_at, 10);
    row.link.as_mut().unwrap().observation.workspace_id = Some("two".into());
    migrate(row);
    assert!(row.owner.is_none());
    row.link.as_mut().unwrap().observation.workspace_id = None;
    row.desktop.as_mut().unwrap().user_id = Some("second".into());
    migrate(row);
    assert!(row.owner.is_none());
}
