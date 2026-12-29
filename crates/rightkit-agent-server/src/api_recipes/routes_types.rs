use super::*;

pub(crate) fn recipe_routes() -> Router<DaemonState> {
    Router::new()
        .route("/recipes", get(list_recipes_handler))
        .route("/recipes/install", post(install_recipe_handler))
        .route("/recipes/install-file", post(install_recipe_file_handler))
        .route("/recipes/install-url", post(install_recipe_url_handler))
        .route("/recipes/validate", post(validate_recipe_handler))
        .route("/recipes/render", post(render_recipe_handler))
        .route(
            "/recipes/deeplink/parse",
            post(parse_recipe_deeplink_handler),
        )
        .route("/recipes/{id}/run", post(run_recipe_handler))
        .route("/recipes/{id}/schedule", post(schedule_recipe_handler))
        .route(
            "/recipes/{id}/deeplink",
            post(create_recipe_deeplink_handler),
        )
        .route("/recipes/{id}/runs", get(list_recipe_runs_handler))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct InstallRecipeRequest {
    pub(super) recipe: Recipe,
    pub(super) source: Option<RecipeSource>,
    pub(super) source_uri: Option<String>,
    #[serde(default)]
    pub(super) trusted: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct InstallRecipeFileRequest {
    pub(super) path: String,
    #[serde(default)]
    pub(super) trusted: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct InstallRecipeUrlRequest {
    pub(super) url: String,
    #[serde(default)]
    pub(super) trusted: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ValidateRecipeRequest {
    pub(super) recipe: Recipe,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RenderRecipeRequest {
    pub(super) recipe_id: Option<String>,
    pub(super) recipe: Option<Recipe>,
    #[serde(default)]
    pub(super) params: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RunRecipeRequest {
    #[serde(default)]
    pub(super) params: BTreeMap<String, String>,
    pub(super) workspace_root: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateRecipeDeeplinkRequest {
    #[serde(default)]
    pub(super) action: Option<String>,
    #[serde(default)]
    pub(super) params: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ParseRecipeDeeplinkRequest {
    pub(super) url: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScheduleRecipeRequest {
    #[serde(default)]
    pub(super) id: Option<String>,
    pub(super) cron_expr: String,
    #[serde(default)]
    pub(super) params: BTreeMap<String, String>,
    #[serde(default)]
    pub(super) workspace_root: Option<String>,
    #[serde(default)]
    pub(super) time_zone: Option<String>,
    #[serde(default)]
    pub(super) skills: Vec<String>,
    #[serde(default)]
    pub(super) workdir: Option<String>,
    #[serde(default)]
    pub(super) toolset: Option<String>,
    #[serde(default)]
    pub(super) execution_backend: Option<String>,
    #[serde(default)]
    pub(super) delivery: Vec<crate::scheduler::DeliveryTarget>,
    #[serde(default)]
    pub(super) paused: bool,
}
