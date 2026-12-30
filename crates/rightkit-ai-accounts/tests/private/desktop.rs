//! Which Claude Desktop slot counts as running.

use super::*;

/// The Claude in Claude's own folder holds one login: only that slot is running.
#[test]
fn claude_in_its_own_folder_counts_for_the_current_slot_only() {
    let running = [Instance {
        pid: 1,
        start_time: 1,
        kind: Kind::Slot("main".into()),
        exe: PathBuf::from("claude"),
        args: Vec::new(),
        env: BTreeMap::new(),
    }];
    let is_running = |name: &str| {
        let slot = Slot {
            name: name.into(),
            dir: PathBuf::from("/nonexistent").join(name),
        };
        slot_json(&slot, &running, "work")["running"] == true
    };
    assert!(is_running("work"), "the login in Claude's folder");
    assert!(
        !is_running("main"),
        "Main counted as running while another login runs"
    );
}
