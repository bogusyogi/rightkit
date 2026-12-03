pub mod pass;

pub const PROTOCOL: u32 = 2;
#[cfg(feature = "service")]
mod service;

#[cfg(feature = "service")]
pub use rightkit_daemon::{PeerPolicy, SigningIdentity};
#[cfg(feature = "service")]
pub use service::{builder, owner_session, CommandError, Control, OwnerSession};
