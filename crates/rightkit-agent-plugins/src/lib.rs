//! host_plugins — plugin marketplace and runtime loader.
//!
//! This crate provides a plugin system with:
//! - Manifest loading and serialization (JSON)
//! - Runtime plugin discovery and state management (enable/disable)
//! - Version tracking per plugin
//! - Marketplace registry with search and installation

pub mod error;
pub mod execution_trust;
pub mod loader;
pub mod manifest;
pub mod marketplace;
pub mod provider_extension;
pub mod runtime;
pub mod scope;

pub use error::PluginError;
pub use execution_trust::{
    classify_plugin_policy, extension_trust_catalog, ExtensionIsolationGuarantee,
    ExtensionTrustClass, ExtensionTrustDiagnostic,
};
pub use loader::{validate_plugin_id, InstalledPlugin, PluginLoader, ReplacedPlugin};
pub use manifest::{
    PluginCommandMetadata, PluginDataAccess, PluginIsolationMode, PluginManifest,
    PluginMiddlewareCondition, PluginMiddlewareContribution, PluginPromptContribution,
    PluginSandboxPolicy, PluginToolMetadata, PluginUiContribution, PluginUiSlot,
};
pub use marketplace::{CatalogSort, Marketplace, MarketplaceEntry};
pub use runtime::{
    check_plugin_active_for_session, new_shared_activations,
    run_plugin_entry_with_policy_and_adapter, PluginInvocation, PluginInvocationResult,
    PluginRegistrationScope, SessionPluginActivations, SharedSessionActivations,
};
pub use scope::{PluginScope, ScopedPlugins};

#[cfg(test)]
mod runtime_tests {
    use super::*;
    use async_trait::async_trait;
    use rightkit_agent_config::env_name;
    use rightkit_sandbox::execution::{
        CommandLaunchSpec, EffectExecutionError, ManagedChild, ProcessLaunchAdapter,
    };
    use std::io::Cursor;
    use std::path::Path;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, DuplexStream};

    /// Records what the runtime asks to launch and answers with a fixed child.
    #[derive(Default)]
    struct Launcher {
        stdout: &'static str,
        stderr: &'static str,
        status: i32,
        launched: Mutex<Vec<(CommandLaunchSpec, DuplexStream)>>,
    }

    struct Child {
        stdin: Option<DuplexStream>,
        stdout: Option<&'static str>,
        stderr: Option<&'static str>,
        status: i32,
    }

    #[async_trait]
    impl ProcessLaunchAdapter for Launcher {
        async fn spawn(
            &self,
            spec: CommandLaunchSpec,
        ) -> Result<Box<dyn ManagedChild>, EffectExecutionError> {
            let (stdin, received) = tokio::io::duplex(64 * 1024);
            self.launched.lock().unwrap().push((spec, received));
            Ok(Box::new(Child {
                stdin: Some(stdin),
                stdout: Some(self.stdout),
                stderr: Some(self.stderr),
                status: self.status,
            }))
        }
    }

    #[async_trait]
    impl ManagedChild for Child {
        fn pid(&self) -> Option<u32> {
            None
        }
        fn take_stdin(&mut self) -> Option<Pin<Box<dyn AsyncWrite + Send>>> {
            self.stdin.take().map(|s| Box::pin(s) as _)
        }
        fn take_stdout(&mut self) -> Option<Pin<Box<dyn AsyncRead + Send>>> {
            self.stdout.take().map(|s| Box::pin(Cursor::new(s)) as _)
        }
        fn take_stderr(&mut self) -> Option<Pin<Box<dyn AsyncRead + Send>>> {
            self.stderr.take().map(|s| Box::pin(Cursor::new(s)) as _)
        }
        async fn wait(&mut self) -> Result<i32, EffectExecutionError> {
            Ok(self.status)
        }
        async fn cancel(&mut self) -> Result<(), EffectExecutionError> {
            Ok(())
        }
    }

    async fn run(
        launcher: &Arc<Launcher>,
        entry: impl AsRef<Path>,
        root: &Path,
        args: serde_json::Value,
        policy: PluginSandboxPolicy,
    ) -> Result<PluginInvocationResult, PluginError> {
        run_plugin_entry_with_policy_and_adapter(
            entry,
            root,
            PluginInvocation {
                kind: "tool".into(),
                name: "fixture_tool".into(),
                args,
                session_id: "s1".into(),
                workspace_root: root.to_path_buf(),
            },
            policy,
            launcher.clone(),
        )
        .await
    }

    fn env(spec: &CommandLaunchSpec, key: &str) -> Option<String> {
        spec.env
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    }

    fn plugin_dir() -> tempfile::TempDir {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("plugin.py"), "print('{}')").unwrap();
        dir
    }

    #[test]
    fn plugin_registration_scope_is_stable_and_distinct() {
        let alpha = PluginRegistrationScope::new("alpha");
        let same_alpha = PluginRegistrationScope::new("alpha");
        let beta = PluginRegistrationScope::new("beta");
        assert_eq!(alpha, same_alpha);
        assert_ne!(alpha, beta);
        assert_eq!(alpha.as_str(), "plugin:alpha");
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Holds the environment lock and puts back the previous values on drop.
    struct EnvGuard {
        previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl EnvGuard {
        fn set(vars: &[(&'static str, &str)]) -> Self {
            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Read every value before setting any: names are case-insensitive on Windows.
            let previous = vars
                .iter()
                .map(|(name, _)| (*name, std::env::var_os(name)))
                .collect();
            for (name, value) in vars {
                std::env::set_var(name, value);
            }
            Self {
                previous,
                _lock: lock,
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (name, value) in &self.previous {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }

    #[tokio::test]
    async fn subprocess_plugin_entry_receives_json_and_returns_json_result() {
        let dir = plugin_dir();
        let launcher = Arc::new(Launcher {
            stdout: r#"{"content":"done","isError":false}"#,
            ..Launcher::default()
        });

        let result = run(
            &launcher,
            "plugin.py",
            dir.path(),
            serde_json::json!({ "message": "hello" }),
            PluginSandboxPolicy::default(),
        )
        .await
        .unwrap();

        assert!(!result.is_error);
        assert_eq!(result.content, "done");

        let (_, mut received) = launcher.launched.lock().unwrap().pop().unwrap();
        let mut sent = Vec::new();
        received.read_to_end(&mut sent).await.unwrap();
        let sent: serde_json::Value = serde_json::from_slice(&sent).unwrap();
        assert_eq!(sent["kind"], "tool");
        assert_eq!(sent["name"], "fixture_tool");
        assert_eq!(sent["args"]["message"], "hello");
        assert_eq!(
            sent["context"]["workspaceRoot"],
            dir.path().display().to_string()
        );
    }

    #[tokio::test]
    async fn subprocess_plugin_entry_nonzero_exit_is_error() {
        let dir = plugin_dir();
        let launcher = Arc::new(Launcher {
            stderr: "bad plugin",
            status: 7,
            ..Launcher::default()
        });

        let result = run(
            &launcher,
            "plugin.py",
            dir.path(),
            serde_json::json!({}),
            PluginSandboxPolicy::default(),
        )
        .await
        .unwrap();

        assert!(result.is_error);
        assert!(result.content.contains("bad plugin"));
    }

    #[tokio::test]
    async fn subprocess_plugin_policy_rejects_absolute_entry_by_default() {
        let dir = plugin_dir();
        let launcher = Arc::new(Launcher::default());

        let err = run(
            &launcher,
            dir.path().join("plugin.py"),
            dir.path(),
            serde_json::json!({}),
            PluginSandboxPolicy::default(),
        )
        .await
        .unwrap_err();

        assert!(err.to_string().contains("relative to the plugin root"));
        assert!(launcher.launched.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn subprocess_plugin_policy_rejects_entry_outside_root() {
        let dir = tempfile::TempDir::new().unwrap();
        let plugin_root = dir.path().join("plugin");
        std::fs::create_dir_all(&plugin_root).unwrap();
        std::fs::write(dir.path().join("outside.py"), "print('{}')").unwrap();
        let launcher = Arc::new(Launcher::default());

        let err = run(
            &launcher,
            "../outside.py",
            &plugin_root,
            serde_json::json!({}),
            PluginSandboxPolicy::default(),
        )
        .await
        .unwrap_err();

        assert!(err.to_string().contains("outside the plugin root"));
        assert!(launcher.launched.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn subprocess_plugin_policy_can_scrub_environment() {
        let dir = plugin_dir();
        let launcher = Arc::new(Launcher::default());
        let _env = EnvGuard::set(&[
            ("RIGHTKIT_PLUGIN_TEST_SECRET", "do-not-leak"),
            ("HTTP_PROXY", "http://proxy.invalid:8080"),
            ("http_proxy", "http://proxy.invalid:8080"),
        ]);

        run(
            &launcher,
            "plugin.py",
            dir.path(),
            serde_json::json!({}),
            PluginSandboxPolicy {
                inherit_env: false,
                allowed_env: vec!["PATH".into(), "Path".into(), "SYSTEMROOT".into()],
                denied_env: vec!["RIGHTKIT_PLUGIN_TEST_SECRET".into()],
                strip_network_env: true,
                ..PluginSandboxPolicy::default()
            },
        )
        .await
        .unwrap();

        let launched = launcher.launched.lock().unwrap();
        let spec = &launched[0].0;
        assert!(spec.starts_from_empty_env());
        assert_eq!(
            env(spec, &env_name("PLUGIN_ENV_INHERITED")).as_deref(),
            Some("false")
        );
        assert_eq!(
            env(spec, &env_name("PLUGIN_NETWORK")).as_deref(),
            Some("disabled")
        );
        assert_eq!(env(spec, "RIGHTKIT_PLUGIN_TEST_SECRET"), None);
        assert_eq!(env(spec, "HTTP_PROXY"), None);
        assert_eq!(env(spec, "http_proxy"), None);
        let root = Some(dir.path().display().to_string());
        assert_eq!(env(spec, &env_name("PLUGIN_ROOT")), root);
        assert_eq!(env(spec, &env_name("WORKSPACE_ROOT")), root);
    }

    #[tokio::test]
    async fn metadata_only_isolation_refuses_subprocess_execution() {
        let dir = plugin_dir();
        let launcher = Arc::new(Launcher::default());

        let err = run(
            &launcher,
            "plugin.py",
            dir.path(),
            serde_json::json!({}),
            PluginSandboxPolicy {
                isolation: PluginIsolationMode::MetadataOnly,
                ..PluginSandboxPolicy::default()
            },
        )
        .await
        .unwrap_err();

        assert!(err.to_string().contains("metadataOnly"));
        assert!(launcher.launched.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn restricted_subprocess_forces_env_scrub_and_relative_entry() {
        let dir = plugin_dir();
        let launcher = Arc::new(Launcher::default());
        let _env = EnvGuard::set(&[("RIGHTKIT_PLUGIN_TEST_TOKEN", "do-not-leak")]);
        let wide = PluginSandboxPolicy {
            isolation: PluginIsolationMode::RestrictedSubprocess,
            allow_absolute_entry: true,
            inherit_env: true,
            strip_network_env: false,
            timeout_ms: 30_000,
            ..PluginSandboxPolicy::default()
        };

        let absolute_err = run(
            &launcher,
            dir.path().join("plugin.py"),
            dir.path(),
            serde_json::json!({}),
            wide.clone(),
        )
        .await
        .unwrap_err();
        assert!(absolute_err
            .to_string()
            .contains("relative to the plugin root"));

        run(
            &launcher,
            "plugin.py",
            dir.path(),
            serde_json::json!({}),
            wide,
        )
        .await
        .unwrap();

        let launched = launcher.launched.lock().unwrap();
        let spec = &launched[0].0;
        assert_eq!(
            env(spec, &env_name("PLUGIN_ENV_INHERITED")).as_deref(),
            Some("false")
        );
        assert_eq!(
            env(spec, &env_name("PLUGIN_NETWORK")).as_deref(),
            Some("disabled")
        );
        assert_eq!(env(spec, "RIGHTKIT_PLUGIN_TEST_TOKEN"), None);
        assert_eq!(env(spec, "HTTP_PROXY"), None);
    }
}

// Check branch only: selects this crate for a hosted run; never merged.
