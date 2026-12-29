use super::token;
use super::OwnerSession;
use crate::pass;
use rightkit_daemon::{CallContext, HostExpectation};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::SystemTime;

const PASS_RECORD: &str = "pass.json";
const PASS_SIGNATURE: &str = "pass.sig";

pub struct Opened {
    pub session: OwnerSession,
    pub token: String,
    pub window_label: Option<String>,
    /// Set only by [`admit_dev_entry`]: every order must come from this program. `None` is every
    /// other session, where each order needs the owner pass.
    pub tester: Option<HostExpectation>,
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
/// `product`.
pub fn isolated_engine(engine_env: &str, product: &str) -> Result<PathBuf, String> {
    engine_in(engine_env, product, |name| std::env::var_os(name))
}

fn engine_in(
    engine_env: &str,
    product: &str,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, String> {
    let absolute = |name: &str| match var(name).map(PathBuf::from) {
        Some(path) if path.is_absolute() => Ok(Some(path)),
        Some(_) => Err(format!("{name} is not an absolute path")),
        None => Ok(None),
    };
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

fn opened(launch: token::Launch) -> Opened {
    Opened {
        session: OwnerSession {
            hidden: launch.hidden,
            mute: launch.mute,
        },
        token: launch.token,
        window_label: launch.window_label,
        tester: None,
    }
}

pub fn open(app: &'static str) -> Option<&'static Opened> {
    OPENED.get_or_init(|| compute(app)).as_ref()
}

pub fn current() -> Option<OwnerSession> {
    OPENED.get().and_then(Option::as_ref).map(|o| o.session)
}

/// May this caller give orders in this session? A dev entry session is bound to the one program that
/// opened it (the connection is already bound to this user and this app); any other needs the pass.
pub fn verify_caller(
    app: &str,
    tester: Option<&HostExpectation>,
    cx: &CallContext,
) -> Result<(), String> {
    match tester {
        Some(program) => cx
            .verify_peer_executable(program)
            .map(drop)
            .map_err(|e| format!("the caller is not this session's tester: {e}")),
        None => verify_pass(app),
    }
}

/// What to do instead, ending every refusal for want of an owner pass: the pass is retired and nothing makes one.
const USE_DEV_ENTRY: &str = "the owner pass is retired, and nothing makes one: drive the app through its `<app>-dev` entry with `right-ctl qa open`";

pub fn verify_pass(app: &str) -> Result<(), String> {
    let dir = pass::pass_path()
        .ok_or_else(|| format!("{USE_DEV_ENTRY} (this platform has no owner pass location)"))?;
    let read = |name: &str| {
        std::fs::read(dir.join(name))
            .map_err(|_| format!("{USE_DEV_ENTRY} ({name} is missing on this machine)"))
    };
    let record = read(PASS_RECORD)?;
    let signature = read(PASS_SIGNATURE)?;
    let facts = pass::machine_facts().map_err(|e| format!("machine facts: {e:?}"))?;
    pass::verify(&record, &signature, &facts, app, SystemTime::now())
        .map_err(|e| format!("{USE_DEV_ENTRY} (this machine's old pass was refused: {e:?})"))?;
    Ok(())
}

fn compute(app: &str) -> Option<Opened> {
    let token_var = std::env::var(token::ENV_AUTH_FILE).ok()?;
    match decide(app, Some(token_var.as_str())) {
        Ok(opened) => Some(opened),
        Err(reason) => {
            eprintln!("rightkit-control: owner door closed for {app}: {reason}");
            None
        }
    }
}

fn decide(app: &str, token_var: Option<&str>) -> Result<Opened, String> {
    verify_pass(app)?;
    let launch = token::load(token_var)?.ok_or_else(|| {
        format!(
            "{} is not set; this launch was not started by the QA runner",
            token::ENV_AUTH_FILE
        )
    })?;
    Ok(opened(launch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dev_entry_engine_needs_its_own_suite_folder_and_a_real_file() {
        let here = std::env::current_exe().unwrap();
        let root = here.parent().unwrap().to_path_buf();
        let run = |suite: Option<&PathBuf>, engine: Option<&str>| {
            engine_in("APP_ENGINE", "App", |name| match name {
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

    // One test: the environment and the process-wide session are shared by every test here.
    #[test]
    fn a_dev_entry_session_opens_once_and_leaves_no_token_behind() {
        std::env::remove_var(token::ENV_AUTH_FILE);
        assert!(admit_dev_entry().is_err_and(|e| e.contains("is not set")));

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().canonicalize().unwrap().join("session.token");
        let tester = std::env::current_exe().unwrap();
        let text = format!(
            "{}\nhidden=1\nmute=1\ntester={}\n",
            "a1".repeat(32),
            tester.display()
        );
        assert!(opened(token::parse(&text).unwrap()).tester.is_none());
        rightkit_fs::private::write_private_text(&file, &text).unwrap();
        std::env::set_var(token::ENV_AUTH_FILE, &file);

        let session = admit_dev_entry().unwrap();
        assert!(session.hidden && session.mute);
        assert!(!file.exists());
        assert!(std::env::var_os(token::ENV_AUTH_FILE).is_none());
        assert_eq!(open("app").unwrap().token, "a1".repeat(32));
        assert!(current().is_some());
    }
}
