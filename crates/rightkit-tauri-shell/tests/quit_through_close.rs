//! macOS: with `quit_through_close` a `SIGTERM` closes the main window as a user does, so the app can
//! refuse it, and the app exits once the window is gone though another window is still open. A real
//! Wry app under the shell plugin, sent real signals.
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

    const NAME: &str = "a_terminate_signal_closes_the_main_window_and_then_quits";

    static CLOSES: AtomicUsize = AtomicUsize::new(0);
    const STEP: Duration = Duration::from_secs(20);

    fn terminate_and_wait(closes: usize) {
        // SAFETY: signals this process only.
        assert_eq!(unsafe { libc::kill(libc::getpid(), libc::SIGTERM) }, 0);
        let start = Instant::now();
        while CLOSES.load(Ordering::SeqCst) < closes {
            if start.elapsed() > STEP {
                eprintln!("SIGTERM {closes} sent no close request to the main window");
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
        let app = tauri::Builder::default()
            .plugin(shell.lifecycle_plugin())
            .build(context)
            .expect("app");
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
                    terminate_and_wait(1);
                    // Refused: still here. The next one is let through and ends the process.
                    std::thread::sleep(Duration::from_millis(500));
                    terminate_and_wait(2);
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
                if CLOSES.fetch_add(1, Ordering::SeqCst) == 0 {
                    api.prevent_close();
                }
            }
            RunEvent::Exit => {
                if CLOSES.load(Ordering::SeqCst) != 2 {
                    eprintln!("the app exited after a refused close");
                    std::process::exit(101);
                }
                println!("test {NAME} ... ok");
            }
            _ => {}
        });
    }
}
