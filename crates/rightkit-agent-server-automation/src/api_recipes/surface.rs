use crate::api::{
    lock_recover, now_iso, now_millis, push_session_artifact, trust_envelope, AutomationCtx,
};
use crate::api_permissions::enforce_trusted_source_authority;
use crate::api_toolsets::resolve_toolset_profile_with_config;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json},
    routing::{get, post},
    Router,
};
use rightkit_agent_engine_protocol::{ArtifactRow, ContentTrust, ProtocolEvent, TranscriptMessage};
use rightkit_agent_recipes::{
    build_recipe_deeplink, parse_recipe_deeplink, recipe_checksum, render_recipe, stable_recipe_id,
    validate_recipe_with_catalog, InstalledRecipe, Recipe, RecipeDeeplink, RecipeRun,
    RecipeRunStatus, RecipeSource, RecipeStoreSnapshot, RenderedRecipe,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path as FsPath;

#[path = "routes_types.rs"]
mod routes_types;
pub use routes_types::*;
#[path = "openapi.rs"]
mod openapi;
pub use openapi::*;
#[path = "install_validate.rs"]
mod install_validate;
use install_validate::*;
#[path = "run_deeplink_schedule.rs"]
mod run_deeplink_schedule;
pub(crate) use run_deeplink_schedule::recipe_refusal;
use run_deeplink_schedule::*;
#[path = "store_schedule_helpers.rs"]
mod store_schedule_helpers;
pub use store_schedule_helpers::*;
#[path = "error.rs"]
mod error;
use error::*;
