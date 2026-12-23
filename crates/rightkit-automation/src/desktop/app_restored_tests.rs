use super::*;

#[test]
fn only_runs_of_line_breaks_collapse() {
    assert_eq!(collapse_line_break_runs("a\n\nb\r\n\r\nc d"), "a\nb\nc d");
    assert_eq!(collapse_line_break_runs("a  b"), "a  b");
}
