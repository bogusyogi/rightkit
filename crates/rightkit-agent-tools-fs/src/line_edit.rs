//! The line-addressed form of `edit_file` (`harness_options::line_edit`): replace, delete or insert
//! whole lines of the file version named by `tag`, without sending the old text back.

use crate::context::ToolContext;
use crate::edit_helpers::{split_line_endings, LineEnding};
use crate::file_service::ExpectedPreimage;
use crate::read_file::{format_read_line, version_tag};
use crate::tool_trait::{ToolResult, WorkspaceMutation, WorkspaceMutationKind};
use rightkit_agent_engine_history::unified_diff;
use rightkit_agent_policy::PermissionDecision;
use serde_json::Value;

/// Lines shown on each side of the addressed ones when a tag is stale.
const CONTEXT_LINES: usize = 2;
/// Most lines shown when a tag is stale.
const MAX_SHOWN_LINES: usize = 40;
/// `read_file` cuts a longer line, so it never counts as seen.
const MAX_SHOWN_LINE_CHARS: usize = 2_000;

/// Whether a call names lines instead of an `old_string`.
pub fn is_line_form(args: &Value) -> bool {
    !args["start_line"].is_null()
        || !args["end_line"].is_null()
        || (!args["tag"].is_null() && args["old_string"].as_str().is_none_or(str::is_empty))
}

#[derive(Debug, PartialEq, Eq)]
struct LineEdit<'a> {
    tag: &'a str,
    /// 1-based, inclusive. `end == start - 1` inserts before `start`.
    start: usize,
    end: usize,
    new_text: &'a str,
}

fn line_number(value: &Value) -> Option<usize> {
    let number: u32 = match value {
        Value::String(text) => text.trim().parse().ok()?,
        _ => value.as_u64()?.try_into().ok()?,
    };
    Some(number as usize)
}

impl<'a> LineEdit<'a> {
    fn parse(args: &'a Value) -> Result<Self, String> {
        if args["old_string"]
            .as_str()
            .is_some_and(|old| !old.is_empty())
        {
            return Err(
                "Give either old_string, or tag with start_line and end_line, not both."
                    .to_string(),
            );
        }
        if args["replace_all"].as_bool().unwrap_or(false) {
            return Err(
                "replace_all goes with old_string; a line edit changes the named lines only."
                    .to_string(),
            );
        }
        let tag = args["tag"]
            .as_str()
            .map(|tag| {
                let tag = tag.trim();
                tag.strip_prefix("tag ").unwrap_or(tag).trim_matches('#')
            })
            .filter(|tag| !tag.is_empty())
            .ok_or("Missing required argument: tag (the file's version, from read_file)")?;
        let start = line_number(&args["start_line"])
            .filter(|start| *start > 0)
            .ok_or("start_line must be a line number, 1 or more")?;
        let end = if args["end_line"].is_null() {
            start
        } else {
            line_number(&args["end_line"]).ok_or("end_line must be a line number")?
        };
        if end + 1 < start {
            return Err(format!(
                "end_line {end} is before start_line {start}. To insert before line {start}, set end_line to {}.",
                start - 1
            ));
        }
        let new_text = args["new_string"]
            .as_str()
            .ok_or("Missing required argument: new_string ('' deletes the lines)")?;
        Ok(Self {
            tag,
            start,
            end,
            new_text,
        })
    }

    fn inserts(&self) -> bool {
        self.end < self.start
    }
}

/// `content` with lines `start..=end` replaced by `new_text`, and how many lines took their place.
/// Every other byte keeps its value: the byte-order mark, each line's own ending, and a missing
/// newline at the end of the file.
fn splice(content: &str, edit: &LineEdit<'_>) -> Result<(String, usize), String> {
    let (mark, body) = match content.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", content),
    };
    let lines = split_line_endings(body);
    if edit.end > lines.len() || edit.start > lines.len() + 1 {
        return Err(format!(
            "lines {}-{} are outside the file, which has {} line(s)",
            edit.start,
            edit.end,
            lines.len()
        ));
    }
    let new_text = edit
        .new_text
        .strip_prefix('\u{feff}')
        .unwrap_or(edit.new_text)
        .replace("\r\n", "\n");
    let inserted: Vec<&str> = if new_text.is_empty() {
        Vec::new()
    } else {
        new_text
            .strip_suffix('\n')
            .unwrap_or(&new_text)
            .split('\n')
            .collect()
    };
    if inserted.is_empty() && edit.inserts() {
        return Err("new_string is empty, so there is nothing to insert".to_string());
    }

    let first = edit.start - 1;
    let replaced = &lines[first..edit.end];
    let ending = replaced
        .iter()
        .chain(lines[..first].iter().rev())
        .chain(&lines[edit.end..])
        .find_map(|(_, ending)| *ending)
        .unwrap_or(LineEnding::Lf);
    let mut out: Vec<(&str, LineEnding)> = Vec::with_capacity(lines.len() + inserted.len());
    for (text, own) in &lines[..first] {
        out.push((*text, own.unwrap_or(ending)));
    }
    for (index, text) in inserted.iter().enumerate() {
        let own = replaced.get(index).and_then(|(_, own)| *own);
        out.push((*text, own.unwrap_or(ending)));
    }
    for (text, own) in &lines[edit.end..] {
        out.push((*text, own.unwrap_or(ending)));
    }

    let unterminated = lines.last().is_some_and(|(_, own)| own.is_none());
    let last = out.len();
    let mut updated = String::with_capacity(content.len() + new_text.len() + 2);
    updated.push_str(mark);
    for (index, (text, ending)) in out.iter().enumerate() {
        updated.push_str(text);
        if !(unterminated && index + 1 == last) {
            updated.push_str(ending.as_str());
        }
    }
    Ok((updated, inserted.len()))
}

/// What a refused `old_string` edit says when the file is no longer as the session read it: the
/// lines as they are now, with the tag a line edit needs. `None` when the text is not there once.
pub fn changed_since_read(
    ctx: &ToolContext,
    path: &std::path::Path,
    old_string: &str,
) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let at = content
        .find(old_string)
        .filter(|_| !old_string.is_empty())?;
    if content.matches(old_string).count() > 1 {
        return None;
    }
    let start = content[..at].matches('\n').count() + 1;
    let end = start + old_string.trim_end_matches('\n').matches('\n').count();
    let digest = rightkit_crypto::sha256(content.as_bytes());
    let (shown, (from, to)) = current_lines(&content, start, end);
    ctx.file_service.record_seen_lines(path, digest, from, to);
    Some(format!(
        "'{}' changed after you read it (a command or another program wrote it). Nothing was changed. Current lines, at tag {}; edit them by tag, start_line and end_line:\n{shown}",
        path.display(),
        version_tag(&digest)
    ))
}

/// The lines around `start..=end` as `read_file` prints them, with the 0-based half-open range of
/// those shown whole.
fn current_lines(content: &str, start: usize, end: usize) -> (String, (usize, usize)) {
    let lines = split_line_endings(content);
    let from = start
        .saturating_sub(1 + CONTEXT_LINES)
        .min(lines.len().saturating_sub(1));
    let to = end
        .max(start)
        .saturating_add(CONTEXT_LINES)
        .min(from + MAX_SHOWN_LINES)
        .min(lines.len());
    let mut shown = Vec::new();
    let mut whole_to = from;
    for (index, (text, _)) in lines.iter().enumerate().take(to).skip(from) {
        if text.chars().count() > MAX_SHOWN_LINE_CHARS {
            break;
        }
        shown.push(format_read_line(index + 1, text));
        whole_to = index + 1;
    }
    (shown.join("\n"), (from, whole_to))
}

pub async fn execute(args: &Value, ctx: &ToolContext) -> ToolResult {
    let Some(path_str) = args["path"].as_str() else {
        return ToolResult::error("Missing required argument: path");
    };
    let mut edit = match LineEdit::parse(args) {
        Ok(edit) => edit,
        Err(error) => return ToolResult::error(error),
    };
    let (path, verdict) = match crate::edit_file::authorize_edit(path_str, ctx) {
        Ok(authorized) => authorized,
        Err(refusal) => return *refusal,
    };
    if verdict.decision == PermissionDecision::Ask {
        return ToolResult::error(format!(
            "Tool requires approval before proceeding: {} (policy: {})",
            verdict.reason, verdict.policy_source
        ));
    }
    if path.is_dir() {
        return ToolResult::error(format!("'{}' is a directory, not a file.", path.display()));
    }
    if let Some(refusal) = crate::edit_helpers::oversize_file_refusal(&path) {
        return ToolResult::error(refusal);
    }

    // The revision is taken before the content is read, so a change in between is refused by the
    // write.
    let observed = match ctx.file_service.observe_preimage(&path) {
        Ok(ExpectedPreimage::Revision(revision)) => revision,
        Ok(ExpectedPreimage::Missing) => {
            return ToolResult::error(format!(
                "Cannot read '{}': no such file (use write_file to create a new file)",
                path.display()
            ))
        }
        Err(error) => return ToolResult::error(error.to_string()),
    };
    let content = match ctx.file_service.read_approved_text(&path) {
        Ok(content) => content,
        Err(error) => {
            return ToolResult::error(format!("Cannot read '{}': {error}", path.display()))
        }
    };
    let current_tag = version_tag(&observed.content_digest);
    // Two edits sent together name the same version; the first moved the lines of the second.
    let asked = (edit.start, edit.end);
    let moved = (edit.tag != current_tag)
        .then(|| {
            ctx.file_service
                .moved_lines(&path, edit.tag, &current_tag, asked)
        })
        .flatten();
    if let Some((start, end)) = moved {
        (edit.start, edit.end) = (start, end);
    } else if edit.tag != current_tag {
        let (shown, (from, to)) = current_lines(&content, edit.start, edit.end);
        ctx.file_service
            .record_seen_lines(&path, observed.content_digest, from, to);
        return ToolResult::error(format!(
            "Stale tag {}: '{path_str}' is now at tag {current_tag}, {} line(s). Nothing was changed. Current lines:\n{shown}",
            edit.tag,
            split_line_endings(&content).len()
        ));
    }

    let (updated, count) = match splice(&content, &edit) {
        Ok(spliced) => spliced,
        Err(error) => {
            return ToolResult::error(format!("'{path_str}': {error}. Nothing was changed."))
        }
    };
    let (first, last) = (edit.start - 1, edit.end);
    let total = split_line_endings(&content).len();
    let seen = |start: usize, end: usize| {
        ctx.file_service
            .has_seen_lines(&path, &observed.content_digest, start, end)
    };
    // An insertion replaces nothing: a line it lands next to must have been read.
    let known = if edit.inserts() {
        total == 0
            || (first > 0 && seen(first - 1, first))
            || (first < total && seen(first, first + 1))
    } else {
        seen(first, last)
    };
    if !known {
        return ToolResult::error(format!(
            "Lines {}-{} of '{path_str}' were not all read in this session. Nothing was changed. Read them first: read_file with offset {} and limit {}.",
            edit.start,
            edit.end.max(edit.start),
            edit.start.saturating_sub(1).max(1),
            (edit.end + 2).saturating_sub(edit.start).max(2)
        ));
    }
    if updated == content {
        return ToolResult::error(format!(
            "Lines {}-{} of '{path_str}' already hold that text: nothing to change.",
            edit.start, edit.end
        ));
    }

    // The receipt is stored before the file is touched, as in the other edit form.
    let receipt_id = match crate::effect_receipt_store::begin_effect(
        &ctx.session_id,
        vec![path.clone()],
        "edit_file begun",
    )
    .await
    {
        Ok(id) => id,
        Err(error) => {
            return ToolResult::error(format!(
                "'{}' was not changed: its effect receipt could not be stored first ({error}).",
                path.display()
            ))
        }
    };
    if let Err(error) =
        ctx.file_service
            .write_line_edit(&path, &observed, content.as_bytes(), updated.as_bytes())
    {
        crate::effect_receipt_store::finish_effect(
            &ctx.session_id,
            receipt_id,
            format!("edit_file failed: {error}"),
            crate::effect_receipt_store::EffectResult::Error(error.to_string()),
        )
        .await;
        return ToolResult::error(format!("Failed to write '{}': {error}", path.display()));
    }

    let new_tag = version_tag(&rightkit_crypto::sha256(updated.as_bytes()));
    ctx.file_service.note_line_move(
        &path,
        crate::file_service::LineMove {
            before: current_tag,
            after: new_tag.clone(),
            start: edit.start,
            end: edit.end,
            count,
        },
    );
    let what = match (edit.inserts(), count) {
        (true, _) => format!("inserted lines {}-{}", edit.start, first + count),
        (false, 0) => format!("deleted lines {}-{}", edit.start, edit.end),
        (false, _) => format!(
            "replaced lines {}-{}, now {}-{}",
            edit.start,
            edit.end,
            edit.start,
            first + count
        ),
    };
    let mut message =
        format!("Edited '{path_str}': {what}. New tag {new_tag}. Effect receipt {receipt_id}.");
    if moved.is_some_and(|now| now != asked) {
        message.push_str(" Line numbers are of the file as it is now, after your earlier edit.");
    }
    crate::test_change_flag::annotate(&mut message, &path, Some(&content), Some(&updated));
    crate::effect_receipt_store::finish_effect(
        &ctx.session_id,
        receipt_id,
        unified_diff(&content, &updated, path_str),
        crate::effect_receipt_store::EffectResult::Success,
    )
    .await;
    crate::lsp_notify::document_mutated(&ctx.workspace_root, &path).await;
    let mutation = WorkspaceMutation {
        path,
        kind: WorkspaceMutationKind::Modified,
        previous_content: Some(content),
    };
    ToolResult::ok(message).with_mutations(vec![mutation])
}

/// The diff an approval card shows, or `None` when the call would be refused as it stands.
pub fn preview(args: &Value, ctx: &ToolContext) -> Option<String> {
    let path_str = args["path"].as_str()?;
    let edit = LineEdit::parse(args).ok()?;
    let path = crate::read_file::resolve_in_workspace(path_str, &ctx.workspace_root).ok()?;
    crate::read_file::enforce_path_deny(ctx, &path, crate::read_file::PathAccess::Read).ok()?;
    let content = std::fs::read_to_string(&path).ok()?;
    if edit.tag != version_tag(&rightkit_crypto::sha256(content.as_bytes())) {
        return None;
    }
    let (updated, _) = splice(&content, &edit).ok()?;
    let diff = unified_diff(&content, &updated, path_str);
    (!diff.is_empty()).then_some(diff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit_file::EditFileTool;
    use crate::harness_options::test_switches::force;
    use crate::read_file::ReadFileTool;
    use crate::tool_trait::Tool;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use serde_json::json;
    use std::path::Path;
    use tempfile::tempdir;

    const SWITCHES: &[&str] = &["line_edit", "read_plain"];

    fn ctx(root: &Path) -> ToolContext {
        ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted)
    }

    fn change(content: &str, start: usize, end: usize, new_text: &str) -> String {
        let edit = LineEdit {
            tag: "t",
            start,
            end,
            new_text,
        };
        splice(content, &edit).unwrap().0
    }

    async fn read(ctx: &ToolContext, args: Value) -> String {
        let result = ReadFileTool.execute(args, ctx).await;
        assert!(!result.is_error, "{}", result.content);
        let header = result.content.lines().next().unwrap();
        header.strip_prefix("tag ").unwrap().to_string()
    }

    fn new_tag(result: &ToolResult) -> String {
        let (_, rest) = result.content.split_once("New tag ").unwrap();
        rest.split('.').next().unwrap().to_string()
    }

    #[tokio::test]
    async fn two_edits_of_one_version_both_land_unless_they_meet() {
        let _on = force(SWITCHES);
        let dir = tempdir().unwrap();
        let ctx = ctx(dir.path());
        std::fs::write(dir.path().join("a.txt"), "1\n2\n3\n4\n5\n6\n").unwrap();
        let tag = read(&ctx, json!({"path": "a.txt"})).await;
        let edit = |start: usize, end: usize, text: &str| json!({"path": "a.txt", "tag": tag.clone(), "start_line": start, "end_line": end, "new_string": text});
        for args in [
            edit(2, 2, "two\nand more"),
            edit(5, 5, "five"),
            edit(1, 1, ""),
        ] {
            let result = EditFileTool.execute(args, &ctx).await;
            assert!(!result.is_error, "{}", result.content);
        }
        let now = || std::fs::read_to_string(dir.path().join("a.txt")).unwrap();
        assert_eq!(now(), "two\nand more\n3\n4\nfive\n6\n");
        // The same lines again: what they were is gone.
        let result = EditFileTool.execute(edit(2, 3, "x"), &ctx).await;
        assert!(
            result.is_error && result.content.contains("Stale tag"),
            "{}",
            result.content
        );
        // Another program's change ends the chain.
        std::fs::write(dir.path().join("a.txt"), "0\n1\n2\n3\n4\n5\n6\n").unwrap();
        let result = EditFileTool.execute(edit(6, 6, "x"), &ctx).await;
        assert!(
            result.is_error && result.content.contains("Stale tag"),
            "{}",
            result.content
        );
        assert_eq!(now(), "0\n1\n2\n3\n4\n5\n6\n");
    }

    #[test]
    fn a_splice_keeps_endings_mark_and_missing_final_newline() {
        assert_eq!(change("a\r\nb\r\nc", 2, 2, "x\ny\n"), "a\r\nx\r\ny\r\nc");
        assert_eq!(change("a\nb\nc", 3, 3, "z\n"), "a\nb\nz");
        assert_eq!(change("a\nb\nc", 3, 3, ""), "a\nb");
        assert_eq!(change("a\nb\nc", 4, 3, "d"), "a\nb\nc\nd");
        assert_eq!(change("a\nb\n", 3, 2, "c"), "a\nb\nc\n");
        assert_eq!(change("\u{feff}a\nb\n", 1, 1, "x"), "\u{feff}x\nb\n");
        assert_eq!(change("a\nb\r\nc\n", 1, 2, "x\ny"), "x\ny\r\nc\n");
        assert_eq!(change("a\nb\n", 1, 0, "top"), "top\na\nb\n");
        assert_eq!(change("", 1, 0, "only"), "only\n");
        assert_eq!(change("a\nb\n", 1, 1, "\n"), "\nb\n");
    }

    #[test]
    fn lines_outside_the_file_are_refused() {
        for (start, end) in [(3, 3), (4, 3), (1, 3)] {
            let edit = LineEdit {
                tag: "t",
                start,
                end,
                new_text: "x",
            };
            assert!(splice("a\nb\n", &edit).is_err(), "{start}-{end}");
        }
    }

    #[test]
    fn the_two_forms_do_not_mix() {
        let both = json!({"tag": "t", "start_line": 1, "old_string": "a", "new_string": "b"});
        assert!(LineEdit::parse(&both).is_err());
        let backwards = json!({"tag": "t", "start_line": 5, "end_line": 2, "new_string": "b"});
        assert!(LineEdit::parse(&backwards).is_err());
        let untagged = json!({"start_line": 5, "new_string": "b"});
        assert!(LineEdit::parse(&untagged).unwrap_err().contains("tag"));
        assert!(!is_line_form(
            &json!({"old_string": "a", "new_string": "b"})
        ));
    }

    #[tokio::test]
    async fn edits_chain_on_the_returned_tag() {
        let _on = force(SWITCHES);
        let dir = tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "one\ntwo\nthree\nfour\n").unwrap();
        let ctx = ctx(dir.path());
        let tag = read(&ctx, json!({"path": "a.txt"})).await;
        let first = EditFileTool
            .execute(
                json!({"path": "a.txt", "tag": tag, "start_line": 2, "end_line": 3, "new_string": "2\n2b\n3"}),
                &ctx,
            )
            .await;
        assert!(!first.is_error, "{}", first.content);
        assert_eq!(first.mutations.len(), 1);
        // Line 5 is the old line 4: it moved and is still known.
        let second = EditFileTool
            .execute(
                json!({"path": "a.txt", "tag": new_tag(&first), "start_line": 5, "end_line": 5, "new_string": "FOUR"}),
                &ctx,
            )
            .await;
        assert!(!second.is_error, "{}", second.content);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "one\n2\n2b\n3\nFOUR\n"
        );
    }

    #[tokio::test]
    async fn a_stale_tag_is_refused_with_the_current_lines_and_the_retry_lands() {
        let _on = force(SWITCHES);
        let dir = tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let ctx = ctx(dir.path());
        let tag = read(&ctx, json!({"path": "a.txt"})).await;
        std::fs::write(&file, "one\nTWO\nthree\n").unwrap();
        let mut args =
            json!({"path": "a.txt", "tag": tag, "start_line": 2, "end_line": 2, "new_string": "2"});
        let refused = EditFileTool.execute(args.clone(), &ctx).await;
        assert!(refused.is_error);
        assert!(refused.content.contains("2\tTWO"), "{}", refused.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\nTWO\nthree\n");

        args["tag"] = json!(version_tag(&rightkit_crypto::sha256(b"one\nTWO\nthree\n")));
        let retried = EditFileTool.execute(args, &ctx).await;
        assert!(!retried.is_error, "{}", retried.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n2\nthree\n");
    }

    #[tokio::test]
    async fn lines_that_were_never_read_are_refused() {
        let _on = force(SWITCHES);
        let dir = tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "1\n2\n3\n4\n5\n").unwrap();
        let ctx = ctx(dir.path());
        let tag = read(&ctx, json!({"path": "a.txt", "offset": 1, "limit": 2})).await;
        for (start, end) in [(2, 3), (5, 5), (5, 4)] {
            let result = EditFileTool
                .execute(
                    json!({"path": "a.txt", "tag": tag, "start_line": start, "end_line": end, "new_string": "x"}),
                    &ctx,
                )
                .await;
            assert!(result.is_error, "{start}-{end}");
            assert!(
                result.content.contains("not all read"),
                "{}",
                result.content
            );
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "1\n2\n3\n4\n5\n");
    }

    #[tokio::test]
    async fn the_path_rules_of_the_other_form_apply() {
        let _on = force(SWITCHES);
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "KEY=secret-value\n").unwrap();
        for path in [".env", "../x.txt"] {
            let args = json!({"path": path, "tag": "000000", "start_line": 1, "end_line": 1, "new_string": "x"});
            let result = EditFileTool.execute(args.clone(), &ctx(dir.path())).await;
            assert!(result.is_error, "{path}");
            assert!(
                !result.content.contains("secret-value"),
                "{}",
                result.content
            );
            assert_eq!(EditFileTool.preview(&args, &ctx(dir.path())).await, None);
        }
    }

    #[tokio::test]
    async fn an_old_string_edit_returns_a_tag_the_next_line_edit_can_use() {
        let _on = force(SWITCHES);
        let dir = tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let ctx = ctx(dir.path());
        read(&ctx, json!({"path": "a.txt"})).await;
        let by_text = EditFileTool
            .execute(
                json!({"path": "a.txt", "old_string": "two", "new_string": "2"}),
                &ctx,
            )
            .await;
        assert!(!by_text.is_error, "{}", by_text.content);
        let by_line = EditFileTool
            .execute(
                json!({"path": "a.txt", "tag": new_tag(&by_text), "start_line": 2, "end_line": 2, "new_string": "II"}),
                &ctx,
            )
            .await;
        assert!(!by_line.is_error, "{}", by_line.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\nII\nthree\n");
    }

    #[tokio::test]
    async fn the_form_is_unknown_with_the_switch_off() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        let result = EditFileTool
            .execute(
                json!({"path": "a.txt", "tag": "x", "start_line": 1, "new_string": "y"}),
                &ctx(dir.path()),
            )
            .await;
        assert!(result
            .content
            .contains("Missing required argument: old_string"));
        assert!(EditFileTool.input_schema()["properties"]["tag"].is_null());
    }
}
