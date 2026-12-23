//! The private dev entry point's session: one agent run on the real app and the owner's real data,
//! with the original data moved back afterwards (docs/design/SUITE-QA-ARCHITECTURE.md, section 6).
//!
//! Only an app's unpublished `<app>-dev` crate may depend on this crate. A binary that calls
//! [`enter`] carries the marker `@rightkit/release` refuses at notarization, signing and upload.

pub mod app_data;
mod first_run;
pub mod isolated;
mod recovery;
mod session;

pub use rightkit_control::OwnerSession;
use session::Settle;
use std::path::{Path, PathBuf};

/// What an app tells the session about itself. Every value describes the shipped app's real data.
pub trait QaApp: 'static {
    /// The name the owner knows, for messages.
    const NAME: &'static str;
    /// The shipped program and the dev program, without `.exe`.
    const LIVE_PROGRAM: &'static str;
    const DEV_PROGRAM: &'static str;
    /// Other programs of this app that write its data. A session refuses to start while one runs,
    /// and the restore waits until each is gone.
    const HELPERS: &'static [&'static str] = &[];
    /// Held while the data folders are moved, so the shipped app cannot start in between.
    type Instance;

    /// Points the app library at the shipped app's data. May be called more than once.
    fn use_production_data();
    /// Every folder the app writes, except folders shared with other apps.
    fn data_roots() -> Vec<PathBuf>;
    /// Where the session's journal lives: outside every data root, on the same volume.
    fn recovery_folder() -> PathBuf;
    /// The secret that opens the data. Only its hash is written; a restore needs it unchanged.
    /// An app without an encrypted store returns an empty text.
    fn data_key() -> Result<String, String>;
    /// The time of the newest user work in a copy of a data root, or `None` when the root holds
    /// none or it cannot be read. The session's copy is deleted only when this is not newer.
    fn newest_work(root: &Path) -> Option<i64>;
    /// Asked once when a new session starts, before the instance is held for it. A refusal stops the
    /// session. The guard and the restore never ask, so a recovery is not blocked by it.
    fn ready() -> Result<(), String> {
        Ok(())
    }
    fn hold_single_instance() -> Result<Self::Instance, String>;
    /// A first run calls this instead of [`QaApp::use_production_data`], before anything else of the
    /// app. It points everything the app and its helpers read or write at `folder`, and every
    /// credential at names under `credential_scope`; afterwards [`QaApp::data_roots`] answers inside
    /// `folder`, and nothing may point back, the app's own start included. The session checks only
    /// the data roots, so an app that cannot redirect every other place must keep this default.
    fn use_throwaway_data(_folder: &Path, _credential_scope: &str) -> Result<(), String> {
        Err("this app cannot start on another folder".to_string())
    }
}

/// How this launch of the dev program continues.
pub enum Launch {
    /// `right-ctl qa open` started it: the data is protected, so start the app for this session.
    Session(OwnerSession),
    /// Started by hand, or with arguments of the app's own.
    Plain,
}

/// Call first in `main`. Handles the session's own commands and exits; otherwise says how to start.
/// Exits with 3 when a session or a plain start is refused.
pub fn enter<A: QaApp>() -> Launch {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Before every other command: with this set, nothing below may run.
    if let Some(folder) = std::env::var_os(first_run::ENV) {
        return first_run::enter::<A>(&args, Path::new(&folder));
    }
    let guard = |run: fn(u32) -> i32| -> ! {
        let app = args.get(1).and_then(|pid| pid.parse().ok());
        std::process::exit(app.map_or(2, run))
    };
    match args.first().map(String::as_str) {
        Some("--qa-restore") => settle::<A>(Settle::AfterTheGuard),
        Some("--qa-restore-now") => settle::<A>(Settle::RestoreNow),
        Some("--qa-keep-now") => settle::<A>(Settle::KeepNow),
        Some("--qa-restart") => std::process::exit(session::ask_restart::<A>()),
        Some("--qa-guard-start") => guard(session::start_guard_outside_the_app_tree),
        Some("--qa-guard") => guard(session::guard::<A>),
        _ => {}
    }
    let session = match args.as_slice() {
        [only] if only == "--qa-session" => Some(session::begin::<A>()),
        [only] if only == "--qa-session-again" => Some(session::resume::<A>()),
        _ => None,
    };
    if let Some(session) = session {
        return match session {
            Ok(session) => Launch::Session(session),
            Err(reason) => refuse::<A>(&reason),
        };
    }
    let opens_the_app = args.is_empty() || args.iter().any(|arg| arg == "--login-launch");
    if opens_the_app && session::pending::<A>() {
        refuse::<A>("an earlier session is not restored yet");
    }
    Launch::Plain
}

fn settle<A: QaApp>(how: Settle) -> ! {
    std::process::exit(session::settle::<A>(how))
}

fn refuse<A: QaApp>(reason: &str) -> ! {
    eprintln!("{}: {reason}", A::DEV_PROGRAM);
    std::process::exit(3)
}
