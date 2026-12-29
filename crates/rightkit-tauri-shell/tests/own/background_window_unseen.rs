//! macOS: a window of a background session is on nobody's screen and its page still draws. It was
//! opaque below the other windows, so it flashed up on a free desktop and while it was maximized.
//! Transparent alone stops the page: macOS calls such a window covered.
//!
//! `harness = false`: the event loop must run on the main thread on macOS.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSWindow;
    use objc2_foundation::NSString;
    use rightkit_tauri_shell::{lifecycle, windows, Shell};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use tauri::test::{mock_context, noop_assets};
    use tauri::{AppHandle, WebviewUrl, WebviewWindow, Wry};

    const NAME: &str = "a_background_window_is_never_seen_and_keeps_drawing";
    const DEADLINE: Duration = Duration::from_secs(30);
    /// Counts the frames it draws in its title.
    const PAGE: &str = "<!doctype html><title>0</title><script>let n=0;\
        const f=()=>{document.title=String(++n);requestAnimationFrame(f)};f()</script>";

    #[derive(Debug)]
    struct Seen {
        alpha: f64,
        ordered_in: bool,
        width: f64,
        frames: u64,
    }

    fn on_view<T: Send + 'static>(
        window: &WebviewWindow<Wry>,
        read: impl FnOnce(&AnyObject, &NSWindow) -> T + Send + 'static,
    ) -> T {
        let (told, hears) = mpsc::channel();
        window
            .with_webview(move |platform| {
                // SAFETY: the window's live WKWebView and NSWindow, used on their main thread.
                let (view, native) = unsafe {
                    (
                        &*platform.inner().cast::<AnyObject>(),
                        &*platform.ns_window().cast::<NSWindow>(),
                    )
                };
                let _ = told.send(read(view, native));
            })
            .expect("with_webview");
        hears.recv_timeout(DEADLINE).expect("the main thread")
    }

    fn seen(window: &WebviewWindow<Wry>) -> Seen {
        on_view(window, |view, native| {
            // SAFETY: `title` is a plain property of a WKWebView.
            let title: Option<Retained<NSString>> = unsafe { msg_send![view, title] };
            Seen {
                alpha: native.alphaValue(),
                ordered_in: native.isVisible(),
                width: native.frame().size.width,
                frames: title.and_then(|t| t.to_string().parse().ok()).unwrap_or(0),
            }
        })
    }

    fn wait(window: &WebviewWindow<Wry>, what: &str, done: impl Fn(&Seen) -> bool) -> Seen {
        let end = Instant::now() + DEADLINE;
        loop {
            let now = seen(window);
            assert!(
                !now.ordered_in || now.alpha == 0.0,
                "on screen and visible: {now:?}"
            );
            if done(&now) {
                return now;
            }
            assert!(Instant::now() < end, "{what}: {now:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn journey(app: &AppHandle<Wry>) {
        let window = windows::builder(app, "main", WebviewUrl::App("index.html".into()))
            .inner_size(500.0, 400.0)
            .visible(false)
            .build()
            .expect("window");
        // The window's own first load is over before the page replaces it.
        std::thread::sleep(Duration::from_secs(1));
        on_view(&window, |view, _| {
            // SAFETY: a documented WKWebView method; the navigation it returns is dropped.
            let _: Option<Retained<AnyObject>> = unsafe {
                msg_send![view, loadHTMLString: &*NSString::from_str(PAGE), baseURL: None::<&AnyObject>]
            };
        });
        windows::reveal(app, None);
        let shown = wait(&window, "the page never drew", |now| {
            now.ordered_in && now.frames > 30
        });
        window.maximize().expect("maximize");
        wait(&window, "the page stopped once maximized", |now| {
            now.width > shown.width && now.frames > shown.frames + 60
        });
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.iter().any(|arg| arg == "--list") {
            if !args.iter().any(|arg| arg == "--ignored") {
                println!("{NAME}: test");
            }
            return;
        }
        lifecycle::set_owner_reveal(|| (false, true));
        let dir = tempfile::tempdir().expect("temp dir");
        let shell = Shell::builder("rk-background-window")
            .single_instance(false)
            .state_dir(dir.path().join("state"))
            .build();
        let mut context = mock_context::<Wry, _>(noop_assets());
        context.config_mut().identifier = "app.rightkit.backgroundwindowtest".into();
        let mut app = tauri::Builder::default()
            .plugin(shell.lifecycle_plugin())
            .build(context)
            .expect("app");
        // No Dock icon, no menu bar and never the front app: the person is working.
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        let handle = app.handle().clone();
        std::thread::spawn(move || {
            let outcome =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| journey(&handle)));
            let _ = dir.close();
            let (said, code) = if outcome.is_ok() {
                ("ok", 0)
            } else {
                ("FAILED", 101)
            };
            println!("test {NAME} ... {said}");
            std::process::exit(code);
        });
        app.run(|_, _| {});
    }
}
