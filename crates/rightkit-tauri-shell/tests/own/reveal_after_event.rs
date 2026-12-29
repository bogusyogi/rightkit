//! macOS: a Dock reopen brings a `DestroyOnHide` app's main window back (#2709). Building it inside
//! the run event deadlocked on Tauri's plugin lock. A real Wry app under the shell plugin, asked
//! through the app delegate as AppKit asks it.
//!
//! `harness = false`: the event loop must run on the main thread on macOS.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    macos::main();
}

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use block2::RcBlock;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, MainThreadMarker};
    use objc2_app_kit::NSApplication;
    use rightkit_tauri_shell::{lifecycle, Shell, WebviewLifecycle};
    use tauri::test::{mock_context, noop_assets};
    use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, Wry};

    const NAME: &str = "reopen_brings_a_destroyed_main_window_back";
    const DEADLINE: Duration = Duration::from_secs(30);

    fn has_main(app: &AppHandle<Wry>) -> bool {
        let (tx, rx) = mpsc::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let _ = tx.send(handle.get_webview_window("main").is_some());
        })
        .expect("main thread");
        // A deadlocked main thread never answers.
        rx.recv_timeout(DEADLINE).expect("main thread answer")
    }

    /// Ask as a Dock click does. Posted to the main queue: Tauri's event loop cannot be entered
    /// from inside one of its own tasks.
    fn dock_reopen() {
        let block = RcBlock::new(|| {
            let mtm = MainThreadMarker::new().expect("main thread");
            let ns_app = NSApplication::sharedApplication(mtm);
            let delegate: *mut AnyObject = unsafe { msg_send![&*ns_app, delegate] };
            assert!(!delegate.is_null(), "no app delegate");
            // SAFETY: the delegate tao installed implements this AppKit method.
            let _: bool = unsafe {
                msg_send![delegate, applicationShouldHandleReopen: &*ns_app, hasVisibleWindows: false]
            };
        });
        // SAFETY: the main queue exists for the life of the process and copies the block.
        unsafe {
            let queue: *mut AnyObject = msg_send![class!(NSOperationQueue), mainQueue];
            let () = msg_send![queue, addOperationWithBlock: &*block];
        }
    }

    fn journey(app: &AppHandle<Wry>) {
        assert!(!has_main(app), "the main window must start destroyed");
        dock_reopen();
        let end = Instant::now() + DEADLINE;
        while !has_main(app) {
            assert!(Instant::now() < end, "the main window did not come back");
            std::thread::yield_now();
        }
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.iter().any(|a| a == "--list") {
            if !args.iter().any(|a| a == "--ignored") {
                println!("{NAME}: test");
            }
            return;
        }
        // The window comes up behind everything and takes no focus.
        lifecycle::set_owner_reveal(|| (false, true));
        let dir = tempfile::tempdir().expect("temp dir");
        let shell = Shell::builder("rk-reveal-after-event")
            .single_instance(false)
            .webview_lifecycle(WebviewLifecycle::DestroyOnHide)
            .state_dir(dir.path().join("state"))
            .build();
        let mut context = mock_context::<Wry, _>(noop_assets());
        context.config_mut().identifier = "app.rightkit.revealaftereventtest".into();
        let mut app = tauri::Builder::default()
            .plugin(shell.lifecycle_plugin())
            .build(context)
            .expect("app");
        // No Dock icon, no menu bar and never the front app: the person is working.
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        // Stays open so the app has a window while `main` does not exist.
        WebviewWindowBuilder::new(app.handle(), "anchor", WebviewUrl::App("index.html".into()))
            .visible(false)
            .focused(false)
            .build()
            .expect("anchor window");

        let handle = app.handle().clone();
        std::thread::spawn(move || {
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| journey(&handle)));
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
}
