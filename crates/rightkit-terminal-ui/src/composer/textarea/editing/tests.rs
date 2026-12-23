use super::*;

#[test]
fn target_text_preserves_vim_replace_and_backspace_recovery() {
    let mut textarea = TextArea::new();
    textarea.insert_str("abc");
    textarea.set_cursor(/*pos*/ 0);
    textarea.set_vim_enabled(/*enabled*/ true);
    textarea.input(KeyCode::Char('R').into());
    let target = textarea.edit_target();
    textarea.insert_str_at_target(target, "界");
    assert_eq!((textarea.text(), textarea.cursor()), ("界bc", "界".len()));
    textarea.input(KeyCode::Backspace.into());
    assert_eq!((textarea.text(), textarea.cursor()), ("abc", 0));
}

fn ctrl_key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

#[test]
fn ctrl_k_kills_to_end_of_line_and_ctrl_y_yanks_it_back() {
    let mut textarea = TextArea::new();
    textarea.insert_str("hello world");
    textarea.set_cursor(5);
    textarea.input(ctrl_key('k'));
    assert_eq!((textarea.text(), textarea.cursor()), ("hello", 5));
    textarea.input(ctrl_key('y'));
    assert_eq!((textarea.text(), textarea.cursor()), ("hello world", 11));
}

#[test]
fn ctrl_u_kills_to_start_of_line_and_ctrl_y_yanks_it_back() {
    let mut textarea = TextArea::new();
    textarea.insert_str("hello world");
    textarea.set_cursor(6);
    textarea.input(ctrl_key('u'));
    assert_eq!((textarea.text(), textarea.cursor()), ("world", 0));
    textarea.set_cursor(textarea.text().len());
    textarea.input(ctrl_key('y'));
    assert_eq!(textarea.text(), "worldhello ");
}

#[test]
fn ctrl_w_kills_previous_word_and_ctrl_y_yanks_it_back() {
    let mut textarea = TextArea::new();
    textarea.insert_str("foo bar");
    textarea.input(ctrl_key('w'));
    assert_eq!(textarea.text(), "foo ");
    textarea.input(ctrl_key('y'));
    assert_eq!(textarea.text(), "foo bar");
}
