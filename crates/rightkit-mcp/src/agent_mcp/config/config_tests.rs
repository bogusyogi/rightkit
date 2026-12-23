mod tests {
    use super::super::*;
    use crate::agent_mcp::types::{HttpConfig, McpChannelPermissions, SseConfig, StdioConfig};

    fn env_vars() -> HashMap<String, String> {
        HashMap::from([
            ("MCP_TOKEN".to_string(), "secret-token".to_string()),
            ("MCP_HOST".to_string(), "127.0.0.1".to_string()),
        ])
    }

    #[test]
    fn expands_stdio_env_placeholders() {
        let mut config = McpConfigFile {
            mcp_servers: HashMap::from([(
                "server".to_string(),
                McpServerConfig::Stdio(StdioConfig {
                    command: "node".to_string(),
                    args: vec![],
                    env: HashMap::from([
                        ("API_KEY".to_string(), "${MCP_TOKEN}".to_string()),
                        (
                            "BASE_URL".to_string(),
                            "http://${MCP_HOST}:9100/${MCP_TOKEN}".to_string(),
                        ),
                    ]),
                    options: Default::default(),
                }),
            )]),
            ..Default::default()
        };

        expand_config_env(&mut config, &env_vars());

        let McpServerConfig::Stdio(stdio) = &config.mcp_servers["server"] else {
            panic!("expected stdio config");
        };
        assert_eq!(stdio.env["API_KEY"], "secret-token");
        assert_eq!(stdio.env["BASE_URL"], "http://127.0.0.1:9100/secret-token");
    }

    #[test]
    fn leaves_missing_or_invalid_placeholders_visible() {
        let vars = env_vars();

        assert_eq!(
            expand_env_placeholders_in_scope("${MISSING}", &vars, PlaceholderScope::User),
            "${MISSING}"
        );
        assert_eq!(
            expand_env_placeholders_in_scope("before ${} after", &vars, PlaceholderScope::User),
            "before ${} after"
        );
        assert_eq!(
            expand_env_placeholders_in_scope(
                "before ${MCP-TOKEN} after",
                &vars,
                PlaceholderScope::User
            ),
            "before ${MCP-TOKEN} after"
        );
        assert_eq!(
            expand_env_placeholders_in_scope("before ${MCP_TOKEN", &vars, PlaceholderScope::User),
            "before ${MCP_TOKEN"
        );
    }

    #[test]
    fn never_expands_a_licence_or_device_variable() {
        let mut vars = env_vars();
        for name in [
            "RIGHTKIT_SIGNED_LICENSE_TOKEN",
            "RIGHTKIT_LICENSE_DEVICE_ID",
            "RIGHTKIT_LICENSE_DIR",
        ] {
            vars.insert(name.to_string(), "must-not-leak".to_string());
            let placeholder = format!("${{{name}}}");
            assert_eq!(
                expand_env_placeholders_in_scope(&placeholder, &vars, PlaceholderScope::User),
                placeholder
            );
        }
    }

    #[tokio::test]
    async fn build_manager_registers_channel_permissions_for_servers() {
        let config = McpConfigFile {
            mcp_servers: HashMap::from([(
                "docs".to_string(),
                McpServerConfig::Sse(SseConfig {
                    url: "http://127.0.0.1:9100/sse".to_string(),
                    allow_cross_origin_endpoint: false,
                    options: Default::default(),
                }),
            )]),
            mcp_trust: HashMap::new(),
            mcp_channel_permissions: HashMap::from([(
                "docs".to_string(),
                McpChannelPermissions {
                    allowed_channels: vec!["desktop".to_string()],
                    allow_mutating: false,
                },
            )]),
            ..Default::default()
        };
        let manager = build_manager_pooled(config, None, None, None).await;

        assert!(manager.is_channel_allowed("docs", "desktop"));
        assert!(!manager.is_channel_allowed("docs", "telegram"));
    }

    #[tokio::test]
    async fn build_manager_registers_trust_policy_for_servers() {
        let config = McpConfigFile {
            mcp_servers: HashMap::from([(
                "docs".to_string(),
                McpServerConfig::Sse(SseConfig {
                    url: "http://127.0.0.1:9100/sse".to_string(),
                    allow_cross_origin_endpoint: false,
                    options: Default::default(),
                }),
            )]),
            mcp_trust: HashMap::from([(
                "docs".to_string(),
                crate::agent_mcp::types::McpTrustPolicy {
                    preset: "untrusted".to_string(),
                    approved_by: None,
                    approved_at: None,
                },
            )]),
            mcp_channel_permissions: HashMap::new(),
            ..Default::default()
        };
        let manager = build_manager_pooled(config, None, None, None).await;

        assert_eq!(manager.trust_policy("docs").unwrap().preset, "untrusted");
    }

    #[test]
    fn config_file_parses_http_oauth_metadata() {
        let json = r#"{
          "mcpServers": {
            "remote": {
              "type": "http",
              "url": "https://mcp.example.com/mcp",
              "oauth": {
                "authorizationUrl": "https://auth.example.com/authorize",
                "tokenUrl": "https://auth.example.com/token",
                "revocationUrl": "https://auth.example.com/revoke",
                "clientId": "rightkit-agent",
                "scopes": ["mcp:tools"],
                "resource": "https://mcp.example.com/mcp"
              }
            }
          }
        }"#;

        let cfg: McpConfigFile = serde_json::from_str(json).unwrap();

        let oauth = cfg.mcp_oauth.get("remote").expect("oauth config");
        assert_eq!(oauth.client_id, "rightkit-agent");
        assert_eq!(oauth.resource, "https://mcp.example.com/mcp");
        assert_eq!(oauth.scopes, vec!["mcp:tools"]);
        assert_eq!(
            oauth.revocation_url.as_deref(),
            Some("https://auth.example.com/revoke")
        );
    }

    #[test]
    fn inject_stored_oauth_tokens_adds_bearer_to_http_and_sse() {
        let mut config = McpConfigFile {
            mcp_servers: HashMap::from([
                (
                    "http".to_string(),
                    McpServerConfig::Http(HttpConfig {
                        url: "https://mcp.example.com/mcp".to_string(),
                        bearer_token_env_var: None,
                        bearer_token_command: None,
                        http_headers: HashMap::new(),
                        env_http_headers: HashMap::new(),
                        options: Default::default(),
                    }),
                ),
                (
                    "sse".to_string(),
                    McpServerConfig::Sse(SseConfig {
                        url: "https://mcp.example.com/sse".to_string(),
                        allow_cross_origin_endpoint: false,
                        options: Default::default(),
                    }),
                ),
            ]),
            ..Default::default()
        };
        let tokens = HashMap::from([
            (
                "http".to_string(),
                crate::agent_mcp::oauth::McpOAuthTokens {
                    access_token: "http-token".to_string(),
                    refresh_token: None,
                    token_type: "Bearer".to_string(),
                    expires_at_unix: None,
                    scope: None,
                    resource: Some("https://mcp.example.com/mcp".to_string()),
                    token_url: None,
                },
            ),
            (
                "sse".to_string(),
                crate::agent_mcp::oauth::McpOAuthTokens {
                    access_token: "sse-token".to_string(),
                    refresh_token: None,
                    token_type: "Bearer".to_string(),
                    expires_at_unix: None,
                    scope: None,
                    resource: Some("https://mcp.example.com/sse".to_string()),
                    token_url: None,
                },
            ),
        ]);

        attach_stored_oauth_tokens(&mut config, &tokens);

        assert_eq!(
            config
                .mcp_oauth_tokens
                .get("http")
                .map(|tokens| tokens.access_token.as_str()),
            Some("http-token")
        );
        assert_eq!(
            config
                .mcp_oauth_tokens
                .get("sse")
                .map(|tokens| tokens.access_token.as_str()),
            Some("sse-token")
        );
    }

    #[test]
    fn config_sources_include_compatibility_and_host_local_files() {
        let root = std::env::temp_dir().join(format!(
            "rightkit-agent-mcp-config-sources-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let paths = config_paths(Some(&root));
        let compatibility = root.join(".mcp.json");
        let local = root.join(".rightkit/mcp.json");

        let compatibility_index = paths
            .iter()
            .position(|path| path == &compatibility)
            .unwrap();
        let local_index = paths.iter().position(|path| path == &local).unwrap();
        assert!(local_index > compatibility_index);
    }
}
