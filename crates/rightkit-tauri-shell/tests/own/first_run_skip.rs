//! A skipped first run neither stands in for the main window nor opens: `FirstRun::intercept` and
//! `FirstRun::open` under a real Wry app, with setup published as not done.
//!
//! `harness = false`: the event loop must run on the main thread on macOS.

use std::sync::mpsc;
use std::time::Duration;

use rightkit_tauri_shell::carry_on::CarryOn;
use rightkit_tauri_shell::first_run::{FirstRun, FirstRunOptions};
use rightkit_tauri_shell::{lifecycle, Shell};
use tauri::test::{mock_context, noop_assets};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, Wry};

const NAME: &str = "a_skipped_first_run_opens_no_window";
const DEADLINE: Duration = Duration::from_secs(30);

static FIRST_RUN: FirstRun = FirstRun::new(FirstRunOptions {
    label: "welcome",
    title: "welcome",
    page: "index.html",
    size: (320.0, 240.0),
    min_size: (200.0, 150.0),
    margin: 0.0,
    reserved_height: 0.0,
    main_label: "main",
    done: || Some(false),
    deadline: Duration::from_secs(1),
    poll: Duration::from_millis(10),
    unfinished: "unfinished",
    carry_on: CarryOn(|_, _| {}),
    create_failed: |_| {},
    shown: |_, _| {},
    open_main: |_, _| {},
})
.skip_when(|| true);

fn on_main<T: Send + 'static>(
    app: &AppHandle<Wry>,
    f: impl FnOnce(&AppHandle<Wry>) -> T + Send + 'static,
) -> T {
    let (tx, rx) = mpsc::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(f(&handle));
    })
    .expect("main thread");
    rx.recv_timeout(DEADLINE).expect("main thread answer")
}

fn journey(app: &AppHandle<Wry>) {
    assert!(
        !on_main(app, |app| FIRST_RUN.intercept(app, &None)),
        "a skipped first run stood in for the main window"
    );
    FIRST_RUN.open(app, None).expect("open");
    // Queued behind whatever `open` asked of the main thread.
    assert!(on_main(app, |app| {
        app.get_webview_window("welcome").is_none() && app.get_webview_window("main").is_some()
    }));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return;
    }
    // A window comes up behind everything and takes no focus.
    lifecycle::set_owner_reveal(|| (false, true));
    let dir = tempfile::tempdir().expect("temp dir");
    let shell = Shell::builder("rk-first-run-skip")
        .single_instance(false)
        .state_dir(dir.path().join("state"))
        .build();
    let mut context = mock_context::<Wry, _>(noop_assets());
    context.config_mut().identifier = "app.rightkit.firstrunskiptest".into();
    let app = tauri::Builder::default()
        .plugin(shell.lifecycle_plugin())
        .build(context)
        .expect("app");
    // No Dock icon, no menu bar and never the front app: the person is working.
    #[cfg(target_os = "macos")]
    let app = {
        let mut app = app;
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        app
    };
    WebviewWindowBuilder::new(app.handle(), "main", WebviewUrl::App("index.html".into()))
        .visible(false)
        .focused(false)
        .data_directory(dir.path().join("webview"))
        .build()
        .expect("main window");

    let handle = app.handle().clone();
    std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| journey(&handle)));
        let _ = dir.close();
        let code = if outcome.is_ok() {
            println!("test {NAME} ... ok");
            0
        } else {
            println!("test {NAME} ... FAILED");
            101
        };
        std::process::exit(code);
    });
    app.run(|_, _| {});
}
