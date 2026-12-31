use crate::api::{lock_recover, now_iso, now_millis, require_license_feature, DaemonState};
use crate::api_permissions::enforce_trusted_source_authority;
use crate::api_stores::default_instincts_store_path;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, post, put},
    Router,
};
use rightkit_agent_server_stores::skillopt_ctx::SkillOptCtx;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::io::Write as _;
use std::path::Path as FsPath;

#[path = "routes_and_types.rs"]
mod routes_and_types;
pub use routes_and_types::*;
#[path = "openapi.rs"]
mod openapi;
pub use openapi::*;
#[path = "skillopt_handlers.rs"]
mod skillopt_handlers;
pub use skillopt_handlers::*;
#[path = "learning_handlers.rs"]
mod learning_handlers;
use learning_handlers::*;
#[path = "harness_radar.rs"]
mod harness_radar;
use harness_radar::*;
#[path = "observability_handlers.rs"]
mod observability_handlers;
use observability_handlers::*;
#[path = "resource_metrics.rs"]
mod resource_metrics;
pub use resource_metrics::*;
#[path = "qualification_matrix.rs"]
mod qualification_matrix;
use qualification_matrix::*;
#[path = "context_status_api.rs"]
mod context_status_api;
use context_status_api::*;
#[path = "context_adapt_api.rs"]
mod context_adapt_api;
pub use context_adapt_api::*;
