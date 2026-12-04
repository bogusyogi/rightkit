#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Engine side of RightPass agent access (work orders W4-04, W4-05, W4-06). See `agent` for the method table.
pub mod agent;
pub use agent::{AgentConfig, AgentEngine, Clock, RECEIPTS_TITLE, STATE_TITLE};
