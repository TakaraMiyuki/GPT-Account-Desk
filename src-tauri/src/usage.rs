mod ledger;
pub(crate) mod report_day;
pub(crate) mod team_day;
pub(crate) use ledger::{BadgeUsage, Ledger};

use chrono::{DateTime, Datelike, Local, Timelike};
use serde::{
    de::{self, DeserializeSeed, MapAccess, Visitor},
    Deserialize, Deserializer, Serialize, Serializer,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    fmt,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUsage {
    pub fetched_at: u64,
    pub lifetime_tokens: Option<u64>,
    pub days: Option<BTreeMap<String, u64>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: Uuid,
    pub account_id: Option<Uuid>,
    pub folder: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
struct Tokens {
    input: u64,
    cached: u64,
    write: u64,
    output: u64,
}

impl Tokens {
    fn from_raw(raw: &RawUsage) -> Option<Self> {
        let input = raw.input_tokens?;
        let cached = raw.cached_input_tokens.unwrap_or(0).min(input);
        let write = raw
            .cache_write_input_tokens
            .unwrap_or(0)
            .min(input - cached);
        Some(Self {
            input,
            cached,
            write,
            output: raw.output_tokens?,
        })
    }
    fn delta(self, prior: Self) -> Self {
        let input = self.input.saturating_sub(prior.input);
        let cached = self.cached.saturating_sub(prior.cached).min(input);
        Self {
            input,
            cached,
            write: self.write.saturating_sub(prior.write).min(input - cached),
            output: self.output.saturating_sub(prior.output),
        }
    }
    fn sum(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            cached: self.cached.saturating_add(other.cached),
            write: self.write.saturating_add(other.write),
            output: self.output.saturating_add(other.output),
        }
    }
    fn total(self) -> u64 {
        self.input.saturating_add(self.output)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    #[serde(skip)]
    ledger_id: [u8; 16],
    time: i64,
    model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    effort: String,
    account_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    weekly_inferred: bool,
    // Only a fresh scan can post a tentative match. Never expose reset times in logs.
    #[serde(skip)]
    inferred_reset: Option<u64>,
    input: u64,
    cached_input: u64,
    cache_write: u64,
    output: u64,
    estimated_cost: Option<f64>,
}

fn estimate(model: &str, tokens: Tokens) -> Option<f64> {
    // Standard public API reference rates in USD per million tokens.
    let (input, cached, output, long_threshold): (f64, f64, f64, Option<u64>) = match model {
        "gpt-6.3-astra" | "gpt-6.2-astra" => (8.0, 0.4, 40.0, Some(272_000)),
        "gpt-6.2-sol" | "gpt-6.1-sol" => (2.0, 0.1, 10.0, Some(272_000)),
        "gpt-6-astra" => (10.0, 1.0, 50.0, Some(272_000)),
        "gpt-6.1-terra" => (1.0, 0.05, 5.0, Some(272_000)),
        "gpt-5.6-sol" | "gpt-5.6" => (4.0, 0.4, 20.0, Some(272_000)),
        "gpt-5.6-terra" => (2.0, 0.2, 12.0, Some(272_000)),
        _ => return None,
    };
    let (input_scale, output_scale) = if long_threshold.is_some_and(|limit| tokens.input > limit) {
        (2.0, 1.5)
    } else {
        (1.0, 1.0)
    };
    let ordinary = tokens
        .input
        .saturating_sub(tokens.cached)
        .saturating_sub(tokens.write);
    Some(
        (ordinary as f64 * input * input_scale
            + tokens.cached as f64 * cached * input_scale
            + tokens.write as f64 * input * 1.25 * input_scale
            + tokens.output as f64 * output * output_scale)
            / 1_000_000.0,
    )
}

impl Request {
    fn with_effort(mut self, effort: &str) -> Self {
        self.effort = effort.to_owned();
        self
    }

    fn new(time: i64, model: String, account_id: Option<Uuid>, tokens: Tokens) -> Self {
        Self {
            time,
            ledger_id: [0; 16],
            estimated_cost: estimate(&model, tokens),
            effort: String::new(),
            weekly_inferred: false,
            inferred_reset: None,
            model,
            account_id,
            input: tokens.input,
            cached_input: tokens.cached,
            cache_write: tokens.write,
            output: tokens.output,
        }
    }
}

const LINE_LIMIT: usize = 2 * 1024 * 1024;
const HEAD_LIMIT: usize = 512;

#[inline]
fn head_might_match(head: &[u8]) -> bool {
    let len = head.len();
    let mut i = 0;
    while i + 13 <= len {
        let Some(rel) = head[i..].iter().position(|&b| b == b'"') else {
            return false;
        };
        let pos = i + rel;
        let rest = &head[pos..];
        if rest.len() >= 13 {
            match rest[1] {
                b's' if rest.starts_with(b"\"session_meta\"") => return true,
                b't' if rest.starts_with(b"\"token_count\"")
                    || rest.starts_with(b"\"turn_context\"")
                    || rest.starts_with(b"\"token_usage_record\"")
                    || rest.starts_with(b"\"thread_settings_applied\"") =>
                {
                    return true
                }
                _ => {}
            }
        }
        i = pos + 1;
    }
    false
}

/// Reads the next line, skipping non-matching lines directly in the BufReader buffer
/// without copying their payload into `line`. Returns `Ok(None)` at EOF, `Ok(Some(true))`
/// when `line` holds a candidate matching line (<= LINE_LIMIT), or `Ok(Some(false))`
/// when a line was skipped (non-matching or > LINE_LIMIT).
fn read_matching_line(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
    ended_with_newline: &mut bool,
) -> io::Result<Option<bool>> {
    line.clear();
    let mut head_buf = [0u8; HEAD_LIMIT];
    let mut head_len = 0usize;
    let mut skipping = false;
    let mut over_limit = false;
    let mut matched = false;
    let mut saw_any = false;

    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            if saw_any {
                *ended_with_newline = false;
            }
            // Parse complete JSON at EOF, but re-read the file if more bytes arrive.
            if !skipping && !matched && head_len > 0 && head_might_match(&head_buf[..head_len]) {
                line.extend_from_slice(&head_buf[..head_len]);
            }
            if !over_limit && !line.is_empty() {
                return Ok(Some(true));
            }
            line.clear();
            return Ok(None);
        }
        saw_any = true;
        let end = memchr::memchr(b'\n', buffer).map(|idx| idx + 1);
        let consumed = end.unwrap_or(buffer.len());
        let chunk = &buffer[..consumed];

        if skipping {
            // Fast-skip rest of non-matching or over-limit line with zero copies.
        } else if matched {
            if !over_limit && line.len() + consumed <= LINE_LIMIT {
                line.extend_from_slice(chunk);
            } else {
                over_limit = true;
                skipping = true;
                line.clear();
            }
        } else {
            // Still collecting up to HEAD_LIMIT bytes to test needles.
            let need = HEAD_LIMIT - head_len;
            let take = consumed.min(need);
            head_buf[head_len..head_len + take].copy_from_slice(&chunk[..take]);
            head_len += take;
            if head_len == HEAD_LIMIT || end.is_some() {
                if head_might_match(&head_buf[..head_len]) {
                    matched = true;
                    let remaining = &chunk[take..];
                    if head_len + remaining.len() <= LINE_LIMIT {
                        line.extend_from_slice(&head_buf[..head_len]);
                        line.extend_from_slice(remaining);
                    } else {
                        over_limit = true;
                        skipping = true;
                        line.clear();
                    }
                } else {
                    skipping = true;
                }
            }
        }

        reader.consume(consumed);
        if end.is_some() {
            *ended_with_newline = true;
            if over_limit || !matched {
                line.clear();
                return Ok(Some(false));
            }
            return Ok(Some(true));
        }
    }
}

// --- Zero-DOM, Value-compatible tolerant JSON deserializers ---

// serde's IgnoredAny skips validation of escapes, UTF-8, numeric ranges
// and nesting. Discard unknown fields without accepting corrupt events.
struct CheckedSkip;
impl<'de> Deserialize<'de> for CheckedSkip {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Skip;
        impl<'de> Visitor<'de> for Skip {
            type Value = CheckedSkip;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E: de::Error>(self) -> Result<CheckedSkip, E> {
                Ok(CheckedSkip)
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<CheckedSkip, E> {
                Ok(CheckedSkip)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<CheckedSkip, E> {
                Ok(CheckedSkip)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<CheckedSkip, E> {
                Ok(CheckedSkip)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<CheckedSkip, E> {
                Ok(CheckedSkip)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<CheckedSkip, E> {
                Ok(CheckedSkip)
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<CheckedSkip, A::Error> {
                while seq.next_element::<CheckedSkip>()?.is_some() {}
                Ok(CheckedSkip)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<CheckedSkip, A::Error> {
                while map.next_entry::<CheckedSkip, CheckedSkip>()?.is_some() {}
                Ok(CheckedSkip)
            }
        }
        deserializer.deserialize_any(Skip)
    }
}

fn deserialize_tolerant_str<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Option<String>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("any json value")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok(Some(v.to_owned()))
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
            Ok(Some(v))
        }
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<CheckedSkip>()?.is_some() {}
            Ok(None)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<CheckedSkip, CheckedSkip>()?.is_some() {}
            Ok(None)
        }
    }
    deserializer.deserialize_any(V)
}

fn deserialize_tolerant_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Option<bool>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("any json value")
        }
        fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
            Ok(Some(v))
        }
        fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<CheckedSkip>()?.is_some() {}
            Ok(None)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<CheckedSkip, CheckedSkip>()?.is_some() {}
            Ok(None)
        }
    }
    deserializer.deserialize_any(V)
}

fn deserialize_tolerant_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Option<u64>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("any json value")
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
            Ok(Some(v))
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
            Ok(u64::try_from(v).ok())
        }
        fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<CheckedSkip>()?.is_some() {}
            Ok(None)
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            while map.next_entry::<CheckedSkip, CheckedSkip>()?.is_some() {}
            Ok(None)
        }
    }
    deserializer.deserialize_any(V)
}

struct TolerantStrSeed;
impl<'de> DeserializeSeed<'de> for TolerantStrSeed {
    type Value = Option<String>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserialize_tolerant_str(deserializer)
    }
}

struct TolerantBoolSeed;
impl<'de> DeserializeSeed<'de> for TolerantBoolSeed {
    type Value = Option<bool>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserialize_tolerant_bool(deserializer)
    }
}

struct TolerantU64Seed;
impl<'de> DeserializeSeed<'de> for TolerantU64Seed {
    type Value = Option<u64>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserialize_tolerant_u64(deserializer)
    }
}

#[derive(Default)]
struct RawUsage {
    input_tokens: Option<u64>,
    cached_input_tokens: Option<u64>,
    cache_write_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

struct RawUsageSeed;
impl<'de> DeserializeSeed<'de> for RawUsageSeed {
    type Value = Option<RawUsage>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Option<RawUsage>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any json value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = RawUsage::default();
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "input_tokens" => {
                            out.input_tokens = map.next_value_seed(TolerantU64Seed)?
                        }
                        "cached_input_tokens" => {
                            out.cached_input_tokens = map.next_value_seed(TolerantU64Seed)?;
                        }
                        "cache_write_input_tokens" => {
                            out.cache_write_input_tokens = map.next_value_seed(TolerantU64Seed)?;
                        }
                        "output_tokens" => {
                            out.output_tokens = map.next_value_seed(TolerantU64Seed)?;
                        }
                        _ => {
                            let _ = map.next_value::<CheckedSkip>()?;
                        }
                    }
                }
                Ok(Some(out))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<CheckedSkip>()?.is_some() {}
                Ok(None)
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[derive(Default)]
struct RawSettings {
    model: Option<String>,
    effort: Option<String>,
}

struct RawSettingsSeed;
impl<'de> DeserializeSeed<'de> for RawSettingsSeed {
    type Value = Option<RawSettings>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Option<RawSettings>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any json value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = RawSettings::default();
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    if key.as_ref() == "model" {
                        out.model = map.next_value_seed(TolerantStrSeed)?;
                    } else if matches!(key.as_ref(), "effort" | "reasoning_effort") {
                        out.effort = map.next_value_seed(TolerantStrSeed)?;
                    } else {
                        let _ = map.next_value::<CheckedSkip>()?;
                    }
                }
                Ok(Some(out))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<CheckedSkip>()?.is_some() {}
                Ok(None)
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[derive(Default)]
struct RawInfo {
    last_token_usage: Option<RawUsage>,
    total_token_usage: Option<RawUsage>,
}

struct RawInfoSeed;
impl<'de> DeserializeSeed<'de> for RawInfoSeed {
    type Value = Option<RawInfo>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Option<RawInfo>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any json value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = RawInfo::default();
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "last_token_usage" => {
                            out.last_token_usage = map.next_value_seed(RawUsageSeed)?;
                        }
                        "total_token_usage" => {
                            out.total_token_usage = map.next_value_seed(RawUsageSeed)?;
                        }
                        _ => {
                            let _ = map.next_value::<CheckedSkip>()?;
                        }
                    }
                }
                Ok(Some(out))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<CheckedSkip>()?.is_some() {}
                Ok(None)
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[derive(Default)]
struct RawWindow {
    window_minutes: Option<u64>,
    resets_at: Option<u64>,
}

struct RawWindowSeed;
impl<'de> DeserializeSeed<'de> for RawWindowSeed {
    type Value = Option<RawWindow>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Option<RawWindow>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any json value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = RawWindow::default();
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "window_minutes" => {
                            out.window_minutes = map.next_value_seed(TolerantU64Seed)?;
                        }
                        "resets_at" => out.resets_at = map.next_value_seed(TolerantU64Seed)?,
                        _ => {
                            let _ = map.next_value::<CheckedSkip>()?;
                        }
                    }
                }
                Ok(Some(out))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<CheckedSkip>()?.is_some() {}
                Ok(None)
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[derive(Default)]
struct RawRateLimits {
    limit_id: Option<String>,
    primary: Option<RawWindow>,
    secondary: Option<RawWindow>,
}

/// Distinguishes JSON `null` (or absent) from any non-null JSON value,
/// matching `serde_json::Value::is_null()` exactly.
#[derive(Default)]
enum RateLimitsField {
    #[default]
    Null,
    NonNull(Option<RawRateLimits>),
}

impl RateLimitsField {
    fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
}

struct RateLimitsFieldSeed;
impl<'de> DeserializeSeed<'de> for RateLimitsFieldSeed {
    type Value = RateLimitsField;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = RateLimitsField;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any json value")
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RateLimitsField::Null)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RateLimitsField::Null)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = RawRateLimits::default();
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "limit_id" => out.limit_id = map.next_value_seed(TolerantStrSeed)?,
                        "primary" => out.primary = map.next_value_seed(RawWindowSeed)?,
                        "secondary" => out.secondary = map.next_value_seed(RawWindowSeed)?,
                        _ => {
                            let _ = map.next_value::<CheckedSkip>()?;
                        }
                    }
                }
                Ok(RateLimitsField::NonNull(Some(out)))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(RateLimitsField::NonNull(None))
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(RateLimitsField::NonNull(None))
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(RateLimitsField::NonNull(None))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(RateLimitsField::NonNull(None))
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(RateLimitsField::NonNull(None))
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<CheckedSkip>()?.is_some() {}
                Ok(RateLimitsField::NonNull(None))
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[derive(Default)]
struct RawPayload {
    effort: Option<String>,
    kind: Option<String>,
    account_scoped: Option<bool>,
    creator_user_id: Option<String>,
    workspace_ids: Vec<serde_json::Value>,
    id: Option<String>,
    model: Option<String>,
    settings: Option<RawSettings>,
    usage: Option<RawUsage>,
    response_id: Option<String>,
    info: Option<RawInfo>,
    rate_limits: RateLimitsField,
}

struct RawPayloadSeed;
impl<'de> DeserializeSeed<'de> for RawPayloadSeed {
    type Value = Option<RawPayload>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Option<RawPayload>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any json value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = RawPayload::default();
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "type" => out.kind = map.next_value_seed(TolerantStrSeed)?,
                        "account_scoped" => {
                            out.account_scoped = map.next_value_seed(TolerantBoolSeed)?;
                        }
                        "workspace_id" | "creator_workspace_id" | "account_id" => {
                            out.workspace_ids.push(map.next_value()?);
                        }
                        "creator_user_id" => {
                            out.creator_user_id = map.next_value_seed(TolerantStrSeed)?;
                        }
                        "id" => out.id = map.next_value_seed(TolerantStrSeed)?,
                        "model" => out.model = map.next_value_seed(TolerantStrSeed)?,
                        "effort" | "reasoning_effort" => {
                            out.effort = map.next_value_seed(TolerantStrSeed)?
                        }
                        "settings" => out.settings = map.next_value_seed(RawSettingsSeed)?,
                        "usage" => out.usage = map.next_value_seed(RawUsageSeed)?,
                        "response_id" => out.response_id = map.next_value_seed(TolerantStrSeed)?,
                        "info" => out.info = map.next_value_seed(RawInfoSeed)?,
                        "rate_limits" => {
                            out.rate_limits = map.next_value_seed(RateLimitsFieldSeed)?;
                        }
                        _ => {
                            let _ = map.next_value::<CheckedSkip>()?;
                        }
                    }
                }
                Ok(Some(out))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<CheckedSkip>()?.is_some() {}
                Ok(None)
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[derive(Default)]
struct RawEvent {
    kind: Option<String>,
    timestamp: Option<String>,
    payload: Option<RawPayload>,
}

impl<'de> Deserialize<'de> for RawEvent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = RawEvent;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any json value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = RawEvent::default();
                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "type" => out.kind = map.next_value_seed(TolerantStrSeed)?,
                        "timestamp" => out.timestamp = map.next_value_seed(TolerantStrSeed)?,
                        "payload" => out.payload = map.next_value_seed(RawPayloadSeed)?,
                        _ => {
                            let _ = map.next_value::<CheckedSkip>()?;
                        }
                    }
                }
                Ok(out)
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(RawEvent::default())
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(RawEvent::default())
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(RawEvent::default())
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(RawEvent::default())
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(RawEvent::default())
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RawEvent::default())
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RawEvent::default())
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<CheckedSkip>()?.is_some() {}
                Ok(RawEvent::default())
            }
        }
        deserializer.deserialize_any(V)
    }
}

fn model_name_str(value: Option<&str>) -> Option<String> {
    let model = value?.trim().to_ascii_lowercase();
    if model.is_empty()
        || model.len() > 80
        || !model
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || b"._-/".contains(&v))
    {
        return None;
    }
    Some(model)
}

fn timestamp_str(value: Option<&str>) -> Option<i64> {
    let time = DateTime::parse_from_rfc3339(value?)
        .ok()?
        .timestamp_millis();
    (time > 0).then_some(time)
}

fn valid_id_str(value: Option<&str>) -> Option<&str> {
    value.filter(|s| {
        !s.is_empty()
            && s.len() <= 160
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    })
}

pub fn valid_id(value: &Value) -> Option<&str> {
    valid_id_str(value.as_str())
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct RolloutState {
    #[serde(default)]
    effort: String,
    account: Option<Uuid>,
    model: String,
    thread: String,
    prior: Option<Tokens>,
    counted_since_total: Tokens,
    pending: Option<(String, Request, Tokens)>,
}

#[derive(Clone)]
struct CachedFile {
    path: PathBuf,
    stamp: FileStamp,
    scanned_at_ns: i128,
    digest: [u8; 32],
    ended_with_newline: bool,
    account: Option<Uuid>,
    mixed_desktop: bool,
    state: RolloutState,
    requests: Arc<HashMap<String, Request>>,
}

// LastWriteTime can be restored by a copy or backup tool. Check the filesystem's
// change time too, and never trust timestamps from the same tick as the scan.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified_ns: Option<i128>,
    changed_ns: Option<i128>,
    created: Option<SystemTime>,
}

impl FileStamp {
    fn validate_read(&self, file: &mut File, consumed: u64, digest: &[u8; 32]) -> io::Result<()> {
        if consumed == self.len {
            let after = Self::read(file)?;
            if after == *self {
                return Ok(());
            }
            // Active writers may keep appending. Publish the bounded snapshot
            // only if the parsed prefix is still intact.
            if after.len > self.len {
                file.rewind()?;
                if verified_prefix(file, self.len, digest)?.is_some() {
                    return Ok(());
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "rollout changed while scanning",
        ))
    }

    fn read(file: &File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            len: meta.len(),
            modified_ns: meta.modified().ok().map(system_time_nanos),
            changed_ns: change_time_ns(file, &meta),
            created: meta.created().ok(),
        })
    }
}

#[cfg(windows)]
fn change_time_ns(file: &File, _: &fs::Metadata) -> Option<i128> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO,
    };
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: file owns the live handle and the output buffer matches FileBasicInfo.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw mut info).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    (ok != 0 && info.ChangeTime > 0)
        .then(|| (i128::from(info.ChangeTime) - 116_444_736_000_000_000) * 100)
}

#[cfg(unix)]
fn change_time_ns(_: &File, meta: &fs::Metadata) -> Option<i128> {
    use std::os::unix::fs::MetadataExt;
    Some(i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec()))
}

#[cfg(not(any(windows, unix)))]
fn change_time_ns(_: &File, _: &fs::Metadata) -> Option<i128> {
    None
}

impl CachedFile {
    fn matches_metadata(&self, item: &DiscoveredFile) -> bool {
        let (Some(modified), Some(changed)) = (self.stamp.modified_ns, self.stamp.changed_ns)
        else {
            return false;
        };
        self.account == item.account
            && self.mixed_desktop == item.mixed_desktop
            && self.scanned_at_ns - modified.max(changed) > 20_000_000
            && File::open(&item.path)
                .and_then(|file| FileStamp::read(&file))
                .ok()
                == Some(self.stamp)
    }
}

// Hash exactly the bytes consumed by the parser, including skipped lines.
// The cache retains only the digest, never a raw fragment of a conversation.
struct HashReader<R> {
    inner: R,
    hash: Sha256,
}

impl<R: Read> Read for HashReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}

fn read_rollout_stream(
    reader: &mut impl BufRead,
    folder_account: Option<Uuid>,
    mixed_desktop: bool,
    identities: &Identities,
    state: &mut RolloutState,
    requests: &mut HashMap<String, Request>,
    line: &mut Vec<u8>,
) -> io::Result<bool> {
    let mut ended_with_newline = true;
    while let Some(has_candidate) = read_matching_line(reader, line, &mut ended_with_newline)? {
        if !has_candidate || line.is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_slice::<RawEvent>(line) else {
            continue;
        };
        let empty_payload = RawPayload::default();
        let data = event.payload.as_ref().unwrap_or(&empty_payload);
        let kind = event.kind.as_deref();
        match kind {
            Some("session_meta") => {
                state.effort.clear();
                if data.account_scoped == Some(true) && !mixed_desktop {
                    state.account = identities
                        .scoped_owner(data)
                        .filter(|owner| folder_account.is_none_or(|id| id == *owner));
                } else {
                    state.account = folder_account;
                }
                if let Some(id) = valid_id_str(data.id.as_deref()) {
                    state.thread = id.to_owned();
                }
            }
            Some("turn_context") => {
                state.effort = team_day::effort(data.effort.as_deref()).to_owned();
                if let Some(name) = model_name_str(data.model.as_deref()) {
                    state.model = name;
                }
            }
            Some("event_msg") if data.kind.as_deref() == Some("thread_settings_applied") => {
                let effort = data
                    .settings
                    .as_ref()
                    .and_then(|s| s.effort.as_deref())
                    .or(data.effort.as_deref());
                if effort.is_some() {
                    state.effort = team_day::effort(effort).to_owned();
                }
                if let Some(name) = model_name_str(
                    data.settings
                        .as_ref()
                        .and_then(|settings| settings.model.as_deref()),
                )
                .or_else(|| model_name_str(data.model.as_deref()))
                {
                    state.model = name;
                }
            }
            Some("token_usage_record") => {
                let Some(tokens) = data
                    .usage
                    .as_ref()
                    .and_then(Tokens::from_raw)
                    .filter(|tokens| tokens.total() > 0)
                else {
                    continue;
                };
                let Some(time) = timestamp_str(event.timestamp.as_deref()) else {
                    continue;
                };
                let key = valid_id_str(data.response_id.as_deref())
                    .map(|id| format!("response:{id}"))
                    .unwrap_or_else(|| {
                        format!(
                            "record:{}:{time}:{}:{}",
                            state.thread, tokens.input, tokens.output
                        )
                    });
                let name =
                    model_name_str(data.model.as_deref()).unwrap_or_else(|| state.model.clone());
                if let Some((prev_key, previous, _)) = state.pending.take() {
                    insert_request(requests, prev_key, previous);
                }
                // Replayed response IDs are already included in the request map.
                if !requests.contains_key(&key) {
                    state.counted_since_total = state.counted_since_total.sum(tokens);
                }
                state.pending = Some((
                    key,
                    Request::new(time, name, state.account, tokens).with_effort(
                        data.effort
                            .as_deref()
                            .map(|value| team_day::effort(Some(value)))
                            .unwrap_or(&state.effort),
                    ),
                    tokens,
                ));
            }
            Some("event_msg") if data.kind.as_deref() == Some("token_count") => {
                let Some(time) = timestamp_str(event.timestamp.as_deref()) else {
                    continue;
                };
                let last = data
                    .info
                    .as_ref()
                    .and_then(|info| info.last_token_usage.as_ref())
                    .and_then(Tokens::from_raw);
                let total = data
                    .info
                    .as_ref()
                    .and_then(|info| info.total_token_usage.as_ref())
                    .and_then(Tokens::from_raw);
                let limits = &data.rate_limits;
                let owner = if folder_account.is_some() || limits.is_null() {
                    state.account
                } else {
                    identities.window_owner_raw(limits, time)
                };
                let week = if folder_account.is_none() && owner.is_none() {
                    identities
                        .single_week(limits, time)
                        .filter(|(candidate, _)| state.account.is_none_or(|id| id == *candidate))
                } else {
                    None
                };
                let mut conflicting_record = false;
                let mut paired = false;
                if let Some((key, mut request, usage)) = state.pending.take() {
                    if time.abs_diff(request.time) <= 60_000 && last == Some(usage) {
                        paired = true;
                        request.account_id = owner;
                        request.infer(week);
                    } else if folder_account.is_none() && !limits.is_null() {
                        conflicting_record = true;
                        request.account_id = None;
                    }
                    insert_request(requests, key, request);
                }
                // A last-only event is independent unless it matched a pending
                // response. Its amount can legitimately equal an earlier one.
                let tokens = match total {
                    None if paired => continue,
                    None => {
                        let Some(last) = last else { continue };
                        last
                    }
                    Some(total) => {
                        if state.prior == Some(total) {
                            continue;
                        }
                        let counted = std::mem::take(&mut state.counted_since_total);
                        match state.prior.replace(total) {
                            Some(prev)
                                if total.input >= prev.input && total.output >= prev.output =>
                            {
                                // Subtract both explicit responses and standalone
                                // last-only events already emitted in this interval.
                                let delta = total.delta(prev);
                                state.counted_since_total = counted.delta(delta);
                                delta.delta(counted)
                            }
                            _ if paired => continue,
                            _ => last.unwrap_or_else(|| total.delta(counted)),
                        }
                    }
                };
                if tokens.total() == 0 {
                    continue;
                }
                let sequence = total.unwrap_or(tokens);
                let key = format!(
                    "count:{}:{time}:{}:{}",
                    state.thread, sequence.input, sequence.output
                );
                if total.is_none() && !requests.contains_key(&key) {
                    state.counted_since_total = state.counted_since_total.sum(tokens);
                }
                let mut request = Request::new(time, state.model.clone(), owner, tokens)
                    .with_effort(&state.effort);
                if !conflicting_record && !paired {
                    request.infer(week);
                }
                insert_request(requests, key, request);
            }
            _ => {}
        }
    }
    Ok(ended_with_newline)
}

fn verified_prefix(file: &mut File, len: u64, digest: &[u8; 32]) -> io::Result<Option<Sha256>> {
    let mut prefix = HashReader {
        inner: file.take(len),
        hash: Sha256::new(),
    };
    let n = io::copy(&mut prefix, &mut io::sink())?;
    Ok((n == len && prefix.hash.clone().finalize()[..] == digest[..]).then_some(prefix.hash))
}

fn scan_single_file(
    path: PathBuf,
    folder_account: Option<Uuid>,
    mixed_desktop: bool,
    identities: &Identities,
    prior_cache: Option<&CachedFile>,
    scan_start_ns: i128,
    line: &mut Vec<u8>,
) -> io::Result<CachedFile> {
    let mut file = File::open(&path)?;
    let stamp = FileStamp::read(&file)?;
    let compressed = path.extension().is_some_and(|ext| ext == "zst");
    let mut hash = Sha256::new();
    let mut start = 0;
    // A rewritten file can have the same last record at the old boundary.
    // Reuse parser/identity state only after verifying the entire prefix.
    let mut resume = None;
    if let Some(prev) = prior_cache.filter(|prev| {
        !compressed
            && prev.ended_with_newline
            && prev.account == folder_account
            && prev.mixed_desktop == mixed_desktop
            && stamp.len > prev.stamp.len
            && prev.stamp.len != 0
    }) {
        if let Some(prefix_hash) = verified_prefix(&mut file, prev.stamp.len, &prev.digest)? {
            start = prev.stamp.len;
            hash = prefix_hash;
            resume = Some(prev);
        } else {
            file.rewind()?;
        }
    }
    let (mut state, mut requests) = match resume {
        Some(prev) => (prev.state.clone(), (*prev.requests).clone()),
        None => (
            RolloutState {
                effort: String::new(),
                account: folder_account,
                model: String::new(),
                // Keep fallback event IDs stable across compression and archival.
                thread: path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| {
                        n.strip_suffix(".jsonl.zst")
                            .or_else(|| n.strip_suffix(".jsonl"))
                    })
                    .unwrap_or_default()
                    .to_owned(),
                prior: None,
                counted_since_total: Tokens::default(),
                pending: None,
            },
            HashMap::new(),
        ),
    };
    // Hash and validate the on-disk bytes. A changed compressed file must
    // restart at the first frame, even when the old byte prefix is intact.
    let mut raw = HashReader {
        inner: (&mut file).take(stamp.len - start),
        hash,
    };
    let ended_with_newline = {
        let mut decoder;
        let input: &mut dyn Read = if compressed {
            decoder = zstd::stream::read::Decoder::new(&mut raw)?;
            &mut decoder
        } else {
            &mut raw
        };
        let mut reader = BufReader::with_capacity(128 * 1024, input);
        read_rollout_stream(
            &mut reader,
            folder_account,
            mixed_desktop,
            identities,
            &mut state,
            &mut requests,
            line,
        )?
    };
    let consumed = stamp.len - raw.inner.limit();
    let digest = raw.hash.finalize().into();
    stamp.validate_read(&mut file, consumed, &digest)?;
    Ok(CachedFile {
        path,
        stamp,
        scanned_at_ns: scan_start_ns,
        digest,
        ended_with_newline,
        account: folder_account,
        mixed_desktop,
        state,
        requests: Arc::new(requests),
    })
}

fn system_time_nanos(time: SystemTime) -> i128 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

#[cfg(windows)]
fn is_reparse_point(entry: &fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    entry
        .metadata()
        .map(|meta| (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
        .unwrap_or(true)
}

#[cfg(not(windows))]
fn is_reparse_point(_entry: &fs::DirEntry) -> bool {
    true
}

fn insert_request<K: std::hash::Hash + Eq>(
    requests: &mut HashMap<K, Request>,
    key: K,
    request: Request,
) {
    requests
        .entry(key)
        .and_modify(|previous| {
            if previous.account_id != request.account_id
                || (previous.weekly_inferred
                    && request.weekly_inferred
                    && previous.inferred_reset != request.inferred_reset)
            {
                previous.account_id = None;
                previous.weekly_inferred = false;
                previous.inferred_reset = None;
            } else if !request.weekly_inferred {
                previous.weekly_inferred = false;
                previous.inferred_reset = None;
            }
        })
        .or_insert(request);
}

#[derive(Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Identities {
    pub(crate) users: BTreeMap<String, Option<(Uuid, Option<String>)>>,
    windows: BTreeMap<String, Option<Uuid>>,
    #[serde(default)]
    weeks: BTreeMap<u64, Option<Uuid>>,
}

fn remember(map: &mut BTreeMap<String, Option<Uuid>>, key: String, id: Uuid) {
    map.entry(key)
        .and_modify(|old| {
            if *old != Some(id) {
                *old = None;
            }
        })
        .or_insert(Some(id));
}

pub fn reset_pair(observation: &crate::model::Observation) -> Option<(u64, u64)> {
    if observation.identity_unverified {
        return None;
    }
    let sample = crate::quota::usage_sample(observation)?;
    Some((sample.2?, sample.4?))
}

pub(crate) fn weekly_reading(obs: &crate::model::Observation) -> Option<u64> {
    if obs.identity_unverified
        || matches!(obs.state, crate::model::ConnectionState::IdentityMismatch)
    {
        return None;
    }
    let sample = crate::quota::usage_sample(obs)?;
    let windows = &obs.quota.as_ref()?.windows;
    if windows.len() != 1 || windows[0].duration_minutes != Some(10080) {
        return None;
    }
    let reset = sample.4?;
    (reset > sample.0 && reset - sample.0 <= 604860).then_some(reset)
}

impl Request {
    fn infer(&mut self, candidate: Option<(Uuid, u64)>) {
        if let Some((id, reset)) = candidate.filter(|(_, reset)| {
            let time = self.time.div_euclid(1000);
            time >= 0 && *reset > time as u64 && reset.saturating_sub(time as u64) <= 604860
        }) {
            self.account_id = Some(id);
            self.weekly_inferred = true;
            self.inferred_reset = Some(reset);
        }
    }
}

impl Identities {
    pub(crate) fn add_week(&mut self, reset: u64, id: Uuid) {
        self.weeks
            .entry(reset)
            .and_modify(|old| {
                if *old != Some(id) {
                    *old = None
                }
            })
            .or_insert(Some(id));
    }
    pub(crate) fn block_week(&mut self, reset: u64) {
        self.weeks.insert(reset, None);
    }
    fn week_owner(&self, reset: u64) -> Option<Uuid> {
        let candidate = self.weeks.get(&reset).copied().flatten()?;
        // An exact match is mandatory. Nearby conflicting owners only veto it.
        self.weeks
            .range(reset.saturating_sub(15)..=reset.saturating_add(15))
            .all(|(_, owner)| *owner == Some(candidate))
            .then_some(candidate)
    }
    fn single_week(&self, limits: &RateLimitsField, at_ms: i64) -> Option<(Uuid, u64)> {
        let RateLimitsField::NonNull(Some(x)) = limits else {
            return None;
        };
        if x.limit_id.as_deref() != Some("codex") {
            return None;
        }
        let window = match (&x.primary, &x.secondary) {
            (Some(w), None) | (None, Some(w)) if w.window_minutes == Some(10080) => w,
            _ => return None,
        };
        let reset = window.resets_at?;
        let at = u64::try_from(at_ms).ok()? / 1000;
        if reset <= at || reset - at > 604860 {
            return None;
        }
        Some((self.week_owner(reset)?, reset))
    }
    fn scoped_owner(&self, data: &RawPayload) -> Option<Uuid> {
        let user_id = valid_id_str(data.creator_user_id.as_deref())?;
        let (owner, workspace) = self.users.get(user_id)?.as_ref()?;
        for value in &data.workspace_ids {
            if !value.is_null() && Some(valid_id_str(value.as_str())?) != workspace.as_deref() {
                return None;
            }
        }
        Some(*owner)
    }
    #[cfg(test)]
    pub fn add_user(&mut self, user: &str, id: Uuid) {
        self.users
            .entry(user.to_owned())
            .and_modify(|v| {
                if *v != Some((id, None)) {
                    *v = None;
                }
            })
            .or_insert(Some((id, None)));
    }
    pub fn add_window(&mut self, (short, week): (u64, u64), id: Uuid) {
        // A dual-window observation cannot be treated as a single-window identity.
        self.weeks.insert(week, None);
        remember(&mut self.windows, format!("{short}/{week}"), id);
    }

    fn fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update((self.users.len() as u64).to_le_bytes());
        for (k, v) in &self.users {
            hasher.update(b"u");
            hasher.update((k.len() as u64).to_le_bytes());
            hasher.update(k.as_bytes());
            if let Some((id, workspace)) = v {
                let bytes = workspace.as_deref().unwrap_or_default().as_bytes();
                hasher.update((bytes.len() as u64).to_le_bytes());
                hasher.update(bytes);
                hasher.update([1u8]);
                hasher.update(id.as_bytes());
            } else {
                hasher.update([0u8]);
            }
        }
        hasher.update((self.windows.len() as u64).to_le_bytes());
        for (k, v) in &self.windows {
            hasher.update(b"w");
            hasher.update((k.len() as u64).to_le_bytes());
            hasher.update(k.as_bytes());
            if let Some(id) = v {
                hasher.update([1u8]);
                hasher.update(id.as_bytes());
            } else {
                hasher.update([0u8]);
            }
        }
        hasher.update(b"weekly-v1");
        for (week, owner) in &self.weeks {
            hasher.update(week.to_le_bytes());
            hasher.update(owner.unwrap_or_default().as_bytes());
        }
        data_encoding::HEXLOWER.encode(&hasher.finalize())
    }

    fn window_owner_raw(&self, limits: &RateLimitsField, at_ms: i64) -> Option<Uuid> {
        let RateLimitsField::NonNull(Some(limits)) = limits else {
            return None;
        };
        if limits.limit_id.as_deref() != Some("codex") {
            return None;
        }
        let reset = |minutes: u64| {
            let window = [limits.primary.as_ref(), limits.secondary.as_ref()]
                .into_iter()
                .flatten()
                .find(|w| w.window_minutes == Some(minutes))?;
            let end = window.resets_at?;
            let at = u64::try_from(at_ms).ok()? / 1000;
            (end > at && end <= at + minutes * 60 + 60).then_some(end)
        };
        let key = format!("{}/{}", reset(300)?, reset(10080)?);
        self.windows.get(&key).copied().flatten()
    }

    // A session can outlive multiple desktop logins. Its creator is not the
    // owner of every subsequent request. Require both reset timestamps.
    #[cfg(test)]
    fn window_owner(&self, limits: &Value, at_ms: i64) -> Option<Uuid> {
        if limits["limit_id"] != "codex" {
            return None;
        }
        let reset = |minutes: u64| {
            let window = [&limits["primary"], &limits["secondary"]]
                .into_iter()
                .find(|w| w["window_minutes"].as_u64() == Some(minutes))?;
            let end = window["resets_at"].as_u64()?;
            let at = u64::try_from(at_ms).ok()? / 1000;
            (end > at && end <= at + minutes * 60 + 60).then_some(end)
        };
        let key = format!("{}/{}", reset(300)?, reset(10080)?);
        self.windows.get(&key).copied().flatten()
    }
}

// --- Serde helpers for Arc<Vec<T>> (wire-compatible with Vec<T>) ---

mod arc_vec {
    use super::*;

    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Arc<Vec<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.as_ref().serialize(serializer)
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<Vec<T>>, D::Error> {
        Vec::<T>::deserialize(deserializer).map(Arc::new)
    }
}

// --- Local-time bucket calculation & daily query rollup ---

struct LocalBucketRange {
    lo_ms: i64,
    hi_ms: i64,
    key: String,
    dst_safe: bool,
}

fn format_local_key(local: DateTime<Local>, hourly: bool) -> String {
    let year = local.year();
    if !(0..=9999).contains(&year) {
        return if hourly {
            local.format("%Y-%m-%dT%H:00").to_string()
        } else {
            local.format("%Y-%m-%d").to_string()
        };
    }
    if hourly {
        format!(
            "{:04}-{:02}-{:02}T{:02}:00",
            year,
            local.month(),
            local.day(),
            local.hour()
        )
    } else {
        format!("{:04}-{:02}-{:02}", year, local.month(), local.day())
    }
}

fn local_bucket_for(time_ms: i64, hourly: bool) -> Option<LocalBucketRange> {
    let utc = DateTime::from_timestamp_millis(time_ms)?;
    let local = utc.with_timezone(&Local);
    let key = format_local_key(local, hourly);
    let off = i64::from(local.offset().local_minus_utc());
    let bucket_secs: i64 = if hourly { 3600 } else { 86_400 };
    let local_sec = time_ms.div_euclid(1000).saturating_add(off);
    let bucket_start_local = local_sec - local_sec.rem_euclid(bucket_secs);
    let cand_lo_ms = bucket_start_local.saturating_sub(off).saturating_mul(1000);
    let cand_hi_ms = bucket_start_local
        .saturating_add(bucket_secs)
        .saturating_sub(off)
        .saturating_mul(1000);

    // Verify constant local UTC offset at both endpoints of [cand_lo_ms, cand_hi_ms).
    let lo_ok = DateTime::from_timestamp_millis(cand_lo_ms)
        .is_some_and(|dt| i64::from(dt.with_timezone(&Local).offset().local_minus_utc()) == off);
    let hi_ok = cand_hi_ms > cand_lo_ms
        && DateTime::from_timestamp_millis(cand_hi_ms - 1).is_some_and(|dt| {
            i64::from(dt.with_timezone(&Local).offset().local_minus_utc()) == off
        });
    if lo_ok && hi_ok {
        Some(LocalBucketRange {
            lo_ms: cand_lo_ms,
            hi_ms: cand_hi_ms,
            key,
            dst_safe: true,
        })
    } else {
        // Rare DST transition day/hour: keep single-timestamp validity so caller falls back safely.
        Some(LocalBucketRange {
            lo_ms: time_ms,
            hi_ms: time_ms.saturating_add(1),
            key,
            dst_safe: false,
        })
    }
}

struct DayCell {
    account_id: Option<Uuid>,
    model_idx: u32,
    totals: Totals,
}

struct DayBlock {
    lo_ms: i64,
    hi_ms: i64,
    key: String,
    req_start: usize,
    req_end: usize,
    cells: Vec<DayCell>,
}

struct DailyRollup {
    models: Vec<String>,
    blocks: Vec<DayBlock>,
    tz_probes: Vec<(i64, i32)>,
}

impl DailyRollup {
    fn build(requests: &[Request]) -> Option<Self> {
        // Ensure descending timestamp order so contiguous day blocks are valid.
        if requests.windows(2).any(|w| w[0].time < w[1].time) {
            return None;
        }
        let mut tz_probes = Vec::new();
        let mut models: Vec<String> = Vec::new();
        let mut model_map: HashMap<&str, u32> = HashMap::new();
        let mut blocks: Vec<DayBlock> = Vec::new();

        let mut i = 0usize;
        while i < requests.len() {
            let range = local_bucket_for(requests[i].time, false)?;
            let block_start = i;
            let mut cells: Vec<DayCell> = Vec::new();
            let mut cell_lookup: HashMap<(Option<Uuid>, u32), usize> = HashMap::new();
            let mut last_model: Option<(&str, u32)> = None;
            let mut last_cell_key: Option<(Option<Uuid>, u32, usize)> = None;
            let mut block_lo_ms = range.lo_ms;
            let mut block_hi_ms = range.hi_ms;

            while i < requests.len() {
                let req = &requests[i];
                let in_block = if range.dst_safe {
                    req.time >= range.lo_ms && req.time < range.hi_ms
                } else {
                    DateTime::from_timestamp_millis(req.time).is_some_and(|dt| {
                        format_local_key(dt.with_timezone(&Local), false) == range.key
                    })
                };
                if !in_block {
                    break;
                }
                if !range.dst_safe {
                    block_lo_ms = block_lo_ms.min(req.time);
                    block_hi_ms = block_hi_ms.max(req.time.saturating_add(1));
                }
                let model_idx = if let Some((prev_name, prev_idx)) = last_model {
                    if prev_name == req.model.as_str() {
                        prev_idx
                    } else {
                        let idx = *model_map.entry(req.model.as_str()).or_insert_with(|| {
                            let id = models.len() as u32;
                            models.push(req.model.clone());
                            id
                        });
                        last_model = Some((req.model.as_str(), idx));
                        idx
                    }
                } else {
                    let idx = *model_map.entry(req.model.as_str()).or_insert_with(|| {
                        let id = models.len() as u32;
                        models.push(req.model.clone());
                        id
                    });
                    last_model = Some((req.model.as_str(), idx));
                    idx
                };

                let cell_idx = if let Some((acc, m, idx)) = last_cell_key {
                    if acc == req.account_id && m == model_idx {
                        idx
                    } else {
                        let idx = *cell_lookup
                            .entry((req.account_id, model_idx))
                            .or_insert_with(|| {
                                let pos = cells.len();
                                cells.push(DayCell {
                                    account_id: req.account_id,
                                    model_idx,
                                    totals: Totals::default(),
                                });
                                pos
                            });
                        last_cell_key = Some((req.account_id, model_idx, idx));
                        idx
                    }
                } else {
                    let idx = *cell_lookup
                        .entry((req.account_id, model_idx))
                        .or_insert_with(|| {
                            let pos = cells.len();
                            cells.push(DayCell {
                                account_id: req.account_id,
                                model_idx,
                                totals: Totals::default(),
                            });
                            pos
                        });
                    last_cell_key = Some((req.account_id, model_idx, idx));
                    idx
                };
                cells[cell_idx].totals.add(req);
                i += 1;
            }
            // A zone change can affect only a few historical dates. Probe
            // both ends of every populated day, including short DST days.
            for ms in [requests[block_start].time, requests[i - 1].time] {
                if tz_probes.last().is_none_or(|&(t, _)| t != ms) {
                    let offset = DateTime::from_timestamp_millis(ms)?
                        .with_timezone(&Local)
                        .offset()
                        .local_minus_utc();
                    tz_probes.push((ms, offset));
                }
            }
            blocks.push(DayBlock {
                lo_ms: block_lo_ms,
                hi_ms: block_hi_ms,
                key: range.key,
                req_start: block_start,
                req_end: i,
                cells,
            });
        }

        Some(Self {
            models,
            blocks,
            tz_probes,
        })
    }

    fn matches_current_timezone(&self) -> bool {
        self.tz_probes.iter().all(|&(ms, expected)| {
            DateTime::from_timestamp_millis(ms)
                .is_some_and(|dt| dt.with_timezone(&Local).offset().local_minus_utc() == expected)
        })
    }
}

#[derive(Default, Deserialize, Serialize)]
pub struct Index {
    #[serde(with = "arc_vec")]
    requests: Arc<Vec<Request>>,
    files: u64,
    pub inaccessible: u64,
    scanned_at: i64,
    #[serde(skip)]
    identities_fingerprint: String,
    #[serde(skip)]
    file_cache: Arc<Vec<CachedFile>>,
    #[serde(skip)]
    daily_rollup: OnceLock<Option<Arc<DailyRollup>>>,
}

pub(crate) fn desktop_folders(home: Option<&Path>) -> Vec<PathBuf> {
    ["sessions", "archived_sessions"]
        .into_iter()
        .filter_map(|name| home?.join(name).canonicalize().ok())
        .collect()
}

struct DiscoveredFile {
    path: PathBuf,
    account: Option<Uuid>,
    mixed_desktop: bool,
}

impl Index {
    pub(crate) fn last_by_account(&self) -> std::collections::BTreeMap<Uuid, u64> {
        let mut out = std::collections::BTreeMap::new();
        for r in self.requests.iter().rev() {
            if let Some(id) = r.account_id {
                let at = r.time.max(0) as u64 / 1000;
                let prev = out.entry(id).or_insert(0);
                *prev = at.max(*prev);
            }
        }
        out
    }
    pub fn has_event_keys(&self) -> bool {
        !self.identities_fingerprint.is_empty()
    }

    pub fn is_recent(&self, max_age: Duration) -> bool {
        let age = Local::now()
            .timestamp_millis()
            .saturating_sub(self.scanned_at);
        age >= 0 && (age as u128) < max_age.as_millis()
    }

    #[cfg(test)]
    pub fn account_totals(&self) -> BTreeMap<Uuid, Totals> {
        let mut totals_map = HashMap::<Uuid, Totals>::new();
        let mut last: Option<(Uuid, Totals)> = None;
        for request in self.requests.iter() {
            let Some(id) = request.account_id else {
                continue;
            };
            if let Some((last_id, ref mut acc)) = last {
                if last_id == id {
                    acc.add(request);
                    continue;
                }
                totals_map.entry(last_id).or_default().merge(acc);
            }
            let mut acc = Totals::default();
            acc.add(request);
            last = Some((id, acc));
        }
        if let Some((last_id, acc)) = last {
            totals_map.entry(last_id).or_default().merge(&acc);
        }
        totals_map.into_iter().collect()
    }

    pub fn shares_snapshot(&self, previous: &Self) -> bool {
        Arc::ptr_eq(&self.requests, &previous.requests)
    }

    #[cfg(test)]
    pub fn scan(sources: &[Source], managed: &[Source], identities: &Identities) -> Self {
        Self::scan_with_cache(None, sources, managed, identities)
    }

    #[cfg(test)]
    fn scan_with_cache(
        previous: Option<&Self>,
        sources: &[Source],
        managed: &[Source],
        identities: &Identities,
    ) -> Self {
        Self::try_scan_with_cache(previous, sources, managed, identities).unwrap()
    }

    pub fn try_scan_with_cache(
        previous: Option<&Self>,
        sources: &[Source],
        managed: &[Source],
        identities: &Identities,
    ) -> io::Result<Self> {
        let scan_start_ns = system_time_nanos(SystemTime::now());
        let identities_fingerprint = identities.fingerprint();
        let prev_usable = previous.filter(|prev| {
            !prev.identities_fingerprint.is_empty()
                && prev.identities_fingerprint == identities_fingerprint
        });
        let mut prev_by_path: HashMap<&Path, &CachedFile> = prev_usable
            .map(|prev| {
                prev.file_cache
                    .iter()
                    .map(|entry| (entry.path.as_path(), entry))
                    .collect()
            })
            .unwrap_or_default();

        let mut discovered = Vec::new();
        let mut inaccessible = 0u64;
        let mut scanned = HashSet::new();
        let desktop = desktop_folders(crate::codex::local_home().as_deref());
        for source in sources.iter().chain(managed) {
            let Ok(root) = fs::canonicalize(&source.folder) else {
                inaccessible += 1;
                continue;
            };
            let mut directories = vec![(root.clone(), true)];
            while let Some((directory, already_canonical)) = directories.pop() {
                if !scanned.insert(directory.clone()) {
                    continue;
                }
                let Ok(entries) = fs::read_dir(&directory) else {
                    // Match original: a child subdir whose canonicalize() would fail is skipped silently.
                    if already_canonical || directory.canonicalize().is_ok() {
                        inaccessible += 1;
                    }
                    continue;
                };
                for entry in entries {
                    let Ok(entry) = entry else {
                        inaccessible += 1;
                        continue;
                    };
                    let Ok(kind) = entry.file_type() else {
                        inaccessible += 1;
                        continue;
                    };
                    if kind.is_dir() {
                        if !is_reparse_point(&entry) {
                            directories.push((directory.join(entry.file_name()), false));
                        } else if let Ok(path) = entry.path().canonicalize() {
                            if path.starts_with(&root) {
                                directories.push((path, true));
                            }
                        }
                    } else if kind.is_file()
                        && entry.file_name().to_str().is_some_and(|name| {
                            name.starts_with("rollout-")
                                && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))
                        })
                    {
                        let path = directory.join(entry.file_name());
                        let account = managed
                            .iter()
                            .find(|owner| path.starts_with(&owner.folder))
                            .map_or(source.account_id, |owner| owner.account_id);
                        let mixed_desktop = account.is_none()
                            && (source.id.is_nil()
                                || desktop.iter().any(|root| path.starts_with(root)));
                        discovered.push(DiscoveredFile {
                            path,
                            account,
                            mixed_desktop,
                        });
                    }
                }
            }
        }

        // Partition files into cache hits vs. files requiring parsing (fresh or append-delta).
        enum Slot<'a> {
            Cached(&'a CachedFile),
            Pending(usize),
        }
        let mut slots = Vec::with_capacity(discovered.len());
        let mut to_parse: Vec<(DiscoveredFile, Option<&CachedFile>)> = Vec::new();
        for item in discovered {
            if let Some(cached) = prev_by_path.remove(item.path.as_path()) {
                if cached.matches_metadata(&item) {
                    slots.push(Slot::Cached(cached));
                    continue;
                }
                let parse_idx = to_parse.len();
                to_parse.push((item, Some(cached)));
                slots.push(Slot::Pending(parse_idx));
            } else {
                let parse_idx = to_parse.len();
                to_parse.push((item, None));
                slots.push(Slot::Pending(parse_idx));
            }
        }

        if let Some(prev) = prev_usable {
            if to_parse.is_empty() && prev_by_path.is_empty() && prev.inaccessible == inaccessible {
                let daily_rollup = OnceLock::new();
                if let Some(existing) = prev.daily_rollup.get() {
                    let _ = daily_rollup.set(existing.as_ref().map(Arc::clone));
                }
                return Ok(Self {
                    requests: Arc::clone(&prev.requests),
                    files: prev.files,
                    inaccessible,
                    scanned_at: Local::now().timestamp_millis(),
                    identities_fingerprint,
                    file_cache: Arc::clone(&prev.file_cache),
                    daily_rollup,
                });
            }
        }

        let parse = |(item, prev): &(DiscoveredFile, Option<&CachedFile>), line: &mut Vec<u8>| {
            let attempt = |prior, buf: &mut Vec<u8>| {
                scan_single_file(
                    item.path.clone(),
                    item.account,
                    item.mixed_desktop,
                    identities,
                    prior,
                    scan_start_ns,
                    buf,
                )
            };
            match attempt(*prev, line) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => attempt(None, line),
                result => result,
            }
        };
        let mut parsed_slots: Vec<Option<io::Result<CachedFile>>> =
            (0..to_parse.len()).map(|_| None).collect();
        if to_parse.len() > 2 {
            let threads = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .min(8);
            let chunk_size = to_parse.len().div_ceil(threads);
            std::thread::scope(|scope| {
                for (items, results) in to_parse
                    .chunks(chunk_size)
                    .zip(parsed_slots.chunks_mut(chunk_size))
                {
                    let _ = std::thread::Builder::new().spawn_scoped(scope, move || {
                        let mut line = Vec::with_capacity(4096);
                        for (item, dst) in items.iter().zip(results) {
                            *dst = Some(parse(item, &mut line));
                        }
                    });
                }
            });
        }
        // Small batches and any workers the OS couldn't start run on this thread.
        let mut line = Vec::new();
        let mut next_cache = Vec::with_capacity(slots.len());

        for slot in slots {
            let entry = match slot {
                Slot::Cached(cached) => Ok(cached.clone()),
                Slot::Pending(idx) => parsed_slots[idx]
                    .take()
                    .unwrap_or_else(|| parse(&to_parse[idx], &mut line)),
            };
            match entry {
                Ok(cached) => next_cache.push(cached),
                // A changing file has already been retried. Skip only that file.
                Err(_) => {
                    inaccessible += 1;
                }
            }
        }

        let files = next_cache.len() as u64;
        // Borrow deduplication keys; the file cache already owns them.
        let mut requests = HashMap::new();
        for cached in &next_cache {
            for (key, req) in cached.requests.iter() {
                insert_request(&mut requests, key.as_str(), req.clone());
            }
            if let Some((key, req, _)) = &cached.state.pending {
                insert_request(&mut requests, key.as_str(), req.clone());
            }
        }
        let mut requests: Vec<_> = requests
            .into_iter()
            .map(|(key, mut request)| {
                // Only hash after resolving conflicting owners across all sources.
                request
                    .ledger_id
                    .copy_from_slice(&Sha256::digest(key.as_bytes())[..16]);
                request
            })
            .collect();
        Self::sort_requests(&mut requests);

        let daily_rollup = OnceLock::new();
        let _ = daily_rollup.set(DailyRollup::build(&requests).map(Arc::new));

        Ok(Self {
            requests: Arc::new(requests),
            files,
            inaccessible,
            scanned_at: Local::now().timestamp_millis(),
            identities_fingerprint,
            file_cache: Arc::new(next_cache),
            daily_rollup,
        })
    }

    fn sort_requests(requests: &mut [Request]) {
        requests.sort_unstable_by(|a, b| {
            b.time
                .cmp(&a.time)
                .then(a.model.cmp(&b.model))
                .then(a.input.cmp(&b.input))
                .then(a.account_id.cmp(&b.account_id))
                .then(a.output.cmp(&b.output))
                .then(a.cached_input.cmp(&b.cached_input))
                .then(a.cache_write.cmp(&b.cache_write))
                .then_with(|| {
                    a.estimated_cost
                        .partial_cmp(&b.estimated_cost)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });
    }

    pub fn query(&self, query: &Query) -> LocalUsage {
        if !query.hourly {
            let rollup = self
                .daily_rollup
                .get_or_init(|| DailyRollup::build(&self.requests).map(Arc::new));
            if let Some(rollup) = rollup.as_deref().filter(|r| r.matches_current_timezone()) {
                return self.query_via_daily_rollup(query, rollup);
            }
        }
        self.query_linear(query)
    }

    fn query_via_daily_rollup(&self, query: &Query, rollup: &DailyRollup) -> LocalUsage {
        let mut totals = Totals::default();
        let mut buckets = BTreeMap::<String, Totals>::new();
        let mut accounts_map = HashMap::<Uuid, Totals>::new();
        let mut models_totals = vec![Totals::default(); rollup.models.len()];
        let mut model_seen = vec![false; rollup.models.len()];
        let mut unknown = Totals::default();

        let target_model_idx: Option<Option<u32>> = query.model.as_deref().map(|target| {
            rollup
                .models
                .iter()
                .position(|name| name == target)
                .map(|idx| idx as u32)
        });
        let skip = (query.page as usize).saturating_mul(50);
        let mut logs = Vec::new();
        let mut seen_for_logs = 0u64;

        for block in &rollup.blocks {
            if let Some(from) = query.from {
                if block.hi_ms <= from {
                    break;
                }
                if block.lo_ms < from {
                    // Partial boundary day containing `from`: scan only the matching slice.
                    let mut day_totals = Totals::default();
                    for req in &self.requests[block.req_start..block.req_end] {
                        if req.time < from {
                            break;
                        }
                        if !query
                            .account
                            .is_none_or(|account| req.account_id == Some(account))
                            || (query.unassigned && req.account_id.is_some())
                        {
                            continue;
                        }
                        if let Some(pos) = rollup.models.iter().position(|m| m == &req.model) {
                            model_seen[pos] = true;
                            if query.model.as_deref().is_some_and(|m| m != req.model) {
                                continue;
                            }
                            if seen_for_logs >= skip as u64 && logs.len() < 50 {
                                logs.push(req.clone());
                            }
                            seen_for_logs += 1;
                            totals.add(req);
                            day_totals.add(req);
                            if let Some(acc) = req.account_id {
                                accounts_map.entry(acc).or_default().add(req);
                            } else {
                                unknown.add(req);
                            }
                            models_totals[pos].add(req);
                        }
                    }
                    if day_totals.requests > 0 {
                        buckets
                            .entry(block.key.clone())
                            .or_default()
                            .merge(&day_totals);
                    }
                    break;
                }
            }

            // Full day strictly inside range: aggregate from compact pre-computed cells!
            let mut day_totals = Totals::default();
            for cell in &block.cells {
                if !query
                    .account
                    .is_none_or(|account| cell.account_id == Some(account))
                    || (query.unassigned && cell.account_id.is_some())
                {
                    continue;
                }
                model_seen[cell.model_idx as usize] = true;
                if let Some(target_opt) = target_model_idx {
                    if target_opt != Some(cell.model_idx) {
                        continue;
                    }
                }
                day_totals.merge(&cell.totals);
                totals.merge(&cell.totals);
                if let Some(acc) = cell.account_id {
                    accounts_map.entry(acc).or_default().merge(&cell.totals);
                } else {
                    unknown.merge(&cell.totals);
                }
                models_totals[cell.model_idx as usize].merge(&cell.totals);
            }
            if day_totals.requests > 0 {
                let day_count = day_totals.requests;
                buckets
                    .entry(block.key.clone())
                    .or_default()
                    .merge(&day_totals);
                // Collect logs ONLY from the day(s) overlapping [skip, skip + 50).
                if logs.len() < 50 && seen_for_logs + day_count > skip as u64 {
                    let mut local_seen = seen_for_logs;
                    for req in &self.requests[block.req_start..block.req_end] {
                        if !query
                            .account
                            .is_none_or(|account| req.account_id == Some(account))
                            || (query.unassigned && req.account_id.is_some())
                            || query.model.as_deref().is_some_and(|m| m != req.model)
                        {
                            continue;
                        }
                        if local_seen >= skip as u64 {
                            logs.push(req.clone());
                            if logs.len() == 50 {
                                break;
                            }
                        }
                        local_seen += 1;
                    }
                }
                seen_for_logs += day_count;
            }
        }

        let mut models = BTreeMap::<String, Totals>::new();
        let mut model_options = Vec::new();
        for (idx, name) in rollup.models.iter().enumerate() {
            if model_seen[idx] {
                model_options.push(name.clone());
            }
            if models_totals[idx].requests > 0 {
                models.insert(name.clone(), models_totals[idx].clone());
            }
        }
        model_options.sort_unstable();

        LocalUsage {
            totals,
            buckets,
            accounts: accounts_map.into_iter().collect(),
            unassigned: unknown,
            models,
            model_options,
            logs,
            files: self.files,
            inaccessible: self.inaccessible,
            scanned_at: self.scanned_at,
        }
    }

    fn query_linear(&self, query: &Query) -> LocalUsage {
        let mut totals = Totals::default();
        let mut buckets = BTreeMap::<String, Totals>::new();
        let mut accounts_map = HashMap::<Uuid, Totals>::new();
        let mut models_map = HashMap::<&str, Totals>::new();
        let mut model_options_set = HashSet::<&str>::new();
        let mut unknown = Totals::default();
        let mut logs = Vec::new();
        let skip = (query.page as usize).saturating_mul(50);

        let mut cur_bucket: Option<(i64, i64, String, Totals)> = None;
        let mut last_model_opt: Option<&str> = None;

        for request in self
            .requests
            .iter()
            .take_while(|request| query.from.is_none_or(|from| request.time >= from))
        {
            if !query
                .account
                .is_none_or(|account| request.account_id == Some(account))
                || (query.unassigned && request.account_id.is_some())
            {
                continue;
            }
            let model_str = request.model.as_str();
            if last_model_opt != Some(model_str) {
                model_options_set.insert(model_str);
                last_model_opt = Some(model_str);
            }
            if query
                .model
                .as_deref()
                .is_some_and(|model| model != model_str)
            {
                continue;
            }
            if totals.requests >= skip as u64 && logs.len() < 50 {
                logs.push(request.clone());
            }
            totals.add(request);

            // Fast local-time range-cached bucket accumulation.
            let hit = if let Some((lo, hi, _, ref mut bucket_totals)) = cur_bucket {
                if request.time >= lo && request.time < hi {
                    bucket_totals.add(request);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if !hit {
                if let Some((_, _, key, bucket_totals)) = cur_bucket.take() {
                    buckets.entry(key).or_default().merge(&bucket_totals);
                }
                if let Some(range) = local_bucket_for(request.time, query.hourly) {
                    if range.dst_safe {
                        let mut bucket_totals = Totals::default();
                        bucket_totals.add(request);
                        cur_bucket = Some((range.lo_ms, range.hi_ms, range.key, bucket_totals));
                    } else {
                        buckets.entry(range.key).or_default().add(request);
                    }
                }
            }

            if let Some(account) = request.account_id {
                accounts_map.entry(account).or_default().add(request);
            } else {
                unknown.add(request);
            }
            models_map.entry(model_str).or_default().add(request);
        }

        if let Some((_, _, key, bucket_totals)) = cur_bucket {
            buckets.entry(key).or_default().merge(&bucket_totals);
        }

        let mut model_options: Vec<String> =
            model_options_set.into_iter().map(str::to_string).collect();
        model_options.sort_unstable();
        let models: BTreeMap<String, Totals> = models_map
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();

        LocalUsage {
            totals,
            buckets,
            accounts: accounts_map.into_iter().collect(),
            unassigned: unknown,
            models,
            model_options,
            logs,
            files: self.files,
            inaccessible: self.inaccessible,
            scanned_at: self.scanned_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Query {
    pub from: Option<i64>,
    pub account: Option<Uuid>,
    pub unassigned: bool,
    pub model: Option<String>,
    pub hourly: bool,
    pub page: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptSummary {
    accounts: BTreeMap<Uuid, Totals>,
    unassigned: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    requests: u64,
    weekly_inferred: u64,
    tokens: u64,
    input: u64,
    cached_input: u64,
    // Integer nanodollars keep sums independent of grouping and scan order.
    #[serde(rename = "cost", serialize_with = "serialize_cost")]
    cost_nanos: u128,
    priced_requests: u64,
}

fn serialize_cost<S: Serializer>(nanos: &u128, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64(*nanos as f64 / 1_000_000_000.0)
}

impl Totals {
    fn add(&mut self, request: &Request) {
        self.requests += 1;
        self.weekly_inferred += u64::from(request.weekly_inferred);
        self.tokens = self
            .tokens
            .saturating_add(request.input)
            .saturating_add(request.output);
        self.input = self.input.saturating_add(request.input);
        self.cached_input = self.cached_input.saturating_add(request.cached_input);
        if let Some(cost) = request.estimated_cost {
            self.priced_requests += 1;
            self.cost_nanos = self
                .cost_nanos
                .saturating_add((cost * 1_000_000_000.0).round() as u128);
        }
    }

    fn merge(&mut self, other: &Totals) {
        self.requests = self.requests.saturating_add(other.requests);
        self.weekly_inferred = self.weekly_inferred.saturating_add(other.weekly_inferred);
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.input = self.input.saturating_add(other.input);
        self.cached_input = self.cached_input.saturating_add(other.cached_input);
        self.priced_requests = self.priced_requests.saturating_add(other.priced_requests);
        self.cost_nanos = self.cost_nanos.saturating_add(other.cost_nanos);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalUsage {
    totals: Totals,
    buckets: BTreeMap<String, Totals>,
    accounts: BTreeMap<Uuid, Totals>,
    unassigned: Totals,
    models: BTreeMap<String, Totals>,
    model_options: Vec<String>,
    logs: Vec<Request>,
    files: u64,
    inaccessible: u64,
    scanned_at: i64,
}

#[cfg(test)]
mod regressions;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn weekly_only_needs_a_unique_exact_verified_reset() {
        let owner = Uuid::new_v4();
        let other = Uuid::new_v4();
        let mut ids = Identities::default();
        let reset = 604800;
        let week = || {
            Some(RawWindow {
                window_minutes: Some(10080),
                resets_at: Some(reset),
            })
        };
        let raw = |label: &str, second| {
            RateLimitsField::NonNull(Some(RawRateLimits {
                limit_id: Some(label.into()),
                primary: week(),
                secondary: second,
            }))
        };
        let limits = raw("codex", None);
        assert_eq!(ids.single_week(&limits, 1000), None);
        ids.add_week(reset, owner);
        ids.add_week(reset, owner);
        assert_eq!(ids.single_week(&limits, 1000), Some((owner, reset)));
        assert_eq!(ids.single_week(&limits, reset as i64 * 1000), None);
        assert_eq!(ids.single_week(&raw("other", None), 1000), None);
        assert_eq!(
            ids.single_week(
                &raw(
                    "codex",
                    Some(RawWindow {
                        window_minutes: Some(300),
                        resets_at: None
                    })
                ),
                1000
            ),
            None
        );
        ids.add_week(reset - 1, other);
        assert_eq!(ids.single_week(&limits, 1000), None);
        let mut dual = Identities::default();
        dual.add_week(reset, owner);
        dual.add_window((17000, reset), owner);
        assert_eq!(dual.single_week(&limits, 1000), None);
    }

    #[test]
    fn weekly_scan_does_not_assign_conflicting_or_unpaired_responses() {
        use serde_json::json;
        let mut ids = Identities::default();
        let owner = Uuid::new_v4();
        let reset = 1700001000;
        let dir = tempfile::tempdir().unwrap();
        let source = Source {
            id: Uuid::nil(),
            folder: dir.path().to_owned(),
            account_id: None,
        };
        let record = |at: &str, id: &str| json!({"type":"token_usage_record","timestamp":at,"payload":{"response_id":id,"model":"gpt-5.6","usage":{"input_tokens":8,"output_tokens":2}}});
        let count = |at: &str, n: u64| json!({"type":"event_msg","timestamp":at,"payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":n,"output_tokens":2},"total_token_usage":{"input_tokens":n,"output_tokens":2}},"rate_limits":{"limit_id":"codex","secondary":{"window_minutes":10080,"resets_at":reset}}}});
        let first = "2023-11-14T22:13:20Z";
        let second = "2023-11-14T22:13:21Z";
        let third = "2023-11-14T22:13:22Z";
        let events = [
            record(first, "t001"),
            count(first, 8),
            record(second, "t002"),
            count(second, 7),
            record(third, "t003"),
        ];
        std::fs::write(
            dir.path().join("rollout-week.jsonl"),
            events.iter().map(|e| format!("{e}\n")).collect::<String>(),
        )
        .unwrap();
        let scan = |ids: &Identities, previous| {
            Index::try_scan_with_cache(previous, std::slice::from_ref(&source), &[], ids).unwrap()
        };
        let old = scan(&ids, None);
        assert!(old.requests.iter().all(|r| r.account_id.is_none()));
        ids.add_week(reset, owner);
        let current = scan(&ids, Some(&old));
        assert_eq!(current.requests.len(), old.requests.len());
        assert_eq!(
            current
                .requests
                .iter()
                .filter(|r| r.account_id.is_some())
                .count(),
            1
        );
        assert!(current
            .requests
            .iter()
            .any(|r| r.time == 1700000000000 && r.account_id == Some(owner) && r.weekly_inferred));
        ids.add_week(reset, Uuid::new_v4());
        let after = scan(&ids, Some(&current));
        assert!(after.requests.iter().all(|r| r.account_id.is_none()));
    }

    #[test]
    fn quota_windows_require_two_unique_unexpired_matches() {
        let mut owners = Identities::default();
        let account = Uuid::new_v4();
        let mut limits = serde_json::json!({
            "limit_id": "codex",
            "primary": {"window_minutes":300, "resets_at": 18000},
            "secondary": {"window_minutes":10080, "resets_at": 604800}
        });
        owners.add_window((18000, 604799), account);
        assert_eq!(owners.window_owner(&limits, 1000), None);
        owners.add_window((18000, 604800), account);
        owners.add_window((18000, 604800), account);
        assert_eq!(owners.window_owner(&limits, 1000), Some(account));
        assert_eq!(owners.window_owner(&limits, 18000000), None);
        limits["limit_id"] = serde_json::json!("other");
        assert_eq!(owners.window_owner(&limits, 1000), None);
        limits["limit_id"] = serde_json::json!("codex");
        owners.add_window((18000, 604800), Uuid::new_v4());
        assert_eq!(owners.window_owner(&limits, 1000), None);
    }

    // Reference baseline implementation of query for strict equivalence verification.
    fn reference_query(index: &Index, query: &Query) -> LocalUsage {
        let mut totals = Totals::default();
        let mut buckets = BTreeMap::<String, Totals>::new();
        let mut accounts = BTreeMap::<Uuid, Totals>::new();
        let mut models = BTreeMap::<String, Totals>::new();
        let mut model_options = BTreeSet::new();
        let mut unknown = Totals::default();
        let mut logs = Vec::new();
        let skip = (query.page as usize).saturating_mul(50);
        let in_range = index
            .requests
            .iter()
            .take_while(|request| query.from.is_none_or(|from| request.time >= from));
        for request in in_range.filter(|request| {
            query
                .account
                .is_none_or(|account| request.account_id == Some(account))
                && (!query.unassigned || request.account_id.is_none())
        }) {
            model_options.insert(request.model.as_str());
            if query
                .model
                .as_ref()
                .is_some_and(|model| model != &request.model)
            {
                continue;
            }
            if totals.requests >= skip as u64 && logs.len() < 50 {
                logs.push(request.clone());
            }
            totals.add(request);
            if let Some(date) = DateTime::from_timestamp_millis(request.time) {
                let date = date.with_timezone(&Local);
                let key = if query.hourly {
                    date.format("%Y-%m-%dT%H:00").to_string()
                } else {
                    date.format("%Y-%m-%d").to_string()
                };
                buckets.entry(key).or_default().add(request);
            }
            if let Some(account) = request.account_id {
                accounts.entry(account).or_default().add(request);
            } else {
                unknown.add(request);
            }
            models
                .entry(request.model.clone())
                .or_default()
                .add(request);
        }
        LocalUsage {
            totals,
            buckets,
            accounts,
            unassigned: unknown,
            models,
            model_options: model_options.into_iter().map(str::to_string).collect(),
            logs,
            files: index.files,
            inaccessible: index.inaccessible,
            scanned_at: index.scanned_at,
        }
    }

    fn assert_totals_eq(a: &Totals, b: &Totals) {
        assert_eq!(a.requests, b.requests);
        assert_eq!(a.tokens, b.tokens);
        assert_eq!(a.input, b.input);
        assert_eq!(a.cached_input, b.cached_input);
        assert_eq!(a.priced_requests, b.priced_requests);
        assert_eq!(a.cost_nanos, b.cost_nanos);
    }

    fn assert_usage_eq(a: &LocalUsage, b: &LocalUsage) {
        assert_totals_eq(&a.totals, &b.totals);
        assert_totals_eq(&a.unassigned, &b.unassigned);
        assert_eq!(a.buckets.len(), b.buckets.len());
        for ((ak, av), (bk, bv)) in a.buckets.iter().zip(b.buckets.iter()) {
            assert_eq!(ak, bk);
            assert_totals_eq(av, bv);
        }
        assert_eq!(a.accounts.len(), b.accounts.len());
        for ((ak, av), (bk, bv)) in a.accounts.iter().zip(b.accounts.iter()) {
            assert_eq!(ak, bk);
            assert_totals_eq(av, bv);
        }
        assert_eq!(a.models.len(), b.models.len());
        for ((ak, av), (bk, bv)) in a.models.iter().zip(b.models.iter()) {
            assert_eq!(ak, bk);
            assert_totals_eq(av, bv);
        }
        assert_eq!(a.model_options, b.model_options);
        assert_eq!(a.logs.len(), b.logs.len());
        for (al, bl) in a.logs.iter().zip(b.logs.iter()) {
            assert_eq!(al.time, bl.time);
            assert_eq!(al.model, bl.model);
            assert_eq!(al.account_id, bl.account_id);
            assert_eq!(al.input, bl.input);
            assert_eq!(al.cached_input, bl.cached_input);
            assert_eq!(al.cache_write, bl.cache_write);
            assert_eq!(al.output, bl.output);
            assert_eq!(al.estimated_cost, bl.estimated_cost);
        }
        assert_eq!(a.files, b.files);
        assert_eq!(a.inaccessible, b.inaccessible);
    }

    #[test]
    fn reasoning_effort_follows_turn_settings_and_record_overrides() {
        let events = br#"{"type":"turn_context","payload":{"model":"gpt-6.2-sol","effort":"high"}}
{"timestamp":"2026-12-02T01:00:01Z","type":"token_usage_record","payload":{"response_id":"r1","usage":{"input_tokens":100,"output_tokens":10}}}
{"type":"event_msg","payload":{"type":"thread_settings_applied","settings":{"reasoning_effort":"medium"}}}
{"timestamp":"2026-12-02T01:00:02Z","type":"token_usage_record","payload":{"response_id":"r2","usage":{"input_tokens":100,"output_tokens":10}}}
{"timestamp":"2026-12-02T01:00:03Z","type":"token_usage_record","payload":{"response_id":"r3","effort":"low","usage":{"input_tokens":100,"output_tokens":10}}}
{"type":"turn_context","payload":{"effort":"sensitive"}}
{"timestamp":"2026-12-02T01:00:04Z","type":"token_usage_record","payload":{"response_id":"r4","usage":{"input_tokens":100,"output_tokens":10}}}
"#;
        let mut state = RolloutState {
            model: String::new(),
            effort: String::new(),
            account: None,
            thread: String::new(),
            prior: None,
            counted_since_total: Tokens::default(),
            pending: None,
        };
        let mut requests = HashMap::new();
        read_rollout_stream(
            &mut &events[..],
            None,
            false,
            &Identities::default(),
            &mut state,
            &mut requests,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(requests["response:r1"].effort, "high");
        assert_eq!(requests["response:r2"].effort, "medium");
        assert_eq!(requests["response:r3"].effort, "low");
        assert_eq!(state.pending.unwrap().1.effort, "");
    }

    fn build_realistic_rollout_dir() -> (tempfile::TempDir, Vec<Source>, Identities, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sessions");
        fs::create_dir_all(&root).unwrap();
        let mut identities = Identities::default();
        let acc1 = Uuid::from_u128(1);
        let acc2 = Uuid::from_u128(2);
        identities.add_user("user_alpha", acc1);
        identities.add_user("user_beta", acc2);
        let noise_payload = "x".repeat(4096);
        let models = [
            "gpt-6.2-astra",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-5.6-sol",
        ];
        let mut last_file = PathBuf::new();
        for file_idx in 0..80usize {
            let day_dir = root.join(format!("2026/12/{:02}", (file_idx % 28) + 1));
            fs::create_dir_all(&day_dir).unwrap();
            let file_path = day_dir.join(format!("rollout-2026-12-{file_idx:03}.jsonl"));
            let mut content = String::with_capacity(280 * 1024);
            let user = if file_idx % 2 == 0 {
                "user_alpha"
            } else {
                "user_beta"
            };
            content.push_str(&format!(
                "{{\"timestamp\":\"2026-12-{:02}T08:00:00Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"thread-{file_idx}\",\"account_scoped\":true,\"creator_user_id\":\"{user}\",\"cwd\":\"D:/work/repo\",\"instructions\":\"{}\"}}}}\n",
                (file_idx % 28) + 1,
                noise_payload
            ));
            let model = models[file_idx % models.len()];
            content.push_str(&format!(
                "{{\"timestamp\":\"2026-12-{:02}T08:00:01Z\",\"type\":\"turn_context\",\"payload\":{{\"model\":\"{model}\",\"approval_policy\":\"on-request\",\"sandbox_policy\":\"workspace-write\",\"developer_instructions\":\"{}\"}}}}\n",
                (file_idx % 28) + 1,
                noise_payload
            ));
            let mut cum_in = 0u64;
            let mut cum_cached = 0u64;
            let mut cum_out = 0u64;
            for turn in 0..40usize {
                content.push_str(&format!(
                    "{{\"timestamp\":\"2026-12-{:02}T{:02}:{:02}:00Z\",\"type\":\"response_item\",\"payload\":{{\"type\":\"function_call_output\",\"call_id\":\"call_{file_idx}_{turn}\",\"output\":\"{}\"}}}}\n",
                    (file_idx % 28) + 1,
                    8 + (turn / 6),
                    (turn % 6) * 10,
                    noise_payload
                ));
                let inp = 12_000 + (turn as u64) * 300;
                let cached = 8_000 + (turn as u64) * 200;
                let out = 900 + (turn as u64) * 25;
                cum_in += inp;
                cum_cached += cached;
                cum_out += out;
                content.push_str(&format!(
                    "{{\"timestamp\":\"2026-12-{:02}T{:02}:{:02}:05Z\",\"type\":\"token_usage_record\",\"payload\":{{\"response_id\":\"resp_{file_idx}_{turn}\",\"model\":\"{model}\",\"usage\":{{\"input_tokens\":{inp},\"cached_input_tokens\":{cached},\"cache_write_input_tokens\":100,\"output_tokens\":{out}}}}}}}\n",
                    (file_idx % 28) + 1,
                    8 + (turn / 6),
                    (turn % 6) * 10,
                ));
                content.push_str(&format!(
                    "{{\"timestamp\":\"2026-12-{:02}T{:02}:{:02}:06Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":{inp},\"cached_input_tokens\":{cached},\"cache_write_input_tokens\":100,\"output_tokens\":{out}}},\"total_token_usage\":{{\"input_tokens\":{cum_in},\"cached_input_tokens\":{cum_cached},\"cache_write_input_tokens\":{},\"output_tokens\":{cum_out}}}}},\"rate_limits\":null}}}}\n",
                    (file_idx % 28) + 1,
                    8 + (turn / 6),
                    (turn % 6) * 10,
                    (turn as u64 + 1) * 100
                ));
            }
            fs::write(&file_path, content).unwrap();
            last_file = file_path;
        }
        let sources = vec![Source {
            id: Uuid::from_u128(99),
            account_id: None,
            folder: root,
        }];
        (dir, sources, identities, last_file)
    }

    #[test]
    fn incremental_append_and_edge_cases_match_full_scan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sessions");
        fs::create_dir_all(&root).unwrap();
        let acc1 = Uuid::from_u128(11);
        let acc2 = Uuid::from_u128(22);
        let mut identities = Identities::default();
        identities.add_user("u1", acc1);
        identities.add_window((1_796_018_000, 1_796_604_800), acc2);

        let f1 = root.join("rollout-active.jsonl");
        let f2 = root.join("rollout-conflict.jsonl");
        // End f1 right after a pending token_usage_record (before its token_count arrives).
        fs::write(
            &f1,
            concat!(
                "{\"timestamp\":\"2026-12-01T00:00:00Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"t1\",\"account_scoped\":true,\"creator_user_id\":\"u1\"}}\n",
                "{\"timestamp\":\"2026-12-01T00:00:01Z\",\"type\":\"turn_context\",\"payload\":{\"model\":123}}\n",
                "{\"timestamp\":\"2026-12-01T00:00:02Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"thread_settings_applied\",\"settings\":{\"model\":\"gpt-6.2-sol\"}}}\n",
                "{\"timestamp\":\"2026-12-01T00:01:00Z\",\"type\":\"token_usage_record\",\"payload\":{\"response_id\":\"shared_resp\",\"usage\":{\"input_tokens\":500,\"cached_input_tokens\":100,\"output_tokens\":50}}}\n",
            ),
        )
        .unwrap();
        fs::write(
            &f2,
            "{\"timestamp\":\"2026-12-01T00:01:00Z\",\"type\":\"token_usage_record\",\"payload\":{\"response_id\":\"shared_resp\",\"model\":\"gpt-6.2-sol\",\"usage\":{\"input_tokens\":500,\"cached_input_tokens\":100,\"output_tokens\":50}}}\n",
        )
        .unwrap();

        let sources = vec![Source {
            id: Uuid::nil(),
            account_id: None,
            folder: root,
        }];
        let first = Index::scan_with_cache(None, &sources, &[], &identities);
        assert_eq!(first.requests.len(), 1);
        // f1 (mixed_desktop=true) does not use session_meta creator, both unassigned -> None
        assert_eq!(first.requests[0].account_id, None);

        // Now append the matching token_count (with rate_limits mapping to acc2) + a second turn.
        use std::io::Write;
        let mut handle = fs::OpenOptions::new().append(true).open(&f1).unwrap();
        writeln!(
            handle,
            "{{\"timestamp\":\"2026-12-01T00:01:05Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":500,\"cached_input_tokens\":100,\"output_tokens\":50}},\"total_token_usage\":{{\"input_tokens\":500,\"cached_input_tokens\":100,\"output_tokens\":50}}}},\"rate_limits\":{{\"limit_id\":\"codex\",\"primary\":{{\"window_minutes\":300,\"resets_at\":1796018000}},\"secondary\":{{\"window_minutes\":10080,\"resets_at\":1796604800}}}}}}}}"
        )
        .unwrap();
        writeln!(
            handle,
            "{{\"timestamp\":\"2026-12-01T00:02:00Z\",\"type\":\"token_usage_record\",\"payload\":{{\"response_id\":\"resp_2\",\"usage\":{{\"input_tokens\":1000,\"cached_input_tokens\":200,\"output_tokens\":100}}}}}}"
        )
        .unwrap();
        drop(handle);

        let incremental = Index::scan_with_cache(Some(&first), &sources, &[], &identities);
        let full = Index::scan(&sources, &[], &identities);
        let q = Query {
            from: None,
            account: None,
            unassigned: false,
            model: None,
            hourly: false,
            page: 0,
        };
        assert_usage_eq(&incremental.query(&q), &full.query(&q));
        assert_eq!(incremental.requests.len(), 2);

        // Test in-place rewrite detection (same or larger length, different contents).
        fs::write(
            &f2,
            format!(
                "{{\"timestamp\":\"2026-12-01T00:03:00Z\",\"type\":\"token_usage_record\",\"payload\":{{\"response_id\":\"rewritten_resp\",\"model\":\"gpt-6.2-astra\",\"usage\":{{\"input_tokens\":9999,\"output_tokens\":333}},\"pad\":\"{}\"}}}}\n",
                "z".repeat(400)
            ),
        )
        .unwrap();
        let incremental2 = Index::scan_with_cache(Some(&incremental), &sources, &[], &identities);
        let full2 = Index::scan(&sources, &[], &identities);
        assert_usage_eq(&incremental2.query(&q), &full2.query(&q));

        // Verify backward compatibility deserializing a legacy Index JSON (without new cache fields).
        let legacy_json = serde_json::json!({
            "requests": incremental2.requests.as_ref(),
            "files": incremental2.files,
            "inaccessible": incremental2.inaccessible,
            "scanned_at": incremental2.scanned_at
        });
        let legacy_index: Index = serde_json::from_value(legacy_json).unwrap();
        assert_usage_eq(&legacy_index.query(&q), &full2.query(&q));
    }

    // Verbatim original `read_rollout` for differential parser equivalence tests.
    fn reference_read_rollout(
        path: &Path,
        folder_account: Option<Uuid>,
        mixed_desktop: bool,
        identities: &Identities,
        requests: &mut HashMap<String, Request>,
    ) -> io::Result<()> {
        fn orig_read_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<bool> {
            line.clear();
            let mut over_limit = false;
            loop {
                let buffer = reader.fill_buf()?;
                if buffer.is_empty() {
                    return Ok(!over_limit && !line.is_empty());
                }
                let end = buffer
                    .iter()
                    .position(|b| *b == b'\n')
                    .map(|index| index + 1);
                let consumed = end.unwrap_or(buffer.len());
                if !over_limit && line.len() + consumed <= LINE_LIMIT {
                    line.extend_from_slice(&buffer[..consumed]);
                } else {
                    over_limit = true;
                }
                reader.consume(consumed);
                if end.is_some() {
                    if over_limit {
                        line.clear();
                    }
                    return Ok(true);
                }
            }
        }
        fn orig_tokens(data: &Value) -> Option<Tokens> {
            let input = data["input_tokens"].as_u64()?;
            let cached = data["cached_input_tokens"].as_u64().unwrap_or(0).min(input);
            let write = data["cache_write_input_tokens"]
                .as_u64()
                .unwrap_or(0)
                .min(input - cached);
            Some(Tokens {
                input,
                cached,
                write,
                output: data["output_tokens"].as_u64()?,
            })
        }

        let mut reader = BufReader::new(File::open(path)?);
        let mut account = folder_account;
        let mut line = Vec::new();
        let mut model = String::new();
        let mut thread = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut prior: Option<Tokens> = None;
        let mut explicit = Tokens::default();
        let mut pending: Option<(String, Request, Tokens)> = None;
        while orig_read_line(&mut reader, &mut line)? {
            if line.is_empty() {
                continue;
            }
            let head = &line[..line.len().min(512)];
            if ![
                b"\"session_meta\"".as_slice(),
                b"\"turn_context\"",
                b"\"token_count\"",
                b"\"token_usage_record\"",
                b"\"thread_settings_applied\"",
            ]
            .iter()
            .any(|needle| head.windows(needle.len()).any(|value| value == *needle))
            {
                continue;
            }
            let Ok(event) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            let data = &event["payload"];
            let kind = event["type"].as_str();
            match kind {
                Some("session_meta") => {
                    if !mixed_desktop && data["account_scoped"].as_bool() == Some(true) {
                        if let Some(user_id) = valid_id(&data["creator_user_id"]) {
                            account = identities
                                .users
                                .get(user_id)
                                .and_then(|entry| entry.as_ref().map(|v| v.0));
                        }
                    }
                    if let Some(id) = valid_id(&data["id"]) {
                        thread = id.to_owned();
                    }
                }
                Some("turn_context") => {
                    if let Some(name) = model_name_str(data["model"].as_str()) {
                        model = name;
                    }
                }
                Some("event_msg") if data["type"] == "thread_settings_applied" => {
                    if let Some(name) = model_name_str(data["settings"]["model"].as_str())
                        .or_else(|| model_name_str(data["model"].as_str()))
                    {
                        model = name;
                    }
                }
                Some("token_usage_record") => {
                    let Some(tokens) =
                        orig_tokens(&data["usage"]).filter(|tokens| tokens.total() > 0)
                    else {
                        continue;
                    };
                    let Some(time) = timestamp_str(event["timestamp"].as_str()) else {
                        continue;
                    };
                    let key = valid_id(&data["response_id"])
                        .map(|id| format!("response:{id}"))
                        .unwrap_or_else(|| {
                            format!("record:{thread}:{time}:{}:{}", tokens.input, tokens.output)
                        });
                    let name =
                        model_name_str(data["model"].as_str()).unwrap_or_else(|| model.clone());
                    if let Some((key, previous, _)) =
                        pending.replace((key, Request::new(time, name, account, tokens), tokens))
                    {
                        insert_request(requests, key, previous);
                    }
                    explicit = explicit.sum(tokens);
                }
                Some("event_msg") if data["type"] == "token_count" => {
                    let info = &data["info"];
                    let Some(time) = timestamp_str(event["timestamp"].as_str()) else {
                        continue;
                    };
                    let last = orig_tokens(&info["last_token_usage"]);
                    let total = orig_tokens(&info["total_token_usage"]);
                    let limits = &data["rate_limits"];
                    let owner = if folder_account.is_some() || limits.is_null() {
                        account
                    } else {
                        identities.window_owner(limits, time)
                    };
                    if let Some((key, mut request, usage)) = pending.take() {
                        if time.abs_diff(request.time) <= 60_000 && last == Some(usage) {
                            request.account_id = owner;
                        } else if folder_account.is_none() && !limits.is_null() {
                            request.account_id = None;
                        }
                        insert_request(requests, key, request);
                    }
                    if total.is_none() && last.is_none() {
                        continue;
                    }
                    if total.is_some() && total == prior {
                        explicit = Tokens::default();
                        continue;
                    }
                    let mut tokens = match (total, prior, last) {
                        (Some(total), Some(previous), _)
                            if total.input >= previous.input && total.output >= previous.output =>
                        {
                            total.delta(previous)
                        }
                        (Some(total), _, last) => last.unwrap_or(total),
                        (None, _, Some(last)) => last,
                        _ => continue,
                    };
                    if total.is_some() {
                        prior = total;
                    }
                    if explicit.total() > 0 {
                        if last == Some(explicit) || tokens == explicit {
                            tokens = Tokens::default();
                        } else if total.is_some()
                            && tokens.input >= explicit.input
                            && tokens.output >= explicit.output
                        {
                            tokens = tokens.delta(explicit);
                        }
                    }
                    explicit = Tokens::default();
                    if tokens.total() == 0 {
                        continue;
                    }
                    let sequence = total.unwrap_or(tokens);
                    let key = format!(
                        "count:{thread}:{time}:{}:{}",
                        sequence.input, sequence.output
                    );
                    insert_request(
                        requests,
                        key,
                        Request::new(time, model.clone(), owner, tokens),
                    );
                }
                _ => {}
            }
        }
        if let Some((key, request, _)) = pending {
            insert_request(requests, key, request);
        }
        Ok(())
    }

    #[test]
    fn parser_edge_cases_match_original_except_paired_counter_replay() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sessions");
        let managed_dir = root.join("managed");
        fs::create_dir_all(&managed_dir).unwrap();
        let acc_managed = Uuid::from_u128(33);
        let acc_user = Uuid::from_u128(44);
        let mut identities = Identities::default();
        identities.add_user("creator_1", acc_user);

        // Over-limit (> 2MB) line with matching prefix must be skipped completely.
        let oversized = format!(
            "{{\"timestamp\":\"2026-12-02T01:00:00Z\",\"type\":\"token_usage_record\",\"payload\":{{\"response_id\":\"too_big\",\"model\":\"gpt-6.2-astra\",\"usage\":{{\"input_tokens\":999999,\"output_tokens\":999}},\"blob\":\"{}\"}}}}\n",
            "a".repeat(LINE_LIMIT + 64)
        );
        // Duplicate keys (last-wins), wrong-typed fields, escaped keys, multiple explicit records
        // before cumulative count (both initial and with prior), and final line without trailing newline.
        let tricky = format!(
            "{oversized}\
{{\"timestamp\":\"2026-12-02T01:00:01Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"t_edge\",\"account_scoped\":true,\"creator_user_id\":\"creator_1\"}}}}\n\
{{\"timestamp\":\"2026-12-02T01:00:02Z\",\"type\":\"turn_context\",\"payload\":{{\"model\":\"old-model\",\"mo\\u0064el\":\"gpt-6.2-sol\"}}}}\n\
{{\"timestamp\":\"2026-12-02T01:00:03Z\",\"type\":\"token_usage_record\",\"payload\":{{\"response_id\":\"r1\",\"usage\":{{\"input_tokens\":100,\"cached_input_tokens\":20,\"output_tokens\":10}}}}}}\n\
{{\"timestamp\":\"2026-12-02T01:00:04Z\",\"type\":\"token_usage_record\",\"payload\":{{\"response_id\":\"r2\",\"usage\":{{\"input_tokens\":200,\"cached_input_tokens\":30,\"output_tokens\":20}}}}}}\n\
{{\"timestamp\":\"2026-12-02T01:00:05Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":200,\"cached_input_tokens\":30,\"output_tokens\":20}},\"total_token_usage\":{{\"input_tokens\":350,\"cached_input_tokens\":50,\"output_tokens\":45}}}},\"rate_limits\":null}}}}\n\
{{\"timestamp\":\"2026-12-02T01:00:06Z\",\"type\":\"token_usage_record\",\"payload\":{{\"response_id\":\"r3\",\"usage\":{{\"input_tokens\":100,\"cached_input_tokens\":10,\"output_tokens\":10}}}}}}\n\
{{\"timestamp\":\"2026-12-02T01:00:07Z\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":60,\"cached_input_tokens\":5,\"output_tokens\":5}},\"total_token_usage\":{{\"input_tokens\":510,\"cached_input_tokens\":65,\"output_tokens\":70}}}},\"rate_limits\":null}}}}\n\
{{\"timestamp\":\"2026-12-02T01:00:08Z\",\"type\":\"token_usage_record\",\"payload\":{{\"response_id\":\"r_eof\",\"usage\":{{\"input_tokens\":77,\"output_tokens\":8}}}}}}"
        );
        let edge_path = root.join("rollout-edge.jsonl");
        let managed_path = managed_dir.join("rollout-managed.jsonl");
        fs::write(&edge_path, tricky).unwrap();
        fs::write(
            &managed_path,
            "{\"timestamp\":\"2026-12-02T02:00:00Z\",\"type\":\"token_usage_record\",\"payload\":{\"response_id\":\"r_managed\",\"model\":\"gpt-6.1-terra\",\"usage\":{\"input_tokens\":400,\"output_tokens\":40}}}\n",
        )
        .unwrap();

        // Compare with the reference parser, including complete JSON at EOF.
        let mut expected_map = HashMap::new();
        reference_read_rollout(&edge_path, None, false, &identities, &mut expected_map).unwrap();
        reference_read_rollout(
            &managed_path,
            Some(acc_managed),
            false,
            &identities,
            &mut expected_map,
        )
        .unwrap();
        // The old parser charged r2 a second time via the first last_token_usage.
        // Keep the differential check for every other record.
        let first_counter = timestamp_str(Some("2026-12-02T01:00:05Z")).unwrap();
        let replay = expected_map
            .remove(&format!("count:t_edge:{first_counter}:350:45"))
            .unwrap();
        assert_eq!((replay.input, replay.output), (200, 20));
        let mut expected_reqs: Vec<_> = expected_map.into_values().collect();
        expected_reqs.sort_unstable_by(|a, b| {
            b.time
                .cmp(&a.time)
                .then(a.model.cmp(&b.model))
                .then(a.input.cmp(&b.input))
        });

        let sources = vec![Source {
            id: Uuid::from_u128(100),
            account_id: None,
            folder: root,
        }];
        let managed = vec![Source {
            id: Uuid::from_u128(200),
            account_id: Some(acc_managed),
            folder: managed_dir.canonicalize().unwrap(),
        }];

        let idx = Index::scan(&sources, &managed, &identities);
        assert_eq!(idx.files, 2);
        assert_eq!(idx.requests.len(), expected_reqs.len());
        for (actual, expected) in idx.requests.iter().zip(expected_reqs.iter()) {
            assert_eq!(actual.time, expected.time);
            assert_eq!(actual.model, expected.model);
            assert_eq!(actual.account_id, expected.account_id);
            assert_eq!(actual.input, expected.input);
            assert_eq!(actual.cached_input, expected.cached_input);
            assert_eq!(actual.cache_write, expected.cache_write);
            assert_eq!(actual.output, expected.output);
            assert_eq!(actual.estimated_cost, expected.estimated_cost);
        }
        // Skip oversized records and include the complete final JSON object (77 input tokens).
        // the second counter contributes 510 - 350 - 100 = 60 input tokens.
        let totals = idx.account_totals();
        assert_eq!(totals[&acc_user].requests, 5);
        assert_eq!(totals[&acc_user].input, 537);
        assert_eq!(totals.get(&acc_managed).unwrap().requests, 1);
    }

    #[test]
    fn optimized_query_matches_reference_across_all_filters() {
        let mut big_requests = Vec::with_capacity(50_000);
        let base_ms: i64 = 1_796_000_000_000;
        let models = [
            "gpt-6.2-astra",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-5.6-sol",
        ];
        let accounts = [Some(Uuid::from_u128(1)), Some(Uuid::from_u128(2)), None];
        for i in 0..50_000usize {
            let time = base_ms - (i as i64) * 51_840;
            let tokens = Tokens {
                input: 10_000 + (i as u64 % 5000),
                cached: 6_000,
                write: 200,
                output: 800,
            };
            big_requests.push(Request::new(
                time,
                models[i % models.len()].to_owned(),
                accounts[i % accounts.len()],
                tokens,
            ));
        }
        let big_index = Index {
            requests: Arc::new(big_requests),
            files: 200,
            inaccessible: 0,
            scanned_at: base_ms,
            identities_fingerprint: String::new(),
            file_cache: Arc::new(Vec::new()),
            daily_rollup: OnceLock::new(),
        };

        let queries = [
            Query {
                from: None,
                account: None,
                unassigned: false,
                model: None,
                hourly: false,
                page: 0,
            },
            Query {
                from: Some(base_ms - 7 * 86_400_000 + 12_345_678),
                account: Some(Uuid::from_u128(1)),
                unassigned: false,
                model: Some("gpt-6.2-astra".into()),
                hourly: false,
                page: 3,
            },
            Query {
                from: Some(base_ms - 15 * 86_400_000),
                account: None,
                unassigned: true,
                model: None,
                hourly: false,
                page: 10,
            },
            Query {
                from: Some(base_ms - 86_400_000),
                account: None,
                unassigned: false,
                model: None,
                hourly: true,
                page: 0,
            },
            Query {
                from: None,
                account: None,
                unassigned: false,
                model: Some("nonexistent-model".into()),
                hourly: false,
                page: 0,
            },
        ];

        for q in &queries {
            let expected = reference_query(&big_index, q);
            let actual = big_index.query(q);
            assert_usage_eq(&actual, &expected);
        }
    }

    #[test]
    fn audit_regressions_preserve_exact_original_behavior() {
        // 1. Unsorted Index falls back to take_while semantics (not binary search).
        let tokens = Tokens {
            input: 100,
            cached: 0,
            write: 0,
            output: 10,
        };
        let unsorted = Index {
            requests: Arc::new(vec![
                Request::new(100, "gpt-6.2-sol".into(), None, tokens),
                Request::new(300, "gpt-6.2-sol".into(), None, tokens),
                Request::new(200, "gpt-6.2-sol".into(), None, tokens),
            ]),
            files: 1,
            inaccessible: 0,
            scanned_at: 300,
            identities_fingerprint: String::new(),
            file_cache: Arc::new(Vec::new()),
            daily_rollup: OnceLock::new(),
        };
        for hourly in [false, true] {
            let q = Query {
                from: Some(250),
                account: None,
                unassigned: false,
                model: None,
                hourly,
                page: 0,
            };
            let expected = reference_query(&unsorted, &q);
            let actual = unsorted.query(&q);
            assert_eq!(expected.totals.requests, 0);
            assert_usage_eq(&actual, &expected);
        }

        // 2. Negative (BCE) year formatting matches chrono `%Y` (`-0001`, not `-001`).
        let bce_ms: i64 = -62_167_219_200_001;
        let bce_dt = DateTime::from_timestamp_millis(bce_ms)
            .unwrap()
            .with_timezone(&Local);
        assert_eq!(
            format_local_key(bce_dt, false),
            bce_dt.format("%Y-%m-%d").to_string()
        );
        assert_eq!(
            format_local_key(bce_dt, true),
            bce_dt.format("%Y-%m-%dT%H:00").to_string()
        );

        // 3. Also check days between the dataset endpoints with the same offset.
        const SUMMER_PROBE_MS: i64 = 1_784_116_800_000;
        const WINTER_PROBE_MS: i64 = 1_768_478_400_000;
        let middle = 1_772_409_600_000;
        let sorted = Index {
            requests: Arc::new(vec![
                Request::new(SUMMER_PROBE_MS + 1000, "gpt-6.2-sol".into(), None, tokens),
                Request::new(middle, "gpt-6.2-sol".into(), None, tokens),
                Request::new(WINTER_PROBE_MS - 1000, "gpt-6.2-sol".into(), None, tokens),
            ]),
            files: 1,
            inaccessible: 0,
            scanned_at: SUMMER_PROBE_MS,
            identities_fingerprint: String::new(),
            file_cache: Arc::new(Vec::new()),
            daily_rollup: OnceLock::new(),
        };
        let mut rollup = DailyRollup::build(&sorted.requests).unwrap();
        assert!(rollup.matches_current_timezone());
        let probe = rollup
            .tz_probes
            .iter_mut()
            .find(|(ms, _)| *ms == middle)
            .unwrap();
        probe.1 += 3600;
        assert!(!rollup.matches_current_timezone());

        // 4. Serialized Index JSON has ZERO file_cache bloat (identical schema to original).
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sessions");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("rollout-racy.jsonl");
        let line_a = "{\"timestamp\":\"2026-12-01T00:01:00Z\",\"type\":\"token_usage_record\",\"payload\":{\"response_id\":\"aaa\",\"model\":\"gpt-6.2-sol\",\"usage\":{\"input_tokens\":100,\"output_tokens\":10}}}\n";
        let line_b = "{\"timestamp\":\"2026-12-01T00:01:00Z\",\"type\":\"token_usage_record\",\"payload\":{\"response_id\":\"bbb\",\"model\":\"gpt-6.2-sol\",\"usage\":{\"input_tokens\":200,\"output_tokens\":20}}}\n";
        assert_eq!(line_a.len(), line_b.len());
        fs::write(&file, line_a).unwrap();
        let sources = vec![Source {
            id: Uuid::from_u128(50),
            account_id: None,
            folder: root,
        }];
        let identities = Identities::default();
        let scan1 = Index::scan_with_cache(None, &sources, &[], &identities);
        let serialized = serde_json::to_value(&scan1).unwrap();
        let obj = serialized.as_object().unwrap();
        assert_eq!(obj.len(), 4);
        assert!(obj.contains_key("requests"));
        assert!(obj.contains_key("files"));
        assert!(obj.contains_key("inaccessible"));
        assert!(obj.contains_key("scanned_at"));
        assert!(!obj.contains_key("file_cache"));

        // 5. Same-tick same-length overwrite is detected via the racy mtime guard.
        fs::write(&file, line_b).unwrap();
        let scan2 = Index::scan_with_cache(Some(&scan1), &sources, &[], &identities);
        assert_eq!(scan2.requests.len(), 1);
        assert_eq!(scan2.requests[0].input, 200);

        // 6. Identities::fingerprint() cannot collide via delimiter injection.
        let id = Uuid::from_u128(7);
        let mut id_a = Identities::default();
        id_a.add_user("a\nw:1/2", id);
        let mut id_b = Identities::default();
        id_b.add_user("a", id);
        id_b.add_window((1, 2), id);
        assert_ne!(id_a.fingerprint(), id_b.fingerprint());

        // 7. system_time_nanos distinguishes -0.5s and +0.5s around UNIX_EPOCH.
        let before = UNIX_EPOCH - Duration::from_millis(500);
        let after = UNIX_EPOCH + Duration::from_millis(500);
        assert_eq!(system_time_nanos(before), -500_000_000);
        assert_eq!(system_time_nanos(after), 500_000_000);
        assert_ne!(system_time_nanos(before), system_time_nanos(after));
    }

    #[test]
    fn bench_usage_optimized() {
        use std::io::Write;
        use std::time::Instant;
        let (_dir, sources, identities, last_file) = build_realistic_rollout_dir();
        // Let historical files age past the 20 ms racy-mtime window before scanning.
        std::thread::sleep(Duration::from_millis(30));

        // 1. Cold scan
        let t0 = Instant::now();
        let index = Index::scan_with_cache(None, &sources, &[], &identities);
        let cold_scan_ms = t0.elapsed().as_secs_f64() * 1000.0;

        // 2. Repeat scan (0 changed files, 5 iterations average)
        let t1 = Instant::now();
        let mut index2 = index;
        for _ in 0..5 {
            index2 = Index::scan_with_cache(Some(&index2), &sources, &[], &identities);
        }
        let repeat_scan_ms = t1.elapsed().as_secs_f64() * 1000.0 / 5.0;
        assert_eq!(index2.requests.len(), 3200);

        // 3. Incremental scan (1 active file appended with a new turn)
        {
            let mut f = fs::OpenOptions::new()
                .append(true)
                .open(&last_file)
                .unwrap();
            writeln!(
                f,
                "{{\"timestamp\":\"2026-12-28T23:59:00Z\",\"type\":\"token_usage_record\",\"payload\":{{\"response_id\":\"resp_appended\",\"model\":\"gpt-6.2-astra\",\"usage\":{{\"input_tokens\":15000,\"cached_input_tokens\":10000,\"cache_write_input_tokens\":100,\"output_tokens\":1200}}}}}}"
            )
            .unwrap();
        }
        let t_app = Instant::now();
        let index3 = Index::scan_with_cache(Some(&index2), &sources, &[], &identities);
        let append_scan_ms = t_app.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(index3.requests.len(), index2.requests.len() + 1);

        // 4. Query on 50,000 requests across 30 days (averaged over multiple runs)
        let mut big_requests = Vec::with_capacity(50_000);
        let base_ms: i64 = 1_796_000_000_000;
        let models = [
            "gpt-6.2-astra",
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-5.6-sol",
        ];
        let accounts = [Some(Uuid::from_u128(1)), Some(Uuid::from_u128(2)), None];
        for i in 0..50_000usize {
            let time = base_ms - (i as i64) * 51_840;
            let tokens = Tokens {
                input: 10_000 + (i as u64 % 5000),
                cached: 6_000,
                write: 200,
                output: 800,
            };
            big_requests.push(Request::new(
                time,
                models[i % models.len()].to_owned(),
                accounts[i % accounts.len()],
                tokens,
            ));
        }
        let rollup_lock = OnceLock::new();
        let _ = rollup_lock.set(DailyRollup::build(&big_requests).map(Arc::new));
        let big_index = Index {
            requests: Arc::new(big_requests),
            files: 200,
            inaccessible: 0,
            scanned_at: base_ms,
            identities_fingerprint: String::new(),
            file_cache: Arc::new(Vec::new()),
            daily_rollup: rollup_lock,
        };
        let query = Query {
            from: None,
            account: None,
            unassigned: false,
            model: None,
            hourly: false,
            page: 0,
        };
        let ref_iters = 5usize;
        let t_ref = Instant::now();
        let mut ref_res = reference_query(&big_index, &query);
        for _ in 1..ref_iters {
            ref_res = reference_query(&big_index, &query);
        }
        let ref_query_ms = t_ref.elapsed().as_secs_f64() * 1000.0 / ref_iters as f64;

        let opt_iters = 50usize;
        let t_opt = Instant::now();
        let mut opt_res = big_index.query(&query);
        for _ in 1..opt_iters {
            opt_res = big_index.query(&query);
        }
        let opt_query_ms = t_opt.elapsed().as_secs_f64() * 1000.0 / opt_iters as f64;
        assert_usage_eq(&opt_res, &ref_res);

        eprintln!(
            "BENCH_SUMMARY: files={} reqs={} cold_scan={:.2}ms repeat_scan_avg={:.3}ms append_scan={:.3}ms ref_query_50k_avg={:.2}ms opt_query_50k_avg={:.3}ms query_speedup={:.1}x",
            index2.files,
            index2.requests.len(),
            cold_scan_ms,
            repeat_scan_ms,
            append_scan_ms,
            ref_query_ms,
            opt_query_ms,
            ref_query_ms / opt_query_ms.max(1e-6)
        );
    }
}

#[test]
fn scoped_records_never_fall_back_to_the_folder_owner() {
    use serde_json::json;
    let id = Uuid::new_v4();
    fn scoped_owner(payload: &Value, owners: &Identities) -> Option<Uuid> {
        let event: RawEvent =
            serde_json::from_value(json!({"type":"session_meta","payload":payload})).unwrap();
        owners.scoped_owner(event.payload.as_ref()?)
    }
    let owners = Identities {
        users: BTreeMap::from([
            ("a".to_owned(), Some((id, Some("one".into())))),
            ("dup".to_owned(), None),
        ]),
        ..Default::default()
    };
    for creator in [
        Value::Null,
        json!(""),
        json!("b"),
        json!("dup"),
        json!("a b"),
    ] {
        assert!(scoped_owner(&json!({"creator_user_id":creator}), &owners).is_none());
    }
    assert!(scoped_owner(
        &json!({"creator_user_id":"a","workspace_id":"two"}),
        &owners
    )
    .is_none());
    assert_eq!(
        scoped_owner(
            &json!({"creator_user_id":"a","workspace_id":"one"}),
            &owners
        ),
        Some(id)
    );
    for field in ["workspace_id", "creator_workspace_id", "account_id"] {
        for bad in [json!(2), json!("other"), json!(true)] {
            assert!(scoped_owner(&json!({"creator_user_id":"a", (field): bad}), &owners).is_none());
        }
    }
    let root = tempfile::tempdir().unwrap();
    let second = Uuid::new_v4();
    let mut sources = vec![];
    for (index, (account, scoped, tokens)) in [
        (Some(id), None, vec![1100, 100]),
        (Some(id), Some("a"), vec![1111]),
        (Some(id), Some("b"), vec![2222]),
        (Some(id), Some(""), vec![2220]),
        (Some(second), None, vec![45]),
        (Some(second), None, vec![35]),
    ]
    .into_iter()
    .enumerate()
    {
        let folder = root.path().join(index.to_string());
        fs::create_dir_all(&folder).unwrap();
        let mut lines = vec![json!({"type":"session_meta","payload":{"account_scoped":scoped.is_some(),"creator_user_id":scoped}}).to_string()];
        for n in tokens {
            lines.push(json!({"type":"token_usage_record","timestamp":"2026-12-15T01:02:03Z","payload":{
                "response_id":format!("sample_{n}"),"model":"example","usage":{"input_tokens":n,"output_tokens":0}
            }}).to_string());
        }
        fs::write(folder.join("rollout-fixture.jsonl"), lines.join("\n")).unwrap();
        sources.push(Source {
            id: Uuid::new_v4(),
            account_id: account,
            folder,
        });
    }
    let report = Index::scan(&sources, &[], &owners).query(&Query {
        from: None,
        account: None,
        unassigned: false,
        model: None,
        hourly: false,
        page: 0,
    });
    assert_eq!(
        (report.files, report.totals.requests, report.totals.tokens),
        (6, 7, 6833)
    );
    assert_eq!(
        (
            report.accounts[&id].tokens,
            report.unassigned.tokens,
            report.accounts[&second].tokens
        ),
        (2311, 4442, 80)
    );
}
