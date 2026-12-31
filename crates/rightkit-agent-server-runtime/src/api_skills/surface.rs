use crate::api::BenchmarksCtx;
use crate::api_permissions::enforce_trusted_source_authority;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use rightkit_agent_server_contract::skills_ctx::SkillsCtx;
pub use rightkit_agent_server_session::skills::*;
use rightkit_agent_skills::{SkillCategory, SkillLifecycle, SkillManifest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path as FsPath, PathBuf};

#[path = "routes.rs"]
mod routes;
pub use routes::*;
#[path = "workspace_skills.rs"]
mod workspace_skills;
pub use workspace_skills::*;
#[path = "openapi_components_core.rs"]
mod openapi_components_core;
use openapi_components_core::*;
#[path = "openapi_components_governance.rs"]
mod openapi_components_governance;
use openapi_components_governance::*;
#[path = "openapi.rs"]
mod openapi;
pub use openapi::*;
#[path = "commands_inventory.rs"]
mod commands_inventory;
pub use commands_inventory::*;
#[path = "types.rs"]
mod types;
use types::*;
#[path = "handlers_basic.rs"]
mod handlers_basic;
use handlers_basic::*;
#[path = "governance.rs"]
mod governance;
use governance::*;
#[path = "benchmark.rs"]
mod benchmark;
use benchmark::*;
#[path = "lifecycle.rs"]
mod lifecycle;
use lifecycle::*;
#[path = "files.rs"]
mod files;
use files::*;
#[path = "rendering_provenance.rs"]
mod rendering_provenance;
use rendering_provenance::*;
#[path = "skill_write.rs"]
mod skill_write;
use skill_write::*;
#[path = "bundled.rs"]
mod bundled;
use bundled::*;
