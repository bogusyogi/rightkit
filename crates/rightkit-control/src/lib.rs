//! Transitional compatibility exports. New product hosts use rightkit-agent-tools and
//! private dev entries use rightkit-qa-host. Removed with the last legacy consumer.
#[cfg(all(target_os = "macos", feature = "live-window-test"))]
#[doc(hidden)]
pub use rightkit_qa_host::live;
#[cfg(all(
    feature = "service",
    any(windows, target_os = "macos", target_os = "linux")
))]
pub use rightkit_qa_host::{admit_dev_entry, isolated_engine};
#[cfg(feature = "service")]
pub use rightkit_qa_host::{
    builder, owner_session, CommandError, Control, OwnerSession, PeerPolicy, SigningIdentity,
};
pub use rightkit_qa_host::{pass, PROTOCOL};
