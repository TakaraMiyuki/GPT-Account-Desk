//! A device may publish its own group geometry. Only team wire IDs and
//! relative coordinates cross the boundary. Local queues are never executable remotely.
use super::*;

#[derive(Serialize, Deserialize, PartialEq)]
struct Map {
    groups: Vec<Group>,
    accounts: BTreeMap<Uuid, Placement>,
}
#[derive(Serialize, Deserialize, PartialEq)]
struct Group {
    name: String,
    rule: String,
    parent: Option<usize>,
    xy: [i32; 2],
}
#[derive(Serialize, Deserialize, PartialEq)]
struct Placement {
    folder: Option<usize>,
    group: Option<usize>,
    xy: [i32; 2],
}

fn context(book: Uuid, device: Uuid) -> String {
    format!("cluster/1/{book}/{device}")
}

fn point(p: &Value) -> Option<[i32; 2]> {
    Some([p[0].as_f64()?.round() as i32, p[1].as_f64()?.round() as i32])
}

fn rule_ok(rule: &str) -> bool {
    matches!(
        rule,
        "live" | "ice" | "empty" | "luna" | "astra" | "free" | "team" | "low" | "folder"
    )
}

fn owned(s: &Local, device: Uuid) -> impl Iterator<Item = (Uuid, Uuid)> + '_ {
    let key = device.to_string();
    s.base
        .iter()
        .filter(move |(id, row)| s.shared(id) && !s.held.contains(id) && s.manager(row) == key)
        .map(|(id, _)| (*id, *s.wire.get(id).unwrap_or(id)))
}

fn project(s: &Local, v: &Value) -> Option<Map> {
    let pos = &v["positions"];
    let [x, y] = point(&pos["device:local"])?;
    let relative = |p: &Value| {
        let [a, b] = point(p)?;
        Some([a.checked_sub(x)?, b.checked_sub(y)?])
    };
    let items: Vec<_> = v["groups"]
        .as_array()?
        .iter()
        .filter(|g| g["host"] == "local" && rule_ok(g["type"].as_str().unwrap_or("")))
        .collect();
    let slot = |id: &Value| items.iter().position(|g| g["id"] == *id);
    let mut groups = Vec::new();
    for g in &items {
        groups.push(Group {
            name: g["name"].as_str()?.to_owned(),
            rule: g["type"].as_str()?.to_owned(),
            parent: slot(&g["parent"]),
            xy: relative(&pos[g["id"].as_str()?])?,
        });
    }
    let mut accounts = BTreeMap::new();
    for (id, wire) in owned(s, s.device) {
        let key = id.to_string();
        if let Some(xy) = relative(&pos[&key]) {
            accounts.insert(
                wire,
                Placement {
                    xy,
                    folder: slot(&v["entries"][&key]["folder"]),
                    group: slot(&pos[&key][2]),
                },
            );
        }
    }
    Some(Map { groups, accounts })
}

fn read(s: &Local, device: Uuid) -> Option<Map> {
    let cipher = s.layouts.get(&device)?;
    let bytes = open(&s.key, &context(s.book, device), cipher).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn offer(s: &Local, layout: Option<&Value>) -> Value {
    let Some(v) = layout.filter(|v| v["shareWith"] == json!(s.device)) else {
        return json!({"clear":s.layouts.contains_key(&s.device)});
    };
    let Some(map) = project(s, v) else {
        return json!({});
    };
    if read(s, s.device).as_ref() == Some(&map) {
        return json!({});
    }
    let cipher = serde_json::to_vec(&map)
        .ok()
        .and_then(|b| seal(&s.key, &context(s.book, s.device), &b).ok());
    match cipher {
        Some(c) if c.len() <= 48 * 1024 => json!({"publish":c}),
        _ => json!({}),
    }
}

// Report acknowledgement only for the exact projection echoed by the server.
pub(super) fn status(s: &Local, layout: Option<&Value>) -> &'static str {
    let Some(v) = layout.filter(|v| v["shareWith"] == json!(s.device)) else {
        return if s.layouts.contains_key(&s.device) {
            "clearing"
        } else {
            "local"
        };
    };
    match project(s, v) {
        Some(map) if read(s, s.device).as_ref() == Some(&map) => "synced",
        Some(map) if map.groups.len() <= 150 => "pending",
        _ => "invalid",
    }
}

pub(super) fn views(s: &Local) -> Value {
    let mut result = json!({});
    for d in &s.devices {
        if d.id == s.device || d.suspended {
            continue;
        }
        let Some(mut map) = read(s, d.id) else {
            continue;
        };
        let valid = |p: [i32; 2]| p.iter().all(|v| v.unsigned_abs() <= 30000);
        if map.groups.len() > 150
            || map
                .groups
                .iter()
                .any(|g| !rule_ok(&g.rule) || g.name.chars().count() > 12 || !valid(g.xy))
        {
            continue;
        }
        let mut accounts = BTreeMap::new();
        for (id, wire) in owned(s, d.id) {
            if let Some(p) = map.accounts.remove(&wire).filter(|p| valid(p.xy)) {
                accounts.insert(id, p);
            }
        }
        map.accounts = accounts;
        result[d.id.to_string()] = json!(map);
    }
    result
}
