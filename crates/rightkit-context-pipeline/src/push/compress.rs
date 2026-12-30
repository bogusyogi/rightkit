//! L3/L5 prose compressor.
//!
//! Two paths, picked at runtime when both are available:
//!
//! 1. **ONNX LLMLingua-2** (gated by `--features llmlingua-onnx`) — runs the
//!    token-classification head exported from
//!    `microsoft/llmlingua-2-bert-base-multilingual-cased-meetingbank`. Tokenizes
//!    with HF `bert-base-multilingual-cased`, scores every token with keep-prob,
//!    keeps top-`rate` (force-kept for punctuation / newlines), detokenizes.
//!    Parity with the reference Python llmlingua ≥ 0.90 word-Jaccard at the
//!    default rate (0.5). See `spike/SPIKE-RESULT.md` for the full gate evidence.
//!
//! 2. **Deterministic heuristic** (always available) — Push's own protected-span
//!    compressor, a quality-degraded fallback. Selected when `--no-onnx` is set, when the
//!    `llmlingua-onnx` feature isn't built, or when the ONNX assets are missing.
//!
//! Asset resolution: `$RIGHTKIT_CONTEXT_PUSH_LLMLINGUA_MODEL` and
//! `$RIGHTKIT_CONTEXT_PUSH_LLMLINGUA_TOKENIZER` override defaults under this crate's
//! `assets/llmlingua/` directory. The DLL is
//! loaded from `$ORT_DYLIB_PATH`.
//!
//! The core algorithm pieces — softmax-keep-prob, top-K + force-token selection,
//! and asset-path resolution — are exposed as pure helpers and tested without the
//! 677MB ONNX model so CI catches structural regressions even when the parity
//! test (which needs the model) is skipped.

use serde::{Deserialize, Serialize};

/// Compress prose, keeping approximately `rate` (0.0–1.0) of the original.
///
/// `rate` is the fraction to KEEP (workspace parity), not a "ratio to drop".
pub fn compress(text: &str, rate: f32) -> String {
    compress_with_options(text, rate, false)
}

/// Result of a budget-targeted compression attempt.
///
/// `budget_met` is false only when protected spans alone exceed the requested
/// budget. Callers must surface that state instead of silently dropping them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetCompression {
    pub text: String,
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub budget_tokens: usize,
    pub protected_tokens: usize,
    pub budget_met: bool,
    pub recovery_marker: Option<RecoveryMarkerV1>,
}

/// Content-free accounting for material removed by a transform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DropManifest {
    pub dropped_identifiers: usize,
    pub dropped_error_lines: usize,
    pub dropped_numeric_literals: usize,
    pub kept_identifier_ratio_milli: usize,
    pub risk: &'static str,
}

/// Compare source and output with cheap, deterministic classes suitable for
/// telemetry. It never stores source content in a manifest or event.
pub fn drop_manifest(before: &str, after: &str) -> DropManifest {
    let before_identifiers = identifier_count(before);
    let after_identifiers = identifier_count(after);
    let dropped_identifiers = before_identifiers.saturating_sub(after_identifiers);
    let dropped_error_lines = error_line_count(before).saturating_sub(error_line_count(after));
    let dropped_numeric_literals =
        numeric_literal_count(before).saturating_sub(numeric_literal_count(after));
    let kept_identifier_ratio_milli = match before_identifiers {
        0 => 1_000,
        before => {
            // `kept <= before`, so the quotient is at most 1_000. The product is
            // computed in u128: usize::MAX * 1_000 < 2^74, so it cannot overflow.
            let kept = after_identifiers.min(before);
            ((kept as u128) * 1_000 / (before as u128)) as usize
        }
    };
    let risk = if dropped_identifiers > 0 || dropped_error_lines > 0 {
        "high"
    } else if dropped_numeric_literals > 0 {
        "medium"
    } else {
        "low"
    };
    DropManifest {
        dropped_identifiers,
        dropped_error_lines,
        dropped_numeric_literals,
        kept_identifier_ratio_milli,
        risk,
    }
}

/// Compact, content-free metadata value for Push telemetry.
pub fn drop_manifest_meta(manifest: &DropManifest) -> String {
    format!(
        "dropped_identifiers={};dropped_error_lines={};dropped_numeric_literals={};kept_identifier_ratio_milli={};risk={}",
        manifest.dropped_identifiers,
        manifest.dropped_error_lines,
        manifest.dropped_numeric_literals,
        manifest.kept_identifier_ratio_milli,
        manifest.risk,
    )
}

/// Canonical context-recovery marker (P2 §8.7).
///
/// One marker type is shared by `run_capped`, skeletonization, and compression
/// so every lossy transform can prove exact restore. It is content-free with
/// respect to the dropped bytes: only digests, byte counts, spans, and opaque
/// handles are retained — never the removed content itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryMarkerV1 {
    pub schema_version: u32,
    /// `sha256:<hex>` of the complete pre-transform source bytes.
    pub source_digest: String,
    /// Stable transform id: `head_tail`, `skeletonize`, `compress_prose`, …
    pub transform: String,
    pub transform_version: u32,
    /// Byte length of the source prefix kept verbatim (head), if any.
    pub kept_head_bytes: usize,
    /// Byte length of the source suffix kept verbatim (tail), if any.
    pub kept_tail_bytes: usize,
    /// Interleaved byte ranges kept verbatim (protected spans) with reasons.
    pub protected_spans: Vec<RecoverySpanV1>,
    /// `sha256:<hex>` of the removed bytes, concatenated in source order.
    pub dropped_bytes_digest: String,
    /// Opaque handle to the complete source bytes (e.g. `mr://anchor/<digest>`).
    pub recovery_handle: String,
    /// Unix-millisecond expiry; after this the handle must not be honored.
    pub expires_at_millis: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoverySpanV1 {
    pub start: usize,
    pub end: usize,
    pub reason: String,
}

pub const RECOVERY_MARKER_SCHEMA_VERSION: u32 = 1;
/// `sha256:<hex>` of the empty byte string — the well-known empty digest.
pub const EMPTY_DROPPED_BYTES_DIGEST: &str =
    "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Arguments of `build_recovery_marker`.
pub struct BuildRecoveryMarkerArgs<'a> {
    pub source: &'a [u8],
    pub transform: &'a str,
    pub transform_version: u32,
    pub kept_head_bytes: usize,
    pub kept_tail_bytes: usize,
    pub protected_spans: &'a [(usize, usize, &'a str)],
    pub recovery_handle: &'a str,
    pub ttl_millis: u64,
    pub now_millis: u64,
}

/// Build a canonical recovery marker.
///
/// `source` is the complete pre-transform bytes. `protected_spans` are the
/// non-head/tail byte ranges of `source` retained verbatim; they must be in
/// ascending, non-overlapping order and within `source.len()`. Everything not
/// covered by head/tail/protected spans is treated as dropped and its digest is
/// computed here (over the exact dropped bytes, in source order).
pub fn build_recovery_marker(
    args: BuildRecoveryMarkerArgs<'_>,
) -> Result<RecoveryMarkerV1, String> {
    let BuildRecoveryMarkerArgs {
        source,
        transform,
        transform_version,
        kept_head_bytes,
        kept_tail_bytes,
        protected_spans,
        recovery_handle,
        ttl_millis,
        now_millis,
    } = args;
    let source_len = source.len();
    if kept_head_bytes > source_len || kept_tail_bytes > source_len {
        return Err("recovery_marker_head_tail_exceeds_source".to_string());
    }
    if kept_head_bytes.saturating_add(kept_tail_bytes) > source_len {
        return Err("recovery_marker_head_tail_overlap".to_string());
    }

    let mut spans: Vec<RecoverySpanV1> = Vec::with_capacity(protected_spans.len() + 2);
    if kept_head_bytes > 0 {
        spans.push(RecoverySpanV1 {
            start: 0,
            end: kept_head_bytes,
            reason: "head".to_string(),
        });
    }
    for (start, end, reason) in protected_spans {
        let (start, end) = (*start, *end);
        if start >= end || end > source_len {
            return Err("recovery_marker_span_out_of_bounds".to_string());
        }
        if let Some(prev) = spans.last() {
            if start < prev.end {
                return Err("recovery_marker_span_overlap".to_string());
            }
        }
        spans.push(RecoverySpanV1 {
            start,
            end,
            reason: (*reason).to_string(),
        });
    }
    if kept_tail_bytes > 0 {
        let start = source_len - kept_tail_bytes;
        if let Some(prev) = spans.last() {
            if start < prev.end {
                return Err("recovery_marker_tail_overlaps_spans".to_string());
            }
        }
        spans.push(RecoverySpanV1 {
            start,
            end: source_len,
            reason: "tail".to_string(),
        });
    }

    let mut dropped = Vec::new();
    let mut cursor = 0usize;
    for span in &spans {
        if span.start > cursor {
            dropped.extend_from_slice(&source[cursor..span.start]);
        }
        cursor = cursor.max(span.end);
    }
    if cursor < source_len {
        dropped.extend_from_slice(&source[cursor..]);
    }

    Ok(RecoveryMarkerV1 {
        schema_version: RECOVERY_MARKER_SCHEMA_VERSION,
        source_digest: crate::digest::digest_bytes(source),
        transform: transform.to_string(),
        transform_version,
        kept_head_bytes,
        kept_tail_bytes,
        protected_spans: spans,
        dropped_bytes_digest: crate::digest::digest_bytes(&dropped),
        recovery_handle: recovery_handle.to_string(),
        expires_at_millis: now_millis.saturating_add(ttl_millis),
    })
}

/// Exact restore verification: the recovered bytes must hash back to the
/// marker's source digest. A marker whose expiry has passed is never accepted,
/// and an unknown schema version fails closed.
pub fn verify_recovery_marker(
    marker: &RecoveryMarkerV1,
    recovered: &[u8],
    now_millis: u64,
) -> bool {
    marker.schema_version == RECOVERY_MARKER_SCHEMA_VERSION
        && now_millis <= marker.expires_at_millis
        && marker.source_digest == crate::digest::digest_bytes(recovered)
}

/// Compact, content-free metadata string for telemetry (mirrors
/// [`drop_manifest_meta`]).
pub fn recovery_marker_meta(marker: &RecoveryMarkerV1) -> String {
    format!(
        "schema={};transform={};transform_version={};kept_head={};kept_tail={};protected_spans={};dropped={};recovery={};expires_at={}",
        marker.schema_version,
        marker.transform,
        marker.transform_version,
        marker.kept_head_bytes,
        marker.kept_tail_bytes,
        marker.protected_spans.len(),
        marker.dropped_bytes_digest,
        marker.recovery_handle,
        marker.expires_at_millis,
    )
}

fn identifier_count(text: &str) -> usize {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|token| {
            token.contains('_')
                || token
                    .chars()
                    .skip(1)
                    .any(|character| character.is_ascii_uppercase())
        })
        .count()
        + text.match_indices("::").count()
}

fn numeric_literal_count(text: &str) -> usize {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-')
        .filter(|token| token.chars().any(|character| character.is_ascii_digit()))
        .count()
}

fn error_line_count(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            [
                "error",
                "exception",
                "panic",
                "traceback",
                "failed",
                "failure",
            ]
            .iter()
            .any(|needle| lower.contains(needle))
        })
        .count()
}

/// Counts the tokens of a text for budget routing and telemetry. A count must not
/// fall when text is appended.
pub type TokenCounter = fn(&str) -> usize;

static TOKEN_COUNTER: std::sync::OnceLock<(TokenCounter, &str)> = std::sync::OnceLock::new();

const WORD_COUNT_BASIS: &str = "lexical_whitespace_v1";

/// Name the counter every Push budget uses, and the basis recorded beside its
/// counts, once at startup. Returns `false` when one is already installed.
pub fn install_token_counter(counter: TokenCounter, basis: &'static str) -> bool {
    TOKEN_COUNTER.set((counter, basis)).is_ok()
}

/// Name of the counter behind [`estimate_tokens`].
pub fn token_basis() -> &'static str {
    TOKEN_COUNTER
        .get()
        .map_or(WORD_COUNT_BASIS, |&(_, basis)| basis)
}

/// Counts word-like spans instead of characters, so a budget cannot be defeated
/// by whitespace.
fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

/// Token estimate used by budget routing and telemetry: the installed counter, or
/// the word count. The ONNX path may select content, but this accounting remains
/// available when its large model assets are not.
pub fn estimate_tokens(text: &str) -> usize {
    TOKEN_COUNTER
        .get()
        .map_or(word_count as TokenCounter, |(counter, _)| *counter)(text)
}

/// Compress prose to a token budget while preserving safety-critical lines.
///
/// The legacy rate API stays byte-for-byte independent. New callers use this
/// path so identifiers, error traces, paths, URLs, numeric literals, negation,
/// and fenced code never disappear merely to satisfy a target. If those spans
/// exceed `budget_tokens`, their exact source is returned with `budget_met`
/// false; dropping them is not an allowed fallback.
pub fn compress_to_budget(text: &str, budget_tokens: usize) -> BudgetCompression {
    compress_to_budget_with_options(text, budget_tokens, false)
}

fn line_cost(line: &str) -> usize {
    if line.trim().is_empty() {
        0
    } else {
        estimate_tokens(line)
    }
}

/// Lines marked to keep are copied; the rest share `ordinary_budget` in
/// proportion to their size.
fn render_within(lines: &[(&str, bool)], ordinary_budget: usize, no_onnx: bool) -> String {
    let ordinary_tokens = lines
        .iter()
        .filter(|(_, keep)| !keep)
        .map(|(line, _)| line_cost(line))
        .sum::<usize>();
    let mut out = String::new();
    let mut remaining_budget = ordinary_budget;
    let mut remaining_tokens = ordinary_tokens;
    for (line, keep) in lines {
        if *keep {
            out.push_str(line);
            continue;
        }
        let line_tokens = line_cost(line);
        let line_budget = if remaining_tokens == 0 {
            0
        } else {
            let numerator = (remaining_budget as u128)
                .saturating_mul(line_tokens as u128)
                .saturating_add(remaining_tokens as u128 - 1);
            let divided = numerator / (remaining_tokens as u128);
            usize::try_from(divided).unwrap_or(usize::MAX)
        };
        if line_tokens == 0 || line_budget >= line_tokens {
            out.push_str(line);
        } else {
            let rate = line_budget as f32 / line_tokens as f32;
            let piece =
                truncate_to_tokens(&compress_with_options(line, rate, no_onnx), line_budget);
            let closes_line = line.ends_with('\n') && !piece.is_empty() && !piece.ends_with('\n');
            out.push_str(&piece);
            if closes_line {
                out.push('\n');
            }
        }
        remaining_budget = remaining_budget.saturating_sub(line_budget);
        remaining_tokens = remaining_tokens.saturating_sub(line_tokens);
    }
    out
}

/// [`compress_to_budget`] with an explicit ONNX opt-out for deterministic
/// hooks and tests. Text already within the budget is returned unchanged.
pub fn compress_to_budget_with_options(
    text: &str,
    budget_tokens: usize,
    no_onnx: bool,
) -> BudgetCompression {
    let input_tokens = estimate_tokens(text);
    let mut lines = Vec::new();
    let mut protected = String::new();
    let mut in_fence = false;

    for line in text.split_inclusive('\n') {
        let is_fence = line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
        let keep = in_fence || is_fence || protected_line(line);
        if keep {
            protected.push_str(line);
        }
        lines.push((line, keep));
        if is_fence {
            in_fence = !in_fence;
        }
    }
    let protected_tokens = estimate_tokens(&protected);
    if input_tokens <= budget_tokens {
        return BudgetCompression {
            text: text.to_string(),
            input_tokens,
            output_tokens: input_tokens,
            budget_tokens,
            protected_tokens,
            budget_met: true,
            recovery_marker: None,
        };
    }
    if protected_tokens > budget_tokens {
        return BudgetCompression {
            text: text.to_string(),
            input_tokens,
            output_tokens: input_tokens,
            budget_tokens,
            protected_tokens,
            budget_met: false,
            recovery_marker: None,
        };
    }

    let mut ordinary_budget = budget_tokens - protected_tokens;
    let mut out = render_within(&lines, ordinary_budget, no_onnx);
    let mut output_tokens = estimate_tokens(&out);
    for _ in 0..8 {
        if output_tokens <= budget_tokens || ordinary_budget == 0 {
            break;
        }
        ordinary_budget = ordinary_budget.saturating_sub((output_tokens - budget_tokens).max(1));
        out = render_within(&lines, ordinary_budget, no_onnx);
        output_tokens = estimate_tokens(&out);
    }
    BudgetCompression {
        text: out,
        input_tokens,
        output_tokens,
        budget_tokens,
        protected_tokens,
        budget_met: output_tokens <= budget_tokens,
        recovery_marker: None,
    }
}

fn truncate_to_tokens(text: &str, budget: usize) -> String {
    truncate_with(text, budget, estimate_tokens)
}

/// The longest prefix ending on a word that `counter` fits into `budget`.
fn truncate_with(text: &str, budget: usize, counter: impl Fn(&str) -> usize) -> String {
    if budget == 0 {
        return String::new();
    }
    if counter(text) <= budget {
        return text.to_string();
    }
    let ends = text
        .char_indices()
        .filter(|(_, c)| !c.is_whitespace())
        .map(|(idx, c)| idx + c.len_utf8())
        .filter(|&end| text[end..].chars().next().is_none_or(char::is_whitespace))
        .collect::<Vec<_>>();
    let fitting = ends.partition_point(|&end| counter(&text[..end]) <= budget);
    match fitting.checked_sub(1) {
        Some(last) => text[..ends[last]].to_string(),
        None => String::new(),
    }
}

fn protected_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let error = [
        "error",
        "exception",
        "panic",
        "traceback",
        "failed",
        "failure",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    let negation = [
        " not ",
        " never ",
        " cannot ",
        " can't ",
        " don't ",
        " doesn't ",
        " without ",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || lower.starts_with("no ")
        || lower.starts_with("not ");
    let identifier = line.contains("::")
        || line.contains('_')
        || line.chars().any(|c| c.is_ascii_digit())
        || line
            .split_whitespace()
            .any(|word| word.chars().skip(1).any(|c| c.is_ascii_uppercase()));
    let path_or_url = line.contains("://")
        || line.split_whitespace().any(|word| {
            word.starts_with('/')
                || word.starts_with("./")
                || word.contains("/src/")
                || word.contains("\\\\")
                || word.rsplit_once(':').is_some_and(|(_, suffix)| {
                    suffix
                        .trim_matches(|c: char| !c.is_ascii_digit())
                        .chars()
                        .any(|c| c.is_ascii_digit())
                })
        });
    error || negation || identifier || path_or_url
}

#[cfg(feature = "llmlingua-onnx")]
const LLMLINGUA_MAX_SEQ_LEN: usize = 512;

#[cfg(feature = "llmlingua-onnx")]
fn token_chunks<T>(tokens: &[T]) -> impl Iterator<Item = &[T]> {
    tokens.chunks(LLMLINGUA_MAX_SEQ_LEN)
}

/// Same as [`compress`] but allows forcing the heuristic path even when the
/// ONNX feature is enabled.
pub fn compress_with_options(text: &str, rate: f32, no_onnx: bool) -> String {
    let rate = rate.clamp(0.0, 1.0);

    #[cfg(not(feature = "llmlingua-onnx"))]
    let _ = no_onnx;

    #[cfg(feature = "llmlingua-onnx")]
    {
        if !no_onnx {
            match compress_llmlingua_onnx(text, rate) {
                Ok(out) => return out,
                Err(err) => {
                    stderr_line!(
                        "[membrane.push] llmlingua-onnx unavailable ({err}); using Push heuristic"
                    );
                }
            }
        }
    }

    // Deterministic heuristic fallback (always available).
    compress_prose(text, rate)
}

/// Compress through the ONNX model only: an error, never the heuristic, when it
/// cannot run.
pub fn compress_with_model(text: &str, rate: f32) -> Result<String, String> {
    let rate = rate.clamp(0.0, 1.0);
    #[cfg(feature = "llmlingua-onnx")]
    {
        compress_llmlingua_onnx(text, rate)
    }
    #[cfg(not(feature = "llmlingua-onnx"))]
    {
        let _ = (text, rate);
        Err("compression was built without the llmlingua-onnx feature".to_owned())
    }
}

/// Push-owned deterministic prose reduction. Markdown structure, source spans,
/// links, URLs, and inline code remain intact while long prose runs are reduced.
fn compress_prose(text: &str, rate: f32) -> String {
    let rate = rate.clamp(0.0, 1.0);
    if rate >= 0.999 {
        return text.to_string();
    }

    let lines = text.split('\n').collect::<Vec<_>>();
    let mut out = Vec::with_capacity(lines.len());
    let mut in_frontmatter = lines.first().is_some_and(|line| line.trim() == "---");
    let mut in_fence = false;

    for (idx, line) in lines.iter().enumerate() {
        let fence_line = line.trim_start().starts_with("```");
        let preserve = in_frontmatter || in_fence || fence_line || line_is_structural(line);
        if preserve {
            out.push((*line).to_string());
        } else {
            out.push(compress_prose_line(line, rate));
        }
        if in_frontmatter && idx > 0 && line.trim() == "---" {
            in_frontmatter = false;
            continue;
        }
        if fence_line && !in_frontmatter {
            in_fence = !in_fence;
        }
    }
    out.join("\n")
}

fn line_is_structural(line: &str) -> bool {
    line.trim().is_empty()
        || line.starts_with('#')
        || line.starts_with('|')
        || line.starts_with('>')
        || line.starts_with("    ")
        || line.starts_with('\t')
        || line.starts_with("- [")
        || line.starts_with("* [")
        || line.starts_with("---")
}

fn compress_prose_line(line: &str, rate: f32) -> String {
    let mut out = String::new();
    let mut prose = String::new();
    let mut index = 0;
    while index < line.len() {
        if let Some((end, span)) = protected_span_at(line, index) {
            out.push_str(&compress_run(&prose, rate));
            prose.clear();
            out.push_str(span);
            index = end;
            continue;
        }
        let ch = line[index..].chars().next().expect("valid char boundary");
        prose.push(ch);
        index += ch.len_utf8();
    }
    out.push_str(&compress_run(&prose, rate));
    out
}

fn protected_span_at(line: &str, start: usize) -> Option<(usize, &str)> {
    let rest = &line[start..];
    if let Some(after) = rest.strip_prefix('`') {
        if let Some(end_rel) = after.find('`') {
            let end = start + end_rel + 2;
            return Some((end, &line[start..end]));
        }
    }
    if rest.starts_with('[') {
        if let Some(link) = markdown_link_at(line, start) {
            return Some(link);
        }
    }
    if rest.starts_with("http://") || rest.starts_with("https://") {
        let end = start + rest.find(char::is_whitespace).unwrap_or(rest.len());
        return Some((end, &line[start..end]));
    }
    let ch = rest.chars().next()?;
    if ch.is_whitespace() {
        return None;
    }
    let end = start + rest.find(char::is_whitespace).unwrap_or(rest.len());
    let token = &line[start..end];
    is_source_span(token).then_some((end, token))
}

fn markdown_link_at(line: &str, start: usize) -> Option<(usize, &str)> {
    let rest = &line[start..];
    let close = start + 1 + rest[1..].find(']')?;
    if !line[close + 1..].starts_with('(') {
        return None;
    }
    let target_start = close + 2;
    let target_end = target_start + line[target_start..].find(')')?;
    Some((target_end + 1, &line[start..target_end + 1]))
}

fn is_source_span(token: &str) -> bool {
    let token = token.trim_matches([',', ';', '.', ')', '(', '"', '\'', ']']);
    let lower = token.to_ascii_lowercase();
    if has_path_line_suffix(&lower) {
        return true;
    }
    const EXTENSIONS: &[&str] = &[
        ".rs", ".py", ".ts", ".tsx", ".js", ".mjs", ".md", ".json", ".toml", ".yaml", ".yml",
        ".sh", ".rb", ".go", ".java", ".cpp", ".hpp", ".h", ".c",
    ];
    EXTENSIONS
        .iter()
        .any(|extension| lower.ends_with(extension))
}

fn has_path_line_suffix(token: &str) -> bool {
    let Some(colon) = token.rfind(':') else {
        return false;
    };
    !token[colon + 1..].is_empty()
        && token[colon + 1..].chars().all(|ch| ch.is_ascii_digit())
        && token[..colon].contains('.')
}

fn compress_run(run: &str, rate: f32) -> String {
    let words = run.split_whitespace().collect::<Vec<_>>();
    if words.len() < 8 {
        return run.to_string();
    }
    let leading = run.len() - run.trim_start_matches(char::is_whitespace).len();
    let trailing = run.len() - run.trim_end_matches(char::is_whitespace).len();
    let keep = ((words.len() as f32) * rate).ceil().max(1.0) as usize;
    let compressed = words
        .iter()
        .take(keep.min(words.len()))
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{}{}{}",
        &run[..leading],
        compressed,
        &run[run.len() - trailing..]
    )
}

// ============================================================================
// ONNX path
// ============================================================================

#[cfg(feature = "llmlingua-onnx")]
fn compress_llmlingua_onnx(text: &str, rate: f32) -> Result<String, String> {
    use rightkit_onnx::ort::{self, value::Tensor};

    if text.is_empty() {
        return Ok(String::new());
    }

    with_llmlingua_runtime(|runtime| {
        let enc = runtime
            .tokenizer
            .encode(text, false)
            .map_err(|e| format!("tokenize: {e}"))?;
        let ids: Vec<i64> = enc.get_ids().iter().map(|&i| i as i64).collect();
        let offsets = enc.get_offsets();
        let protected = protected_ranges(text);
        if ids.is_empty() {
            return Ok(String::new());
        }
        let mut keep_prob = Vec::with_capacity(ids.len());
        let mut force_mask = Vec::with_capacity(ids.len());

        for chunk in token_chunks(&ids) {
            let n = chunk.len();
            let shape = [1i64, n as i64];
            let iids_t = Tensor::<i64>::from_array((shape, chunk.to_vec()))
                .map_err(|e| format!("input_ids tensor: {e}"))?;
            let am_t = Tensor::<i64>::from_array((shape, vec![1i64; n]))
                .map_err(|e| format!("attention_mask tensor: {e}"))?;
            let tt_t = Tensor::<i64>::from_array((shape, vec![0i64; n]))
                .map_err(|e| format!("token_type_ids tensor: {e}"))?;
            let outputs = runtime
                .session
                .run(ort::inputs![iids_t, am_t, tt_t])
                .map_err(|e| format!("session.run: {e}"))?;
            let (out_shape, logits_flat) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("extract logits: {e}"))?;
            let dims: &[i64] = out_shape;
            match dims {
                [_, seq, classes] if *seq as usize == n && *classes == 2 => {}
                s => return Err(format!("unexpected logits shape: {s:?}")),
            }
            keep_prob.extend((0..n).map(|i| {
                softmax_keep_prob_two_class(&[logits_flat[i * 2], logits_flat[i * 2 + 1]])
            }));
            force_mask.extend(chunk.iter().map(|id| {
                let piece = runtime
                    .tokenizer
                    .decode(&[*id as u32], true)
                    .unwrap_or_default();
                ['\n', '.', '!', '?', ',']
                    .iter()
                    .any(|c| piece.contains(*c))
            }));
        }

        for (forced, (start, end)) in force_mask.iter_mut().zip(offsets) {
            *forced |= protected
                .iter()
                .any(|(from, to)| *start < *to && *end > *from);
        }

        let keep_set = select_keep_indices(&keep_prob, &force_mask, rate);

        let mut kept: Vec<(usize, usize)> = keep_set.iter().map(|&i| offsets[i]).collect();
        kept.extend_from_slice(&protected);
        Ok(join_ranges(text, kept))
    })
}

#[cfg(feature = "llmlingua-onnx")]
fn protected_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut in_fence = false;
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        let fence = line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
        if fence || in_fence {
            ranges.push((line_start, line_start + line.trim_end().len()));
        } else {
            let mut index = 0;
            while index < line.len() {
                if let Some((end, _)) = protected_span_at(line, index) {
                    ranges.push((line_start + index, line_start + end));
                    index = end;
                    continue;
                }
                index += line[index..].chars().next().map_or(1, char::len_utf8);
            }
            for word in line.split_whitespace() {
                let cited = word.match_indices(':').any(|(at, _)| {
                    word[..at].contains('.')
                        && word[at + 1..].starts_with(|c: char| c.is_ascii_digit())
                });
                if cited || word.contains("://") {
                    let from = line_start + (word.as_ptr() as usize - line.as_ptr() as usize);
                    ranges.push((from, from + word.len()));
                }
            }
        }
        if fence {
            in_fence = !in_fence;
        }
        line_start += line.len();
    }
    ranges
}

#[cfg(feature = "llmlingua-onnx")]
fn join_ranges(text: &str, mut ranges: Vec<(usize, usize)>) -> String {
    ranges.sort_unstable();
    let mut out = String::new();
    let mut written = 0;
    for (start, end) in ranges {
        if end <= written {
            continue;
        }
        if start > written && !out.is_empty() {
            let gap = &text[written..start];
            if gap.trim().is_empty() {
                out.push_str(gap);
            } else {
                out.push(if gap.contains('\n') { '\n' } else { ' ' });
            }
        }
        out.push_str(&text[start.max(written)..end]);
        written = end;
    }
    out
}

#[cfg(feature = "llmlingua-onnx")]
struct LlmlinguaRuntime {
    tokenizer: tokenizers::Tokenizer,
    session: rightkit_onnx::ort::session::Session,
}

#[cfg(feature = "llmlingua-onnx")]
fn load_llmlingua_runtime() -> Result<LlmlinguaRuntime, String> {
    let (model_path, tok_path) = llmlingua_asset_paths()?;
    let tokenizer =
        tokenizers::Tokenizer::from_file(&tok_path).map_err(|e| format!("tokenizer load: {e}"))?;
    // CPU provider through rightkit-onnx: it initializes the shared ORT environment (telemetry off,
    // loader path checked) before the session exists.
    let session = rightkit_onnx::SessionOptions::new(rightkit_onnx::ExecutionProvider::Cpu)
        .build_from_file(&model_path)
        .map_err(|e| format!("commit model: {e}"))?;
    Ok(LlmlinguaRuntime { tokenizer, session })
}

#[cfg(feature = "llmlingua-onnx")]
thread_local! {
    static LLMLINGUA_RUNTIME: std::cell::RefCell<Option<Result<LlmlinguaRuntime, String>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(feature = "llmlingua-onnx")]
fn with_llmlingua_runtime<T>(
    f: impl FnOnce(&mut LlmlinguaRuntime) -> Result<T, String>,
) -> Result<T, String> {
    LLMLINGUA_RUNTIME.with(|cell| {
        if cell.borrow().is_none() {
            *cell.borrow_mut() = Some(load_llmlingua_runtime());
        }
        let mut borrowed = cell.borrow_mut();
        match borrowed.as_mut().expect("runtime initialized") {
            Ok(runtime) => f(runtime),
            Err(err) => Err(err.clone()),
        }
    })
}

/// Softmax over a 2-element binary-classification row, returning the
/// keep-probability (index 1). Numerically stable (subtract max first).
///
/// Exposed (crate-internal) for unit testing without the ONNX model.
#[cfg(feature = "llmlingua-onnx")]
fn softmax_keep_prob_two_class(logits: &[f32; 2]) -> f32 {
    let max = logits[0].max(logits[1]);
    let exp_sum = (logits[0] - max).exp() + (logits[1] - max).exp();
    (logits[1] - max).exp() / exp_sum
}

/// Top-K + force-token selection. Given per-position keep-probabilities, a
/// force-mask (positions that must be kept), and `rate` (fraction to KEEP),
/// returns the set of original positions to retain. Force positions are always
/// kept; remaining budget is allocated to the highest keep-prob positions.
///
/// `rate` is the fraction to KEEP, matching `compress.py --rate`. Edge cases:
/// - `rate <= 0` returns empty (caller should pre-check and return empty string)
/// - `rate >= 1` returns all positions
/// - `force_count > total_keep` shrinks the top-K to zero (force alone fills
///   the budget; could exceed it, which we accept for simplicity)
#[cfg(feature = "llmlingua-onnx")]
fn select_keep_indices(
    keep_prob: &[f32],
    force_mask: &[bool],
    rate: f32,
) -> std::collections::BTreeSet<usize> {
    use std::collections::BTreeSet;
    let n = keep_prob.len();

    if n == 0 {
        return BTreeSet::new();
    }
    let rate = rate.clamp(0.0, 1.0);
    let n_total_keep = ((n as f32 * rate).round() as usize).clamp(1, n);
    let n_force = force_mask.iter().filter(|x| **x).count();
    let n_topk = n_total_keep.saturating_sub(n_force);

    let mut indexed: Vec<(usize, f32)> = (0..n)
        .filter(|i| !force_mask[*i])
        .map(|i| (i, keep_prob[i]))
        .collect();
    // Sort descending by keep-prob. NaN ties broken by ascending index
    // (deterministic; matches Rust's `sort_by` on f64 NaN but for f32).
    indexed.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let top_idx: BTreeSet<usize> = indexed.iter().take(n_topk).map(|(i, _)| *i).collect();

    (0..n)
        .filter(|i| force_mask[*i] || top_idx.contains(i))
        .collect()
}

/// Pure asset-path resolver. Returns `(model_path, tokenizer_path, default_dir)`.
///
/// `model_env` / `tokenizer_env` are the values of `$RIGHTKIT_CONTEXT_PUSH_LLMLINGUA_MODEL`
/// / `$RIGHTKIT_CONTEXT_PUSH_LLMLINGUA_TOKENIZER`, or `None` if unset. Pulled out of
/// `llmlingua_asset_paths` for testability (no env mutation in tests).
///
/// `manifest_dir` is the crate root at build time (use `env!("CARGO_MANIFEST_DIR")`).
/// PathBuf::join + Path::is_file are cross-platform, so this is OS-independent.
#[cfg(feature = "llmlingua-onnx")]
fn resolve_asset_paths(
    manifest_dir: &std::path::Path,
    model_env: Option<&str>,
    tokenizer_env: Option<&str>,
) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let default_dir = manifest_dir.join("assets").join("llmlingua");
    let model = model_env
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| default_dir.join("model.onnx"));
    let tokenizer = tokenizer_env
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| default_dir.join("tokenizer.json"));
    (model, tokenizer, default_dir)
}

/// Count tokens with the exact tokenizer used by the LLMLingua ONNX path.
///
/// Budget admission must use this value, rather than [`estimate_tokens`], when
/// the P2 tokenizer gate is active. The lexical estimate remains available to
/// non-model fallback paths, but is not evidence of tokenizer-budget fit.
pub fn tokenizer_token_count(text: &str) -> Result<usize, String> {
    #[cfg(feature = "llmlingua-onnx")]
    {
        let tokenizer_path = llmlingua_tokenizer_path()?;
        let tokenizer = tokenizers::Tokenizer::from_file(&tokenizer_path)
            .map_err(|e| format!("tokenizer load: {e}"))?;
        tokenizer
            .encode(text, false)
            .map(|encoding| encoding.get_ids().len())
            .map_err(|e| format!("tokenize: {e}"))
    }

    #[cfg(not(feature = "llmlingua-onnx"))]
    {
        let _ = text;
        Err("real tokenizer counts require the llmlingua-onnx feature".to_string())
    }
}

#[cfg(feature = "llmlingua-onnx")]
fn llmlingua_tokenizer_path() -> Result<std::path::PathBuf, String> {
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let tokenizer_env = crate::qa_env::llmlingua_tokenizer().and_then(|v| v.into_string().ok());
    let (_, tokenizer, _) = resolve_asset_paths(&manifest, None, tokenizer_env.as_deref());
    if !tokenizer.is_file() {
        return Err(format!("tokenizer not found at {}", tokenizer.display()));
    }
    Ok(tokenizer)
}

/// Where a host that acquires the model itself keeps it: the model and tokenizer
/// paths, fetched if need be.
#[cfg(feature = "llmlingua-onnx")]
pub type LlmlinguaAssets = fn() -> Result<(std::path::PathBuf, std::path::PathBuf), String>;

#[cfg(feature = "llmlingua-onnx")]
static LLMLINGUA_ASSETS: std::sync::OnceLock<LlmlinguaAssets> = std::sync::OnceLock::new();

/// Name the host's model source once at startup. Returns `false` when one is
/// already installed.
#[cfg(feature = "llmlingua-onnx")]
pub fn install_llmlingua_assets(assets: LlmlinguaAssets) -> bool {
    LLMLINGUA_ASSETS.set(assets).is_ok()
}

/// The model and tokenizer of the catalogued LLMLingua model in the host's model store
/// `store`, fetched on first use.
#[cfg(feature = "llmlingua-onnx")]
pub fn llmlingua_assets_from_store(
    store: &str,
) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let installed = rightkit_models::suite::ModelStore::shared(store).ensure(
        &rightkit_models::suite::catalog::LLMLINGUA_2_SMALL,
        None,
        &|| false,
        |_| {},
    )?;
    Ok((
        installed.dir.join("onnx").join("model.onnx"),
        installed.dir.join("tokenizer.json"),
    ))
}

#[cfg(feature = "llmlingua-onnx")]
fn llmlingua_asset_paths() -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    if let Some(assets) = LLMLINGUA_ASSETS.get() {
        return assets();
    }
    let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let model_env = crate::qa_env::llmlingua_model().and_then(|v| v.into_string().ok());
    let tok_env = crate::qa_env::llmlingua_tokenizer().and_then(|v| v.into_string().ok());
    let (model, _tokenizer, default_dir) =
        resolve_asset_paths(&manifest, model_env.as_deref(), tok_env.as_deref());

    if !model.is_file() {
        return Err(format!(
            "model not found at {} (populate {} from the Push asset bundle; see {})",
            model.display(),
            default_dir.display(),
            default_dir.join("README.md").display()
        ));
    }
    let tokenizer = llmlingua_tokenizer_path()?;
    Ok((model, tokenizer))
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn budget_compression_keeps_critical_lines_exactly() {
        let src = concat!(
            "This ordinary prose has enough words to be shortened substantially.\n",
            "Error: request_id=req_42 at /srv/app.rs:19 must not retry 503\n",
            "See https://example.test/run/42 for details.\n",
            "```rust\nlet stable_id = 9;\n```\n",
            "More ordinary prose which should be compacted under a small budget.\n"
        );
        let result = compress_to_budget_with_options(src, 80, true);
        assert!(result.budget_met, "result: {result:?}");
        for critical in [
            "Error: request_id=req_42 at /srv/app.rs:19 must not retry 503\n",
            "See https://example.test/run/42 for details.\n",
            "```rust\nlet stable_id = 9;\n```\n",
        ] {
            assert!(
                result.text.contains(critical),
                "missing {critical:?}: {}",
                result.text
            );
        }

        // A budget below the text's size, so the critical lines survive a real cut.
        let tight = compress_to_budget_with_options(src, 30, true);
        assert!(tight.budget_met, "result: {tight:?}");
        assert!(
            tight.output_tokens < tight.input_tokens,
            "result: {tight:?}"
        );
        for critical in [
            "Error: request_id=req_42 at /srv/app.rs:19 must not retry 503\n",
            "See https://example.test/run/42 for details.\n",
            "```rust\nlet stable_id = 9;\n```\n",
        ] {
            assert!(
                tight.text.contains(critical),
                "missing {critical:?}: {}",
                tight.text
            );
        }
    }

    #[test]
    fn budget_compression_reports_protected_overflow_without_dropping() {
        let src = "Error: request_id=req_42 at /srv/app.rs:19 must not retry 503\n";
        let result = compress_to_budget_with_options(src, 1, true);
        assert!(!result.budget_met);
        assert_eq!(result.text, src);
        assert!(result.protected_tokens > result.budget_tokens);
    }

    #[test]
    fn drop_manifest_marks_identifier_and_error_loss_high_risk() {
        let manifest = drop_manifest(
            "Error: request_id=req_42 failed at workerTask 503\n",
            "summary\n",
        );
        assert_eq!(manifest.dropped_error_lines, 1);
        assert!(manifest.dropped_identifiers >= 2, "{manifest:?}");
        assert!(manifest.dropped_numeric_literals >= 1, "{manifest:?}");
        assert_eq!(manifest.risk, "high");
        assert!(drop_manifest_meta(&manifest).contains("risk=high"));
    }
}

#[cfg(all(test, feature = "llmlingua-onnx"))]
mod llmlingua_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn token_chunks_cover_long_inputs_without_truncation() {
        let tokens: Vec<usize> = (0..1_025).collect();
        let chunks: Vec<Vec<usize>> = token_chunks(&tokens).map(|chunk| chunk.to_vec()).collect();
        assert_eq!(
            chunks.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![512, 512, 1]
        );
        assert_eq!(chunks.into_iter().flatten().collect::<Vec<_>>(), tokens);
    }

    fn approx_eq(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn softmax_keep_prob_picks_higher_logit() {
        // If keep-logit is much higher than drop-logit, keep-prob → 1.
        let p = softmax_keep_prob_two_class(&[-10.0, 10.0]);
        assert!(approx_eq(p, 1.0), "expected ~1.0, got {p}");
        // Symmetric.
        let p = softmax_keep_prob_two_class(&[10.0, -10.0]);
        assert!(approx_eq(p, 0.0), "expected ~0.0, got {p}");
        // Equal logits → 0.5.
        let p = softmax_keep_prob_two_class(&[1.5, 1.5]);
        assert!(approx_eq(p, 0.5), "expected 0.5, got {p}");
    }

    #[test]
    fn softmax_keep_prob_numerically_stable_for_large_logits() {
        // Without subtract-max, exp(1000) overflows. With it, both inputs share
        // the same shift so the ratio is stable.
        let p = softmax_keep_prob_two_class(&[1000.0, 1001.0]);
        assert!(p > 0.0 && p < 1.0, "expected in (0,1), got {p}");
        // The logit-difference is 1, so keep-prob = e^1 / (1 + e^1) ≈ 0.7311.
        assert!(approx_eq(p, 0.731_058_6), "expected ~0.7311, got {p}");
    }

    #[test]
    fn select_keep_indices_respects_rate() {
        // 10 tokens, all with equal keep-prob (no force). rate=0.5 → keep 5.
        let keep_prob = vec![0.5; 10];
        let force_mask = vec![false; 10];
        let kept = select_keep_indices(&keep_prob, &force_mask, 0.5);
        assert_eq!(kept.len(), 5);
    }

    #[test]
    fn select_keep_indices_force_overrides_topk() {
        // 10 tokens, force-keep the lowest-3 by keep-prob. rate=0.5 → keep 5,
        // but 3 of those slots are forced; top-K fills the remaining 2 from
        // the non-forced set.
        // Initial keep_prob is descending: index 0 = 1.0, index 9 = 0.1.
        // Then we zero out indices 0..3 so the forced tokens have the LOWEST
        // keep-prob — they would never be picked by top-K alone, but the
        // force-mask keeps them anyway.
        let mut keep_prob: Vec<f32> = (0..10).map(|i| 1.0 - i as f32 * 0.1).collect();
        keep_prob[0] = 0.0;
        keep_prob[1] = 0.0;
        keep_prob[2] = 0.0;
        let force_mask = vec![
            true, true, true, false, false, false, false, false, false, false,
        ];
        let kept = select_keep_indices(&keep_prob, &force_mask, 0.5);
        assert!(kept.contains(&0), "forced token 0 must be kept");
        assert!(kept.contains(&1), "forced token 1 must be kept");
        assert!(kept.contains(&2), "forced token 2 must be kept");
        assert_eq!(kept.len(), 5, "rate=0.5 → 5 kept, got {kept:?}");
        // The 2 non-forced slots go to the highest remaining keep-prob tokens
        // (indexes 3 and 4 with probs 0.7 and 0.6).
        assert!(
            kept.contains(&3) && kept.contains(&4),
            "expected top-prob tokens 3 and 4 in {kept:?}"
        );
    }

    #[test]
    fn select_keep_indices_force_exceeds_budget_shrinks_topk() {
        // 5 tokens, all forced. rate=0.5 → budget 3, but 5 forced → topk=0,
        // all 5 forced are kept (over budget, accepted for simplicity).
        let keep_prob = vec![0.1; 5];
        let force_mask = vec![true; 5];
        let kept = select_keep_indices(&keep_prob, &force_mask, 0.5);
        assert_eq!(kept.len(), 5);
    }

    #[test]
    fn select_keep_indices_rate_zero_keeps_only_force() {
        // rate=0 → budget is clamped to 1; with no force, top-K picks 1 token.
        // With force, force wins.
        let keep_prob = vec![0.5; 5];
        let force_mask = vec![false, true, false, false, false];
        let kept = select_keep_indices(&keep_prob, &force_mask, 0.0);
        assert_eq!(kept, [1].into_iter().collect());
    }

    #[test]
    fn select_keep_indices_empty_input() {
        let kept = select_keep_indices(&[], &[], 0.5);
        assert!(kept.is_empty());
    }

    #[test]
    fn resolve_asset_paths_default_dir_under_manifest() {
        // No env vars → both assets resolve to manifest/assets/llmlingua/{name}.
        let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (model, tok, default_dir) = resolve_asset_paths(&manifest, None, None);
        assert_eq!(default_dir, manifest.join("assets").join("llmlingua"));
        assert_eq!(model, default_dir.join("model.onnx"));
        assert_eq!(tok, default_dir.join("tokenizer.json"));
        // The default dir is built with PathBuf::join → native separators.
        // The string round-trips identically regardless of platform.
        let manifest_str = manifest.to_str().expect("manifest is valid UTF-8");
        let default_str = default_dir.to_str().expect("default_dir is valid UTF-8");
        assert!(
            default_str.contains(manifest_str),
            "default dir {default_str} should be under manifest {manifest_str}"
        );
    }

    #[test]
    fn missing_model_error_mentions_default_dir_and_readme_pointer() {
        let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let (model, _, expected_default) = resolve_asset_paths(&manifest, None, None);
        if model.is_file() {
            stderr_line!("local model asset present, the missing-model branch cannot be reached");
            return;
        }
        match llmlingua_asset_paths() {
            Err(msg) => {
                assert!(
                    msg.contains(expected_default.to_str().unwrap()),
                    "error should mention default dir; got: {msg}"
                );
                assert!(
                    msg.contains("README.md"),
                    "error should point at README.md; got: {msg}"
                );
            }
            Ok((m, _)) => panic!("expected Err without a model; got {}", m.display()),
        }
    }

    #[test]
    #[ignore = "P2 release gate; run explicitly with --ignored after binding tokenizer assets"]
    fn tokenizer_release_gate_requires_asset_and_measures_real_counts() {
        let count = tokenizer_token_count("Hello, world.")
            .expect("P2 release gate requires a readable LLMLingua tokenizer asset");
        assert!(count > 0, "expected tokenizer count for non-empty fixture");

        let tok_path = llmlingua_tokenizer_path().expect("tokenizer path resolves");
        let tok = tokenizers::Tokenizer::from_file(&tok_path).expect("tokenizer loads");
        // Round-trip a tiny input — exercises encode + decode without running
        // the model. Catches path-resolution and tokenizer-config regressions.
        let enc = tok.encode("Hello, world.", false).expect("encode ok");
        assert_eq!(
            count,
            enc.get_ids().len(),
            "public count must be tokenizer-derived"
        );
        assert!(!enc.get_ids().is_empty(), "expected non-empty ids");
        let decoded = tok.decode(enc.get_ids(), true).expect("decode ok");
        assert!(!decoded.is_empty(), "expected non-empty decode");
    }

    const THRESHOLD: f64 = 0.90;

    fn word_set(s: &str) -> HashSet<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|p| !p.is_empty())
            .map(|p| p.to_lowercase())
            .collect()
    }

    fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
        if a.is_empty() && b.is_empty() {
            return 1.0;
        }
        let inter = a.intersection(b).count() as f64;
        let union = a.union(b).count() as f64;
        if union == 0.0 {
            1.0
        } else {
            inter / union
        }
    }

    #[test]
    #[ignore = "needs the LLMLingua model.onnx and tokenizer.json; run explicitly with --ignored where they are"]
    fn compress_matches_python_jaccard() {
        if let Err(missing) = llmlingua_asset_paths() {
            panic!("this test needs the LLMLingua model and tokenizer: {missing}");
        }

        // The 5 fixtures are embedded to keep the test self-contained —
        // no filesystem dependency at test time (other than the model + tokenizer
        // assets, which we already verified are present above).
        const FIXTURES: &[(&str, &str)] = &[
            (
                "01_meeting.txt",
                include_str!("../../data/spike-fixtures/01_meeting.txt"),
            ),
            (
                "02_readme.txt",
                include_str!("../../data/spike-fixtures/02_readme.txt"),
            ),
            (
                "03_incident.txt",
                include_str!("../../data/spike-fixtures/03_incident.txt"),
            ),
            (
                "04_doc.txt",
                include_str!("../../data/spike-fixtures/04_doc.txt"),
            ),
            (
                "05_plan.txt",
                include_str!("../../data/spike-fixtures/05_plan.txt"),
            ),
        ];

        let golden_str = include_str!("../../tests/llmlingua_golden.json");
        let golden: serde_json::Value =
            serde_json::from_str(golden_str).expect("golden JSON parses");

        let rate = 0.5_f32;
        let mut min_score = f64::INFINITY;
        let mut mean_sum = 0.0_f64;
        let mut n_tested = 0_usize;

        for (name, text) in FIXTURES {
            let rust_out = compress(text, rate);
            let py_compressed = golden[name]["compressed"]
                .as_str()
                .unwrap_or_else(|| panic!("missing golden entry for {name}"));

            let rust_words = word_set(&rust_out);
            let py_words = word_set(py_compressed);
            let score = jaccard(&rust_words, &py_words);
            min_score = min_score.min(score);
            mean_sum += score;
            n_tested += 1;

            assert!(
                score >= THRESHOLD,
                "fixture {name}: word-Jaccard {score:.4} < threshold {THRESHOLD}\n\
                 rust out: {rust_out:?}\n\
                 py out:    {py_compressed:?}",
            );
        }
        let mean = mean_sum / n_tested as f64;
        stderr_line!(
            "compress_matches_python_jaccard: min={min_score:.4} mean={mean:.4} threshold={THRESHOLD} (n={n_tested})"
        );
    }
}

#[cfg(test)]
mod token_counter_tests {
    use super::*;

    #[test]
    fn default_counter_is_the_word_count() {
        assert_eq!(estimate_tokens("  one  two\nthree "), 3);
        assert_eq!(truncate_with("one two three", 2, word_count), "one two");
        assert_eq!(truncate_with("one two ", 2, word_count), "one two ");
    }

    #[test]
    fn text_within_budget_is_returned_unchanged() {
        let text = "alpha beta\n\ngamma\n";
        let result = compress_to_budget_with_options(text, 3, true);
        assert_eq!(result.text, text);
        assert!(result.budget_met);
    }

    #[test]
    fn a_trimmed_line_keeps_its_line_break() {
        let text = "one two three four five six seven eight nine ten\nplain\n";
        let result = compress_to_budget_with_options(text, 6, true);
        assert!(result.budget_met);
        assert!(result.text.contains('\n'));
    }

    #[test]
    fn truncation_follows_the_counter_it_is_given() {
        let chars = |text: &str| text.len();
        assert_eq!(truncate_with("one two three", 8, chars), "one two");
        assert_eq!(truncate_with("one two three", 2, chars), "");
    }

    #[test]
    fn llmlingua_golden_fixture_is_packaged_and_valid_json() {
        let golden: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/llmlingua_golden.json"))
                .expect("packaged llmlingua_golden.json parses");
        for name in [
            "01_meeting.txt",
            "02_readme.txt",
            "03_incident.txt",
            "04_doc.txt",
            "05_plan.txt",
        ] {
            assert!(
                golden[name]["compressed"].as_str().is_some(),
                "missing compressed golden entry for {name}"
            );
        }
    }
}

#[cfg(test)]
#[path = "compress/tests.rs"]
mod tests;
