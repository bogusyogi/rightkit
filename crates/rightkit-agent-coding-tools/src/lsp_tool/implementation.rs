// `lsp` — semantic code navigation.
//
// The preferred path is a real Language Server Protocol subprocess through the
// existing `host_mcp` LSP bridge. Definition and hover retain a local
// navigation fallback; references are semantic-only because lexical matches are
// not a truthful substitute for an LSP reference graph.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_mcp::agent_mcp::{
    stdio_server_spec, LspPosition, LspServerConfig, StdioConfig, TrustDecision, TrustStore,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
#[allow(unused_imports)]
use super::workspace_manager;
mod tool_bridge;
#[allow(unused_imports)]
pub use tool_bridge::*;
mod config_status;
#[allow(unused_imports)]
pub use config_status::*;
mod local_search;
#[allow(unused_imports)]
pub use local_search::*;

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

        fn save(&self, change: LspSettingsChange) -> Result<(), String> {
            save_in(&self.store, &self.root, &change)
        }

        fn approve(&self, server: LspWorkspaceServer) {
            self.save(LspSettingsChange {
                approved: vec![server],
                ..Default::default()
            })
            .expect("approve");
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

        f.approve(f.entry());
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
    fn only_an_entry_the_user_names_is_approved_by_a_save() {
        let f = fixture();
        // The form sends every entry back; the file it was filled from may be gone by now.
        let save = |approved: Vec<LspWorkspaceServer>| {
            f.save(LspSettingsChange {
                servers: Some(vec![f.entry()]),
                approved,
                allow_discovered: None,
            })
            .expect("save");
        };
        save(Vec::new());
        assert!(f.chosen().is_none());
        save(vec![f.entry()]);
        assert!(f.chosen().is_some());
        save(Vec::new());
        assert!(f.chosen().is_some(), "a later save keeps the approval");
    }

    #[test]
    fn an_unreadable_config_is_an_error_and_is_not_overwritten() {
        let f = fixture();
        f.approve(f.entry());
        f.write(&f.entry());
        let path = lsp_config_path(&f.root);
        std::fs::write(&path, "{ broken").expect("break it");
        assert!(f.chosen().is_none());
        let status = status_with(&f.root, Some(&f.store));
        assert!(status.config_error.is_some());
        let saved = f.save(LspSettingsChange {
            servers: Some(vec![f.entry()]),
            approved: vec![f.entry()],
            allow_discovered: Some(true),
        });
        assert!(saved.is_err());
        assert_eq!(std::fs::read_to_string(&path).expect("file"), "{ broken");
        assert!(!status_with(&f.root, Some(&f.store)).discovered_allowed);
    }

    #[test]
    fn a_server_on_path_needs_the_users_permission_for_the_workspace() {
        let f = fixture();
        let row = |executable: &str| {
            let approvals = Approvals::load(&f.root, Some(&f.store));
            let config = LspWorkspaceConfig::default();
            lsp_server_status("shell", executable, &["sh"], &config, &f.root, &approvals)
        };
        let allow = |allow| {
            f.save(LspSettingsChange {
                allow_discovered: Some(allow),
                ..Default::default()
            })
            .expect("save");
        };
        // `sh` stands in for a server: every Unix has it on PATH.
        assert_eq!(row("sh").source, "not-allowed");
        assert!(!row("sh").available);
        assert!(row("sh").discovered_path.is_some());
        allow(true);
        assert_eq!(row("sh").source, "path");
        assert!(row("sh").available);
        allow(false);
        assert_eq!(row("sh").source, "not-allowed");
    }

    #[test]
    fn status_says_that_an_approval_is_missing() {
        let f = fixture();
        f.write(&f.entry());
        let row = || {
            let status = status_with(&f.root, Some(&f.store));
            let row = status.servers.into_iter().find(|row| row.language == "zig");
            row.expect("zig row")
        };
        assert_eq!(row().source, "approval-needed");
        assert!(!row().available);
        assert_eq!(row().configured_path, Some(f.entry().server_path));
        f.approve(f.entry());
        assert_eq!(row().source, "workspace-config");
        assert_eq!(row().effective_path, Some(f.entry().server_path));
    }
}
