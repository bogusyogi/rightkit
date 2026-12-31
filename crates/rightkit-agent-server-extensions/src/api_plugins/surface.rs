use crate::api::{now_iso, now_millis, ExtensionsCtx};
use crate::api_permissions::enforce_trusted_source_authority;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
pub use rightkit_agent_engine_api_integrations::discovery::{
    discover_plugin_report, discover_plugins, plugin_manifests_with_roots,
};
pub use rightkit_agent_engine_api_integrations::plugin_manifest::{
    default_plugin_dir, plugin_manifest_json, plugin_manifest_json_with_provenance,
};
pub use rightkit_agent_engine_api_integrations::plugin_signature::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path as FsPath, PathBuf};

#[path = "config.rs"]
mod config;
#[path = "openapi.rs"]
mod openapi;
pub use openapi::*;
#[path = "discovery_middleware.rs"]
mod discovery_middleware;
pub use discovery_middleware::*;
#[path = "install_local.rs"]
mod install_local;
pub(crate) use install_local::*;
#[path = "marketplace.rs"]
mod marketplace;
pub(crate) use marketplace::*;
#[path = "package.rs"]
mod package;
pub(crate) use package::*;
#[path = "routes_handlers.rs"]
mod routes_handlers;
#[path = "signature_provenance.rs"]
mod signature_provenance;
pub use routes_handlers::*;
