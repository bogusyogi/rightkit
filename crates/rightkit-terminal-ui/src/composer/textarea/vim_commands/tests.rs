use super::super::TextArea;
use super::VimAction;
use crate::composer::keymap::KeyChordMatch;
use crate::composer::keymap::KeyChordMatcher;
use crate::composer::keymap::RuntimeKeymap;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

fn vim_textarea(text: &str, cursor: usize) -> TextArea {
    let mut textarea = TextArea::new();
    textarea.insert_str(text);
    textarea.set_cursor(cursor);
    textarea.set_vim_enabled(/*enabled*/ true);
    textarea.enable_vim_search();
    textarea
}

fn keys(textarea: &mut TextArea, keys: &str) {
    let keymap = RuntimeKeymap::defaults();
    let mut matcher = KeyChordMatcher::default();
    for key in keys.chars() {
        let code = match key {
            '\n' => KeyCode::Enter,
            '\x1b' => KeyCode::Esc,
            ch => KeyCode::Char(ch),
        };
        let event = KeyEvent::new(code, KeyModifiers::NONE);
        match matcher.advance(event, &keymap.chords, textarea.keymap_contexts()) {
            KeyChordMatch::PassThrough => textarea.input(event),
            KeyChordMatch::Completed(event) => textarea.input(event),
            KeyChordMatch::Pending(_) | KeyChordMatch::Cancelled | KeyChordMatch::Ignored => {}
        }
    }
}

fn escape(textarea: &mut TextArea) {
    textarea.input(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
}

#[test]
fn replace_mode_overwrites_explicit_paste() {
    let mut textarea = vim_textarea("abcdef", /*cursor*/ 1);
    keys(&mut textarea, "R");
    textarea.insert_str("XYZ");
    assert_eq!(textarea.text(), "aXYZef");
    escape(&mut textarea);

    keys(&mut textarea, "0.");
    assert_eq!(textarea.text(), "XYZZef");
}

#[test]
fn repeat_distinguishes_insert_mode_deletions_from_noops() {
    let mut textarea = vim_textarea("abcd", /*cursor*/ 3);
    keys(&mut textarea, "i");
    textarea.input(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    escape(&mut textarea);
    keys(&mut textarea, "l.");
    assert_eq!(textarea.text(), "ad");

    let mut textarea = vim_textarea("abc", /*cursor*/ 0);
    keys(&mut textarea, "xi");
    textarea.input(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    escape(&mut textarea);
    keys(&mut textarea, ".");
    assert_eq!(textarea.text(), "c");

    let mut textarea = vim_textarea("one two", /*cursor*/ 0);
    keys(&mut textarea, "i");
    textarea.input(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    keys(&mut textarea, "X");
    escape(&mut textarea);
    keys(&mut textarea, "w.");
    assert_eq!(textarea.text(), "Xone Xtwo");
}

#[test]
fn repeat_omits_ineffective_deletions_before_inserted_text() {
    for (action, cursor, repeat_cursor, expected) in [
        (VimAction::DeleteBackward, 0, 5, "Xone Xtwo\n"),
        (VimAction::DeleteBackwardWord, 0, 5, "Xone Xtwo\n"),
        (VimAction::KillLineStart, 0, 5, "Xone Xtwo\n"),
        (VimAction::DeleteForward, 8, 4, "one Xtwo\nX"),
        (VimAction::DeleteForwardWord, 8, 4, "one Xtwo\nX"),
        (VimAction::KillLineEnd, 8, 4, "one Xtwo\nX"),
        (VimAction::KillLine, 8, 4, "one Xtwo\nX"),
    ] {
        let mut textarea = vim_textarea("one two\n", cursor);
        keys(&mut textarea, "i");
        textarea.apply_vim_insert_action(action.clone());
        keys(&mut textarea, "X");
        escape(&mut textarea);
        textarea.set_cursor(repeat_cursor);

        keys(&mut textarea, ".");

        assert_eq!(textarea.text(), expected, "{action:?}");
    }
}

#[test]
fn repeat_replays_literal_tab_insertions() {
    let mut textarea = vim_textarea("", /*cursor*/ 0);
    keys(&mut textarea, "i");
    textarea.insert_str("\t");
    escape(&mut textarea);

    keys(&mut textarea, ".");

    assert_eq!(textarea.text(), "\t\t");
}

#[test]
fn uppercase_commands_accept_shift_only_terminal_events() {
    let mut textarea = vim_textarea("alpha\nbeta", /*cursor*/ 0);
    textarea.input(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::SHIFT));
    assert_eq!(textarea.cursor(), "alpha\n".len());

    textarea.set_cursor("alpha\nbe".len());
    textarea.input(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::SHIFT));
    keys(&mut textarea, "b");
    assert_eq!(textarea.cursor(), "alpha\n".len());
    textarea.set_cursor("alpha\nbe".len());
    textarea.input(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::SHIFT));
    keys(&mut textarea, "b");
    assert_eq!(textarea.cursor(), "alpha\nb".len());
}

#[test]
fn pending_replacement_owns_escape_before_turn_interruption() {
    let mut textarea = vim_textarea("alpha", /*cursor*/ 0);
    let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    assert!(!textarea.should_handle_vim_insert_escape(escape));

    keys(&mut textarea, "r");
    assert!(textarea.should_handle_vim_insert_escape(escape));
    textarea.input(escape);
    assert!(!textarea.should_handle_vim_insert_escape(escape));
    assert_eq!(textarea.text(), "alpha");
}
