pub use rightkit_context_store::service::*;
use std::path::Path;
use std::path::PathBuf;

mod resident_blueprint;
pub use resident_blueprint::runtime_from_installed_exe;

/// The resident's paths: its state root, the Cortex database inside it, and where the binary
/// was found (`Helpers/` in an installed the host app).
pub struct Runtime {
    pub workspace_root: PathBuf,
    pub db: PathBuf,
    pub stable_current: Option<PathBuf>,
    pub version_root: Option<PathBuf>,
}
