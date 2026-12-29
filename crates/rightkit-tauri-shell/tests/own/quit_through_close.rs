//! macOS: with `quit_through_close` a `SIGTERM` and AppKit's `terminate:` (Dock Quit, log out) close the
//! main window as a user does, so the app can refuse them, and the app exits once the window is gone
//! though another window is still open. A real Wry app under the shell plugin, asked for real.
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use rightkit_tauri_shell::{lifecycle, Shell};
    use tauri::test::{mock_context, noop_assets};
    use tauri::{RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent, Wry};

    const NAME: &str = "a_terminate_request_closes_the_main_window_and_then_quits";

    static CLOSES: AtomicUsize = AtomicUsize::new(0);
    const STEP: Duration = Duration::from_secs(20);

    fn sigterm() {
        // SAFETY: signals this process only.
        assert_eq!(unsafe { libc::kill(libc::getpid(), libc::SIGTERM) }, 0);
    }

    /// What Dock Quit and a log out end up calling, from the run loop as they do.
    fn app_kit_terminate() {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send, sel};
        // SAFETY: `sharedApplication` exists once the event loop runs, and the selector is sent on the
        // main thread with no argument, which `terminate:` allows.
        unsafe {
            let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
            let none: Option<&AnyObject> = None;
            let _: () = msg_send![
                &*app,
                performSelectorOnMainThread: sel!(terminate:),
                withObject: none,
                waitUntilDone: false
            ];
        }
    }

    fn ask_and_wait(what: &str, ask: fn(), closes: usize) {
        ask();
        let start = Instant::now();
        while CLOSES.load(Ordering::SeqCst) < closes {
            if start.elapsed() > STEP {
                eprintln!("{what} sent no close request to the main window");
                std::process::exit(101);
            }
            std::thread::sleep(Duration::from_millis(20));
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
        // The windows stay hidden and take no focus.
        lifecycle::set_owner_reveal(|| (false, true));
        let dir = tempfile::tempdir().expect("temp dir");
        let shell = Shell::builder("rk-quit-through-close")
            .single_instance(false)
            .quit_through_close(true)
            .state_dir(dir.path().join("state"))
            .build();
        let mut context = mock_context::<Wry, _>(noop_assets());
        context.config_mut().identifier = "app.rightkit.quitthroughclosetest".into();
        let mut app = tauri::Builder::default()
            .plugin(shell.lifecycle_plugin())
            .build(context)
            .expect("app");
        // No Dock icon, no menu bar and never the front app: the person is working.
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        for label in ["main", "other"] {
            WebviewWindowBuilder::new(app.handle(), label, WebviewUrl::App("index.html".into()))
                .visible(false)
                .focused(false)
                .build()
                .expect("window");
        }
        let mut started = false;
        app.run(move |_, event| match event {
            RunEvent::Ready if !started => {
                started = true;
                std::thread::spawn(|| {
                    // The signal handler is installed on a task that Ready started.
                    std::thread::sleep(Duration::from_secs(1));
                    // The first two are refused: still here. The third is let through and ends the process.
                    ask_and_wait("SIGTERM", sigterm, 1);
                    std::thread::sleep(Duration::from_millis(500));
                    ask_and_wait("terminate:", app_kit_terminate, 2);
                    std::thread::sleep(Duration::from_millis(500));
                    ask_and_wait("terminate: again", app_kit_terminate, 3);
                    std::thread::sleep(STEP);
                    eprintln!("the main window closed but the app did not exit");
                    std::process::exit(101);
                });
            }
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::CloseRequested { api, .. },
                ..
            } if label == "main" => {
                if CLOSES.fetch_add(1, Ordering::SeqCst) < 2 {
                    api.prevent_close();
                }
            }
            RunEvent::Exit => {
                if CLOSES.load(Ordering::SeqCst) != 3 {
                    eprintln!("the app exited without the main window agreeing");
                    std::process::exit(101);
                }
                println!("test {NAME} ... ok");
            }
            _ => {}
        });
    }
}
