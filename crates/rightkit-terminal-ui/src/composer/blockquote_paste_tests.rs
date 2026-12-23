//! Blockquote paste continues the quoted line, and large pasted text is kept whole on submit.

use super::Intent;
use super::LARGE_PASTE_CHAR_THRESHOLD;
use super::tests::new_test_composer;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[test]
fn blockquote_paste_continues_current_line_prefix() {
    for (draft, pasted, expected) in [
        ("> ", "first\nsecond", "> first\n> second\n\n"),
        ("intro\n> ", "α\r\n\r\nβ\r", "intro\n> α\n> \n> β\n> \n\n"),
        (
            "> existing ",
            "first\nsecond",
            "> existing first\n> second\n\n",
        ),
        ("text > ", "first\nsecond", "text > first\nsecond"),
        (">", "first\nsecond", ">first\nsecond"),
        (
            "> quote\nplain ",
            "first\nsecond",
            "> quote\nplain first\nsecond",
        ),
        ("> ", "single", "> single"),
        ("!> ", "out\npwd", "!> out\npwd"),
        (" !echo hi\n> ", "out\npwd", " !echo hi\n> out\npwd"),
    ] {
        let (mut composer, _rx) = new_test_composer();
        composer.insert_str(draft);
        composer.handle_paste(pasted.to_string());
        assert_eq!(composer.current_text(), expected);
    }
}

#[test]
fn blockquote_paste_uses_cursor_line_and_preserves_suffix() {
    let (mut composer, _rx) = new_test_composer();
    composer.insert_str("intro\n> suffix\nend");
    composer.draft.textarea.set_cursor("intro\n> ".len());
    composer.handle_paste("first\nsecond".to_string());
    assert_eq!(
        composer.draft.textarea.text(),
        "intro\n> first\n> second\n\nsuffix\nend"
    );
    composer.insert_str("next ");
    assert_eq!(
        composer.current_text(),
        "intro\n> first\n> second\n\nnext suffix\nend"
    );
}

#[test]
fn blockquote_paste_large_expands_quoted_text_on_submit() {
    let (mut composer, _rx) = new_test_composer();
    composer.insert_str("> ");
    let first = "x".repeat(LARGE_PASTE_CHAR_THRESHOLD);
    composer.handle_paste(format!("{first}\nsecond"));
    let quoted = format!("{first}\n> second");
    let placeholder = format!("[Pasted Content {} chars]", quoted.chars().count());
    assert_eq!(
        composer.draft.textarea.text(),
        format!("> {placeholder}\n\n")
    );
    assert_eq!(
        composer.draft.pending_pastes,
        vec![(placeholder, quoted.clone())]
    );
    composer.insert_str("Next block");
    composer.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(
        composer.drain_intents(),
        vec![Intent::Submit(format!("> {quoted}\n\nNext block"))]
    );
}

#[test]
fn blockquote_paste_replacing_selected_prefix_stays_literal() {
    use crate::component::{Component, Theme};
    use crate::terminal::{Background, ColorDepth};
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let (mut composer, _rx) = new_test_composer();
    composer.insert_str("> selected");
    let area = ratatui::layout::Rect::new(0, 0, 80, 10);
    let theme = Theme::new(Background::Dark, ColorDepth::TrueColor);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 10))
        .expect("test terminal");
    terminal
        .draw(|frame| composer.render(frame, area, &theme))
        .expect("draw");
    let cursor = terminal.get_cursor_position().expect("cursor");
    for (kind, column) in [
        (MouseEventKind::Down(MouseButton::Left), cursor.x - 10),
        (MouseEventKind::Drag(MouseButton::Left), cursor.x),
    ] {
        composer.handle_mouse(MouseEvent {
            kind,
            column,
            row: cursor.y,
            modifiers: KeyModifiers::NONE,
        });
        terminal
            .draw(|frame| composer.render(frame, area, &theme))
            .expect("draw");
    }
    composer.handle_paste("first\nsecond".to_string());
    assert_eq!(composer.current_text(), "first\nsecond");
}
