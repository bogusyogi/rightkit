//! `browser.status`, `browser.install` and `browser.remove` as a `rightkit-job-queue` command set over
//! [`register`](crate::register), for an app's engine (feature `commands`). The host is the program
//! installed beside the engine. No method reads or carries vault data, so none needs the vault unlocked.

use std::path::PathBuf;

use rightkit_daemon::executable_name;
use rightkit_password_vault::engine::{CommandSet, JobError, JobResult, Sink};
use serde_json::{json, Value};

use crate::identity::manifest_dir;
use crate::register::{self, Locations, RegisterError, Report};

pub const STATUS: &str = "browser.status";
pub const INSTALL: &str = "browser.install";
pub const REMOVE: &str = "browser.remove";

const REFUSED: &str = "browser_host";
const NOT_LOCATED: &str = "the program could not be located";

/// Registers the host with the user's browsers for one engine process. It only reports until
/// [`BrowserCommands::serve_changes`] says otherwise.
pub struct BrowserCommands {
    host_name: String,
    host_program: String,
    windows_manifests: PathBuf,
    owns_host: bool,
    refusal: String,
    changes: bool,
    locations: Option<Locations>,
}

impl BrowserCommands {
    /// `host_name` is the native-messaging host name; `host_program` is the host's name without `.exe`;
    /// `windows_manifests` is where the manifests go on Windows. Browsers know one host by its name, so only a copy
    /// that `owns_host` may change which program they start; any other is refused with `refusal`.
    pub fn new(
        host_name: impl Into<String>,
        host_program: impl Into<String>,
        windows_manifests: PathBuf,
        owns_host: bool,
        refusal: impl Into<String>,
    ) -> BrowserCommands {
        BrowserCommands {
            host_name: host_name.into(),
            host_program: host_program.into(),
            windows_manifests,
            owns_host,
            refusal: refusal.into(),
            changes: false,
            locations: None,
        }
    }

    /// [`BrowserCommands::new`] for an app with more than one copy on a machine: only the installed copy owns the
    /// host, so a tester copy cannot redirect the owner's extension.
    pub fn for_copy<I: PartialEq>(
        host_name: impl Into<String>,
        host_program: impl Into<String>,
        windows_manifests: PathBuf,
        copy: &I,
        installed: &I,
        refusal: impl Into<String>,
    ) -> BrowserCommands {
        BrowserCommands::new(
            host_name,
            host_program,
            windows_manifests,
            copy == installed,
            refusal,
        )
    }

    /// Whether this caller may also install and remove.
    pub fn serve_changes(mut self, changes: bool) -> BrowserCommands {
        self.changes = changes;
        self
    }

    /// Use these places instead of the current user's.
    pub fn locations(mut self, locations: Locations) -> BrowserCommands {
        self.locations = Some(locations);
        self
    }

    fn places(&self) -> Result<Locations, RegisterError> {
        match &self.locations {
            Some(locations) => Ok(locations.clone()),
            None => {
                let mut locations = Locations::current_user()?;
                locations.manifest_dir = self.windows_manifests.clone();
                Ok(locations)
            }
        }
    }

    fn run(&self, method: &str) -> JobResult<Value> {
        if method != STATUS && !self.owns_host {
            return Err(JobError::new(REFUSED, self.refusal.clone()));
        }
        let program = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .map_err(|_| JobError::new(REFUSED, NOT_LOCATED))?;
        let folder = program
            .parent()
            .ok_or_else(|| JobError::new(REFUSED, NOT_LOCATED))?;
        let host = folder.join(executable_name(&self.host_program));
        let done = self.places().and_then(|locations| match method {
            INSTALL => register::install(&self.host_name, &manifest_dir(folder), &host, &locations),
            REMOVE => register::uninstall(&self.host_name, &host, &locations),
            _ => register::status(&self.host_name, &host, &locations),
        });
        done.map(|report| answer(&report))
            .map_err(|error| JobError::new(REFUSED, error.to_string()))
    }
}

fn answer(report: &Report) -> Value {
    let browsers: Vec<Value> = report
        .iter()
        .map(|(browser, outcome)| json!({ "browser": browser.label(), "state": outcome.label() }))
        .collect();
    json!({ "browsers": browsers })
}

impl CommandSet for BrowserCommands {
    fn methods(&self) -> Vec<String> {
        let served: &[&str] = if self.changes {
            &[STATUS, INSTALL, REMOVE]
        } else {
            &[STATUS]
        };
        served.iter().map(|method| method.to_string()).collect()
    }

    fn call(&self, method: &str, _: &Value, dry_run: bool, _: &Sink) -> JobResult<Value> {
        if !self.methods().iter().any(|served| served == method) {
            return Err(JobError::new(
                "unknown_method",
                "this caller cannot use that method",
            ));
        }
        if dry_run {
            return Ok(json!({ "dry_run": true, "method": method }));
        }
        self.run(method)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFUSAL: &str = "not the owner of the host";

    /// Places that do not exist, so no browser is present and nothing of the user's is read or written.
    fn nowhere() -> Locations {
        let root = std::env::temp_dir().join("rk-browser-commands-absent");
        Locations {
            chromium_root: root.join("chromium"),
            firefox_root: root.join("firefox"),
            manifest_dir: root.join("manifests"),
            registry_root: "Software\\RightKitTest\\absent".to_string(),
        }
    }

    fn commands(owns_host: bool, changes: bool) -> BrowserCommands {
        BrowserCommands::new(
            "com.example.vault",
            "rk-test-host",
            PathBuf::from("unused"),
            owns_host,
            REFUSAL,
        )
        .serve_changes(changes)
        .locations(nowhere())
    }

    fn call(set: &BrowserCommands, method: &str, dry_run: bool) -> JobResult<Value> {
        let sink: Sink = std::sync::Arc::new(|_| {});
        set.call(method, &json!({}), dry_run, &sink)
    }

    fn code_of(result: JobResult<Value>) -> Option<(String, String)> {
        result.err().map(|error| (error.code, error.message))
    }

    #[test]
    fn a_caller_without_changes_can_only_report() {
        let set = commands(true, false);
        assert_eq!(set.methods(), [STATUS]);
        for method in [INSTALL, REMOVE] {
            for dry_run in [false, true] {
                assert_eq!(
                    code_of(call(&set, method, dry_run)).map(|(code, _)| code),
                    Some("unknown_method".to_string())
                );
            }
        }
        assert!(call(&set, STATUS, false).is_ok());
    }

    #[test]
    fn a_copy_that_does_not_own_the_host_may_not_change_it() {
        let set = commands(false, true);
        for method in [INSTALL, REMOVE] {
            assert_eq!(
                code_of(call(&set, method, false)),
                Some((REFUSED.to_string(), REFUSAL.to_string()))
            );
        }
        assert!(call(&set, STATUS, false).is_ok());
        assert!(call(&commands(true, true), REMOVE, false).is_ok());
    }

    #[test]
    fn only_the_installed_copy_owns_the_browsers_host() {
        let of = |copy: (&str, &str)| {
            BrowserCommands::for_copy(
                "com.example.vault",
                "rk-test-host",
                PathBuf::from("unused"),
                &copy,
                &("app", "app"),
                REFUSAL,
            )
            .serve_changes(true)
            .locations(nowhere())
        };
        assert!(call(&of(("app", "app")), REMOVE, false).is_ok());
        for other in [("app-dev", "app"), ("app", "app-dev")] {
            assert_eq!(
                code_of(call(&of(other), REMOVE, false)),
                Some((REFUSED.to_string(), REFUSAL.to_string()))
            );
        }
    }

    #[test]
    fn a_dry_run_changes_nothing_and_says_so() {
        let answer = call(&commands(true, true), INSTALL, true).ok();
        assert_eq!(answer, Some(json!({ "dry_run": true, "method": INSTALL })));
    }
}
