//! Making sure a speech host answers: yield to the one that does, or start the installed engine.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Hosts the speech service when the application that normally does has not attached for a
/// while.
#[derive(Default)]
pub struct UnhostedFallback {
    attached_since: AtomicBool,
}

impl UnhostedFallback {
    pub const fn new() -> Self {
        Self {
            attached_since: AtomicBool::new(false),
        }
    }

    /// The hosting application connected.
    pub fn note_attached(&self) {
        self.attached_since.store(true, Ordering::SeqCst);
    }

    /// Never returns; run it on a thread of its own. Every `wait`, when the hosting application
    /// is not `attached`, `host` is tried once after each time it was seen (and once at first),
    /// and again until it succeeds.
    pub fn run(
        &self,
        wait: Duration,
        waiting_for: &'static str,
        attached: impl Fn() -> bool,
        host: impl Fn() -> bool,
    ) {
        let mut unhosted = true;
        loop {
            rightkit_wait::named(waiting_for).settle(wait);
            let now_attached = attached();
            unhosted |= self.attached_since.swap(false, Ordering::SeqCst) || now_attached;
            if unhosted && !now_attached {
                unhosted = !host();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_answering_or_yielded_host_is_settled() {
        assert!(InstalledHost::Stance(Stance::Hosting).settled());
        assert!(InstalledHost::Stance(Stance::Yielded).settled());
        assert!(!InstalledHost::Stance(Stance::Unavailable("x".into())).settled());
        assert!(!InstalledHost::NotInstalled.settled());
    }

    #[test]
    fn a_missing_program_is_unavailable() {
        let dir = std::env::temp_dir().join(format!("speech-host-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let launch = HostLaunch {
            engine_path: dir.join("absent"),
            args: Vec::new(),
        };
        assert!(matches!(
            ensure_host(&dir, HostRole::Neutral, &launch),
            Stance::Unavailable(_) | Stance::Yielded
        ));
        std::fs::remove_dir_all(&dir).expect("remove");
    }
}

/// What [`ensure_installed_host`] found.
#[derive(Debug)]
pub enum InstalledHost {
    /// The suite folder could not be resolved.
    NoSuite(String),
    /// The running program's own path could not be read.
    NoInstall(String),
    /// The running program is not inside an install folder.
    NotInstalled,
    Stance(Stance),
}

impl InstalledHost {
    /// Whether nothing is left to try: a host answers, was started, or hosting is left to another.
    #[must_use]
    pub fn settled(&self) -> bool {
        matches!(self, Self::Stance(Stance::Hosting | Stance::Yielded))
    }
}

/// [`ensure_host`] for the engine installed one folder above the running program's, named
/// `engine_name`, on the per-user suite.
pub fn ensure_installed_host(
    role: HostRole,
    engine_name: &str,
    args: Vec<String>,
) -> InstalledHost {
    let suite = match rightkit_daemon::Suite::per_user_default() {
        Ok(suite) => suite,
        Err(error) => return InstalledHost::NoSuite(error.to_string()),
    };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => return InstalledHost::NoInstall(error.to_string()),
    };
    let Some(install) = exe.parent().and_then(Path::parent) else {
        return InstalledHost::NotInstalled;
    };
    let launch = HostLaunch {
        engine_path: install.join(engine_name),
        args,
    };
    InstalledHost::Stance(ensure_host(suite.root(), role, &launch))
}
