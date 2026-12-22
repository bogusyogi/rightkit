use super::token;
use super::OwnerSession;
use crate::pass;
use rightkit_daemon::{CallContext, HostExpectation};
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

pub fn verify_pass(app: &str) -> Result<(), String> {
    let dir = pass::pass_path().ok_or("no owner pass location on this platform")?;
    let record =
        std::fs::read(dir.join(PASS_RECORD)).map_err(|_| "no owner pass on this machine")?;
    let signature = std::fs::read(dir.join(PASS_SIGNATURE))
        .map_err(|_| "no owner pass signature on this machine")?;
    let facts = pass::machine_facts().map_err(|e| format!("machine facts: {e:?}"))?;
    pass::verify(&record, &signature, &facts, app, SystemTime::now())
        .map_err(|e| format!("owner pass refused: {e:?}"))?;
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
