//! What the transcript shows for a conversation: assistant Markdown, literal
//! user text, wrapping by display width and order in scrollback.

use super::*;

const MARKDOWN: &str = "# Release notes\n\nSome **bold** text, `inline code` and a [docs link](https://example.com/docs).\n\n- first bullet\n- second bullet\n\n```rust\nfn main() { println!(\"fenced-code-line\"); }\n```\n\n| col a | col b |\n|-------|-------|\n| cell1 | cell2 |\n\n> quoted words\n\nclosing sentence done";

/// The rows `drain_finalized` hands to the terminal's scrollback.
fn drained(transcript: &mut Transcript, width: u16) -> Vec<String> {
    transcript
        .drain_finalized(width)
        .iter()
        .map(|row| {
            row.line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect()
}

fn columns(row: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(row.trim_end())
}

#[test]
fn assistant_markdown_renders_structure_without_raw_syntax() {
    let mut transcript = Transcript::new();
    transcript.push(Message::assistant(MARKDOWN));
    let screen = drained(&mut transcript, 100).join("\n");

    assert!(screen.contains("Release notes"), "{screen}");
    assert!(
        screen.contains("Some bold text, inline code and a docs link"),
        "inline marks stripped:\n{screen}"
    );
    assert!(
        !screen.contains("**bold**") && !screen.contains("`inline code`"),
        "raw inline syntax leaked:\n{screen}"
    );
    assert!(
        screen.contains("https://example.com/docs"),
        "link target stays visible:\n{screen}"
    );
    assert!(
        screen.contains("• first bullet") && screen.contains("• second bullet"),
        "bullets:\n{screen}"
    );
    assert!(
        screen.contains(r#"fn main() { println!("fenced-code-line"); }"#),
        "code block body verbatim:\n{screen}"
    );
    assert!(!screen.contains("```"), "fences are not shown:\n{screen}");
    assert!(
        screen.contains("col a") && screen.contains("cell2"),
        "table cells:\n{screen}"
    );
    assert!(
        !screen.contains("|-------|"),
        "table separator row is drawn, not echoed:\n{screen}"
    );
    assert!(screen.contains("quoted words"), "{screen}");
}

#[test]
fn the_user_prompt_is_echoed_literally() {
    let mut transcript = Transcript::new();
    transcript.push(Message::user("keep **these stars** and `ticks` literal"));
    let screen = drained(&mut transcript, 100).join("\n");
    assert!(
        screen.contains("keep **these stars** and `ticks` literal"),
        "{screen}"
    );
}

#[test]
fn wide_unicode_wraps_by_display_width_without_loss() {
    let wide = "日本語のテキストを折り返して表示するテスト。".repeat(4);
    let mut transcript = Transcript::new();
    transcript.push(Message::assistant(format!("{wide} end-marker")));
    let rows = drained(&mut transcript, 60);
    let screen = rows.join("\n");

    for row in &rows {
        assert!(columns(row) <= 60, "row wider than the terminal: {row:?}");
    }
    let squeezed: String = screen.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        squeezed.contains(&wide),
        "every wide char survives wrapping:\n{screen}"
    );
    assert!(screen.contains("end-marker"), "{screen}");
    assert!(
        rows.iter().filter(|row| row.contains('テ')).count() >= 2,
        "a long wide line wraps onto several rows:\n{screen}"
    );
}

#[test]
fn a_narrow_width_wraps_new_output_without_losing_words() {
    let long = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo sierra tango";
    let mut transcript = Transcript::new();
    transcript.push(Message::assistant(long));
    let rows = drained(&mut transcript, 50);
    let screen = rows.join("\n");

    for row in &rows {
        assert!(columns(row) <= 50, "row wider than the terminal: {row:?}");
    }
    let shown: Vec<&str> = screen.split_whitespace().collect();
    for word in long.split_whitespace() {
        assert!(shown.contains(&word), "word {word:?} lost:\n{screen}");
    }
    assert!(
        rows.iter()
            .any(|row| row.contains("alpha") && !row.contains("tango")),
        "the answer is wrapped:\n{screen}"
    );
}

#[test]
fn many_turns_reach_scrollback_once_each_and_in_order() {
    let mut transcript = Transcript::new();
    let mut scrollback = Vec::new();
    for turn in 1..=4 {
        transcript.push(Message::user(format!("question-number-{turn:02}")));
        let reply = (0..9)
            .map(|line| format!("reply-{turn:02}-line-{line}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        transcript.push(Message::assistant(reply));
        scrollback.extend(drained(&mut transcript, 100));
    }
    assert!(
        drained(&mut transcript, 100).is_empty(),
        "nothing is flushed twice"
    );

    let screen = scrollback.join("\n");
    let mut last = 0;
    for turn in 1..=4 {
        let mut tags = vec![format!("question-number-{turn:02}")];
        tags.extend((0..9).map(|line| format!("reply-{turn:02}-line-{line}")));
        for tag in tags {
            assert_eq!(screen.matches(&tag).count(), 1, "{tag}:\n{screen}");
            let at = screen.find(&tag).unwrap();
            assert!(at >= last, "{tag} out of order:\n{screen}");
            last = at;
        }
    }
}

#[test]
fn the_latest_assistant_markdown_is_kept_as_written_for_copying() {
    let markdown = "Copied **Markdown** exactly.\n\n```rust\nfn main() {}\n```";
    let mut transcript = Transcript::new();
    transcript.push(Message::user("respond with code"));
    transcript.push(Message::assistant(markdown));
    drained(&mut transcript, 80);
    assert_eq!(transcript.latest_assistant_markdown(), Some(markdown));
}

/// A settled tool call as the host hands it over.
fn tool_cell(
    name: &str,
    args: &str,
    exit: i32,
    permission: Option<&str>,
) -> Box<dyn crate::render::cell::Cell> {
    use crate::render::exec::{CommandOutput, ExecCall, ExecCell};
    let mut call = ExecCall::tool("call", name, args);
    call.permission = permission.map(str::to_string);
    let mut cell = ExecCell::new(call);
    cell.complete_call(
        "call",
        CommandOutput::new(exit, ""),
        std::time::Duration::ZERO,
    );
    Box::new(cell)
}

fn read_cell(path: &str) -> Box<dyn crate::render::cell::Cell> {
    tool_cell("read_file", &format!(r#"{{"path":"{path}"}}"#), 0, None)
}

/// What the host does with a streamed token: open an answer only when none is open.
fn stream(transcript: &mut Transcript, token: &str) {
    if !transcript
        .live_messages()
        .any(|m| m.speaker == Speaker::Assistant && !m.finalized)
    {
        transcript.push(Message::assistant_streaming());
    }
    transcript.append_stream(token);
}

#[test]
fn journey_reads_in_a_row_merge_into_one_row() {
    let theme = Theme::new(
        crate::terminal::Background::Dark,
        crate::terminal::ColorDepth::Monochrome,
    );
    let mut transcript = Transcript::new();
    transcript.push(Message::user("look at checkout"));
    let mut screen = drained(&mut transcript, 100);
    // The host drains after every event, so a row in scrollback can no longer change.
    for file in ["Address.tsx", "Checkout.tsx", "Summary.tsx"] {
        transcript.push_cell(read_cell(&format!("ui/checkout/{file}")), &theme);
        screen.extend(drained(&mut transcript, 100));
    }
    assert!(
        transcript.live_tail_height(100, 20) > 0,
        "the run is still on screen"
    );
    stream(&mut transcript, "Stacked the fields.");
    transcript.complete_assistant("Stacked the fields.");
    screen.extend(drained(&mut transcript, 100));

    let rows: Vec<&str> = screen
        .iter()
        .map(|row| row.trim_end())
        .filter(|row| row.contains("read "))
        .collect();
    assert_eq!(
        rows,
        ["  ✓ read    Address.tsx, Checkout.tsx, Summary.tsx in ui/checkout · 3 files"],
        "{screen:#?}"
    );
}

#[test]
fn journey_a_parallel_batch_of_reads_is_the_same_row() {
    use crate::render::exec::{CommandOutput, ExecCall, ExecCell};
    let mut cell = ExecCell::parallel(vec![
        ExecCall::tool("a", "read_file", r#"{"path":"a.rs"}"#),
        ExecCall::tool("b", "read_file", r#"{"path":"b.rs"}"#),
    ]);
    for id in ["a", "b"] {
        cell.complete_call(id, CommandOutput::new(0, ""), std::time::Duration::ZERO);
    }
    let theme = Theme::new(
        crate::terminal::Background::Dark,
        crate::terminal::ColorDepth::Monochrome,
    );
    let mut transcript = Transcript::new();
    transcript.push_cell(Box::new(cell), &theme);
    transcript.push(Message::system("done"));
    let screen = drained(&mut transcript, 100).join("\n");

    assert!(screen.contains("read    a.rs, b.rs · 2 files"), "{screen}");
    assert!(!screen.contains("ran in parallel"), "{screen}");
}

#[test]
fn journey_only_successful_unprompted_reads_merge() {
    let theme = Theme::new(
        crate::terminal::Background::Dark,
        crate::terminal::ColorDepth::Monochrome,
    );
    let mut transcript = Transcript::new();
    transcript.push_cell(read_cell("a.rs"), &theme);
    transcript.push_cell(
        tool_cell("read_file", r#"{"path":"gone.rs"}"#, 1, None),
        &theme,
    );
    transcript.push_cell(read_cell("src/b.rs"), &theme);
    transcript.push_cell(read_cell("c.rs"), &theme);
    transcript.push_cell(tool_cell("shell", r#"{"command":"ls"}"#, 0, None), &theme);
    transcript.push_cell(read_cell("d.rs"), &theme);
    transcript.push(Message::system("done"));
    let screen = drained(&mut transcript, 100).join("\n");

    assert_eq!(screen.matches("read ").count(), 4, "{screen}");
    assert!(screen.contains("src/b.rs, c.rs · 2 files"), "{screen}");
    assert!(screen.contains("✗ read    gone.rs"), "{screen}");
}

#[test]
fn journey_denied_call_lists_before_the_reply_that_answers_it() {
    let theme = Theme::new(
        crate::terminal::Background::Dark,
        crate::terminal::ColorDepth::Monochrome,
    );
    let mut transcript = Transcript::new();
    transcript.push(Message::user("remove the old build"));
    let mut screen = drained(&mut transcript, 100);
    stream(&mut transcript, "I need to delete it.");
    // A denied call never starts, so nothing settles the prose before its row.
    transcript.push_cell(
        tool_cell(
            "shell",
            r#"{"command":"rm -rf build_old"}"#,
            1,
            Some("denied"),
        ),
        &theme,
    );
    screen.extend(drained(&mut transcript, 100));
    stream(&mut transcript, "Understood, it stays.");
    transcript.complete_assistant("Understood, it stays.");
    screen.extend(drained(&mut transcript, 100));

    let screen = screen.join("\n");
    let at = |needle: &str| {
        screen
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} is missing:\n{screen}"))
    };
    assert!(
        at("I need to delete it.") < at("rm -rf build_old · denied"),
        "{screen}"
    );
    assert!(
        at("rm -rf build_old · denied") < at("Understood, it stays."),
        "{screen}"
    );
}
