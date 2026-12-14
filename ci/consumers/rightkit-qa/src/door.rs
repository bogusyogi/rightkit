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
use crate::report::{ensure, expect_eq, Report, TempDir};
use rightkit_qa::owner::Locator;
use rightkit_qa::owner_launch::{OwnerLaunch, RunningApp};
use rightkit_qa::pass_mint::ensure_linux_pass;
use rightkit_qa::process::Tracker;
use std::path::Path;

pub const ENV_APP: &str = "RIGHTKIT_CONSUMER_DOOR_APP";
const APP_OPEN: &str = "rkqa-consumer-open";
const APP_CLOSED: &str = "rkqa-consumer-closed";
const READABLE: &[&str] = &["settings.panel", "onboarding.done"];
// The two values ui/index.html stores.
const PANEL: &str = "compact-5d1e";
const SECRET: &str = "SECRET-b7f20c91-not-for-the-door";
const MARKER: &str = "#rk-ready";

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

/// The page really holds the values these scenarios hide: its own marker says so.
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

fn nothing_readable(app: &Result<RunningApp, String>) -> Result<(), String> {
    let app = running(app)?;
    page_holds_its_values(app)?;
    for key in ["settings.panel", "onboarding.done", "auth.token"] {
        refusal(app, key, "not_allowed")?;
    }
    Ok(())
}
