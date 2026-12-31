use super::*;

#[test]
fn published_setup_is_done_only_when_the_flag_is_true() {
    let at = |value| published_done(Ok(Some(value)), "/settings/done");
    assert_eq!(
        at(serde_json::json!({ "settings": { "done": true } })),
        Some(true)
    );
    assert_eq!(
        at(serde_json::json!({ "settings": { "done": "true" } })),
        Some(false)
    );
    assert_eq!(at(serde_json::json!({})), Some(false));
    assert_eq!(published_done(Ok(None), "/settings/done"), None);
    assert_eq!(published_done(Err("unread".into()), "/settings/done"), None);
}

#[test]
fn a_first_run_is_skipped_only_while_the_host_says_so() {
    const OPTIONS: FirstRunOptions = FirstRunOptions {
        label: "welcome",
        title: "",
        page: "",
        size: (1.0, 1.0),
        min_size: (1.0, 1.0),
        margin: 0.0,
        reserved_height: 0.0,
        main_label: "main",
        done: || Some(false),
        deadline: Duration::from_secs(1),
        poll: Duration::from_millis(1),
        unfinished: "",
        carry_on: CarryOn(|_, _| {}),
        create_failed: |_| {},
        shown: |_, _| {},
        open_main: |_, _| {},
    };
    assert!(!FirstRun::new(OPTIONS).skipped());
    assert!(!FirstRun::new(OPTIONS).skip_when(|| false).skipped());
    assert!(FirstRun::new(OPTIONS).skip_when(|| true).skipped());
}

#[test]
fn a_window_docks_right_and_shrinks_only_to_its_minimum() {
    let fit = |monitor| place(monitor, (780.0, 660.0), (640.0, 520.0), 24.0, 80.0);
    assert_eq!(
        fit([0.0, 0.0, 1920.0, 1080.0]),
        Placed {
            size: (780.0, 660.0),
            position: (1116.0, 210.0)
        }
    );
    assert_eq!(
        fit([100.0, 50.0, 600.0, 500.0]),
        Placed {
            size: (640.0, 520.0),
            position: (36.0, 50.0)
        }
    );
}
