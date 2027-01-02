//! The private dev entry point's session: it refuses a run on the owner's real data, and still moves back
//! the data of a run that an earlier version left open (docs/design/SUITE-QA-ARCHITECTURE.md, section 6).
//!
//! Only an app's unpublished `<app>-dev` crate may depend on this crate. A binary that calls
//! [`enter`] carries the marker `@rightkit/release` refuses at notarization, signing and upload.

use crate::session;
use crate::session::Settle;
use crate::OwnerSession;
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
    /// Folders directly in a data root that a session does not need, such as saved recordings. They
    /// are not copied, so a session opens sooner; it starts without them, and the originals stay with
    /// the owner's data.
    const LEFT_OUT: &'static [&'static str] = &[];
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
}

/// How this launch of the dev program continues.
pub enum Launch {
    /// Never given now: a session on the owner's data is refused. See [`crate::isolated`].
    Session(OwnerSession),
    /// Started by hand, or with arguments of the app's own.
    Plain,
}

/// Why a session that `right-ctl qa` asks for is refused, before the app library is pointed at any data: this entry
/// would run it on a copy of the owner's, which QA may not read (Adrian, 2 January 2027).
fn session_on_owner_data(args: &[String]) -> Option<&'static str> {
    args.first()
        .is_some_and(|flag| flag.starts_with("--qa-session"))
        .then_some("QA may not read or copy the owner's data; give this dev entry a folder of its own with `rightkit_qa_host::isolated`")
}

/// Call first in `main`. Handles the session's own commands and exits; otherwise says how to start.
/// Exits with 3 when a session or a plain start is refused.
pub fn enter<A: QaApp>() -> Launch {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(reason) = session_on_owner_data(&args) {
        refuse::<A>(reason);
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
    let opens_the_app = args.is_empty() || args.iter().any(|arg| arg == "--login-launch");
    if opens_the_app && session::pending::<A>() {
        refuse::<A>("an earlier session is not restored yet");
    }
    Launch::Plain
}

/// The whole `main` of a dev program that runs only inside a session: the app library is pointed
/// at the real data, [`enter`] runs, a plain start is refused, and `app` runs while what `hold` took
/// is kept. Use it for a hold that must outlast the session's start, such as the single-instance
/// name of an earlier version of the app: the [`QaApp::Instance`] held by the session is released
/// before the app starts. A refused start or hold exits with 3.
pub fn run_session<A: QaApp, H>(
    hold: impl FnOnce() -> Result<H, String>,
    app: impl FnOnce(OwnerSession),
) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(reason) = session_on_owner_data(&args) {
        refuse::<A>(reason);
    }
    // Before `enter`: a plain start reads the recovery folder there, which an app library may not
    // answer until it is pointed at its data.
    A::use_production_data();
    let session = match enter::<A>() {
        Launch::Session(session) => session,
        // Real data is never opened without a snapshot, and the app's own restart helper cannot
        // leave a session.
        Launch::Plain => refuse::<A>(&format!(
            "{} runs only through right-ctl qa open",
            A::DEV_PROGRAM
        )),
    };
    if let Err(reason) = while_held(session, hold, app) {
        refuse::<A>(&reason);
    }
}

/// Runs `app` only when `hold` succeeded, and keeps what it took until `app` returns.
fn while_held<S, H>(
    session: S,
    hold: impl FnOnce() -> Result<H, String>,
    app: impl FnOnce(S),
) -> Result<(), String> {
    // A named binding: `let _ =` would release the hold before `app` runs.
    let _held = hold()?;
    app(session);
    Ok(())
}

fn settle<A: QaApp>(how: Settle) -> ! {
    std::process::exit(session::settle::<A>(how))
}

fn refuse<A: QaApp>(reason: &str) -> ! {
    eprintln!("{}: {reason}", A::DEV_PROGRAM);
    std::process::exit(3)
}

#[cfg(test)]
mod tests {
    use super::while_held;
    use std::cell::Cell;

    struct Hold<'a>(&'a Cell<bool>);

    impl Drop for Hold<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[test]
    fn the_hold_lasts_as_long_as_the_app() {
        let released = Cell::new(false);
        let flag = &released;
        let mut held_while_running = false;
        let done = while_held(
            (),
            move || Ok(Hold(flag)),
            |()| held_while_running = !flag.get(),
        );
        assert_eq!(done, Ok(()));
        assert!(held_while_running);
        assert!(released.get());
    }

    #[test]
    fn a_refused_hold_never_runs_the_app() {
        let mut ran = false;
        let done = while_held((), || Err::<(), _>("taken".to_string()), |()| ran = true);
        assert_eq!(done, Err("taken".to_string()));
        assert!(!ran);
    }
}
