//! A close approval from `rk_shell_force_close` belongs to the window that asked for it (#1685).
//! Real Wry windows under the shell plugin with a close hook that always defers: the approval is
//! used once, a repeated request leaves one, and a window destroyed with an approval outstanding
//! does not hand it to a later window with the same label.
//!
//! `harness = false`: the event loop must run on the main thread on macOS.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_tauri_shell::{commands, CloseDecision, Shell, ShellState};
use tauri::test::{mock_context, noop_assets};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri::{WindowEvent, Wry};

const NAME: &str = "close_approval_belongs_to_its_window";
const LABEL: &str = "editor";
const DEADLINE: Duration = Duration::from_secs(30);

/// A window to force-close from inside its own `Destroyed` event, and the approvals seen then.
#[derive(Default)]
struct Probe {
    armed: Mutex<Option<WebviewWindow<Wry>>>,
    seen: Mutex<Option<Vec<String>>>,
}

fn approvals(app: &AppHandle<Wry>) -> Vec<String> {
    app.state::<ShellState>()
        .close_approved
        .lock()
        .expect("approvals")
        .clone()
}

fn force_close(window: &WebviewWindow<Wry>) {
    commands::rk_shell_force_close(
        window.as_ref().clone(),
        window.as_ref().window(),
        window.state::<ShellState>(),
    )
    .expect("force close");
}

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

/// Poll on the main thread, so every event handler that was running has finished.
fn wait_for(
    app: &AppHandle<Wry>,
    what: &str,
    ready: impl Fn(&AppHandle<Wry>) -> bool + Clone + Send + 'static,
) {
    let end = Instant::now() + DEADLINE;
    while !on_main(app, ready.clone()) {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::yield_now();
    }
}

fn open(app: &AppHandle<Wry>, data: &std::path::Path, label: &str) -> WebviewWindow<Wry> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .visible(false)
        .focused(false)
        .data_directory(data.to_path_buf())
        .build()
        .expect("window")
}

/// Ask the window to close as the person would, and require the hook to hold it open.
fn close_is_deferred(app: &AppHandle<Wry>, asked: &Arc<AtomicUsize>, window: &WebviewWindow<Wry>) {
    let expected = asked.load(Ordering::SeqCst) + 1;
    let target = window.clone();
    on_main(app, move |_| target.close().expect("close"));
    let calls = Arc::clone(asked);
    wait_for(app, "the close hook to be asked", move |app| {
        calls.load(Ordering::SeqCst) == expected || app.get_webview_window(LABEL).is_none()
    });
    assert!(
        asked.load(Ordering::SeqCst) == expected
            && on_main(app, |app| app.get_webview_window(LABEL).is_some()),
        "the window closed without asking the close hook"
    );
}

fn gone(app: &AppHandle<Wry>) {
    wait_for(app, "the window to go", |app| {
        app.get_webview_window(LABEL).is_none()
    });
}

fn journey(app: &AppHandle<Wry>, data: &std::path::Path, asked: &Arc<AtomicUsize>, probe: &Probe) {
    // Deferred close, then the app approves it, twice over.
    let first = open(app, data, LABEL);
    close_is_deferred(app, asked, &first);
    let target = first.clone();
    let pending = on_main(app, move |app| {
        force_close(&target);
        force_close(&target);
        approvals(app)
    });
    assert_eq!(
        pending,
        [LABEL],
        "a repeated request adds no second approval"
    );
    gone(app);
    assert_eq!(
        asked.load(Ordering::SeqCst),
        1,
        "an approved close skips the hook"
    );
    assert!(
        on_main(app, approvals).is_empty(),
        "the approval is used up"
    );

    // A replacement with the same label asks the hook again. It is then destroyed, and approved
    // while the shell has yet to see the destruction: no close request will use that approval.
    let second = open(app, data, LABEL);
    close_is_deferred(app, asked, &second);
    *probe.armed.lock().expect("probe") = Some(second.clone());
    on_main(app, move |_| second.destroy().expect("destroy"));
    gone(app);
    assert_eq!(
        probe.seen.lock().expect("probe").as_deref(),
        Some(&[LABEL.to_owned()][..]),
        "the approval was outstanding when the window was destroyed"
    );
    assert!(
        on_main(app, approvals).is_empty(),
        "destruction drops the approval"
    );

    let third = open(app, data, LABEL);
    close_is_deferred(app, asked, &third);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("{NAME}: test");
        }
        return;
    }

    let dir = tempfile::tempdir().expect("temp dir");
    let data = dir.path().join("webview");
    let asked = Arc::new(AtomicUsize::new(0));
    let probe = Arc::new(Probe::default());

    // Registered before the shell, so it sees `Destroyed` before the shell does.
    let seen_by = Arc::clone(&probe);
    let probe_plugin = tauri::plugin::Builder::<Wry>::new("close-approval-probe")
        .on_event(move |app, event| {
            if let RunEvent::WindowEvent {
                label,
                event: WindowEvent::Destroyed,
                ..
            } = event
            {
                if label == LABEL {
                    let armed = seen_by.armed.lock().expect("probe").take();
                    if let Some(window) = armed {
                        force_close(&window);
                        *seen_by.seen.lock().expect("probe") = Some(approvals(app));
                    }
                }
            }
        })
        .build();
    let hook_calls = Arc::clone(&asked);
    let shell = Shell::builder("rk-close-approval")
        .single_instance(false)
        .never_show(true)
        .state_dir(dir.path().join("state"))
        .on_close_requested(move |_, label| {
            if label == LABEL {
                hook_calls.fetch_add(1, Ordering::SeqCst);
            }
            CloseDecision::Defer
        })
        .build();
    let mut context = mock_context::<Wry, _>(noop_assets());
    context.config_mut().identifier = "app.rightkit.closeapprovaltest".into();
    let app = tauri::Builder::default()
        .plugin(probe_plugin)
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
    // Stays open so closing the window under test never ends the app.
    open(app.handle(), &data, "anchor");

    let handle = app.handle().clone();
    std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            journey(&handle, &data, &asked, &probe)
        }));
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
