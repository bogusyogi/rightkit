#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! RightPass agent access (work orders W4-04, W4-05, W4-06). See `agent` for the method table.
//!
//! [`wire`] is what both ends share: an agent's key pair and the signature every agent request carries. The engine
//! side (feature `engine`, on by default) is everything else.
#[cfg(feature = "engine")]
pub mod agent;
#[cfg(feature = "engine")]
pub use agent::{
    AgentConfig, AgentEngine, Clock, FillRequest, FillSink, RECEIPTS_TITLE, STATE_TITLE,
};
#[cfg(feature = "engine")]
pub mod owner_check;
#[cfg(feature = "engine")]
pub use owner_check::{Approval, OwnerCheck, OwnerRefusal, PasswordCheck, SystemOwnerCheck};
pub mod wire;
