//! Restore the link between a personal UUID and its own team record.
//! The server ID, manager, payload and ledger stay unchanged.
use super::*;
use crate::model::Book;

const RESCAN: &str = "账号或团队状态已变化，未合并任何记录。请重新扫描。";
const BUSY: &str = "账号任务或用量扫描正在进行，请稍后再合并。";

fn eligible_device(s: &Local) -> bool {
    s.protocol >= 2
        && s.owned.is_some()
        && !s.external()
        && s.end().is_none()
        && s.parked.is_none()
        && !s.leaving
        && !s.leave_requested
}

fn key(a: &Account) -> String {
    a.info.email.trim().to_lowercase()
}

// Only explicitly listed differences may be resolved in a batch. Any new
// business field must still compare equal unless added here deliberately.
type Differences = std::result::Result<Vec<&'static str>, &'static str>;

fn compare(s: &Local, a: &Account, remote: &Portable) -> Differences {
    let id = a.info.id;
    let team = remote.info.id;
    let group = s.group(remote);
    if !eligible_device(s) {
        return Err("当前设备需走认领审批");
    }
    if s.held.contains(&team)
        || a.pending_disconnect().is_some()
        || s.intents.contains_key(&group)
        || s.alternatives.contains_key(&team)
        || s.claims[&group]["pending"]
            .as_array()
            .is_some_and(|p| !p.is_empty())
        || !s
            .owned
            .as_ref()
            .is_some_and(|owned| owned.contains_key(&id))
        || s.saved.contains_key(&id)
        || s.saved.contains_key(&team)
        || [id, team].iter().any(|k| {
            s.publishing.contains_key(k)
                || s.receiving.contains(k)
                || s.private_collisions.contains(k)
        })
    {
        return Err("有认领、换绑或同步冲突待处理");
    }
    if a.password != remote.password || a.totp != remote.totp {
        return Err("登录资料不同");
    }
    if s.wire.get(&team) != Some(&id)
        || s.base.contains_key(&id)
        || s.wire.contains_key(&id)
        || s.wire.values().filter(|v| **v == id).count() != 1
    {
        return Err("原始标识不同，请核对账号来源");
    }
    if !crate::model::validate_email(&a.info.email)
        || !a.info.email.eq_ignore_ascii_case(&remote.info.email)
    {
        return Err("邮箱不同");
    }
    if a.info
        .tags
        .iter()
        .chain(&remote.info.tags)
        .any(|tag| tag == "同步冲突")
    {
        return Err("旧版冲突副本");
    }
    let peer = remote.materialize();
    let mut changes = Vec::new();
    if a.archived_at.is_some() != peer.archived_at.is_some() {
        changes.push("archive");
    } else if a.archive_reason != peer.archive_reason {
        changes.push("archiveReason");
    }
    let mut mine = a.info.clone();
    let theirs = &peer.info;
    if mine.number != theirs.number {
        changes.push("number");
        mine.number.clone_from(&theirs.number);
    }
    if mine.availability != theirs.availability {
        changes.push("availability");
    }
    if mine.review_confirmed != theirs.review_confirmed {
        changes.push("review");
    }
    if mine.freeze_until != theirs.freeze_until {
        changes.push("freezeUntil");
    }
    if mine.unavailable_since != theirs.unavailable_since {
        changes.push("unavailableSince");
    }
    if mine.plan != theirs.plan {
        changes.push("plan");
    }
    if mine.subscription_purchase_date != theirs.subscription_purchase_date
        || mine.subscription_purchase_time != theirs.subscription_purchase_time
    {
        changes.push("purchase");
    }
    if mine.notes != theirs.notes {
        changes.push("notes");
    }
    if mine.tags != theirs.tags {
        changes.push("tags");
    }

    mine.availability = theirs.availability;
    mine.review_confirmed = theirs.review_confirmed;
    mine.freeze_until = theirs.freeze_until;
    mine.unavailable_since = theirs.unavailable_since;
    mine.plan = theirs.plan;
    mine.subscription_purchase_date
        .clone_from(&theirs.subscription_purchase_date);
    mine.subscription_purchase_time
        .clone_from(&theirs.subscription_purchase_time);
    mine.notes.clone_from(&theirs.notes);
    mine.tags.clone_from(&theirs.tags);
    mine.id = team;
    mine.updated_at = theirs.updated_at;
    mine.verified_at = theirs.verified_at;
    mine.tracked_quota = None;
    mine.team_archive = theirs.team_archive.clone();
    mine.team_subscription = None;
    mine.team_fingerprint = None;
    if !matches!((digest(&mine),digest(theirs)),(Ok(left),Ok(right)) if left==right) {
        return Err("改绑、二次验证方式或其他身份资料不同");
    }
    Ok(changes)
}

fn attach(s: &mut Local, a: &mut Account, mut remote: Portable) -> Portable {
    let id = a.info.id;
    s.saved.insert(id, a.clone());
    s.wire.remove(&remote.info.id);
    remote.info.id = id;
    let peer = remote.materialize();
    let tracked = a.info.tracked_quota.take();
    a.info = peer.info;
    a.info.tracked_quota = tracked;
    a.archived_at = peer.archived_at;
    a.archive_reason = peer.archive_reason;
    if a.fingerprint.is_none() {
        a.fingerprint = peer.fingerprint;
    }
    remote
}

// The temporary UUID has never existed on disk. Never attach a different
// server identity just because its email or display number matches.
pub(super) fn reattach(
    s: &mut Local,
    book: &mut Book,
    merged: &mut Rows,
    conflicts: &Rows,
) -> Result<bool> {
    if !eligible_device(s) || s.wire.is_empty() || s.version != 0 || !s.base.is_empty() {
        return Ok(false);
    }
    let mut local_count = BTreeMap::new();
    let mut remote_count = BTreeMap::new();
    for a in &book.accounts {
        *local_count.entry(key(a)).or_insert(0usize) += 1;
    }
    for r in merged.values() {
        *remote_count
            .entry(r.info.email.trim().to_lowercase())
            .or_insert(0usize) += 1;
    }
    let present: HashSet<_> = book.accounts.iter().map(|a| a.info.id).collect();
    let incoming: BTreeMap<_, _> = s
        .wire
        .iter()
        .filter(|(team, _)| {
            !present.contains(team) && !s.base.contains_key(team) && !conflicts.contains_key(team)
        })
        .map(|(team, id)| (*id, *team))
        .collect();
    let mut changed = false;
    for a in &mut book.accounts {
        let id = a.info.id;
        let Some(team) = incoming.get(&id) else {
            continue;
        };
        let Some(remote) = merged.get(team) else {
            continue;
        };
        let email = key(a);
        if merged.contains_key(&id)
            || local_count.get(&email) != Some(&1)
            || remote_count.get(&email) != Some(&1)
            || !compare(s, a, remote).is_ok_and(|changes| changes.is_empty())
        {
            continue;
        }
        let r = merged.remove(team).ok_or(BAD)?;
        merged.insert(id, attach(s, a, r));
        changed = true;
    }
    Ok(changed)
}

fn has_device_data(state: &AppState, book: &Book, team: &Account, usage: &HashSet<Uuid>) -> bool {
    let id = team.info.id;
    protected(team)
        || team.info.tracked_quota.is_some()
        || !team.fingerprint_history.is_empty()
        || book.account_identity.contains_key(&id)
        || book.account_egress.contains_key(&id)
        || book.history.get(&id).is_some_and(|h| !h.is_empty())
        || book.last_desktop == Some(id)
        || book
            .usage_sources
            .iter()
            .any(|source| source.account_id == Some(id))
        || usage.contains(&id)
        || crate::quick_switch::has_local_files(state, id)
}

struct Approved {
    team: Uuid,
    version: String,
    needs_consent: bool,
}

fn review(
    state: &AppState,
    v: &Vault,
    s: &Local,
    g: u64,
) -> Result<(Vec<Value>, BTreeMap<Uuid, Approved>, HashSet<Uuid>)> {
    let (k, file) = v.ledger_store(&state.path)?;
    let mut usage = crate::usage::Ledger::load(&k, &file)?.assigned_accounts();
    if let Some(cache) = state.usage_cache.lock().map_err(|_| BUSY)?.as_ref() {
        if let Some(activity) = cache.activity(g) {
            usage.extend(activity.into_keys())
        }
        if let Some(ledger) = cache.ledger(g) {
            usage.extend(ledger.assigned_accounts())
        }
    }
    let mut counts = BTreeMap::<String, usize>::new();
    for r in s.base.values() {
        *counts
            .entry(r.info.email.trim().to_lowercase())
            .or_default() += 1
    }
    let mut groups = BTreeMap::<String, (Vec<&Account>, Vec<&Account>)>::new();
    for a in &v.book.accounts {
        let pair = groups.entry(key(a)).or_default();
        if s.shared(&a.info.id) {
            pair.1.push(a)
        } else {
            pair.0.push(a)
        }
    }
    let mut list = vec![];
    let mut approved = BTreeMap::new();
    let current = std::cell::OnceCell::new();
    for (email, (local, team)) in groups {
        if local.is_empty() || team.is_empty() {
            continue;
        }
        for a in &local {
            let id = a.info.id;
            let t = team[0];
            let tid = t.info.id;
            let remote = s.base.get(&tid).ok_or(BAD)?;
            let comparison =
                if local.len() != 1 || team.len() != 1 || counts.get(&email) != Some(&1) {
                    Err("存在多条同名记录")
                } else if !s.portable(t, Some(remote)).same(remote)
                    || t.archived_at != remote.materialize().archived_at
                    || t.archive_reason != remote.materialize().archive_reason
                {
                    Err("团队记录有尚未同步的改动")
                } else if has_device_data(state, &v.book, t, &usage)
                    || s.owned
                        .as_ref()
                        .is_some_and(|owned| owned.contains_key(&tid))
                    || s.pending.contains_key(&tid)
                {
                    Err("团队副本另有本机授权、配置或用量")
                } else if t.info.availability.blocked() && a.link.is_some() {
                    Err("团队状态会断开本机 CLI，请先核对授权")
                } else if t.info.availability == crate::model::Availability::Frozen
                    && (crate::quick_switch::has_local_files(state, id)
                        || current
                            .get_or_init(crate::desktop_monitor::current_email)
                            .as_ref()
                            .is_some_and(|mail| mail.eq_ignore_ascii_case(&a.info.email)))
                {
                    Err("团队冻结会清理本机授权，请先核对")
                } else {
                    compare(s, a, remote)
                };
            let (reason, changes) = match comparison {
                Ok(changes) => (None, changes),
                Err(message) => (Some(message), Vec::new()),
            };
            let version = if reason.is_none() {
                let token = HEXLOWER.encode(&digest(&(
                    s.book,
                    s.device,
                    id,
                    tid,
                    v.edit_version(a)?,
                    v.edit_version(t)?,
                    a.archived_at,
                    &a.archive_reason,
                    t.archived_at,
                    &t.archive_reason,
                    s.manager(remote),
                    &changes,
                ))?);
                approved.insert(
                    id,
                    Approved {
                        team: tid,
                        version: token.clone(),
                        needs_consent: !changes.is_empty(),
                    },
                );
                Some(token)
            } else {
                None
            };
            list.push(json!({"id":id,"number":a.info.number,"email":a.info.email,
                "teamNumbers":team.iter().map(|t|&t.info.number).collect::<Vec<_>>(),
                "archived":a.archived_at.is_some(),"linked":protected(a)||crate::quick_switch::has_local_files(state,id),
                "reason":reason,"version":version,"changes":changes,
                "localState":a.info.availability,"teamState":t.info.availability,
                "localPlan":a.info.plan,"teamPlan":t.info.plan,"teamArchived":t.archived_at.is_some()
            }));
        }
    }
    Ok((list, approved, usage))
}

// Called under state.devices. Both the preview and confirmation read the
// live vault. No RPC, auth-file move, ledger rewrite or new team claim.
pub(super) fn run(
    state: &AppState,
    g: u64,
    selection: Option<(&BTreeMap<Uuid, String>, bool)>,
) -> Result<Value> {
    let _scan = state.usage_scan.try_lock().map_err(|_| BUSY)?;
    let _desktop = if selection.is_some() {
        Some(state.desktop_job.try_lock().map_err(|_| BUSY)?)
    } else {
        None
    };
    unlocked(state, g, |v| {
        let s = load(v, &state.path)?.ok_or("请先连接团队空间。")?;
        if s.parked.is_some() || s.external() || s.leaving || s.leave_requested {
            return Err("设备访问受限，暂时无法核对。".into());
        }
        let (list, allowed, _) = review(state, v, &s, g)?;
        let Some((selected, use_team)) = selection else {
            return Ok(json!({"duplicates":list}));
        };
        if selected.is_empty() || !eligible_device(&s) {
            return Err(RESCAN.into());
        }
        let mut guards = Vec::new();
        let mut removed = HashSet::new();
        for (id, token) in selected {
            let item = allowed.get(id).ok_or(RESCAN)?;
            if item.needs_consent && !use_team {
                return Err("存在资料差异，请明确选择采用团队资料。".into());
            }
            let team = item.team;
            if &item.version != token || !removed.insert(team) {
                return Err(RESCAN.into());
            }
            for key in [*id, team] {
                guards.push(
                    state
                        .codex_jobs
                        .start(crate::CodexJob::Remove(key))
                        .map_err(|_| BUSY)?,
                );
            }
        }
        let linked = selected.keys().map(|id| (*id, allowed[id].team)).collect();
        commit(state, v, s, linked, BTreeMap::new())?;
        Ok(json!({"merged":selected.len()}))
    })
}

fn commit(
    state: &AppState,
    v: &mut Vault,
    mut s: Local,
    linked: BTreeMap<Uuid, Uuid>,
    hidden: BTreeMap<Uuid, Uuid>,
) -> Result<()> {
    let removed: HashSet<_> = linked.values().copied().collect();
    let mut previous = s.clone();
    let mut book = v.book.clone();

    book.accounts.retain(|a| {
        let id = a.info.id;
        if let Some(team) = hidden.get(&id) {
            let wire = *s.wire.get(team).unwrap_or(team);
            s.saved_targets.insert(id, wire);
            s.intents
                .retain(|_, intent| intent.id != id || !intent.draft);
            s.private_collisions.remove(&id);
            s.owned
                .get_or_insert_with(BTreeMap::new)
                .insert(id, a.info.number.clone());
            s.saved.insert(id, a.clone());
            return false;
        }
        !removed.contains(&id)
    });
    for a in &mut book.accounts {
        let id = a.info.id;
        if !linked.contains_key(&id) {
            continue;
        }
        let tid = linked[&id];
        let remote = s.base.remove(&tid).ok_or(RESCAN)?;
        let mapped = attach(&mut s, a, remote);
        if s.base.insert(id, mapped).is_some() {
            return Err(RESCAN.into());
        }
        if let Some(ids) = book.settings.auto_refresh_accounts.as_mut() {
            if ids.remove(&tid) {
                ids.insert(id);
            }
        }
    }
    // The remapping must leave every wire record byte-for-byte identical.
    if digest(&previous.on_wire(&previous.base)?)? != digest(&s.on_wire(&s.base)?)? {
        return Err(RESCAN.into());
    }
    previous.journal = Some((digest(&book.accounts)?, Box::new(s.clone())));
    store(v, &state.path, &previous)?;
    v.commit(&state.path, book)?;
    // load() also resolves the journal if compacting the cache fails.
    let _ = store(v, &state.path, &s);

    Ok(())
}

#[derive(Deserialize)]
pub struct Choice {
    team: Uuid,
    version: String,
    #[serde(rename = "teamVersion")]
    team_version: String,
}

// One selection, one vault commit. Original identities can be reattached;
// independent personal copies stay recoverable without moving their login.
pub(super) fn adopt(
    state: &AppState,
    g: u64,
    selection: &BTreeMap<Uuid, Choice>,
    reviewed: bool,
) -> Result<Value> {
    let _scan = state.usage_scan.try_lock().map_err(|_| BUSY)?;
    let _desktop = state.desktop_job.try_lock().map_err(|_| BUSY)?;
    unlocked(state, g, |v| {
        let s = load(v, &state.path)?.ok_or(RESCAN)?;
        if !eligible_device(&s) {
            return Err(RESCAN.into());
        }
        let (list, allowed, usage) = review(state, v, &s, g)?;
        let mut linked = BTreeMap::new();
        let mut hidden = BTreeMap::new();
        let mut skipped = BTreeMap::new();
        let mut guards = Vec::new();
        let mut used = HashSet::new();
        for (&id, choice) in selection {
            let tid = choice.team;
            let check = || -> Result<bool> {
                let a = crate::get_account(&v.book.accounts, id)?;
                let team = crate::get_account(&v.book.accounts, tid)?;
                if s.shared(&id) || !s.shared(&tid) {
                    return Err("团队成员关系已变化，请重新检查当前对应关系。".into());
                }
                if key(a) != key(team) && !(reviewed && s.wire.get(&tid) == Some(&id)) {
                    return Err("两边邮箱不再匹配，请重新检查并选择团队记录。".into());
                }
                if !reviewed && used.contains(&tid) {
                    return Err("本批已有相同邮箱，请确认是否继续沿用同一条团队记录。".into());
                }
                if v.check_edit_version(a, Some(&choice.version)).is_err() {
                    return Err("本机资料已变化，请核对后重试。".into());
                }
                if v.check_edit_version(team, Some(&choice.team_version))
                    .is_err()
                {
                    return Err("团队资料已变化，请核对最新团队记录后重试。".into());
                }
                if allowed.get(&id).is_some_and(|item| item.team == tid) {
                    return Ok(true);
                }
                let r = s.base.get(&tid).ok_or(CHANGED)?;
                let group = s.group(r);
                if s.held.contains(&tid) {
                    return Err(
                        "团队已换绑。请在账号枢纽打开团队账号详情，核对新邮箱并确认换绑。".into(),
                    );
                }
                if s.publishing.contains_key(&id) || s.receiving.contains(&id) {
                    return Err("上次同步还没有确认结果，请刷新团队记录。".into());
                }
                if s.saved.contains_key(&id) || s.base.contains_key(&id) {
                    return Err("此记录仍有未恢复的个人资料，请刷新团队记录。".into());
                }
                if s.submitted(&group) || s.intents.values().any(|i| i.id == id && !i.draft) {
                    return Err("本机已提交认领，请打开认领清单完成或撤回申请。".into());
                }
                if a.pending_disconnect().is_some() {
                    return Err("断开授权正在进行，请在账号枢纽完成断开后重试。".into());
                }
                if reviewed {
                    // The operator chose the existing team row, even if local
                    // credentials or ownership differ. Park the complete private
                    // row, never graft its login onto a different team identity.
                    return Ok(false);
                }
                if s.intents.get(&group).is_some_and(|i| i.id != id) {
                    return Err("另一条同邮箱记录正在认领。".into());
                }
                if !a.info.email.eq_ignore_ascii_case(&r.info.email)
                    || s.base.values().filter(|peer| same_email(peer, r)).count() != 1
                {
                    return Err("团队有多条同名记录，请指定要沿用的团队账号。".into());
                }
                if has_device_data(state, &v.book, a, &usage)
                    || s.pending.contains_key(&id)
                    || a.pending_disconnect().is_some()
                {
                    let reason = list
                        .iter()
                        .find(|row| row["id"] == json!(id))
                        .and_then(|row| row["reason"].as_str())
                        .unwrap_or("本机另有登录或用量");
                    return Err(format!(
                        "{reason}。可按团队资料同步并保留个人副本，或逐项核对。"
                    ));
                }
                Ok(false)
            };
            let attach = match check() {
                Ok(value) => value,
                Err(reason) => {
                    skipped.insert(id, reason);
                    continue;
                }
            };
            let Ok(local_guard) = state.codex_jobs.start(crate::CodexJob::Remove(id)) else {
                skipped.insert(id, BUSY.to_string());
                continue;
            };
            if !used.contains(&tid) {
                let Ok(team_guard) = state.codex_jobs.start(crate::CodexJob::Remove(tid)) else {
                    skipped.insert(id, BUSY.to_string());
                    continue;
                };
                guards.push(team_guard);
                used.insert(tid);
            }
            guards.push(local_guard);
            if attach {
                linked.insert(id, tid);
            } else {
                hidden.insert(id, tid);
            }
        }
        let count = linked.len() + hidden.len();
        let parked = hidden.keys().copied().collect::<Vec<_>>();
        if count > 0 {
            commit(state, v, s, linked, hidden)?;
        }
        Ok(json!({"merged":count,"skipped":skipped,"parked":parked}))
    })
}

// Derive current matches from the encrypted pairing. This also explains
// older merges for which no per-attempt receipt was recorded.
pub(super) fn personal_copies(s: &Local) -> Vec<Value> {
    let inverse: BTreeMap<_, _> = s
        .base
        .keys()
        .map(|id| (*s.wire.get(id).unwrap_or(id), *id))
        .collect();
    s.saved
        .iter()
        .filter_map(|(id, a)| {
            let tid = if s.shared(id) {
                *id
            } else if let Some(wire) = s.saved_targets.get(id) {
                *inverse.get(wire)?
            } else {
                let mut matches = s
                    .base
                    .values()
                    .filter(|r| a.info.email.eq_ignore_ascii_case(&r.info.email));
                let only = matches.next()?;
                if matches.next().is_some() {
                    return None;
                }
                only.info.id
            };
            if !s.shared(&tid) {
                return None;
            }
            Some(json!({"id":id,"number":a.info.number,"email":a.info.email,"team":tid}))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{subscription_account, test_local};
    use super::*;

    fn fixture(n: usize) -> (Local, Book) {
        let mut s = test_local();
        s.protocol = 2;
        let mut book = Book::default();
        for i in 0..n {
            let mut a = subscription_account();
            let id = a.info.id;
            a.info.number = format!("GPT-{i:03}");
            a.info.email = format!("test{i}@example.com");
            let obs = a.desktop.as_mut().unwrap();
            obs.email = Some(a.info.email.clone());
            obs.user_id = Some(format!("fixture-user-{i}"));
            let obs = obs.clone();
            crate::ownership::pin(&mut a, &obs);
            let mut remote = s.portable(&a, None);
            let tid = Uuid::new_v4();
            remote.info.id = tid;
            s.wire.insert(tid, id);
            book.accounts.push(a);
            book.accounts.push(remote.materialize());
            s.base.insert(tid, remote);
        }
        remember_local(&mut s, &book.accounts);
        (s, book)
    }

    #[test]
    fn only_exact_pinned_workspace_can_disambiguate_desktop() {
        let (_, mut book) = fixture(1);
        let a = &book.accounts[0];
        let local = a.info.id;
        let mut id = crate::codex::Identity {
            email: a.info.email.clone(),
            user_id: a.desktop.as_ref().unwrap().user_id.clone(),
            workspace_id: Some("private-workspace".into()),
            plan: None,
        };
        book.accounts.reverse();
        assert_eq!(
            crate::desktop_account(&book.accounts, &id)
                .unwrap()
                .unwrap()
                .info
                .id,
            local
        );
        id.workspace_id = Some("wrong".into());
        assert!(crate::desktop_account(&book.accounts, &id).is_err());
        id.workspace_id = Some("private-workspace".into());
        book.accounts[0].owner = book.accounts[1].owner.clone();
        assert!(crate::desktop_account(&book.accounts, &id).is_err());
        book.accounts[0].owner = None;
        book.accounts[1].archived_at = Some(101);
        assert!(crate::desktop_account(&book.accounts, &id).is_err());
        book.accounts[1].owner = None;
        assert!(crate::desktop_account(&book.accounts, &id).is_err());
    }

    #[test]
    fn rejoin_attaches_only_new_identical_originals() {
        let (mut s, mut book) = fixture(5);
        s.version = 0;
        let mut remote = std::mem::take(&mut s.base);
        let original = digest(&s.on_wire(&remote).unwrap()).unwrap();
        let id = book.accounts[0].info.id;
        book.accounts.retain(|a| !remote.contains_key(&a.info.id));
        book.accounts[1].info.notes = "pending change".into();
        book.accounts[2].archived_at = Some(42);
        book.accounts[3].totp = Secret::new("changed".into());
        book.accounts[4].info.number = "local".into();
        assert!(reattach(&mut s, &mut book, &mut remote, &Rows::new()).unwrap());
        assert_eq!(s.saved.len(), 1);
        assert!(remote.contains_key(&id));
        assert_eq!(digest(&s.on_wire(&remote).unwrap()).unwrap(), original);
        assert!(!reattach(&mut s, &mut book, &mut remote, &Rows::new()).unwrap());
        assert!(book.accounts[0].desktop.is_some());
        s.base = remote;
        assert_eq!(personal_book(&s, &book).accounts.len(), 5);
    }

    #[test]
    fn pairing_commit_reuses_the_original_and_replays_without_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let (mut s, mut book) = fixture(2);
        let id = book.accounts[0].info.id;
        s.version = 0;
        let remote = std::mem::take(&mut s.base);
        book.accounts.retain(|a| !remote.contains_key(&a.info.id));
        book.accounts[1].info.notes = "private-only".into();
        let mut vault = Vault::new("qa-only-pair").unwrap();
        vault.commit(&state.path, book).unwrap();
        store(&vault, &state.path, &s).unwrap();
        let expected = digest(&s.on_wire(&remote).unwrap()).unwrap();
        apply(
            &mut vault,
            &state,
            &mut s,
            SyncResult {
                merged: remote,
                local: Rows::new(),
                hidden: HashSet::new(),
                version: 10,
                conflicts: Rows::new(),
            },
        )
        .unwrap();
        let mut loaded = load(&vault, &state.path).unwrap().unwrap();
        assert!(loaded.shared(&id));
        assert_eq!(vault.book.accounts.len(), 3);
        assert_eq!(
            digest(&loaded.on_wire(&loaded.base).unwrap()).unwrap(),
            expected
        );
        let next = SyncResult {
            merged: loaded.base.clone(),
            local: loaded.base.clone(),
            hidden: HashSet::new(),
            version: 10,
            conflicts: Rows::new(),
        };
        apply(&mut vault, &state, &mut loaded, next).unwrap();
        assert_eq!(vault.book.accounts.len(), 3);
        assert_eq!(personal_book(&loaded, &vault.book).accounts.len(), 2);
        assert!(crate::get_account(&vault.book.accounts, id)
            .unwrap()
            .owner
            .is_some());
    }

    #[test]
    fn changes_do_not_override_identity_conflicts() {
        let (s, mut book) = fixture(1);
        let r = &s.base[&book.accounts[1].info.id];
        let a = &mut book.accounts[0];
        a.info.notes = "local".into();
        a.info.unavailable_since = Some(100);
        assert_eq!(
            compare(&s, a, r).unwrap(),
            vec!["unavailableSince", "notes"]
        );
        a.info.previous_email = "other@example.com".into();
        assert!(compare(&s, a, r).is_err());
        a.info.previous_email.clear();
        a.totp = Secret::new("changed".into());
        assert!(compare(&s, a, r).is_err());
    }

    #[test]
    fn team_status_cannot_revoke_existing_logins() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let (mut s, mut book) = fixture(2);
        for pair in book.accounts.chunks_exact_mut(2) {
            let r = s.base.get_mut(&pair[1].info.id).unwrap();
            r.info.availability = crate::model::Availability::Frozen;
            pair[1] = r.materialize();
        }
        book.accounts[0].link = Some(crate::model::Link {
            profile: Uuid::new_v4(),
            email: book.accounts[0].info.email.clone(),
            observation: book.accounts[0].desktop.clone().unwrap(),
            pending_disconnect: None,
            usage: None,
            quota_history: vec![],
        });
        let saved = state.path.with_file_name("desktop-local");
        std::fs::create_dir_all(&saved).unwrap();
        let cache = saved.join(format!("{}.dpapi", book.accounts[2].info.id));
        std::fs::write(&cache, b"mock-only").unwrap();
        let mut vault = Vault::new("qa-only-status").unwrap();
        vault.commit(&state.path, book).unwrap();
        let (rows, allowed, _) = review(&state, &vault, &s, 0).unwrap();
        assert!(allowed.is_empty());
        assert!(rows[0]["reason"].as_str().unwrap().contains("CLI"));
        assert!(rows[1]["reason"].as_str().unwrap().contains("清理本机授权"));
    }

    #[test]
    fn mixed_selection_keeps_numbers_and_skips_only_unsafe_copies() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let (mut s, mut book) = fixture(4);
        book.accounts[0].info.number = "personal".into();
        remember_local(&mut s, &book.accounts);
        for i in [2, 4] {
            s.wire.remove(&book.accounts[i + 1].info.id);
        }
        book.accounts[2].desktop = None;
        book.accounts[2].owner = None;
        let id = |i: usize| book.accounts[i].info.id;
        let ids = [id(0), id(2), id(4), id(6)];
        let mut vault = Vault::new("qa-only-batch").unwrap();
        let selection = (0..8)
            .step_by(2)
            .map(|i| {
                (
                    id(i),
                    Choice {
                        team: id(i + 1),
                        version: if i == 6 {
                            "stale".into()
                        } else {
                            vault.edit_version(&book.accounts[i]).unwrap()
                        },
                        team_version: vault.edit_version(&book.accounts[i + 1]).unwrap(),
                    },
                )
            })
            .collect();
        let before = digest(&s.on_wire(&s.base).unwrap()).unwrap();
        vault.commit(&state.path, book).unwrap();
        store(&vault, &state.path, &s).unwrap();
        let g = {
            let mut inner = state.guard().unwrap();
            inner.current = Some(vault);
            inner.generation
        };
        let reply = adopt(&state, g, &selection, false).unwrap();
        assert_eq!(reply["merged"], 2, "{reply}");
        assert!(reply["skipped"][ids[2].to_string()].is_string());
        assert!(reply["skipped"][ids[3].to_string()].is_string());
        let resolved = adopt(&state, g, &selection, true).unwrap();
        assert_eq!(resolved["merged"], 1, "{resolved}");
        assert_eq!(resolved["parked"], json!([ids[2]]));
        unlocked(&state, g, |v| {
            let s = load(v, &state.path)?.unwrap();
            assert_eq!(digest(&s.on_wire(&s.base)?)?, before);
            let attached = crate::get_account(&v.book.accounts, ids[0])?;
            assert!(attached.desktop.is_some());
            assert_eq!(attached.info.number, "GPT-000");
            assert!(crate::get_account(&v.book.accounts, ids[1]).is_err());
            let personal = personal_book(&s, &v.book);
            assert_eq!(personal.accounts.len(), 4);
            assert!(crate::get_account(&personal.accounts, ids[2])?
                .desktop
                .is_some());
            assert!(crate::get_account(&v.book.accounts, ids[2]).is_err());
            assert_eq!(personal_copies(&s).len(), 3);
            assert_eq!(
                crate::get_account(&personal.accounts, ids[0])?.info.number,
                "personal"
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn explicit_team_choice_follows_wire_and_restores_the_original_email() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let (s, mut book) = fixture(1);
        let id = book.accounts[0].info.id;
        let tid = book.accounts[1].info.id;
        book.accounts[0].info.email = "old-address@example.com".into();
        let mut v = Vault::new("only-fixture-data").unwrap();
        let choice = BTreeMap::from([(
            id,
            Choice {
                team: tid,
                version: v.edit_version(&book.accounts[0]).unwrap(),
                team_version: v.edit_version(&book.accounts[1]).unwrap(),
            },
        )]);
        v.commit(&state.path, book).unwrap();
        store(&v, &state.path, &s).unwrap();
        let g = {
            let mut inner = state.guard().unwrap();
            inner.current = Some(v);
            inner.generation
        };
        assert_eq!(adopt(&state, g, &choice, false).unwrap()["merged"], 0);
        assert_eq!(adopt(&state, g, &choice, true).unwrap()["merged"], 1);
        unlocked(&state, g, |v| {
            let mut s = load(v, &state.path)?.unwrap();
            assert_eq!(personal_copies(&s)[0]["team"], json!(tid));
            for withdraw in [false, true] {
                let local = s.base.clone();
                let merged = if withdraw { Rows::new() } else { local.clone() };
                apply(
                    v,
                    &state,
                    &mut s,
                    SyncResult {
                        merged,
                        local,
                        hidden: HashSet::new(),
                        version: 2,
                        conflicts: Rows::new(),
                    },
                )?;
                assert_eq!(crate::get_account(&v.book.accounts, id).is_ok(), withdraw);
            }
            assert_eq!(v.book.accounts[0].info.email, "old-address@example.com");
            assert!(s.saved_targets.is_empty());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn reviewed_batch_keeps_local_id_login_ledger_and_team_wire() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path()).unwrap();
        let (mut s, mut book) = fixture(112);
        let local = book.accounts[0].info.id;
        let team = book.accounts[1].info.id;
        let profile = Uuid::new_v4();
        book.accounts[0].link = Some(crate::model::Link {
            profile,
            email: book.accounts[0].info.email.clone(),
            observation: book.accounts[0].desktop.clone().unwrap(),
            pending_disconnect: None,
            usage: None,
            quota_history: vec![],
        });
        book.account_identity.insert(
            local,
            crate::identity::AccountIdentity {
                enabled: true,
                installation_id: Some("qa-only".into()),
                updated_at: Some(1),
            },
        );
        book.last_desktop = Some(local);
        book.accounts[2].info.notes = "personal".into();
        book.accounts[4].password = Secret::new("other".into());
        book.accounts[7].owner = book.accounts[6].owner.clone();
        let charged = book.accounts[9].info.id;
        s.held.insert(book.accounts[11].info.id);
        s.wire.remove(&book.accounts[13].info.id);
        book.accounts[14].archived_at = Some(10);
        use crate::model::Availability;
        let target = book.accounts[21].info.availability;
        let personal = if target == Availability::Available {
            Availability::Unchecked
        } else {
            Availability::Available
        };
        let changed = book.accounts[20].info.id;
        for a in book.accounts.iter_mut().step_by(2).skip(10).take(55) {
            a.info.availability = personal;
            a.info.review_confirmed = !a.info.review_confirmed;
        }
        let saved = state.path.with_file_name("desktop-local");
        std::fs::create_dir_all(&saved).unwrap();
        let cache = saved.join(format!("{local}.dpapi"));
        std::fs::write(&cache, b"mock-only").unwrap();
        let other = saved.join(format!("{}.dpapi", book.accounts[17].info.id));
        std::fs::write(other, b"mock-only").unwrap();
        let baseline = digest(&s.on_wire(&s.base).unwrap()).unwrap();
        let mut vault = Vault::new("qa-only-merge").unwrap();
        vault.commit(&state.path, book).unwrap();
        let (key, path) = vault.ledger_store(&state.path).unwrap();
        key.write(
            &path,
            &json!({"charges":{"qa":[local,1,7,0,2,1],"peer":[charged,2,3,0,1,1]}}),
        )
        .unwrap();
        let ledger = std::fs::read(&path).unwrap();
        store(&vault, &state.path, &s).unwrap();
        let g = {
            let mut inner = state.guard().unwrap();
            inner.current = Some(vault);
            inner.generation
        };
        let before = std::fs::read(&state.path).unwrap();
        let plan = run(&state, g, None).unwrap();
        assert_eq!(std::fs::read(&state.path).unwrap(), before);
        assert!(!plan.to_string().contains("fixture-user"));
        let rows = plan["duplicates"].as_array().unwrap();
        assert_eq!(rows.len(), 112);
        let selected: BTreeMap<Uuid, String> = rows
            .iter()
            .filter_map(|r| {
                Some((
                    r["id"].as_str()?.parse().ok()?,
                    r["version"].as_str()?.into(),
                ))
            })
            .collect();
        assert_eq!(selected.len(), 106);
        assert_eq!(
            rows.iter()
                .filter(|r| r["changes"] == json!(["availability", "review"]))
                .count(),
            55
        );
        assert_eq!(
            rows.iter()
                .filter(|r| r["changes"] == json!(["archive"]))
                .count(),
            1
        );
        assert_eq!(
            rows.iter()
                .filter(|r| r["changes"] == json!(["notes"]))
                .count(),
            1
        );
        assert!(run(&state, g, Some((&selected, false))).is_err());
        unlocked(&state, g, |v| {
            let mut updated = v.book.clone();
            updated.accounts[20].info.availability = target;
            v.commit(&state.path, updated)
        })
        .unwrap();
        assert!(run(&state, g, Some((&selected, true))).is_err());
        unlocked(&state, g, |v| {
            let mut original = v.book.clone();
            original.accounts[20].info.availability = personal;
            v.commit(&state.path, original)
        })
        .unwrap();
        let before = std::fs::read(&state.path).unwrap();
        let mut forged = selected.clone();
        forged.insert(local, "stale".into());
        assert!(run(&state, g, Some((&forged, true))).is_err());
        let job = state
            .codex_jobs
            .start(crate::CodexJob::Desktop(team))
            .unwrap();
        assert!(run(&state, g, Some((&selected, true))).is_err());
        drop(job);
        assert_eq!(std::fs::read(&state.path).unwrap(), before);
        assert_eq!(
            run(&state, g, Some((&selected, true))).unwrap()["merged"],
            106
        );
        assert!(run(&state, g, Some((&selected, true))).is_err());
        assert_eq!(
            run(&state, g, None).unwrap()["duplicates"]
                .as_array()
                .unwrap()
                .len(),
            6
        );
        assert_eq!(std::fs::read(&path).unwrap(), ledger);
        assert_eq!(std::fs::read(cache).unwrap(), b"mock-only");
        unlocked(&state, g, |v| {
            let post = load(v, &state.path)?.unwrap();
            assert!(post.shared(&local) && !post.shared(&team));
            assert_eq!(digest(&post.on_wire(&post.base)?)?, baseline);
            assert_eq!(v.book.accounts.len(), 118);
            let a = crate::get_account(&v.book.accounts, local)?;
            assert!(a.desktop.is_some() && a.owner.is_some());
            assert_eq!(a.link.as_ref().unwrap().profile, profile);
            assert_eq!(
                v.book.account_identity[&local].installation_id.as_deref(),
                Some("qa-only")
            );
            let restored = personal_book(&post, &v.book);
            assert_eq!(restored.accounts.len(), 112);
            assert_eq!(
                crate::get_account(&restored.accounts, changed)?
                    .info
                    .availability,
                personal
            );
            assert_eq!(
                crate::get_account(&v.book.accounts, changed)?
                    .info
                    .availability,
                target
            );
            Ok(())
        })
        .unwrap();
    }
}
