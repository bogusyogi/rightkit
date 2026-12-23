//! Post-turn loop-safety gate.
//!
//! This module is deliberately pure. It does not run hooks, diagnostics, or
//! LLMs; it only turns existing outcomes into engine-loop decisions.

use rightkit_agent_engine_protocol::ToolCall;
use rightkit_hooks::agent_hooks::HookOutcome;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostTurnGateDecision {
    Proceed,
    Reenter { instruction: String, reason: String },
    ForceFinish { warning: String },
}

/// True if `tool_call` is for a tool whose successful execution reports
/// workspace mutations. Stale name-match is acceptable here because the
/// engine is going to apply the post-edit guard to whatever mutations the
/// tool returns; the name matches the four write-class tools we ship.
fn is_legacy_edit_tool_name(name: &str) -> bool {
    matches!(
        name,
        "edit_file" | "write_file" | "multi_edit" | "apply_patch"
    )
}

/// Decide whether a turn's mutation-bearing tool calls left any "unbacked
/// mutation" — a WriteFile-class success whose mutations list is empty.
/// Returns the offending tool call ID, if any. Read-only turns can never
/// produce an unbacked mutation by construction.
pub fn detect_unbacked_mutations(
    tool_calls: &[ToolCall],
    tool_results: &std::collections::HashMap<String, rightkit_agent_coding_tools::ToolResult>,
) -> Vec<String> {
    let mut offenders = Vec::new();
    for call in tool_calls {
        if !is_legacy_edit_tool_name(&call.name) {
            continue;
        }
        let Some(result) = tool_results.get(&call.id) else {
            continue;
        };
        if result.is_error {
            continue;
        }
        if result.mutations.is_empty() {
            offenders.push(call.id.clone());
        }
    }
    offenders
}

#[derive(Debug, Clone)]
pub struct PostTurnGateState {
    consecutive_stop_blocks: usize,
    max_consecutive_stop_blocks: usize,
    /// Completion-gate (assurance broker / Sentinel) refusals this turn.
    completion_repairs: usize,
}

impl Default for PostTurnGateState {
    fn default() -> Self {
        Self {
            consecutive_stop_blocks: 0,
            max_consecutive_stop_blocks: Self::MAX_CONSECUTIVE_STOP_BLOCKS,
            completion_repairs: 0,
        }
    }
}

/// Largest hook or verification text the gate puts into the transcript. Stop
/// hook output is bounded only by the hook's 256 KiB capture, and the
/// re-entry instruction is kept as the latest user message through every
/// compaction (audit M9), so it takes the same 4000-byte bound as a tool
/// result preview.
pub(crate) const MAX_GATE_TEXT_BYTES: usize = 4000;

/// `text` cut to [`MAX_GATE_TEXT_BYTES`] at a character boundary, with the
/// original size named when anything was dropped.
pub(crate) fn bound_gate_text(text: &str) -> String {
    bound_text(text, MAX_GATE_TEXT_BYTES)
}

pub(crate) fn bound_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}... [truncated, {} bytes total]",
        &text[..end],
        text.len()
    )
}

impl PostTurnGateState {
    pub const MAX_CONSECUTIVE_STOP_BLOCKS: usize = 8;
    /// Same bound as the Stop gate: an unreachable Sentinel or a poisoned
    /// broker refuses every final answer, so re-entry must not be unbounded.
    pub const MAX_COMPLETION_REPAIRS: usize = 8;

    pub fn consecutive_stop_blocks(&self) -> usize {
        self.consecutive_stop_blocks
    }

    /// Decide what to do after the engine has aggregated one turn's
    /// mutations AND the post-edit diagnostics failed closed. Returns
    /// `ForceFinish` if the mutation list includes a successful tool whose
    /// mutations is empty AND the unbacked contract would otherwise let a
    /// clean response slip out.
    pub fn after_unbacked_mutations(
        &mut self,
        offenders: &[String],
        touched_paths: &[std::path::PathBuf],
    ) -> PostTurnGateDecision {
        if offenders.is_empty() {
            return PostTurnGateDecision::Proceed;
        }
        let path_summary = touched_paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        PostTurnGateDecision::Reenter {
            instruction: format!(
                "[unbacked mutation block] tool call{} {} returned success but reported no workspace mutation. The post-edit guard cannot verify what landed on disk; re-run the edit (or restate the affected files explicitly) before continuing. Touched paths observed this turn: {}",
                if offenders.len() == 1 { "" } else { "s" },
                offenders.join(", "),
                if path_summary.is_empty() { "<none>".to_string() } else { path_summary }
            ),
            reason: "unbacked_mutation".into(),
        }
    }

    /// A completion gate refused the final answer with `repair`. Re-enter with
    /// it until the per-turn cap, then finish with an explicit warning.
    pub fn after_completion_repair(&mut self, repair: String) -> PostTurnGateDecision {
        self.completion_repairs += 1;
        if self.completion_repairs > Self::MAX_COMPLETION_REPAIRS {
            return PostTurnGateDecision::ForceFinish {
                warning: format!(
                    "[Loop-safety gate override: the completion gate refused the final answer {} times. Finishing without signoff so the agent cannot loop forever. Last refusal: {}]",
                    self.completion_repairs,
                    bound_gate_text(&repair)
                ),
            };
        }
        PostTurnGateDecision::Reenter {
            instruction: repair,
            reason: "completion_gate_repair".into(),
        }
    }

    pub fn after_blocking_stop(&mut self, outcome: HookOutcome) -> PostTurnGateDecision {
        match outcome {
            HookOutcome::Proceed => {
                self.consecutive_stop_blocks = 0;
                PostTurnGateDecision::Proceed
            }
            HookOutcome::Error(msg) => {
                let msg = bound_gate_text(&msg);
                self.consecutive_stop_blocks = 0;
                PostTurnGateDecision::ForceFinish {
                    warning: format!(
                        "[Loop-safety gate warning: blocking Stop hook errored; proceeding so hook failures do not wedge the run. Error: {msg}]"
                    ),
                }
            }
            HookOutcome::Deny(msg) => {
                let msg = bound_gate_text(&msg);
                self.consecutive_stop_blocks += 1;
                if self.consecutive_stop_blocks >= self.max_consecutive_stop_blocks {
                    PostTurnGateDecision::ForceFinish {
                        warning: format!(
                            "[Loop-safety gate override: blocking Stop hook denied completion {} consecutive times. Proceeding with a graceful stop so the agent cannot loop forever. Last denial: {msg}]",
                            self.max_consecutive_stop_blocks
                        ),
                    }
                } else {
                    PostTurnGateDecision::Reenter {
                        instruction: format!(
                            "[Stop gate blocked completion] {msg}\n\nAddress the blocker with a different, minimal next step. Do not repeat the same action. If it cannot be addressed, explain why and stop."
                        ),
                        reason: "blocking_stop_hook".into(),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_coding_tools::WorkspaceMutation;
    use rightkit_agent_engine_protocol::ToolCall;
    use std::collections::HashMap;
    use std::path::PathBuf;

    #[test]
    fn stop_deny_reenters_until_cap_then_force_finishes() {
        let mut gate = PostTurnGateState::default();
        let mut last = PostTurnGateDecision::Proceed;

        for _ in 0..PostTurnGateState::MAX_CONSECUTIVE_STOP_BLOCKS {
            last = gate.after_blocking_stop(HookOutcome::Deny("still unsafe".into()));
        }

        assert_eq!(
            last,
            PostTurnGateDecision::ForceFinish {
                warning: "[Loop-safety gate override: blocking Stop hook denied completion 8 consecutive times. Proceeding with a graceful stop so the agent cannot loop forever. Last denial: still unsafe]".into()
            }
        );
    }

    #[test]
    fn stop_proceed_resets_consecutive_blocks() {
        let mut gate = PostTurnGateState::default();
        assert!(matches!(
            gate.after_blocking_stop(HookOutcome::Deny("blocked".into())),
            PostTurnGateDecision::Reenter { .. }
        ));
        assert_eq!(gate.consecutive_stop_blocks(), 1);

        assert_eq!(
            gate.after_blocking_stop(HookOutcome::Proceed),
            PostTurnGateDecision::Proceed
        );
        assert_eq!(gate.consecutive_stop_blocks(), 0);
    }

    fn call(id: &str, name: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: name.into(),
            arguments_json: "{}".into(),
        }
    }

    fn result_with_mutations(path: &str) -> rightkit_agent_coding_tools::ToolResult {
        rightkit_agent_coding_tools::ToolResult::ok("ok").with_mutations(vec![WorkspaceMutation {
            path: PathBuf::from(path),
            kind: rightkit_agent_coding_tools::WorkspaceMutationKind::Modified,
            previous_content: Some("before".to_string()),
        }])
    }

    /// The core unbacked-mutation test: a WriteFile-class success with an
    /// empty `mutations` list is the contract violation that blocks completion.
    /// The detector is the single source of truth for the rule.
    #[test]
    fn detect_unbacked_mutations_flags_success_without_mutations() {
        let calls = vec![call("a", "write_file"), call("b", "edit_file")];
        let mut results: HashMap<String, rightkit_agent_coding_tools::ToolResult> = HashMap::new();
        // 'a' is a violation: success but no mutations.
        results.insert(
            "a".to_string(),
            rightkit_agent_coding_tools::ToolResult::ok("ok"),
        );
        // 'b' is fine.
        results.insert("b".to_string(), result_with_mutations("b.txt"));

        let offenders = detect_unbacked_mutations(&calls, &results);
        assert_eq!(offenders, vec!["a".to_string()]);
    }

    #[test]
    fn detect_unbacked_mutations_ignores_read_only_and_failed_calls() {
        let calls = vec![call("a", "read_file"), call("b", "edit_file")];
        let mut results: HashMap<String, rightkit_agent_coding_tools::ToolResult> = HashMap::new();
        results.insert(
            "a".to_string(),
            rightkit_agent_coding_tools::ToolResult::ok("ok"),
        );
        // 'b' failed — it is not "unbacked", it is just an error.
        results.insert(
            "b".to_string(),
            rightkit_agent_coding_tools::ToolResult::error("boom"),
        );
        let offenders = detect_unbacked_mutations(&calls, &results);
        assert!(offenders.is_empty(), "{:?}", offenders);
    }

    #[test]
    fn gate_blocks_on_unbacked_mutations_with_concrete_paths() {
        let mut gate = PostTurnGateState::default();
        let decision = gate.after_unbacked_mutations(
            &["a".to_string()],
            &[PathBuf::from("foo.txt"), PathBuf::from("bar.txt")],
        );
        match decision {
            PostTurnGateDecision::Reenter {
                instruction,
                reason,
            } => {
                assert_eq!(reason, "unbacked_mutation");
                assert!(instruction.contains("a"));
                assert!(instruction.contains("foo.txt"));
                assert!(instruction.contains("bar.txt"));
            }
            other => panic!("expected Reenter, got {other:?}"),
        }
    }

    #[test]
    fn gate_proceeds_when_no_unbacked_mutations() {
        let mut gate = PostTurnGateState::default();
        let decision = gate.after_unbacked_mutations(&[], &[]);
        assert_eq!(decision, PostTurnGateDecision::Proceed);
    }

    #[test]
    fn is_legacy_edit_tool_name_recognizes_known_names() {
        assert!(is_legacy_edit_tool_name("write_file"));
        assert!(is_legacy_edit_tool_name("edit_file"));
        assert!(is_legacy_edit_tool_name("multi_edit"));
        assert!(is_legacy_edit_tool_name("apply_patch"));
        assert!(!is_legacy_edit_tool_name("read_file"));
    }
}
