//! `check_in_edit`: the post-edit check of a reply runs before the result of its last
//! file-changing call is recorded, and its verdict is part of that result. The gate after the reply
//! (`post_edit_verify_gate`) then only records the observation and arms the completion re-check.
//!
//! Whatever this path cannot settle is left to that gate, which then behaves as without the switch:
//! an edit by a later call, an edit whose receipt does not bind, a failed last edit.

use super::*;
use std::collections::{HashMap, HashSet};

use crate::verify_fanout::{FanoutReport, ReceiptBinding, VerifiedFinding};
use rightkit_agent_coding_tools::ToolResult;

/// The in-edit check of the reply being dispatched.
pub(in crate::engine) struct EditCheck {
    /// Calls whose result may carry the check: the last file writer of the reply and what follows it.
    eligible: HashSet<String>,
    finished: Option<FinishedCheck>,
}

struct FinishedCheck {
    /// The calls whose edits the check saw.
    covered: HashSet<String>,
    report: FanoutReport,
}

/// An edit that is done while its check runs. A stop drops the dispatch, and the edit must not be lost
/// with it: it is recorded from here.
pub(in crate::engine) struct UnrecordedEdit {
    call: ToolCall,
    pre_span_id: Option<String>,
    result: ToolResult,
}

impl UnrecordedEdit {
    pub(in crate::engine) fn new(
        call: &ToolCall,
        pre_span_id: Option<&str>,
        result: &ToolResult,
    ) -> Self {
        Self {
            call: call.clone(),
            pre_span_id: pre_span_id.map(str::to_string),
            result: result.clone(),
        }
    }
}

fn mutated_calls(results: &HashMap<String, ToolResult>) -> HashSet<String> {
    results
        .iter()
        .filter(|(_, result)| !result.mutations.is_empty())
        .map(|(id, _)| id.clone())
        .collect()
}

/// The last file writer and every call after it; all calls when none is a file writer, as a command
/// can change files too.
fn calls_from_last_writer(calls: &[ToolCall]) -> HashSet<String> {
    let first = calls
        .iter()
        .rposition(|call| crate::approval_effects::writes_files_by_name(&call.name))
        .unwrap_or(0);
    calls[first..].iter().map(|call| call.id.clone()).collect()
}

/// The text of each file before the reply, for the files it changed once. With two changes to one file
/// the results do not say which came first.
fn texts_before(
    workspace_root: &std::path::Path,
    edits: &HashMap<String, ToolResult>,
) -> HashMap<std::path::PathBuf, String> {
    let mut seen: HashMap<std::path::PathBuf, Vec<Option<&String>>> = HashMap::new();
    for mutation in edits.values().flat_map(|result| &result.mutations) {
        seen.entry(workspace_root.join(&mutation.path))
            .or_default()
            .push(mutation.previous_content.as_ref());
    }
    seen.into_iter()
        .filter_map(|(path, texts)| match texts.as_slice() {
            [Some(text)] => Some((path, (*text).clone())),
            _ => None,
        })
        .collect()
}

/// True when line `line` (from 0) of `after` lies before or after everything that differs from `before`.
fn line_is_unchanged(before: &str, after: &str, line: usize) -> bool {
    let before: Vec<&str> = before.lines().collect();
    let after: Vec<&str> = after.lines().collect();
    if line >= after.len() {
        return false;
    }
    let shorter = before.len().min(after.len());
    let head = before
        .iter()
        .zip(&after)
        .take_while(|(old, new)| old == new)
        .count();
    let tail = before
        .iter()
        .rev()
        .zip(after.iter().rev())
        .take(shorter - head)
        .take_while(|(old, new)| old == new)
        .count();
    line < head || line >= after.len() - tail
}

/// Reads each changed file once and says whether a finding sits on a line the edit left alone. A parse
/// error is never marked: a parser reports it far from its cause.
fn on_unchanged_line(
    before: &HashMap<std::path::PathBuf, String>,
    after: &HashMap<std::path::PathBuf, String>,
    finding: &VerifiedFinding,
) -> bool {
    use crate::verify_fanout::FindingCategory;
    if matches!(
        finding.category,
        FindingCategory::Config | FindingCategory::Syntax | FindingCategory::Format
    ) {
        return false;
    }
    let (Some(range), Some(before), Some(after)) = (
        finding.range,
        before.get(&finding.path),
        after.get(&finding.path),
    ) else {
        return false;
    };
    line_is_unchanged(before, after, range.start_line as usize)
}

impl SessionEngine {
    /// Called with a reply's calls before the first one is dispatched.
    pub(in crate::engine) fn begin_edit_check(&mut self, calls: &[ToolCall]) {
        // These hooks run after the reply and may rewrite what it edited (a formatter, for one), so
        // with them only a check after the reply sees the final bytes.
        let rewritten_later = self.hook_bus.as_ref().is_some_and(|bus| {
            ["PostToolBatch", "FileChanged"]
                .iter()
                .any(|event| crate::engine::tool_dispatch::hooks_configured(bus, event, None))
        });
        let applies = self.check_in_edit
            && self.auto_post_edit_diagnostics
            && self.assurance_broker.is_some()
            && !rewritten_later;
        self.edit_check = applies.then(|| EditCheck {
            eligible: calls_from_last_writer(calls),
            finished: None,
        });
    }

    /// Check the reply's edits so far, this one included, and append the verdict to `result`. Does
    /// nothing for a call that is not the one to carry it.
    pub(in crate::engine) async fn check_edit_in_result(
        &mut self,
        call: &ToolCall,
        pre_span_id: Option<&str>,
        result: &mut ToolResult,
        turn_results: &HashMap<String, ToolResult>,
    ) {
        let carries = self
            .edit_check
            .as_ref()
            .is_some_and(|check| check.eligible.contains(&call.id));
        if !carries || result.is_error || result.mutations.is_empty() || self.interrupt_is_pending()
        {
            return;
        }
        // The earlier edits must bind to their receipts. This one gets its receipt when it is
        // recorded, over the text that includes the verdict; the gate after the reply checks that.
        let receipts = self.assurance_mutation_receipts(turn_results);
        if crate::verify_fanout::collect_mutations(
            turn_results,
            ReceiptBinding::Enforced {
                receipts: &receipts,
            },
        )
        .is_fenced()
        {
            return;
        }
        let mut edits: HashMap<String, ToolResult> = turn_results
            .iter()
            .filter(|(_, earlier)| !earlier.mutations.is_empty())
            .map(|(id, earlier)| (id.clone(), earlier.clone()))
            .collect();
        edits.insert(call.id.clone(), result.clone());

        self.unrecorded_edit = Some(UnrecordedEdit::new(call, pre_span_id, result));
        let run = crate::verify_fanout::run_verify_fanout(crate::verify_fanout::FanoutRequest {
            receipt_binding: ReceiptBinding::Unchecked,
            ..self.fan_out_request(&edits, &receipts)
        });
        let report =
            crate::engine::session_controls::unless_stopped(self.interrupt_rx.clone(), run).await;
        self.unrecorded_edit = None;
        let Some(report) = report else {
            // Stopped: the turn's end says which files were not verified.
            return;
        };

        let gaps = crate::engine::engine_loop_dispatch::optional_gap_keys(&report);
        let gaps_known = gaps
            .iter()
            .all(|gap| self.reported_optional_gaps.contains(gap));
        self.reported_optional_gaps.extend(gaps);
        let before = texts_before(&self.workspace_root, &edits);
        let after: HashMap<std::path::PathBuf, String> = before
            .keys()
            .filter(|path| report.findings.iter().any(|finding| finding.path == **path))
            .filter_map(|path| Some((path.clone(), std::fs::read_to_string(path).ok()?)))
            .collect();
        let block =
            crate::verify_fanout::injection::render_check_block(&report, gaps_known, &|finding| {
                on_unchanged_line(&before, &after, finding)
            });
        result.content = format!("{}\n\n{block}", result.content);
        if let Some(check) = self.edit_check.as_mut() {
            check.finished = Some(FinishedCheck {
                covered: mutated_calls(&edits),
                report,
            });
        }
    }

    /// The report of the check already shown in a result, once per reply. `None` when it does not stand
    /// for every edit in `turn_results` or an edit's receipt does not bind; the caller then checks as
    /// it does without the switch.
    pub(in crate::engine) fn take_finished_edit_check(
        &mut self,
        turn_results: &HashMap<String, ToolResult>,
    ) -> Option<FanoutReport> {
        let finished = self.edit_check.take()?.finished?;
        if !mutated_calls(turn_results).is_subset(&finished.covered) {
            return None;
        }
        let receipts = self.assurance_mutation_receipts(turn_results);
        let fenced = crate::verify_fanout::collect_mutations(
            turn_results,
            ReceiptBinding::Enforced {
                receipts: &receipts,
            },
        )
        .is_fenced();
        (!fenced).then_some(finished.report)
    }

    /// Record an edit whose check a stop cut short, as the finished edit it is.
    pub(in crate::engine) fn record_unrecorded_edit(
        &mut self,
        sid: &str,
        turn_results: &mut HashMap<String, ToolResult>,
    ) {
        if let Some(edit) = self.unrecorded_edit.take() {
            self.record_single_tool_result(
                sid,
                &edit.call,
                edit.pre_span_id.as_deref(),
                edit.result,
                turn_results,
            );
        }
    }

    /// The `post_edit_verification` observation of one fan-out after a reply.
    pub(in crate::engine) fn emit_fanout_observation(
        &mut self,
        report: &FanoutReport,
        iteration: usize,
        sid: &str,
        in_edit: bool,
    ) {
        let file_count = report.mutated_paths.len();
        let finding_count = report.findings.len();
        let required_gap = crate::verify_fanout::has_required_gap(report);
        let mut fields = crate::verify_fanout::observation_fields(report);
        fields.insert("iteration".into(), iteration.to_string());
        if in_edit {
            fields.insert("shownIn".into(), "tool_result".into());
        }
        self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
            session_id: sid.to_string(),
            seq,
            created_at: now_iso(),
            observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                id: format!("pvf-{iteration}"),
                kind: "post_edit_verification".into(),
                subject: sid.to_string(),
                summary: format!(
                    "verification fan-out reported {finding_count} finding(s) for {file_count} edited file(s); required gap: {required_gap}"
                ),
                fields,
                created_at: now_iso(),
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calls(names: &[&str]) -> Vec<ToolCall> {
        names
            .iter()
            .enumerate()
            .map(|(index, name)| ToolCall {
                extra_content: None,
                id: index.to_string(),
                name: (*name).into(),
                arguments_json: "{}".into(),
            })
            .collect()
    }

    fn eligible(names: &[&str]) -> Vec<String> {
        let mut ids: Vec<String> = calls_from_last_writer(&calls(names)).into_iter().collect();
        ids.sort();
        ids
    }

    #[test]
    fn the_last_writer_and_what_follows_it_may_carry_the_check() {
        assert_eq!(eligible(&["edit_file", "write_file", "shell"]), ["1", "2"]);
        assert_eq!(eligible(&["shell", "read_file"]), ["0", "1"]);
        assert!(eligible(&[]).is_empty());
    }

    #[test]
    fn only_lines_outside_the_edit_count_as_unchanged() {
        let (before, after) = ("a\nb\nc\nd", "a\nB\nB2\nc\nd");
        let unchanged: Vec<bool> = (0..6)
            .map(|line| line_is_unchanged(before, after, line))
            .collect();
        assert_eq!(unchanged, [true, false, false, true, true, false]);
        // A repeated line is not counted from both ends.
        assert!(!line_is_unchanged("x\nx", "x\ny\nx\nx", 1));
        assert!(!line_is_unchanged("", "new", 0));
    }

    #[test]
    fn a_file_changed_twice_has_no_known_earlier_text() {
        let edit = |path: &str, before: &str| {
            let mut result = ToolResult::ok("");
            result
                .mutations
                .push(rightkit_agent_coding_tools::WorkspaceMutation {
                    path: path.into(),
                    kind: rightkit_agent_coding_tools::WorkspaceMutationKind::Modified,
                    previous_content: Some(before.into()),
                });
            result
        };
        let root = std::path::Path::new("/w");
        let edits = HashMap::from([
            ("1".to_string(), edit("a.rs", "one")),
            ("2".to_string(), edit("/w/a.rs", "two")),
            ("3".to_string(), edit("b.rs", "three")),
        ]);
        let before = texts_before(root, &edits);
        assert_eq!(
            before,
            HashMap::from([(root.join("b.rs"), "three".to_string())])
        );
    }
}
