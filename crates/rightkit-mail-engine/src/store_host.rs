//! What the app supplies to `rightkit-mail-store`: its identity, the database key in the OS
//! credential store, the per-user data folder (`rightkit_roots::mode`, always `Mode::Release`), the
//! build channel and the rotating log writer. Registered once per process by [`install`].
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use rightkit_mail_store::host::{
    set_host, Channel, DirKind, KeyStoreError, MailStoreHost, ProtectedKeyStore,
};
use rightkit_roots::mode::{decide, roots_with, AppRoots, Mode, ProcessInput, Refusal};
use rightkit_roots::AppRoot;

use crate::host::host;

/// The run-time decision, made once per process against the real environment.
/// Reads nothing and is `Mode::Release`.
pub(crate) fn process_mode() -> &'static Result<Mode, Refusal> {
    static MODE: OnceLock<Result<Mode, Refusal>> = OnceLock::new();
    MODE.get_or_init(|| decide(&host().identity.app, &ProcessInput))
}

fn refused(why: impl std::fmt::Display) -> String {
    format!(
        "refusing the real {} data folder: {why}",
        host().identity.product_name
    )
}

/// The release data folder under `<organisation>` (`mode::roots`).
fn new_default() -> Result<AppRoots, String> {
    roots_with(&host().identity.app, &Mode::Release, &ProcessInput).map_err(refused)
}

/// The folder this process may use, refused until the 0.1.x database has been moved, so nothing
/// opens an empty one.
fn usable_roots() -> Result<AppRoots, String> {
    match process_mode() {
        Ok(Mode::Release) => {
            crate::data_move::ensure_usable()?;
            new_default()
        }
        Err(refusal) => Err(refused(refusal)),
    }
}

/// The core's own data-folder decision, checked against the folder the shell resolved.
pub(crate) fn verify_shell_dir(shell_dir: &Path) -> Result<(), String> {
    AppRoot::for_app(&usable_roots()?)
        .and_then(|root| root.verify_peer_dir(shell_dir))
        .map_err(refused)
}

struct StoreHost;

impl MailStoreHost for StoreHost {
    fn app_slug(&self) -> &str {
        host().identity.app.id()
    }
    fn product_name(&self) -> &str {
        host().identity.product_name
    }
    fn key_store(&self) -> Result<Arc<dyn ProtectedKeyStore>, KeyStoreError> {
        crate::credential_store::db_key_store()
    }
    fn cache_key(&self) -> Result<[u8; 32], String> {
        crate::credential_store::cache_key()
    }
    fn legacy_staging_accounts(&self) -> Vec<String> {
        crate::credential_store::db_key_legacy_staging()
    }
    fn data_dir_checked(&self) -> Result<(PathBuf, DirKind), String> {
        Ok((usable_roots()?.app_dir, DirKind::Default))
    }
    fn build(&self) -> (Channel, String) {
        let info = (host().build)();
        let channel = match info.channel {
            crate::build_info::Channel::Dev => Channel::Dev,
            crate::build_info::Channel::Release => Channel::Release,
        };
        (channel, info.commit_short)
    }
    fn append_rotating_log(&self, path: &Path, max: u64, line: &str) -> std::io::Result<()> {
        crate::append_rotating_log(path, max, line)
    }
}

/// Register the host with the store. Called by `host::install`, before any use of the data folder
/// or the database; a second call is a no-op.
pub(crate) fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if !set_host(Box::new(StoreHost)) {
            let prefix = host().identity.log_prefix;
            eprintln!("[{prefix}] a mail-store host was already registered; it stays");
        }
        if !rightkit_mail_store::db::semantic::model_install::set_download_base_url(
            host().embed_model_base_url,
        ) {
            let prefix = host().identity.log_prefix;
            eprintln!("[{prefix}] the model download address was already set; it stays");
        }
    });
}
