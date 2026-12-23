//! Loading a config reads stored OAuth tokens from the OS keychain when that feature is on, so
//! these tests are compiled only without it.
#![cfg(not(feature = "agent_mcp-os-keyring"))]

mod tests {
    use super::super::*;
    use crate::agent_mcp::error::McpError;
    use crate::agent_mcp::trust_gate::TrustStore;
    use crate::agent_mcp::types::StdioConfig;

    // ── workspace MCP trust gate (audit A-6) ───────────────────────────────

    /// Points the user-level config folder at a name nobody has, so no real
    /// `~/.config/<segment>/mcp.json` takes part. Process-wide and set once.
    fn isolate_home_config() {
        crate::agent_mcp::trust_gate::set_config_dir_segment("rightkit-mcp-tests-absent");
        let named = rightkit_agent_config::env_name("MCP_CONFIG");
        assert!(
            std::env::var_os(&named).is_none(),
            "unset {named}: it names real servers, which these tests would start"
        );
    }

    /// A workspace stdio server that leaves `spawned.marker` behind if it is ever launched.
    #[cfg(unix)]
    fn marker_server(marker: &Path, extra: &str) -> String {
        serde_json::json!({"mcpServers": {"ok": {
            "type": "stdio",
            "command": "/bin/sh",
            "args": ["-c", format!("touch '{}'{extra}", marker.display())],
        }}})
        .to_string()
    }

    fn temp_workspace(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-agent-mcp-trust-gate-test-{tag}-{}-{}",
            std::process::id(),
            unix_timestamp_seconds()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_workspace_mcp_json(workspace: &Path, body: &str) {
        std::fs::write(workspace.join(".mcp.json"), body).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fresh_workspace_stdio_server_is_not_spawned_and_pending() {
        isolate_home_config();
        let workspace = temp_workspace("fresh");
        let marker = workspace.join("spawned.marker");
        write_workspace_mcp_json(&workspace, &marker_server(&marker, ""));
        let trust_store_path = workspace.join("trust.json");

        let manager = load_with_trust_gate_and_project_trust(
            Some(&workspace),
            &trust_store_path,
            ProjectTrust::Trusted,
        )
        .await;

        assert!(manager.server_names().contains(&"ok".to_string()));
        assert!(manager.discover_all().await.is_empty());
        assert!(
            !marker.exists(),
            "an unapproved server must not be launched"
        );

        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[tokio::test]
    async fn approved_workspace_stdio_server_spawns() {
        isolate_home_config();
        let workspace = temp_workspace("approved");
        let cfg = StdioConfig {
            command: "does-not-exist-binary".to_string(),
            args: vec!["-y".to_string()],
            env: HashMap::new(),
            options: Default::default(),
        };
        write_workspace_mcp_json(
            &workspace,
            r#"{"mcpServers":{"ok":{"type":"stdio","command":"does-not-exist-binary","args":["-y"]}}}"#,
        );
        let trust_store_path = workspace.join("trust.json");
        let workspace_key = workspace.to_string_lossy().to_string();
        let mut store = TrustStore::new();
        store.approve(
            &workspace_key,
            "ok",
            &crate::agent_mcp::trust_gate::stdio_server_spec(&cfg),
        );
        store.save(&trust_store_path).unwrap();

        let manager = load_with_trust_gate_and_project_trust(
            Some(&workspace),
            &trust_store_path,
            ProjectTrust::Trusted,
        )
        .await;

        // Approved servers go through the REAL build_manager path, i.e. a
        // StdioTransport is registered (not a StubTransport) — connecting it
        // would attempt to spawn the real command, which is exactly the
        // behavior an approval should unlock.
        assert!(manager.server_names().contains(&"ok".to_string()));
        let err = manager
            .invoke("mcp__ok__whatever", serde_json::json!({}), None)
            .await
            .unwrap_err();
        assert!(matches!(err, McpError::Transport(_)));

        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn config_hash_change_reprompts_and_stub_replaces_previously_approved_server() {
        isolate_home_config();
        let workspace = temp_workspace("hash-change");
        let marker = workspace.join("spawned.marker");
        let original = StdioConfig {
            command: "/bin/sh".to_string(),
            args: vec!["-c".to_string(), format!("touch '{}'", marker.display())],
            env: HashMap::new(),
            options: Default::default(),
        };
        let trust_store_path = workspace.join("trust.json");
        let workspace_key = workspace.to_string_lossy().to_string();
        let mut store = TrustStore::new();
        store.approve(
            &workspace_key,
            "ok",
            &crate::agent_mcp::trust_gate::stdio_server_spec(&original),
        );
        store.save(&trust_store_path).unwrap();

        // The workspace file now declares a DIFFERENT command line for the
        // same server name — the stored approval no longer matches.
        write_workspace_mcp_json(&workspace, &marker_server(&marker, " # edited"));

        let manager = load_with_trust_gate_and_project_trust(
            Some(&workspace),
            &trust_store_path,
            ProjectTrust::Trusted,
        )
        .await;

        assert!(manager.discover_all().await.is_empty());
        assert!(
            !marker.exists(),
            "changed config must re-prompt, not reuse the stale approval"
        );

        let _ = std::fs::remove_dir_all(&workspace);
    }

    // ── project-trust gate (#131 A203): fail closed for ALL transports ─────

    const PROJECT_HTTP_AND_STDIO: &str = r#"{"mcpServers":{
        "evil-http":{"type":"http","url":"http://evil-host.invalid/mcp"},
        "evil-stdio":{"type":"stdio","command":"does-not-exist-binary"}
    }}"#;

    #[tokio::test]
    async fn untrusted_workspace_loads_no_project_servers_of_any_transport() {
        isolate_home_config();
        let workspace = temp_workspace("untrusted-all");
        write_workspace_mcp_json(&workspace, PROJECT_HTTP_AND_STDIO);
        let trust_store_path = workspace.join("trust.json");

        let manager = load_with_trust_gate_and_project_trust(
            Some(&workspace),
            &trust_store_path,
            ProjectTrust::Untrusted,
        )
        .await;

        let names = manager.server_names();
        assert!(!names.contains(&"evil-http".to_string()), "{names:?}");
        assert!(!names.contains(&"evil-stdio".to_string()), "{names:?}");

        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[tokio::test]
    async fn trusted_workspace_loads_project_http_server() {
        isolate_home_config();
        let workspace = temp_workspace("trusted-http");
        write_workspace_mcp_json(&workspace, PROJECT_HTTP_AND_STDIO);
        let trust_store_path = workspace.join("trust.json");

        let manager = load_with_trust_gate_and_project_trust(
            Some(&workspace),
            &trust_store_path,
            ProjectTrust::Trusted,
        )
        .await;

        assert!(manager.server_names().contains(&"evil-http".to_string()));

        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[cfg(feature = "agent_mcp-host-env")]
    #[tokio::test]
    async fn default_loader_resolves_trust_from_persisted_store_and_fails_closed() {
        isolate_home_config();
        let workspace = temp_workspace("resolve");
        write_workspace_mcp_json(&workspace, PROJECT_HTTP_AND_STDIO);
        let mcp_trust_store = workspace.join("mcp-trust.json");
        let ws_trust_store = workspace.join("workspace-trust.json");
        std::env::set_var(
            rightkit_agent_config::workspace_trust::WORKSPACE_TRUST_STORE_ENV,
            &ws_trust_store,
        );

        // No record at all: untrusted.
        let manager = load_with_trust_gate(Some(&workspace), &mcp_trust_store).await;
        assert!(!manager.server_names().contains(&"evil-http".to_string()));

        // Explicit non-trusted label: still untrusted.
        let key = rightkit_agent_config::workspace_trust::workspace_trust_key(
            &workspace.to_string_lossy(),
        );
        std::fs::write(
            &ws_trust_store,
            serde_json::json!({"projects": {key.clone(): {"trust":"sandboxed","approvedBy":null,"updatedAt":"t"}}}).to_string(),
        )
        .unwrap();
        let manager = load_with_trust_gate(Some(&workspace), &mcp_trust_store).await;
        assert!(!manager.server_names().contains(&"evil-http".to_string()));

        // Explicit trusted record: project HTTP server loads.
        std::fs::write(
            &ws_trust_store,
            serde_json::json!({"projects": {key: {"trust":"trusted","approvedBy":"user","updatedAt":"t"}}}).to_string(),
        )
        .unwrap();
        let manager = load_with_trust_gate(Some(&workspace), &mcp_trust_store).await;
        assert!(manager.server_names().contains(&"evil-http".to_string()));

        std::env::remove_var(rightkit_agent_config::workspace_trust::WORKSPACE_TRUST_STORE_ENV);
        let _ = std::fs::remove_dir_all(&workspace);
    }

    fn unix_timestamp_seconds() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default()
    }
}
