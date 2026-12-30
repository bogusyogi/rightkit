use crate::api::{lock_recover, DaemonState};
use crate::api_permissions::enforce_trusted_source_authority;
use crate::api_tool_schemas::schema_version;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use rightkit_agent_coding_tools::registry::ToolRegistry;
use rightkit_agent_engine_protocol::{ProtocolEvent, ToolCall, TranscriptMessage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};

#[path = "persist_routes_types.rs"]
mod persist_routes_types;
pub use persist_routes_types::*;
#[path = "handlers.rs"]
mod handlers;
use handlers::*;
#[path = "replay.rs"]
mod replay;
pub(crate) use replay::*;
#[path = "storage_redaction.rs"]
mod storage_redaction;
use storage_redaction::*;
#[path = "openapi.rs"]
mod openapi;
pub(crate) use openapi::*;
