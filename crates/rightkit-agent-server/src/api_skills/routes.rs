use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use rightkit_agent_skills::{SkillCategory, SkillEffects, SkillLifecycle, SkillManifest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path as FsPath, PathBuf};

use crate::api::DaemonState;
use crate::api_permissions::enforce_trusted_source_authority;

pub(crate) fn default_skills_dirs() -> Vec<PathBuf> {
    let mut dirs = users_skills_dirs();
    dirs.extend(bundled_skills_dir());
    dirs
}

/// The skill folders that are the user's own; a skill the user makes or changes goes into the first.
fn users_skills_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(root) = rightkit_agent_config::state_root() {
        dirs.push(root.join("skills"));
    }
    // The shared user folders other agents also read (mcp D32): the user's own, so they are
    // scanned like the host's. A project's `.agents/skills` is never a root here (R13): see
    // `rightkit_agent_skills::discover_project_skill_candidates`.
    if crate::host_options::shared_user_skill_dirs() {
        if let Some(home) = rightkit_agent_config::os_home_dir() {
            dirs.push(rightkit_agent_skills::user_shared_skill_dir(&home));
            // The user's own Claude Code skills folder, read the same way.
            dirs.push(rightkit_agent_skills::user_claude_skill_dir(&home));
        }
    }
    dirs
}

pub(crate) fn skills_routes() -> Router<DaemonState> {
    Router::new()
        .route("/skills", get(list_skills_handler))
        .route("/skills/install", post(install_skill_handler))
        .route(
            "/skills/provenance-review",
            post(review_skill_provenance_handler),
        )
        .route(
            "/skills/proposals",
            get(list_skill_proposals_handler).post(create_skill_proposal_handler),
        )
        .route(
            "/skills/proposals/{id}/quarantine",
            post(quarantine_skill_proposal_handler),
        )
        .route(
            "/skills/proposals/{id}/benchmark",
            post(record_skill_proposal_benchmark_handler),
        )
        .route(
            "/skills/proposals/{id}/run-benchmark",
            post(run_skill_proposal_benchmark_handler),
        )
        .route("/workspace/skills", get(list_workspace_skills_handler))
        .route(
            "/workspace/skills/activate",
            post(activate_workspace_skill_handler),
        )
        .route(
            "/workspace/skills/deactivate",
            post(deactivate_workspace_skill_handler),
        )
        .route("/skills/{slug}/quarantine", post(quarantine_skill_handler))
        .route("/skills/{slug}/activate", post(activate_skill_handler))
        .route("/skills/{slug}/retire", post(retire_skill_handler))
        .route(
            "/skills/{slug}",
            get(read_skill_handler)
                .put(save_skill_handler)
                .delete(delete_skill_handler),
        )
}
