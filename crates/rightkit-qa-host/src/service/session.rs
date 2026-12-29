use super::token;
use super::OwnerSession;
use rightkit_daemon::{CallContext, HostExpectation};
use rightkit_roots::{Suite, SuiteError};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
pub struct Opened {
    pub session: OwnerSession,
    pub token: String,
    pub window_label: Option<String>,
    /// Bound by explicit dev entry admission.
    pub tester: Option<HostExpectation>,
    /// The suite folder of a private session, from the launch file and never from the environment.
    pub suite: Option<PathBuf>,
}

static OPENED: OnceLock<Option<Opened>> = OnceLock::new();

/// The text `@rightkit/release` refuses at notarization, Windows signing and every upload. It is
/// linked only into a binary that calls [`admit_dev_entry`].
const DEV_ENTRY_MARKER: &str = "RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT";

/// Opens the owner door for an app's private dev entry point, for the one launch `right-ctl qa open`
/// started: the per-run token file named in the environment is read, deleted and forgotten, so no
/// child process and no second launch inherits the session. Call it before [`super::builder`].
/// A shipped app must never call this; the release tooling refuses a binary that does.
pub fn admit_dev_entry() -> Result<OwnerSession, String> {
    eprintln!("{DEV_ENTRY_MARKER}");
    let named = std::env::var(token::ENV_AUTH_FILE).ok();
    std::env::remove_var(token::ENV_AUTH_FILE);
    let launch = token::load(named.as_deref())?
        .ok_or_else(|| format!("{} is not set", token::ENV_AUTH_FILE))?;
    if let Some(path) = named {
        std::fs::remove_file(path.trim())
            .map_err(|e| format!("cannot delete the used control token file: {e}"))?;
    }
    let tester = launch
        .tester
        .clone()
        .filter(|program| program.is_absolute())
        .ok_or("the control token file names no tester program")?;
    let opened = Opened {
        tester: Some(HostExpectation::executable(tester)),
        ..opened(launch)
    };
    let session = opened.session;
    OPENED
        .set(Some(opened))
        .map_err(|_| "a control session is already decided in this process".to_string())?;
    Ok(session)
}

/// The variable that gives a test session its own suite folder, apart from the installed apps.
const SUITE_ROOT_ENV: &str = "RIGHTKIT_SUITE_ROOT";

/// The engine a private dev entry attaches to, named by `engine_env` as an absolute path to a file.
/// Refused unless the session has its own suite folder, without which it would meet the running
/// `product`. Give that folder ([`session_suite`]) to the engine and to every client that attaches to it: the engine's own
/// `Suite::resolve()` is the user's folder.
pub fn isolated_engine(engine_env: &str, product: &str) -> Result<PathBuf, String> {
    let session = OPENED.get().and_then(Option::as_ref);
    engine_in(session, engine_env, product, |name| std::env::var_os(name))
}

fn engine_in(
    session: Option<&Opened>,
    engine_env: &str,
    product: &str,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, String> {
    let absolute = |name: &str| match var(name).map(PathBuf::from) {
        Some(path) if path.is_absolute() => Ok(Some(path)),
        Some(_) => Err(format!("{name} is not an absolute path")),
        None => Ok(None),
    };
    if session.is_some_and(|opened| opened.suite.is_none()) {
        return Err(format!(
            "open the session with `right-ctl --suite-root DIR`: without its own suite folder it would meet the running {product}"
        ));
    }
    if absolute(SUITE_ROOT_ENV)?.is_none() {
        return Err(format!(
            "{SUITE_ROOT_ENV} is not set, so this session would meet the running {product}"
        ));
    }
    match absolute(engine_env)? {
        Some(engine) if engine.is_file() => Ok(engine),
        Some(engine) => Err(format!("no engine at {}", engine.display())),
        None => Err(format!("set {engine_env}")),
    }
}

/// The admitted session's own suite folder, from the one-time launch file. `None` before admission and for a session
/// opened without one, which shares the user's folder and is therefore not isolated from the running app.
pub fn session_suite() -> Option<&'static Path> {
    OPENED.get()?.as_ref()?.suite.as_deref()
}

/// The suite folder this launch hosts its doors under. Only an admitted session that was opened with a folder of its own
/// leaves the user's; any other launch, a shipped app's included, cannot.
pub(super) fn suite(session: Option<&Opened>) -> Result<Suite, SuiteError> {
    match session.and_then(|opened| opened.suite.as_ref()) {
        Some(root) => Suite::at(root),
        None => Suite::resolve(),
    }
}

fn opened(launch: token::Launch) -> Opened {
    Opened {
        session: OwnerSession {
            hidden: launch.hidden,
            mute: launch.mute,
        },
        token: launch.token,
        window_label: launch.window_label,
        tester: None,
        suite: launch.suite,
    }
}

pub fn open(_app: &'static str) -> Option<&'static Opened> {
    OPENED.get().and_then(Option::as_ref)
}

pub fn current() -> Option<OwnerSession> {
    OPENED.get().and_then(Option::as_ref).map(|o| o.session)
}

/// Only the tester bound at private admission may issue orders.
pub fn verify_caller(
    _app: &str,
    tester: Option<&HostExpectation>,
    cx: &CallContext,
) -> Result<(), String> {
    let program = tester.ok_or("no private dev session was admitted")?;
    cx.verify_peer_executable(program)
        .map(drop)
        .map_err(|e| format!("the caller is not this session's tester: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dev_entry_engine_needs_its_own_suite_folder_and_a_real_file() {
        let here = std::env::current_exe().unwrap();
        let root = here.parent().unwrap().to_path_buf();
        let run = |suite: Option<&PathBuf>, engine: Option<&str>| {
            engine_in(None, "APP_ENGINE", "App", |name| match name {
                SUITE_ROOT_ENV => suite.map(|p| p.clone().into_os_string()),
                _ => engine.map(OsString::from),
            })
        };
        let file = here.to_str().unwrap();
        assert!(run(None, Some(file)).is_err_and(|e| e.ends_with("meet the running App")));
        assert_eq!(
            run(Some(&PathBuf::from("relative")), Some(file)),
            Err("RIGHTKIT_SUITE_ROOT is not an absolute path".to_string())
        );
        assert_eq!(run(Some(&root), None), Err("set APP_ENGINE".to_string()));
        assert_eq!(
            run(Some(&root), Some("relative")),
            Err("APP_ENGINE is not an absolute path".to_string())
        );
        assert!(run(Some(&root), Some(root.to_str().unwrap()))
            .is_err_and(|e| e.starts_with("no engine at ")));
        assert_eq!(run(Some(&root), Some(file)), Ok(here.clone()));
    }

    #[test]
    fn a_session_hosts_under_its_own_folder_only_when_the_launch_file_names_one() {
        let own = std::env::temp_dir();
        let session =
            |line: &str| token::parse(&format!("{}\n{line}", "a1".repeat(32))).map(opened);
        let users = Suite::resolve().unwrap();
        let private = session(&format!("suite={}\n", own.display())).unwrap();
        assert_eq!(suite(Some(&private)).unwrap().root(), own);
        std::env::set_var(SUITE_ROOT_ENV, &own);
        assert_eq!(
            suite(Some(&session("").unwrap())).unwrap().root(),
            users.root()
        );
        assert_eq!(suite(None).unwrap().root(), users.root());
        std::env::remove_var(SUITE_ROOT_ENV);
        assert!(session("suite=relative\n").is_err());

        let here = std::env::current_exe().unwrap();
        let engine = |opened: &Opened| {
            engine_in(Some(opened), "APP_ENGINE", "App", |name| match name {
                SUITE_ROOT_ENV => Some(own.clone().into_os_string()),
                _ => Some(here.clone().into_os_string()),
            })
        };
        assert_eq!(engine(&private), Ok(here.clone()));
        assert!(engine(&session("").unwrap()).is_err_and(|e| e.ends_with("meet the running App")));
    }

    // One test: the environment and the process-wide session are shared by every test here.
    #[test]
    fn a_dev_entry_session_opens_once_and_leaves_no_token_behind() {
        std::env::remove_var(token::ENV_AUTH_FILE);
        assert!(admit_dev_entry().is_err_and(|e| e.contains("is not set")));

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().canonicalize().unwrap().join("session.token");
        let tester = std::env::current_exe().unwrap();
        let text = format!(
            "{}\nhidden=1\nmute=1\ntester={}\nsuite={}\n",
            "a1".repeat(32),
            tester.display(),
            dir.path().display()
        );
        assert!(opened(token::parse(&text).unwrap()).tester.is_none());
        rightkit_fs::private::write_private_text(&file, &text).unwrap();
        std::env::set_var(token::ENV_AUTH_FILE, &file);

        assert!(open("app").is_none() && session_suite().is_none());
        assert!(file.exists());
        let session = admit_dev_entry().unwrap();
        assert!(session.hidden && session.mute);
        assert!(!file.exists());
        assert_eq!(session_suite(), Some(dir.path()));
        assert!(std::env::var_os(token::ENV_AUTH_FILE).is_none());
        assert_eq!(open("app").unwrap().token, "a1".repeat(32));
        assert!(current().is_some());
    }
}
