use rightkit_context_runtime::background_review::{
    BackgroundReviewScheduler, JsonlBackgroundReviewObservationSink,
    JsonlBackgroundReviewProposalAdmission, DEFAULT_CONFIG_RELATIVE_PATH,
    DEFAULT_OBSERVATIONS_RELATIVE_PATH, DEFAULT_PROPOSALS_RELATIVE_PATH,
};
use rightkit_context_runtime::{adapt_service, MemDb, MemoryStore};

/// Puts the process environment back when the test ends, also when an assertion fails.
struct Environment(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl Drop for Environment {
    fn drop(&mut self) {
        for (key, value) in &self.0 {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

#[test]
fn no_environment_variable_moves_the_review_files() {
    let root = tempfile::tempdir().unwrap();
    let decoy = tempfile::tempdir().unwrap();
    let elsewhere = decoy.path().join("redirected");
    let names = [
        "RIGHTKIT_CONTEXT_BACKGROUND_REVIEW_CONFIG",
        "RIGHTKIT_CONTEXT_BACKGROUND_REVIEW_OBSERVATIONS",
        "RIGHTKIT_CONTEXT_BACKGROUND_REVIEW_PROPOSALS",
        "RIGHTKIT_CONTEXT_BACKGROUND_SEMANTIC_PROVIDER_ENDPOINT",
    ];
    let _environment = Environment(
        names
            .into_iter()
            .map(|name| (name, std::env::var_os(name)))
            .collect(),
    );
    for name in names {
        std::env::set_var(name, &elsewhere);
    }

    assert_eq!(
        BackgroundReviewScheduler::config_path_for_workspace(root.path()),
        root.path().join(DEFAULT_CONFIG_RELATIVE_PATH)
    );
    assert_eq!(
        JsonlBackgroundReviewObservationSink::from_workspace_root(root.path()).path(),
        root.path().join(DEFAULT_OBSERVATIONS_RELATIVE_PATH)
    );
    assert_eq!(
        JsonlBackgroundReviewProposalAdmission::from_workspace_root(root.path()).path(),
        root.path().join(DEFAULT_PROPOSALS_RELATIVE_PATH)
    );

    let database = root.path().join("tools/.cache/memory/cortex-engine.db");
    std::fs::create_dir_all(database.parent().unwrap()).unwrap();
    let store = MemoryStore::try_open_lexical(MemDb::open(&database).unwrap()).unwrap();
    let status = adapt_service::status(&store, "repo:paths", None).unwrap();
    let learner = &status["lanes"]["background_learner"];
    assert_eq!(learner["provider_endpoint_configured"], false);
    let sink = learner["proposal_sink"]["path"].as_str().unwrap();
    assert!(!std::path::Path::new(sink).starts_with(decoy.path()));
}
