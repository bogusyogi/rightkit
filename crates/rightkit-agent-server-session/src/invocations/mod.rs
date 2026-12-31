//! Storage projection, replay and settlement of interrupted tool effects.

use rightkit_agent_engine_protocol::{ProtocolEvent, ToolCall, TranscriptMessage};
use rightkit_agent_server_log::lock_recover;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

mod records;
mod replay;
mod storage;

pub use records::*;
pub use replay::*;
pub use storage::*;

pub fn schema_version(tool_name: &str, schema: &Value) -> String {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    hasher.update(tool_name.as_bytes());
    hasher.update(b"\0");
    hasher.update(serde_json::to_string(schema).unwrap_or_default().as_bytes());
    // The first 8 bytes of the digest: 16 lowercase hex characters.
    let digest = hasher.finalize();
    format!("sha256:{}", &digest[..16])
}
