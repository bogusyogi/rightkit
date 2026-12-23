use super::*;

pub(in crate::engine) enum ToolDispatchOutcome {
    Proceed,
    Continue,
    Finished(String),
}

impl SessionEngine {
    /// Host mutation receipts for the fan-out's FM-179 binding leg.
    pub(in crate::engine) fn assurance_mutation_receipts(
        &self,
    ) -> std::collections::HashMap<String, crate::assurance_broker::ToolReceipt> {
        self.assurance_broker
            .as_ref()
            .and_then(|broker| {
                broker.lock().ok().map(|broker| {
                    broker
                        .receipts()
                        .map(|receipt| (receipt.tool_call_id.clone(), receipt.clone()))
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    /// The shared post-edit verification fan-out gate (Block 2). Runs the
    /// bounded fan-out, emits the typed orchestration observation (verifier
    /// status, requirement, covered paths, reasons — zero findings never
    /// reads as fully verified), then applies the requirement-aware
    /// decision: actionable findings and required gaps reenter; a required
    /// gap also arms `pending_verify` so attempted completion re-verifies
    /// the latest bytes; an optional-only gap is reported to the transcript
    /// and observation but neither finishes nor reenters the turn.
    async fn post_edit_verify_gate(
        &mut self,
        turn_results: &std::collections::HashMap<String, rightkit_agent_coding_tools::ToolResult>,
        iteration: usize,
        sid: &str,
        pending_verify: &mut crate::verify_fanout::PendingVerification,
    ) -> Option<ToolDispatchOutcome> {
        if !self.auto_post_edit_diagnostics {
            return None;
        }
        let receipts = self.assurance_mutation_receipts();
        let report = crate::verify_fanout::run_verify_fanout(crate::verify_fanout::FanoutRequest {
            session_id: &self.session_id,
            workspace_root: &self.workspace_root,
            permission_mode: self.permission_mode,
            workspace_trust: self.workspace_trust,
            turn_results,
            receipt_binding: crate::verify_fanout::ReceiptBinding::Enforced {
                receipts: &receipts,
            },
            command_verifiers: crate::verify_fanout::default_command_verifiers(
                &self.workspace_root,
            ),
            budgets: crate::verify_fanout::VerifyBudgets::default(),
        })
        .await;
        if report.mutated_paths.is_empty() && !report.is_fenced() {
            return None;
        }
        let file_count = report.mutated_paths.len();
        let finding_count = report.findings.len();
        let required_gap = crate::verify_fanout::has_required_gap(&report);
        let mut fields = crate::verify_fanout::observation_fields(&report);
        fields.insert("iteration".into(), iteration.to_string());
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
        match crate::verify_fanout::post_dispatch_action(&report) {
            crate::verify_fanout::PostDispatchAction::Proceed => None,
            crate::verify_fanout::PostDispatchAction::ReportOnly(instruction) => {
                // Optional verifiers produced no verdict (and/or warnings
                // only). The note lands in the transcript so the model reads
                // it on the next request, but the turn proceeds — a missing
                // optional language server must neither force-finish nor
                // endlessly reenter.
                //
                // The same unavailable verifier (e.g. no language server in this host) would
                // otherwise add a note after every edit, each carried in every later request
                // (576 notes on the 2026-11-06/07 run). Tell the model once per verifier and
                // reason; the observation above still records every run.
                let keys = optional_gap_keys(&report);
                if !keys.is_empty()
                    && keys
                        .iter()
                        .all(|key| self.reported_optional_gaps.contains(key))
                {
                    return None;
                }
                self.reported_optional_gaps.extend(keys);
                self.transcript.push_nudge(instruction.clone());
                self.emit(|seq| ProtocolEvent::HumanSteeringInjected {
                    session_id: sid.to_string(),
                    seq,
                    created_at: now_iso(),
                    injected_by: crate::verify_fanout::injection::FOLLOWUP_SOURCE.into(),
                    content_preview: instruction.chars().take(80).collect(),
                    text: Some(crate::engine::engine_loop::bound_interjection_text(
                        &instruction,
                    )),
                });
                None
            }
            crate::verify_fanout::PostDispatchAction::Reenter {
                instruction,
                required_gap,
            } => {
                if required_gap || !crate::verify_fanout::actionable_findings(&report).is_empty() {
                    pending_verify.arm(
                        turn_results,
                        crate::verify_fanout::required_gap_lines(&report),
                    );
                }
                self.transcript.push_nudge(instruction.clone());
                self.emit(|seq| ProtocolEvent::HumanSteeringInjected {
                    session_id: sid.to_string(),
                    seq,
                    created_at: now_iso(),
                    injected_by: crate::verify_fanout::injection::FOLLOWUP_SOURCE.into(),
                    content_preview: instruction.chars().take(80).collect(),
                    text: Some(crate::engine::engine_loop::bound_interjection_text(
                        &instruction,
                    )),
                });
                Some(ToolDispatchOutcome::Continue)
            }
        }
    }

    /// Dispatch one call emitted by a live response after the stream reaches
    /// its terminal event and the EFF-009 completeness gate admits it. All
    /// calls, including read-only calls, use this governed serial path so no
    /// approval, ToolCallStarted, or effect can precede complete generation.
    pub(in crate::engine) async fn dispatch_streaming_tool_call(
        &mut self,
        call: &ToolCall,
        turn_results: &mut std::collections::HashMap<
            String,
            rightkit_agent_coding_tools::ToolResult,
        >,
    ) {
        self.dispatch_tool_call(call, turn_results).await;
    }

    pub(in crate::engine) fn streaming_tool_is_concurrent_safe(&self, call: &ToolCall) -> bool {
        let schema = self.tools.get(&call.name).map(|tool| tool.input_schema());
        let (args, parse_error) = crate::tool_dispatch_plumbing::parse_tool_arguments_attributed(
            &call.arguments_json,
            schema.as_ref(),
            Some(&call.name),
            self.repair_attribution.as_ref(),
        );
        if parse_error.is_some() {
            return false;
        }
        let mut canonical_call = call.clone();
        canonical_call.arguments_json = args.to_string();
        self.can_dispatch_readonly_fast(&&canonical_call)
    }

    pub(in crate::engine) async fn dispatch_response_tools_and_post_checks(
        &mut self,
        response: &mut crate::llm::LlmResponse,
        iteration: usize,
        sid: &str,
        post_turn_gate: &mut crate::post_turn_gate::PostTurnGateState,
        pending_verify: &mut crate::verify_fanout::PendingVerification,
    ) -> ToolDispatchOutcome {
        // Plan approval can change mode while an earlier tool is awaiting
        // operator input. Apply that live authority before the next batch.
        self.refresh_permission_mode();

        // Accumulator for every tool result produced by this turn. The post-
        // edit guard, the typed unbacked-mutation detector, and the renderer
        // all read from this single map instead of re-parsing call arguments.
        // Read-only turns may build this map cheaply; they never trigger the
        // guard, but they still flow through the same type so the dispatcher
        // has one code path.
        let mut turn_results: std::collections::HashMap<
            String,
            rightkit_agent_coding_tools::ToolResult,
        > = std::collections::HashMap::new();

        // Sessions rule 32: count identical calls in a row. The fourth is an
        // Ask with reason `repeated_call`, raised by the permission path
        // (`resolve_single_tool_permission`) when the call is dispatched; the
        // call stays in the batch so the Ask, not a silent drop, decides it.
        for call in response.tool_calls.iter() {
            if self.stall_guardrail.record_call(call).is_ask() {
                self.repeated_call_ids.insert(call.id.clone());
            }
        }

        // Fold the ORIGINAL call sequence into consecutive runs (Book A §5a:
        // "a batch of safe reads together, an unsafe call alone" — consecutive
        // runs of the model's own order, never a global re-sort by category).
        // A prior version partitioned the whole turn into read_calls/mut_calls
        // globally and ran all reads before all writes, which silently
        // reordered a turn like [write A, read B, write C] into
        // [read B], [write A, write C] — a verify-after-edit pattern (write,
        // then read back in the same turn) would read pre-write state with no
        // error. Runs now execute strictly in the order they occur in
        // `response.tool_calls`; only calls *within* one run may overlap.
        enum ToolRun<'a> {
            /// A maximal consecutive run of concurrency-safe (read-only)
            /// calls — dispatched as one bounded concurrent batch.
            Read(Vec<&'a ToolCall>),
            /// A maximal consecutive run of calls that are not concurrency-
            /// safe by themselves. Still checked for a leading pairwise-
            /// disjoint-write prefix (`parallel_write_prefix`); the remainder
            /// runs strictly sequentially.
            Other(Vec<&'a ToolCall>),
        }

        let mut runs: Vec<ToolRun> = Vec::new();
        for call in response.tool_calls.iter() {
            // `can_dispatch_readonly_fast` must never panic here — an
            // unclassifiable call has to fall closed to serial, not abort the
            // whole turn (mirrors claude-code's isConcurrencySafe try/catch ->
            // false). It only reads self.tools/self.assurance_broker/
            // self.permission_verdict_for and returns a bool, no unwraps on
            // caller-controlled data, so it cannot panic on a malformed call.
            let safe = self.can_dispatch_readonly_fast(&call);
            match runs.last_mut() {
                Some(ToolRun::Read(run)) if safe => run.push(call),
                Some(ToolRun::Other(run)) if !safe => run.push(call),
                _ => {
                    if safe {
                        runs.push(ToolRun::Read(vec![call]));
                    } else {
                        runs.push(ToolRun::Other(vec![call]));
                    }
                }
            }
        }

        let mut started_calls = 0usize;
        'runs: for run in runs {
            // A steer or cancel that arrived while earlier calls ran is read before the next call
            // starts: the rest are recorded as not run and the next iteration applies it.
            if started_calls > 0 && self.steer_is_pending() {
                let unfinished: Vec<ToolCall> = response
                    .tool_calls
                    .iter()
                    .filter(|call| !turn_results.contains_key(&call.id))
                    .cloned()
                    .collect();
                self.record_undispatched_streaming_calls(
                    sid,
                    unfinished,
                    "a new instruction from the user arrived before it started",
                    &mut turn_results,
                );
                break 'runs;
            }
            match run {
                ToolRun::Read(calls) => {
                    // Bounded (default 10, `<PREFIX>_MAX_CONCURRENT_TOOL_CALLS`)
                    // so an unusually large read-only run cannot fan out an
                    // unbounded number of concurrent tool executions at once.
                    started_calls += calls.len();
                    self.dispatch_concurrent_batch_bounded(&calls, &mut turn_results)
                        .await;
                }
                ToolRun::Other(calls) => {
                    // CR-07 (Invariant X): a mutating tool never executes
                    // concurrently with another tool. Path-prefix
                    // disjointness (the former `parallel_write_prefix`
                    // leading-batch optimization) is NOT a sufficient
                    // transaction boundary — symlinks, case-folding,
                    // generated files, repo hooks, shared indexes,
                    // process-global state, and multi-file invariants can
                    // still overlap even when the raw paths look disjoint.
                    // Every call in a non-concurrency-safe run therefore
                    // executes strictly sequentially, one at a time, with no
                    // batch fan-out. Concurrency is permitted ONLY for the
                    // `ToolRun::Read` case above, whose calls are already
                    // gated as side-effect-free and idempotent by
                    // `can_dispatch_readonly_fast`.
                    for call in &calls {
                        if started_calls > 0 && self.steer_is_pending() {
                            let unfinished: Vec<ToolCall> = response
                                .tool_calls
                                .iter()
                                .filter(|call| !turn_results.contains_key(&call.id))
                                .cloned()
                                .collect();
                            self.record_undispatched_streaming_calls(
                                sid,
                                unfinished,
                                "a new instruction from the user arrived before it started",
                                &mut turn_results,
                            );
                            break 'runs;
                        }
                        started_calls += 1;
                        self.dispatch_tool_call(call, &mut turn_results).await;
                    }
                }
            }
        }

        for call in &response.tool_calls {
            if let Some(result) = turn_results.get(&call.id) {
                self.stall_guardrail.observe_result(call, &result.content);
            }
        }
        // One model reply's tool calls have all finished: tell `PostToolBatch` hooks.
        self.run_lifecycle_hooks(
            "PostToolBatch",
            &[(
                "RIGHTKIT_HOOK_TOOL_COUNT",
                response.tool_calls.len().to_string(),
            )],
        )
        .await;
        self.run_file_changed_hooks(&turn_results).await;

        // ─── Block 1: typed unbacked-mutation guard ────────────────────────
        // A WriteFile-class success with an empty `mutations` list is a
        // contract violation: the tool claims to have edited something but the
        // engine cannot see what landed. Read-only turns never produce an
        // unbacked mutation (their capability class is filtered out before the
        // detector sees them) so this branch stays free of edit-check work.
        let unbacked =
            crate::post_turn_gate::detect_unbacked_mutations(&response.tool_calls, &turn_results);
        if !unbacked.is_empty() {
            let mut touched_paths: Vec<std::path::PathBuf> = Vec::new();
            for result in turn_results.values() {
                for m in &result.mutations {
                    touched_paths.push(m.path.clone());
                }
            }
            touched_paths.sort();
            touched_paths.dedup();
            match post_turn_gate.after_unbacked_mutations(&unbacked, &touched_paths) {
                crate::post_turn_gate::PostTurnGateDecision::Reenter {
                    instruction,
                    reason,
                } => {
                    // #374: this text lists every call id and touched path, so it is bounded
                    // like every other gate text before it joins the transcript.
                    let instruction = crate::tool_result_store::bound_gate_text(
                        &mut self.tool_results,
                        &instruction,
                    );
                    self.transcript.push_nudge(instruction.clone());
                    self.emit(|seq| ProtocolEvent::HumanSteeringInjected {
                        session_id: sid.to_string(),
                        seq,
                        created_at: now_iso(),
                        injected_by: reason,
                        content_preview: instruction.chars().take(80).collect(),
                        text: Some(crate::engine::engine_loop::bound_interjection_text(
                            &instruction,
                        )),
                    });
                    // The batch's real edits still need the fan-out (audit
                    // MEDIUM-4): it arms `pending_verify` for them, and the turn
                    // re-enters either way, so its outcome adds nothing here.
                    let verified = self
                        .post_edit_verify_gate(&turn_results, iteration, sid, pending_verify)
                        .await;
                    return verified.unwrap_or(ToolDispatchOutcome::Continue);
                }
                crate::post_turn_gate::PostTurnGateDecision::ForceFinish { warning } => {
                    self.transcript.push_nudge(warning.clone());
                    return ToolDispatchOutcome::Finished(warning);
                }
                crate::post_turn_gate::PostTurnGateDecision::Proceed => {}
            }
        }

        // ─── Block 2: bounded post-edit verification fan-out ───────────────
        // Change detection reads typed mutation results, then applicable
        // verifiers fan out under bounded budgets. The rendered follow-up is
        // injected before completion so actionable findings re-enter the
        // turn; a required verification gap arms pending verification so
        // completion re-verifies the latest bytes, while optional-only gaps
        // are reported without forcing reentry or ending the turn.
        if let Some(outcome) = self
            .post_edit_verify_gate(&turn_results, iteration, sid, pending_verify)
            .await
        {
            return outcome;
        }

        ToolDispatchOutcome::Proceed
    }
}

impl SessionEngine {
    /// Complete same post-dispatch gate used by 5a after streaming results
    /// have been drained in call order.
    pub(in crate::engine) async fn post_streaming_tool_checks(
        &mut self,
        response: &mut crate::llm::LlmResponse,
        iteration: usize,
        sid: &str,
        post_turn_gate: &mut crate::post_turn_gate::PostTurnGateState,
        turn_results: &std::collections::HashMap<String, rightkit_agent_coding_tools::ToolResult>,
        pending_verify: &mut crate::verify_fanout::PendingVerification,
    ) -> ToolDispatchOutcome {
        for call in &response.tool_calls {
            if let Some(result) = turn_results.get(&call.id) {
                self.stall_guardrail.observe_result(call, &result.content);
            }
        }
        // One model reply's tool calls have all finished: tell `PostToolBatch` hooks.
        self.run_lifecycle_hooks(
            "PostToolBatch",
            &[(
                "RIGHTKIT_HOOK_TOOL_COUNT",
                response.tool_calls.len().to_string(),
            )],
        )
        .await;
        self.run_file_changed_hooks(turn_results).await;
        let unbacked =
            crate::post_turn_gate::detect_unbacked_mutations(&response.tool_calls, turn_results);
        if !unbacked.is_empty() {
            let mut touched_paths = Vec::new();
            for result in turn_results.values() {
                for mutation in &result.mutations {
                    touched_paths.push(mutation.path.clone());
                }
            }
            touched_paths.sort();
            touched_paths.dedup();
            match post_turn_gate.after_unbacked_mutations(&unbacked, &touched_paths) {
                crate::post_turn_gate::PostTurnGateDecision::Reenter {
                    instruction,
                    reason,
                } => {
                    // #374: this text lists every call id and touched path, so it is bounded
                    // like every other gate text before it joins the transcript.
                    let instruction = crate::tool_result_store::bound_gate_text(
                        &mut self.tool_results,
                        &instruction,
                    );
                    self.transcript.push_nudge(instruction.clone());
                    self.emit(|seq| ProtocolEvent::HumanSteeringInjected {
                        session_id: sid.to_string(),
                        seq,
                        created_at: now_iso(),
                        injected_by: reason,
                        content_preview: instruction.chars().take(80).collect(),
                        text: Some(crate::engine::engine_loop::bound_interjection_text(
                            &instruction,
                        )),
                    });
                    // The batch's real edits still need the fan-out (audit
                    // MEDIUM-4): it arms `pending_verify` for them, and the turn
                    // re-enters either way, so its outcome adds nothing here.
                    let verified = self
                        .post_edit_verify_gate(turn_results, iteration, sid, pending_verify)
                        .await;
                    return verified.unwrap_or(ToolDispatchOutcome::Continue);
                }
                crate::post_turn_gate::PostTurnGateDecision::ForceFinish { warning } => {
                    self.transcript.push_nudge(warning.clone());
                    return ToolDispatchOutcome::Finished(warning);
                }
                crate::post_turn_gate::PostTurnGateDecision::Proceed => {}
            }
        }

        if let Some(outcome) = self
            .post_edit_verify_gate(turn_results, iteration, sid, pending_verify)
            .await
        {
            return outcome;
        }
        ToolDispatchOutcome::Proceed
    }
}

/// One key per optional verifier that produced no verdict: its id and reason, without the path, so a
/// repeat of the same gap on another file is recognised.
pub(crate) fn optional_gap_keys(report: &crate::verify_fanout::FanoutReport) -> Vec<String> {
    report
        .outcomes
        .iter()
        .filter(|outcome| !outcome.requirement.is_required())
        .filter_map(|outcome| match &outcome.status {
            crate::verify_fanout::VerifierStatus::Unavailable { reason } => {
                let subject = outcome
                    .subject
                    .as_ref()
                    .map(|path| path.to_string_lossy().to_string())
                    .unwrap_or_default();
                let reason = if subject.is_empty() {
                    reason.clone()
                } else {
                    reason.replace(&subject, "")
                };
                Some(format!("{}:{reason}", outcome.verifier.0))
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::engine::{SessionEngine, SessionEngineConfig};
    use crate::{Conduit, LlmClient, LlmResponse, ScriptedLlm};
    use async_trait::async_trait;
    use rightkit_agent_coding_tools::ToolRegistry;
    use rightkit_agent_engine_protocol::{ToolCall, TranscriptMessage};
    use rightkit_agent_policy::PermissionMode;
    use std::sync::{Arc, Mutex};

    /// Scripted replies, keeping the text of every request the engine sent.
    struct Recording {
        inner: ScriptedLlm,
        requests: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl LlmClient for Recording {
        async fn complete(&self, messages: &[TranscriptMessage]) -> Result<LlmResponse, String> {
            self.requests
                .lock()
                .unwrap()
                .push(serde_json::to_string(messages).expect("serialize request"));
            self.inner.complete(messages).await
        }
    }

    fn call(id: &str, name: &str, args: serde_json::Value) -> LlmResponse {
        LlmResponse::default().with_tool_call(ToolCall {
            id: id.into(),
            name: name.into(),
            arguments_json: args.to_string(),
        })
    }

    #[tokio::test]
    async fn post_edit_check_gate_sends_the_failing_check_back_before_the_turn_ends() {
        const MARKER: &str = "Fix the errors";
        crate::engine::tests::use_scratch_state();
        let workspace = tempfile::tempdir().expect("workspace");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let llm = Arc::new(Recording {
            inner: ScriptedLlm::new(vec![
                call(
                    "w1",
                    "write_file",
                    serde_json::json!({"path": "cfg.json", "content": "{\"a\": "}),
                ),
                call("r1", "read_file", serde_json::json!({"path": "cfg.json"})),
                call(
                    "e1",
                    "edit_file",
                    serde_json::json!({
                        "path": "cfg.json",
                        "old_string": "{\"a\": ",
                        "new_string": "{\"a\": 1}"
                    }),
                ),
                LlmResponse::text("repaired"),
            ]),
            requests: Arc::clone(&requests),
        });
        let mut engine = SessionEngine::new(
            llm,
            Arc::new(ToolRegistry::build_default()),
            Arc::new(Conduit::new(256)),
            SessionEngineConfig {
                permission_mode: PermissionMode::Bypass,
                workspace_root: workspace.path().to_path_buf(),
                ..Default::default()
            },
        );
        engine.set_run_origin_sink(Arc::new(
            crate::run_origin::InMemoryOriginSink::always_ready(),
        ));
        engine.set_run_changes_sink(Arc::new(crate::InMemoryRunChangesSink::default()));
        // A mutation is verifiable only once a receipt backs it; keep the
        // broker inside this test's own folder.
        let broker_path = workspace
            .path()
            .join(rightkit_agent_config::state_dir_name())
            .join("sentinel")
            .join("broker.jsonl");
        let broker = crate::assurance_broker::AssuranceBroker::open(broker_path).unwrap();
        engine.set_assurance_broker(Arc::new(Mutex::new(broker)));

        engine
            .submit_user_message("write cfg.json")
            .await
            .expect("turn completes");

        let requests = requests.lock().unwrap();
        assert!(
            requests.len() >= 2 && requests[1].contains(MARKER) && requests[1].contains("cfg.json"),
            "the request right after the broken write must carry the failing check: {:?}",
            requests.get(1)
        );
        assert!(!requests[0].contains(MARKER), "nothing was edited yet");
        let body = std::fs::read_to_string(workspace.path().join("cfg.json")).unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&body).is_ok(),
            "the file must parse again once the turn ends: {body:?}"
        );
    }
}
