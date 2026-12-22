//! Offline proof for `rightkit-mail-tauri` 0.1.1: the public API only. No window is opened.
use std::collections::BTreeSet;

use rightkit_mail_tauri::{command_names, invoke_handler, MailTauriConfig, StartupLock};

fn check(ok: bool, what: &str) {
    if !ok {
        eprintln!("FAIL {what}");
        std::process::exit(1);
    }
}

fn main() {
    // The handler builds, and the list it is made from names each command once.
    let _handler = invoke_handler();
    let names = command_names();
    let unique: BTreeSet<_> = names.iter().copied().collect();
    check(unique.len() == names.len(), "a command is listed twice");
    for name in [
        "list_accounts",
        "list_threads",
        "app_lock_status",
        "lock_app",
    ] {
        check(unique.contains(name), name);
    }
    let _config = |lock: StartupLock, status| {
        let _: bool = lock.locked;
        MailTauriConfig {
            main_label: "main",
            approval_title: "Approval needed",
            approval_body: "An agent is waiting for you.",
            startup_lock: status,
        }
    };
    println!("ok {} commands", names.len());
}
