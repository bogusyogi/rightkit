use crate::api::{lock_recover, require_license_feature, DaemonState};
use crate::api_permissions::enforce_trusted_source_authority;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, patch, post, put},
    Router,
};
pub(crate) use rightkit_agent_server_launch::execution::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::PathBuf;

#[path = "routes_and_types.rs"]
mod routes_and_types;
pub(crate) use routes_and_types::*;
#[path = "openapi.rs"]
mod openapi;
pub(crate) use openapi::*;
#[path = "backend_handlers.rs"]
mod backend_handlers;
use backend_handlers::*;
#[path = "process_handlers.rs"]
mod process_handlers;
use process_handlers::*;
#[path = "errors_and_resolution.rs"]
mod errors_and_resolution;
pub(crate) use errors_and_resolution::*;
#[path = "backend_settings.rs"]
mod backend_settings;
use backend_settings::*;
#[path = "workspace_store.rs"]
mod workspace_store;
use workspace_store::*;
#[path = "process_rows.rs"]
mod process_rows;
use process_rows::*;

#[cfg(test)]
#[path = "contract_tests.rs"]
mod contract_tests;
