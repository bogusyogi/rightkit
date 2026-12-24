//! The one app root of a process: settled on first use, its suite kept alive for the process, and
//! the same root or the same error for every later caller.

use std::sync::OnceLock;

use crate::mode::{self, AppId, Mode, ModeInput, ProcessInput};
use crate::{AppRoot, Suite};

struct Settled {
    /// Keeps the run's suite alive for the process.
    _suite: Suite,
    root: AppRoot,
}

/// An app declares one `static SettledAppRoot` and takes every path from [`SettledAppRoot::root`].
/// What must run before a store opens (an import of older data) is the caller's, on that root.
pub struct SettledAppRoot {
    app: AppId,
    state: OnceLock<Result<Settled, String>>,
}

impl SettledAppRoot {
    pub const fn new(app: AppId) -> Self {
        Self {
            app,
            state: OnceLock::new(),
        }
    }

    /// The root, resolved once per process. The first call makes the run-mode decision
    /// ([`mode::init_or_exit`]), so a refused launch exits before any store exists. An error is the
    /// text of the [`SuiteError`](crate::SuiteError) or [`AppRootError`](crate::AppRootError).
    pub fn root(&self) -> Result<&AppRoot, String> {
        self.root_with(|| settle(&self.app, mode::init_or_exit(&self.app), &ProcessInput))
    }

    fn root_with(
        &self,
        settle: impl FnOnce() -> Result<Settled, String>,
    ) -> Result<&AppRoot, String> {
        match self.state.get_or_init(settle) {
            Ok(settled) => Ok(&settled.root),
            Err(error) => Err(error.clone()),
        }
    }
}

fn settle(app: &AppId, mode: &Mode, input: &dyn ModeInput) -> Result<Settled, String> {
    let roots = mode::roots_with(app, mode, input).map_err(|error| error.to_string())?;
    let root = AppRoot::for_app(&roots).map_err(|error| error.to_string())?;
    Ok(Settled {
        _suite: roots.suite,
        root,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SuiteError;
    use std::path::PathBuf;

    struct At(PathBuf);
    impl ModeInput for At {
        fn env(&self, _: &str) -> Option<String> {
            None
        }
        fn per_user_default(&self) -> Result<Suite, SuiteError> {
            Suite::at(&self.0)
        }
    }

    #[test]
    fn the_first_settlement_is_every_callers_root() {
        let base = Suite::per_run_temp("settled").unwrap();
        let orthic = base.root().join("Orthic Labs");
        let latch = SettledAppRoot::new(AppId::with_dir("sample", "Sample"));
        let first = latch
            .root_with(|| settle(&latch.app, &Mode::Release, &At(orthic.join("shared"))))
            .unwrap();
        assert_eq!(first.root(), orthic.join("Sample"));
        let again = latch
            .root_with(|| Err("settled twice".to_string()))
            .unwrap();
        assert_eq!(again.root(), first.root());
    }

    #[test]
    fn a_failed_settlement_stays_failed() {
        let latch = SettledAppRoot::new(AppId::new("sample"));
        assert!(latch.root_with(|| Err("no folder".to_string())).is_err());
        let again = latch.root_with(|| panic!("settled twice"));
        assert_eq!(again.err().as_deref(), Some("no folder"));
    }
}
