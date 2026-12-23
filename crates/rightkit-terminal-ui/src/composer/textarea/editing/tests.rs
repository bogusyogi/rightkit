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

#[test]
fn target_element_insertion_preserves_adjacent_elements() {
    let mut textarea = TextArea::new();
    textarea.insert_str("before ");
    let target = textarea.edit_target();
    textarea.insert_element_at_target(target, "[old]");
    textarea.insert_str(" after");
    textarea.set_cursor("before ".len());
    let target = textarea.edit_target();
    textarea.insert_element_at_target(target, "[new]");
    assert_eq!(
        (
            textarea.text(),
            textarea.cursor(),
            textarea.element_payloads()
        ),
        (
            "before [new][old] after",
            "before [new]".len(),
            vec!["[new]".to_string(), "[old]".to_string()]
        ),
    );
}

#[test]
fn target_replaces_forward_and_backward_selections() {
    for (anchor, cursor) in [(1, 4), (4, 1)] {
        let mut textarea = TextArea::new();
        textarea.insert_str("abcdef");
        let area = Rect::new(0, 0, 20, 2);
        let mut state = TextAreaState::default();
        StatefulWidgetRef::render_ref(&&textarea, area, &mut Buffer::empty(area), &mut state);
        for (kind, column) in [
            (
                crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
                anchor,
            ),
            (
                crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left),
                cursor,
            ),
        ] {
            assert!(textarea.handle_mouse(
                crossterm::event::MouseEvent {
                    kind,
                    column,
                    row: 0,
                    modifiers: KeyModifiers::NONE
                },
                state,
            ));
        }
        let target = textarea.edit_target();
        assert_eq!(&textarea.text()[..target.start()], "a");
        textarea.insert_str_at_target(target, "界");
        assert_eq!((textarea.text(), textarea.cursor()), ("a界ef", "a界".len()));
        assert_eq!(textarea.mouse_selection_range(), None);
    }
}

#[test]
fn yank_survives_a_buffer_replace_and_empty_kill_buffer_is_inert() {
    let mut textarea = TextArea::new();
    textarea.input(ctrl_key('y'));
    assert_eq!(textarea.text(), "");
    textarea.insert_str("keep this");
    textarea.input(ctrl_key('u'));
    textarea.set_text_clearing_elements("other");
    textarea.set_cursor(0);
    textarea.input(ctrl_key('y'));
    assert_eq!(textarea.text(), "keep thisother");
}
