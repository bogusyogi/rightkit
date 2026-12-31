use crate::api::ExtensionsCtx;
use crate::api_permissions::enforce_trusted_source_authority;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{delete, get, post},
    Router,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

#[path = "config_trust.rs"]
mod config_trust;
pub use config_trust::*;
#[path = "openapi_routes.rs"]
mod openapi_routes;
pub use openapi_routes::*;
#[path = "handlers.rs"]
mod handlers;
use handlers::*;
#[path = "channel_probe.rs"]
mod channel_probe;
use channel_probe::*;
