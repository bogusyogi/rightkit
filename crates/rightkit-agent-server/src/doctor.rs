//! `{app} doctor` — a preflight that previews whether the engine is ready
//! to run, without executing models or tools.
//!
//! See the included siblings for the implementation:
//!   - `doctor_impl`             — pure verdict logic over `Facts`
//!   - `doctor_runtime`          — daemon/CLI entry points + JSON serialisation
//!   - `doctor_dimensions`       — `Dimension`/`Evidence` types + dispatcher
//!   - `doctor_dimension_probes` — the 5 security/runtime probes
//!
//! Every check and every dimension yields a **verdict**
//! (`Pass` / `Warn` / `Block` / `Unknown`), the whole thing rolls up to one
//! overall verdict, it renders as text *or* JSON (`--json`, for the onboarding
//! UI), and the process **exit code** encodes the verdict
//! (0 ready / 1 warnings / 2 blocked) so it's scriptable in CI and launchers.
//!
//! `--verbose` adds per-dimension evidence; `--clipboard` copies the rendered
//! report to the OS clipboard via the local selection tool.

use std::path::PathBuf;

pub use rightkit_doctor::verdict::{Check, Status, VerdictReport as DiagnosticsReport};

/// How the configured route selected by the default model authenticates.
/// Presence only — never a credential value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteAuth {
    /// A key resolved from the route's env var or the saved key store.
    Key,
    /// The route declares `api-key-required = false`.
    NotRequired,
    /// Native OpenAI route without a saved key: ChatGPT sign-in is resolved
    /// when a turn builds its client, not by this preflight.
    ChatGptSignIn,
    /// The route requires a key and none resolved.
    MissingKey,
    /// The route has no base-url, so no turn can use it.
    MissingBaseUrl,
}

/// The provider a turn uses when none is requested, resolved the same way the
/// engine resolves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderReadiness {
    /// The default model selects configured `provider-routes.<id>`.
    Route { id: String, auth: RouteAuth },
    /// No configured route matches the default model, so a turn falls back to
    /// OpenRouter; `key` is whether an OpenRouter key is present
    /// (environment, OS keychain, or an opted-in degraded plaintext store).
    OpenRouterFallback { key: bool },
}

impl Default for ProviderReadiness {
    fn default() -> Self {
        Self::OpenRouterFallback { key: false }
    }
}

/// Gathered environment facts the verdict is computed from. Separated from the
/// check logic so the logic is pure and testable.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// Provider the default model resolves to, and whether it can authenticate.
    pub provider: ProviderReadiness,
    /// `~/.{app}` exists or can be created (writable).
    pub state_dir_writable: bool,
    /// The evolution DB opens cleanly.
    pub evolution_db_ok: bool,
    /// A local TCP socket can be bound (the daemon can serve).
    pub can_bind_local: bool,
    /// Current working directory is writable (can create files).
    pub workspace_writable: bool,
    /// `git` binary is available on PATH.
    pub git_available: bool,
    /// Why the OS sandbox cannot run here (the shell tool then refuses path-naming commands).
    pub sandbox_unavailable_reason: Option<&'static str>,
    /// `~/.{app}/skills/` directory exists (optional, warns if missing).
    pub skills_dir_present: bool,
    /// Number of MCP servers found in config (None = no config file).
    pub mcp_server_count: Option<usize>,
    /// Raw sandbox-tier environment value (`<PREFIX>_SANDBOX_TIER`), if the operator selected a local sandbox tier.
    pub sandbox_tier_env: Option<String>,
    /// Human-readable source for the selected sandbox tier.
    pub sandbox_tier_source: Option<String>,
    /// The OS sandbox backend the shell tool enforces here (None: no backend for this OS).
    pub sandbox_backend: Option<&'static str>,
    /// Every ABAC policy a session in this workspace would load, with its load result.
    pub abac_policies: Vec<AbacPolicyFact>,
    /// Config layers this process found invalid and ignored (defaults apply instead).
    pub ignored_config_layers: Vec<rightkit_agent_config::IgnoredLayer>,
    /// Config keys that no setting reads (typos), per layer file.
    pub unknown_config_keys: Vec<rightkit_agent_config::UnknownKeys>,
    /// Whether the default provider's endpoint answers (`None`: no route to probe).
    pub provider_reach: Option<ReachFact>,
}

/// One reachability probe of a provider endpoint: a `GET <base-url>/models`, no completion, so
/// nothing is spent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReachFact {
    pub url: String,
    /// The HTTP status of the answer (any status is an answer), or why there was none.
    pub outcome: Result<u16, String>,
    /// Seconds the provider's `Date` header is ahead of this machine's clock.
    pub clock_skew_secs: Option<i64>,
}

/// One configured ABAC policy and whether it loads (audit 2026-11-05 round 2, M2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbacPolicyFact {
    /// Where the policy comes from: a file path, or `permissions.abac_yaml`.
    pub source: String,
    /// `Ok(rule count)`, or the read/parse error a session would fail closed on.
    pub result: Result<usize, String>,
    /// The repository file applies only in a trusted workspace.
    pub applies_when_trusted_only: bool,
}

/// Best effort: pipe `text` to the first system clipboard tool that accepts it.
pub use rightkit_doctor::probe::copy_to_clipboard as try_copy_to_clipboard;

/// The process exit code of a doctor run. The shared report exits 0 ready, 1 warnings and
/// 2 blocked; a host that reserves 2 for a refused or misused command (the host option
/// `doctor_block_exits_with_one`) exits 1 for a block as well, so exit 2 never means "blocked".
pub fn exit_code(report: &DiagnosticsReport) -> i32 {
    if report.verdict == Status::Block && crate::host_options::doctor_block_exits_with_one() {
        1
    } else {
        report.exit_code()
    }
}

include!("doctor_impl.rs");
include!("doctor_dimensions.rs");
include!("doctor_runtime.rs");
// Holds the `hooks_probe_tests` test module, so it must stay the last include.
include!("doctor_dimension_probes.rs");

#[cfg(test)]
#[path = "doctor_dimensions_tests.rs"]
mod doctor_dimensions_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn all_pass_facts() -> Facts {
        Facts {
            provider: ProviderReadiness::OpenRouterFallback { key: true },
            state_dir_writable: true,
            evolution_db_ok: true,
            can_bind_local: true,
            workspace_writable: true,
            git_available: true,
            skills_dir_present: true,
            mcp_server_count: Some(1),
            sandbox_tier_env: None,
            sandbox_tier_source: None,
            sandbox_unavailable_reason: None,
            sandbox_backend: Some("Landlock/seccomp"),
            abac_policies: Vec::new(),
            ignored_config_layers: Vec::new(),
            unknown_config_keys: Vec::new(),
            provider_reach: None,
        }
    }

    #[test]
    fn all_pass_is_ready_exit_0() {
        let r = evaluate(&all_pass_facts());
        assert_eq!(r.verdict, Status::Pass);
        assert_eq!(r.exit_code(), 0);
        assert!(r.render_text("RightKit").contains("READY"));
    }

    #[test]
    fn missing_key_blocks_with_fix() {
        let f = Facts {
            provider: ProviderReadiness::OpenRouterFallback { key: false },
            ..all_pass_facts()
        };
        let r = evaluate(&f);
        assert_eq!(r.verdict, Status::Block);
        assert_eq!(r.exit_code(), 2);
        let key = r.checks.iter().find(|c| c.id == "provider_key").unwrap();
        assert_eq!(key.status, Status::Block);
        assert!(key.fix.contains("OPENROUTER_API_KEY"));
        assert!(key.fix.contains("OS keychain"));
        assert!(!key.fix.contains("PLAINTEXT"));
        assert!(!key.fix.contains("/openrouter.key"));
        assert!(!key.fix.contains("GROQ_API_KEY"));
    }

    fn provider_check(id: &str, auth: RouteAuth) -> Check {
        let f = Facts {
            provider: ProviderReadiness::Route {
                id: id.to_string(),
                auth,
            },
            ..all_pass_facts()
        };
        evaluate(&f)
            .checks
            .into_iter()
            .find(|c| c.id == "provider_key")
            .unwrap()
    }

    #[test]
    fn key_free_route_passes_without_openrouter() {
        for auth in [
            RouteAuth::NotRequired,
            RouteAuth::Key,
            RouteAuth::ChatGptSignIn,
        ] {
            let c = provider_check("local", auth);
            assert_eq!(c.status, Status::Pass, "{auth:?}");
            assert!(c.detail.contains("local route"), "{}", c.detail);
            assert!(!c.detail.contains("OpenRouter"), "{}", c.detail);
        }
    }

    #[test]
    fn route_missing_required_key_blocks_naming_route() {
        let c = provider_check("nvidia", RouteAuth::MissingKey);
        assert_eq!(c.status, Status::Block);
        assert!(c.detail.contains("nvidia route"), "{}", c.detail);
        assert!(
            c.fix.contains("provider-routes.nvidia.api-key-env"),
            "{}",
            c.fix
        );
        assert!(
            c.fix.contains(&crate::host_identity::command("onboard")),
            "{}",
            c.fix
        );
        assert!(!c.fix.contains("OPENROUTER_API_KEY"), "{}", c.fix);
    }

    #[test]
    fn route_without_base_url_blocks() {
        let c = provider_check("nvidia", RouteAuth::MissingBaseUrl);
        assert_eq!(c.status, Status::Block);
        assert!(
            c.fix.contains("provider-routes.nvidia.base-url"),
            "{}",
            c.fix
        );
    }

    #[test]
    fn default_route_auth_follows_engine_route_resolution() {
        let mut cfg = rightkit_agent_config::HostConfig::default();
        cfg.model.default_model = "qwen2.5-coder:7b".to_string();
        let route = rightkit_agent_config::ProviderRouteConfig {
            display_name: "Local".to_string(),
            base_url: "http://127.0.0.1:11434/v1".to_string(),
            model: "qwen2.5-coder:7b".to_string(),
            api_key_required: false,
            api_key_env: None,
            approved_private: false,
            ..Default::default()
        };
        cfg.provider_routes
            .insert("doctor-test-local".to_string(), route.clone());
        assert_eq!(
            crate::main_runtime::default_route_auth(&cfg),
            Some(("doctor-test-local".to_string(), RouteAuth::NotRequired))
        );

        cfg.provider_routes.insert(
            "doctor-test-local".to_string(),
            rightkit_agent_config::ProviderRouteConfig {
                base_url: String::new(),
                ..route
            },
        );
        assert_eq!(
            crate::main_runtime::default_route_auth(&cfg),
            Some(("doctor-test-local".to_string(), RouteAuth::MissingBaseUrl))
        );

        cfg.model.default_model = "unrouted-model".to_string();
        assert_eq!(crate::main_runtime::default_route_auth(&cfg), None);
    }

    #[test]
    fn db_problem_only_warns() {
        let f = Facts {
            evolution_db_ok: false,
            ..all_pass_facts()
        };
        let r = evaluate(&f);
        assert_eq!(r.verdict, Status::Warn);
        assert_eq!(r.exit_code(), 1);
    }

    #[test]
    fn json_is_valid_and_carries_verdict() {
        let r = evaluate(&all_pass_facts());
        let json = serde_json::to_string_pretty(&r).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["verdict"], "pass");
        assert!(v["checks"].as_array().unwrap().len() >= 4);
    }

    #[test]
    fn cli_json_adds_schema_version_without_changing_report_json() {
        crate::scratch_state::use_scratch_state();
        let r = evaluate(&all_pass_facts());
        let report_json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string_pretty(&r).unwrap()).unwrap();
        assert!(report_json.get("schema_version").is_none());

        let cli_value: serde_json::Value =
            serde_json::from_str(&super::cli_json(&r, false)).unwrap();
        assert_eq!(
            cli_value["schema_version"],
            crate::host_identity::schema("cli.doctor.v1")
        );
        assert_eq!(cli_value["verdict"], "pass");
    }

    #[test]
    fn no_git_warns() {
        let f = Facts {
            git_available: false,
            ..all_pass_facts()
        };
        let r = evaluate(&f);
        assert_eq!(r.verdict, Status::Warn);
        let c = r.checks.iter().find(|c| c.id == "git").unwrap();
        assert_eq!(c.status, Status::Warn);
    }

    #[test]
    fn diagnostics_report_core_sandbox_posture() {
        let r = evaluate(&all_pass_facts());
        let c = r.checks.iter().find(|c| c.id == "core_sandbox").unwrap();
        assert_eq!(c.label, "Core tool sandbox");
        assert!(c.detail.contains("Landlock/seccomp"));
    }

    #[test]
    fn no_mcp_config_warns() {
        let f = Facts {
            mcp_server_count: None,
            ..all_pass_facts()
        };
        assert_eq!(
            evaluate(&f)
                .checks
                .iter()
                .find(|c| c.id == "mcp_config")
                .unwrap()
                .status,
            Status::Warn
        );
    }
}
