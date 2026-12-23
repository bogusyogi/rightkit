use super::super::TextArea;
use super::visible_prefix;
use super::wrapped_lines;
use ratatui::layout::Rect;

/// A very long paste, in characters.
const LONG_INPUT_CHARS: usize = 1 << 20;

fn wrapped_rows(text: &str, width: u16) -> Vec<&str> {
    wrapped_lines(text, width)
        .into_iter()
        .map(|range| &text[range.start..range.end - 1])
        .collect()
}

#[test]
fn vertical_navigation_preserves_destination_tab_columns() {
    let mut t = TextArea::new();
    t.insert_str("a\tb\nxyz");
    let area = Rect::new(0, 0, /*width*/ 8, /*height*/ 2);
    t.set_cursor(/*pos*/ 5);
    let _ = t.desired_height(area.width);
    t.move_cursor_up();
    assert_eq!((t.cursor(), t.cursor_pos(area)), (1, Some((1, 0))));
    t.move_cursor_down();
    assert_eq!((t.cursor(), t.cursor_pos(area)), (5, Some((1, 1))));
}

#[test]
fn visible_prefix_bounds_long_hanging_runs_without_splitting_graphemes() {
    let width = 80;
    let count = LONG_INPUT_CHARS - 2;
    let area = Rect::new(0, 0, width, /*height*/ 2);
    for separator in [" ", "\t", "\u{2003}", "\u{3000}"] {
        let text = format!("a{}x", separator.repeat(count));
        assert_eq!(
            visible_prefix(&text, width),
            format!("a{}", separator.repeat(usize::from(width)))
        );
        let mut t = TextArea::new();
        t.insert_str(&text);
        t.set_cursor(text.len() - 1 - separator.len());
        assert_eq!(t.cursor_pos(area), Some((0, 1)));
        assert_eq!(t.text(), text);
    }
    assert_eq!(
        visible_prefix("a  \u{301} hidden", /*width*/ 2),
        "a  \u{301}"
    );
}

#[test]
fn preserves_textwrap_word_boundaries() {
    for (text, width, expected_rows) in [
        ("a foo-barbaz", 10, ["a foo-", "barbaz"]),
        ("a foo-barbazqux", 10, ["a foo-", "barbazqux"]),
        ("a café-barbaz", 10, ["a café-", "barbaz"]),
        ("a foo/barbaz", 10, ["a foo/", "barbaz"]),
        ("a foo—barbaz", 10, ["a foo—", "barbaz"]),
        ("a abc\u{a0}de", 7, ["a ", "abc\u{a0}de"]),
        ("a abc\u{2007}de", 7, ["a ", "abc\u{2007}de"]),
        ("a abc\u{202f}de", 7, ["a ", "abc\u{202f}de"]),
        ("a \u{a0}abc", 5, ["a ", "\u{a0}abc"]),
    ] {
        let rows = wrapped_lines(text, width)
            .iter()
            .map(|range| &text[range.start..range.end - 1])
            .collect::<Vec<_>>();

        assert_eq!(rows, expected_rows, "text={text:?}, width={width}");
    }
}

#[test]
fn nonbreaking_spaces_never_hang() {
    for space in ['\u{a0}', '\u{2007}', '\u{202f}'] {
        let text = format!("abcd{space} x");
        let last = format!("{space} x");
        assert_eq!(wrapped_rows(&text, /*width*/ 4), ["abcd", last.as_str()]);
    }
}
