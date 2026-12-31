use super::*;

#[test]
fn a_dead_close_button_can_be_read_from_the_lines() {
    let folder = tempfile::tempdir().unwrap();
    for (step, detail) in [("created", ""), ("close_asked", ""), ("close_refused", "")] {
        LOG.record_in(folder.path(), step, &line("main", 42, detail))
            .unwrap();
    }
    let text = std::fs::read_to_string(folder.path().join(LOG.file_name)).unwrap();
    let steps: Vec<&str> = text
        .lines()
        .filter(|l| l.ends_with("window=main pid=42"))
        .collect();
    assert_eq!(steps.len(), 3, "{text}");
    assert!(steps[1].contains("close_asked") && steps[2].contains("close_refused"));
}

#[test]
fn an_error_stays_on_the_line_of_its_window() {
    assert_eq!(
        line("notes", 7, "no display"),
        "window=notes pid=7 no display"
    );
}
