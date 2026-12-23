// `apply_patch` — apply a custom patch format to files.
//
// Custom patch format (NOT unified diff):
// ```text
// *** path/to/file
// --- old content line
// +++ new content line
// context line (no prefix) must match exactly
// ```

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult, WorkspaceMutation, WorkspaceMutationKind};
use rightkit_agent_policy::{CapabilityClass, PermissionDecision, PermissionEngine};
use serde_json::{json, Value};
use std::path::PathBuf;

pub struct ApplyPatchTool;

#[derive(Debug, Clone)]
enum PatchLine {
    /// `*** path` — sets the target file
    FilePath(String),
    /// `--- content` — line to remove
    Remove(String),
    /// `+++ content` — line to add
    Add(String),
    /// context line (no prefix) — must match existing content
    Context(String),
}

fn parse_patch(patch: &str) -> Vec<PatchLine> {
    let newer = crate::tool_options::apply_patch_newer();
    patch
        .lines()
        .map(|line| {
            if let Some(rest) = line.strip_prefix("*** ") {
                PatchLine::FilePath(rest.to_string())
            } else if let Some(rest) = line.strip_prefix("--- ") {
                PatchLine::Remove(rest.to_string())
            } else if let Some(rest) = line.strip_prefix("+++ ") {
                PatchLine::Add(rest.to_string())
            } else if line == "---" {
                PatchLine::Remove(String::new())
            } else if line == "+++" {
                PatchLine::Add(String::new())
            } else if let Some(escaped) = line.strip_prefix(' ').filter(|rest| {
                newer
                    && (rest.starts_with("---")
                        || rest.starts_with("+++")
                        || rest.starts_with("*** "))
            }) {
                // A single leading space escapes a context line that would otherwise read as a
                // marker (markdown/YAML `---`).
                PatchLine::Context(escaped.to_string())
            } else {
                PatchLine::Context(line.to_string())
            }
        })
        .collect()
}

/// Compute a simple edit distance (Levenshtein) between two strings.
fn edit_distance(a: &str, b: &str) -> usize {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    let m = a_bytes.len();
    let n = b_bytes.len();
    let mut dp = vec![vec![0; n + 1]; m + 1];

    for i in 0..=m {
        dp[i][0] = i;
    }
    for j in 0..=n {
        dp[0][j] = j;
    }

    for i in 1..=m {
        for j in 1..=n {
            let cost = if a_bytes[i - 1] == b_bytes[j - 1] {
                0
            } else {
                1
            };
            dp[i][j] = std::cmp::min(
                std::cmp::min(dp[i - 1][j] + 1, dp[i][j - 1] + 1),
                dp[i - 1][j - 1] + cost,
            );
        }
    }
    dp[m][n]
}

/// Find the line in `lines` that is closest to `target` by edit distance.
/// Returns `(line_index, distance)`.
fn nearest_match_line(lines: &[&str], target: &str) -> Option<(usize, usize)> {
    if lines.is_empty() || target.len() > MAX_DISTANCE_LINE_BYTES {
        return None;
    }
    // `edit_distance` allocates a table of both lengths multiplied, so a very long line of the
    // file (a minified bundle) is not a candidate: the hint is only for near misses.
    lines
        .iter()
        .enumerate()
        .take(MAX_DISTANCE_LINES)
        .filter(|(_, l)| l.len() <= MAX_DISTANCE_LINE_BYTES)
        .map(|(idx, l)| (idx, edit_distance(target, l)))
        .min_by_key(|(_, dist)| *dist)
        .map(|(idx, dist)| (idx, dist))
}

/// Longest line, in bytes, that [`nearest_match_line`] compares (the table it fills grows with the
/// product of two lengths).
const MAX_DISTANCE_LINE_BYTES: usize = 1024;

/// Most lines [`nearest_match_line`] looks at.
const MAX_DISTANCE_LINES: usize = 20_000;

/// Map common typographic punctuation to ASCII equivalents so patches
/// authored with plain ASCII still land on files carrying smart quotes,
/// dashes, or odd spaces. Mirrors the most permissive pass of `git apply`
/// leniency (see `repos/cli/codex/codex-rs/apply-patch/src/seek_sequence.rs`).
fn normalize_punct_char(ch: char) -> char {
    crate::edit_helpers::normalize_char(ch)
}

fn normalized_line(line: &str) -> String {
    line.trim().chars().map(normalize_punct_char).collect()
}

/// Outcome of seeking a target line through the graduated rung ladder.
///
/// CR-37: a rung that lands more than one candidate must never guess by
/// falling back to the first forward occurrence — it must report the
/// ambiguity so the caller can fail closed, exactly as `edit_helpers.rs`
/// does for `edit_file`/`multi_edit`.
enum SeekOutcome {
    /// Exactly one match, at this absolute index into `orig_lines`.
    Found(usize),
    /// More than one match at a single rung: the rung's label plus the
    /// absolute (0-based) indices of every candidate line, so the caller can
    /// name them in the error.
    Ambiguous {
        rung_label: &'static str,
        line_indices: Vec<usize>,
    },
    /// Zero matches at every rung.
    NotFound,
}

/// Seek the line at or after `start` matching `target`, trying rungs with
/// decreasing strictness: exact, trailing-whitespace-insensitive,
/// both-sides-trim-insensitive, then Unicode-punctuation-normalized. At each
/// rung every candidate in `lines[start..]` is collected (not just the
/// first): zero matches falls through to the next rung, exactly one match
/// wins outright, and more than one match is reported as ambiguous rather
/// than guessed — the strictest rung that produces any match is always
/// authoritative, but "any match" means "exactly one", never "the first of
/// several". Duplicate lines that are genuinely intended can still be
/// disambiguated with hashline anchors, which bypass this ladder entirely.
fn seek_line(lines: &[&str], target: &str, start: usize) -> SeekOutcome {
    if start > lines.len() {
        return SeekOutcome::NotFound;
    }
    let collect = |predicate: &dyn Fn(&&str) -> bool| -> Vec<usize> {
        lines[start..]
            .iter()
            .enumerate()
            .filter(|(_, line)| predicate(line))
            .map(|(offset, _)| start + offset)
            .collect()
    };
    let resolve = |matches: Vec<usize>, rung_label: &'static str| -> Option<SeekOutcome> {
        match matches.len() {
            0 => None,
            1 => Some(SeekOutcome::Found(matches[0])),
            _ => Some(SeekOutcome::Ambiguous {
                rung_label,
                line_indices: matches,
            }),
        }
    };

    // Exact match first.
    if let Some(outcome) = resolve(collect(&|line| *line == target), "exact") {
        return outcome;
    }
    // Then trailing-whitespace-insensitive.
    if let Some(outcome) = resolve(
        collect(&|line| line.trim_end() == target.trim_end()),
        "trailing-whitespace-insensitive",
    ) {
        return outcome;
    }
    // Then both-sides-trim-insensitive.
    if let Some(outcome) = resolve(
        collect(&|line| line.trim() == target.trim()),
        "both-sides-trim-insensitive",
    ) {
        return outcome;
    }
    // Finally, Unicode-punctuation-normalized (with trim).
    let normalized_target = normalized_line(target);
    match resolve(
        collect(&|line| normalized_line(line) == normalized_target),
        "Unicode-punctuation-normalized",
    ) {
        Some(outcome) => outcome,
        None => SeekOutcome::NotFound,
    }
}

/// Format a typed ambiguity error naming every candidate line, so the caller
/// can add context rather than have the tool guess (CR-37, plan P1-9 DoD
/// item 4: "Ambiguous multi-match still fails rather than guessing.").
fn format_ambiguous_line_error(
    kind: &str,
    pos: usize,
    expected: &str,
    rung_label: &str,
    line_indices: &[usize],
) -> String {
    let candidates: Vec<String> = line_indices
        .iter()
        .map(|idx| format!("line {}", idx + 1))
        .collect();
    format!(
        "{kind} is ambiguous starting at line {}: expected: {:?}\n  {} candidates match under the {} rung: {}. Add surrounding context (or a hashline anchor) so only one location matches.",
        pos + 1,
        expected,
        line_indices.len(),
        rung_label,
        candidates.join(", ")
    )
}

/// Format context around a failed line match.
fn format_context(lines: &[&str], match_idx: usize, context_radius: usize) -> String {
    let start = match_idx.saturating_sub(context_radius);
    let end = std::cmp::min(match_idx + context_radius + 1, lines.len());
    let mut context = String::new();
    for (i, line) in lines[start..end].iter().enumerate() {
        let actual_line_num = start + i + 1; // 1-based
        let marker = if start + i == match_idx {
            ">>> "
        } else {
            "    "
        };
        context.push_str(&format!("{}{}: {}\n", marker, actual_line_num, line));
    }
    context
}

/// Apply a sequence of PatchLines to the given file content.
/// Returns the modified content or an error describing the mismatch.
fn apply_to_content(original: &str, patch_lines: &[PatchLine]) -> Result<String, String> {
    if crate::tool_options::apply_patch_newer() {
        return apply_to_content_newer(original, patch_lines);
    }
    let orig_lines: Vec<&str> = original.lines().collect();
    let mut output: Vec<String> = Vec::new();
    let mut pos = 0usize; // current position in orig_lines

    let mut i = 0;
    while i < patch_lines.len() {
        match &patch_lines[i] {
            PatchLine::FilePath(_) => {
                i += 1;
            }
            PatchLine::Context(ctx_line) => {
                if let Some(anchor) = crate::read_file::resolve_hashline_line(ctx_line, original)? {
                    let target = anchor.line_number - 1;
                    if target < pos {
                        return Err(format!(
                            "Context hashline anchor at line {} is before the current patch position line {}. Keep patch lines in file order.",
                            anchor.line_number,
                            pos + 1
                        ));
                    }
                    for l in &orig_lines[pos..=target] {
                        output.push(l.to_string());
                    }
                    pos = target + 1;
                } else {
                    // Find the context line in the original starting from pos,
                    // through the graduated rung ladder.
                    let found = seek_line(&orig_lines, ctx_line.as_str(), pos);
                    match found {
                        SeekOutcome::Found(target) => {
                            let offset = target - pos;
                            // Copy everything up to and including the context line
                            for l in &orig_lines[pos..pos + offset + 1] {
                                output.push(l.to_string());
                            }
                            pos += offset + 1;
                        }
                        SeekOutcome::Ambiguous {
                            rung_label,
                            line_indices,
                        } => {
                            return Err(format_ambiguous_line_error(
                                "Context line",
                                pos,
                                ctx_line.as_str(),
                                rung_label,
                                &line_indices,
                            ));
                        }
                        SeekOutcome::NotFound => {
                            let expected_content = ctx_line.as_str();
                            let (nearest_idx, nearest_dist) =
                                nearest_match_line(&orig_lines[pos..], expected_content)
                                    .map(|(idx, dist)| (pos + idx, dist))
                                    .unwrap_or((pos, usize::MAX));

                            let mut error_msg =
                                format!("Context line not found starting at line {}: ", pos + 1);
                            error_msg.push_str(&format!("expected: {:?}", expected_content));
                            error_msg.push('\n');

                            if nearest_dist < 20 {
                                error_msg.push_str(&format!(
                                    "  Nearest match at line {}: (distance: {})\n",
                                    nearest_idx + 1,
                                    nearest_dist
                                ));
                                error_msg.push_str(&format!(
                                    "  Context:\n{}",
                                    format_context(&orig_lines, nearest_idx, 2)
                                ));
                            }

                            return Err(error_msg);
                        }
                    }
                }
                i += 1;
            }
            PatchLine::Remove(remove_line) => {
                if let Some(anchor) =
                    crate::read_file::resolve_hashline_line(remove_line, original)?
                {
                    let target = anchor.line_number - 1;
                    if target < pos {
                        return Err(format!(
                            "Remove hashline anchor at line {} is before the current patch position line {}. Keep patch lines in file order.",
                            anchor.line_number,
                            pos + 1
                        ));
                    }
                    // Copy everything before the anchored removed line.
                    for l in &orig_lines[pos..target] {
                        output.push(l.to_string());
                    }
                    pos = target + 1;
                } else {
                    // Find and remove this line through the graduated rung
                    // ladder.
                    let found = seek_line(&orig_lines, remove_line.as_str(), pos);
                    match found {
                        SeekOutcome::Found(target) => {
                            let offset = target - pos;
                            // Copy everything before the removed line
                            for l in &orig_lines[pos..pos + offset] {
                                output.push(l.to_string());
                            }
                            pos += offset + 1; // skip the removed line
                        }
                        SeekOutcome::Ambiguous {
                            rung_label,
                            line_indices,
                        } => {
                            return Err(format_ambiguous_line_error(
                                "Line to remove",
                                pos,
                                remove_line.as_str(),
                                rung_label,
                                &line_indices,
                            ));
                        }
                        SeekOutcome::NotFound => {
                            let expected_content = remove_line.as_str();
                            let (nearest_idx, nearest_dist) =
                                nearest_match_line(&orig_lines[pos..], expected_content)
                                    .map(|(idx, dist)| (pos + idx, dist))
                                    .unwrap_or((pos, usize::MAX));

                            let mut error_msg =
                                format!("Line to remove not found starting at line {}: ", pos + 1);
                            error_msg.push_str(&format!("expected: {:?}", expected_content));
                            error_msg.push('\n');

                            if nearest_dist < 20 {
                                error_msg.push_str(&format!(
                                    "  Nearest match at line {}: (distance: {})\n",
                                    nearest_idx + 1,
                                    nearest_dist
                                ));
                                error_msg.push_str(&format!(
                                    "  Context:\n{}",
                                    format_context(&orig_lines, nearest_idx, 2)
                                ));
                            }

                            return Err(error_msg);
                        }
                    }
                }
                i += 1;
            }
            PatchLine::Add(add_line) => {
                output.push(add_line.clone());
                i += 1;
            }
        }
    }

    // Copy remaining lines
    for l in &orig_lines[pos..] {
        output.push(l.to_string());
    }

    // Preserve trailing newline
    let mut result = output.join("\n");
    if original.ends_with('\n') {
        result.push('\n');
    }
    Ok(result)
}

/// A Codex patch translated to the native format, with the paths its `Add File` sections name (as
/// written, which is how the native headers spell them).
struct TranslatedPatch {
    native: String,
    added_files: Vec<String>,
}

/// Translate a Codex patch envelope (`*** Begin Patch` ... `*** End Patch`) into the native
/// format, so models trained on the Codex form are accepted. `None` means the patch is not an
/// envelope and is parsed natively. `@@` lines are hunk markers or seek hints, never content: the
/// native parser already seeks the first old line forward, so they are dropped. Delete and move
/// have no native representation and are refused with a pointer to the right tool.
fn translate_codex_envelope(patch: &str) -> Option<Result<TranslatedPatch, String>> {
    let patch = patch.trim_start();
    if !patch.starts_with("*** Begin Patch") {
        return None;
    }
    let marker_like =
        |text: &str| text.starts_with("---") || text.starts_with("+++") || text.starts_with("*** ");
    let mut out = String::new();
    let mut added_files: Vec<String> = Vec::new();
    let mut file: Option<bool> = None; // Some(true) while inside an Add File section
    for (index, line) in patch.lines().enumerate().skip(1) {
        if let Some(marker) = line.strip_prefix("*** ").map(str::trim) {
            if marker == "End Patch" {
                break;
            }
            if marker == "End of File" {
                continue;
            }
            if let Some(path) = marker.strip_prefix("Update File:") {
                out.push_str(&format!("*** {}\n", path.trim()));
                file = Some(false);
            } else if let Some(path) = marker.strip_prefix("Add File:") {
                out.push_str(&format!("*** {}\n", path.trim()));
                added_files.push(path.trim().to_string());
                file = Some(true);
            } else if marker.starts_with("Delete File:") || marker.starts_with("Move to:") {
                return Some(Err(format!(
                    "Patch line {}: '*** {marker}' is not supported by apply_patch; delete or move files with the file delete or move tool, and use '*** Update File:' / '*** Add File:' here.",
                    index + 1
                )));
            } else {
                return Some(Err(format!(
                    "Patch line {}: unknown patch envelope header '*** {marker}'. Use '*** Update File: path' or '*** Add File: path'.",
                    index + 1
                )));
            }
            continue;
        }
        if line.starts_with("@@") {
            continue;
        }
        let Some(adding) = file else {
            if line.trim().is_empty() {
                continue;
            }
            return Some(Err(format!(
                "Patch line {} appears before the first '*** Update File:' or '*** Add File:' header.",
                index + 1
            )));
        };
        let (prefix, text) = if adding {
            ("+++", line.strip_prefix('+').unwrap_or(line))
        } else {
            match line.chars().next() {
                Some('+') => ("+++", &line[1..]),
                Some('-') => ("---", &line[1..]),
                Some(' ') => ("", &line[1..]),
                _ => ("", line),
            }
        };
        match prefix {
            "" if marker_like(text) => out.push_str(&format!(" {text}\n")),
            "" => out.push_str(&format!("{text}\n")),
            _ if text.is_empty() => out.push_str(&format!("{prefix}\n")),
            _ => out.push_str(&format!("{prefix} {text}\n")),
        }
    }
    Some(Ok(TranslatedPatch {
        native: out,
        added_files,
    }))
}

/// Rung labels, strictest first, and the per-line comparison each one uses.
const SEEK_RUNGS: [&str; 4] = [
    "exact",
    "trailing-whitespace-insensitive",
    "both-sides-trim-insensitive",
    "Unicode-punctuation-normalized",
];

fn line_matches_at_rung(rung: usize, line: &str, target: &str) -> bool {
    match rung {
        0 => line == target,
        1 => line.trim_end() == target.trim_end(),
        2 => line.trim() == target.trim(),
        _ => normalized_line(line) == normalized_line(target),
    }
}

/// Seek the position at or after `start` where every line of `block` matches the file's lines
/// contiguously and in order, trying rungs from strictest to loosest. At each rung zero matches
/// falls through, exactly one wins, and more than one is reported as ambiguous rather than
/// guessed. Duplicate blocks that are genuinely intended can still be disambiguated with hashline
/// anchors, which bypass this ladder entirely.
fn seek_block(lines: &[&str], block: &[&str], start: usize) -> SeekOutcome {
    if block.is_empty() || start > lines.len() || lines.len() - start < block.len() {
        return SeekOutcome::NotFound;
    }
    for (rung, rung_label) in SEEK_RUNGS.iter().enumerate() {
        let matches: Vec<usize> = (start..=lines.len() - block.len())
            .filter(|&at| {
                block
                    .iter()
                    .enumerate()
                    .all(|(offset, target)| line_matches_at_rung(rung, lines[at + offset], target))
            })
            .collect();
        match matches.len() {
            0 => {}
            1 => return SeekOutcome::Found(matches[0]),
            _ => {
                return SeekOutcome::Ambiguous {
                    rung_label,
                    line_indices: matches,
                }
            }
        }
    }
    SeekOutcome::NotFound
}

/// Find the original line index a context or removal line at `patch_lines[i]` refers to. The first
/// old line of a patch locates itself with the whole run of consecutive old lines that follows it,
/// which must match contiguously at one position. Every later old line must be the very next
/// original line, or the whole remaining run must match contiguously at exactly one later
/// position, so a single drifted line cannot jump to a look-alike elsewhere.
fn locate_old_line(
    original: &str,
    orig_lines: &[&str],
    patch_lines: &[PatchLine],
    i: usize,
    pos: usize,
    adjacent: bool,
    kind: &str,
) -> Result<usize, String> {
    let text = match &patch_lines[i] {
        PatchLine::Context(text) | PatchLine::Remove(text) => text.as_str(),
        _ => return Err("internal error: not an old line".to_string()),
    };
    if adjacent {
        let hit = orig_lines.get(pos).is_some_and(|line| {
            (0..SEEK_RUNGS.len()).any(|rung| line_matches_at_rung(rung, line, text))
        });
        if hit {
            return Ok(pos);
        }
    }
    let mut block: Vec<&str> = Vec::new();
    for line in &patch_lines[i..] {
        let (PatchLine::Context(t) | PatchLine::Remove(t)) = line else {
            break;
        };
        if !matches!(
            crate::read_file::resolve_hashline_line(t, original),
            Ok(None)
        ) {
            break;
        }
        block.push(t.as_str());
    }
    match seek_block(orig_lines, &block, pos) {
        SeekOutcome::Found(target) => Ok(target),
        SeekOutcome::Ambiguous {
            rung_label,
            line_indices,
        } => Err(format_ambiguous_line_error(
            kind,
            pos,
            text,
            rung_label,
            &line_indices,
        )),
        SeekOutcome::NotFound => {
            let (nearest_idx, nearest_dist) =
                nearest_match_line(&orig_lines[pos.min(orig_lines.len())..], text)
                    .map(|(idx, dist)| (pos + idx, dist))
                    .unwrap_or((pos, usize::MAX));
            let mut error_msg = format!("{kind} not found starting at line {}: ", pos + 1);
            error_msg.push_str(&format!("expected: {:?}", text));
            if block.len() > 1 {
                error_msg.push_str(&format!(
                    " (as one block of {} consecutive lines)",
                    block.len()
                ));
            }
            error_msg.push('\n');
            if nearest_dist < 20 {
                error_msg.push_str(&format!(
                    "  Nearest match at line {}: (distance: {})\n",
                    nearest_idx + 1,
                    nearest_dist
                ));
                error_msg.push_str(&format!(
                    "  Context:\n{}",
                    format_context(orig_lines, nearest_idx, 2)
                ));
            }
            Err(error_msg)
        }
    }
}

/// True when every old line of the patch (context or removed) is a whole line of `original` as
/// written, or a HashLine anchor: the patch then located its place by exact text, like an exact
/// `edit_file` match. Any line that only fits after the whitespace or punctuation tolerance means
/// the model had not seen the text as it is.
fn patch_old_lines_are_exact(original: &str, patch_lines: &[PatchLine]) -> bool {
    let present: std::collections::HashSet<&str> = original
        .split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    patch_lines.iter().all(|line| match line {
        PatchLine::Context(text) | PatchLine::Remove(text) => {
            matches!(
                crate::read_file::resolve_hashline_line(text, original),
                Ok(Some(_))
            ) || present.contains(text.as_str())
        }
        _ => true,
    })
}

/// [`apply_to_content`] under host option `apply_patch_newer`: a run of old lines is located as one
/// contiguous block ([`locate_old_line`]) and every original line keeps its own line ending (a
/// one-line patch to a CRLF or mixed file changes one line; added lines take the file's first
/// ending). Line numbering matches hashline (`\n` only).
fn apply_to_content_newer(original: &str, patch_lines: &[PatchLine]) -> Result<String, String> {
    let orig = crate::edit_helpers::split_line_endings(original);
    let preferred = crate::edit_helpers::preferred_line_ending(&orig);
    let orig_lines: Vec<&str> = orig.iter().map(|(text, _)| *text).collect();
    // (text, terminator, added by the patch)
    let mut output: Vec<(String, Option<crate::edit_helpers::LineEnding>, bool)> = Vec::new();
    // Current position in orig_lines, and whether an old line has been located (later old lines
    // must then be adjacent).
    let mut pos = 0usize;
    let mut adjacent = false;

    for (i, patch_line) in patch_lines.iter().enumerate() {
        match patch_line {
            PatchLine::FilePath(_) => {}
            PatchLine::Context(ctx_line) => {
                if let Some(anchor) = crate::read_file::resolve_hashline_line(ctx_line, original)? {
                    let target = anchor.line_number - 1;
                    if target < pos {
                        return Err(format!(
                            "Context hashline anchor at line {} is before the current patch position line {}. Keep patch lines in file order.",
                            anchor.line_number,
                            pos + 1
                        ));
                    }
                    for (text, ending) in &orig[pos..=target] {
                        output.push((text.to_string(), *ending, false));
                    }
                    pos = target + 1;
                } else {
                    let target = locate_old_line(
                        original,
                        &orig_lines,
                        patch_lines,
                        i,
                        pos,
                        adjacent,
                        "Context line",
                    )?;
                    // Copy everything up to and including the context line
                    for (text, ending) in &orig[pos..=target] {
                        output.push((text.to_string(), *ending, false));
                    }
                    pos = target + 1;
                }
                adjacent = true;
            }
            PatchLine::Remove(remove_line) => {
                if let Some(anchor) =
                    crate::read_file::resolve_hashline_line(remove_line, original)?
                {
                    let target = anchor.line_number - 1;
                    if target < pos {
                        return Err(format!(
                            "Remove hashline anchor at line {} is before the current patch position line {}. Keep patch lines in file order.",
                            anchor.line_number,
                            pos + 1
                        ));
                    }
                    // Copy everything before the anchored removed line.
                    for (text, ending) in &orig[pos..target] {
                        output.push((text.to_string(), *ending, false));
                    }
                    pos = target + 1;
                } else {
                    let target = locate_old_line(
                        original,
                        &orig_lines,
                        patch_lines,
                        i,
                        pos,
                        adjacent,
                        "Line to remove",
                    )?;
                    // Copy everything before the removed line
                    for (text, ending) in &orig[pos..target] {
                        output.push((text.to_string(), *ending, false));
                    }
                    pos = target + 1; // skip the removed line
                }
                adjacent = true;
            }
            PatchLine::Add(add_line) => {
                output.push((add_line.clone(), Some(preferred), true));
            }
        }
    }

    // Copy remaining lines
    for (text, ending) in &orig[pos..] {
        output.push((text.to_string(), *ending, false));
    }

    // Copied lines keep their own terminator, even when they end up last. A line followed by more
    // output always gets one (an unterminated original last line gains the preferred ending). An
    // added line that ends up last is terminated only when the original was empty or ended with a
    // terminator, so a deliberate missing trailing newline survives. Empty output is "".
    let original_terminated = orig.last().is_none_or(|(_, ending)| ending.is_some());
    let last = output.len().saturating_sub(1);
    let mut result = String::with_capacity(original.len());
    for (idx, (text, ending, added)) in output.iter().enumerate() {
        result.push_str(text);
        let ending = if idx < last {
            Some(ending.unwrap_or(preferred))
        } else if *added {
            original_terminated.then_some(preferred)
        } else {
            *ending
        };
        if let Some(ending) = ending {
            result.push_str(ending.as_str());
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_file::ReadFileTool;
    use crate::undo_edit::UndoEditTool;
    use rightkit_agent_policy::{ContentOrigin, ContentProvenance, PermissionMode, WorkspaceTrust};
    use tempfile::tempdir;

    fn ctx(root: &std::path::Path) -> ToolContext {
        ToolContext::new(
            "sess1",
            root,
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
    }

    async fn read_hashline(root: &std::path::Path, file: &std::path::Path, line: usize) -> String {
        let result = ReadFileTool
            .execute(json!({"path": file.to_str().unwrap()}), &ctx(root))
            .await;
        assert!(!result.is_error, "{}", result.content);
        result
            .content
            .lines()
            .nth(line - 1)
            .expect("hashline exists")
            .to_string()
    }

    #[tokio::test]
    async fn apply_patch_simple_replacement() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("test.txt");
        std::fs::write(&file, "hello world\nfoo bar\n").unwrap();

        let patch = format!("*** {}\n--- foo bar\n+++ baz qux", file.to_str().unwrap());

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.contains("baz qux"));
        assert!(!content.contains("foo bar"));
    }

    #[tokio::test]
    async fn apply_patch_multiple_hunks() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("multi.txt");
        std::fs::write(&file, "alpha\nbeta\ngamma\ndelta\n").unwrap();

        let patch = format!(
            "*** {}\n--- alpha\n+++ ALPHA\n--- gamma\n+++ GAMMA",
            file.to_str().unwrap()
        );

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.contains("ALPHA"));
        assert!(content.contains("GAMMA"));
        assert!(!content.contains("alpha"));
        assert!(!content.contains("gamma"));
    }

    #[tokio::test]
    async fn apply_patch_hashline_anchor_edits_matching_duplicate_line() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("dupes.txt");
        std::fs::write(&file, "same\nsame\n").unwrap();
        let second_line_anchor = read_hashline(dir.path(), &file, 2).await;

        let patch = format!(
            "*** {}\n--- {}\n+++ target",
            file.to_str().unwrap(),
            second_line_anchor
        );

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "same\ntarget\n");
    }

    #[tokio::test]
    async fn apply_patch_hashline_anchor_stale_errors_with_fresh_anchors_without_relocating() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("stale.txt");
        std::fs::write(&file, "alpha\nbeta\ngamma\n").unwrap();
        let stale_anchor = read_hashline(dir.path(), &file, 2).await;
        std::fs::write(&file, "alpha\nchanged\ngamma\nbeta\n").unwrap();

        let patch = format!(
            "*** {}\n--- {}\n+++ BETA",
            file.to_str().unwrap(),
            stale_anchor
        );

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(result.is_error);
        assert!(
            result.content.contains("Stale hashline anchor"),
            "{}",
            result.content
        );
        assert!(
            result.content.contains("Fresh anchors"),
            "{}",
            result.content
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "alpha\nchanged\ngamma\nbeta\n"
        );
    }

    #[tokio::test]
    async fn apply_patch_no_match_returns_error() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("nomatch.txt");
        std::fs::write(&file, "some content\n").unwrap();

        let patch = format!(
            "*** {}\n--- this line does not exist",
            file.to_str().unwrap()
        );

        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(result.is_error);
        assert!(result.content.contains("not found") || result.content.contains("Failed"));
    }

    #[tokio::test]
    async fn apply_patch_snapshot_can_be_undone() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("undo.txt");
        std::fs::write(&file, "before\n").unwrap();

        let patch = "*** undo.txt\n--- before\n+++ after";
        // Undo authority requires the mutation receipt from the same
        // session-scoped FileService the writer used; production binds one
        // service per engine, so the two contexts share it here.
        let file_service = crate::file_service::FileService::new();
        let result = ApplyPatchTool
            .execute(
                json!({"patch": patch}),
                &ctx(dir.path()).with_file_service(file_service.clone()),
            )
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "after\n");

        let undone = UndoEditTool
            .execute(
                json!({"path": "undo.txt"}),
                &ctx(dir.path()).with_file_service(file_service),
            )
            .await;

        assert!(!undone.is_error, "error: {}", undone.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "before\n");
    }

    #[tokio::test]
    async fn apply_patch_rejects_workspace_escape() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let outside_file = outside.path().join("outside.txt");
        std::fs::write(&outside_file, "outside\n").unwrap();

        let patch = format!(
            "*** {}\n--- outside\n+++ changed",
            outside_file.to_string_lossy()
        );
        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(result.is_error);
        assert!(result.content.contains("escapes the workspace"));
        assert_eq!(std::fs::read_to_string(&outside_file).unwrap(), "outside\n");
    }

    #[tokio::test]
    async fn policy_target_backstop_runs_before_any_patch_hunk_is_written() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("ordinary.txt"), "before\n").unwrap();
        std::fs::write(dir.path().join("CLAUDE.md"), "safe\n").unwrap();
        let ctx = ctx(dir.path()).with_content_provenance(ContentProvenance::new(
            ContentOrigin::WebDerived,
            "browser_fetch",
        ));

        let patch =
            "*** ordinary.txt\n--- before\n+++ after\n*** CLAUDE.md\n--- safe\n+++ injected";
        let result = ApplyPatchTool.execute(json!({"patch": patch}), &ctx).await;

        assert!(result.is_error, "{}", result.content);
        assert!(result.content.contains("requires explicit approval"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("ordinary.txt")).unwrap(),
            "before\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(),
            "safe\n"
        );
    }

    /// Successful single-file patch records one `Modified` mutation. The patch
    /// pre-existed before the call, so `Created` is wrong.
    #[tokio::test]
    async fn apply_patch_records_a_modified_mutation_on_success() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("already.txt");
        std::fs::write(&f, "alpha\nbeta\n").unwrap();
        let patch = format!("*** {}\n--- alpha\n+++ ALPHA", f.to_string_lossy());
        let r = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(r.mutations.len(), 1, "{:?}", r.mutations);
        assert_eq!(r.mutations[0].path, f);
        assert_eq!(r.mutations[0].kind, WorkspaceMutationKind::Modified);
    }

    /// Successful create-from-empty patch records one `Created` mutation.
    #[tokio::test]
    async fn apply_patch_records_a_created_mutation_for_new_file() {
        let dir = tempdir().unwrap();
        let f = dir.path().join("new.txt");
        let patch = format!("*** {}\n+++ hello\n+++ world", f.to_string_lossy());
        let r = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(r.mutations.len(), 1, "{:?}", r.mutations);
        assert_eq!(r.mutations[0].path, f);
        assert_eq!(r.mutations[0].kind, WorkspaceMutationKind::Created);
    }

    /// EFF-006: a later hunk that fails during prepare must prevent every
    /// file mutation. Multi-file patching does not begin commit until all
    /// staged content and expected preimages have validated.
    #[tokio::test]
    async fn apply_patch_prepare_failure_leaves_every_target_unchanged() {
        let dir = tempdir().unwrap();
        let a = dir.path().join("a.json");
        let b = dir.path().join("b.json");
        std::fs::write(&a, "{}\n").unwrap();
        std::fs::write(&b, "{}\n").unwrap();
        let patch = format!(
            "*** {}\n+++ updated\n*** {}\n--- does_not_exist\n+++ whatever",
            a.to_string_lossy(),
            b.to_string_lossy()
        );
        let r = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;
        assert!(
            r.is_error,
            "patch should fail during prepare: {}",
            r.content
        );
        assert!(
            r.mutations.is_empty(),
            "prepare failure cannot land mutations"
        );
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "{}\n");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "{}\n");
    }

    /// A patch with NO successful hunks must report `is_error == true` AND
    /// `mutations.is_empty()`.
    #[tokio::test]
    async fn apply_patch_with_only_failing_hunks_has_no_mutations() {
        let dir = tempdir().unwrap();
        let patch = "*** /no/file/here\n+++ nothing";
        let r = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;
        assert!(r.is_error);
        assert!(
            r.mutations.is_empty(),
            "no mutations expected on fully-failing patch: {:?}",
            r.mutations
        );
    }

    /// Extract the found index from a `SeekOutcome`, panicking on
    /// `Ambiguous`/`NotFound` - helper for tests that only exercise the
    /// single-match path.
    fn found_index(outcome: SeekOutcome) -> Option<usize> {
        match outcome {
            SeekOutcome::Found(idx) => Some(idx),
            SeekOutcome::Ambiguous { .. } => panic!("expected a single match, got Ambiguous"),
            SeekOutcome::NotFound => None,
        }
    }

    #[test]
    fn seek_line_exact_rung_wins_over_lenient_ones() {
        let lines = vec!["foo", "foo  ", "  foo"];
        assert_eq!(found_index(seek_line(&lines, "foo", 0)), Some(0));
    }

    #[test]
    fn seek_line_trailing_whitespace_rung() {
        // No exact match: only the trailing spaces differ.
        let lines = vec!["bar", "hello world   "];
        assert_eq!(found_index(seek_line(&lines, "hello world", 0)), Some(1));
    }

    #[test]
    fn seek_line_trim_rung() {
        // Trailing rung cannot match: leading indentation differs too.
        let lines = vec!["bar", "    anchor"];
        assert_eq!(found_index(seek_line(&lines, "anchor", 0)), Some(1));
    }

    #[test]
    fn seek_line_punctuation_rung() {
        // Whitespace rungs cannot match: the drift is a smart quote.
        let lines = vec!["bar", "let s = \u{201c}x\u{201d};"];
        assert_eq!(found_index(seek_line(&lines, "let s = \"x\";", 0)), Some(1));
    }

    #[test]
    fn seek_line_absent_target_returns_none() {
        let lines = vec!["alpha", "beta"];
        assert_eq!(found_index(seek_line(&lines, "gamma", 0)), None);
    }

    #[test]
    fn seek_line_ambiguous_exact_rung_names_both_candidates() {
        // CR-37: two identical exact candidates must not silently pick the
        // first - the rung has to report ambiguity.
        let lines = vec!["dup", "other", "dup"];
        match seek_line(&lines, "dup", 0) {
            SeekOutcome::Ambiguous {
                rung_label,
                line_indices,
            } => {
                assert_eq!(rung_label, "exact");
                assert_eq!(line_indices, vec![0, 2]);
            }
            _ => panic!("expected Ambiguous, got a different outcome"),
        }
    }

    #[test]
    fn seek_line_ambiguous_normalized_rung_does_not_guess() {
        // CR-37: the exact rung finds zero candidates, so the ladder falls
        // through to the normalized rung, where two candidates tie. That
        // must be reported, never guessed by taking the first.
        let lines = vec!["let s = \u{2018}x\u{2019};", "let s = \u{201a}x\u{201b};"];
        match seek_line(&lines, "let s = 'x';", 0) {
            SeekOutcome::Ambiguous {
                rung_label,
                line_indices,
            } => {
                assert_eq!(rung_label, "Unicode-punctuation-normalized");
                assert_eq!(line_indices, vec![0, 1]);
            }
            _ => panic!("expected Ambiguous at the normalized rung"),
        }
    }

    #[test]
    fn whitespace_drift_removal_lands_on_trailing_rung() {
        let original = "hello world   \nfoo\n";
        let patch = vec![
            PatchLine::Remove("hello world".into()),
            PatchLine::Add("goodbye".into()),
        ];
        let updated = apply_to_content(original, &patch).expect("trailing drift must land");
        assert_eq!(updated, "goodbye\nfoo\n");
    }

    #[test]
    fn indentation_drift_context_lands_on_trim_rung() {
        // Context line indented with 6 spaces in the file, 2 in the patch.
        let original = "start\n      anchor\nend\n";
        let patch = vec![
            PatchLine::Context("  anchor".into()),
            PatchLine::Remove("end".into()),
        ];
        let updated = apply_to_content(original, &patch).expect("trim drift must land");
        assert_eq!(updated, "start\n      anchor\n");
    }

    #[test]
    fn unicode_punctuation_drift_lands_on_normalized_rung() {
        // Em-dash in the file, ASCII dash in the patch.
        let original = "range: 1 \u{2014} 10\n";
        let patch = vec![
            PatchLine::Remove("range: 1 - 10".into()),
            PatchLine::Add("range: 2 - 20".into()),
        ];
        let updated = apply_to_content(original, &patch).expect("punctuation drift must land");
        assert_eq!(updated, "range: 2 - 20\n");
    }

    #[test]
    fn genuinely_absent_line_still_fails_with_delta_context() {
        let original = "hello world\n";
        let patch = vec![PatchLine::Remove("hello worlds".into())];
        let error = apply_to_content(original, &patch).expect_err("a near miss is still a miss");
        assert!(error.contains("not found"), "{error}");
        // Structured delta context: nearest candidate with distance.
        assert!(error.contains("Nearest match at line 1"), "{error}");
        assert!(error.contains("distance: 1"), "{error}");
    }

    #[test]
    fn ambiguous_exact_duplicate_block_fails_naming_both_ranges() {
        // The same line appears twice verbatim; the exact rung must refuse
        // to guess which one is meant instead of silently taking the first.
        let original = "same\nkeep\nsame\n";
        let patch = vec![PatchLine::Remove("same".into())];
        let error = apply_to_content(original, &patch)
            .expect_err("duplicate exact match must be reported, not guessed");
        assert!(error.contains("is ambiguous"), "{error}");
        assert!(error.contains("exact"), "{error}");
        assert!(error.contains("line 1"), "{error}");
        assert!(error.contains("line 3"), "{error}");
    }

    #[test]
    fn exact_unique_match_wins_even_when_normalized_form_is_ambiguous() {
        // "target" appears exactly once, but its trimmed form also equals a
        // second, differently-indented line. The exact rung must resolve to
        // the single exact hit and never consult the looser rungs.
        let original = "target\nkeep\n  target\n";
        let patch = vec![
            PatchLine::Remove("target".into()),
            PatchLine::Add("replaced".into()),
        ];
        let updated = apply_to_content(original, &patch)
            .expect("exact rung must win outright despite looser-rung ambiguity");
        assert_eq!(updated, "replaced\nkeep\n  target\n");
    }

    #[test]
    fn zero_exact_matches_falls_through_to_ambiguous_normalized_rung() {
        // No exact match anywhere (both candidates carry a smart quote), so
        // the ladder must fall through to the normalized rung, where two
        // candidates tie. That must be reported as ambiguous, not guessed.
        let original = "let s = \u{2018}x\u{2019};\nkeep\nlet s = \u{201a}x\u{201b};\n";
        let patch = vec![PatchLine::Remove("let s = 'x';".into())];
        let error = apply_to_content(original, &patch)
            .expect_err("normalized-rung ambiguity must be reported, not guessed");
        assert!(error.contains("is ambiguous"), "{error}");
        assert!(error.contains("Unicode-punctuation-normalized"), "{error}");
        assert!(error.contains("line 1"), "{error}");
        assert!(error.contains("line 3"), "{error}");
    }

    #[tokio::test]
    async fn apply_patch_tool_tolerates_trailing_whitespace_drift() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("drift.txt");
        std::fs::write(&file, "hello world   \nkeep\n").unwrap();

        let patch = format!(
            "*** {}\n--- hello world\n+++ goodbye",
            file.to_str().unwrap()
        );
        let result = ApplyPatchTool
            .execute(json!({"patch": patch}), &ctx(dir.path()))
            .await;

        assert!(!result.is_error, "error: {}", result.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "goodbye\nkeep\n");
    }
}
