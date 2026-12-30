//! Per-account decisions for an explicit local upload. Never infer an
//! identity match from a number, or replace a different team's login.
use super::*;

#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Reason {
    AlreadyShared,
    Receiving,
    Missing,
    LocalChanged,
    TeamEmail,
    BatchEmail,
    Identity,
    PeerChanged,
    Independent,
    Published,
}

#[derive(Default)]
pub(super) struct Batch {
    // An independent upload must name the exact peer inspected by the user.
    pub independent: BTreeMap<Uuid, Uuid>,
    pub decisions: BTreeMap<Uuid, Reason>,
}

fn decide(
    s: &Local,
    v: &Vault,
    remote: &Rows,
    emails: &HashSet<String>,
    seen: &mut HashSet<String>,
    id: Uuid,
    version: &str,
    peer: Option<Uuid>,
) -> Reason {
    if s.shared(&id) {
        return Reason::AlreadyShared;
    }
    if s.receiving.contains(&id) {
        return Reason::Receiving;
    }
    let Ok(a) = crate::get_account(&v.book.accounts, id) else {
        return Reason::Missing;
    };
    if v.check_edit_version(a, Some(version)).is_err() {
        return Reason::LocalChanged;
    }
    let email = a.info.email.trim().to_lowercase();
    if emails.contains(&email) {
        return Reason::TeamEmail;
    }
    let other = s
        .wire
        .iter()
        .find_map(|(local, wire)| (*wire == id).then_some(*local));
    if let Some(other_id) = peer {
        if other != Some(other_id)
            || !s.shared(&other_id)
            || s.held.contains(&other_id)
            || s.base.contains_key(&id)
            || remote.contains_key(&id)
            || !remote
                .get(&other_id)
                .is_some_and(|r| same_email(r, &s.base[&other_id]))
        {
            return Reason::PeerChanged;
        }
    } else if other.is_some() || remote.contains_key(&id) || s.private_collisions.contains(&id) {
        return Reason::Identity;
    }
    if !seen.insert(email) {
        return Reason::BatchEmail;
    }
    if peer.is_some() {
        Reason::Independent
    } else {
        Reason::Published
    }
}

pub(super) fn select(
    s: &mut Local,
    v: &Vault,
    remote: &Rows,
    selected: &BTreeMap<Uuid, String>,
    mut batch: Option<&mut Batch>,
) -> Result<BTreeMap<Uuid, String>> {
    let mut accepted = BTreeMap::new();
    if selected.is_empty() {
        return Ok(accepted);
    }
    let emails = remote
        .values()
        .map(|r| r.info.email.trim().to_lowercase())
        .collect();
    let mut seen = HashSet::new();
    for (&id, version) in selected {
        let peer = batch.as_ref().and_then(|b| b.independent.get(&id).copied());
        let reason = decide(s, v, remote, &emails, &mut seen, id, version, peer);
        match reason {
            Reason::Published | Reason::Independent => {
                if reason == Reason::Independent {
                    // Only the team wire identity changes. Neither the vault ID
                    // nor the existing peer's row, login or ledger is moved.
                    s.wire.insert(id, Uuid::new_v4());
                }
                accepted.insert(id, version.clone());
            }
            _ if batch.is_some() => {}
            Reason::TeamEmail | Reason::BatchEmail => {
                return Err("团队中已有同名账号，请按同名规则处理。".into())
            }
            Reason::Identity => {
                return Err("内部标识被另一条团队记录占用，请在同步问题里核对。".into())
            }
            _ => return Err(CHANGED.into()),
        }
        if let Some(b) = batch.as_deref_mut() {
            b.decisions.insert(id, reason);
        }
    }
    Ok(accepted)
}

// Save the proposed mapping alongside the existing pending-upload journal.
// A lost push acknowledgement can then be recovered by the normal pull.
pub(super) fn remember(previous: &mut Local, proposed: &Local, accepted: &BTreeMap<Uuid, String>) {
    for (&id, version) in accepted {
        previous.publishing.insert(id, version.clone());
        if let Some(&wire) = proposed.wire.get(&id) {
            previous.wire.insert(id, wire);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{subscription_account, test_local};
    use super::*;

    #[test]
    fn diagnose_each_row_and_keep_distinct_wire_ids_after_lost_reply() {
        let mut s = test_local();
        let mut v = Vault::new("synthetic-sync-only").unwrap();
        let mut selection = BTreeMap::new();
        for name in [
            "local", "stale", "team", "shared", "pending", "batch", "batch", "fresh",
        ] {
            let mut a = subscription_account();
            a.info.email = format!("{name}@example.com");
            selection.insert(a.info.id, v.edit_version(&a).unwrap());
            v.book.accounts.push(a);
        }
        let id = |i: usize| v.book.accounts[i].info.id;
        let mut t = subscription_account();
        t.info.email = "other@example.com".into();
        let peer = t.info.id;
        s.wire.insert(peer, id(0));
        s.base.insert(peer, s.portable(&t, None));
        s.base.insert(id(3), s.portable(&v.book.accounts[3], None));
        s.receiving.insert(id(4));
        let mut remote = s.base.clone();
        let mut same = s.portable(&v.book.accounts[2], None);
        same.info.id = Uuid::new_v4();
        remote.insert(same.info.id, same);
        selection.insert(id(1), "stale".into());
        let missing = Uuid::new_v4();
        selection.insert(missing, String::new());
        let mut batch = Batch::default();
        let accepted = select(&mut s, &v, &remote, &selection, Some(&mut batch)).unwrap();
        let d = &batch.decisions;
        assert_eq!(d[&id(0)], Reason::Identity);
        assert_eq!(d[&id(1)], Reason::LocalChanged);
        assert_eq!(d[&id(2)], Reason::TeamEmail);
        assert_eq!(d[&id(3)], Reason::AlreadyShared);
        assert_eq!(d[&id(4)], Reason::Receiving);
        assert_eq!(d[&missing], Reason::Missing);
        assert_eq!(d[&id(7)], Reason::Published);
        assert_eq!(d.values().filter(|r| **r == Reason::BatchEmail).count(), 1);
        assert_eq!(accepted.len(), 2);
        let only = BTreeMap::from([(id(0), selection[&id(0)].clone())]);
        batch.independent.insert(id(0), id(3));
        assert!(select(&mut s, &v, &remote, &only, Some(&mut batch))
            .unwrap()
            .is_empty());
        assert_eq!(batch.decisions[&id(0)], Reason::PeerChanged);
        let mut previous = s.clone();
        batch.independent.insert(id(0), peer);
        assert_eq!(
            select(&mut s, &v, &remote, &only, Some(&mut batch)).unwrap(),
            only
        );
        let mut proposed = remote.clone();
        proposed.insert(id(0), s.portable(&v.book.accounts[0], None));
        let wire = s.on_wire(&proposed).unwrap();
        assert_eq!(wire[&id(0)].info.email, t.info.email);
        assert_ne!(s.wire[&id(0)], id(0));
        assert_eq!(wire[&s.wire[&id(0)]].info.email, "local@example.com");
        remember(&mut previous, &s, &only);
        let inverse = previous.wire.iter().map(|(k, v)| (*v, *k)).collect();
        assert_eq!(
            digest(&remap(wire, &inverse).unwrap()).unwrap(),
            digest(&proposed).unwrap()
        );
    }
}
