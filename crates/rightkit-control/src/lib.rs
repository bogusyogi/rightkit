pub mod pass;

pub const PROTOCOL: u32 = 2;
#[cfg(feature = "service")]
mod service;

#[cfg(feature = "service")]
pub use rightkit_daemon::{PeerPolicy, SigningIdentity};
#[cfg(all(
    feature = "service",
    any(windows, target_os = "macos", target_os = "linux")
))]
pub use service::{admit_dev_entry, isolated_engine};
#[cfg(feature = "service")]
pub use service::{builder, owner_session, CommandError, Control, OwnerSession};

#[cfg(all(target_os = "macos", feature = "live-window-test"))]
#[doc(hidden)]
pub use service::live;

// Check branch only: selects this crate for a hosted run; never merged.
