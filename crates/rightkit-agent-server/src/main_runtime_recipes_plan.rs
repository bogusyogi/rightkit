// Sub-recipe run-plan execution + response-schema pass-through for
// `{app} recipe run` (spliced into main_runtime via include!).

use super::*;

/// R8: refuse before anything is materialised or run when any step's workspace is untrusted.
/// Plan errors (including the step cap) surface here, ahead of the trust refusal.
pub(super) fn recipe_run_trust_gate(
    recipe: &Recipe,
    params: &std::collections::BTreeMap<String, String>,
    store: &RecipeStore,
    workspace: &Option<String>,
) -> Result<(), i32> {
    let plan = match rightkit_agent_recipes::resolve_run_plan(
        recipe,
        params,
        &cli_recipe_catalog(store, Some(recipe)),
    ) {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("recipe run-plan resolution failed: {error}");
            return Err(1);
        }
    };
    for step in &plan.steps {
        let ws = workspace
            .clone()
            .or_else(|| step.rendered.settings.workspace.clone())
            .unwrap_or_else(default_cli_workspace);
        if workspace_trust_for(&ws) != rightkit_agent_policy::WorkspaceTrust::Trusted {
            let reason = format!(
                "this workspace is not trusted: {ws}: trust it from the TUI or the desktop app (`/trust`), or run `{} trust` in that directory",
                crate::host_identity::app()
            );
            return Err(cli_gate::refuse_exit(
                "recipe run",
                RunExitCode::UntrustedWorkspace,
                &reason,
            ));
        }
    }
    Ok(())
}

/// What the CLI run passes down to each sub-recipe run: the model, provider and workspace
/// overrides, the permission mode, output and turn limits, the toolset and the budget.
pub(super) struct RecipeSubRunSettings {
    pub(super) cli_model: Option<String>,
    pub(super) provider: String,
    pub(super) workspace: Option<String>,
    pub(super) permission_mode: Option<rightkit_agent_policy::PermissionMode>,
    pub(super) stream_json: bool,
    pub(super) max_turns: Option<u32>,
    pub(super) toolset: Option<String>,
    pub(super) max_budget_usd: Option<f64>,
}

pub(super) async fn run_recipe_sub_steps(
    recipe: &Recipe,
    params: &std::collections::BTreeMap<String, String>,
    store: &RecipeStore,
    settings: RecipeSubRunSettings,
) -> Result<(), i32> {
    let RecipeSubRunSettings {
        cli_model,
        provider,
        workspace,
        permission_mode,
        stream_json,
        max_turns,
        toolset,
        max_budget_usd,
    } = settings;
    let plan = match rightkit_agent_recipes::resolve_run_plan(
        recipe,
        params,
        &cli_recipe_catalog(store, Some(recipe)),
    ) {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("recipe run-plan resolution failed: {error}");
            return Err(1);
        }
    };
    if plan.steps.len() <= 1 {
        return Ok(());
    }
    let child_count = plan.steps.len() - 1;
    for (index, step) in plan.steps.iter().take(child_count).enumerate() {
        let run_id = format!("recipe-cli-subrun-{}-{}", unix_millis(), index);
        eprintln!(
            "sub-recipe {}/{}: {} (path {:?})",
            index + 1,
            child_count,
            step.recipe_id,
            step.path
        );
        let permission_auto_approve = step
            .rendered
            .settings
            .permission_mode
            .as_deref()
            .map(|mode| matches!(mode, "acceptEdits" | "accept-edits" | "yes" | "auto"))
            .unwrap_or(false);
        let effective_model = cli_model
            .clone()
            .or_else(|| step.rendered.settings.model.clone())
            .unwrap_or_else(|| "moonshotai/kimi-k2.6".to_string());
        let effective_workspace = workspace
            .clone()
            .or_else(|| step.rendered.settings.workspace.clone());
        let effective_toolset = toolset
            .clone()
            .or_else(|| step.rendered.settings.toolset.clone())
            .or_else(|| step.rendered.required_toolsets.first().cloned());
        let code = run_session(RunArgs {
            output_schema: None,
            prompt: step.rendered.rendered_prompt.clone(),
            print: false,
            output_format: OutputFormat::Text,
            json_event: false,
            model: Some(effective_model),
            provider: Some(provider.clone()),
            effort: None,
            workspace: effective_workspace,
            permission_mode: permission_mode.or_else(|| {
                permission_auto_approve
                    .then_some(rightkit_agent_policy::PermissionMode::AcceptEdits)
            }),
            stream_json,
            exit_on_error: false,
            max_turns,
            allowed_tools: Vec::new(),
            disallowed_tools: Vec::new(),
            toolset: effective_toolset,
            own_toolset: None,
            trust_workspace: false,
            max_budget_usd,
            bare: false,
            safe_mode: false,
            system_prompt: None,
            system_prompt_file: None,
            append_system_prompt: None,
            append_system_prompt_file: None,
            mcp_config: None,
            session_id: Some(run_id),
            add_dir: Vec::new(),
            input_format: crate::main_runtime::InputFormat::Text,
            image: Vec::new(),
            ephemeral: false,
            output_last_message: None,
            color: crate::cli::CliColor::Auto,
            tools: Vec::new(),
            exclude_tools: Vec::new(),
            no_mcp: false,
            unattended: false,
            approval_callback: false,
        })
        .await;
        if code != 0 {
            eprintln!(
                "sub-recipe {} failed with exit {code}; aborting parent run",
                step.recipe_id
            );
            return Err(code);
        }
    }
    Ok(())
}

// Materializes the recipe's declared response schema (if any) to a temp file
// in the exact shape `RunArgs.output_schema` consumes, so the existing
// steering + final-response validation machinery applies unchanged.
pub(super) fn recipe_response_schema_file(recipe: &Recipe) -> Result<Option<String>, String> {
    let Some(schema) = recipe.response_schema.as_ref() else {
        return Ok(None);
    };
    let dir = std::env::temp_dir().join(crate::host_identity::prefixed("recipe-schemas"));
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let path = dir.join(format!(
        "recipe-schema-{}-{}.json",
        std::process::id(),
        unix_millis()
    ));
    let bytes = serde_json::to_vec(schema).map_err(|error| error.to_string())?;
    std::fs::write(&path, bytes).map_err(|error| error.to_string())?;
    Ok(Some(path.to_string_lossy().into_owned()))
}
