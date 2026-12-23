//! Making sure a speech host answers: yield to the one that does, or start the installed engine.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{connect, plan_host, start_installed_engine, EngineLaunch, HostPlan, HostRole};

const START_WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stance {
    /// Another host answers, or the plan leaves hosting to it.
    Yielded,
    Hosting,
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostLaunch {
    pub engine_path: PathBuf,
    pub args: Vec<String>,
}

pub fn answers_handshake(suite_root: &Path) -> bool {
    connect(suite_root).is_ok()
}

/// Starts `launch` when nothing answers and the plan for `role` is to host.
pub fn ensure_host(suite_root: &Path, role: HostRole, launch: &HostLaunch) -> Stance {
    if answers_handshake(suite_root) || !matches!(plan_host(suite_root, role), HostPlan::HostMyself)
    {
        return Stance::Yielded;
    }
    if !launch.engine_path.is_file() {
        return Stance::Unavailable("the speech host program is not installed".into());
    }
    let engine = EngineLaunch::new(launch.args.iter().cloned());
    let started = start_installed_engine(suite_root, &launch.engine_path, &engine, START_WAIT);
    match started {
        Ok(()) if answers_handshake(suite_root) => Stance::Hosting,
        Ok(()) => Stance::Unavailable("the speech host started and did not answer".into()),
        Err(_) if answers_handshake(suite_root) => Stance::Yielded,
        Err(e) => Stance::Unavailable(format!("the speech host did not start: {e}")),
    }
}
