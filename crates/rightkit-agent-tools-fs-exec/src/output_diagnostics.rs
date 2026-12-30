//! Shortened command output that says what it leaves out (`output_diag`). Pure: no I/O.
//!
//! What is shown fits the engine's inline limit for one result, so the engine never cuts it a second
//! time. In order of what is given up first: the progress lines of a known command, then the middle
//! of the output. Out of the middle come back the lines that look like an error, a panic or a
//! warning, with their line numbers, and a test run keeps the name of every failing test with its
//! message on one line. Line numbers and counts are those of the stored full output.

use crate::output_compaction::{apply_command_rule, progress_noise, rewrites_output};
use std::borrow::Cow;
use std::collections::HashSet;

/// Dropping fewer progress bytes than this costs more in the note than it saves.
const WORTH_DROPPING: usize = 250;
/// Bytes kept free for the lines that come back out of the omitted middle.
const DIAGNOSTIC_ROOM: usize = 1_100;
/// Lines that come back: a flood of warnings cannot push the errors out.
const MAX_ERRORS: usize = 8;
const MAX_WARNINGS: usize = 4;
/// Longest line shown in a shortened output, in bytes.
const MAX_LINE: usize = 600;
/// Longest line that comes back out of the middle, in bytes.
const MAX_DIAGNOSTIC: usize = 240;
/// Bytes one failing test may take when there is room for all of them.
const MAX_FAILURE: usize = 400;
/// What a failing-test list leaves for everything else in the output.
const BESIDE_FAILURES: usize = 700;

/// `CODERIGHT_SHELL_OUTPUT_FILTER=1`, for a measurement: a test or build command has its passing and
/// progress lines dropped even when its output is under the ceiling.
fn trial_filter() -> bool {
    static FILTER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FILTER.get_or_init(|| {
        std::env::var("CODERIGHT_SHELL_OUTPUT_FILTER").is_ok_and(|v| v.trim() == "1")
    })
}

/// Most bytes of one command's output shown at once. Under it the output is returned whole; over
/// it the start, the end and the lines that look like a problem are kept and the rest is left out.
/// Measured 29 December 2026 (`ooga/push/DECISIONS.md`): 3,400 and 10,000 made the model fetch a
/// diff in pieces; 50,000, 80,000 and 100,000 could not be told apart; no ceiling let one 960 KB
/// result into the request.
const CEILING: usize = 50_000;

/// The ceiling in force: `CEILING`, or `CODERIGHT_SHELL_OUTPUT_ROOM` bytes for a measurement
/// (`0` for none).
fn ceiling() -> usize {
    static ROOM_SET: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *ROOM_SET.get_or_init(|| {
        let set = std::env::var("CODERIGHT_SHELL_OUTPUT_ROOM").ok();
        match set.and_then(|value| value.trim().parse::<usize>().ok()) {
            Some(0) => usize::MAX / 4,
            Some(bytes) => bytes,
            None => CEILING,
        }
    })
}

/// What the model is shown of one command's output.
#[derive(Debug, PartialEq, Eq)]
pub struct View {
    pub text: String,
    /// Lines of the full output that `text` does not show whole.
    pub omitted: usize,
    pub total: usize,
    /// Every omitted line is build progress or a passing test.
    pub only_progress: bool,
}

/// The view of `full`. `git status` and `git log` run alone are shown in their short form.
pub fn view(full: &str, success: bool, command: &str) -> Option<View> {
    view_with(full, success, command, ceiling(), trial_filter())
}

/// [`view`] with `room_all` bytes of room; with `filter`, a test or build command loses its
/// passing and progress lines even when its output fits.
fn view_with(
    full: &str,
    success: bool,
    command: &str,
    room_all: usize,
    filter: bool,
) -> Option<View> {
    let rewritten;
    let full = if rewrites_output(command) {
        rewritten = apply_command_rule(full, command);
        rewritten.as_str()
    } else {
        full
    };
    let lines: Vec<&str> = full.lines().collect();
    let total = lines.len();
    if full.len() <= room_all && !(filter && progress_noise(command).is_some()) {
        return Some(View {
            text: full.to_string(),
            omitted: 0,
            total,
            only_progress: false,
        });
    }
    let noise = progress_noise(command);
    let test_run = noise.is_some() && lines.iter().any(|line| line.starts_with("test result: "));
    let is_noise = |line: &str| {
        !line.contains("FAILED")
            && !line.contains("panicked")
            && (noise.is_some_and(|noise| noise(line)) || test_run && test_run_noise(line))
    };
    let dropped: usize = lines
        .iter()
        .filter(|line| is_noise(line))
        .map(|line| line.len() + 1)
        .sum();
    let drop_noise = dropped >= WORTH_DROPPING;
    let mut kept: Vec<(usize, &str)> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !(drop_noise && is_noise(line)))
        .map(|(index, line)| (index, final_state(line)))
        .collect();

    let mut text = String::new();
    if test_run && drop_noise {
        kept = passing_summaries(kept, &mut text);
    }
    if size(&kept) + text.len() <= room_all {
        for (_, line) in &kept {
            text.push_str(&short_test_result(line));
            text.push('\n');
        }
        if !full.ends_with('\n') {
            text.pop();
        }
        return Some(View {
            omitted: total - kept.len(),
            only_progress: total > kept.len(),
            text,
            total,
        });
    }

    let (failures, represented) = failing_tests(&kept);
    if !failures.is_empty() {
        kept.retain(|(index, _)| !represented.contains(index));
        let beside = size(&kept).min(BESIDE_FAILURES);
        let room = room_all.saturating_sub(text.len() + beside);
        text.push_str(&failure_list(&failures, room));
    }
    let room = room_all.saturating_sub(text.len());
    let shown = ends_and_diagnostics(&kept, room, success, &mut text);
    Some(View {
        text,
        omitted: total - shown,
        total,
        only_progress: false,
    })
}

/// The last non-empty state of a line a progress bar redrew with `\r`.
fn final_state(line: &str) -> &str {
    let line = line.trim_end_matches('\r');
    line.rsplit('\r')
        .find(|state| !state.is_empty())
        .unwrap_or("")
}

fn size(lines: &[(usize, &str)]) -> usize {
    lines.iter().map(|(_, line)| line.len() + 1).sum()
}

/// What a cargo test run prints besides its results. The binaries' names are among it; the closing
/// `error: test failed, to rerun pass ..` names the one that failed.
fn test_run_noise(line: &str) -> bool {
    let t = line.trim();
    t.is_empty()
        || t == "[stderr]"
        || t.starts_with("Running ")
        || t.starts_with("Doc-tests ")
        || t.starts_with("Finished ")
        || (t.starts_with("running ") && (t.ends_with(" tests") || t.ends_with(" test")))
        || (t.starts_with("test ") && t.contains(" ... ignored"))
        || (t.starts_with("test result: ok. 0 passed; 0 failed;") && t.contains(" 0 ignored;"))
}

/// Several passing `test result:` lines as one sum in `text`; the rest is returned.
fn passing_summaries<'a>(kept: Vec<(usize, &'a str)>, text: &mut String) -> Vec<(usize, &'a str)> {
    let is_passing = |line: &str| line.starts_with("test result: ok.");
    let passing: Vec<&str> = kept
        .iter()
        .map(|(_, line)| *line)
        .filter(|line| is_passing(line))
        .collect();
    if passing.len() < 3 {
        return kept;
    }
    let sum = |what: &str| -> u64 {
        passing
            .iter()
            .filter_map(|line| line.split(['.', ';']).find_map(|part| counted(part, what)))
            .sum()
    };
    text.push_str(&format!(
        "test result: ok in {} test binaries. {} passed; 0 failed; {} ignored\n",
        passing.len(),
        sum("passed"),
        sum("ignored")
    ));
    kept.into_iter()
        .filter(|(_, line)| !is_passing(line))
        .collect()
}

/// `12` for ` 12 passed` and `passed`.
fn counted(part: &str, what: &str) -> Option<u64> {
    let (number, word) = part.trim().split_once(' ')?;
    (word == what).then(|| number.parse().ok())?
}

/// A `test result:` line without its zero counts, except the zero failures.
fn short_test_result(line: &str) -> Cow<'_, str> {
    if !line.starts_with("test result: ") {
        return Cow::Borrowed(line);
    }
    Cow::Owned(
        line.split("; ")
            .filter(|part| !matches!(*part, "0 ignored" | "0 measured" | "0 filtered out"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

#[derive(Debug, PartialEq, Eq)]
struct Failure {
    name: String,
    message: String,
}

/// Every failing test in `lines` and the lines (by number) that its one line stands for. Knows the
/// output of cargo and nextest, of pytest's short summary and of go.
fn failing_tests(lines: &[(usize, &str)]) -> (Vec<Failure>, HashSet<usize>) {
    let mut failures: Vec<Failure> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut represented = HashSet::new();
    let mut at = 0;
    while at < lines.len() {
        let (number, line) = lines[at];
        if let Some(name) = section_of(line) {
            let end = lines[at + 1..]
                .iter()
                .position(|(_, line)| section_of(line).is_some() || *line == "failures:")
                .map_or(lines.len(), |offset| at + 1 + offset);
            represented.extend(lines[at..end].iter().map(|(number, _)| *number));
            let body: Vec<&str> = lines[at + 1..end].iter().map(|(_, line)| *line).collect();
            let message = panic_message(&body);
            match failures.iter_mut().find(|failure| failure.name == name) {
                Some(failure) if failure.message.is_empty() => failure.message = message,
                // The same name in a second test binary is a second failure.
                _ => {
                    seen.insert(name.to_string());
                    failures.push(Failure {
                        name: name.to_string(),
                        message,
                    });
                }
            }
            at = end;
            continue;
        }
        if line == "failures:" {
            represented.insert(number);
            // The closing list: every name again, indented by four spaces.
            for (number, line) in &lines[at + 1..] {
                match line.strip_prefix("    ") {
                    Some(name) if !name.trim().is_empty() => {
                        represented.insert(*number);
                        if seen.insert(name.trim().to_string()) {
                            failures.push(Failure {
                                name: name.trim().to_string(),
                                message: String::new(),
                            });
                        }
                    }
                    _ if line.trim().is_empty() => {
                        represented.insert(*number);
                    }
                    _ => break,
                }
            }
        } else if let Some(name) = failed_cargo_test(line) {
            represented.insert(number);
            if seen.insert(name.to_string()) {
                failures.push(Failure {
                    name: name.to_string(),
                    message: String::new(),
                });
            }
        } else if let Some(rest) = line
            .strip_prefix("FAILED ")
            .or_else(|| line.strip_prefix("ERROR "))
            .filter(|rest| rest.contains(".py"))
        {
            represented.insert(number);
            let (name, message) = rest.split_once(" - ").unwrap_or((rest, ""));
            if seen.insert(name.to_string()) {
                failures.push(Failure {
                    name: name.to_string(),
                    message: message.to_string(),
                });
            }
        } else if let Some(rest) = line.trim_start().strip_prefix("--- FAIL: ") {
            represented.insert(number);
            let name = rest.split(" (").next().unwrap_or(rest).to_string();
            let details: Vec<(usize, &str)> = lines[at + 1..]
                .iter()
                .take_while(|(_, line)| {
                    line.starts_with([' ', '\t']) && !line.trim_start().starts_with("---")
                })
                .take(3)
                .copied()
                .collect();
            represented.extend(details.iter().map(|(number, _)| *number));
            if seen.insert(name.clone()) {
                failures.push(Failure {
                    name,
                    message: details
                        .iter()
                        .map(|(_, line)| line.trim())
                        .collect::<Vec<_>>()
                        .join(" | "),
                });
            }
        }
        at += 1;
    }
    (failures, represented)
}

/// The test in `---- name stdout ----`.
fn section_of(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("---- ")?.strip_suffix(" ----")?;
    rest.strip_suffix(" stdout")
        .or_else(|| rest.strip_suffix(" stderr"))
}

/// The test in `test name ... FAILED`.
fn failed_cargo_test(line: &str) -> Option<&str> {
    let name = line.strip_prefix("test ")?;
    let (name, rest) = name.split_once(" ... ")?;
    rest.starts_with("FAILED")
        .then(|| name.strip_suffix(" - should panic").unwrap_or(name))
}

/// The message of one failing test's captured output, on one line. Without a panic, its last lines.
fn panic_message(body: &[&str]) -> String {
    let Some(at) = body.iter().position(|line| line.contains(" panicked at ")) else {
        let filled: Vec<&str> = body
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty() && !line.starts_with("note: run with "))
            .collect();
        return filled[filled.len().saturating_sub(2)..].join(" | ");
    };
    let place = body[at]
        .split_once(" panicked at ")
        .map_or("", |(_, place)| place)
        .trim_end_matches(':');
    let message: Vec<&str> = body[at + 1..]
        .iter()
        .map(|line| line.trim())
        .take_while(|line| {
            !line.starts_with("note: run with ") && !line.starts_with("stack backtrace:")
        })
        .filter(|line| !line.is_empty())
        .take(5)
        .collect();
    // `left` and `right` say by themselves that two values were not equal.
    let compared = message.iter().any(|line| line.starts_with("left:"))
        && message.iter().any(|line| line.starts_with("right:"));
    let message: Vec<&str> = message
        .into_iter()
        .filter(|line| {
            !(compared && line.starts_with("assertion") && !line.contains("failed: ")
                || compared && line.ends_with("`(left == right)`"))
        })
        .collect();
    if message.is_empty() {
        format!("panicked at {place}")
    } else {
        format!("panicked at {place}: {}", message.join(" | "))
    }
}

/// One line for each failure within `room` bytes: every name first, then as much of each message as
/// an equal share allows. A share a short message leaves over goes to the longer ones.
fn failure_list(failures: &[Failure], room: usize) -> String {
    let full: Vec<String> = failures
        .iter()
        .map(|failure| {
            if failure.message.is_empty() {
                failure.name.clone()
            } else {
                format!("{} {}", failure.name, failure.message)
            }
        })
        .collect();
    let names: usize = failures.iter().map(|failure| failure.name.len() + 1).sum();
    let heading = format!("{} failing tests:\n", failures.len());
    let room = room.saturating_sub(heading.len() + 40);
    let mut text = heading;
    if names > room {
        let mut used = 0;
        let mut listed = 0;
        for failure in failures {
            if used + failure.name.len() + 1 > room {
                break;
            }
            used += failure.name.len() + 1;
            listed += 1;
            text.push_str(&failure.name);
            text.push('\n');
        }
        text.push_str(&format!(
            "[{} more failing tests not listed]\n",
            failures.len() - listed
        ));
        return text;
    }
    // The largest line length at which all of them fit. A name is never cut.
    let length_at = |cap: usize| -> usize {
        full.iter()
            .zip(failures)
            .map(|(line, failure)| line.len().min(cap.max(failure.name.len())) + 1)
            .sum()
    };
    let (mut low, mut high) = (0usize, MAX_FAILURE);
    while low < high {
        let middle = (low + high).div_ceil(2);
        if length_at(middle) <= room {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    for (line, failure) in full.iter().zip(failures) {
        // Less than a word of the message is no message.
        if low <= failure.name.len() + 8 {
            text.push_str(&failure.name);
        } else {
            text.push_str(&cut(line, low));
        }
        text.push('\n');
    }
    text
}

/// `line` in at most `bytes` bytes, its end replaced by `…` when it is cut.
fn cut(line: &str, bytes: usize) -> Cow<'_, str> {
    if line.len() <= bytes {
        return Cow::Borrowed(line);
    }
    let mut end = bytes.saturating_sub('…'.len_utf8());
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    Cow::Owned(format!("{}…", &line[..end]))
}

/// The first and the last lines of `kept` in `room` bytes, and between them what the omitted ones
/// say about errors and warnings. Returns how many lines are shown whole.
fn ends_and_diagnostics(
    kept: &[(usize, &str)],
    room: usize,
    success: bool,
    text: &mut String,
) -> usize {
    if size(kept) <= room {
        for (_, line) in kept {
            text.push_str(&short_test_result(line));
            text.push('\n');
        }
        return kept.len();
    }
    let whole = kept.iter().filter(|(_, line)| line.len() <= MAX_LINE);
    if kept
        .iter()
        .map(|(_, l)| l.len().min(MAX_LINE) + 1)
        .sum::<usize>()
        <= room
    {
        for (_, line) in kept {
            text.push_str(&cut(&short_test_result(line), MAX_LINE));
            text.push('\n');
        }
        return whole.count();
    }
    let ends = room.saturating_sub(DIAGNOSTIC_ROOM.min(room / 2) + 120);
    // An error clusters at the end of a failed command.
    let head_room = if success { ends * 3 / 5 } else { ends / 4 };
    let head = fitting(kept.iter(), head_room);
    let tail = fitting(kept[head..].iter().rev(), ends - head_room);
    let middle = &kept[head..kept.len() - tail];
    for (_, line) in &kept[..head] {
        text.push_str(&cut(line, MAX_LINE));
        text.push('\n');
    }
    if let (Some((first, _)), Some((last, _))) = (middle.first(), middle.last()) {
        text.push_str(&format!("[lines {}-{} omitted", first + 1, last + 1));
        let (back, found) = diagnostics(middle);
        if back.is_empty() {
            text.push_str("; none looks like an error or a warning]\n");
        } else {
            text.push_str(&format!(
                "; {found} different ones look like errors or warnings, {} shown by line number:]\n{}\n",
                back.len(),
                back.join("\n")
            ));
        }
    }
    for (_, line) in &kept[kept.len() - tail..] {
        text.push_str(&cut(&short_test_result(line), MAX_LINE));
        text.push('\n');
    }
    whole.count()
        - middle
            .iter()
            .filter(|(_, line)| line.len() <= MAX_LINE)
            .count()
}

/// How many of `lines`, each cut to [`MAX_LINE`], fit in `room` bytes.
fn fitting<'a>(lines: impl Iterator<Item = &'a (usize, &'a str)>, room: usize) -> usize {
    let mut used = 0usize;
    lines
        .take_while(|(_, line)| {
            used += line.len().min(MAX_LINE) + 1;
            used <= room
        })
        .count()
}

/// The lines of `omitted` that look like a problem, each different text once, as
/// `<line number>: <text>`, and how many there were.
fn diagnostics(omitted: &[(usize, &str)]) -> (Vec<String>, usize) {
    let mut seen: HashSet<&str> = HashSet::new();
    let (mut errors, mut warnings, mut used) = (0usize, 0usize, 0usize);
    let mut back = Vec::new();
    for (at, (index, line)) in omitted.iter().enumerate() {
        let Some(kind) = kind_of(line) else { continue };
        if !seen.insert(line.trim()) {
            continue;
        }
        let (count, limit) = match kind {
            Kind::Error => (&mut errors, MAX_ERRORS),
            Kind::Warning => (&mut warnings, MAX_WARNINGS),
        };
        if *count >= limit {
            continue;
        }
        let mut shown = format!("{}: {}", index + 1, line.trim());
        // rustc and clippy name the place on the next line.
        if let Some(place) = omitted
            .get(at + 1)
            .and_then(|(_, next)| next.trim_start().strip_prefix("--> "))
        {
            shown.push_str(" --> ");
            shown.push_str(place);
        }
        let shown = cut(&shown, MAX_DIAGNOSTIC).into_owned();
        if used + shown.len() + 1 > DIAGNOSTIC_ROOM {
            continue;
        }
        used += shown.len() + 1;
        *count += 1;
        back.push(shown);
    }
    (back, seen.len())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Error,
    Warning,
}

/// Whether a line reports a problem. A count of none (`0 errors`), a passing test and a file, a
/// module or a crate called `error` do not.
fn kind_of(line: &str) -> Option<Kind> {
    use std::sync::LazyLock;
    fn pattern(text: &str) -> regex::Regex {
        regex::Regex::new(text).expect("a constant pattern")
    }
    static NONE: LazyLock<regex::Regex> = LazyLock::new(|| {
        pattern(r"(?i)\b(?:0|no) (?:errors?|warnings?|failed|failures?|panics?)\b")
    });
    // The word itself, not a part of a path or an identifier (`src/error.rs`, `error_log`); or the
    // name of an exception, as Python and Java print it (`ValueError: ..`).
    static ERROR: LazyLock<regex::Regex> = LazyLock::new(|| {
        pattern(
            r"(?i)(?:^|[^a-z0-9_./-])(?:errors?|err!|fatal|failed|failures?|panic|panicked|exception|traceback|segmentation fault)(?:[^a-z0-9_.-]|\.(?:\s|$)|$)|(?-i:\b[A-Z]\w*(?:Error|Exception)\b *(?::|$))",
        )
    });
    static WARNING: LazyLock<regex::Regex> = LazyLock::new(|| {
        pattern(
            r"(?i)(?:^|[^a-z0-9_./-])(?:warnings?|warn)(?:[^a-z0-9_.-]|\.(?:\s|$)|$)|(?-i:\b\w+Warning\b *:)",
        )
    });
    if line.trim_end().ends_with(" ... ok") {
        return None;
    }
    let line = NONE.replace_all(line, "");
    if ERROR.is_match(&line) {
        Some(Kind::Error)
    } else if WARNING.is_match(&line) {
        Some(Kind::Warning)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shortening rules, tried at a room small enough for short samples.
    fn view(full: &str, success: bool, command: &str) -> Option<View> {
        if full.len() <= 3_400 && progress_noise(command).is_none() {
            return view_with(full, success, command, ceiling(), false);
        }
        view_with(full, success, command, 3_400, true)
    }

    #[test]
    fn output_under_the_ceiling_is_whole_whatever_the_command() {
        let diff = "+ a changed line of a diff\n".repeat(700);
        for command in [
            "git diff",
            "git diff; : 7",
            "cat a.rs",
            "./tool --dump",
            "git status --short; git diff",
            "git log -1 --oneline && git diff",
        ] {
            let shown = super::view(&diff, true, command).unwrap();
            assert_eq!(
                (shown.text.as_str(), shown.omitted),
                (diff.as_str(), 0),
                "{command}"
            );
        }
    }

    #[test]
    fn git_log_alone_is_not_cut_by_lines() {
        let log: String = (0..300)
            .map(|n| format!("commit {n:040x}\nDate:   Tue Dec 29 2026\n\n    subject {n}\n\n"))
            .collect();
        let shown = super::view(&log, true, "git log -300").unwrap();
        assert_eq!(shown.omitted, 0);
        assert!(shown.text.len() <= log.len() && !shown.text.contains("elided"));
        assert!(shown.text.contains("subject 0") && shown.text.contains("subject 150"));
    }

    #[test]
    fn output_over_the_ceiling_keeps_its_ends_in_the_ceiling() {
        let big = (0..40_000)
            .map(|n| format!("line {n}\n"))
            .collect::<String>();
        let shown = super::view(&big, true, "./tool --dump").unwrap();
        assert!(shown.text.len() <= CEILING && shown.omitted > 0);
        assert!(shown.text.starts_with("line 0\n") && shown.text.contains("line 39999"));
    }

    fn passing_run(tests: usize) -> String {
        let mut raw = String::from("   Compiling a v0.1.0 (/w/a)\n    Finished `test` profile [unoptimized + debuginfo] target(s) in 5.02s\n     Running unittests src/lib.rs (target/debug/deps/a-1)\n\n");
        raw.push_str(&format!("running {tests} tests\n"));
        for n in 0..tests {
            raw.push_str(&format!("test tests::case_{n} ... ok\n"));
        }
        raw.push_str(&format!("\ntest result: ok. {tests} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.44s\n\n"));
        raw
    }

    #[test]
    fn a_passing_test_run_is_its_result() {
        let raw = passing_run(149);
        let view = view(&raw, true, "cargo test --offline").unwrap();
        assert_eq!(
            view.text,
            "test result: ok. 149 passed; 0 failed; finished in 0.44s\n"
        );
        assert_eq!(view.total, raw.lines().count());
        assert_eq!(view.omitted, view.total - 1);
        assert!(view.only_progress);
    }

    #[test]
    fn a_short_output_is_shown_as_it_is() {
        let raw = "   Compiling a v0.1.0\n    Finished `dev` profile in 1s";
        let view = view(raw, true, "cargo build").unwrap();
        assert_eq!(view.text, raw);
        assert_eq!(view.omitted, 0);
    }

    #[test]
    fn what_a_passing_test_prints_is_not_taken_for_progress() {
        let raw = passing_run(80).replace("test tests::case_7 ... ok", "measured 12 ms");
        let view = view(&raw, true, "cargo test -- --nocapture").unwrap();
        assert!(view.text.contains("measured 12 ms"), "{}", view.text);
    }

    #[test]
    fn many_passing_binaries_become_one_sum() {
        let raw = passing_run(20).repeat(4);
        let view = view(&raw, true, "cargo test --workspace").unwrap();
        assert_eq!(
            view.text,
            "test result: ok in 4 test binaries. 80 passed; 0 failed; 0 ignored\n"
        );
        assert_eq!(view.omitted, view.total);
    }

    #[test]
    fn every_failing_test_keeps_its_name_and_its_panic() {
        let mut raw = String::from("running 60 tests\n");
        for n in 0..25 {
            raw.push_str(&format!("test hir::tests::case_{n} ... FAILED\n"));
        }
        raw.push_str("\nfailures:\n\n");
        for n in 0..25 {
            raw.push_str(&format!("---- hir::tests::case_{n} stdout ----\n\nthread 'hir::tests::case_{n}' (10{n}) panicked at src/hir.rs:{n}:9:\nassertion `left == right` failed\n  left: {}\n right: [{n}]\n\n", "x".repeat(400)));
        }
        raw.push_str("\nfailures:\n");
        for n in 0..25 {
            raw.push_str(&format!("    hir::tests::case_{n}\n"));
        }
        raw.push_str("\ntest result: FAILED. 35 passed; 25 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.45s\n\nerror: test failed, to rerun pass `--lib`\n");
        let view = view(&raw, false, "cargo test").unwrap();
        assert!(view.text.len() <= 3_400, "{}", view.text.len());
        for n in 0..25 {
            let line = format!("hir::tests::case_{n} panicked at src/hir.rs:{n}:9: left: x");
            assert!(view.text.contains(&line), "{line}\n{}", view.text);
        }
        assert!(view.text.starts_with("25 failing tests:\n"));
        assert!(view.text.contains("35 passed; 25 failed"));
        assert!(view.text.contains("error: test failed"));
    }

    #[test]
    fn more_failing_names_than_fit_are_counted() {
        let raw: String = (0..400)
            .map(|n| format!("test module::a_long_test_name_number_{n} ... FAILED\n"))
            .collect();
        let view = view(&raw, false, "cargo test").unwrap();
        let listed = view.text.matches("a_long_test_name").count();
        assert!(view.text.starts_with("400 failing tests:"));
        assert!(
            view.text
                .contains(&format!("[{} more failing tests not listed]", 400 - listed)),
            "{}",
            view.text
        );
    }

    #[test]
    fn pytest_and_go_failures_are_read() {
        let lines: Vec<(usize, &str)> = [
            "FAILED tests/test_a.py::test_one - assert 1 == 2",
            "--- FAIL: TestTwo (0.00s)",
            "    a_test.go:7: want 1, got 2",
            "FAIL",
        ]
        .into_iter()
        .enumerate()
        .collect();
        let (failures, represented) = failing_tests(&lines);
        assert_eq!(failures.len(), 2);
        assert_eq!(failures[0].name, "tests/test_a.py::test_one");
        assert_eq!(failures[0].message, "assert 1 == 2");
        assert_eq!(failures[1].name, "TestTwo");
        assert_eq!(failures[1].message, "a_test.go:7: want 1, got 2");
        assert_eq!(represented.len(), 3);
    }

    #[test]
    fn an_error_in_the_middle_comes_back_with_its_line_number() {
        let mut lines: Vec<String> = (0..4000).map(|n| format!("step {n} fine")).collect();
        lines[2000] = "warning: old flag".into();
        lines[2001] = "error: link step skipped".into();
        for success in [true, false] {
            let view = view(&lines.join("\n"), success, "make").unwrap();
            assert!(view.text.contains("2001: warning: old flag"));
            assert!(view.text.contains("2002: error: link step skipped"));
            assert!(view.text.contains("2 different ones"));
            assert!(view.text.len() <= 3_400);
            let whole = view.text.lines().filter(|l| l.starts_with("step ")).count();
            assert_eq!(view.omitted, 4000 - whole);
        }
    }

    #[test]
    fn an_omitted_middle_without_a_problem_says_so() {
        let raw: String = (0..4000).map(|n| format!("./src/error/{n}.rs\n")).collect();
        let view = view(&raw, true, "find .").unwrap();
        assert!(
            view.text.contains("none looks like an error or a warning"),
            "{}",
            view.text
        );
    }

    #[test]
    fn a_warning_flood_cannot_push_an_error_out() {
        let mut lines: Vec<String> = (0..3000).map(|n| format!("warning: unused {n}")).collect();
        lines[2000] = "error[E0308]: mismatched types".into();
        lines[2001] = "   --> src/a.rs:4:5".into();
        let view = view(&lines.join("\n"), true, "make").unwrap();
        assert!(
            view.text
                .contains("2001: error[E0308]: mismatched types --> src/a.rs:4:5"),
            "{}",
            view.text
        );
    }

    #[test]
    fn one_huge_line_is_cut_and_counted() {
        let view = view(&"é".repeat(50_000), true, "cat x").unwrap();
        assert!(view.text.len() <= MAX_LINE + 1);
        assert!(view.text.contains('…'));
        assert_eq!((view.omitted, view.total), (1, 1));
    }

    #[test]
    fn words_that_only_contain_error_are_not_problems() {
        for fine in [
            "test tests::error ... ok",
            "0 errors, no warnings",
            "src/error.rs",
            "error-chain v0.12",
            "error_log = x",
        ] {
            assert_eq!(kind_of(fine), None, "{fine}");
        }
        for bad in [
            "error: x",
            "ValueError: y",
            "thread 'a' panicked at b",
            "FAILED (errors=1)",
        ] {
            assert_eq!(kind_of(bad), Some(Kind::Error), "{bad}");
        }
        assert_eq!(kind_of("DeprecationWarning: z"), Some(Kind::Warning));
    }
}
