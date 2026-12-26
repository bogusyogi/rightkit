//! `finalize_artifact` — mark an artifact as finalized/shippable.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use serde_json::{json, Value};

pub struct FinalizeArtifactTool;

#[async_trait::async_trait]
impl Tool for FinalizeArtifactTool {
    fn name(&self) -> &str {
        "finalize_artifact"
    }

    fn description(&self) -> &str {
        "Mark an artifact as finalized (shippable). Only valid in trust-gated mode."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["artifact_id"],
            "properties": {
                "artifact_id": { "type": "string", "description": "ID of the artifact to finalize" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let Some(trust_store) = crate::attach_verdict::host_trust_store() else {
            return ToolResult::error(
                "The state directory is unavailable, so workspace trust cannot be checked.",
            );
        };
        self.execute_with_trust_path(args, ctx, &trust_store)
    }
}

impl FinalizeArtifactTool {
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

        let store =
            match crate::artifact_crud::trust_store_for(ctx, "finalize_artifact", trust_store_path)
            {
                Ok(s) => s,
                Err(message) => return ToolResult::error(message),
            };

        let mut store = store.lock().unwrap();
        // A rejected artifact is not shippable: it needs a passing verdict first (with
        // `set_finalize_requires_passing_verdict`).
        if crate::tool_options::finalize_requires_passing_verdict() {
            if let Some(row) = store.get_artifact(&artifact_id) {
                match row.verdict {
                    Some(verdict) if !verdict.passed => {
                        return ToolResult::error(format!(
                            "Artifact '{artifact_id}' was rejected, so it cannot be finalized. Attach a passing (approved) verdict first."
                        ));
                    }
                    Some(_) => {}
                    None => {
                        return ToolResult::error(format!(
                            "Artifact '{artifact_id}' has no passing verdict, so it cannot be finalized. Attach a passing (approved) verdict first."
                        ));
                    }
                }
            }
        }
        match store.finalize_artifact(&artifact_id) {
            Some(artifact) => ToolResult::ok(format!(
                "Artifact '{}' finalized. shippable={}",
                artifact.id, artifact.shippable
            )),
            None => ToolResult::error(format!("Artifact not found: {}", artifact_id)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use tempfile::tempdir;

    #[test]
    fn finalize_artifact_missing_id_returns_error() {
        let dir = tempdir().unwrap();
        let ctx = ToolContext::new(
            "s1",
            dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );
        let trust_store = dir.path().join("trust.db");
        let result = FinalizeArtifactTool.execute_with_trust_path(json!({}), &ctx, &trust_store);
        assert!(result.is_error);
        assert!(result.content.contains("artifact_id"));
    }
}
