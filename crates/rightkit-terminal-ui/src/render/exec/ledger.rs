//! The tool ledger: one aligned row per tool call.
//!
//! ```text
//!   ✓ read    engine/crates/router/src/retry.rs · 212 lines
//!   ✓ edit    engine/crates/router/src/retry.rs · +2 −2 · allowed once
//!         41 -     let deadline = Instant::now() + backoff;
//!         41 +     let deadline = clock.now() + backoff;
//!   ● shell   cargo test -p router retry · 0:12 · last 4 of 23 lines · ctrl+o full output
//!          Compiling router v0.4.2
//!   ✗ shell   cargo test -p router --target x · exit 1 · 4.8s · first error of 61 lines
//!       test retry::flaky_deadline ... FAILED
//! ```
//!
//! Facts follow the target and are dropped from the end, so nothing already in the terminal's
//! history depends on its width. A finished call is one line; a failure opens to the first error
//! by itself. Nothing here is guessed: the verb and target come from the call's own name and
//! arguments, the result from its real output, and anything unknown is omitted.

use std::time::Duration;

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::component::{Role, Theme};
use crate::render::diff::{ledger_diff_row, ledger_diff_rows};
use crate::transcript::wrap::display_width;

use super::sanitize;
use super::{CommandOutput, ExecCall};

const VERB_WIDTH: usize = 7;
const INDENT: &str = "  ";
/// Column 6: where what a step printed starts.
const OUTPUT_INDENT: &str = "      ";
/// Rows of a running shell's tail.
const TAIL_ROWS: usize = 4;
/// Rows of a failure opened to its first error.
const ERROR_ROWS: usize = 3;
/// Changed rows shown under an edit.
const DIFF_ROWS: usize = 6;

/// What a call is, as the ledger names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LedgerEntry {
    pub verb: String,
    pub target: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Shell,
    Path,
    Edit,
    Other,
}

fn arg_str<'a>(args: &'a serde_json::Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| args.get(*k).and_then(serde_json::Value::as_str))
        .filter(|v| !v.trim().is_empty())
}

/// Classify a tool call by name and JSON arguments.
pub(super) fn classify(name: &str, args_json: &str) -> LedgerEntry {
    let parsed = serde_json::from_str::<serde_json::Value>(args_json).ok();
    // Arguments that are not JSON (a plain command or path from a producer
    // that does not wrap them) are taken as the target text itself.
    let plain = match &parsed {
        None => args_json.lines().next().unwrap_or("").trim().to_string(),
        Some(_) => String::new(),
    };
    let args = parsed.unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    let first_line = |text: &str| text.lines().next().unwrap_or("").trim().to_string();
    let (verb, target, kind) = if lower.contains("shell")
        || lower.contains("bash")
        || lower == "exec"
        || lower == "run"
        || lower.contains("run_command")
    {
        (
            "shell",
            arg_str(&args, &["command", "cmd", "script"])
                .map(first_line)
                .unwrap_or_default(),
            Kind::Shell,
        )
    } else if lower.contains("todo") {
        // The task list is bookkeeping, not a file edit: `plan  2/3 done`.
        let items = args.get("todos").and_then(serde_json::Value::as_array);
        let target = items
            .map(|items| {
                let done = items
                    .iter()
                    .filter(|item| {
                        item.get("status").and_then(serde_json::Value::as_str) == Some("completed")
                    })
                    .count();
                format!("{done}/{} done", items.len())
            })
            .unwrap_or_default();
        ("plan", target, Kind::Other)
    } else if lower.contains("edit") || lower.contains("write") || lower.contains("patch") {
        (
            "edit",
            arg_str(&args, &["path", "file_path", "file", "filePath"])
                .map(str::to_string)
                .unwrap_or_default(),
            Kind::Edit,
        )
    } else if lower.contains("read") || lower == "cat" || lower.contains("view") {
        (
            "read",
            arg_str(&args, &["path", "file_path", "file", "filePath"])
                .map(str::to_string)
                .unwrap_or_default(),
            Kind::Path,
        )
    } else if lower.contains("search") || lower.contains("grep") || lower.contains("glob") {
        let pattern = arg_str(&args, &["pattern", "query", "regex", "glob"]);
        let path = arg_str(&args, &["path", "dir", "directory"]);
        let target = match (pattern, path) {
            (Some(p), Some(d)) => format!("\"{p}\" in {d}"),
            (Some(p), None) => format!("\"{p}\""),
            (None, Some(d)) => d.to_string(),
            (None, None) => String::new(),
        };
        ("search", target, Kind::Other)
    } else if lower.starts_with("list") || lower == "ls" || lower.contains("list_dir") {
        (
            "list",
            arg_str(&args, &["path", "dir", "directory"])
                .map(str::to_string)
                .unwrap_or_default(),
            Kind::Path,
        )
    } else {
        // Unknown tool: its own name, and its first plain string argument.
        let target = args
            .as_object()
            .and_then(|o| o.values().find_map(serde_json::Value::as_str))
            .map(first_line)
            .unwrap_or_default();
        (name, target, Kind::Other)
    };
    let target = if target.is_empty() { plain } else { target };
    LedgerEntry {
        verb: sanitize(verb),
        // Escapes inside the JSON decode to real control bytes, so the
        // sanitizer must run on the decoded value, not the raw argument text.
        target: sanitize(&target),
        kind,
    }
}

/// A read that succeeded without asking, so it has nothing to say beyond its target.
pub(super) fn is_plain_read(call: &ExecCall) -> bool {
    let Some((name, args)) = &call.tool else {
        return false;
    };
    let entry = classify(name, args);
    !call.active
        && call.permission.is_none()
        && call.output.as_ref().and_then(|o| o.exit_code) == Some(0)
        && entry.verb == "read"
        && !entry.target.is_empty()
}

/// Reads in a row: `✓ read    a.rs, b.rs in src · 2 files`.
pub(super) fn merged_reads(calls: &[ExecCall], width: u16, theme: &Theme) -> Line<'static> {
    let mut paths: Vec<String> = Vec::new();
    for (name, args) in calls.iter().filter_map(|call| call.tool.as_ref()) {
        let path = classify(name, args).target;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    let parent = |path: &str| path.rfind(['/', '\\']).map(|at| path[..at].to_string());
    let shared = parent(&paths[0])
        .filter(|dir| !dir.is_empty() && paths.iter().all(|p| parent(p).as_ref() == Some(dir)));
    let target = match &shared {
        Some(dir) => {
            let names: Vec<&str> = paths.iter().map(|p| &p[dir.len() + 1..]).collect();
            format!("{} in {dir}", names.join(", "))
        }
        None => paths.join(", "),
    };
    let fact = format!(
        " · {} file{}",
        paths.len(),
        if paths.len() == 1 { "" } else { "s" }
    );
    let verb = format!("{:<width$} ", "read", width = VERB_WIDTH);
    let left = display_width(INDENT) + 2 + display_width(&verb);
    let room = usize::from(width).saturating_sub(left + display_width(&fact));
    Line::from(vec![
        Span::raw(INDENT),
        Span::styled("✓", theme.count_style(Role::Added)),
        Span::raw(" "),
        Span::styled(verb, Style::default().fg(theme.color(Role::Dim))),
        Span::raw(truncate_end(&target, room.max(1))),
        Span::styled(fact, Style::default().fg(theme.color(Role::Dim))),
    ])
}

/// `4ms`, `12ms`, `3.1s`, `42s`, `1m 03s`.
pub(super) fn ledger_time(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 10_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else if d.as_secs() < 60 {
        format!("{}s", d.as_secs())
    } else {
        format!("{}m {:02}s", d.as_secs() / 60, d.as_secs() % 60)
    }
}

fn clock(d: Duration) -> String {
    format!("{}:{:02}", d.as_secs() / 60, d.as_secs() % 60)
}

fn truncate_end(text: &str, max: usize) -> String {
    if display_width(text) <= max {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = display_width(&ch.to_string());
        if used + w + 1 > max {
            break;
        }
        used += w;
        out.push(ch);
    }
    out.push('…');
    out
}

fn truncate_start(text: &str, max: usize) -> String {
    if display_width(text) <= max {
        return text.to_string();
    }
    let mut tail: Vec<char> = Vec::new();
    let mut used = 1;
    for ch in text.chars().rev() {
        let w = display_width(&ch.to_string());
        if used + w > max {
            break;
        }
        used += w;
        tail.push(ch);
    }
    tail.reverse();
    format!("…{}", tail.into_iter().collect::<String>())
}

/// Edit arguments reduced to what the ledger can honestly show.
struct EditPreview {
    rows: Vec<Line<'static>>,
    adds: usize,
    dels: usize,
}

fn edit_preview(args_json: &str, width: usize, theme: &Theme) -> Option<EditPreview> {
    let args: serde_json::Value = serde_json::from_str(args_json).ok()?;
    if let Some(diff) = arg_str(&args, &["patch", "diff", "unified_diff", "unifiedDiff"]) {
        let (rows, adds, dels) = ledger_diff_rows(diff, DIFF_ROWS, width, theme);
        if adds + dels > 0 {
            return Some(EditPreview { rows, adds, dels });
        }
        return None;
    }
    // `edit_file` carries one old/new pair; `multi_edit` carries `edits[]`.
    let pair = |item: &serde_json::Value| -> Option<(String, String)> {
        let old = item.get("old_string").and_then(serde_json::Value::as_str)?;
        let new = item.get("new_string").and_then(serde_json::Value::as_str)?;
        Some((old.to_string(), new.to_string()))
    };
    let pairs: Vec<(String, String)> = match args.get("edits").and_then(serde_json::Value::as_array)
    {
        Some(items) => items.iter().filter_map(pair).collect(),
        None => pair(&args).into_iter().collect(),
    };
    if !pairs.is_empty() {
        let mut rows = Vec::new();
        let (mut adds, mut dels) = (0usize, 0usize);
        for (old, new) in &pairs {
            let old_lines: Vec<&str> = if old.is_empty() {
                Vec::new()
            } else {
                old.lines().collect()
            };
            let new_lines: Vec<&str> = if new.is_empty() {
                Vec::new()
            } else {
                new.lines().collect()
            };
            for text in &old_lines {
                if rows.len() < DIFF_ROWS {
                    rows.push(ledger_diff_row(false, None, text, width, theme));
                }
            }
            for text in &new_lines {
                if rows.len() < DIFF_ROWS {
                    rows.push(ledger_diff_row(true, None, text, width, theme));
                }
            }
            adds += new_lines.len();
            dels += old_lines.len();
        }
        return Some(EditPreview { rows, adds, dels });
    }
    if let Some(content) = arg_str(&args, &["content", "new_content", "newContent"]) {
        let lines: Vec<&str> = content.lines().collect();
        let rows = lines
            .iter()
            .take(DIFF_ROWS)
            .enumerate()
            .map(|(i, text)| ledger_diff_row(true, Some(i + 1), text, width, theme))
            .collect();
        return Some(EditPreview {
            rows,
            adds: lines.len(),
            dels: 0,
        });
    }
    None
}

/// The first line that reads like an error, else the first line, as an index.
/// Stack-trace decoration (`+ CategoryInfo`, `At line:1`, `at ...`) never
/// counts: PowerShell and runtimes put the real message above it.
fn first_error_index(lines: &[std::borrow::Cow<'_, str>]) -> usize {
    const MARKERS: [&str; 14] = [
        "error",
        "failed",
        "panicked",
        "fatal",
        "exception",
        "traceback",
        "denied",
        "not recognized",
        "not found",
        "no such",
        "cannot",
        "unrecognized",
        "invalid",
        "unknown",
    ];
    let decoration = |l: &str| {
        let t = l.trim_start();
        t.starts_with("+ ")
            || t.starts_with("At line:")
            || t.starts_with("at ")
            || t.starts_with("~")
    };
    lines
        .iter()
        .position(|l| {
            if decoration(l) {
                return false;
            }
            let lower = l.to_ascii_lowercase();
            MARKERS.iter().any(|m| lower.contains(m))
        })
        .or_else(|| {
            lines
                .iter()
                .position(|l| !l.trim().is_empty() && !decoration(l))
        })
        .unwrap_or(0)
}

fn output_row(text: &str, width: usize, theme: &Theme) -> Line<'static> {
    let dim = Style::default().fg(theme.color(Role::Dim));
    let budget = width.saturating_sub(display_width(OUTPUT_INDENT)).max(1);
    Line::from(vec![
        Span::raw(OUTPUT_INDENT),
        Span::styled(truncate_end(text, budget), dim),
    ])
}

/// A run of calls that executed in parallel: one row saying so, its calls indented under it.
/// One call is returned unchanged.
pub(super) fn bracket_parallel(
    groups: Vec<Vec<Line<'static>>>,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let count = groups.len();
    if count < 2 {
        return groups.into_iter().flatten().collect();
    }
    let dim = Style::default().fg(theme.color(Role::Dim));
    let mut out = vec![Line::from(vec![
        Span::raw(INDENT),
        Span::styled("✓".to_string(), theme.count_style(Role::Added)),
        Span::styled(format!(" {count} ran in parallel"), dim),
    ])];
    for mut line in groups.into_iter().flatten() {
        line.spans.insert(0, Span::raw("    "));
        out.push(line);
    }
    out
}

/// Render one tool call as its ledger row plus any body rows.
pub(super) fn ledger_lines(
    call: &ExecCall,
    name: &str,
    args_json: &str,
    width: u16,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let width = usize::from(width).max(8);
    let entry = classify(name, args_json);
    let exit = call.output.as_ref().and_then(|o| o.exit_code);
    let failed = !call.active && exit.is_some_and(|code| code != 0);
    let dim = Style::default().fg(theme.color(Role::Dim));
    let denied = call.permission.as_deref() == Some("denied");
    // One mark, and it is the only colour on the row. A denial was the user's own choice, so it
    // is a grey dash and never the failure colour.
    let (glyph, glyph_style) = if denied {
        ("–", dim)
    } else if call.active {
        ("●", theme.count_style(Role::Added))
    } else if failed {
        ("✗", theme.count_style(Role::Removed))
    } else {
        ("✓", theme.count_style(Role::Added))
    };

    let output: Option<&CommandOutput> = call.output.as_ref();
    let (total, _) = output.map_or((0, 0), CommandOutput::line_counts);
    let all = output.map(CommandOutput::lines).unwrap_or_default();
    let preview = if entry.kind == Kind::Edit {
        edit_preview(args_json, width, theme)
    } else {
        None
    };
    let time = if call.active {
        call.started
            .map(|s| s.elapsed())
            .filter(|d| d.as_secs() >= 1)
            .map(clock)
            .unwrap_or_default()
    } else {
        // Sub-second durations are noise (`0ms` on every read); show 1s+.
        call.duration
            .filter(|d| d.as_millis() >= 1_000)
            .map(ledger_time)
            .unwrap_or_default()
    };

    // The facts follow the target, so nothing in history depends on the window's width:
    // result, then time, then the user's answer. They are dropped from the end.
    let shell = entry.kind == Kind::Shell;
    let plural = |n: usize| format!("{n} line{}", if n == 1 { "" } else { "s" });
    let mut facts: Vec<Vec<Span<'static>>> = Vec::new();
    let one = |text: String, style: Style| vec![Span::styled(text, style)];
    if failed && !denied {
        facts.push(match exit {
            Some(code) if shell => one(format!("exit {code}"), glyph_style),
            _ => one("failed".to_string(), glyph_style),
        });
    } else if !call.active && !denied && preview.is_none() {
        if shell && total > TAIL_ROWS {
            facts.push(one(plural(total), dim));
        } else if !shell && total == 1 {
            let only = all
                .first()
                .map(|l| l.trim().to_string())
                .unwrap_or_default();
            if !only.is_empty() && display_width(&only) <= 28 {
                facts.push(one(only, dim));
            } else {
                facts.push(one(plural(1), dim));
            }
        } else if !shell && total > 1 {
            facts.push(one(plural(total), dim));
        }
    }
    if let Some(p) = preview.as_ref().filter(|_| !call.active && !failed) {
        facts.push(vec![
            Span::styled(format!("+{}", p.adds), theme.count_style(Role::Added)),
            Span::raw(" "),
            Span::styled(
                format!("\u{2212}{}", p.dels),
                theme.count_style(Role::Removed),
            ),
        ]);
    }
    if !time.is_empty() {
        facts.push(one(time, dim));
    }
    if let Some(permission) = call.permission.clone().filter(|p| !p.is_empty()) {
        facts.push(one(permission, dim));
    }
    if call.active && shell && total > TAIL_ROWS {
        facts.push(one(
            format!("last {TAIL_ROWS} of {total} lines · ctrl+o full output"),
            dim,
        ));
    } else if failed && !denied && !all.is_empty() {
        let start = first_error_index(&all);
        if start > 0 || start + ERROR_ROWS < all.len() {
            facts.push(one(format!("first error of {}", plural(total)), dim));
            facts.push(one("ctrl+o full output".to_string(), dim));
        }
    }

    let verb = format!("{:<width$}", entry.verb, width = VERB_WIDTH);
    let fixed_left = display_width(INDENT) + 2 + display_width(&verb) + 1;
    let fact_width =
        |f: &Vec<Span<'static>>| 3 + f.iter().map(|s| display_width(&s.content)).sum::<usize>();
    // Narrow terminals shed facts from the end, never the result and never the target.
    let min_target = 12.min(width.saturating_sub(fixed_left));
    while facts.len() > 1
        && fixed_left + min_target + facts.iter().map(fact_width).sum::<usize>() > width
    {
        facts.pop();
    }
    let facts_width: usize = facts.iter().map(fact_width).sum();
    let target_budget = width.saturating_sub(fixed_left + facts_width + 1).max(1);
    let target = match entry.kind {
        Kind::Path | Kind::Edit => truncate_start(&entry.target, target_budget),
        _ => truncate_end(&entry.target, target_budget),
    };

    let mut spans = vec![
        Span::raw(INDENT),
        Span::styled(glyph.to_string(), glyph_style),
        Span::raw(" "),
        Span::styled(verb, dim),
        Span::raw(" "),
        Span::styled(target, Style::default().fg(theme.color(Role::Text))),
    ];
    for part in facts {
        spans.push(Span::styled(" · ".to_string(), dim));
        spans.extend(part);
    }
    let mut lines = vec![Line::from(spans)];

    // Edit: the changed rows under the row.
    if let Some(p) = preview {
        lines.extend(p.rows);
    }

    // Shell body: the command's own lines, indented, with nothing beside them, so a selection
    // copies the output and nothing else. A long command that passed is its row alone.
    if shell && !denied && !all.is_empty() {
        let (start, end) = if failed {
            let start = first_error_index(&all);
            (start, (start + ERROR_ROWS).min(all.len()))
        } else if call.active || total <= TAIL_ROWS {
            (all.len().saturating_sub(TAIL_ROWS), all.len())
        } else {
            (0, 0)
        };
        for text in &all[start..end] {
            lines.push(output_row(text, width, theme));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::super::ExecCell;
    use super::*;
    use crate::render::cell::Cell;
    use crate::terminal::{Background, ColorDepth};

    fn theme() -> Theme {
        Theme::new(Background::Dark, ColorDepth::TrueColor)
    }

    fn text_of(line: &Line<'static>) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn done(name: &str, args: &str, code: i32, out: &str, ms: u64) -> ExecCall {
        let mut call = ExecCall::tool("c1", name, args);
        call.active = false;
        call.output = Some(CommandOutput::new(code, out));
        call.duration = Some(Duration::from_millis(ms));
        call
    }

    #[test]
    fn a_multi_edit_shows_its_changed_rows_in_the_ledger() {
        let args = r#"{"path":"a.py","edits":[{"old_string":"x = 1","new_string":"x = 2"},{"old_string":"y","new_string":"z"}]}"#;
        let preview = edit_preview(
            args,
            80,
            &Theme::new(
                crate::terminal::Background::Dark,
                crate::terminal::ColorDepth::TrueColor,
            ),
        )
        .unwrap();
        assert_eq!((preview.adds, preview.dels), (2, 2));
        assert_eq!(preview.rows.len(), 4);
    }

    #[test]
    fn the_task_list_is_a_plan_row_not_a_file_edit() {
        let entry = classify(
            "todo_write",
            r#"{"todos":[{"content":"a","status":"completed"},{"content":"b","status":"pending"}]}"#,
        );
        assert_eq!(
            (entry.verb.as_str(), entry.target.as_str()),
            ("plan", "1/2 done")
        );
        assert_eq!(entry.kind, Kind::Other);
    }

    #[test]
    fn the_verb_and_target_come_from_the_call_not_its_raw_json() {
        let shell = classify("shell", r#"{"command":"echo hi"}"#);
        assert_eq!(
            (shell.verb.as_str(), shell.target.as_str()),
            ("shell", "echo hi")
        );
        let read = classify("read_file", r#"{"path":"src/lib.rs"}"#);
        assert_eq!(
            (read.verb.as_str(), read.target.as_str()),
            ("read", "src/lib.rs")
        );
        let edit = classify(
            "edit_file",
            r#"{"path":"a.rs","old_string":"x","new_string":"y"}"#,
        );
        assert_eq!((edit.verb.as_str(), edit.target.as_str()), ("edit", "a.rs"));
        let search = classify("grep", r#"{"pattern":"Instant::now","path":"engine"}"#);
        assert_eq!(search.target, "\"Instant::now\" in engine");
        let unknown = classify("weather", r#"{"city":"Oslo"}"#);
        assert_eq!(
            (unknown.verb.as_str(), unknown.target.as_str()),
            ("weather", "Oslo")
        );
        let plain = classify("shell", "echo hi");
        assert_eq!(plain.target, "echo hi");
        let empty = classify("shell", "");
        assert_eq!(empty.target, "");
    }

    #[test]
    fn a_finished_call_is_one_row_with_its_facts_beside_the_target() {
        let args = r#"{"path":"a/b.rs"}"#;
        let call = done("read_file", args, 0, "l1\nl2\nl3\n", 4);
        let lines = ledger_lines(&call, "read_file", args, 60, &theme());
        assert_eq!(lines.len(), 1);
        assert_eq!(text_of(&lines[0]), "  ✓ read    a/b.rs · 3 lines");
    }

    #[test]
    fn verbs_align_across_calls() {
        let read_args = r#"{"path":"x"}"#;
        let grep_args = r#"{"pattern":"y"}"#;
        let a = ledger_lines(
            &done("read_file", read_args, 0, "", 1),
            "read_file",
            read_args,
            50,
            &theme(),
        );
        let b = ledger_lines(
            &done("grep", grep_args, 0, "", 1),
            "grep",
            grep_args,
            50,
            &theme(),
        );
        let col = |l: &Line<'static>, needle: &str| text_of(l).find(needle).unwrap();
        assert_eq!(col(&a[0], "x"), col(&b[0], "\"y\""));
    }

    #[test]
    fn a_long_successful_shell_is_its_row_alone() {
        let out = (0..23)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let args = r#"{"command":"cargo test"}"#;
        let call = done("shell", args, 0, &out, 3100);
        let lines = ledger_lines(&call, "shell", args, 80, &theme());
        assert_eq!(lines.len(), 1);
        assert_eq!(
            text_of(&lines[0]),
            "  ✓ shell   cargo test · 23 lines · 3.1s"
        );
    }

    #[test]
    fn a_short_successful_shell_keeps_its_lines() {
        let args = r#"{"command":"echo hi"}"#;
        let call = done("shell", args, 0, "hi\n", 9);
        let texts: Vec<String> = ledger_lines(&call, "shell", args, 60, &theme())
            .iter()
            .map(text_of)
            .collect();
        assert_eq!(texts, ["  ✓ shell   echo hi", "      hi"]);
    }

    #[test]
    fn a_running_shell_shows_its_last_lines_with_nothing_beside_them() {
        let args = r#"{"command":"cargo test"}"#;
        let mut cell = ExecCell::new(ExecCall::tool("c1", "shell", args));
        let many = (0..10).map(|i| format!("out {i}\n")).collect::<String>();
        assert!(cell.append_output("c1", &many));
        let texts: Vec<String> = cell
            .display_lines(90, &theme())
            .iter()
            .map(text_of)
            .collect();
        assert_eq!(
            texts[0],
            "  ● shell   cargo test · last 4 of 10 lines · ctrl+o full output"
        );
        assert_eq!(texts.len(), 1 + TAIL_ROWS, "{texts:?}");
        assert_eq!(texts[1], "      out 6");
        assert_eq!(texts[4], "      out 9");
    }

    #[test]
    fn a_failure_opens_to_the_first_error() {
        let args = r#"{"command":"cargo test"}"#;
        let out = "Compiling x\nrunning 3 tests\ntest a ... ok\ntest b ... FAILED\n  left: 3\n  right: 2\nmore\n";
        let call = done("shell", args, 101, out, 4800);
        let texts: Vec<String> = ledger_lines(&call, "shell", args, 100, &theme())
            .iter()
            .map(text_of)
            .collect();
        assert_eq!(
            texts[0],
            "  ✗ shell   cargo test · exit 101 · 4.8s · first error of 7 lines · ctrl+o full output"
        );
        assert_eq!(texts[1], "      test b ... FAILED");
        assert_eq!(texts[2], "        left: 3");
        assert_eq!(texts[3], "        right: 2");
        assert_eq!(texts.len(), 4);
    }

    #[test]
    fn an_edit_shows_tinted_changed_rows_and_a_signed_count() {
        let args = r#"{"path":"src/a.rs","old_string":"let a = 1;","new_string":"let a = 2;"}"#;
        let call = done("edit_file", args, 0, "ok", 12);
        let lines = ledger_lines(&call, "edit_file", args, 70, &theme());
        assert_eq!(lines.len(), 3);
        assert!(
            text_of(&lines[0]).contains("src/a.rs · +1 −1"),
            "{:?}",
            text_of(&lines[0])
        );
        assert!(text_of(&lines[1]).contains("\u{2212} let a = 1;"));
        assert!(text_of(&lines[2]).contains("+ let a = 2;"));
        assert_eq!(display_width(&text_of(&lines[1])), 70);
    }

    #[test]
    fn a_unified_diff_edit_numbers_its_rows() {
        let diff = "@@ -41,2 +41,2 @@\n-    let d = Instant::now();\n+    let d = clock.now();\n     keep\n";
        let args = serde_json::json!({"path":"retry.rs","patch":diff}).to_string();
        let call = done("apply_patch", &args, 0, "ok", 5);
        let texts: Vec<String> = ledger_lines(&call, "apply_patch", &args, 80, &theme())
            .iter()
            .map(text_of)
            .collect();
        assert!(texts[1].contains("41 \u{2212}"), "{texts:?}");
        assert!(texts[2].contains("41 +"), "{texts:?}");
    }

    #[test]
    fn narrow_widths_shed_the_result_before_the_target() {
        let args = r#"{"command":"cargo test -p router retry"}"#;
        let call = done("shell", args, 0, "a\nb\nc\n", 3100);
        for width in [24u16, 30, 44] {
            let row = text_of(&ledger_lines(&call, "shell", args, width, &theme())[0]);
            assert!(
                display_width(&row) <= usize::from(width),
                "{width}: {row:?}"
            );
            assert!(row.contains("shell"), "{width}: {row:?}");
        }
    }

    #[test]
    fn hostile_arguments_cannot_inject_control_bytes() {
        let args = serde_json::json!({"command":"echo \u{1b}]0;pwned\u{7}"}).to_string();
        let call = done("shell", &args, 0, "\u{1b}[31mred\u{1b}[0m", 1);
        for line in ledger_lines(&call, "shell", &args, 60, &theme()) {
            let text = text_of(&line);
            assert!(
                !text.contains('\u{1b}') && !text.contains('\u{7}'),
                "{text:?}"
            );
        }
    }

    #[test]
    fn durations_use_the_ledger_format() {
        assert_eq!(ledger_time(Duration::from_millis(4)), "4ms");
        assert_eq!(ledger_time(Duration::from_millis(3100)), "3.1s");
        assert_eq!(ledger_time(Duration::from_secs(42)), "42s");
        assert_eq!(ledger_time(Duration::from_secs(63)), "1m 03s");
    }

    #[test]
    fn parallel_calls_sit_under_a_row_that_counts_them() {
        let mk = |n: &str, a: &str| {
            let call = done(n, a, 0, "", 4);
            ledger_lines(&call, n, a, 60, &theme())
        };
        let rows = bracket_parallel(
            vec![
                mk("read", r#"{"path":"a.rs"}"#),
                mk("read", r#"{"path":"b.rs"}"#),
                mk("search", r#"{"pattern":"x"}"#),
            ],
            &theme(),
        );
        let t: Vec<String> = rows.iter().map(text_of).collect();
        assert_eq!(t.len(), 4, "{t:?}");
        assert_eq!(t[0], "  ✓ 3 ran in parallel");
        assert!(t[1].starts_with("      ✓ read"), "{t:?}");
        assert!(t[3].starts_with("      ✓ search"), "{t:?}");
    }
}
