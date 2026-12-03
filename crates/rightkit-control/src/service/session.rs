use super::token;
use super::OwnerSession;
use crate::pass;
use std::sync::OnceLock;
use std::time::SystemTime;

const PASS_RECORD: &str = "pass.json";
const PASS_SIGNATURE: &str = "pass.sig";

pub struct Opened {
    pub session: OwnerSession,
    pub token: String,
    pub window_label: Option<String>,
}

static OPENED: OnceLock<Option<Opened>> = OnceLock::new();

pub fn open(app: &'static str) -> Option<&'static Opened> {
    OPENED.get_or_init(|| compute(app)).as_ref()
}

pub fn current() -> Option<OwnerSession> {
    OPENED.get().and_then(Option::as_ref).map(|o| o.session)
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
    Ok(Opened {
        session: OwnerSession {
            hidden: launch.hidden,
            mute: launch.mute,
        },
        token: launch.token,
        window_label: launch.window_label,
    })
}
