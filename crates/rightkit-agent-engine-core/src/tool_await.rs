//! CR3 #57 item 6: supervise non-provider awaits with the turn budget.
//!
//! Provider calls have their own deadlines. The awaits that remain (MCP calls,
//! membrane CLI tools, network-bound tools) previously had no turn-level bound,
//! so a wedged peer could hold a turn in `running` forever. The deadline is
//! derived from the session's configured turn budget (`max_iterations`) using
//! the same 45s-per-turn scale and 60..=900s clamp as the CLI subagent timeout,
//! and expiry yields a typed [`NonProviderAwaitTimeout`] surfaced as an error
//! tool result (never a silent success).

use std::future::Future;
use std::time::Duration;

pub(crate) const SECONDS_PER_BUDGET_TURN: u64 = 45;
pub(crate) const MIN_AWAIT_SECONDS: u64 = 60;
pub(crate) const MAX_AWAIT_SECONDS: u64 = 900;
/// Stable machine-readable prefix of the timeout tool result.
pub const TIMEOUT_CODE: &str = "non_provider_await_timeout";

/// Typed timeout for a supervised non-provider await.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NonProviderAwaitTimeout {
    pub tool: String,
    pub seconds: u64,
}

impl std::fmt::Display for NonProviderAwaitTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{TIMEOUT_CODE}: tool `{}` did not finish within the {}s turn-budget deadline and was cancelled",
            self.tool, self.seconds
        )
    }
}

impl std::error::Error for NonProviderAwaitTimeout {}

/// Deadline for one non-provider await, scaled from the turn budget.
pub(crate) fn non_provider_await_deadline(max_iterations: usize) -> Duration {
    let seconds = (max_iterations as u64)
        .saturating_mul(SECONDS_PER_BUDGET_TURN)
        .clamp(MIN_AWAIT_SECONDS, MAX_AWAIT_SECONDS);
    Duration::from_secs(seconds)
}

/// The configured deadline (`[turn] tool-timeout-secs`) when set, else the derived one.
pub(crate) fn await_deadline(configured_secs: Option<u64>, max_iterations: usize) -> Duration {
    match configured_secs.filter(|secs| *secs > 0) {
        Some(secs) => Duration::from_secs(secs),
        None => non_provider_await_deadline(max_iterations),
    }
}

/// Tools whose await is on a non-provider peer and has no deadline of its own.
/// Interactive waits (questions, approvals), subagent waits, sleeps, and shell
/// or process tools (which carry their own timeouts) are deliberately excluded. `mcp_auth`, which
/// waits on a person finishing a sign-in, is supervised unless the host sets
/// `mcp_auth_unsupervised`.
pub(crate) fn is_supervised_tool(name: &str) -> bool {
    name.starts_with("mcp__")
        || (name == "mcp_auth" && !crate::host_options::mcp_auth_unsupervised())
        || matches!(
            name,
            "mcp_call"
                | "read_mcp_resource"
                | "list_mcp_resources"
                | "list_mcp_tools"
                | "browser_fetch"
                | "recursive_fetch"
                | "web_search"
                | "github"
                | "cloudflare"
                | "flyio"
                | "image_generate"
        )
}

/// Await `fut`, bounded by `deadline` when `tool` is a supervised tool.
pub(crate) async fn supervise_tool_await<F>(
    tool: &str,
    deadline: Duration,
    fut: F,
) -> rightkit_agent_coding_tools::ToolResult
where
    F: Future<Output = rightkit_agent_coding_tools::ToolResult>,
{
    if !is_supervised_tool(tool) {
        return fut.await;
    }
    match tokio::time::timeout(deadline, fut).await {
        Ok(result) => result,
        Err(_) => {
            let timeout = NonProviderAwaitTimeout {
                tool: tool.to_string(),
                seconds: deadline.as_secs(),
            };
            tracing::warn!(
                tool,
                seconds = timeout.seconds,
                "non-provider await timed out"
            );
            rightkit_agent_coding_tools::ToolResult::error(timeout.to_string())
        }
    }
}

/// One tool call under a `tool` span (target `rightkit_tool`) carrying the session id, the tool
/// name and the call id, with an event when it starts and when it ends. No argument or output is
/// ever a field.
pub(crate) async fn traced_tool_call<F, T>(session_id: &str, call_id: &str, tool: &str, fut: F) -> T
where
    F: Future<Output = T>,
{
    use tracing::Instrument as _;
    let span = tracing::info_span!(target: "rightkit_tool", "tool", session_id = %session_id, tool = %tool, call_id = %call_id);
    async {
        tracing::info!(target: "rightkit_tool", "tool call started");
        let started = std::time::Instant::now();
        let out = fut.await;
        tracing::info!(target: "rightkit_tool", elapsed_ms = started.elapsed().as_millis() as u64, "tool call finished");
        out
    }
    .instrument(span)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_scales_with_turn_budget_and_is_clamped() {
        assert_eq!(non_provider_await_deadline(1), Duration::from_secs(60));
        assert_eq!(non_provider_await_deadline(16), Duration::from_secs(720));
        assert_eq!(
            non_provider_await_deadline(10_000),
            Duration::from_secs(900)
        );
    }

    #[test]
    fn only_non_provider_peers_are_supervised() {
        assert!(is_supervised_tool("mcp__membrane__pull"));
        assert!(is_supervised_tool("mcp_call"));
        assert!(!is_supervised_tool("exec"));
        assert!(!is_supervised_tool("ask_user"));
        assert!(!is_supervised_tool("wait_for_subagents"));
    }

    #[tokio::test]
    async fn hung_mcp_await_returns_typed_timeout() {
        let result = supervise_tool_await(
            "mcp__membrane__pull",
            Duration::from_millis(50),
            std::future::pending::<rightkit_agent_coding_tools::ToolResult>(),
        )
        .await;
        assert!(result.is_error);
        assert!(
            result.content.starts_with(TIMEOUT_CODE),
            "{}",
            result.content
        );
        assert!(result.content.contains("mcp__membrane__pull"));
    }

    #[tokio::test]
    async fn unsupervised_tool_is_not_bounded() {
        let slow = async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            rightkit_agent_coding_tools::ToolResult::ok("done")
        };
        let result = supervise_tool_await("exec", Duration::from_millis(50), slow).await;
        assert!(!result.is_error);
    }

    #[tokio::test]
    async fn supervised_tool_finishing_in_time_passes_through() {
        let quick = async { rightkit_agent_coding_tools::ToolResult::ok("ok") };
        let result = supervise_tool_await("mcp_call", Duration::from_millis(50), quick).await;
        assert_eq!(result.content, "ok");
    }
}
