use super::{Event, DAY};
use crate::{model::Account, usage};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};
use uuid::Uuid;
#[cfg(test)]
mod tests;

fn hash(v: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(v.as_bytes())[..16])
}

#[derive(Default, PartialEq)]
pub(super) struct Owners {
    users: HashMap<String, Option<(Uuid, Option<String>)>>,
    windows: Vec<(u64, u64, Uuid)>,
}
impl Owners {
    pub(super) fn new(rows: &[Account]) -> Self {
        let mut out = Self::default();
        for r in rows {
            let Some(owner) = &r.owner else { continue };
            if r.pending_disconnect().is_some()
                || r.link
                    .as_ref()
                    .is_some_and(|l| !l.email.eq_ignore_ascii_case(&r.info.email))
            {
                continue;
            }
            let id = r.info.id;
            out.users
                .entry(hash(&owner.user_id))
                .and_modify(|x| *x = None)
                .or_insert(Some((id, owner.workspace_id.as_deref().map(hash))));
            let samples = r
                .desktop
                .iter()
                .chain(r.link.iter().map(|l| &l.observation))
                .filter(|o| {
                    !o.identity_unverified
                        && o.user_id.as_ref() == Some(&owner.user_id)
                        && o.workspace_id == owner.workspace_id
                })
                .filter_map(usage::reset_pair);
            out.windows.extend(
                r.desktop_windows
                    .iter()
                    .copied()
                    .chain(samples)
                    .map(|(a, b)| (a, b, id)),
            );
        }
        // Narrow lookups to the 31-second range around a weekly reset.
        out.windows
            .sort_unstable_by_key(|&(short, week, id)| (week, short, id));
        out.windows.dedup();
        out
    }
}

#[derive(Default, Deserialize)]
struct Header {
    #[serde(rename = "type")]
    kind: String,
    timestamp: String,
    payload: Payload,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Payload {
    #[serde(rename = "type")]
    kind: String,
    id: Option<Uuid>,
    creator_user_id: Option<String>,
    creator_account_id: Option<String>,
    workspace_id: Option<String>,
    creator_workspace_id: Option<String>,
    account_id: Option<String>,
    turn_id: Option<Uuid>,
    model: Option<String>,
    effort: Option<String>,
    rate_limits: Option<Limits>,
}
#[derive(Deserialize)]
struct Limits {
    limit_id: String,
    primary: Option<Window>,
    secondary: Option<Window>,
}
#[derive(Deserialize)]
struct Window {
    window_minutes: u64,
    resets_at: u64,
    used_percent: Option<f64>,
}
#[derive(Clone, Copy, Default)]
struct Sample {
    at: u64,
    short: u64,
    week: u64,
    pct: Option<f64>,
    weekly_pct: Option<f64>,
}
impl Limits {
    fn sample(&self, at: u64) -> Option<Sample> {
        if self.limit_id != "codex" {
            return None;
        }
        let window = |minutes| {
            [self.primary.as_ref(), self.secondary.as_ref()]
                .into_iter()
                .flatten()
                .find(|w| {
                    w.window_minutes == minutes
                        && w.resets_at > at
                        && w.resets_at <= at + minutes * 60 + 60
                })
        };
        let a = window(300)?;
        let b = window(10080)?;
        Some(Sample {
            at,
            short: a.resets_at,
            week: b.resets_at,
            pct: a.used_percent,
            weekly_pct: b.used_percent,
        })
    }
}
#[derive(Default)]
struct Context {
    model: String,
    effort: String,
    samples: Vec<Sample>,
}
#[derive(Default)]
struct FileData {
    thread: Option<Uuid>,
    user: String,
    scopes: Vec<String>,
    created: u64,
    first: Option<Uuid>,
    turns: HashMap<Uuid, Context>,
}
fn label(text: &str) -> String {
    if text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        text.to_owned()
    } else {
        String::new()
    }
}
fn read_file(path: &Path, cut: u64) -> io::Result<FileData> {
    let raw = fs::File::open(path)?;
    let stream: Box<dyn io::Read> = if path.extension().is_some_and(|ext| ext == "zst") {
        Box::new(zstd::stream::read::Decoder::new(raw)?)
    } else {
        Box::new(raw)
    };
    let mut file = BufReader::with_capacity(65536, stream);
    let mut data = FileData::default();
    let mut turn = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        if file
            .by_ref()
            .take(2 * 1024 * 1024)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if !line.ends_with(b"\n") && line.len() >= 2 * 1024 * 1024 {
            file.skip_until(b'\n')?;
            continue;
        }
        let head = &line[..line.len().min(256)];
        if ![
            b"\"session_meta\"".as_slice(),
            b"\"turn_context\"",
            b"\"task_started\"",
            b"\"token_count\"",
        ]
        .iter()
        .any(|n| head.windows(n.len()).any(|s| s == *n))
        {
            continue;
        }
        let Ok(h) = serde_json::from_slice::<Header>(&line) else {
            continue;
        };
        let Ok(t) = chrono::DateTime::parse_from_rfc3339(&h.timestamp) else {
            continue;
        };
        let at = t.timestamp().max(0) as u64;
        let p = h.payload;
        match (h.kind.as_str(), p.kind.as_str()) {
            ("session_meta", _) => {
                data.thread = p.id;
                data.created = at;
                data.user = p.creator_user_id.as_deref().map(hash).unwrap_or_default();
                data.scopes = [
                    p.creator_account_id,
                    p.workspace_id,
                    p.creator_workspace_id,
                    p.account_id,
                ]
                .into_iter()
                .flatten()
                .map(|s| hash(&s))
                .collect();
            }
            ("event_msg", "task_started") | ("turn_context", _) => {
                turn = p.turn_id;
                let Some(id) = turn else { continue };
                data.first.get_or_insert(id);
                if at >= cut.saturating_sub(DAY) {
                    let ctx = data.turns.entry(id).or_default();
                    if let Some(m) = p.model {
                        ctx.model = label(&m)
                    }
                    if let Some(e) = p.effort {
                        ctx.effort = label(&e)
                    }
                }
            }
            ("event_msg", "token_count") if at >= cut => {
                if let (Some(id), Some(r)) = (turn, p.rate_limits.and_then(|l| l.sample(at))) {
                    data.turns.entry(id).or_default().samples.push(r);
                }
            }
            _ => (),
        }
    }
    Ok(data)
}

#[derive(Default)]
pub(crate) struct Scanner {
    files: HashMap<PathBuf, (SystemTime, u64, FileData)>,
}
fn discover(
    dir: &Path,
    depth: u8,
    cut: u64,
    files: &mut HashMap<PathBuf, (SystemTime, u64)>,
    missed: &mut bool,
) {
    if depth > 4 {
        return;
    }
    let meta = match dir.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return,
        Err(_) => {
            *missed = true;
            return;
        }
    };
    if !meta.is_dir() || is_link(&meta) {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return,
        Err(_) => {
            *missed = true;
            return;
        }
    };
    for entry in entries {
        let Ok(e) = entry else {
            *missed = true;
            continue;
        };
        let m = match e.metadata() {
            Ok(m) => m,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                *missed = true;
                continue;
            }
        };
        if is_link(&m) {
            continue;
        }
        if m.is_dir() {
            discover(&e.path(), depth + 1, cut, files, missed);
        } else if m.is_file() && {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("rollout-")
                && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))
        } {
            let Ok(time) = m.modified() else {
                *missed = true;
                continue;
            };
            if time
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                >= cut
            {
                files.insert(e.path(), (time, m.len()));
            }
        }
    }
}
fn is_link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.is_symlink()
}

#[derive(Default)]
struct Turn {
    thread: Uuid,
    start: u64,
    end: u64,
    outcome: String,
    failure: Option<&'static str>,
    user: bool,
    retries: Vec<Retry>,
}
struct Retry {
    at: u64,
    nanos: i64,
    model: String,
    effort: String,
    delay: Option<f64>,
    kind: &'static str,
}
fn attr<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    s.split_ascii_whitespace()
        .rev()
        .find_map(|x| x.strip_prefix(key))
        .map(|x| x.trim_matches(|c| matches!(c, '"' | '}' | ':')))
}
fn read_db(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(std::time::Duration::from_millis(1800))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    Ok(db)
}
fn history(
    home: &Path,
    cut: u64,
    now: u64,
    turns: &mut HashMap<Uuid, Turn>,
) -> rusqlite::Result<()> {
    let db = read_db(&home.join("thread_history_1.sqlite"))?;
    let mut st = db.prepare(
        "SELECT turn_id, thread_id, started_at, completed_at, status,
                first_user_item_id IS NOT NULL, substr(error_json,1,512)
         FROM thread_turns WHERE started_at BETWEEN ? AND ?
         ORDER BY started_at DESC LIMIT 12000",
    )?;
    let mut rows = st.query([cut, now])?;
    while let Some(row) = rows.next()? {
        let (Ok(id), Ok(thread)) = (
            Uuid::parse_str(&row.get::<_, String>(0)?),
            Uuid::parse_str(&row.get::<_, String>(1)?),
        ) else {
            continue;
        };
        let outcome = row.get::<_, String>(4)?;
        let err = row
            .get::<_, Option<String>>(6)?
            .unwrap_or_default()
            .to_ascii_lowercase();
        let failure = if outcome != "failed" {
            None
        } else if err.contains("model is at capacity") || err.contains("server_overloaded") {
            Some("capacity")
        } else {
            Some("failed")
        };
        turns.insert(
            id,
            Turn {
                thread,
                start: row.get(2)?,
                end: row.get::<_, Option<u64>>(3)?.unwrap_or(0),
                outcome: label(&outcome),
                failure,
                user: row.get(5)?,
                ..Default::default()
            },
        );
    }
    Ok(())
}
fn logs(
    home: &Path,
    cut: u64,
    now: u64,
    turns: &mut HashMap<Uuid, Turn>,
    oldest: &mut Option<u64>,
) -> rusqlite::Result<()> {
    let db = read_db(&home.join("logs_2.sqlite"))?;
    *oldest = db.query_row("SELECT MIN(ts) FROM logs", [], |r| r.get(0))?;
    let mut st = db.prepare(
        "SELECT ts, ts_nanos, thread_id, substr(feedback_log_body,-4096) FROM logs
         WHERE target='codex_core::responses_retry' AND level='WARN' AND ts BETWEEN ? AND ?
         ORDER BY ts DESC, ts_nanos DESC LIMIT 20000",
    )?;
    let mut rows = st.query([cut, now])?;
    while let Some(row) = rows.next()? {
        let Some(body) = row.get::<_, Option<String>>(3)? else {
            continue;
        };
        if attr(&body, "request=") != Some("Sampling") {
            continue;
        }
        let kind = match attr(&body, "error_kind=") {
            Some("server_overloaded") => "capacity",
            Some("connection_failed") => "connection_failed",
            Some("request_timeout") => "request_timeout",
            Some("stream") => "stream",
            _ if body.contains("error=Connection failed:") => "connection_failed",
            _ => continue,
        };
        let Ok(id) = Uuid::parse_str(attr(&body, "turn_id=").unwrap_or("")) else {
            continue;
        };
        let thread = row
            .get::<_, Option<String>>(2)?
            .and_then(|s| s.parse().ok())
            .unwrap_or_default();
        let turn = turns.entry(id).or_insert_with(|| Turn {
            thread,
            ..Default::default()
        });
        if thread != Uuid::nil() && thread != turn.thread {
            continue;
        }
        let delay = attr(&body, "delay=")
            .or_else(|| attr(&body, "retry_delay="))
            .and_then(|x| {
                if let Some(ms) = x.strip_suffix("ms") {
                    Some(ms.parse::<f64>().ok()? / 1000.0)
                } else {
                    x.strip_suffix('s')?.parse::<f64>().ok()
                }
            })
            .filter(|v| v.is_finite() && *v >= 0.0 && *v < 86400.0);
        turn.retries.push(Retry {
            at: row.get(0)?,
            nanos: row.get(1)?,
            model: label(attr(&body, "model=").unwrap_or("")),
            effort: label(attr(&body, "codex.turn.reasoning_effort=").unwrap_or("")),
            delay,
            kind,
        });
    }
    Ok(())
}
// A fresh thread is corroborating evidence only. Never inherit a creator
// across turns or resolve two users from the same workspace by workspace ID.
fn resolve(owners: &Owners, data: &FileData, id: Uuid, s: Sample) -> (Option<Uuid>, &'static str) {
    let mut exact = HashSet::new();
    let mut week = HashSet::new();
    let start = owners
        .windows
        .partition_point(|&(_, b, _)| b < s.week.saturating_sub(15));
    for &(a, b, account) in &owners.windows[start..] {
        if b > s.week.saturating_add(15) {
            break;
        }
        week.insert(account);
        if (s.short, s.week) == (a, b) {
            exact.insert(account);
        }
    }
    let first = data.first == Some(id) && s.at >= data.created && s.at - data.created <= 120;
    let mut creator = None;
    if first {
        if let Some(entry) = owners.users.get(&data.user) {
            let Some((user, scope)) = entry else {
                return (None, "conflict");
            };
            if data
                .scopes
                .iter()
                .any(|w| scope.as_ref().is_some_and(|x| x != w))
            {
                return (None, "conflict");
            }
            creator = Some(*user);
        }
    }
    let candidates = if exact.is_empty() { &week } else { &exact };
    if candidates.len() > 1 {
        return (None, "conflict");
    }
    if let Some(&account) = candidates.iter().next() {
        if first && !data.user.is_empty() && creator != Some(account) {
            return (None, "conflict");
        }
        return (
            Some(account),
            if exact.is_empty() { "week" } else { "pair" },
        );
    }
    if creator.is_some() {
        (creator, "fresh")
    } else {
        (None, "unknown")
    }
}
fn identify(
    owners: &Owners,
    data: &FileData,
    id: Uuid,
    ctx: &Context,
    at: u64,
    retry: bool,
) -> (Option<Uuid>, &'static str, Option<Sample>) {
    let mut best = None;
    let mut basis = "unknown";
    let mut closest: Option<Sample> = None;
    let mut gap = u64::MAX;
    for &s in &ctx.samples {
        let distance = s.at.abs_diff(at);
        if retry && distance > 2 {
            continue;
        }
        // A turn can straddle a desktop switch. Don't use one account's
        // quota or completion to describe the other one.
        if closest.is_some_and(|other| other.week.abs_diff(s.week) > 15) {
            return (None, "conflict", None);
        }
        if distance < gap {
            gap = distance;
            closest = Some(s);
        }
        let (who, how) = resolve(owners, data, id, s);
        if how == "conflict" || best.is_some() && who.is_some() && best != who {
            return (None, "conflict", None);
        }
        if who.is_some() && (best.is_none() || how == "pair") {
            best = who;
            basis = how;
        }
    }
    (best, basis, closest)
}
impl Scanner {
    pub(super) fn collect(
        &mut self,
        home: &Path,
        owners: &Owners,
        now: u64,
        warnings: &mut Vec<String>,
        oldest: &mut Option<u64>,
    ) -> BTreeMap<String, Event> {
        let cut = now.saturating_sub(7 * DAY);
        let mut turns = HashMap::new();
        if history(home, cut, now, &mut turns).is_err() {
            warnings.push("轮次历史不可用，完成状态可能缺失。".into())
        }
        if logs(home, cut, now, &mut turns, oldest).is_err() {
            *oldest = None;
            warnings.push("未能读取 Codex 重试库，重试记录可能不完整。".into())
        } else if oldest.is_none() {
            warnings.push("Codex 重试库为空，暂无可用的重试日志。".into())
        }
        let threads = turns.values().map(|t| t.thread).collect::<HashSet<_>>();
        let mut paths = HashMap::new();
        let mut missed = false;
        for dir in ["sessions", "archived_sessions"] {
            discover(&home.join(dir), 0, cut, &mut paths, &mut missed);
        }
        self.files
            .retain(|p, (m, n, _)| paths.get(p) == Some(&(*m, *n)));
        for (path, (stamp, len)) in paths {
            if self.files.contains_key(&path) {
                continue;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let stem = name
                .strip_suffix(".jsonl.zst")
                .or_else(|| name.strip_suffix(".jsonl"))
                .unwrap_or(&name);
            if let Some(id) = stem
                .get(stem.len().saturating_sub(36)..)
                .and_then(|s| Uuid::parse_str(s).ok())
            {
                if !threads.contains(&id) {
                    continue;
                }
            }
            match read_file(&path, cut) {
                Ok(data) => {
                    self.files.insert(path, (stamp, len, data));
                }
                Err(_) => missed = true,
            }
        }
        if missed {
            warnings.push("部分会话文件读取失败，已保留未归属记录。".into())
        }
        let mut files = HashMap::new();
        for (_, _, data) in self.files.values() {
            if let Some(th) = data.thread {
                files
                    .entry(th)
                    .and_modify(|d| *d = None)
                    .or_insert(Some(data));
            }
        }
        let mut result = BTreeMap::new();
        if turns.len() >= 12000 || turns.values().map(|t| t.retries.len()).sum::<usize>() >= 20000 {
            warnings.push("日志量较大，单次最多读取最近 12000 轮和 20000 条重试日志。".into());
        }
        let blank = FileData::default();
        let empty = Context::default();
        for (id, t) in turns {
            let data = files.get(&t.thread).copied().flatten().unwrap_or(&blank);
            let ctx = data.turns.get(&id).unwrap_or(&empty);
            let key = hash(&format!("{}-{}", t.thread, id));
            let mut push = |kind: &str, at: u64, retry: Option<&Retry>| {
                let (account, basis, sample) = identify(owners, data, id, ctx, at, retry.is_some());
                let event = Event {
                    at,
                    manual: None,
                    account,
                    basis: basis.into(),
                    kind: kind.into(),
                    turn: key.clone(),
                    model: retry
                        .map(|r| &r.model)
                        .filter(|v| !v.is_empty())
                        .unwrap_or(&ctx.model)
                        .clone(),
                    effort: retry
                        .map(|r| &r.effort)
                        .filter(|v| !v.is_empty())
                        .unwrap_or(&ctx.effort)
                        .clone(),
                    delay: retry.and_then(|r| r.delay),
                    outcome: t.outcome.clone(),
                    short: sample.and_then(|s| s.pct),
                    week: sample.and_then(|s| s.weekly_pct),
                };
                let index = match retry {
                    Some(r) => format!("{key}-{}-{}-{kind}", r.at, r.nanos),
                    None => format!("{key}-end"),
                };
                result.insert(index, event);
            };
            for r in &t.retries {
                push(r.kind, r.at, Some(r));
            }
            if t.user && t.start >= cut && t.end >= cut && t.end <= now {
                if let Some(failure) = t.failure {
                    let kind = if failure == "capacity" {
                        "terminal"
                    } else {
                        failure
                    };
                    push(kind, t.end, None);
                } else if t.outcome == "completed" && !ctx.samples.is_empty() {
                    push("completed", t.end, None);
                }
            }
        }
        result
    }
}
