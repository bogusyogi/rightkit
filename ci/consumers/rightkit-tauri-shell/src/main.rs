// rightkit-tauri-shell 0.8.7 consumed by exact registry pin, outside the workspace.
//
// Proves, through public API only and with default features:
// * navigation scheme rules: external_scheme_allowed admits only http, https and mailto, and
//   refuses other schemes and control characters; validate_internal_scheme lowercases a
//   well-formed scheme and refuses web and script schemes and malformed names;
// * caller/window ACL label rules (PK04/PK08): is_content_label matches a registered content
//   webview by exact label or `prefix-*` pattern, and never an app window label;
// * WebView2 profile policy (PK08-1): webview2_env::plan refuses remote-debugging and
//   no-sandbox browser arguments and joins benign arguments in order;
// * preview store (PK08-5): PreviewStore registers a document under a declared kind, serves it
//   by token, refuses an undeclared kind, and a revoked token no longer resolves.
// Does not prove: webview creation, IPC, windows, menus, the updater, or any Tauri runtime.
// The full caller decision needs a live webview URL, so only its pure label rule runs here.
// * external links: a URL with a space fails the command's shape rule, and a PolicyOpener passes
//   an allowed link on and refuses the rest (a recording opener, so nothing is launched);
// * named logs (feature `logs`): a log is tailed and cleared by name, a cut UTF-8 character is
//   dropped and an unknown name is refused. Reveal is not called: it opens the file manager.
// State: in memory, plus one directory under the system temp folder that is removed at the end;
// OS entropy is read for the preview token. No network, no process spawn, no user data.
use std::time::Instant;

use rightkit_tauri_shell::background_update::{status, BackgroundUpdateStatus};
use rightkit_tauri_shell::caller_gate::is_content_label;
use rightkit_tauri_shell::commands::external_url_shape_allowed;
use rightkit_tauri_shell::launch_origin::is_login_launch;
use rightkit_tauri_shell::logs_commands::{LogsConfig, LogsRuntime, NamedLog};
use rightkit_tauri_shell::nav::{external_scheme_allowed, validate_internal_scheme};
use rightkit_tauri_shell::opener::open_checked;
use rightkit_tauri_shell::os_settings::{settings_uri, Os, SettingsPane};
use rightkit_tauri_shell::preview::{PreviewStore, TOKEN_HEX_LEN};
use rightkit_tauri_shell::relaunch::{dispatch, relaunch_self, spawn, Protocol};
use rightkit_tauri_shell::webview2_env::{env_additional_browser_arguments, plan, ProfileEnv};
use rightkit_tauri_shell::{ExternalOpener, ExternalRefusal, PolicyOpener};

/// Records what would reach the OS: nothing is launched.
struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl ExternalOpener for Recorder {
    fn open(&self, target: &str) -> Result<(), String> {
        self.0.lock().expect("record").push(target.to_string());
        Ok(())
    }
}

fn main() {
    assert!(matches!(status(), BackgroundUpdateStatus::Idle));
    assert_eq!(
        settings_uri(SettingsPane::Microphone, Os::Windows).as_deref(),
        Some("ms-settings:privacy-microphone")
    );
    assert_eq!(
        settings_uri(SettingsPane::Microphone, Os::Macos).as_deref(),
        Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
    );

    assert!(is_login_launch(
        ["--login"],
        None,
        "--login",
        std::time::Duration::from_secs(60)
    ));
    assert!(!is_login_launch(
        ["--manual"],
        None,
        "--login",
        std::time::Duration::from_secs(60)
    ));
    // A1 public signatures only: never dispatch, spawn, or relaunch a live process here.
    let _dispatch = dispatch;
    let _spawn = spawn;
    let _relaunch = relaunch_self;
    assert!(
        external_scheme_allowed("https://example.test/guide"),
        "https is external"
    );
    assert!(
        external_scheme_allowed("  mailto:support@example.test"),
        "leading space is trimmed and mailto is external"
    );
    assert!(
        !external_scheme_allowed("javascript:alert(1)"),
        "javascript is never external"
    );
    assert!(
        !external_scheme_allowed("file:///fixture/readme.txt"),
        "file is never external"
    );
    assert!(
        !external_scheme_allowed("https://example.test/\u{7}"),
        "control characters are refused"
    );
    assert!(external_url_shape_allowed("https://example.test/a%20b"));
    assert!(
        !external_url_shape_allowed("https://example.test/a b"),
        "spaces are refused"
    );

    let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let gated = PolicyOpener::new(Recorder(opened.clone()), |url| {
        if url == "https://example.test/guide" {
            Ok(())
        } else {
            Err(ExternalRefusal("not allowed".into()))
        }
    });
    assert_eq!(open_checked(&gated, "https://example.test/guide"), Ok(()));
    assert_eq!(
        open_checked(&gated, "https://other.test/"),
        Err("not allowed".to_string())
    );
    assert_eq!(
        *opened.lock().expect("record"),
        ["https://example.test/guide"],
        "a refused link never reaches the opener"
    );

    assert_eq!(
        validate_internal_scheme("App-Shell"),
        Ok("app-shell".to_string()),
        "a well-formed scheme is lowercased"
    );
    assert!(
        validate_internal_scheme("https").is_err(),
        "https cannot be internal"
    );
    assert!(
        validate_internal_scheme("javascript").is_err(),
        "javascript cannot be internal"
    );
    assert!(
        validate_internal_scheme("1scheme").is_err(),
        "a scheme starts with a letter"
    );

    let content = vec!["html-content".to_string(), "doc-*".to_string()];
    assert!(
        is_content_label(&content, "html-content"),
        "exact content label matches"
    );
    assert!(
        is_content_label(&content, "doc-1"),
        "prefix content pattern matches"
    );
    assert!(
        !is_content_label(&content, "main"),
        "the app window is not content"
    );
    assert!(
        !is_content_label(&content, "settings"),
        "a trusted window is not content"
    );
    assert!(
        !is_content_label(&[], "doc-1"),
        "no registered content labels, no match"
    );

    for refused in [
        "--remote-debugging-port=9222",
        "--REMOTE-DEBUGGING-PIPE",
        "--no-sandbox",
    ] {
        assert!(
            plan(&ProfileEnv::new().arg(refused)).is_err(),
            "shell policy refuses {refused}"
        );
    }
    let planned = plan(&ProfileEnv::new().arg("--lang=en-GB")).expect("a benign argument plans");
    assert_eq!(
        planned,
        vec![(env_additional_browser_arguments(), "--lang=en-GB".to_string())]
    );

    let store = PreviewStore::new([("html", "default-src 'none'; img-src data:")])
        .expect("a declared preview kind builds a store");
    assert_eq!(store.kinds(), vec!["html"]);
    assert!(
        store.register("mdx", "<p>x</p>".to_string()).is_err(),
        "an undeclared preview kind is refused"
    );
    let token = store
        .register("html", "<p>preview</p>".to_string())
        .expect("a declared kind registers");
    assert_eq!(token.len(), TOKEN_HEX_LEN, "the token is full-length hex");
    let (kind, bytes) = store
        .lookup_at(&token, Instant::now())
        .expect("a live token resolves");
    assert_eq!(kind, "html");
    assert_eq!(&*bytes, b"<p>preview</p>");
    store.revoke(&token);
    assert!(
        store.lookup_at(&token, Instant::now()).is_none(),
        "a revoked token no longer resolves"
    );

    let dir = std::env::temp_dir().join(format!("rk-shell-consumer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("app.log");
    std::fs::write(&path, "first\n\u{e9}nd\n").expect("a scratch log");
    let config = LogsConfig::new("Consumer", "0.0.0", dir.join("events.jsonl"))
        .with_named_logs([NamedLog::new("app", &path)]);
    let logs = LogsRuntime::new(config).expect("a logs runtime");
    assert_eq!(logs.tail_named("app", 4).expect("a tail"), "nd\n");
    assert!(
        logs.tail_named("other", 4).is_err(),
        "unknown names are refused"
    );
    logs.clear_named("app").expect("a named clear");
    assert!(!path.exists(), "the named log is removed");
    assert_eq!(logs.tail_named("app", 4).expect("a missing log"), "");
    drop(logs);
    std::fs::remove_dir_all(&dir).expect("remove the scratch directory");

    println!("OK rightkit-tauri-shell 0.8.7 (registry consumer)");
}
