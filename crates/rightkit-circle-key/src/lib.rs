//! A key for cloud containers that allows chat and nothing else.
//!
//! ```text
//! owner device  signs  cloud grant      {id, scope "chat", cloud public key, issued, ends (at most 90 days)}
//! cloud key     signs  session grant    {id, parent, scope "chat", session keys, issued, ends (at most 24 h)}
//! owner device  signs  removal list     {seq, issued, removed ids}
//! ```
//!
//! A [`Checker`] accepts a [`Chain`] (cloud grant and session grant) only when the owner signed the parent, the parent's
//! key signed the child, both are current, the child does not end after its parent, both are scope `chat`, and neither
//! id was on any removal list it has seen. Removing the parent removes every child. An id once removed stays removed,
//! so an older list, or one from an owner device that had not heard of it, cannot bring a key back.
//!
//! A session's id is derived from its own keys, so a cloud key cannot sign a child under the address of another device.
//! A child cannot sign a child: the checker takes exactly two levels, and the parent must be signed by an owner device.
//!
//! The crate holds no clock: every check takes the time in seconds.

mod checker;
mod credential;
#[cfg(feature = "keys")]
mod keys;
mod signed;

pub use checker::{Checker, Refused, Removed, Session, CLOCK_SKEW_SECS};
pub use credential::{
    session_id, Chain, CloudGrant, Removals, SessionGrant, CHAT_SCOPE, MAX_CLOUD_SECS, MAX_REMOVED,
    MAX_SESSION_SECS,
};
#[cfg(feature = "keys")]
pub use keys::{new_id, Keys};
pub use signed::{encode, verify_signature, PublicKeys, Sign, Signed};
