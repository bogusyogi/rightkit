// 26a: the owner door's `storage` order, end to end, on Linux.
//
// This executable is also the app. Started with RIGHTKIT_CONSUMER_DOOR_APP=open or =closed it is a real
// Tauri window (ui/index.html) hosting rightkit_control::builder(..).build(), and the harness half starts
// that app through rightkit_qa::owner_launch (the same launch an owner-door journey uses) and reads the page's
// localStorage with OwnerApp::storage.
//   open    names two keys with Control::readable_storage_keys: settings.panel (the page sets it) and
//           onboarding.done (the page never sets it)
//   closed  names none
// The page also holds auth.token, whose value is a secret that neither app may ever name or reveal.
// The owner door opens only for an owner pass: rightkit_qa::pass_mint::ensure_linux_pass mints one from
// RIGHTKIT_OWNER_KEY, a registered Linux lane key. Without it the scenarios fail as NOT COVERED.
//
// RunningApp::storage always sends {"key": <a string>}, so it cannot send a storage order with no key or with a
// key that is not a string. Those two orders (26a-storage-key-missing, 26a-storage-key-numeric) are sent by
// `storage_order`, which opens its own connection to the app's owner door with rightkit-daemon's Client, the
// client OwnerApp itself uses, and attaches the run's token the way OwnerApp does. It reads the door's refusal
// as a code and a message, so the scenarios compare each exactly. The door's words are those of
// rightkit-control 0.6.5 (src/service/owner.rs, readable_storage_key).
use crate::report::{ensure, expect_eq, Report, TempDir};
use rightkit_daemon::{Client, Suite};
use rightkit_qa::control::token;
use rightkit_qa::owner::Locator;
use rightkit_qa::owner_launch::{OwnerLaunch, RunningApp};
use rightkit_qa::pass_mint::ensure_linux_pass;
use rightkit_qa::process::Tracker;
use serde_json::Value;
use std::path::Path;

pub const ENV_APP: &str = "RIGHTKIT_CONSUMER_DOOR_APP";
const APP_OPEN: &str = "rkqa-consumer-open";
const APP_CLOSED: &str = "rkqa-consumer-closed";
const READABLE: &[&str] = &["settings.panel", "onboarding.done"];
// The two values ui/index.html stores.
const PANEL: &str = "compact-5d1e";
const SECRET: &str = "SECRET-b7f20c91-not-for-the-door";
const MARKER: &str = "#rk-ready";
// The app name rightkit-qa's OwnerApp connects as, and the one the owner door's allowlist names.
const CLIENT_APP: &str = "right-qa";
// The door's refusal of an order whose key is missing, empty or not a string: code bad_request.
const NEEDS_KEY: &str = "storage needs a non-empty 'key'";

/// The door's refusal of a key the app did not name readable: code not_allowed, the key by name, never a value.
fn not_readable(key: &str) -> String {
    format!("'{key}' is not a storage key this app names readable (Control::readable_storage_keys)")
}

pub fn serve_if_asked() {
    let Ok(which) = std::env::var(ENV_APP) else {
        return;
    };
    let (app, open) = match which.as_str() {
        "open" => (APP_OPEN, true),
        "closed" => (APP_CLOSED, false),
        other => {
            eprintln!("{ENV_APP}={other}: expected open or closed");
            std::process::exit(2);
        }
    };
    let control = rightkit_control::builder::<tauri::Wry>(app);
    let control = if open {
        control.readable_storage_keys(READABLE)
    } else {
        control
    };
    let outcome = tauri::Builder::default()
        .plugin(control.build())
        .run(tauri::generate_context!());
    if let Err(e) = outcome {
        eprintln!("the {app} window failed: {e}");
        std::process::exit(3);
    }
    std::process::exit(0);
}

pub fn run(report: &mut Report) {
    let root = match TempDir::new("rk-qa-door") {
        Ok(root) => root,
        Err(why) => {
            for name in [
                "26a-storage-allowed",
                "26a-storage-refused",
                "26a-storage-denied-key-named",
                "26a-storage-key-missing",
                "26a-storage-key-numeric",
                "26a-storage-no-readable-keys",
            ] {
                report.scenario(name, || Err(why.clone()));
            }
            return;
        }
    };
    let tracker = Tracker::new();
    let mut open = launch(APP_OPEN, "open", root.path(), &tracker);
    report.scenario("26a-storage-allowed", || allowed(&open));
    report.scenario("26a-storage-refused", || refused(&open));
    report.scenario("26a-storage-denied-key-named", || denied_key_named(&open));
    report.scenario("26a-storage-key-missing", || key_missing(&open));
    report.scenario("26a-storage-key-numeric", || key_numeric(&open));
    quit(&mut open);
    let mut closed = launch(APP_CLOSED, "closed", root.path(), &tracker);
    report.scenario("26a-storage-no-readable-keys", || nothing_readable(&closed));
    quit(&mut closed);
}

fn launch(app: &str, which: &str, root: &Path, tracker: &Tracker) -> Result<RunningApp, String> {
    ensure_linux_pass(app).map_err(|e| {
        format!(
            "NOT COVERED: no owner pass for {app}: {}. The owner door opens only for a pass signed by an owner key; the gate host gives this run RIGHTKIT_OWNER_KEY, a registered Linux lane key (rightkit-control README, The Linux key)",
            e.0
        )
    })?;
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut spec = OwnerLaunch::new(app, exe, root.join(format!("run-{which}")))
        .ready(Locator::css(MARKER))
        .env(vec![(ENV_APP.to_string(), which.to_string())], Vec::new());
    spec.window_label = Some("main".to_string());
    RunningApp::launch(spec, tracker)
        .map_err(|e| format!("the owner door of {app} did not open: {}", e.0))
}

fn quit(app: &mut Result<RunningApp, String>) {
    if let Ok(running) = app {
        let _ = running.quit();
    }
}

fn running(app: &Result<RunningApp, String>) -> Result<&RunningApp, String> {
    app.as_ref().map_err(|why| why.clone())
}

/// The page really holds the values these scenarios hide: its own marker says so. The marker is written by the
/// page's script, so it is also the proof that the script ran under the window's content security policy.
fn page_holds_its_values(app: &RunningApp) -> Result<(), String> {
    let marker = app
        .dom_one(&Locator::css(MARKER), None)
        .map_err(|e| format!("reading the page's marker: {}", e.0))?;
    ensure(
        marker.text.contains("panel=set") && marker.text.contains("token=set"),
        || format!("the page did not store its values: {:?}", marker.text),
    )
}

fn allowed(app: &Result<RunningApp, String>) -> Result<(), String> {
    let app = running(app)?;
    page_holds_its_values(app)?;
    let read = |key: &str| {
        app.storage(key, None)
            .map_err(|e| format!("storage({key:?}) was refused: {}", e.0))
    };
    expect_eq(
        "settings.panel",
        read("settings.panel")?,
        Some(PANEL.to_string()),
    )?;
    expect_eq(
        "settings.panel, read again",
        read("settings.panel")?,
        Some(PANEL.to_string()),
    )?;
    expect_eq(
        "onboarding.done, named but never set",
        read("onboarding.done")?,
        None,
    )
}

/// A refusal: an error that says `not_allowed` (or `bad_request` when `code` says so) and carries
/// no value the page holds.
fn refusal(app: &RunningApp, key: &str, code: &str) -> Result<(), String> {
    let text = match app.storage(key, None) {
        Ok(Some(value)) => {
            return Err(format!(
                "storage({key:?}) was answered with a value of {} bytes, not refused",
                value.len()
            ));
        }
        Ok(None) => {
            return Err(format!(
                "storage({key:?}) was answered with null, not refused"
            ))
        }
        Err(e) => e.0,
    };
    ensure(text.contains(code), || {
        format!("storage({key:?}) was refused, but not with {code}: {text}")
    })?;
    ensure(!text.contains(SECRET) && !text.contains(PANEL), || {
        format!("the refusal of {key:?} carries a value the page holds: {text}")
    })
}

fn refused(app: &Result<RunningApp, String>) -> Result<(), String> {
    let app = running(app)?;
    page_holds_its_values(app)?;
    for key in [
        "auth.token",
        "settings",
        "settings.panel.",
        "Settings.Panel",
        " settings.panel",
        "*",
    ] {
        refusal(app, key, "not_allowed")?;
    }
    refusal(app, "", "bad_request")
}

/// What the owner door answered to a `storage` order sent as it was written.
enum Answer {
    /// A reply. Its content is never kept: for these orders any reply at all is a failure.
    Reply,
    /// A refusal, as the door wrote it.
    Refused { code: String, message: String },
}

/// Sends one `storage` order with exactly `params`, plus the run's token, on a connection of its own to the
/// app's owner door: the same Suite, service and client name OwnerApp uses, and the token file the launch wrote.
fn storage_order(app: &RunningApp, params: Value) -> Result<Answer, String> {
    let secret = token::read_file(app.token_file())
        .map_err(|e| format!("reading the app's token file: {}", e.0))?;
    let suite = Suite::per_user_default().map_err(|e| format!("the suite root: {e}"))?;
    let client = Client::connect(&suite, app.service(), CLIENT_APP)
        .map_err(|e| format!("connecting to {}: {e}", app.service()))?;
    match client.call("storage", token::with_token(params, Some(secret.as_str()))) {
        Ok(_) => Ok(Answer::Reply),
        Err(e) => Ok(Answer::Refused {
            code: e.code,
            message: e.message,
        }),
    }
}

/// The order `params` is refused with exactly `code` and exactly `message`, and nothing else: not a reply, not
/// another code, not a message that says more or less, never a value the page holds.
fn refused_exactly(
    app: &RunningApp,
    what: &str,
    params: Value,
    code: &str,
    message: &str,
) -> Result<(), String> {
    match storage_order(app, params)? {
        Answer::Reply => Err(format!("storage with {what} was answered, not refused")),
        Answer::Refused {
            code: got_code,
            message: got_message,
        } => {
            expect_eq(
                &format!("the code of the refusal of storage with {what}"),
                got_code.as_str(),
                code,
            )?;
            expect_eq(
                &format!("the message of the refusal of storage with {what}"),
                got_message.as_str(),
                message,
            )?;
            ensure(
                !got_message.contains(SECRET) && !got_message.contains(PANEL),
                || format!("the refusal of storage with {what} carries a value the page holds"),
            )
        }
    }
}

/// The denied key, auth.token, is named in the refusal and its value is not: the open app's refusal is exactly
/// `not_allowed` and the message with the key in quotes, from the raw order and from RunningApp::storage.
fn denied_key_named(app: &Result<RunningApp, String>) -> Result<(), String> {
    let app = running(app)?;
    page_holds_its_values(app)?;
    let message = not_readable("auth.token");
    refused_exactly(
        app,
        "the key auth.token",
        serde_json::json!({"key": "auth.token"}),
        "not_allowed",
        &message,
    )?;
    let text = match app.storage("auth.token", None) {
        Ok(_) => return Err("storage(\"auth.token\") was answered, not refused".to_string()),
        Err(e) => e.0,
    };
    let want = format!("not_allowed: {message}");
    expect_eq(
        "the text RunningApp::storage gives for the refusal of auth.token",
        text.as_str(),
        want.as_str(),
    )
}

/// An order with no key at all, `{}`: bad_request, and the door's words for it, not not_allowed.
fn key_missing(app: &Result<RunningApp, String>) -> Result<(), String> {
    let app = running(app)?;
    page_holds_its_values(app)?;
    refused_exactly(
        app,
        "no key ({})",
        serde_json::json!({}),
        "bad_request",
        NEEDS_KEY,
    )
}

/// An order whose key is a number, `{"key":3}`: bad_request, the same words, not a read of the key "3".
fn key_numeric(app: &Result<RunningApp, String>) -> Result<(), String> {
    let app = running(app)?;
    page_holds_its_values(app)?;
    refused_exactly(
        app,
        "a numeric key ({\"key\":3})",
        serde_json::json!({"key": 3}),
        "bad_request",
        NEEDS_KEY,
    )
}

fn nothing_readable(app: &Result<RunningApp, String>) -> Result<(), String> {
    let app = running(app)?;
    page_holds_its_values(app)?;
    for key in ["settings.panel", "onboarding.done", "auth.token"] {
        refusal(app, key, "not_allowed")?;
    }
    Ok(())
}
