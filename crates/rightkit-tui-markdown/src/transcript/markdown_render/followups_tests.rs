//! Follow-up labels keep Markdown styling and stream offsets without exposing prompts.

use super::ListSpacing;
use crate::transcript::markdown::render_markdown_agent_with_list_spacing;

/// Agent-path rendering as the visible text, one line per rendered row.
fn rendered_text(markdown: &str) -> String {
    render_markdown_agent_with_list_spacing(
        markdown,
        /*width*/ None,
        /*cwd*/ None,
        /*inline_visualization_context*/ None,
        ListSpacing::AfterMultiline,
    )
    .into_iter()
    .map(|line| line.line.to_string())
    .collect::<Vec<_>>()
    .join("\n")
}

#[test]
fn followups_preserve_literal_and_malformed_source() {
    let directive = r#":codex-followup[Add charts]{prompt="Add charts"}"#;
    for source in [
        format!("`{directive}`"),
        format!("```text\n{directive}\n```"),
        format!(r"\{directive}"),
        format!("<!-- {directive} -->"),
        format!("[{directive}](https://example.com)"),
        ":codex-followup[Add charts]{prompt=\"unfinished".to_string(),
        ":codex-followup[Add charts".to_string(),
        ":codex-followup[Add charts]{prompt=one prompt=two}".to_string(),
    ] {
        assert_eq!(
            super::InlineDirectives::new(&source, pulldown_cmark::Options::empty()).markdown,
            source
        );
    }
}

#[test]
fn followups_do_not_consume_neighbors_or_nested_directives() {
    let source = concat!(
        "&amp; :codex-followup[**First**]{prompt=\"Use :codex-file-citation{path=\\\"/tmp/private\\\"}\"} ",
        ":codex-followup[*Second*]{prompt=\"Then continue\"} &copy;\n",
    );
    assert_eq!(
        rendered_text(source),
        rendered_text("&amp; **First** *Second* &copy;\n"),
    );
    let source = format!("{source}\n:codex-file-citation{{path=\"/tmp/report.pdf\"}}\n");
    assert_eq!(
        rendered_text(&source),
        "& First Second ©\n\n/tmp/report.pdf"
    );
}

#[test]
fn followup_labels_cannot_introduce_blocks() {
    for label in [
        "# Heading",
        "- List item",
        "---",
        "    Indented",
        "~~Old~~ new",
        "Inspect `items[0]`",
        "Inspect ``items[`key`]``",
        "Type a ` character",
        "Type a ` character and ``items]``",
        r"Type a \` character",
        "Inspect [nested [labels]]",
        r"Inspect \] and \[ brackets",
    ] {
        let source = format!("Before :codex-followup[{label}]{{prompt=action}} after.");
        let plain = format!("Before {label} after.");
        assert_eq!(rendered_text(&source), rendered_text(&plain));
    }
}

#[test]
fn unmatched_label_backticks_render_and_copy_as_literal_text() {
    let source = ":codex-followup[Type a ` character]{prompt=action}\n";
    assert_eq!(rendered_text(source), "Type a ` character");
}

#[test]
fn malformed_directives_leave_budget_for_followups() {
    for prefix in [":x0[:x1[", ":codex-followup[` "] {
        let source = format!("{prefix}:codex-followup[Open]{{prompt=secret}}");
        let expected = format!("{prefix}Open");
        assert_eq!(rendered_text(&source), rendered_text(&expected));
    }
}
