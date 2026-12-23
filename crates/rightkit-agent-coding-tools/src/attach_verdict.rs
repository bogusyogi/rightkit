//! `attach_verdict` — attach a trust verdict to an artifact (A3).

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_engine_protocol::ArtifactVerdict;
use serde_json::{json, Value};

pub struct AttachVerdictTool;

/// The workspace trust store, only when the host names it: the state root's store, or the explicit override
/// (`RIGHTKIT_WORKSPACE_TRUST_STORE`, honoured by app-settings with its host-env feature). With neither, `None`: a
/// trust-checking tool refuses rather than read the working-directory fallback that `workspace_trust_store_path`
/// returns, which a checked-out repository could supply itself.
pub(crate) fn host_trust_store() -> Option<std::path::PathBuf> {
    use rightkit_agent_config::{state_root, workspace_trust_store_path};
    let path = workspace_trust_store_path();
    // The override variable exists only with the host feature (rightkit-agent-config `host-env`);
    // without it the path above is never the override, so there is nothing to recognise.
    // With the host option `workspace_trust_store_env_disabled` this crate does not read the
    // variable, so an override outside the state root is refused.
    #[cfg(feature = "host")]
    let overridden = {
        use rightkit_agent_config::workspace_trust::WORKSPACE_TRUST_STORE_ENV;
        !crate::tool_options::workspace_trust_store_env_disabled()
            && std::env::var_os(WORKSPACE_TRUST_STORE_ENV)
                .is_some_and(|v| std::path::Path::new(&v) == path.as_path())
    };
    #[cfg(not(feature = "host"))]
    let overridden = false;
    let under_state_root = state_root().is_some_and(|root| path.starts_with(root));
    (overridden || under_state_root).then_some(path)
}

#[async_trait::async_trait]
impl Tool for AttachVerdictTool {
    fn name(&self) -> &str {
        "attach_verdict"
    }

    fn description(&self) -> &str {
        "Attach trust verdict (approved/rejected) to artifact with reasoning + confidence [0-1]. Fail: no trust store or artifact not found."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["artifact_id", "verdict", "reasoning", "confidence"],
            "properties": {
                "artifact_id": { "type": "string" },
                "verdict": { "type": "string", "enum": ["approved", "rejected"] },
                "reasoning": { "type": "string" },
                "confidence": { "type": "number", "minimum": 0.0, "maximum": 1.0 }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let Some(trust_store) = host_trust_store() else {
            return ToolResult::error(
                "The state directory is unavailable, so workspace trust cannot be checked.",
            );
        };
        self.execute_with_trust_path(args, ctx, &trust_store)
    }
}

impl AttachVerdictTool {
    /// `execute` with an explicit workspace-trust store location (#159).
    pub(crate) fn execute_with_trust_path(
        &self,
        args: Value,
        ctx: &ToolContext,
        trust_store_path: &std::path::Path,
    ) -> ToolResult {
        let artifact_id = match args["artifact_id"].as_str() {
            Some(id) => id.to_string(),
            None => return ToolResult::error("Missing required argument: artifact_id"),
        };
        let verdict_str = match args["verdict"].as_str() {
            Some(v) => v,
            None => return ToolResult::error("Missing required argument: verdict"),
        };
        let reasoning = args["reasoning"].as_str().unwrap_or("").to_string();
        // With `set_attach_verdict_confidence` the schema's `confidence` in [0, 1] is enforced and
        // kept with the verdict instead of being dropped.
        let confidence = if crate::tool_options::attach_verdict_confidence() {
            match args["confidence"].as_f64() {
                Some(c) if (0.0..=1.0).contains(&c) => Some(c),
                Some(_) => return ToolResult::error("confidence must be a number from 0 to 1"),
                None => return ToolResult::error("Missing required argument: confidence"),
            }
        } else {
            None
        };

        let passed = verdict_str == "approved";
        let verdict = ArtifactVerdict {
            passed,
            juror: ctx.session_id.clone(),
            bound_hash: String::new(),
            summary: reasoning,
            confidence,
        };

        let store =
            match crate::artifact_crud::trust_store_for(ctx, "attach_verdict", trust_store_path) {
                Ok(s) => s,
                Err(message) => return ToolResult::error(message),
            };

        let mut store = store.lock().unwrap();
        match store.attach_verdict(&artifact_id, verdict) {
            Some(artifact) => ToolResult::ok(
                serde_json::to_string_pretty(&serde_json::json!({
                    "id": artifact.id,
                    "path": artifact.path,
                    "verdict": artifact.verdict,
                    "shippable": artifact.shippable,
                }))
                .unwrap_or_default(),
            ),
            None => ToolResult::error(format!("Artifact not found: {}", artifact_id)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact_crud::ArtifactCreateTool;
    use crate::finalize_artifact::FinalizeArtifactTool;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use std::path::{Path, PathBuf};
    use tempfile::tempdir;

    /// Writes a workspace-trust store recording `workspace` with `label`.
    fn trust_store_file(dir: &Path, workspace: &Path, label: &str) -> PathBuf {
        let key = rightkit_agent_config::workspace_trust::workspace_trust_key(
            &workspace.to_string_lossy(),
        );
        let path = dir.join("workspace-trust.json");
        let body = json!({"projects": {key: {"trust": label}}});
        std::fs::write(&path, body.to_string()).unwrap();
        path
    }

    async fn create_artifact(ctx: &ToolContext) -> String {
        let created = ArtifactCreateTool
            .execute(
                json!({"path": "notes/a.md", "kind": "markdown", "content": "hello"}),
                ctx,
            )
            .await;
        assert!(!created.is_error, "{}", created.content);
        let value: Value = serde_json::from_str(&created.content).unwrap();
        value["id"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn trusted_workspace_attaches_verdict_and_finalizes() {
        let ws = tempdir().unwrap();
        let state = tempdir().unwrap();
        let store = trust_store_file(state.path(), ws.path(), "trusted");
        let ctx = ToolContext::new(
            "s1",
            ws.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );
        let id = create_artifact(&ctx).await;

        let attached = AttachVerdictTool.execute_with_trust_path(
            json!({"artifact_id": id, "verdict": "approved", "reasoning": "ok", "confidence": 0.9}),
            &ctx,
            &store,
        );
        assert!(!attached.is_error, "{}", attached.content);
        let value: Value = serde_json::from_str(&attached.content).unwrap();
        assert_eq!(value["verdict"]["passed"], true);
        assert_eq!(value["shippable"], false);

        let finalized =
            FinalizeArtifactTool.execute_with_trust_path(json!({"artifact_id": id}), &ctx, &store);
        assert!(!finalized.is_error, "{}", finalized.content);
        assert!(
            finalized.content.contains("shippable=true"),
            "{}",
            finalized.content
        );
    }

    #[tokio::test]
    async fn untrusted_workspace_refuses_both_tools() {
        let ws = tempdir().unwrap();
        let state = tempdir().unwrap();
        let ctx = ToolContext::new(
            "s1",
            ws.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );
        let id = create_artifact(&ctx).await;

        // Explicitly untrusted, and absent from the store entirely: both refuse.
        let untrusted = trust_store_file(state.path(), ws.path(), "untrusted");
        let missing = state.path().join("absent.json");
        for store in [&untrusted, &missing] {
            let attached = AttachVerdictTool.execute_with_trust_path(
                json!({"artifact_id": id, "verdict": "approved", "reasoning": "ok", "confidence": 0.9}),
                &ctx,
                store,
            );
            assert!(attached.is_error);
            assert!(attached
                .content
                .starts_with("attach_verdict requires a trust store."));
            let finalized = FinalizeArtifactTool.execute_with_trust_path(
                json!({"artifact_id": id}),
                &ctx,
                store,
            );
            assert!(finalized.is_error);
            assert!(finalized
                .content
                .starts_with("finalize_artifact requires a trust store."));
        }
    }

    #[test]
    fn attach_verdict_missing_id_returns_error() {
        let ws = tempdir().unwrap();
        let state = tempdir().unwrap();
        let ctx = ToolContext::new(
            "s1",
            ws.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );
        let store = state.path().join("absent.json");
        let result = AttachVerdictTool.execute_with_trust_path(
            json!({"verdict": "approved", "reasoning": "ok", "confidence": 1.0}),
            &ctx,
            &store,
        );
        assert!(result.is_error);
        assert!(result.content.contains("artifact_id"));
    }
}
