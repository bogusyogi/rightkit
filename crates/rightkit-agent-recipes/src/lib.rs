mod checksum;
mod deeplink;
mod delegation;
mod render;
mod response_schema;
mod run_plan;
mod types;
mod validation;

pub use checksum::{recipe_checksum, stable_recipe_id};
pub use deeplink::{
    build_recipe_deeplink, deeplink_scheme, parse_recipe_deeplink, set_deeplink_scheme,
    DEFAULT_DEEPLINK_SCHEME,
};
pub use delegation::{
    DelegationError, DelegationStatus, HandoffEnvelope, ScopedResult, MAX_CONTEXT_REFS,
    MAX_GOAL_CHARS, MAX_RESULT_BYTES, MAX_RESULT_FIELD_BYTES,
};
pub use render::{render_recipe, RecipeRenderError};
pub use response_schema::{
    compile_response_schema, validate_recipe_run_output, validate_response, CompiledResponseSchema,
    ResponseSchemaError,
};
pub use run_plan::{
    resolve_run_plan, RecipeRunPlan, RecipeRunPlanError, RecipeRunPlanStep, MAX_SUB_RECIPE_DEPTH,
};
pub use types::{
    InstalledRecipe, Recipe, RecipeDeeplink, RecipeDeeplinkError, RecipeFinding,
    RecipeFindingSeverity, RecipeInputType, RecipeMcpRequirement, RecipeParameter, RecipeRun,
    RecipeRunStatus, RecipeSettings, RecipeSource, RecipeStore, RecipeStoreSnapshot,
    RecipeValidationRun, RecipeVerdict, RenderedRecipe, RequirementLevel, RetryPolicy,
    SubRecipeRef,
};
pub use validation::{validate_recipe, validate_recipe_with_catalog};

#[cfg(test)]
mod lib_tests;

#[cfg(test)]
mod response_schema_tests;

#[cfg(test)]
mod run_plan_tests;
