//! The circle host role's entry point: how any eligible Right app hosts the one device circle.
//!
//! One hosting rule covers the Membrane resident, the intelligence resident and the device circle
//! host (`docs/SERVICE-HOSTING.md`, confirmed by Adrian on 7 December 2026): the first eligible app
//! to need the circle starts it and owns it, there is no takeover, and an app that opens later uses
//! the host that is already running. When the owner quits, its host stops after a bounded drain and
//! the next app that needs the circle starts its own. Pulse or CodeRight may host the circle; the
//! always-on computer is the one persistent host.
//!
//! This module is the interface frozen at CW1 (row H-1, Prana MSH-1): the host field, the status
//! shape, the state root and the trait a host implements. Prana CIR-2 moves Pulse's host logic
//! behind it in CW2b (row H-3). Hosting is transport and device identity only: it gives the host app
//! no access to another app's records.

use std::path::PathBuf;
use std::time::Duration;

use rightkit_fs::app_dirs::{AppDirs, AppId, Options};
use serde::{Deserialize, Serialize};

/// The service name every host reports in its status and locks under.
pub const CIRCLE_SERVICE: &str = "device-circle";

/// The folder of the circle's state under the suite: `<data base>/Orthic Labs/DeviceLink/state`.
pub const CIRCLE_PRODUCT_DIR_NAME: &str = "DeviceLink";

/// Where Pulse kept the circle before this entry point, relative to Pulse's app root. A host
/// migrates it once into [`circle_state_root`] and never deletes it.
pub const LEGACY_PULSE_CIRCLE_DIR: &str = "devicelink";

/// The environment variable naming the relay's allow file on the computer that decides relay
/// admission. [`LEGACY_RELAY_ADMIT_FILE_ENV`] is still read when this one is unset.
pub const RELAY_ADMIT_FILE_ENV: &str = "RIGHTKIT_RELAY_ADMIT_FILE";

/// The name Pulse used for [`RELAY_ADMIT_FILE_ENV`].
pub const LEGACY_RELAY_ADMIT_FILE_ENV: &str = "PULSE_RELAY_ADMIT_FILE";

/// How long a stopping host lets requests in flight finish before it closes.
pub const DEFAULT_STOP_DRAIN: Duration = Duration::from_secs(5);

/// The circle's state root: `<data base>/Orthic Labs/DeviceLink/state`, with `%LOCALAPPDATA%` as
/// the Windows base and `~/Library/Application Support` as the Mac base. One per OS user, opened
/// only by the host that holds the circle lock. It holds the paired-device registry, the phone
/// outbox, relay admission state, push registrations and, on a headless Linux host, the identity
/// seed file. `None` when the per-user folders cannot be resolved.
pub fn circle_state_root() -> Option<PathBuf> {
    let options = Options::current().dev(false);
    let app = AppId::new(
        CIRCLE_PRODUCT_DIR_NAME,
        Some(rightkit_roots::SUITE_DIR_NAME),
    );
    AppDirs::resolve_with(&app, &options, &|key| std::env::var_os(key))
        .ok()
        .map(|dirs| dirs.local.join("state"))
}

/// The relay allow file this computer writes, if it decides relay admission: the absolute path in
/// [`RELAY_ADMIT_FILE_ENV`], else in [`LEGACY_RELAY_ADMIT_FILE_ENV`].
pub fn relay_admit_file() -> Option<PathBuf> {
    [RELAY_ADMIT_FILE_ENV, LEGACY_RELAY_ADMIT_FILE_ENV]
        .iter()
        .filter_map(|key| std::env::var_os(key))
        .map(PathBuf::from)
        .find(|path| path.is_absolute())
}

/// What [`migrate_legacy_circle`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircleMigration {
    /// There is no legacy folder; nothing to do.
    NoLegacy,
    /// The circle state root already exists; the legacy folder, if any, is left alone and not read.
    AlreadyMigrated,
    /// The legacy folder was moved to the circle state root in one rename.
    Moved,
    /// The two folders are on different volumes, so one rename cannot move it. Nothing changed: the host keeps using the
    /// legacy folder, and status says so, until the owner moves it. Copying and deleting is never done here, because the
    /// old folder is the owner's data.
    LeftInPlace,
}

/// Move Pulse's legacy circle folder (`legacy`, normally `<Pulse app root>/devicelink`) to the circle state root
/// (`target`, from [`circle_state_root`]), once, while the caller holds the circle lock. Only a single rename on one
/// volume is used, so a crash leaves the whole tree at one place or the other and nothing is ever half-moved, merged,
/// overwritten or deleted. A legacy path that is a symlink or not a directory is refused.
pub fn migrate_legacy_circle(
    legacy: &std::path::Path,
    target: &std::path::Path,
) -> std::io::Result<CircleMigration> {
    use std::io::{Error, ErrorKind};
    if std::fs::symlink_metadata(target).is_ok() {
        return Ok(CircleMigration::AlreadyMigrated);
    }
    let meta = match std::fs::symlink_metadata(legacy) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(CircleMigration::NoLegacy),
        Err(error) => return Err(error),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "the legacy circle folder is not a real directory",
        ));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(legacy, target) {
        Ok(()) => Ok(CircleMigration::Moved),
        Err(error) if is_cross_device(&error) => Ok(CircleMigration::LeftInPlace),
        Err(error) => Err(error),
    }
}

fn is_cross_device(error: &std::io::Error) -> bool {
    // EXDEV on Unix; ERROR_NOT_SAME_DEVICE on Windows.
    let code = error.raw_os_error();
    (cfg!(unix) && code == Some(18)) || (cfg!(windows) && code == Some(17))
}

/// Which app hosts a service: `pulse`, `coderight`, another app's id, or `none`. The same values
/// are used by every shared resident's status (the Membrane resident, the intelligence resident and
/// the circle), so one view can list every service with its host.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HostName(String);

/// A host name that is not `none` or an app id of lowercase ASCII letters, digits and hyphens.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("host name {0:?} is not `none` or an app id of lowercase letters, digits and hyphens")]
pub struct InvalidHostName(pub String);

impl HostName {
    pub const NONE: &'static str = "none";
    pub const PULSE: &'static str = "pulse";
    pub const CODERIGHT: &'static str = "coderight";

    /// Validates `name` as `none` or an app id (1 to 32 of `a-z`, `0-9`, `-`, not starting or
    /// ending with `-`).
    pub fn new(name: impl Into<String>) -> Result<HostName, InvalidHostName> {
        let name = name.into();
        let bytes = name.as_bytes();
        let shape = !bytes.is_empty()
            && bytes.len() <= 32
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
            && bytes.first() != Some(&b'-')
            && bytes.last() != Some(&b'-');
        if shape {
            Ok(HostName(name))
        } else {
            Err(InvalidHostName(name))
        }
    }

    /// No app hosts the service.
    pub fn none() -> HostName {
        HostName(Self::NONE.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_none(&self) -> bool {
        self.0 == Self::NONE
    }
}

impl TryFrom<String> for HostName {
    type Error = InvalidHostName;

    fn try_from(value: String) -> Result<HostName, InvalidHostName> {
        HostName::new(value)
    }
}

impl From<HostName> for String {
    fn from(value: HostName) -> String {
        value.0
    }
}

/// What a shared resident reports about who hosts it. `persistent` is true only on the always-on
/// computer, which hosts with no desktop session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceHostStatus {
    pub service: String,
    pub host: HostName,
    pub persistent: bool,
}

impl ServiceHostStatus {
    /// The circle's status when no host holds the lock.
    pub fn unhosted() -> ServiceHostStatus {
        ServiceHostStatus {
            service: CIRCLE_SERVICE.to_owned(),
            host: HostName::none(),
            persistent: false,
        }
    }
}

/// Whether a caller that lost the host may send a request again. Only a read, a request known not
/// to have been sent, or an operation carrying a durable idempotency key is repeated, and only
/// once; anything else comes back as uncertain and is settled by a read-back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryBasis {
    Read,
    NotSent,
    IdempotencyKey,
    Other,
}

impl RetryBasis {
    pub fn may_retry_once(self) -> bool {
        !matches!(self, RetryBasis::Other)
    }
}

/// An app hosting the circle through this entry point. One host per machine and OS user, enforced
/// by the circle lock taken before [`circle_state_root`] is opened; a second app that finds the
/// lock held uses the running host and never asks it to yield.
pub trait CircleHost: Send + Sync {
    /// Who this host is, and whether it is the persistent host of the always-on computer.
    fn status(&self) -> ServiceHostStatus;

    /// Stop hosting: refuse new requests, let requests in flight finish for at most `drain`, then
    /// release the circle lock.
    fn stop(&self, drain: Duration);
}
