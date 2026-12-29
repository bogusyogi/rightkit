use crate::project_binding::ProjectBinding;
use crate::tui_plugin_slots::parse_slot_text;

#[test]
fn slot_text_is_the_first_printable_line_after_the_header() {
    assert_eq!(
        parse_slot_text("header\n\n\u{1b}[31mready\u{1b}[0m\nmore\n"),
        Some("ready".to_string())
    );
    assert_eq!(parse_slot_text("header only"), None);
}

#[test]
fn a_binding_keeps_the_root_as_given() {
    assert_eq!(
        ProjectBinding::bind("no/such/root").raw_root(),
        "no/such/root"
    );
}
