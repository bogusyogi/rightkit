//! A host that never calls `set_owner_reveal` and names the tester only to
//! `session_launch::launch`: the window is never opened for the person.
//!
//! `harness = false`: a real Wry app must be built on the main thread on macOS. The fact is
//! process-wide, so each case runs in a process of its own.

use std::sync::atomic::{AtomicBool, Ordering};

use rightkit_tauri_shell::pending_route::PendingRoute;
use rightkit_tauri_shell::session_launch::{self, LaunchFacts, LaunchHost};
use rightkit_tauri_shell::{lifecycle, Shell};
use tauri::test::{mock_context, noop_assets};
use tauri::Wry;

const NAME: &str = "a_tester_named_at_launch_alone_is_hidden";
const CASE: &str = "RK_UNSET_OWNER_LAUNCH_CASE";

static OPENED: AtomicBool = AtomicBool::new(false);

const HOST: LaunchHost = LaunchHost {
    accessory: |_| {},
    create: |_| {},
    open: |_, _| OPENED.store(true, Ordering::SeqCst),
    listen: |_| {},
    bottom_failed: |_| {},
};

fn case(owner_session: bool) {
    let dir = tempfile::tempdir().expect("temp dir");
    let shell = Shell::builder("rk-unset-launch")
        .single_instance(false)
        .state_dir(dir.path().join("state"))
        .build();
    let mut context = mock_context::<Wry, _>(noop_assets());
    context.config_mut().identifier = "app.rightkit.unsetownerlaunchtest".into();
    let app = tauri::Builder::default()
        .plugin(shell.lifecycle_plugin())
        .manage(PendingRoute::default())
        .build(context)
        .expect("app");
    assert!(!lifecycle::qa_hidden());

    session_launch::launch(
        app.handle(),
        LaunchFacts {
            label: "main",
            owner_session,
            test_session: !owner_session,
            background: false,
            page: None,
        },
        &HOST,
    );

    assert!(lifecycle::qa_hidden() && lifecycle::qa_background());
    assert!(!OPENED.load(Ordering::SeqCst), "opened for the person");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return;
    }
    std::env::remove_var("RIGHTKIT_QA_HIDDEN");
    if let Ok(name) = std::env::var(CASE) {
        case(name == "owner");
        return;
    }
    let program = std::env::current_exe().expect("test program");
    for name in ["owner", "test"] {
        let status = std::process::Command::new(&program)
            .env(CASE, name)
            .status()
            .expect("case process");
        assert!(status.success(), "{name} session: {status}");
    }
    println!("test {NAME} ... ok");
}
