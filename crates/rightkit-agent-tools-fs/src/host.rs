//! What the file tools need from the process-execution side, passed in as a value: the recovery of
//! stored command output and the sandboxed launch of a helper process. The execution crate owns the
//! concrete implementations.

#[cfg(feature = "host")]
use rightkit_sandbox::execution::ProcessLaunchAdapter;
#[cfg(feature = "host")]
use std::path::{Path, PathBuf};
#[cfg(feature = "host")]
use std::sync::Arc;

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct FileToolHost {
    /// The sandboxed launch adapter for the rich-file parser process.
    #[cfg(feature = "host")]
    pub launch_adapter: fn() -> Arc<dyn ProcessLaunchAdapter>,
    /// The stored command output a short `shell-output/<name>.txt` path names, if it names one.
    #[cfg(feature = "host")]
    pub output_alias: fn(&str, &Path, &str) -> Option<PathBuf>,
    /// Why a stored command output of this session cannot be read, if it cannot.
    #[cfg(feature = "host")]
    pub recovery_unavailable: fn(&Path, &str) -> Option<&'static str>,
}

#[cfg(test)]
impl FileToolHost {
    /// For this crate's tests, which have no stored command output and launch no helper.
    pub(crate) const TEST: Self = Self {
        #[cfg(feature = "host")]
        launch_adapter: || unreachable!("no test of this crate launches a helper process"),
        #[cfg(feature = "host")]
        output_alias: |_, _, _| None,
        #[cfg(feature = "host")]
        recovery_unavailable: |_, _| None,
    };
}
