//! `command_list.rs` names exactly the `tauri_host` commands.

use std::collections::BTreeSet;
use std::path::Path;

#[path = "../src/command_list.rs"]
mod command_list;

#[test]
fn the_published_list_is_the_command_set() {
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tauri_host");
    let mut found = BTreeSet::new();
    for entry in std::fs::read_dir(sources).expect("the tauri_host sources") {
        let text = std::fs::read_to_string(entry.expect("entry").path()).expect("source");
        for after in text.split("#[tauri::command").skip(1) {
            let name = after.split_once("fn ").expect("a command is a function").1;
            let end = name.find(['(', '<']).expect("a parameter list");
            found.insert(name[..end].to_owned());
        }
    }
    let listed: BTreeSet<String> = command_list::COMMANDS
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    assert_eq!(listed, found);
}
