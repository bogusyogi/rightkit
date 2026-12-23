//! `send_message` — write a message payload to the messages drop-dir for the daemon to pick up.
//!
//! S:F10 (continued) — `followup_task`, the third leg of Codex's
//! `multi_agents_v2` typed child contract (spawn/wait/**send_message**/
//! interrupt/**followup_task**). Codex's `followup_task` steers an
//! already-running child with a new `InterAgentMessage` rather than
//! spawning a fresh transcript; [`FollowupSubagentTool`] below carries the
//! same "steer, don't respawn" contract through the host app's existing
//! `MessageDispatcher` channel (`send_message`'s own live-dispatch path),
//! since a followup is, at the transport level, exactly a directed message
//! to the child's session id. What it adds over plain `send_message` is
//! the typed `agentPath` addressing from `spawn_subagent::AgentPath` and a
//! `channel = "followup_task"` marker so a live supervisor can distinguish
//! steering messages from ordinary notifications once one is wired.

use crate::context::{MessageDispatch, ToolContext};
use crate::spawn_subagent::AgentPath;
use crate::tool_trait::{Tool, ToolResult};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

/// The `send_message` tool.
pub struct SendMessageTool {
    description: std::sync::OnceLock<String>,
}

impl SendMessageTool {
    /// A fresh tool; its description is composed on first use from the host's names and options.
    pub fn new() -> Self {
        Self {
            description: std::sync::OnceLock::new(),
        }
    }
}

impl Default for SendMessageTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for SendMessageTool {
    fn name(&self) -> &str {
        "send_message"
    }

    fn description(&self) -> &str {
        // Composed on first ask and kept for this tool instance only, so it follows the names and
        // options the host has set by the time the tool is built, not a process-wide first read.
        self.description.get_or_init(|| {
            let drop_dir = if cfg!(feature = "host") && !crate::tool_options::send_message_fixed_dir()
            {
                format!(
                    "${} or ~/{}/messages",
                    rightkit_agent_config::env_name("MESSAGES_DIR"),
                    rightkit_agent_config::state_dir_name()
                )
            } else if cfg!(feature = "host") {
                // The host build with the fixed directory: always the state root's folder.
                "<state root>/messages".to_string()
            } else {
                // The mobile build has no env override, so its description names none.
                format!("~/{}/messages", rightkit_agent_config::state_dir_name())
            };
            format!(
                "Send a message to a specific session or broadcast to all. Writes the message to the messages drop-dir ({drop_dir}) as a JSON file for the daemon to forward. Returns confirmation with the target."
            )
        })
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["message"],
            "properties": {
                "session_id": {
                    "type": "string",
                    "description": "Target session ID. Omit to broadcast to all sessions."
                },
                "message": {
                    "type": "string",
                    "description": "The message text to send."
                },
                "channel": {
                    "type": "string",
                    "description": "Message channel (default: 'notification')."
                }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let message = match args["message"].as_str() {
            Some(m) => m,
            None => return ToolResult::error("send_message: 'message' is required"),
        };
        let session_id = args["session_id"].as_str();
        let channel = args["channel"].as_str().unwrap_or("notification");
        // `schedule` and `followup_task` are the daemon's own channels; a model naming them would
        // slip past the workspace and lineage scope (with `set_send_message_reserved_channels`).
        if crate::tool_options::send_message_reserved_channels()
            && (channel == "schedule" || channel == "followup_task")
        {
            return ToolResult::error(format!("send_message: channel '{channel}' is reserved"));
        }

        if let Some(dispatcher) = &ctx.message_dispatcher {
            let dispatch = MessageDispatch {
                from_session_id: ctx.session_id.clone(),
                target_session_id: session_id.map(|s| s.to_string()),
                channel: channel.to_string(),
                message: message.to_string(),
            };
            return match dispatcher.dispatch(dispatch).await {
                Ok(summary) => ToolResult::ok(format!("Message dispatched: {summary}")),
                Err(e) => ToolResult::error(format!("send_message: live dispatch failed: {e}")),
            };
        }

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);

        // `<prefix>_MESSAGES_DIR` (`rightkit_agent_config::env_name`) relocates the message
        // directory in `host` builds only, and not with `set_send_message_fixed_dir`; the mobile
        // profile always uses the state root.
        let default_dir = || match rightkit_agent_config::state_root() {
            Some(root) => root.join("messages").to_string_lossy().into_owned(),
            None => format!("/tmp/{}/messages", rightkit_agent_config::state_dir_name()),
        };
        #[cfg(feature = "host")]
        let dir = if crate::tool_options::send_message_fixed_dir() {
            default_dir()
        } else {
            std::env::var(rightkit_agent_config::env_name("MESSAGES_DIR"))
                .unwrap_or_else(|_| default_dir())
        };
        #[cfg(not(feature = "host"))]
        let dir = default_dir();

        if let Err(e) = std::fs::create_dir_all(&dir) {
            return ToolResult::error(format!("send_message: failed to create messages dir: {e}"));
        }

        let filename = match session_id {
            Some(sid) => format!("{}/{}-{}.json", dir, ts, sid),
            None => format!("{}/{}-broadcast.json", dir, ts),
        };

        let payload = json!({
            "ts": ts,
            "session_id": session_id,
            "channel": channel,
            "message": message,
        });

        if let Err(e) = std::fs::write(&filename, payload.to_string()) {
            return ToolResult::error(format!("send_message: failed to write message file: {e}"));
        }

        let target = session_id.unwrap_or("all sessions (broadcast)");
        ToolResult::ok(format!("Message sent to: {target}"))
    }
}

/// `followup_task` — steer an already-running subagent with a new message
/// instead of spawning a fresh child. Reuses the live `MessageDispatcher`
/// path `send_message` already has; adds typed `agentPath` addressing and
/// a distinguishable `followup_task` channel.
pub struct FollowupSubagentTool;

#[async_trait::async_trait]
impl Tool for FollowupSubagentTool {
    fn name(&self) -> &str {
        "followup_subagent"
    }

    fn description(&self) -> &str {
        "Steer an already-running subagent with a new instruction instead of spawning a fresh \
         child. Addressed by agent id or `parent/child` agent path; delivered through the same \
         live message channel as send_message."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["agentPath", "message"],
            "properties": {
                "agentPath": {
                    "type": "string",
                    "description": "Agent id or `parent/child` agent path of the subagent to steer."
                },
                "message": {
                    "type": "string",
                    "description": "The follow-up instruction text."
                }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let raw_path = match args.get("agentPath").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolResult::error("followup_subagent: 'agentPath' is required"),
        };
        let message = match args.get("message").and_then(|v| v.as_str()) {
            Some(m) => m,
            None => return ToolResult::error("followup_subagent: 'message' is required"),
        };
        let target = match AgentPath::parse(raw_path) {
            Ok(t) => t,
            Err(e) => return ToolResult::error(format!("followup_subagent: {e}")),
        };

        if let Some(dispatcher) = &ctx.message_dispatcher {
            let dispatch = MessageDispatch {
                from_session_id: ctx.session_id.clone(),
                // Preserve the donor's canonical AgentPath through the host
                // boundary. The daemon resolves parent/child lineage before
                // delivering, so nested follow-ups cannot escape their
                // originating parent subtree.
                target_session_id: Some(target.canonical()),
                channel: "followup_task".to_string(),
                message: message.to_string(),
            };
            return match dispatcher.dispatch(dispatch).await {
                Ok(summary) => ToolResult::ok(format!("Follow-up delivered: {summary}")),
                Err(e) => {
                    ToolResult::error(format!("followup_subagent: live dispatch failed: {e}"))
                }
            };
        }
        ToolResult::error(
            "followup_subagent: no live MessageDispatcher is wired on this ToolContext; a \
             follow-up cannot steer a running child through the filesystem drop-dir fallback \
             (that path only notifies, it cannot resume an in-flight turn)",
        )
    }
}

#[cfg(test)]
mod send_message_tests {
    use super::*;
    use crate::context::{MessageDispatch, MessageDispatcher};
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct RecordingDispatcher {
        sent: Mutex<Vec<MessageDispatch>>,
    }

    impl MessageDispatcher for RecordingDispatcher {
        fn dispatch(
            &self,
            message: MessageDispatch,
        ) -> Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
            self.sent.lock().unwrap().push(message);
            Box::pin(async { Ok("live:s2".to_string()) })
        }
    }

    #[tokio::test]
    async fn send_message_dispatches_to_live_runtime_when_available() {
        let dispatcher = Arc::new(RecordingDispatcher::default());
        let ctx = ToolContext::new(
            "s1",
            std::env::temp_dir(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_message_dispatcher(dispatcher.clone());

        let result = SendMessageTool::new()
            .execute(
                json!({
                    "session_id": "s2",
                    "channel": "handoff",
                    "message": "please review the patch"
                }),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "{}", result.content);
        assert!(result.content.contains("live:s2"));
        let sent = dispatcher.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].from_session_id, "s1");
        assert_eq!(sent[0].target_session_id.as_deref(), Some("s2"));
        assert_eq!(sent[0].channel, "handoff");
        assert_eq!(sent[0].message, "please review the patch");
    }

    #[tokio::test]
    async fn followup_subagent_requires_agent_path_and_message() {
        let ctx = ToolContext::new(
            "s1",
            std::env::temp_dir(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );
        let missing_path = FollowupSubagentTool
            .execute(json!({"message": "keep going"}), &ctx)
            .await;
        assert!(missing_path.is_error);
        assert!(missing_path.content.contains("agentPath"));

        let missing_message = FollowupSubagentTool
            .execute(json!({"agentPath": "child-1"}), &ctx)
            .await;
        assert!(missing_message.is_error);
        assert!(missing_message.content.contains("message"));
    }

    #[tokio::test]
    async fn followup_subagent_steers_via_live_dispatcher_with_typed_channel() {
        let dispatcher = Arc::new(RecordingDispatcher::default());
        let ctx = ToolContext::new(
            "parent-1",
            std::env::temp_dir(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_message_dispatcher(dispatcher.clone());

        let result = FollowupSubagentTool
            .execute(
                json!({"agentPath": "root-agent/child-2", "message": "focus on the regression test"}),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "{}", result.content);
        let sent = dispatcher.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].from_session_id, "parent-1");
        assert_eq!(
            sent[0].target_session_id.as_deref(),
            Some("root-agent/child-2")
        );
        assert_eq!(sent[0].channel, "followup_task");
        assert_eq!(sent[0].message, "focus on the regression test");
    }

    #[tokio::test]
    async fn followup_subagent_without_dispatcher_fails_closed() {
        let ctx = ToolContext::new(
            "parent-1",
            std::env::temp_dir(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );
        let result = FollowupSubagentTool
            .execute(json!({"agentPath": "child-1", "message": "steer"}), &ctx)
            .await;
        assert!(result.is_error);
        assert!(result.content.contains("MessageDispatcher"));
    }
}
