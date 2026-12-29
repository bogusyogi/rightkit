//! End to end: `tree_members` lists what the leader started, never the console host Windows
//! attaches to the leader itself (bogusyogi/rightkit#1507).

#![cfg(windows)]

use rightkit_child_process::{process_table, OwnedCommand};
use std::time::{Duration, Instant};

#[test]
fn tree_members_omits_the_leaders_console_host() {
    let mut command = OwnedCommand::new("cmd.exe");
    command
        .command_mut()
        .args(["/d", "/c", "ping -n 30 127.0.0.1 >NUL"]);
    let mut child = command.spawn().expect("spawn cmd");
    let leader = child.id();

    // Wait until both the console host and `ping` are there.
    let deadline = Instant::now() + Duration::from_secs(20);
    let (host, ping) = loop {
        let table = process_table().expect("process table");
        let child_of_leader = |name: &str| {
            table.iter().find_map(|e| {
                let line = e.command_line.as_deref()?.to_ascii_lowercase();
                (e.parent_pid == leader && line.contains(name)).then_some(e.pid)
            })
        };
        if let (Some(host), Some(ping)) = (child_of_leader("conhost.exe"), child_of_leader("ping"))
        {
            break (host, ping);
        }
        assert!(Instant::now() < deadline, "no conhost and ping under cmd");
        std::thread::sleep(Duration::from_millis(100));
    };

    let members = child.tree_members().expect("tree members");
    child.terminate_tree().expect("terminate");
    assert!(members.contains(&ping), "{members:?} has no ping {ping}");
    assert!(!members.contains(&host), "{members:?} has conhost {host}");
}
