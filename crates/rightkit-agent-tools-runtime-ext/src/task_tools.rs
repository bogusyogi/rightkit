mod implementation;

pub use implementation::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::ToolContext;
    use crate::tool_trait::Tool;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use serde_json::json;
    use tempfile::tempdir;

    fn ctx(root: &std::path::Path) -> ToolContext {
        ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted)
    }

    fn first_token(content: &str) -> String {
        content
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_string()
    }

    #[tokio::test]
    async fn task_records_persist_between_tool_instances() {
        let dir = tempdir().unwrap();
        let created = TaskCreateTool
            .execute(
                json!({"title": "Investigate failing build"}),
                &ctx(dir.path()),
            )
            .await;
        assert!(!created.is_error, "{}", created.content);
        assert!(created.content.contains("Investigate failing build"));

        let listed = TaskListTool.execute(json!({}), &ctx(dir.path())).await;
        assert!(!listed.is_error, "{}", listed.content);
        assert!(listed.content.contains("Investigate failing build"));
    }

    #[tokio::test]
    async fn task_update_changes_state() {
        let dir = tempdir().unwrap();
        let created = TaskCreateTool
            .execute(json!({"title": "Review docs"}), &ctx(dir.path()))
            .await;
        let id = first_token(&created.content);

        let updated = TaskUpdateTool
            .execute(json!({"id": id, "state": "done"}), &ctx(dir.path()))
            .await;
        assert!(!updated.is_error, "{}", updated.content);
        assert!(updated.content.contains("Done"));
    }

    #[tokio::test]
    async fn task_stop_does_not_mutate_plain_records() {
        let dir = tempdir().unwrap();
        let created = TaskCreateTool
            .execute(json!({"title": "Track manual follow-up"}), &ctx(dir.path()))
            .await;
        let id = first_token(&created.content);

        let stopped = TaskStopTool
            .execute(json!({"id": id.clone()}), &ctx(dir.path()))
            .await;

        assert!(stopped.is_error);
        assert!(stopped
            .content
            .contains("only supports active shell-backed tasks"));
        let fetched = TaskGetTool
            .execute(json!({"id": id}), &ctx(dir.path()))
            .await;
        assert!(!fetched.is_error, "{}", fetched.content);
        assert!(fetched.content.contains("[record Open]"));
    }

    #[tokio::test]
    async fn task_stop_does_not_mutate_terminal_tasks() {
        let dir = tempdir().unwrap();
        let created = TaskCreateTool
            .execute(json!({"title": "Finished work"}), &ctx(dir.path()))
            .await;
        let id = first_token(&created.content);
        let updated = TaskUpdateTool
            .execute(json!({"id": id.clone(), "state": "done"}), &ctx(dir.path()))
            .await;
        assert!(!updated.is_error, "{}", updated.content);

        let stopped = TaskStopTool
            .execute(json!({"id": id.clone()}), &ctx(dir.path()))
            .await;

        assert!(!stopped.is_error, "{}", stopped.content);
        assert!(stopped.content.contains("already Done"));
        let fetched = TaskGetTool
            .execute(json!({"id": id}), &ctx(dir.path()))
            .await;
        assert!(!fetched.is_error, "{}", fetched.content);
        assert!(fetched.content.contains("[record Done]"));
    }

    #[cfg(feature = "host")]
    #[test]
    fn a_task_with_a_command_is_a_shell_call() {
        use rightkit_agent_policy::{CapabilityClass, DurableWriteKind};
        let run = json!({"title": "t", "command": "rm -rf build"});
        assert_eq!(
            TaskCreateTool.capability_class_for(&run),
            Some(CapabilityClass::Shell)
        );
        assert_eq!(
            TaskCreateTool.durable_write_kind(&run),
            Some(DurableWriteKind::ShellCommand)
        );
        for record in [json!({"title": "t"}), json!({"title": "t", "command": " "})] {
            assert_eq!(TaskCreateTool.capability_class_for(&record), None);
            assert_eq!(TaskCreateTool.durable_write_kind(&record), None);
        }
    }

    /// Both commands are refused before anything starts, and leave no task behind.
    #[cfg(feature = "host")]
    #[tokio::test]
    async fn a_task_command_passes_the_shell_tools_own_checks() {
        for (mode, command, refusal) in [
            (PermissionMode::Bypass, "rm -rf /", "destructive guard"),
            (
                PermissionMode::Ask,
                "touch made-by-task",
                "requires approval",
            ),
        ] {
            let dir = tempdir().unwrap();
            let ctx = ToolContext::new("s1", dir.path(), mode, WorkspaceTrust::Trusted);
            let created = TaskCreateTool
                .execute(json!({"title": "t", "command": command}), &ctx)
                .await;
            assert!(created.is_error, "{}", created.content);
            assert!(created.content.contains(refusal), "{}", created.content);
            let listed = TaskListTool.execute(json!({}), &ctx).await;
            assert!(!listed.content.contains("shell"), "{}", listed.content);
        }
    }

    #[tokio::test]
    async fn local_agent_task_requires_spawner_context() {
        let dir = tempdir().unwrap();
        let created = TaskCreateTool
            .execute(
                json!({
                    "title": "Review parser",
                    "kind": "local_agent",
                    "assigned_role": "reviewer"
                }),
                &ctx(dir.path()),
            )
            .await;

        assert!(created.is_error);
        assert!(created.content.contains("requires sub-agent orchestration"));
    }
}
