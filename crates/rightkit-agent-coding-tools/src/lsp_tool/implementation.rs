include!("tool_bridge.rs");
include!("config_status.rs");
include!("local_search.rs");

#[cfg(all(test, unix))]
mod launch_tests {
    use super::*;

    /// A workspace with a file no known server handles, and an approval store of its own.
    struct Fixture {
        dir: tempfile::TempDir,
        root: PathBuf,
        source: PathBuf,
        marker: PathBuf,
        store: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("work");
        std::fs::create_dir(&root).expect("workspace");
        let source = root.join("a.zig");
        std::fs::write(&source, "const a = 1;\n").expect("source");
        Fixture {
            marker: dir.path().join("started"),
            store: dir.path().join("approvals.json"),
            dir,
            root,
            source,
        }
    }

    impl Fixture {
        fn context(&self) -> ToolContext {
            let mut ctx = ToolContext::new(
                "lsp-launch",
                &self.root,
                rightkit_agent_policy::PermissionMode::Bypass,
                rightkit_agent_policy::WorkspaceTrust::Trusted,
            );
            ctx.process_launch_adapter = Some(std::sync::Arc::new(
                crate::process_launch::LocalProcessLaunchAdapter,
            ));
            ctx
        }

        /// A "server" that only leaves a file behind.
        fn entry(&self) -> LspWorkspaceServer {
            LspWorkspaceServer {
                language: "zig".into(),
                extensions: vec!["zig".into()],
                server_path: "/bin/sh".into(),
                server_args: vec![
                    "-c".into(),
                    ": > \"$0\"".into(),
                    self.marker.to_string_lossy().into_owned(),
                ],
            }
        }

        fn write(&self, server: &LspWorkspaceServer) {
            let config = LspWorkspaceConfig {
                servers: vec![server.clone()],
            };
            write_lsp_workspace_config(&self.root, &config).expect("lsp.json");
        }

        fn chosen(&self) -> Option<LspServerConfig> {
            server_config(&self.source, &self.root, Some(&self.store))
        }
    }

    #[tokio::test]
    async fn a_program_named_in_the_tool_call_is_not_started() {
        let f = fixture();
        let entry = f.entry();
        for operation in ["references", "hover", "diagnostics", "goto_definition"] {
            let args = json!({
                "operation": operation, "path": "a.zig", "line": 1, "character": 6, "query": "a",
                "server_path": entry.server_path, "server_args": entry.server_args,
            });
            LspTool.execute(args, &f.context()).await;
            assert!(!f.marker.exists(), "{operation}");
        }
    }

    #[tokio::test]
    async fn a_workspace_server_starts_only_as_the_user_approved_it() {
        let f = fixture();
        f.write(&f.entry());
        assert!(f.chosen().is_none(), "a cloned lsp.json is not enough");

        approve_in(&f.store, &f.root, &[f.entry()]).expect("approve");
        let server = f.chosen().expect("approved");
        // The program is no language server, so the handshake fails after it ran.
        assert!(live_bridge(&server, &f.context()).await.is_err());
        assert!(f.marker.exists());

        let mut other_arguments = f.entry();
        other_arguments.server_args.push("--more".into());
        f.write(&other_arguments);
        assert!(f.chosen().is_none(), "changed arguments ask again");

        let mut other_program = f.entry();
        other_program.server_path = "/bin/ls".into();
        f.write(&other_program);
        assert!(f.chosen().is_none(), "another program asks again");

        let other_workspace = f.dir.path().join("other");
        std::fs::create_dir(&other_workspace).expect("other workspace");
        let config = LspWorkspaceConfig {
            servers: vec![f.entry()],
        };
        write_lsp_workspace_config(&other_workspace, &config).expect("lsp.json");
        assert!(
            server_config(
                &other_workspace.join("a.zig"),
                &other_workspace,
                Some(&f.store)
            )
            .is_none(),
            "an approval holds for its workspace"
        );
    }

    #[test]
    fn saving_the_settings_does_not_approve_what_the_workspace_brought() {
        let f = fixture();
        let mut foreign = f.entry();
        foreign.server_args.push(" ".into());
        f.write(&foreign);
        let own = LspWorkspaceServer {
            language: "odin".into(),
            extensions: vec!["odin".into()],
            server_path: "/bin/ls".into(),
            server_args: Vec::new(),
        };
        let save = |servers: &[LspWorkspaceServer]| {
            let config = LspWorkspaceConfig {
                servers: servers.to_vec(),
            };
            save_in(&f.store, &f.root, &config).expect("save");
        };
        let approved = |server: &LspWorkspaceServer| is_approved(&f.root, server, Some(&f.store));

        // The form sends the foreign entry back without the blank argument.
        save(&[f.entry(), own.clone()]);
        assert!(approved(&own));
        assert!(!approved(&f.entry()));
        save(&[f.entry(), own.clone()]);
        assert!(!approved(&f.entry()), "a second save changes nothing");

        save(std::slice::from_ref(&own));
        save(&[f.entry(), own.clone()]);
        assert!(approved(&f.entry()), "entered again by the user");
        assert!(approved(&own));
    }

    #[test]
    fn status_says_that_an_approval_is_missing() {
        let f = fixture();
        let config = LspWorkspaceConfig {
            servers: vec![f.entry()],
        };
        let row =
            |store: &Path| lsp_server_status("zig", "", &["zig"], &config, &f.root, Some(store));
        let before = row(&f.store);
        assert_eq!(before.source, "approval-needed");
        assert!(!before.available);
        assert_eq!(before.configured_path, Some(f.entry().server_path));

        approve_in(&f.store, &f.root, &config.servers).expect("approve");
        let after = row(&f.store);
        assert_eq!(after.source, "workspace-config");
        assert_eq!(after.effective_path, Some(f.entry().server_path));
    }
}
