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
