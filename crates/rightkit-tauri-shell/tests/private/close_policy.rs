use super::*;

const VALUES: CloseValues<'static> = CloseValues {
    quit: "quit",
    minimize: "minimize",
};

#[test]
fn main_window_close_policy_matches_selected_behavior() {
    let close = |label, behavior| decide(label, "main", behavior, &VALUES, false);
    assert_eq!(close("main", "minimize"), CloseDecision::Hide);
    assert_eq!(close("settings", "minimize"), CloseDecision::Allow);
    assert_eq!(close("main", "destroy"), CloseDecision::Allow);
    assert_eq!(close("main", "quit"), CloseDecision::Quit);
    assert_eq!(close("settings", "quit"), CloseDecision::Allow);
}
