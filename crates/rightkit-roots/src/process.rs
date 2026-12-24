//! Which copy of an app this process is, decided once. Everything a copy stores or serves is named from its
//! [`Identity`], so two copies of one app (the installed one and a tester) share no data folder, no credential store
//! entry and no local service.
//!
//! The app declares one [`ProcessIdentity`] static over its installed identity. An entry point of another copy
//! calls [`ProcessIdentity::run_as`] first; the first read decides, and a later rename is refused.

use std::path::PathBuf;
use std::sync::OnceLock;

use crate::mode::{self, AppId, Mode};
use crate::{AppRoot, Suite};

/// One copy of an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    /// The data folder, for [`crate::mode`].
    pub app: AppId,
    /// The stem of the local service names and of the credential store namespaces.
    pub name: &'static str,
    /// The file stem of the engine executable installed beside the window's.
    pub engine: &'static str,
    /// What that executable needs before the engine's own arguments.
    pub engine_args: &'static [&'static str],
}

impl Identity {
    /// The local service of `part`: `<name>-<part>`.
    pub fn service(&self, part: &str) -> String {
        format!("{}-{part}", self.name)
    }

    /// The copy's credential store namespace under the publisher's `domain`: `<domain>.<name>`.
    pub fn namespace(&self, domain: &str) -> String {
        format!("{domain}.{}", self.name)
    }
}

/// The identity latch of one process.
#[derive(Debug)]
pub struct ProcessIdentity {
    installed: Identity,
    current: OnceLock<Identity>,
}

impl ProcessIdentity {
    /// A latch that answers `installed` unless [`run_as`](Self::run_as) names another copy first.
    pub const fn new(installed: Identity) -> Self {
        Self {
            installed,
            current: OnceLock::new(),
        }
    }

    /// Names this process as another copy. An entry point calls it first, before any path, credential or service
    /// is resolved; once the identity was read or set it is refused.
    pub fn run_as(&self, identity: Identity) -> Result<(), String> {
        self.current
            .set(identity)
            .map_err(|_| "the app identity is already in use".to_string())
    }

    /// This process's identity. The first call settles it.
    pub fn get(&self) -> &Identity {
        self.current.get_or_init(|| self.installed)
    }

    /// The release-or-test decision for this copy ([`mode::init_or_exit`]), made once per process.
    pub fn mode(&self) -> &'static Mode {
        mode::init_or_exit(&self.get().app)
    }

    /// The per-user suite this copy's local services live under.
    pub fn suite(&self) -> Result<Suite, String> {
        mode::roots(&self.get().app, self.mode())
            .map(|roots| roots.suite)
            .map_err(|e| e.to_string())
    }

    /// The private directory `<app folder>/<rel>` of this copy, created owner-only. An app folder that is a link, belongs to
    /// someone else, or has a sibling whose name differs only in case is refused.
    pub fn data_dir(&self, rel: &str) -> Result<PathBuf, String> {
        let roots = mode::roots(&self.get().app, self.mode()).map_err(|e| e.to_string())?;
        AppRoot::for_app(&roots)
            .and_then(|root| root.data_dir(rel))
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTALLED: Identity = Identity {
        app: AppId::new("sample"),
        name: "sample",
        engine: "sample-engine",
        engine_args: &[],
    };
    const TESTER: Identity = Identity {
        app: AppId::new("sample"),
        name: "sample-dev",
        engine: "sample-dev",
        engine_args: &["--engine"],
    };

    #[test]
    fn the_first_read_settles_the_identity_and_a_later_rename_is_refused() {
        let latch = ProcessIdentity::new(INSTALLED);
        assert_eq!(latch.get(), &INSTALLED);
        assert!(latch.run_as(TESTER).is_err());
        assert!(latch.run_as(INSTALLED).is_err());
        assert_eq!(latch.get(), &INSTALLED);
    }

    #[test]
    fn a_copy_named_first_keeps_its_name_and_shares_none() {
        let latch = ProcessIdentity::new(INSTALLED);
        assert!(latch.run_as(TESTER).is_ok());
        assert!(latch.run_as(INSTALLED).is_err());
        assert_eq!(latch.get(), &TESTER);
        assert_eq!(latch.get().service("vault"), "sample-dev-vault");
        assert_eq!(
            latch.get().namespace("org.example"),
            "org.example.sample-dev"
        );
        assert_ne!(latch.get().service("vault"), INSTALLED.service("vault"));
    }
}

/// This process was started by Cargo (`cargo run`, `cargo test`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartedUnderCargo;

impl std::fmt::Display for StartedUnderCargo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("started under Cargo: access to the per-user suite is refused")
    }
}

impl std::error::Error for StartedUnderCargo {}

/// For a host that keeps a Cargo-started process away from the real per-user data: refused when
/// `CARGO` or `CARGO_MANIFEST_DIR` is set, empty or not. Call it before resolving a root; [`mode`]
/// never does.
pub fn refuse_under_cargo() -> Result<(), StartedUnderCargo> {
    refuse_when_set(|name| std::env::var_os(name).is_some())
}

fn refuse_when_set(set: impl Fn(&str) -> bool) -> Result<(), StartedUnderCargo> {
    if set("CARGO") || set("CARGO_MANIFEST_DIR") {
        return Err(StartedUnderCargo);
    }
    Ok(())
}

#[cfg(test)]
mod cargo_refusal_tests {
    use super::*;

    #[test]
    fn either_cargo_variable_refuses() {
        for name in ["CARGO", "CARGO_MANIFEST_DIR"] {
            assert_eq!(refuse_when_set(|n| n == name), Err(StartedUnderCargo));
        }
        assert_eq!(refuse_when_set(|_| false), Ok(()));
    }
}
