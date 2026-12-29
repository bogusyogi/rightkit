//! `command_list.rs` names exactly the commands `handler!` registers.

use std::collections::BTreeSet;

#[path = "../../src/command_list.rs"]
mod command_list;

#[test]
fn the_published_list_is_the_registered_set() {
    let registered: BTreeSet<&str> = include_str!("../../src/lib.rs")
        .lines()
        .map(|line| line.trim().trim_end_matches(','))
        .filter_map(|line| line.strip_prefix("$crate::"))
        .filter(|path| !path.contains(['!', '[', ' ']))
        .filter_map(|path| path.rsplit("::").next())
        .collect();
    let listed: BTreeSet<&str> = command_list::GROUPS
        .iter()
        .flat_map(|(_, _, commands)| commands.iter().copied())
        .collect();
    assert_eq!(listed, registered);
}
