//! Layered TOML configuration for an agent host app. See README.md.
//!
//! Merge precedence (later overrides earlier for scalars; lists extend):
//! 1. built-in defaults
//! 2. user config (`<state root>/config.toml`, the rightkit-roots AppRoot, see [`state_root`](fn@state_root))
//! 3. workspace config (`<workspace>/<state-dir>/config.toml`)
//! 4. env var overrides (`RIGHTKIT_*`, or the host's own prefix, see [`env_prefix`])
//! 5. session overrides (a passed-in map)
//!
//! A host may retire configuration keys it does not have ([`set_retired_config_keys`]).

pub mod accounts;
pub mod agent_config;
pub mod cli_flags;
pub mod definition_pins;
pub mod features;
pub mod instructions;
pub mod licence_env;
mod loader;
mod merge;
pub mod okf;
pub mod presets;
mod retired;
pub mod schema;
pub mod session_secrets;
pub mod state_root;
mod types;
pub mod workspace_trust;

pub use agent_config::{find_agents_dir, AgentMcpConfig, AgentMcpServer};
pub use instructions::{
    find_project_root, instruction_cap_marker_path, set_hardened_instructions, Frontmatter,
    InstructionFile, InstructionLoader, InstructionScope,
};
pub use loader::{
    project_root_for_config, set_hardened_config_loader, ConfigError, ConfigLoader, IgnoredLayer,
    UnknownKeys,
};
pub use merge::{
    extend_dedup, merge, merge_with_report, validate_config, MergeConflict, MergeReport, TypedMerge,
};
pub use okf::{
    compress_prose, emit_bundle as emit_okf_bundle, parse_bundle as parse_okf_bundle, OkfBundle,
    OkfBundleStats, OkfConcept, OkfEmitOptions, OkfError, OkfLink, OKF_VERSION,
};
pub use retired::{retired_config_keys, set_retired_config_keys, RETIRABLE_CONFIG_KEYS};
pub use state_root::{
    app_name, ensure_host_names, env_name, env_prefix, host_slug, os_home_dir,
    os_home_dir_required, set_app_name, set_env_prefix, set_state_dir_name, set_state_parent,
    state_dir_name, state_root, state_root_is_isolated, state_root_required, APP_NAME,
    DEFAULT_ENV_PREFIX, DEFAULT_STATE_DIR_NAME,
};
pub use types::{
    budget_defaults, set_budget_defaults, AgentOverride, BooleanSetting, BudgetConfig,
    BudgetDefaults, ChannelProfileConfig, CompactionConfig, ConfigSource, ContextLimits,
    DaemonConfig, FeatureConfig, HooksConfig, HostConfig, LoopDetectorSettings, MemoryConfig,
    ModelConfig, ModelLimitsConfig, ModelToolInterfaceConfig, OrchestrationConfig,
    PermissionsConfig, PreGateCheckConfig, PromptConfig, Provenance, ProviderRouteConfig,
    RemoteConfig, RoutingConfig, SessionConfig, ToolsConfig, ToolsetConfig, TuiConfig, TurnConfig,
    ValidationError, WorkflowImportTrustedPublicKey,
};
pub use workspace_trust::{
    is_workspace_registered, is_workspace_trusted, is_workspace_trusted_in, nearest_trust_record,
    normalize_trust_key, set_nearest_ancestor_trust, set_workspace_trust_rule, trust_lookup_keys,
    trust_lookup_keys_with, trust_workspace_for_this_process, workspace_trust_key,
    workspace_trust_store_file, workspace_trust_store_path, WorkspaceTrustRule,
};

#[cfg(test)]
pub(crate) mod test_dir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, MutexGuard, OnceLock};

    pub(crate) struct TestDir(PathBuf);

    impl TestDir {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "rk-agent-config-{}-{nanos}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    /// The process state root moved under a temp folder, held by one test at a time and
    /// emptied of the user config and the trust store.
    pub(crate) fn user_state() -> (MutexGuard<'static, ()>, PathBuf) {
        static LOCK: Mutex<()> = Mutex::new(());
        static PARENT: OnceLock<TestDir> = OnceLock::new();
        let guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let parent = PARENT.get_or_init(TestDir::new).path();
        crate::set_state_parent(parent);
        let root = crate::state_root().unwrap();
        assert!(root.starts_with(parent), "the state root is not isolated");
        std::fs::create_dir_all(&root).unwrap();
        let _ = std::fs::remove_file(root.join("config.toml"));
        let _ = std::fs::remove_file(root.join("workspace-trust.json"));
        (guard, root)
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::{user_state, TestDir};
    use std::collections::HashMap;

    fn loader() -> ConfigLoader {
        ConfigLoader::new()
    }

    #[test]
    fn apply_env_cli_acquisition_v1() {
        let config = HostConfig::default();
        let mut env = HashMap::new();
        env.insert(crate::env_name("CLI_ACQUISITION_V1"), "false".to_string());
        let out = loader().apply_env(config, &env);
        assert_eq!(out.features.cli_acquisition_v1, Some(false));
    }

    #[test]
    fn apply_env_model_override() {
        let config = HostConfig::default();
        let mut env = HashMap::new();
        env.insert(crate::env_name("MODEL"), "env-model".to_string());
        let out = loader().apply_env(config, &env);
        assert_eq!(out.model.default_model, "env-model");
    }

    #[test]
    fn apply_env_permission_mode() {
        let config = HostConfig::default();
        let mut env = HashMap::new();
        env.insert(crate::env_name("PERMISSION_MODE"), "auto".to_string());
        let out = loader().apply_env(config, &env);
        assert_eq!(out.permissions.mode, "auto");
    }

    #[test]
    fn apply_env_telegram_token() {
        let config = HostConfig::default();
        let mut env = HashMap::new();
        env.insert(crate::env_name("TELEGRAM_TOKEN"), "secret".to_string());
        let out = loader().apply_env(config, &env);
        assert_eq!(out.remote.telegram_token.as_deref(), Some("secret"));
    }

    #[test]
    fn apply_env_web_search_config() {
        let config = HostConfig::default();
        let mut env = HashMap::new();
        env.insert(crate::env_name("WEB_SEARCH_PROVIDER"), "brave".to_string());
        env.insert(
            crate::env_name("WEB_SEARCH_API_KEY"),
            "search-secret".to_string(),
        );
        let out = loader().apply_env(config, &env);
        assert_eq!(out.tools.web_search_provider.as_deref(), Some("brave"));
        assert_eq!(
            out.tools.web_search_api_key.as_deref(),
            Some("search-secret")
        );
    }

    #[test]
    fn checkpoint_features_are_opt_in_and_merge_like_other_flags() {
        let off = FeatureConfig::default();
        assert!(!off.turn_checkpoints_enabled());
        assert!(!off.auto_commit_on_exit_enabled());

        let toml = r#"
            [features]
            turn-checkpoints = true
            auto-commit-on-exit = true
        "#;
        let c = loader().load_str(toml).unwrap();
        assert!(c.features.turn_checkpoints_enabled());
        assert!(c.features.auto_commit_on_exit_enabled());

        let mut base = HostConfig::default();
        base.features.turn_checkpoints = Some(true);
        let mut overlay = HostConfig::default();
        overlay.features.turn_checkpoints = Some(false);
        overlay.features.auto_commit_on_exit = Some(true);
        let out = merge(base, overlay);
        assert!(!out.features.turn_checkpoints_enabled());
        assert!(out.features.auto_commit_on_exit_enabled());
    }

    #[test]
    fn extend_dedup_preserves_order() {
        let base = vec!["a", "b", "c"];
        let overlay = vec!["c", "d", "a", "e"];
        let out = extend_dedup(base, overlay);
        assert_eq!(out, vec!["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn load_files_for_workspace_reads_explicit_workspace_root() {
        let (_guard, _root) = user_state();
        let dir = TestDir::new();
        let config_dir = dir.path().join(crate::state_dir_name());
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(
            config_dir.join("config.toml"),
            r#"
[model]
default-model = "workspace-model"

[session]
allowed-tools = ["read_file"]
"#,
        )
        .unwrap();

        let out = loader().load_files_for_workspace(dir.path());
        assert_eq!(out.model.default_model, "workspace-model");
        assert_eq!(out.session.allowed_tools, vec!["read_file"]);
    }

    #[test]
    fn load_layered_three_layers() {
        let mut defaults = HostConfig::default();
        defaults.model.default_model = "default-model".into();
        defaults.model.temperature = 0.5;
        defaults.model.fallback_models = vec!["d1".into()];
        defaults.permissions.mode = "ask".into();
        defaults.permissions.deny_read_globs = vec!["**/.git/**".into()];
        let mut user = HostConfig::default();
        user.model.default_model = "user-model".into();
        user.model.fallback_models = vec!["u1".into()];
        user.permissions.deny_read_globs = vec!["**/.env".into()];
        let mut workspace = HostConfig::default();
        workspace.model.default_model = "workspace-model".into();
        workspace.model.fallback_models = vec!["w1".into()];
        workspace.session.allowed_tools = vec!["read_file".into()];
        workspace.session.effort = "high".into();
        workspace.session.thinking_budget_tokens = Some(8192);
        workspace.session.disable_thinking = Some(true);
        workspace.remote.telegram_token = Some("tok".into());

        let out = loader().load_layered(vec![defaults, user, workspace]);
        assert_eq!(out.model.default_model, "workspace-model");
        assert_eq!(out.model.temperature, 0.5);
        assert_eq!(out.permissions.mode, "ask");
        assert_eq!(out.model.fallback_models, vec!["d1", "u1", "w1"]);
        assert_eq!(
            out.permissions.deny_read_globs,
            vec!["**/.git/**", "**/.env"]
        );
        assert_eq!(out.session.allowed_tools, vec!["read_file"]);
        assert_eq!(out.session.effort, "high");
        assert_eq!(out.session.thinking_budget_tokens, Some(8192));
        assert!(out.session.disable_thinking());
        assert_eq!(out.remote.telegram_token.as_deref(), Some("tok"));
    }

    #[test]
    fn load_str_invalid_toml_errors() {
        let toml = "this is = = not valid toml [[[";
        let err = loader().load_str(toml).unwrap_err();
        match err {
            ConfigError::Toml(_) => {}
            other => panic!("expected Toml error, got {other:?}"),
        }
    }

    #[test]
    fn load_str_parses_feature_flags() {
        let toml = r#"
            [features]
            cli-acquisition-v1 = true
        "#;
        let c = loader().load_str(toml).unwrap();
        assert_eq!(c.features.cli_acquisition_v1, Some(true));
    }

    #[test]
    fn load_str_parses_model() {
        let toml = r#"
            [model]
            default-model = "claude-opus"
            max-tokens = 4096
            temperature = 0.7
            fallback-models = ["a", "b"]
        "#;
        let c = loader().load_str(toml).unwrap();
        assert_eq!(c.model.default_model, "claude-opus");
        assert_eq!(c.model.max_tokens, 4096);
        assert_eq!(c.model.temperature, 0.7);
        assert_eq!(c.model.fallback_models, vec!["a", "b"]);
    }

    #[test]
    fn load_str_parses_provider_routes() {
        let toml = r#"
            [provider-routes.ollama-local]
            display-name = "Local: qwen2.5-coder:7b"
            base-url = "http://127.0.0.1:11434/v1"
            model = "qwen2.5-coder:7b"
            api-key-required = false
        "#;
        let c = loader().load_str(toml).unwrap();
        let route = c
            .provider_routes
            .get("ollama-local")
            .expect("provider route");
        assert_eq!(route.display_name, "Local: qwen2.5-coder:7b");
        assert_eq!(route.base_url, "http://127.0.0.1:11434/v1");
        assert_eq!(route.model, "qwen2.5-coder:7b");
        assert!(!route.api_key_required);
    }

    #[test]
    fn load_str_parses_session_defaults() {
        let toml = r#"
            [session]
            allowed-tools = ["read_file", "search"]
            disallowed-tools = ["shell"]
            effort = "high"
            thinking-budget-tokens = 4096
            disable-thinking = true
        "#;
        let c = loader().load_str(toml).unwrap();
        assert_eq!(c.session.allowed_tools, vec!["read_file", "search"]);
        assert_eq!(c.session.disallowed_tools, vec!["shell"]);
        assert_eq!(c.session.effort, "high");
        assert_eq!(c.session.thinking_budget_tokens, Some(4096));
        assert!(c.session.disable_thinking());
    }

    #[test]
    fn load_str_parses_toolsets_and_channel_profiles() {
        let toml = r#"
            [toolsets.remote-safe]
            name = "Remote safe"
            description = "Remote profile"
            allowed-tools = ["read_file", "search"]
            disallowed-tools = ["shell"]
            read-only = true
            default-behavioral-skills = ["baseline-behavior"]

            [channel-profiles.telegram]
            toolset = "remote-safe"
            delivery-policy = "approval-required"
            trust = "remoteAgentUntrusted"
        "#;
        let c = loader().load_str(toml).unwrap();
        let profile = c.toolsets.get("remote-safe").expect("toolset profile");
        assert_eq!(profile.name, "Remote safe");
        assert_eq!(profile.description, "Remote profile");
        assert_eq!(profile.allowed_tools, vec!["read_file", "search"]);
        assert_eq!(profile.disallowed_tools, vec!["shell"]);
        assert!(profile.read_only);
        assert_eq!(profile.default_behavioral_skills, vec!["baseline-behavior"]);

        let channel = c.channel_profiles.get("telegram").expect("channel profile");
        assert_eq!(channel.toolset, "remote-safe");
        assert_eq!(channel.delivery_policy, "approval-required");
        assert_eq!(channel.trust, "remoteAgentUntrusted");
    }

    #[test]
    fn merge_feature_flag_false_overrides_true() {
        let mut base = HostConfig::default();
        base.features.cli_acquisition_v1 = Some(true);
        let mut overlay = HostConfig::default();
        overlay.features.cli_acquisition_v1 = Some(false);
        let out = merge(base, overlay);
        assert_eq!(out.features.cli_acquisition_v1, Some(false));
    }

    #[test]
    fn merge_lists_dedup() {
        let mut base = HostConfig::default();
        base.model.fallback_models = vec!["a".into(), "b".into()];
        let mut overlay = HostConfig::default();
        overlay.model.fallback_models = vec!["b".into(), "c".into()];
        let out = merge(base, overlay);
        assert_eq!(out.model.fallback_models, vec!["a", "b", "c"]);
    }

    #[test]
    fn no_dollar_key_has_a_default_and_zero_validates() {
        let c = HostConfig::default();
        assert!(c.validate().is_ok());
        let mut negative = HostConfig::default();
        negative.orchestration.budget.per_goal_max_usd = -1.0;
        assert!(negative.validate().is_err());
    }

    #[test]
    fn provider_routes_overlay_by_id() {
        let mut base = HostConfig::default();
        base.provider_routes.insert(
            "local".into(),
            ProviderRouteConfig {
                base_url: "http://127.0.0.1:11434/v1".into(),
                model: "old-model".into(),
                ..Default::default()
            },
        );
        let mut overlay = HostConfig::default();
        overlay.provider_routes.insert(
            "local".into(),
            ProviderRouteConfig {
                base_url: "http://127.0.0.1:1234/v1".into(),
                model: "new-model".into(),
                ..Default::default()
            },
        );

        let out = merge(base, overlay);
        let route = out.provider_routes.get("local").unwrap();
        assert_eq!(route.base_url, "http://127.0.0.1:1234/v1");
        assert_eq!(route.model, "new-model");
    }

    #[test]
    fn roundtrip_serialize_deserialize() {
        let mut c = HostConfig::default();
        c.model.default_model = "m".into();
        c.model.fallback_models = vec!["a".into(), "b".into()];
        c.model.max_tokens = 1234;
        c.model.temperature = 0.9;
        c.permissions.mode = "ask".into();
        c.permissions.deny_read_globs = vec!["**/.env".into()];
        c.tools.web_search_provider = Some("brave".into());
        c.remote.telegram_token = Some("tok".into());
        c.remote.telegram_allowed_users = vec![1, 2, 3];
        c.remote.web_enabled = Some(true);

        let json = serde_json::to_string(&c).unwrap();
        let back: HostConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(c, back);

        let toml_str = toml::to_string(&c).unwrap();
        let back_toml: HostConfig = loader().load_str(&toml_str).unwrap();
        assert_eq!(c, back_toml);
    }

    #[test]
    fn telegram_allowed_users_extend() {
        let mut base = HostConfig::default();
        base.remote.telegram_allowed_users = vec![1, 2];
        let mut overlay = HostConfig::default();
        overlay.remote.telegram_allowed_users = vec![2, 3];
        let out = merge(base, overlay);
        assert_eq!(out.remote.telegram_allowed_users, vec![1, 2, 3]);
    }

    #[test]
    fn the_turn_wall_clock_key_is_optional_and_parsed() {
        assert_eq!(HostConfig::default().turn.max_wall_clock_minutes, None);
        let c: HostConfig = toml::from_str("[turn]\nmax-wall-clock-minutes = 90\n").unwrap();
        assert_eq!(c.turn.max_wall_clock_minutes, Some(90));
    }

    #[test]
    fn toolsets_and_channel_profiles_overlay_by_id() {
        let mut base = HostConfig::default();
        base.toolsets.insert(
            "remote-safe".into(),
            ToolsetConfig {
                name: "Base".into(),
                allowed_tools: vec!["read_file".into()],
                ..Default::default()
            },
        );
        base.channel_profiles.insert(
            "telegram".into(),
            ChannelProfileConfig {
                toolset: "remote-safe".into(),
                delivery_policy: "approval-required".into(),
                trust: "remoteAgentUntrusted".into(),
            },
        );
        let mut overlay = HostConfig::default();
        overlay.toolsets.insert(
            "remote-safe".into(),
            ToolsetConfig {
                name: "Overlay".into(),
                allowed_tools: vec!["read_file".into(), "search".into()],
                disallowed_tools: vec!["shell".into()],
                ..Default::default()
            },
        );
        overlay.channel_profiles.insert(
            "telegram".into(),
            ChannelProfileConfig {
                toolset: "telegram-remote".into(),
                delivery_policy: "target-validated".into(),
                trust: "toolUntrusted".into(),
            },
        );

        let out = merge(base, overlay);
        let profile = out.toolsets.get("remote-safe").unwrap();
        assert_eq!(profile.name, "Overlay");
        assert_eq!(profile.allowed_tools, vec!["read_file", "search"]);
        assert_eq!(profile.disallowed_tools, vec!["shell"]);
        let channel = out.channel_profiles.get("telegram").unwrap();
        assert_eq!(channel.toolset, "telegram-remote");
        assert_eq!(channel.delivery_policy, "target-validated");
        assert_eq!(channel.trust, "toolUntrusted");
    }

    #[test]
    fn web_search_config_overlay() {
        let mut base = HostConfig::default();
        base.tools.web_search_provider = Some("base-provider".into());
        base.tools.web_search_api_key = Some("base-key".into());
        let mut overlay = HostConfig::default();
        overlay.tools.web_search_provider = Some("overlay-provider".into());
        let out = merge(base, overlay);
        assert_eq!(
            out.tools.web_search_provider.as_deref(),
            Some("overlay-provider")
        );
        assert_eq!(out.tools.web_search_api_key.as_deref(), Some("base-key"));
    }

    #[test]
    fn suite_root_override_moves_user_config_load_and_save_path() {
        let (_guard, root) = user_state();
        let workspace = TestDir::new();
        let mut cfg = HostConfig::default();
        cfg.model.default_model = "home-model".into();
        cfg.remote.telegram_token = Some("home-token".into());
        loader().save_user(&cfg).unwrap();
        let saved = std::fs::read_to_string(root.join("config.toml")).unwrap();
        assert!(saved.contains("home-token"));
        let loaded = loader().load_files_for_workspace(workspace.path());
        assert_eq!(loaded.model.default_model, "home-model");
        assert_eq!(loaded.remote.telegram_token.as_deref(), Some("home-token"));
    }
}
