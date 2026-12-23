//! The one host of this crate's unit tests (the registration holds for the whole test process). It
//! refuses keys, the data folder and log files, so no test reaches the user's own.
use crate::host::{set_host, Channel, DirKind, KeyStoreError, MailStoreHost, ProtectedKeyStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct TestHost;

impl MailStoreHost for TestHost {
    fn app_slug(&self) -> &str {
        "mail-store-tests"
    }
    fn product_name(&self) -> &str {
        "Mail Store Tests"
    }
    fn key_store(&self) -> Result<Arc<dyn ProtectedKeyStore>, KeyStoreError> {
        Err(KeyStoreError::unavailable("the unit tests keep no keys"))
    }
    fn data_dir_checked(&self) -> Result<(PathBuf, DirKind), String> {
        Err("the unit tests have no data folder".into())
    }
    fn build(&self) -> (Channel, String) {
        (Channel::Dev, "test".into())
    }
    fn append_rotating_log(&self, _: &Path, _: u64, _: &str) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// Registers the host; every later call leaves the first one in place.
pub(crate) fn register() {
    set_host(Box::new(TestHost));
}
