
#[test]
fn default_db_path_nonempty() {
    // `default_db_path` creates the folder and moves a legacy database into it, so the per-user
    // data directory it reads from the environment is a scratch folder here.
    struct Restore(&'static str, Option<std::ffi::OsString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            match self.1.take() {
                Some(value) => std::env::set_var(self.0, value),
                None => std::env::remove_var(self.0),
            }
        }
    }
    let _env = crate::test_support::process_env_lock();
    let scratch = tempfile::tempdir().unwrap();
    let _restore = ["LOCALAPPDATA", "HOME", "XDG_DATA_HOME"].map(|name| {
        let previous = Restore(name, std::env::var_os(name));
        std::env::set_var(name, scratch.path());
        previous
    });

    let path = default_db_path().unwrap();

    assert!(std::path::Path::new(&path).starts_with(scratch.path()), "{path}");
}

#[test]
fn cli_toolset_profile_caps_explicit_allowed_tools() {
    let (active_toolset, allowed, disallowed) = resolve_cli_tool_filters(
        Some("dev-safe"),
        vec!["read_file".to_string(), "shell".to_string()],
        vec!["write_file".to_string()],
    )
    .expect("expected CLI tool filters");

    assert_eq!(active_toolset.as_deref(), Some("dev-safe"));
    assert_eq!(allowed, vec!["read_file"]);
    assert!(disallowed.contains(&"shell".to_string()));
    assert!(disallowed.contains(&"write_file".to_string()));
}

#[test]
fn recipe_cli_params_require_key_value_pairs() {
    let params =
        parse_recipe_cli_params(&["feature=recipes".to_string(), "dryRun=true".to_string()])
            .expect("expected params");

    assert_eq!(params.get("feature").map(String::as_str), Some("recipes"));
    assert_eq!(params.get("dryRun").map(String::as_str), Some("true"));
    assert!(parse_recipe_cli_params(&["missing-equals".to_string()]).is_err());
    assert!(parse_recipe_cli_params(&["=empty".to_string()]).is_err());
}

#[test]
fn recipe_cli_resolves_yaml_file_target() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.yaml");
    std::fs::write(
        &path,
        r#"
id: cli-fixture
version: "1"
title: CLI fixture
description: Exercise recipe CLI target loading.
prompt: "Ship {{feature}}"
parameters:
  - key: feature
    inputType: string
    requirement: required
    description: Feature name
    default: recipes
    value: null
"#,
    )
    .unwrap();

    let recipe = resolve_cli_recipe_target(path.to_str().unwrap(), &RecipeStore::new())
        .expect("expected recipe");

    assert_eq!(recipe.id.as_deref(), Some("cli-fixture"));
    assert_eq!(recipe.title, "CLI fixture");
}

#[test]
fn recipe_cli_resolves_installed_id_and_deeplink() {
    let recipe = Recipe {
        id: Some("installed-cli".to_string()),
        version: "1".to_string(),
        title: "Installed CLI".to_string(),
        description: "Installed recipe".to_string(),
        instructions: None,
        prompt: Some("Run {{feature}}".to_string()),
        activities: Vec::new(),
        parameters: Vec::new(),
        required_toolsets: Vec::new(),
        required_mcp_servers: Vec::new(),
        required_plugins: Vec::new(),
        skills: Vec::new(),
        settings: Default::default(),
        response_schema: None,
        retry: None,
        sub_recipes: Vec::new(),
    };
    let mut store = RecipeStore::new();
    store.install(InstalledRecipe {
        id: "installed-cli".to_string(),
        source: rightkit_agent_recipes::RecipeSource::Inline,
        source_uri: None,
        title: recipe.title.clone(),
        version: recipe.version.clone(),
        checksum: rightkit_agent_recipes::recipe_checksum(&recipe),
        trusted: true,
        recipe,
        installed_at: now_iso(),
        latest_validation: None,
    });

    let loaded = resolve_cli_recipe_target("installed-cli", &store).expect("expected recipe");
    let params = parse_recipe_cli_params(&["feature=recipes".to_string()]).unwrap();
    let link = build_recipe_deeplink(loaded.id.as_deref().unwrap(), "render", &params).unwrap();

    assert_eq!(loaded.title, "Installed CLI");
    assert!(link.url.starts_with(&format!(
        "{}://recipes/installed-cli",
        rightkit_agent_recipes::deeplink_scheme()
    )));
    assert_eq!(link.action, "render");
}

#[test]
fn merged_config_reads_workspace_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::create_dir_all(root.join(rightkit_agent_config::state_dir_name())).unwrap();
    std::fs::write(
        root.join(rightkit_agent_config::state_dir_name()).join("config.toml"),
        r#"
[model]
default-model = "workspace-model"

[remote]
telegram-token = "workspace-token"
"#,
    )
    .unwrap();

    let env = std::collections::HashMap::new();
    let cfg = load_merged_config_for_workspace(&root, &env);
    assert_eq!(cfg.model.default_model, "workspace-model");
    assert_eq!(
        cfg.remote.telegram_token.as_deref(),
        Some("workspace-token")
    );

}

#[test]
fn resolve_engine_config_uses_keyless_configured_local_route() {
    let mut cfg = rightkit_agent_config::HostConfig::default();
    cfg.model.default_model = "qwen2.5-coder:7b".to_string();
    cfg.provider_routes.insert(
        "ollama-local".to_string(),
        rightkit_agent_config::ProviderRouteConfig {
            display_name: "Local: qwen2.5-coder:7b".to_string(),
            base_url: "http://127.0.0.1:11434/v1".to_string(),
            model: "qwen2.5-coder:7b".to_string(),
            api_key_required: false,
            api_key_env: None,
            approved_private: false,
        },
    );

    let engine = resolve_engine_config(&cfg, None, None).expect("engine config");
    assert_eq!(engine.model_id, "qwen2.5-coder:7b");
    assert_eq!(engine.base_url, "http://127.0.0.1:11434/v1");
    assert_eq!(engine.api_key, "");
}

#[test]
fn configured_route_falls_back_to_saved_key_when_env_is_absent() {
    let key = configured_route_api_key("minimax", |provider| {
        (provider == "minimax").then(|| "saved-route-key".to_string())
    });
    assert_eq!(key.as_deref(), Some("saved-route-key"));
}

#[test]
fn default_hosted_provider_uses_openrouter_only() {
    let only_non_openrouter = select_keyed_catalog_provider(
        DEFAULT_HOSTED_PROVIDER_PRIORITY.iter().copied(),
        |provider| (provider != "openrouter").then(|| format!("{provider}-key")),
    );
    assert!(only_non_openrouter.is_none());

    let openrouter = select_keyed_catalog_provider(
        DEFAULT_HOSTED_PROVIDER_PRIORITY.iter().copied(),
        |provider| Some(format!("{provider}-key")),
    )
    .expect("preferred provider");

    assert_eq!(openrouter.0.id, "openrouter");
    assert_eq!(openrouter.1, "openrouter-key");
}

#[test]
fn merged_config_applies_env_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::create_dir_all(root.join(rightkit_agent_config::state_dir_name())).unwrap();
    std::fs::write(
        root.join(rightkit_agent_config::state_dir_name()).join("config.toml"),
        r#"
[model]
default-model = "workspace-model"

[permissions]
mode = "ask"
"#,
    )
    .unwrap();

    let mut env = std::collections::HashMap::new();
    env.insert(rightkit_agent_config::env_name("MODEL"), "env-model".to_string());
    env.insert(
        rightkit_agent_config::env_name("PERMISSION_MODE"),
        "accept-edits".to_string(),
    );

    let cfg = load_merged_config_for_workspace(&root, &env);
    assert_eq!(cfg.model.default_model, "env-model");
    assert_eq!(cfg.permissions.mode, "accept-edits");

}

#[test]
fn remote_setup_updates_only_requested_config_fields() {
    let mut cfg = rightkit_agent_config::HostConfig::default();
    cfg.remote.telegram_token = Some("old-token".into());
    cfg.remote.telegram_allowed_users = vec![1, 2];
    cfg.remote.web_enabled = Some(false);

    let updated = apply_remote_setup_to_config(
        cfg.clone(),
        Some(" new-token "),
        &[3, 4],
        false,
        true,
        false,
    );
    assert_eq!(updated.remote.telegram_token.as_deref(), Some("new-token"));
    assert_eq!(updated.remote.telegram_allowed_users, vec![3, 4]);
    assert_eq!(updated.remote.web_enabled, Some(true));

    let preserved = apply_remote_setup_to_config(cfg.clone(), None, &[], false, false, false);
    assert_eq!(preserved.remote, cfg.remote);

    let cleared = apply_remote_setup_to_config(cfg, Some("ignored"), &[], true, false, true);
    assert!(cleared.remote.telegram_token.is_none());
    assert_eq!(cleared.remote.web_enabled, Some(false));
}

#[test]
fn remote_setup_next_steps_guide_user_discovery_when_allowlist_missing() {
    let mut cfg = rightkit_agent_config::HostConfig::default();
    cfg.remote.telegram_token = Some("token".into());

    let steps = remote_setup_next_steps(&cfg);
    assert!(
        steps
            .iter()
            .any(|step| step.contains(&format!("{} remote users", crate::host_identity::app()))),
        "{steps:?}"
    );
    assert!(
        steps
            .iter()
            .any(|step| step.contains(&format!("{} remote setup --allowed-user", crate::host_identity::app()))),
        "{steps:?}"
    );
    assert!(
        !steps
            .iter()
            .any(|step| step.contains("remote smoke --timeout-seconds")),
        "{steps:?}"
    );
}

#[test]
fn remote_setup_next_steps_include_final_smoke_when_allowlist_ready() {
    let mut cfg = rightkit_agent_config::HostConfig::default();
    cfg.remote.telegram_token = Some("token".into());
    cfg.remote.telegram_allowed_users = vec![123];

    let steps = remote_setup_next_steps(&cfg);
    assert!(
        steps
            .iter()
            .any(|step| step.contains(&format!("{} remote test", crate::host_identity::app()))),
        "{steps:?}"
    );
    assert!(
        steps
            .iter()
            .any(|step| step.contains(&format!("{} remote smoke --timeout-seconds 120", crate::host_identity::app()))),
        "{steps:?}"
    );
}
