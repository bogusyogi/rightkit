//! Vim undo and redo keep a whole edit, its pending large paste and the draft around it together.

use super::super::Composer;
use super::super::LARGE_PASTE_CHAR_THRESHOLD;
use super::super::tests::new_test_composer;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

fn vim_composer(text: &str) -> Composer {
    let (mut composer, _receiver) = new_test_composer();
    composer.draft.disable_paste_burst = true;
    composer.set_text(text);
    composer.set_vim_enabled(/*enabled*/ true);
    composer.draft.textarea.set_cursor(/*pos*/ 0);
    composer
}

fn keys(composer: &mut Composer, keys: &str) {
    for key in keys.chars() {
        let code = if key == '\n' {
            KeyCode::Enter
        } else {
            KeyCode::Char(key)
        };
        let _ = composer.handle_key(&KeyEvent::new(code, KeyModifiers::NONE));
    }
}

fn escape(composer: &mut Composer) {
    let _ = composer.handle_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
}

fn ctrl_r(composer: &mut Composer) {
    let _ = composer.handle_key(&KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
}

#[test]
fn undo_and_redo_group_complete_vim_edits() {
    for (original, command, edited) in [
        ("one two", "cwX", "X two"),
        ("abc", "iXYZ", "XYZabc"),
        ("", "i/review", "/review"),
        ("one two", "c/two\nX", "Xtwo"),
        ("one two", "d/two\n", "two"),
        ("abc-def", "df-", "def"),
        ("abc-def", "cf-X", "Xdef"),
    ] {
        let mut composer = vim_composer(original);
        keys(&mut composer, command);
        if composer.popups.active() {
            escape(&mut composer);
        }
        escape(&mut composer);
        assert_eq!(composer.current_text(), edited);
        assert_eq!(composer.vim_history.undo.len(), 1);

        keys(&mut composer, "u");
        assert_eq!(
            (composer.current_text(), composer.draft.textarea.cursor()),
            (original.to_owned(), 0)
        );
        ctrl_r(&mut composer);
        assert_eq!(composer.current_text(), edited);
    }
}

#[test]
fn normal_mode_direct_insert_is_undoable() {
    let mut composer = vim_composer("abc");
    keys(&mut composer, "xu");
    composer.insert_str("Z");
    assert_eq!(composer.current_text(), "Zabc");
    assert!(composer.vim_history.redo.is_empty());
    keys(&mut composer, "u");
    assert_eq!(composer.current_text(), "abc");
    ctrl_r(&mut composer);
    assert_eq!(composer.current_text(), "Zabc");
    keys(&mut composer, "u\nABC");
    assert_eq!(composer.current_text(), "ABC");
    escape(&mut composer);
    keys(&mut composer, "u");
    assert!(composer.is_empty());
    keys(&mut composer, "u");
    assert!(composer.is_empty());
}

#[test]
fn direct_edits_join_the_active_vim_insert_transaction() {
    let mut composer = vim_composer("abc");
    keys(&mut composer, "i");
    composer.handle_paste("ABC".to_owned());
    keys(&mut composer, "D");
    escape(&mut composer);
    let edited = composer.snapshot_draft();
    assert_eq!(composer.vim_history.undo.len(), 1);
    keys(&mut composer, "u");
    assert_eq!(composer.current_text(), "abc");
    ctrl_r(&mut composer);
    assert_eq!(composer.snapshot_draft(), edited);
}

#[test]
fn removing_the_shell_prefix_is_its_own_undoable_edit() {
    let mut composer = vim_composer("");
    keys(&mut composer, "!foo");
    escape(&mut composer);
    keys(&mut composer, "0");
    let before = composer.snapshot_draft();
    let _ = composer.handle_key(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    assert_eq!(composer.current_text(), "foo");
    keys(&mut composer, "u");
    assert_eq!(composer.snapshot_draft(), before);
}

#[test]
fn undo_and_redo_restore_deleted_large_paste_payload() {
    let mut composer = vim_composer("alpha ");
    composer.draft.textarea.set_cursor("alpha ".len());
    keys(&mut composer, "i");
    let pasted = "x".repeat(LARGE_PASTE_CHAR_THRESHOLD + 1);
    composer.handle_paste(pasted.clone());
    escape(&mut composer);
    let before = composer.snapshot_draft();
    keys(&mut composer, "x");
    assert_eq!(composer.current_text(), "alpha ");
    assert!(composer.draft.pending_pastes.is_empty());
    keys(&mut composer, "u");
    assert_eq!(composer.snapshot_draft(), before);
    assert_eq!(composer.current_text_expanded(), format!("alpha {pasted}"));
    ctrl_r(&mut composer);
    assert_eq!(composer.current_text(), "alpha ");
    assert!(composer.draft.pending_pastes.is_empty());
}
