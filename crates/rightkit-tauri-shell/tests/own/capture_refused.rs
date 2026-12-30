//! A webview the shell builds refuses the camera and the microphone, unless the host allowed the app's
//! own pages that one. Real WKWebViews with WebKit's mock capture devices: no camera and no system
//! prompt, so the only thing that can refuse is the window's own permission handler. wry grants a
//! capture request when a webview has none.
//!
//! `harness = false`: the event loop must run on the main thread on macOS.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    mac::main()
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, sel};
    use objc2_foundation::{NSString, NSURL};
    use rightkit_tauri_shell::{content_webview, lifecycle, windows, ContentWebviewSpec, Shell};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use tauri::test::{mock_context, noop_assets};
    use tauri::webview::PermissionKind;
    use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, Wry};

    const NAME: &str = "capture_is_refused_unless_the_host_allowed_it";
    const DEADLINE: Duration = Duration::from_secs(60);
    const ORIGIN: &str = "https://content.example";

    /// The app's own pages in an app window.
    const APP: &str = "tauri://localhost";
    /// The origin the content window may open as a popup.
    const POPUP: &str = "https://popup.example";

    /// Asks for one device (`video` or `audio`) and says what it got in the document's title.
    fn page(device: &str) -> String {
        format!(
            "<!doctype html><title></title><script>const say=a=>document.title=a;\
             if(!navigator.mediaDevices)say('no-mediaDevices');\
             else navigator.mediaDevices.getUserMedia({{{device}:true}}).then(()=>say('granted'),e=>say(e.name))\
             </script>"
        )
    }

    /// Turns on WebKit's mock devices and loads the asking page as `origin`, with no network.
    fn load(window: &WebviewWindow<Wry>, origin: &'static str, device: &str) {
        let page = page(device);
        window
            .with_webview(move |platform| {
                // SAFETY: `inner` is the window's live WKWebView and this runs on its main thread.
                // Each private setting is set only where the object answers to it.
                unsafe {
                    let webview = &*platform.inner().cast::<AnyObject>();
                    let configuration: Retained<AnyObject> = msg_send![webview, configuration];
                    let preferences: Retained<AnyObject> = msg_send![&*configuration, preferences];
                    let knows: bool = msg_send![&*preferences, respondsToSelector: sel!(_setMockCaptureDevicesEnabled:)];
                    assert!(knows, "this WebKit has no mock capture devices");
                    let () = msg_send![&*preferences, _setMockCaptureDevicesEnabled: true];
                    let () = msg_send![&*preferences, setJavaScriptCanOpenWindowsAutomatically: true];
                    // WebKit holds a capture request until its page is visible, and macOS calls a window
                    // that another one covers hidden: without this the page answers only when uncovered.
                    let knows: bool = msg_send![webview, respondsToSelector: sel!(_setWindowOcclusionDetectionEnabled:)];
                    assert!(knows, "this WebKit cannot ignore a covering window");
                    let () = msg_send![webview, _setWindowOcclusionDetectionEnabled: false];
                    // It looks again only when the view itself is hidden or shown.
                    let () = msg_send![webview, setHidden: true];
                    let () = msg_send![webview, setHidden: false];
                    let base = NSURL::URLWithString(&NSString::from_str(origin)).expect("base url");
                    let page = NSString::from_str(&page);
                    let _: Option<Retained<AnyObject>> =
                        msg_send![webview, loadHTMLString: &*page, baseURL: &*base];
                }
            })
            .expect("with_webview");
    }

    fn title(window: &WebviewWindow<Wry>) -> String {
        let (told, hears) = mpsc::channel();
        window
            .with_webview(move |platform| {
                // SAFETY: as in `load`.
                let title: Option<Retained<NSString>> = unsafe {
                    let webview = &*platform.inner().cast::<AnyObject>();
                    msg_send![webview, title]
                };
                let _ = told.send(title.map(|title| title.to_string()).unwrap_or_default());
            })
            .expect("with_webview");
        hears.recv_timeout(DEADLINE).expect("the title")
    }

    /// Loads the asking page in `window` as `origin` and waits for what it got.
    fn asked(window: &WebviewWindow<Wry>, origin: &'static str, device: &str) -> String {
        // The window's own first load is over before the page replaces it.
        std::thread::sleep(Duration::from_secs(1));
        load(window, origin, device);
        let end = Instant::now() + DEADLINE;
        loop {
            let said = title(window);
            if !said.is_empty() {
                return said;
            }
            assert!(Instant::now() < end, "the page never answered");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The window whose label starts with `prefix`, once it is there.
    fn opened(app: &AppHandle<Wry>, prefix: &str) -> WebviewWindow<Wry> {
        let end = Instant::now() + DEADLINE;
        loop {
            let found = app
                .webview_windows()
                .into_iter()
                .find(|(label, _)| label.starts_with(prefix));
            if let Some((_, window)) = found {
                return window;
            }
            assert!(
                Instant::now() < end,
                "the popup never opened as a window of the shell"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn app_window(app: &AppHandle<Wry>, label: &str) -> WebviewWindow<Wry> {
        let window = windows::builder(app, label, WebviewUrl::App("index.html".into()))
            .visible(false)
            .build()
            .expect("app window");
        windows::reveal(app, Some(label));
        window
    }

    fn journey(app: &AppHandle<Wry>) {
        let spec = ContentWebviewSpec::new("content", &format!("{ORIGIN}/"))
            .allow_origin(ORIGIN)
            .popup_origin(POPUP)
            .app_acl_manifest(true);
        let label = content_webview::open(app, &spec).expect("open the content window");
        let content = app.get_webview_window(&label).expect("the window");
        assert_eq!(
            asked(&content, ORIGIN, "video"),
            "NotAllowedError",
            "a content window asking for the camera the host allowed its own pages"
        );
        content
            .eval("window.open('https://popup.example/','','width=400,height=300')")
            .expect("open a popup");
        assert_eq!(
            asked(&opened(app, "content-popup-"), POPUP, "video"),
            "NotAllowedError",
            "a popup of a content window asking for the camera"
        );
        assert_eq!(
            asked(&app_window(app, "allowed"), APP, "video"),
            "granted",
            "the app's own page asking for the camera the host allowed"
        );
        assert_eq!(
            asked(&app_window(app, "refused"), APP, "audio"),
            "NotAllowedError",
            "the app's own page asking for the microphone the host did not allow"
        );
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.iter().any(|arg| arg == "--list") {
            if !args.iter().any(|arg| arg == "--ignored") {
                println!("{NAME}: test");
            }
            return;
        }
        // Every window is ordered back and transparent, and takes no focus.
        lifecycle::set_owner_reveal(|| (false, true));
        let dir = tempfile::tempdir().expect("temp dir");
        let shell = Shell::builder("rk-capture")
            .single_instance(false)
            .allow_capture(PermissionKind::Camera)
            .state_dir(dir.path().join("state"))
            .build();
        let mut context = mock_context::<Wry, _>(noop_assets());
        context.config_mut().identifier = "app.rightkit.capturetest".into();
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
