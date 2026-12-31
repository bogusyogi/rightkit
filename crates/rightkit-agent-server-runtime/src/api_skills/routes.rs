use super::*;

/// The skills route that starts sessions and so still holds the whole daemon state (#3891).
pub fn skill_benchmark_routes() -> Router<BenchmarksCtx> {
    Router::new().route(
        "/skills/proposals/{id}/run-benchmark",
        post(run_skill_proposal_benchmark_handler),
    )
}

pub fn skills_routes() -> Router<SkillsCtx> {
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
