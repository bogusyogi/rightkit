// Time and timezone tool — built-in, no external server needed.
//
// Provides current time in any IANA timezone and converts between timezones.
// Agents need this for logging, scheduling, date math, and timezone-aware responses.

use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
mod tool;
pub use tool::*;
mod datetime;
pub use datetime::*;
mod ops;
pub use ops::*;
mod parsing;
pub use parsing::*;
