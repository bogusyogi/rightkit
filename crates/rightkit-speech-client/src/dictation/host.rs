use std::path::{Path, PathBuf};

use crate::{read_live_record, ClientError, HostLauncher, HostRole};
use serde::Serialize;

pub const CLIENT_ROLE: HostRole = HostRole::Neutral;

pub struct NeverLaunch;

impl HostLauncher for NeverLaunch {
    fn launch(&self, _suite_root: &Path, _engine_path: &Path) -> Result<(), ClientError> {
        Err(ClientError::NoService)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Hidden,
    NeedsHost,
    Ready,
}

pub fn suite_root() -> Option<PathBuf> {
    rightkit_roots::Suite::per_user_default()
        .ok()
        .map(|suite| suite.root().to_path_buf())
}

pub const fn os_has_speech_host() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

pub fn availability(os_has_host: bool, root: Option<&Path>) -> Availability {
    if !os_has_host {
        return Availability::Hidden;
    }
    match root.and_then(read_live_record) {
        Some(_) => Availability::Ready,
        None => Availability::NeedsHost,
    }
}

pub fn availability_here() -> Availability {
    availability(os_has_speech_host(), suite_root().as_deref())
}
