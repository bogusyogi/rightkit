//! Private dev-entry support. Product command hosting belongs to rightkit-agent-tools.
pub mod app_data;
pub const PROTOCOL: u32 = 2;

#[cfg(feature = "service")]
mod service;
#[cfg(feature = "service")]
pub use rightkit_daemon::{PeerPolicy, SigningIdentity};
#[cfg(all(target_os = "macos", feature = "live-window-test"))]
#[doc(hidden)]
pub use service::live;
#[cfg(all(
    feature = "service",
    any(windows, target_os = "macos", target_os = "linux")
))]
pub use service::{admit_dev_entry, isolated_engine, session_suite};
#[cfg(feature = "service")]
pub use service::{builder, owner_session, CommandError, Control, OwnerSession};

#[cfg(feature = "service")]
mod entry;
#[cfg(feature = "service")]
pub mod isolated;
#[cfg(feature = "service")]
mod recovery;
#[cfg(feature = "service")]
mod session;
#[cfg(feature = "service")]
pub use entry::*;
