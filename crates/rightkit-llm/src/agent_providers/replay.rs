#![allow(clippy::result_large_err)]

//! Provider replay corpus: ten hand-written scripts, versioned, and a recorder for live turns.
//!
//! The scripts are `fixtures/replay-corpus/*.jsonl`, one file for each of [`REQUIRED_SCENARIOS`]. They
//! were written by hand, never captured from a provider, so they have no recording time and no age.
//!
//! - **Recorder**: with `RIGHTKIT_RECORD_REPLAY=1`, [`OpenAiCompatClient`](crate::agent_providers::client::OpenAiCompatClient)
//!   calls [`maybe_record_turn`] after each successful turn, which writes the turn to a file of its own
//!   (`live_<model>_<seconds>.jsonl`) with `recorded_at` in the header. In that mode a script that
//!   cannot be loaded is written again from the text in this module.
//! - **Redacted**: every write passes through `redact_value` /
//!   [`redact_json_value`] and [`redact_delta`]; API keys, bearer tokens, and
//!   secret-carrying JSON keys are replaced with `[REDACTED]` before touching
//!   disk. Headers set `redacted: true`; loaders reject `redacted: false`.
//! - **Versioned**: [`CORPUS_VERSION`] is the on-disk schema version. Headers
//!   carry `version`; loaders error on `version != CORPUS_VERSION` and emit a
//!   visible `WARN:` so an old format never silently passes. See
//!   [`warn_on_schema_mismatch`].
//! - **Scenarios**: the corpus ships named scenarios covering normal streaming,
//!   tool calls, malformed chunks, cancellation, plus the three required named
//!   error cases `auth_failure`, `rate_limit`, `context_overflow`, and the
//!   failover / usage companion corpora. Missing scenario files are hard
//!   errors; see [`ensure_required_scenarios`].
//! - **Mismatch warn**: [`warn_on_schema_mismatch`] / [`check_live_compat`]
//!   detect a live wire shape that the fixture cannot round-trip and emit a
//!   `WARN: replay corpus schema mismatch` instead of silently succeeding.
//!
//! File layout (one JSONL per scenario, e.g. `short_text_reply.jsonl`):
//! ```text
//! {"version":1,"scenario":"short_text_reply","source":"script","redacted":true}
//! {"index":0,"id":"chatcmpl-1","role":"assistant","content":"Don", ...}
//! {"index":0,"id":null,"role":null,"content":"e.", ...}
//! ```
//! Error corpora (`auth_failure`, `rate_limit`, `context_overflow`) store a
//! second line `{ "error": { "kind": "...", ... } }`. Failover corpora store
//! `FailoverEvent` JSON per line after the header. Usage corpora store
//! `UsageRollup` JSON per line.
//!
//! Recording stays local: `rightkit_llm` raw capture covers only non-streaming
//! `complete()` responses and keeps raw bytes, so it does not produce the streaming
//! `CompletionDelta` corpus. Secrets are removed by `redact_delta` / `redact_json_value`
//! before any write, and `is_record_mode` is true only in test and `replay-record` builds.

/// One route-failover event. The route failover that produces these events is
/// `crate::failover`; the failover corpus stores each event as one JSON
/// line (`to` is stored as an empty string when no further route was tried).
pub use crate::failover::FailoverEvent;

use crate::agent_providers::transport::{CompletionDelta, ProviderError};
use crate::agent_providers::CompletedTurn;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

// ── Corpus constants ──────────────────────────────────────────────────────────

/// Current on-disk schema version. Bump when `CompletionDelta` or header shape
/// changes; loaders reject any other version so stale fixtures cannot hide
/// drift.
pub const CORPUS_VERSION: u32 = 1;

/// Env var that enables live capture under the default prefix (`RIGHTKIT_RECORD_REPLAY=1`);
/// the name in force is `<PREFIX>_RECORD_REPLAY` for the host's `rightkit_agent_config::env_prefix`.
#[cfg(feature = "agent_providers-replay-record")]
pub const CORPUS_ENV_RECORD: &str = "RIGHTKIT_RECORD_REPLAY";
/// Shipped builds (desktop and mobile) never record a replay corpus, so they carry no switch name.
#[cfg(not(feature = "agent_providers-replay-record"))]
pub const CORPUS_ENV_RECORD: &str = "the QA replay-record switch";
/// Optional override for the corpus directory (useful in tests).
pub const CORPUS_ENV_DIR_OVERRIDE: &str = "RIGHTKIT_REPLAY_CORPUS_DIR";

/// Required named scenarios — every one must have a `*.jsonl` corpus file.
pub const REQUIRED_SCENARIOS: &[&str] = &[
    "short_text_reply",
    "single_tool_call",
    "malformed_midstream",
    "cancel_midstream",
    "auth_failure",
    "rate_limit",
    "context_overflow",
    "retry_then_succeed",
    "policy_exhausted",
    "two_turns",
];

/// The three explicitly required error cases from the contract.
pub const NAMED_ERROR_SCENARIOS: &[&str] = &["auth_failure", "rate_limit", "context_overflow"];

const REDACTED: &str = "[REDACTED]";

// ── Header & errors ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorpusHeader {
    pub version: u32,
    pub scenario: String,
    /// When the recorder wrote the file. A script has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
    pub redacted: bool,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredError {
    kind: String,
    #[serde(default)]
    status: Option<u16>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    retry_after_secs: Option<u64>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CorpusErrorLine {
    error: StoredError,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredFailoverEvent {
    from: String,
    to: String,
    reason: String,
    breaker_skipped: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum CorpusError {
    #[error("corpus io error at {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("corpus json error at {path}: {source}")]
    Json {
        path: String,
        source: serde_json::Error,
    },
    #[error("missing corpus file for scenario '{scenario}' at {path}")]
    Missing { scenario: String, path: String },
    #[error("corpus version mismatch for '{scenario}': expected {expected}, got {got} at {path}")]
    VersionMismatch {
        scenario: String,
        expected: u32,
        got: u32,
        path: String,
    },
    #[error("corpus for '{scenario}' is not marked redacted at {path}")]
    NotRedacted { scenario: String, path: String },
}

// ── Time helpers (`rightkit-time`) ────────────────────────────────────────────

/// RFC 3339 UTC text (`YYYY-MM-DDTHH:MM:SSZ`) for `secs` since the Unix epoch.
fn epoch_to_iso(secs: u64) -> String {
    i64::try_from(secs)
        .ok()
        .and_then(|secs| rightkit_time::DateTime::from_unix(secs, 0))
        .map(|dt| dt.format_rfc3339())
        .unwrap_or_default()
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

// ── Corpus directory resolution ──────────────────────────────────────────────

/// True when `RIGHTKIT_RECORD_REPLAY=1` (or `true`/`yes`/`on`). Test and QA builds only
/// (`replay-record`): a shipped desktop build never writes provider traffic to disk.
#[cfg(feature = "agent_providers-replay-record")]
pub fn is_record_mode() -> bool {
    std::env::var(rightkit_agent_config::env_name("RECORD_REPLAY"))
        .map(|v| {
            let t = v.trim().to_ascii_lowercase();
            t == "1" || t == "true" || t == "yes" || t == "on"
        })
        .unwrap_or(false)
}

/// Record mode is a test / QA (`replay-record`) capability only.
#[cfg(not(feature = "agent_providers-replay-record"))]
pub fn is_record_mode() -> bool {
    false
}

/// Resolve the corpus directory. Priority:
/// 1. `$RIGHTKIT_REPLAY_CORPUS_DIR` if set and non-empty
/// 2. `$CARGO_MANIFEST_DIR/../../../fixtures/replay-corpus` (engine/fixtures/...)
/// 3. Walk ancestors of the compile-time manifest dir looking for
///    `fixtures/replay-corpus` or `engine/fixtures/replay-corpus`
/// 4. Relative `engine/fixtures/replay-corpus` from current dir
/// 5. Relative `fixtures/replay-corpus`
pub fn corpus_dir() -> PathBuf {
    #[cfg(feature = "agent_providers-host-env")]
    {
        if let Ok(dir) = std::env::var(rightkit_agent_config::env_name("REPLAY_CORPUS_DIR")) {
            let t = dir.trim();
            if !t.is_empty() {
                return PathBuf::from(t);
            }
        }
    }
    // Compile-time manifest dir for the providers crate: engine/crates/providers
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        manifest.join("../../../fixtures/replay-corpus"),
        manifest.join("../../fixtures/replay-corpus"),
        manifest.join("fixtures/replay-corpus"),
        PathBuf::from("engine/fixtures/replay-corpus"),
        PathBuf::from("fixtures/replay-corpus"),
        PathBuf::from("../fixtures/replay-corpus"),
        PathBuf::from("../../fixtures/replay-corpus"),
    ];
    for c in &candidates {
        if c.is_dir() {
            return c.clone();
        }
    }
    // Fallback: the canonical location relative to manifest, even if it does
    // not yet exist (caller will create or report missing).
    manifest.join("../../../fixtures/replay-corpus")
}

pub fn corpus_path(scenario: &str) -> PathBuf {
    corpus_dir().join(format!("{scenario}.jsonl"))
}

pub fn current_timestamp_iso() -> String {
    epoch_to_iso(now_epoch_secs())
}

// ── Redaction ─────────────────────────────────────────────────────────────────

fn redact_content_str(s: &str) -> String {
    // Replace obvious secret patterns; for generic JSON string values we
    // delegate to redact_json_value at the object level, this is the line-level
    // helper for free-form text deltas.
    let mut out = s.to_string();
    // Bearer token redaction (case-insensitive prefix)
    // ASCII lower-casing keeps every byte offset of `out` valid in `lower`.
    let lower = out.to_ascii_lowercase();
    if lower.contains("bearer ") {
        // Replace Bearer <token> with Bearer [REDACTED]
        let mut redacted = String::new();
        let mut idx = 0usize;
        let lower_bytes = lower.as_bytes();
        let orig_bytes = out.as_bytes();
        while idx < out.len() {
            if lower[idx..].starts_with("bearer ") {
                redacted.push_str(&out[idx..idx + 7]);
                redacted.push_str(REDACTED);
                idx += 7;
                // skip token chars until whitespace or end
                while idx < out.len() && !orig_bytes[idx].is_ascii_whitespace() {
                    idx += 1;
                }
                // also skip the lower mirror
                let _ = lower_bytes;
            } else {
                let ch_len = utf8_char_len(orig_bytes[idx]);
                redacted.push_str(&out[idx..idx + ch_len]);
                idx += ch_len;
            }
        }
        out = redacted;
    }
    // sk- style API keys
    if out.contains("sk-") {
        // naive: replace sk- followed by alphanum
        let mut redacted = String::new();
        let bytes = out.as_bytes();
        let mut i = 0usize;
        while i < out.len() {
            if out[i..].starts_with("sk-") {
                redacted.push_str(REDACTED);
                i += 3;
                while i < out.len() && bytes[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                // swallow trailing alphanum/_/-
                while i < out.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
                {
                    i += 1;
                }
            } else {
                let ch_len = utf8_char_len(bytes[i]);
                redacted.push_str(&out[i..i + ch_len]);
                i += ch_len;
            }
        }
        out = redacted;
    }
    out
}

pub fn redact_delta(delta: &mut CompletionDelta) {
    if let Some(c) = delta.content.as_mut() {
        *c = redact_content_str(c);
    }
    if let Some(r) = delta.reasoning_content.as_mut() {
        *r = redact_content_str(r);
    }
    if let Some(a) = delta.tool_call_arguments_fragment.as_mut() {
        // Arguments may contain paths with secrets; redact JSON values with
        // secret-y keys if the fragment looks like JSON.
        if a.trim_start().starts_with('{') {
            if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(a) {
                if redact_json_value(&mut v) {
                    *a = serde_json::to_string(&v).unwrap_or_else(|_| a.clone());
                } else {
                    // Still scan raw string for bearer/sk patterns
                    *a = redact_content_str(a);
                }
            } else {
                *a = redact_content_str(a);
            }
        } else {
            *a = redact_content_str(a);
        }
    }
}

pub fn redact_json_value(v: &mut serde_json::Value) -> bool {
    let mut changed = false;
    match v {
        serde_json::Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                let lk = k.to_ascii_lowercase();
                if lk.contains("api_key")
                    || lk.contains("apikey")
                    || lk.contains("authorization")
                    || lk.contains("bearer")
                    || is_token_credential(&lk, val)
                    || lk.contains("secret")
                    || lk.contains("password")
                    || lk.contains("credential")
                {
                    if !val.is_string() || val.as_str() != Some(REDACTED) {
                        *val = serde_json::Value::String(REDACTED.to_string());
                        changed = true;
                    }
                } else if redact_json_value(val) {
                    changed = true;
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr.iter_mut() {
                if redact_json_value(item) {
                    changed = true;
                }
            }
        }
        serde_json::Value::String(s) => {
            let r = redact_content_str(s);
            if r != *s {
                *s = r;
                changed = true;
            }
        }
        _ => {}
    }
    changed
}

/// Whether a key that names a token holds a credential. A number is a usage count (`max_tokens`),
/// and an object under a plural key (`completion_tokens_details`) is read key by key.
fn is_token_credential(lower: &str, value: &serde_json::Value) -> bool {
    lower.contains("token")
        && !value.is_number()
        && !value.is_null()
        && !(lower.contains("tokens") && value.is_object())
}

fn utf8_char_len(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b >> 5 == 0b110 {
        2
    } else if b >> 4 == 0b1110 {
        3
    } else {
        4
    }
}

// ── Header validation ────────────────────────────────────────────

fn parse_header_line(line: &str, path: &str, scenario: &str) -> Result<CorpusHeader, CorpusError> {
    let h = serde_json::from_str::<CorpusHeader>(line).map_err(|e| CorpusError::Json {
        path: path.to_string(),
        source: e,
    })?;
    if h.scenario != scenario {
        // Allow but warn — the filename is the canonical scenario.
        eprintln!(
            "WARN: corpus header scenario '{}' != filename scenario '{}' at {}",
            h.scenario, scenario, path
        );
    }
    Ok(h)
}

fn validate_header(header: &CorpusHeader, path: &str, scenario: &str) -> Result<(), CorpusError> {
    if header.version != CORPUS_VERSION {
        return Err(CorpusError::VersionMismatch {
            scenario: scenario.to_string(),
            expected: CORPUS_VERSION,
            got: header.version,
            path: path.to_string(),
        });
    }
    if !header.redacted {
        return Err(CorpusError::NotRedacted {
            scenario: scenario.to_string(),
            path: path.to_string(),
        });
    }
    Ok(())
}

pub fn warn_on_schema_mismatch(
    scenario: &str,
    path: &str,
    expected_version: u32,
    got_version: u32,
) {
    if expected_version != got_version {
        eprintln!(
            "WARN: replay corpus schema mismatch for '{scenario}' at {path}: expected version {expected_version}, got {got_version} — fixture vs live wire shape diverged; refresh with {CORPUS_ENV_RECORD}=1"
        );
    }
}

pub fn check_live_compat(scenario: &str) -> Option<String> {
    match load_header(scenario) {
        Ok(h) => {
            if h.version != CORPUS_VERSION {
                let msg = format!(
                    "WARN: replay corpus schema mismatch for '{scenario}': expected version {CORPUS_VERSION}, got {} — refresh with {CORPUS_ENV_RECORD}=1",
                    h.version
                );
                eprintln!("{msg}");
                return Some(msg);
            }
            None
        }
        Err(e) => {
            let msg = format!("WARN: replay corpus missing or unreadable for '{scenario}': {e}");
            eprintln!("{msg}");
            Some(msg)
        }
    }
}

// ── Corpus I/O ────────────────────────────────────────────────────────────────

pub fn load_header(scenario: &str) -> Result<CorpusHeader, CorpusError> {
    let path = corpus_path(scenario);
    let ps = path.display().to_string();
    let content = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CorpusError::Missing {
                scenario: scenario.to_string(),
                path: ps.clone(),
            }
        } else {
            CorpusError::Io {
                path: ps.clone(),
                source: e,
            }
        }
    })?;
    let first = content.lines().next().unwrap_or("");
    if first.trim().is_empty() {
        return Err(CorpusError::Json {
            path: ps.clone(),
            source: serde_json::from_str::<CorpusHeader>("").unwrap_err(),
        });
    }
    let header = parse_header_line(first, &ps, scenario)?;
    validate_header(&header, &ps, scenario)?;
    Ok(header)
}

#[allow(dead_code)]
fn read_lines_after_header(path: &Path, ps: &str) -> Result<Vec<String>, CorpusError> {
    let content = std::fs::read_to_string(path).map_err(|e| CorpusError::Io {
        path: ps.to_string(),
        source: e,
    })?;
    let mut lines = content.lines();
    let _ = lines.next(); // header
    Ok(lines
        .filter(|l| !l.trim().is_empty())
        .map(|s| s.to_string())
        .collect())
}

pub fn load_deltas(scenario: &str) -> Result<Vec<CompletionDelta>, CorpusError> {
    let path = corpus_path(scenario);
    let ps = path.display().to_string();
    // Validate header first (version/redacted)
    let raw = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CorpusError::Missing {
                scenario: scenario.to_string(),
                path: ps.clone(),
            }
        } else {
            CorpusError::Io {
                path: ps.clone(),
                source: e,
            }
        }
    })?;
    let mut lines = raw.lines();
    let header_line = lines.next().unwrap_or("");
    if header_line.trim().is_empty() {
        return Err(CorpusError::Json {
            path: ps.clone(),
            source: serde_json::from_str::<CorpusHeader>("").unwrap_err(),
        });
    }
    let header = parse_header_line(header_line, &ps, scenario)?;
    validate_header(&header, &ps, scenario)?;
    let mut deltas = Vec::new();
    for (idx, line) in lines.enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Allow error corpora to be skipped when loading as deltas; they will
        // have an {"error":...} line that is not a delta. We skip it with a WARN.
        if trimmed.contains("\"error\"") {
            eprintln!(
                "WARN: skipping error line {} in delta corpus '{}' at {}:{}",
                idx + 2,
                scenario,
                ps,
                trimmed
            );
            continue;
        }
        let mut delta: CompletionDelta =
            serde_json::from_str(trimmed).map_err(|e| CorpusError::Json {
                path: format!("{ps}:{}", idx + 2),
                source: e,
            })?;
        // Verify round-trip compat: fixture vs live shape mismatch should WARN
        let round = serde_json::to_string(&delta).map_err(|e| CorpusError::Json {
            path: ps.clone(),
            source: e,
        })?;
        let reparsed: CompletionDelta =
            serde_json::from_str(&round).map_err(|e| CorpusError::Json {
                path: ps.clone(),
                source: e,
            })?;
        let _ = reparsed;
        // Live compat check: if the fixture delta fails to re-serialize with the
        // current struct (e.g. new required field), we will have already errored;
        // otherwise WARN if the fixture's JSON had unknown fields that were dropped.
        let original_value: serde_json::Value =
            serde_json::from_str(trimmed).unwrap_or(serde_json::Value::Null);
        let round_value: serde_json::Value =
            serde_json::from_str(&round).unwrap_or(serde_json::Value::Null);
        if original_value != round_value {
            // Unknown or renamed fields were dropped — signal staleness.
            eprintln!("WARN: replay corpus schema mismatch for '{scenario}' at {ps}:{} — fixture vs live wire shape diverged (original != round-tripped)", idx + 2);
        }
        redact_delta(&mut delta);
        deltas.push(delta);
    }
    Ok(deltas)
}

pub fn load_stored_errors(scenario: &str) -> Result<Vec<StoredError>, CorpusError> {
    let path = corpus_path(scenario);
    let ps = path.display().to_string();
    let raw = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CorpusError::Missing {
                scenario: scenario.to_string(),
                path: ps.clone(),
            }
        } else {
            CorpusError::Io {
                path: ps.clone(),
                source: e,
            }
        }
    })?;
    let mut lines = raw.lines();
    let header_line = lines.next().unwrap_or("");
    let header = parse_header_line(header_line, &ps, scenario)?;
    validate_header(&header, &ps, scenario)?;
    let mut out = Vec::new();
    for (idx, line) in lines.enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(wrapped) = serde_json::from_str::<CorpusErrorLine>(trimmed) {
            out.push(wrapped.error);
        } else if let Ok(err) = serde_json::from_str::<StoredError>(trimmed) {
            out.push(err);
        } else {
            return Err(CorpusError::Json {
                path: format!("{ps}:{}", idx + 2),
                source: serde_json::from_str::<serde_json::Value>(trimmed).unwrap_err(),
            });
        }
    }
    Ok(out)
}

pub fn load_failover_events(scenario: &str) -> Result<Vec<FailoverEvent>, CorpusError> {
    let path = corpus_path(scenario);
    let ps = path.display().to_string();
    let raw = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CorpusError::Missing {
                scenario: scenario.to_string(),
                path: ps.clone(),
            }
        } else {
            CorpusError::Io {
                path: ps.clone(),
                source: e,
            }
        }
    })?;
    let mut lines = raw.lines();
    let header_line = lines.next().unwrap_or("");
    let header = parse_header_line(header_line, &ps, scenario)?;
    validate_header(&header, &ps, scenario)?;
    let mut out = Vec::new();
    for (idx, line) in lines.enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let stored: StoredFailoverEvent =
            serde_json::from_str(trimmed).map_err(|e| CorpusError::Json {
                path: format!("{ps}:{}", idx + 2),
                source: e,
            })?;
        out.push(FailoverEvent {
            from: stored.from,
            to: (!stored.to.is_empty()).then_some(stored.to),
            reason: stored.reason,
            breaker_skipped: stored.breaker_skipped,
        });
    }
    Ok(out)
}

pub fn load_usage_rollups(scenario: &str) -> Result<Vec<UsageRollup>, CorpusError> {
    let path = corpus_path(scenario);
    let ps = path.display().to_string();
    let raw = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CorpusError::Missing {
                scenario: scenario.to_string(),
                path: ps.clone(),
            }
        } else {
            CorpusError::Io {
                path: ps.clone(),
                source: e,
            }
        }
    })?;
    let mut lines = raw.lines();
    let header_line = lines.next().unwrap_or("");
    let header = parse_header_line(header_line, &ps, scenario)?;
    validate_header(&header, &ps, scenario)?;
    let mut out = Vec::new();
    for (idx, line) in lines.enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rollup: UsageRollup = serde_json::from_str(trimmed).map_err(|e| CorpusError::Json {
            path: format!("{ps}:{}", idx + 2),
            source: e,
        })?;
        out.push(rollup);
    }
    Ok(out)
}

pub fn ensure_required_scenarios() -> Result<(), CorpusError> {
    for scenario in REQUIRED_SCENARIOS {
        let h = load_header(scenario)?;
        let _ = h;
    }
    Ok(())
}

// ── Recording (live capture) ──────────────────────────────────────────────────

fn ensure_corpus_dir() -> Result<PathBuf, CorpusError> {
    let dir = corpus_dir();
    std::fs::create_dir_all(&dir).map_err(|e| CorpusError::Io {
        path: dir.display().to_string(),
        source: e,
    })?;
    Ok(dir)
}

/// Whether a scenario name is a plain file name, so recording stays inside the corpus directory.
fn plain_scenario_name(scenario: &str) -> bool {
    !scenario.is_empty() && !scenario.contains(['/', '\\']) && !scenario.contains("..")
}

fn record_path(dir: &Path, scenario: &str) -> Result<PathBuf, CorpusError> {
    if !plain_scenario_name(scenario) {
        return Err(CorpusError::Io {
            path: scenario.to_string(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "scenario must be a plain file name",
            ),
        });
    }
    Ok(dir.join(format!("{scenario}.jsonl")))
}

/// A recorded error body with its secrets removed; a body that is not JSON is scanned as text.
fn redact_error_body(body: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(mut parsed) => {
            redact_json_value(&mut parsed);
            serde_json::to_string(&parsed).unwrap_or_else(|_| redact_content_str(body))
        }
        Err(_) => redact_content_str(body),
    }
}

pub fn record_deltas(
    scenario: &str,
    deltas: &[CompletionDelta],
    provider: Option<&str>,
    model: Option<&str>,
) -> Result<(), CorpusError> {
    let dir = ensure_corpus_dir()?;
    let path = record_path(&dir, scenario)?;
    let ps = path.display().to_string();
    let header = CorpusHeader {
        version: CORPUS_VERSION,
        scenario: scenario.to_string(),
        recorded_at: Some(current_timestamp_iso()),
        redacted: true,
        provider: provider.map(|s| s.to_string()),
        model: model.map(|s| s.to_string()),
    };
    let mut out = String::new();
    out.push_str(
        &serde_json::to_string(&header).map_err(|e| CorpusError::Json {
            path: ps.clone(),
            source: e,
        })?,
    );
    out.push('\n');
    for d in deltas {
        let mut redacted = d.clone();
        redact_delta(&mut redacted);
        out.push_str(
            &serde_json::to_string(&redacted).map_err(|e| CorpusError::Json {
                path: ps.clone(),
                source: e,
            })?,
        );
        out.push('\n');
    }
    // Atomic write (rightkit-fs).
    rightkit_fs::atomic_write(&path, out.as_bytes()).map_err(|e| CorpusError::Io {
        path: ps.clone(),
        source: std::io::Error::other(e.to_string()),
    })?;
    Ok(())
}

pub fn record_errors(
    scenario: &str,
    errors: &[StoredError],
    provider: Option<&str>,
    model: Option<&str>,
) -> Result<(), CorpusError> {
    let dir = ensure_corpus_dir()?;
    let path = record_path(&dir, scenario)?;
    let ps = path.display().to_string();
    let header = CorpusHeader {
        version: CORPUS_VERSION,
        scenario: scenario.to_string(),
        recorded_at: Some(current_timestamp_iso()),
        redacted: true,
        provider: provider.map(|s| s.to_string()),
        model: model.map(|s| s.to_string()),
    };
    let mut out = String::new();
    out.push_str(
        &serde_json::to_string(&header).map_err(|e| CorpusError::Json {
            path: ps.clone(),
            source: e,
        })?,
    );
    out.push('\n');
    for e in errors {
        let mut redacted = e.clone();
        if let Some(b) = redacted.body.as_mut() {
            *b = redact_error_body(b);
        }
        let line = CorpusErrorLine { error: redacted };
        out.push_str(
            &serde_json::to_string(&line).map_err(|e| CorpusError::Json {
                path: ps.clone(),
                source: e,
            })?,
        );
        out.push('\n');
    }
    rightkit_fs::atomic_write(&path, out.as_bytes()).map_err(|e| CorpusError::Io {
        path: ps.clone(),
        source: std::io::Error::other(e.to_string()),
    })?;
    Ok(())
}

pub fn record_failover_events(
    scenario: &str,
    events: &[FailoverEvent],
    provider: Option<&str>,
    model: Option<&str>,
) -> Result<(), CorpusError> {
    let dir = ensure_corpus_dir()?;
    let path = record_path(&dir, scenario)?;
    let ps = path.display().to_string();
    let header = CorpusHeader {
        version: CORPUS_VERSION,
        scenario: scenario.to_string(),
        recorded_at: Some(current_timestamp_iso()),
        redacted: true,
        provider: provider.map(|s| s.to_string()),
        model: model.map(|s| s.to_string()),
    };
    let mut out = String::new();
    out.push_str(
        &serde_json::to_string(&header).map_err(|e| CorpusError::Json {
            path: ps.clone(),
            source: e,
        })?,
    );
    out.push('\n');
    for ev in events {
        let stored = StoredFailoverEvent {
            from: ev.from.clone(),
            to: ev.to.clone().unwrap_or_default(),
            reason: redact_content_str(&ev.reason),
            breaker_skipped: ev.breaker_skipped,
        };
        out.push_str(
            &serde_json::to_string(&stored).map_err(|e| CorpusError::Json {
                path: ps.clone(),
                source: e,
            })?,
        );
        out.push('\n');
    }
    rightkit_fs::atomic_write(&path, out.as_bytes()).map_err(|e| CorpusError::Io {
        path: ps.clone(),
        source: std::io::Error::other(e.to_string()),
    })?;
    Ok(())
}

pub fn record_usage_rollups(
    scenario: &str,
    rollups: &[UsageRollup],
    provider: Option<&str>,
    model: Option<&str>,
) -> Result<(), CorpusError> {
    let dir = ensure_corpus_dir()?;
    let path = record_path(&dir, scenario)?;
    let ps = path.display().to_string();
    let header = CorpusHeader {
        version: CORPUS_VERSION,
        scenario: scenario.to_string(),
        recorded_at: Some(current_timestamp_iso()),
        redacted: true,
        provider: provider.map(|s| s.to_string()),
        model: model.map(|s| s.to_string()),
    };
    let mut out = String::new();
    out.push_str(
        &serde_json::to_string(&header).map_err(|e| CorpusError::Json {
            path: ps.clone(),
            source: e,
        })?,
    );
    out.push('\n');
    for r in rollups {
        out.push_str(&serde_json::to_string(r).map_err(|e| CorpusError::Json {
            path: ps.clone(),
            source: e,
        })?);
        out.push('\n');
    }
    rightkit_fs::atomic_write(&path, out.as_bytes()).map_err(|e| CorpusError::Io {
        path: ps.clone(),
        source: std::io::Error::other(e.to_string()),
    })?;
    Ok(())
}

/// Record when `RIGHTKIT_RECORD_REPLAY=1`; otherwise a no-op. Errors are
/// logged to stderr but do not fail the caller — recording must never break
/// live traffic.
pub fn maybe_record_deltas(scenario: &str, deltas: &[CompletionDelta]) -> bool {
    if !is_record_mode() {
        return false;
    }
    match record_deltas(scenario, deltas, None, None) {
        Ok(_) => {
            eprintln!(
                "recorded replay corpus '{scenario}' ({} deltas) to {}",
                deltas.len(),
                corpus_path(scenario).display()
            );
            true
        }
        Err(e) => {
            eprintln!("WARN: failed to record replay corpus '{scenario}': {e}");
            false
        }
    }
}

pub fn maybe_record_turn(scenario: &str, turn: &CompletedTurn) -> bool {
    if !is_record_mode() {
        return false;
    }
    // Synthesize a delta script from the turn for recording.
    let deltas = turn_to_deltas(turn);
    maybe_record_deltas(scenario, &deltas)
}

fn turn_to_deltas(turn: &CompletedTurn) -> Vec<CompletionDelta> {
    let mut out = Vec::new();
    if !turn.text.is_empty() {
        out.push(CompletionDelta {
            index: 0,
            id: Some("chatcmpl-recorded".into()),
            role: Some("assistant".into()),
            content: Some(turn.text.clone()),
            reasoning_content: turn.reasoning.clone(),
            tool_call_name: None,
            tool_call_arguments_fragment: None,
            finish_reason: turn.finish_reason.clone(),
        });
    }
    for (i, tc) in turn.tool_calls.iter().enumerate() {
        out.push(CompletionDelta {
            index: i,
            id: Some(tc.id.clone()),
            role: Some("assistant".into()),
            content: None,
            reasoning_content: None,
            tool_call_name: Some(tc.name.clone()),
            tool_call_arguments_fragment: Some(tc.arguments_json.clone()),
            finish_reason: None,
        });
    }
    if out.is_empty() {
        out.push(CompletionDelta {
            index: 0,
            id: Some("chatcmpl-recorded".into()),
            role: Some("assistant".into()),
            content: Some(String::new()),
            reasoning_content: None,
            tool_call_name: None,
            tool_call_arguments_fragment: None,
            finish_reason: Some("stop".into()),
        });
    }
    out
}

// ── Error scenario helpers ────────────────────────────────────────────────────

fn stored_error_to_provider(e: &StoredError) -> ProviderError {
    match e.kind.as_str() {
        "auth" => ProviderError::Auth,
        "rate_limited" => ProviderError::RateLimited {
            retry_after_secs: e.retry_after_secs.unwrap_or(5),
        },
        "http" => ProviderError::Http {
            status: e.status.unwrap_or(500),
            body: e
                .body
                .clone()
                .unwrap_or_else(|| e.message.clone().unwrap_or_default()),
        },
        "sse" => ProviderError::Sse(
            e.body
                .clone()
                .unwrap_or_else(|| e.message.clone().unwrap_or_default()),
        ),
        "network" => ProviderError::Network(
            e.message
                .clone()
                .unwrap_or_else(|| e.body.clone().unwrap_or_default()),
        ),
        "provider" => ProviderError::Provider(
            e.message
                .clone()
                .unwrap_or_else(|| e.body.clone().unwrap_or_default()),
        ),
        _ => ProviderError::Provider(
            e.message
                .clone()
                .unwrap_or_else(|| format!("unknown kind {}", e.kind)),
        ),
    }
}

pub fn load_auth_failure() -> Result<ProviderError, CorpusError> {
    let errs = load_stored_errors("auth_failure")?;
    errs.first()
        .map(stored_error_to_provider)
        .ok_or_else(|| CorpusError::Json {
            path: corpus_path("auth_failure").display().to_string(),
            source: serde_json::from_str::<serde_json::Value>("").unwrap_err(),
        })
}
pub fn load_rate_limit() -> Result<ProviderError, CorpusError> {
    let errs = load_stored_errors("rate_limit")?;
    errs.first()
        .map(stored_error_to_provider)
        .ok_or_else(|| CorpusError::Json {
            path: corpus_path("rate_limit").display().to_string(),
            source: serde_json::from_str::<serde_json::Value>("").unwrap_err(),
        })
}
pub fn load_context_overflow() -> Result<ProviderError, CorpusError> {
    let errs = load_stored_errors("context_overflow")?;
    errs.first()
        .map(stored_error_to_provider)
        .ok_or_else(|| CorpusError::Json {
            path: corpus_path("context_overflow").display().to_string(),
            source: serde_json::from_str::<serde_json::Value>("").unwrap_err(),
        })
}

// Convenience that falls back to a hand-crafted error when corpus is missing
// (so the error-scenario tests still pass in a fresh checkout before the
// corpus has been bootstrapped, but they WARN).
fn fallback_auth_error() -> ProviderError {
    eprintln!("WARN: auth_failure corpus missing — using fallback redacted fixture; run with {CORPUS_ENV_RECORD}=1 to capture live traffic");
    ProviderError::Auth
}
fn fallback_rate_limit_error() -> ProviderError {
    eprintln!("WARN: rate_limit corpus missing — using fallback redacted fixture; run with {CORPUS_ENV_RECORD}=1");
    ProviderError::RateLimited {
        retry_after_secs: 5,
    }
}
fn fallback_context_overflow_error() -> ProviderError {
    eprintln!("WARN: context_overflow corpus missing — using fallback redacted fixture; run with {CORPUS_ENV_RECORD}=1");
    ProviderError::Http {
        status: 400,
        body: "context_length_exceeded: prompt is too long [REDACTED]".into(),
    }
}

pub fn auth_failure_error() -> ProviderError {
    load_auth_failure().unwrap_or_else(|_| fallback_auth_error())
}
pub fn rate_limit_error() -> ProviderError {
    load_rate_limit().unwrap_or_else(|_| fallback_rate_limit_error())
}
pub fn context_overflow_error() -> ProviderError {
    load_context_overflow().unwrap_or_else(|_| fallback_context_overflow_error())
}

// ── DeltaScript / original surface — now corpus-backed ───────────────────────

/// A recorded/replayed sequence of [`CompletionDelta`]s.
#[derive(Debug, Clone)]
pub struct DeltaScript {
    pub name: String,
    pub deltas: Vec<CompletionDelta>,
}

impl DeltaScript {
    fn from_deltas(name: &str, deltas: Vec<CompletionDelta>) -> Self {
        Self {
            name: name.to_string(),
            deltas,
        }
    }

    fn load_or_fallback(name: &str, fallback: Vec<CompletionDelta>) -> Self {
        match load_deltas(name) {
            Ok(deltas) => Self::from_deltas(name, deltas),
            Err(e) => {
                eprintln!("WARN: DeltaScript '{name}' corpus load failed ({e}) — using fallback fixture; refresh with {CORPUS_ENV_RECORD}=1");
                // Only a missing fixture is seeded; an existing one that failed to load is kept.
                if is_record_mode() && !corpus_path(name).exists() {
                    let _ = record_deltas(name, &fallback, None, None);
                }
                Self::from_deltas(name, fallback)
            }
        }
    }

    /// Streamed text reply that produces "Done." in two fragments.
    pub fn short_text_reply() -> Self {
        let fallback = vec![
            CompletionDelta {
                index: 0,
                id: Some("chatcmpl-1".into()),
                role: Some("assistant".into()),
                content: Some("Don".into()),
                reasoning_content: None,
                tool_call_name: None,
                tool_call_arguments_fragment: None,
                finish_reason: None,
            },
            CompletionDelta {
                index: 0,
                id: None,
                role: None,
                content: Some("e.".into()),
                reasoning_content: None,
                tool_call_name: None,
                tool_call_arguments_fragment: None,
                finish_reason: Some("stop".into()),
            },
        ];
        Self::load_or_fallback("short_text_reply", fallback)
    }

    /// Streamed tool-call reply with one tool call assembled from three
    /// argument fragments.
    pub fn single_tool_call() -> Self {
        let fallback = vec![
            CompletionDelta {
                index: 0,
                id: Some("chatcmpl-2".into()),
                role: Some("assistant".into()),
                content: None,
                reasoning_content: None,
                tool_call_name: Some("read_file".into()),
                tool_call_arguments_fragment: Some(r#"{"path":"#.into()),
                finish_reason: None,
            },
            CompletionDelta {
                index: 0,
                id: None,
                role: None,
                content: None,
                reasoning_content: None,
                tool_call_name: None,
                tool_call_arguments_fragment: Some(r#""/etc/hosts"}"#.into()),
                finish_reason: None,
            },
            CompletionDelta {
                index: 0,
                id: None,
                role: None,
                content: None,
                reasoning_content: None,
                tool_call_name: None,
                tool_call_arguments_fragment: None,
                finish_reason: Some("tool_calls".into()),
            },
        ];
        Self::load_or_fallback("single_tool_call", fallback)
    }

    /// Scripted malformed delta sequence: a delta with non-printable bytes
    /// that the SSE re-assembler must surface as a [`ProviderError`].
    pub fn malformed_midstream() -> Self {
        let fallback = {
            let mut d = Self::short_text_reply_fallback_deltas();
            d.insert(
                1,
                CompletionDelta {
                    index: 0,
                    id: None,
                    role: None,
                    content: Some("\0xff\u{fe}".into()),
                    reasoning_content: None,
                    tool_call_name: None,
                    tool_call_arguments_fragment: None,
                    finish_reason: None,
                },
            );
            d
        };
        Self::load_or_fallback("malformed_midstream", fallback)
    }

    fn short_text_reply_fallback_deltas() -> Vec<CompletionDelta> {
        vec![
            CompletionDelta {
                index: 0,
                id: Some("chatcmpl-1".into()),
                role: Some("assistant".into()),
                content: Some("Don".into()),
                reasoning_content: None,
                tool_call_name: None,
                tool_call_arguments_fragment: None,
                finish_reason: None,
            },
            CompletionDelta {
                index: 0,
                id: None,
                role: None,
                content: Some("e.".into()),
                reasoning_content: None,
                tool_call_name: None,
                tool_call_arguments_fragment: None,
                finish_reason: Some("stop".into()),
            },
        ]
    }

    /// Cancelled mid-stream: a hint the test should drop the transport
    /// after the first delta.
    pub fn cancel_midstream() -> Self {
        let fallback = vec![CompletionDelta {
            index: 0,
            id: Some("chatcmpl-3".into()),
            role: Some("assistant".into()),
            content: Some("partial".into()),
            reasoning_content: None,
            tool_call_name: None,
            tool_call_arguments_fragment: None,
            finish_reason: Some("stop".into()),
        }];
        Self::load_or_fallback("cancel_midstream", fallback)
    }

    /// Auth-failure scenario — the provider rejected the request with 401.
    /// The corpus stores a redacted `ProviderError::Auth`; this script carries
    /// an empty delta list and is used via [`auth_failure_error`] for the
    /// typed error check. The delta list is intentionally empty so that
    /// `ReplayRecorder` tests that assert on `assembled_text` are not polluted.
    pub fn auth_failure() -> Self {
        // Try to load from corpus; if present the deltas will be empty (error corpus).
        match load_deltas("auth_failure") {
            Ok(d) => Self::from_deltas("auth_failure", d),
            Err(e) => {
                eprintln!("WARN: DeltaScript 'auth_failure' corpus load failed ({e}); no deltas");
                Self::from_deltas("auth_failure", Vec::new())
            }
        }
    }
    /// Rate-limit scenario — the provider returned 429 with Retry-After.
    pub fn rate_limit() -> Self {
        match load_deltas("rate_limit") {
            Ok(d) => Self::from_deltas("rate_limit", d),
            Err(e) => {
                eprintln!("WARN: DeltaScript 'rate_limit' corpus load failed ({e}); no deltas");
                Self::from_deltas("rate_limit", Vec::new())
            }
        }
    }
    /// Context-overflow scenario — the provider rejected the request for
    /// excessive context length (400 + `context_length_exceeded`).
    pub fn context_overflow() -> Self {
        match load_deltas("context_overflow") {
            Ok(d) => Self::from_deltas("context_overflow", d),
            Err(e) => {
                eprintln!(
                    "WARN: DeltaScript 'context_overflow' corpus load failed ({e}); no deltas"
                );
                Self::from_deltas("context_overflow", Vec::new())
            }
        }
    }

    /// Load a named scenario directly from the corpus (no fallback). Useful
    /// for `replay vs live mismatch → warn` tests that must fail when the
    /// corpus is absent.
    pub fn from_corpus(scenario: &str) -> Result<Self, CorpusError> {
        let deltas = load_deltas(scenario)?;
        Ok(Self::from_deltas(scenario, deltas))
    }
}

/// Replay-of-record transcript consumer. Each call to `apply(delta)`
/// records the delta; `replay()` walks the recording and exposes it for
/// comparison or for replaying into a fresh client.
#[derive(Debug, Default)]
pub struct ReplayRecorder {
    pub script_name: String,
    pub recorded: Vec<CompletionDelta>,
    pub malformed_event_count: u32,
}

impl ReplayRecorder {
    pub fn new(script_name: impl Into<String>) -> Self {
        Self {
            script_name: script_name.into(),
            ..Default::default()
        }
    }

    /// Apply a delta; counts malformed frames in `content`. Deterministic —
    /// any `content` containing non-printable ASCII bytes counts as a
    /// malformed frame. The real transport's SSE parser would emit a
    /// [`ProviderError::Sse`] in the same situation; the fixture mirrors
    /// that signal without parsing bytes.
    pub fn apply(&mut self, delta: CompletionDelta) {
        let malformed = delta
            .content
            .as_deref()
            .map(|content| content.bytes().any(|b| b < 0x09 || (b > 0x0d && b < 0x20)))
            .unwrap_or(false);
        if malformed {
            self.malformed_event_count += 1;
        }
        self.recorded.push(delta);
    }

    pub fn replay_into(&self, sink: &mut ReplayRecorder) -> usize {
        let mut count = 0usize;
        for d in &self.recorded {
            sink.apply(d.clone());
            count += 1;
        }
        count
    }

    /// Return the recorded text fragments in order (skips null/empty),
    /// concatenated with no delimiter — the test asserts on equality.
    pub fn assembled_text(&self) -> String {
        self.recorded
            .iter()
            .filter_map(|d| d.content.clone())
            .collect()
    }
}

/// Producer side: crafts a [`CompletedTurn`] from a [`DeltaScript`].
///
/// `produce` is reference-only — the real provider does the actual
/// transport; this harness just materializes a stable replay value from
/// the script so tests can assert determinism.
#[derive(Debug, Default)]
pub struct ScriptedProducer {
    states: Mutex<HashMap<String, usize>>,
}

impl ScriptedProducer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn produce(&self, script: &DeltaScript) -> CompletedTurn {
        let mut states = self.states.lock().unwrap();
        *states.entry(script.name.clone()).or_insert(0) += 1;
        CompletedTurn {
            text: script
                .deltas
                .iter()
                .filter_map(|d| d.content.clone())
                .collect(),
            ..Default::default()
        }
    }
}

/// Retry/failover fixture: a typed sequence of [`FailoverEvent`]s emitted
/// by the (removed) local failover middleware, as the corpus stores them; used
/// standalone to assert corpus determinism.
#[derive(Debug, Clone)]
pub struct FailoverScript {
    pub name: String,
    pub events: Vec<FailoverEvent>,
}

impl FailoverScript {
    fn load_or_fallback(name: &str, fallback: Vec<FailoverEvent>) -> Self {
        match load_failover_events(name) {
            Ok(events) => Self {
                name: name.to_string(),
                events,
            },
            Err(e) => {
                eprintln!("WARN: FailoverScript '{name}' corpus load failed ({e}) — using fallback fixture; refresh with {CORPUS_ENV_RECORD}=1");
                if is_record_mode() {
                    let _ = record_failover_events(name, &fallback, None, None);
                }
                Self {
                    name: name.to_string(),
                    events: fallback,
                }
            }
        }
    }

    /// Two attempts on the primary (both transient 503), then success on
    /// the secondary's first try.
    pub fn retry_then_succeed() -> Self {
        let fallback = vec![
            FailoverEvent {
                from: "primary".into(),
                to: Some("secondary".into()),
                reason: "transient 503".into(),
                breaker_skipped: false,
            },
            FailoverEvent {
                from: "secondary".into(),
                to: Some("primary".into()),
                reason: "upstream rejected".into(),
                breaker_skipped: false,
            },
        ];
        Self::load_or_fallback("retry_then_succeed", fallback)
    }

    /// Policy-exhausted: every route attempted, no success.
    pub fn policy_exhausted() -> Self {
        let fallback = vec![
            FailoverEvent {
                from: "primary".into(),
                to: Some("secondary".into()),
                reason: "503".into(),
                breaker_skipped: false,
            },
            FailoverEvent {
                from: "secondary".into(),
                to: Some("tertiary".into()),
                reason: "503".into(),
                breaker_skipped: true,
            },
        ];
        Self::load_or_fallback("policy_exhausted", fallback)
    }
}

/// Cancellation token the replay harness observes. Cancelling mid-run
/// aborts the next `apply` call.
#[derive(Debug, Default, Clone)]
pub struct CancelToken {
    inner: Arc<Mutex<bool>>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        *self.inner.lock().unwrap() = true;
    }

    pub fn is_cancelled(&self) -> bool {
        *self.inner.lock().unwrap()
    }

    pub fn gate(&self) -> Result<(), ProviderError> {
        if self.is_cancelled() {
            Err(ProviderError::Network("cancelled".into()))
        } else {
            Ok(())
        }
    }
}

/// End-of-stream usage accounting the replay harness collects.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRollup {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
}

impl UsageRollup {
    pub fn from_rollups(samples: &[Self]) -> Self {
        let mut total = Self::default();
        for s in samples {
            total.prompt_tokens += s.prompt_tokens;
            total.completion_tokens += s.completion_tokens;
            total.cache_read_tokens += s.cache_read_tokens;
            total.cache_creation_tokens += s.cache_creation_tokens;
        }
        total
    }

    pub fn is_zero(&self) -> bool {
        self.prompt_tokens == 0
            && self.completion_tokens == 0
            && self.cache_read_tokens == 0
            && self.cache_creation_tokens == 0
    }
}

/// A pre-baked usage sequence the tests replay.
#[derive(Debug, Clone)]
pub struct UsageScript {
    pub name: String,
    pub rollups: Vec<UsageRollup>,
}

impl UsageScript {
    fn load_or_fallback(name: &str, fallback: Vec<UsageRollup>) -> Self {
        match load_usage_rollups(name) {
            Ok(rollups) => Self {
                name: name.to_string(),
                rollups,
            },
            Err(e) => {
                eprintln!("WARN: UsageScript '{name}' corpus load failed ({e}) — using fallback fixture; refresh with {CORPUS_ENV_RECORD}=1");
                if is_record_mode() {
                    let _ = record_usage_rollups(name, &fallback, None, None);
                }
                Self {
                    name: name.to_string(),
                    rollups: fallback,
                }
            }
        }
    }

    pub fn two_turns() -> Self {
        let fallback = vec![
            UsageRollup {
                prompt_tokens: 120,
                completion_tokens: 22,
                cache_read_tokens: 60,
                cache_creation_tokens: 0,
            },
            UsageRollup {
                prompt_tokens: 240,
                completion_tokens: 30,
                cache_read_tokens: 110,
                cache_creation_tokens: 18,
            },
        ];
        Self::load_or_fallback("two_turns", fallback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reassembler::ToolCallChunkReassembler;
    use rightkit_agent_engine_protocol::ToolCall;

    /// The header of a script on disk. No fallback: a missing or broken script fails its test.
    fn header_on_disk(scenario: &str) -> CorpusHeader {
        let path = corpus_path(scenario).display().to_string();
        let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let header = parse_header_line(raw.lines().next().unwrap(), &path, scenario).unwrap();
        validate_header(&header, &path, scenario).unwrap();
        header
    }

    /// The lines after the header of a scenario on disk, error lines left out as the loader does.
    fn lines_on_disk<T: serde::de::DeserializeOwned>(scenario: &str) -> Vec<T> {
        let path = corpus_path(scenario);
        let raw = std::fs::read_to_string(&path).unwrap();
        raw.lines()
            .skip(1)
            .filter(|line| !line.trim().is_empty() && !line.contains("\"error\""))
            .map(|line| {
                serde_json::from_str(line).unwrap_or_else(|e| panic!("{scenario}: {e}: {line}"))
            })
            .collect()
    }

    /// A header that is valid for every check except the one a test changes.
    fn scenario_header(scenario: &str) -> CorpusHeader {
        CorpusHeader {
            version: CORPUS_VERSION,
            scenario: scenario.to_string(),
            recorded_at: None,
            redacted: true,
            provider: None,
            model: None,
        }
    }

    fn apply_to_reassembler(
        script: &DeltaScript,
        reassembler: &mut ToolCallChunkReassembler,
    ) -> Vec<ToolCall> {
        let mut triggered_tool_end = false;
        for delta in &script.deltas {
            if delta.tool_call_name.is_some()
                || delta.tool_call_arguments_fragment.is_some()
                || delta.id.is_some()
            {
                reassembler
                    .process_delta(
                        delta.index as u64,
                        delta.id.as_deref(),
                        delta.tool_call_name.as_deref(),
                        delta.tool_call_arguments_fragment.as_deref().unwrap_or(""),
                    )
                    .expect("scripted delta is well-formed");
            }
            if delta.finish_reason.as_deref() == Some("tool_calls") {
                triggered_tool_end = true;
            }
        }
        if triggered_tool_end {
            reassembler
                .drain_completed()
                .expect("scripted tool call is complete")
                .into_iter()
                .map(|call| ToolCall {
                    id: call.id,
                    name: call.name,
                    arguments_json: call.arguments,
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    #[test]
    fn delta_script_short_text_reply_assembles_to_done() {
        let script = DeltaScript::short_text_reply();
        let mut recorder = ReplayRecorder::new(script.name.clone());
        for delta in &script.deltas {
            recorder.apply(delta.clone());
        }
        assert_eq!(recorder.assembled_text(), "Done.");
        assert_eq!(recorder.malformed_event_count, 0);
    }

    #[test]
    fn delta_script_single_tool_call_assembles_one_tool_call() {
        let script = DeltaScript::single_tool_call();
        let mut reassembler = ToolCallChunkReassembler::new();
        let tools = apply_to_reassembler(&script, &mut reassembler);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "read_file");
        assert!(
            tools[0].arguments_json.contains("/etc/hosts"),
            "arguments should contain the streamed path: {}",
            tools[0].arguments_json
        );
    }

    #[test]
    fn delta_script_malformed_midstream_counts_one_malformed_event() {
        let script = DeltaScript::malformed_midstream();
        let mut recorder = ReplayRecorder::new(script.name.clone());
        for delta in &script.deltas {
            recorder.apply(delta.clone());
        }
        assert_eq!(recorder.malformed_event_count, 1);
        assert_eq!(recorder.recorded.len(), script.deltas.len());
    }

    #[test]
    fn delta_script_cancel_midstream_emits_partial_text() {
        let token = CancelToken::new();
        let script = DeltaScript::cancel_midstream();
        let mut recorder = ReplayRecorder::new(script.name.clone());
        for (i, delta) in script.deltas.iter().enumerate() {
            token.gate().expect("not yet cancelled");
            recorder.apply(delta.clone());
            if i == 0 {
                token.cancel();
            }
        }
        assert!(token.is_cancelled());
        assert!(token.gate().is_err());
        assert_eq!(recorder.assembled_text(), "partial");
    }

    #[test]
    fn replay_recorder_round_trips_through_second_recorder() {
        let script = DeltaScript::short_text_reply();
        let mut first = ReplayRecorder::new(script.name.clone());
        for d in &script.deltas {
            first.apply(d.clone());
        }
        let mut second = ReplayRecorder::new(script.name.clone());
        let count = first.replay_into(&mut second);
        assert_eq!(count, script.deltas.len());
        assert_eq!(first.assembled_text(), second.assembled_text());
        assert_eq!(first.recorded.len(), second.recorded.len());
    }

    #[test]
    fn failover_script_policy_exhausted_carries_breaker_skipped_flag() {
        let script = FailoverScript::policy_exhausted();
        let last_skipped = script.events.last().map(|ev| ev.breaker_skipped);
        assert_eq!(last_skipped, Some(true));
    }

    #[test]
    fn cancel_token_default_is_open_and_can_be_cancelled() {
        let token = CancelToken::new();
        assert!(token.gate().is_ok());
        token.cancel();
        assert!(token.gate().is_err());
    }

    #[test]
    fn cancel_token_clone_shares_state() {
        let a = CancelToken::new();
        let b = a.clone();
        a.cancel();
        assert!(b.is_cancelled());
    }

    #[test]
    fn usage_script_two_turns_aggregates_correctly() {
        let s = UsageScript::two_turns();
        let total = UsageRollup::from_rollups(&s.rollups);
        assert_eq!(total.prompt_tokens, 360);
        assert_eq!(total.completion_tokens, 52);
        assert_eq!(total.cache_read_tokens, 170);
        assert_eq!(total.cache_creation_tokens, 18);
    }

    #[test]
    fn corpus_dir_resolves_and_required_scenarios_present() {
        let dir = corpus_dir();
        assert!(
            dir.to_string_lossy().contains("replay-corpus"),
            "corpus_dir should point at replay-corpus, got {}",
            dir.display()
        );
        for scenario in REQUIRED_SCENARIOS {
            let h = header_on_disk(scenario);
            assert_eq!(
                h.version, CORPUS_VERSION,
                "scenario '{scenario}' version mismatch"
            );
            assert!(h.redacted, "scenario '{scenario}' must be marked redacted");
            assert_eq!(h.scenario, *scenario, "header scenario mismatch");
        }
    }

    #[test]
    fn corpus_headers_are_redacted() {
        for scenario in REQUIRED_SCENARIOS {
            let h = header_on_disk(scenario);
            assert!(
                h.redacted,
                "header for '{scenario}' must have redacted=true"
            );
        }
        // Stored delta content must not carry raw bearer tokens.
        let deltas: Vec<CompletionDelta> = lines_on_disk("short_text_reply");
        for d in &deltas {
            for s in [
                &d.content,
                &d.reasoning_content,
                &d.tool_call_arguments_fragment,
            ]
            .into_iter()
            .flatten()
            {
                assert!(
                    !s.to_lowercase().contains("bearer sk-"),
                    "delta should be redacted: {s}"
                );
            }
        }
    }

    #[test]
    fn corpus_version_mismatch_is_detected() {
        let h = scenario_header("short_text_reply");
        let path = corpus_path("short_text_reply").display().to_string();
        warn_on_schema_mismatch("short_text_reply", &path, CORPUS_VERSION, 999);
        let mut bad = h.clone();
        bad.version = 999;
        let err = validate_header(&bad, "fixture.jsonl", "short_text_reply").unwrap_err();
        assert!(
            err.to_string().contains("version mismatch"),
            "expected version mismatch, got {err}"
        );
    }

    #[test]
    fn not_redacted_corpus_is_rejected() {
        let mut h = scenario_header("short_text_reply");
        h.redacted = false;
        let err = validate_header(&h, "fixture.jsonl", "short_text_reply").unwrap_err();
        assert!(
            err.to_string().contains("not marked redacted"),
            "expected NotRedacted, got {err}"
        );
    }

    #[test]
    fn auth_rate_limit_context_scenarios_are_classified_correctly() {
        for scenario in NAMED_ERROR_SCENARIOS {
            let h = header_on_disk(scenario);
            assert!(h.redacted);
        }
        let auth = auth_failure_error();
        assert!(
            matches!(auth, ProviderError::Auth),
            "auth_failure should be ProviderError::Auth, got {auth:?}"
        );
        let rate = rate_limit_error();
        assert!(
            matches!(rate, ProviderError::RateLimited { .. }),
            "rate_limit should be RateLimited, got {rate:?}"
        );
        match context_overflow_error() {
            ProviderError::Http { status, body } => {
                assert_eq!(status, 400);
                assert!(
                    body.to_lowercase().contains("context"),
                    "context_overflow body should mention context, got {body}"
                );
                assert!(
                    body.contains(REDACTED) || !body.contains("sk-"),
                    "body should be redacted"
                );
            }
            other => panic!("context_overflow should be Http 400, got {other:?}"),
        }
    }

    #[test]
    fn replay_fixture_vs_live_mismatch_warns() {
        let scenario = "short_text_reply";
        let path = corpus_path(scenario);
        let ps = path.display().to_string();
        // Injecting a field the current CompletionDelta does not know must not
        // survive a round trip, so the mismatch is detectable.
        let raw = std::fs::read_to_string(&path).expect("corpus file should exist");
        let first_delta_line = raw.lines().nth(1).expect("should have at least one delta");
        let mut value: serde_json::Value = serde_json::from_str(first_delta_line).unwrap();
        value["__future_unknown_field"] = serde_json::Value::String("unexpected".into());
        let injected = serde_json::to_string(&value).unwrap();
        let decoded: CompletionDelta = serde_json::from_str(&injected).unwrap();
        let round_value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&decoded).unwrap()).unwrap();
        assert_ne!(
            value, round_value,
            "injected unknown field should be dropped on round-trip"
        );
        let mut stale = header_on_disk(scenario);
        stale.version = 999;
        warn_on_schema_mismatch(scenario, &ps, CORPUS_VERSION, stale.version);
        let missing_warn = check_live_compat("__missing_scenario_xyz");
        assert!(
            missing_warn.as_deref().is_some_and(|w| w.contains("WARN")),
            "a missing scenario should produce a WARN, got {missing_warn:?}"
        );
    }

    #[test]
    fn recorded_corpus_is_versioned_and_redacted_on_disk() {
        for scenario in REQUIRED_SCENARIOS {
            let path = corpus_path(scenario);
            let raw = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{scenario} corpus missing at {}: {e}", path.display()));
            let mut lines = raw.lines();
            let header_line = lines.next().expect("header line");
            let header: CorpusHeader = serde_json::from_str(header_line).expect("header json");
            assert_eq!(header.version, CORPUS_VERSION);
            assert!(header.redacted);
            for (idx, line) in lines.enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let v: serde_json::Value = serde_json::from_str(line).expect("line json");
                let s = serde_json::to_string(&v).unwrap();
                assert!(
                    !s.contains("sk-live-"),
                    "line {} of {scenario} should be redacted, got {s}",
                    idx + 2
                );
            }
        }
    }

    #[test]
    fn corpus_deltas_round_trip_without_data_loss() {
        for scenario in [
            "short_text_reply",
            "single_tool_call",
            "malformed_midstream",
            "cancel_midstream",
        ] {
            let deltas: Vec<CompletionDelta> = lines_on_disk(scenario);
            assert!(!deltas.is_empty(), "{scenario}");
            for d in &deltas {
                let s = serde_json::to_string(d).unwrap();
                let reparsed: CompletionDelta = serde_json::from_str(&s).unwrap();
                assert_eq!(d.index, reparsed.index);
                assert_eq!(d.content, reparsed.content);
            }
        }
        for scenario in ["retry_then_succeed", "policy_exhausted"] {
            let events: Vec<StoredFailoverEvent> = lines_on_disk(scenario);
            assert!(!events.is_empty());
        }
        let rollups: Vec<UsageRollup> = lines_on_disk("two_turns");
        assert_eq!(rollups.len(), 2);
    }
}

#[cfg(test)]
mod redaction_scope_tests {
    use super::*;

    #[test]
    fn usage_counts_are_not_redacted_as_tokens() {
        let mut usage = serde_json::json!({"max_tokens": 100, "prompt_tokens": 7});
        assert!(!redact_json_value(&mut usage));
        assert_eq!(
            usage,
            serde_json::json!({"max_tokens": 100, "prompt_tokens": 7})
        );

        let mut credential = serde_json::json!({"access_token": "tok-123"});
        assert!(redact_json_value(&mut credential));
        assert_eq!(credential["access_token"], serde_json::json!(REDACTED));

        let mut camel = serde_json::json!({"accessToken": "tok-123", "tokens": ["tok-456"]});
        assert!(redact_json_value(&mut camel));
        assert!(!camel.to_string().contains("tok-"), "{camel}");
    }

    #[test]
    fn a_recorded_error_body_loses_its_token_key() {
        let redacted = redact_error_body(r#"{"token":"tok-123"}"#);
        assert!(!redacted.contains("tok-123"), "{redacted}");
    }

    #[test]
    fn a_scenario_name_must_be_a_plain_file_name() {
        assert!(plain_scenario_name("live_model_1700000000"));
        assert!(!plain_scenario_name("..\\..\\x"));
        assert!(!plain_scenario_name("../x"));
        assert!(!plain_scenario_name(""));
    }
}
