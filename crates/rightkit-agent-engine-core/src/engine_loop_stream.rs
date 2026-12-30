//! Streaming, reply usage and open-approval steps of the turn loop.

use super::*;

impl SessionEngine {
    /// Name the local skills the user's message triggers.
    pub(super) fn add_prompt_skill_hint(&mut self, text: &str) {
        self.add_triggered_skill_hint("UserPromptSubmit", |ctx| {
            ctx.set("message", text);
            ctx.trigger_type = Some("message".into());
            ctx.trigger_payload = Some(text.to_string());
        });
    }

    /// Add a finished reply's tokens and cost to the session totals. Called once per reply.
    pub(super) fn record_reply_usage(
        &mut self,
        response: &crate::llm::LlmResponse,
        persistence: &StreamPersistence,
        retention: crate::llm::CacheRetention,
    ) {
        self.usage.record_with_retention(
            response.prompt_tokens,
            response.completion_tokens,
            response.cache_read_tokens,
            response.cache_creation_tokens,
            retention,
        );
        // A charge the provider itself reported is the cost of this request: it replaces the
        // estimate just added.
        if let Some(billed) = persistence.provider_cost_usd {
            self.usage.bill_last_record(billed);
        }
        self.usage.record_reasoning(persistence.reasoning_tokens);
        self.replies_seen = self.replies_seen.saturating_add(1);
        let cached =
            u64::from(response.cache_read_tokens) + u64::from(response.cache_creation_tokens);
        self.warm_cache = self
            .request_began
            .filter(|_| {
                crate::harness_options::keep_warm()
                    && retention == crate::llm::CacheRetention::Long
                    && self.llm.can_request_no_output()
            })
            .and_then(|began| {
                crate::warm_cache::WarmCache::new(began, cached, &self.usage.current_prices())
            });
        self.observe_compaction_accounting();
    }

    /// Counts what the provider said it had already billed for a reply that broke off.
    fn record_cut_reply(
        &mut self,
        sid: &str,
        response: &crate::llm::LlmResponse,
        retention: Option<crate::llm::CacheRetention>,
    ) {
        if response.prompt_tokens == 0
            && response.cache_read_tokens == 0
            && response.cache_creation_tokens == 0
        {
            return;
        }
        self.usage.record_with_retention(
            response.prompt_tokens,
            response.completion_tokens,
            response.cache_read_tokens,
            response.cache_creation_tokens,
            retention.unwrap_or_default(),
        );
        self.emit_usage_totals(sid);
    }

    pub(super) fn emit_usage_totals(&self, sid: &str) {
        // Cumulative session totals (uncached input / output), like the cache and cost
        // counters carried by the same event.
        let prompt_tokens = self.usage.prompt_tokens.min(i32::MAX as u64) as i32;
        let completion_tokens = self.usage.completion_tokens.min(i32::MAX as u64) as i32;
        let cost_usd = self.usage.cost_usd;
        let context_tokens = self.usage.context_tokens as i32;
        let cost_known = self.usage.cost_is_known();
        let cost_billed = self.usage.cost_is_billed();
        self.emit(|seq| ProtocolEvent::UsageUpdated {
            session_id: sid.to_string(),
            seq,
            created_at: now_iso(),
            prompt_tokens,
            completion_tokens,
            cost_usd,
            context_tokens,
            context_percent: self.usage.context_percent(0),
            cache_read_tokens: self.usage.cache_read_tokens as i32,
            cache_creation_tokens: self.usage.cache_creation_tokens as i32,
            cost_known,
            cost_billed,
        });
    }

    /// A stop while the reply's calls run returns before the main loop counts the reply.
    pub(super) fn account_stopped_reply(
        &mut self,
        sid: &str,
        response: &crate::llm::LlmResponse,
        persistence: &StreamPersistence,
        metadata: &LlmRequestMetadata,
    ) {
        self.record_reply_usage(
            response,
            persistence,
            metadata.cache_retention.unwrap_or_default(),
        );
        self.emit_usage_totals(sid);
        self.emit_turn_usage(
            sid,
            response.prompt_tokens,
            response.cache_read_tokens,
            response.cache_creation_tokens,
            response.completion_tokens,
            persistence.reasoning_tokens,
            persistence.ttft_ms,
            persistence.total_ms,
            persistence.rate_limit,
        );
    }

    /// A stop drops the dispatch future, so an open approval card never reaches its own cleanup:
    /// close each one as cancelled.
    pub(super) fn cancel_open_approvals(&mut self, sid: &str) {
        let open: Vec<(String, Option<String>)> = self
            .pending_approval_contexts
            .lock()
            .unwrap()
            .drain()
            .map(|(call_id, context)| (call_id, context.policy_source))
            .collect();
        for (call_id, policy_source) in open {
            self.pending_approvals.lock().unwrap().remove(&call_id);
            let resolved_id = call_id.clone();
            self.emit(|seq| ProtocolEvent::ToolApprovalResolved {
                session_id: sid.to_string(),
                seq,
                created_at: now_iso(),
                tool_call_id: resolved_id,
                approved: false,
                reason: Some("cancelled".to_string()),
            });
            if let Some(source) = policy_source {
                let cause = "the card was cancelled";
                self.emit_tool_policy_event(sid, &call_id, &source, "denied", cause);
            }
        }
    }

    /// The error results for a malformed reply under `answer_malformed_tool_calls`.
    /// `consecutive` bounds how many replies in a row are answered; past it the completeness gate withholds the calls as without the option.
    pub(super) fn answerable_malformed_calls(
        &mut self,
        response: &mut crate::llm::LlmResponse,
        consecutive: &mut u32,
    ) -> Option<Vec<(ToolCall, String)>> {
        let answerable = crate::host_options::answer_malformed_tool_calls()
            && *consecutive < MAX_MALFORMED_REPLIES;
        let Some(rejected) = answerable
            .then(|| crate::tool_dispatch_plumbing::reject_malformed_calls(response))
            .flatten()
        else {
            *consecutive = 0;
            return None;
        };
        *consecutive += 1;
        Some(rejected)
    }

    pub(super) async fn collect_streaming_response(
        &mut self,
        malformed_replies: &mut u32,
        messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
        sid: &str,
        loop_detector: &mut crate::mop::ToolLoopDetector,
        pending_loop_warning: &mut Option<String>,
        iteration: usize,
    ) -> Result<
        (
            crate::llm::LlmResponse,
            bool,
            std::collections::HashMap<String, rightkit_agent_coding_tools::ToolResult>,
            StreamPersistence,
        ),
        EngineError,
    > {
        let request_started = std::time::Instant::now();
        // Opening a stream can wait on response headers before a stream exists.
        // Keep that provider request under the same interrupt authority as reads.
        let opening = self.llm.stream_with_metadata(messages, metadata);
        let opened = if let Some(interrupt_rx) = self.interrupt_rx.clone() {
            tokio::select! {
                biased;
                () = wait_for_interrupt_signal(interrupt_rx) => {
                    return Err(EngineError::Interrupted);
                }
                result = opening => result,
            }
        } else {
            opening.await
        };
        let stream = match opened {
            Ok(stream) => stream,
            Err(error) if error == "streaming seam unavailable" => {
                let completion = self.llm.complete_with_metadata(messages, metadata);
                let result = if let Some(interrupt_rx) = self.interrupt_rx.clone() {
                    tokio::select! {
                        result = completion => result,
                        () = wait_for_interrupt_signal(interrupt_rx) => {
                            return Err(EngineError::Interrupted);
                        }
                    }
                } else {
                    completion.await
                };
                return result
                    .map(|response| {
                        (
                            response,
                            false,
                            std::collections::HashMap::new(),
                            StreamPersistence::default(),
                        )
                    })
                    .map_err(EngineError::Llm);
            }
            Err(error) => return Err(EngineError::Llm(error)),
        };
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let pump = tokio::spawn(async move {
            let mut stream = stream;
            while let Some(item) = stream.next().await {
                if tx.send(item).await.is_err() {
                    break;
                }
            }
        });
        let mut response = crate::llm::LlmResponse::default();
        let mut streamed_tool_calls = false;
        let mut turn_results = std::collections::HashMap::new();
        let mut in_flight: futures::stream::FuturesOrdered<
            crate::engine::tool_dispatch::concurrent::StreamingToolFuture,
        > = futures::stream::FuturesOrdered::new();
        let mut assistant_id: Option<String> = None;
        let mut stream_persistence = StreamPersistence::default();
        let mut stream_finished = false;
        let mut worker_calls = 0usize;
        // Any completed futures are recorded only after the finalized
        // assistant envelope is available; EFF-009 also prevents starting a
        // new model tool call before the provider's terminal signal.
        let mut completed_streaming_results: Vec<(
            ToolCall,
            rightkit_agent_coding_tools::ToolResult,
        )> = Vec::new();
        // CR-08/EFF-009: side effects must never survive an errored,
        // interrupted, or incomplete model stream with no committed assistant
        // tool-call envelope. Keep every call in issue order until the stream
        // reaches a terminal event, the completeness gate runs, and the
        // assistant message is finalized. An incomplete generation clears the
        // deferred queue before any approval or execution can begin.
        let mut deferred_calls: Vec<ToolCall> = Vec::new();
        // Worker-spawning calls over the limit, with the error each is answered with.
        let mut over_limit = std::collections::HashMap::<String, String>::new();

        loop {
            let item = if in_flight.is_empty() {
                if let Some(interrupt_rx) = self.interrupt_rx.clone() {
                    tokio::select! {
                        item = rx.recv() => item,
                        () = wait_for_interrupt_signal(interrupt_rx) => {
                            pump.abort();
                            settle_stream_pump(pump).await;
                            // The stream may already have yielded tool calls
                            // before this interrupt won the receive race. Keep
                            // their authorization envelope ahead of any
                            // completed result, then preserve every started
                            // invocation's terminal disposition.
                            while let Some((call, result)) = in_flight.next().await {
                                completed_streaming_results.push((call, result));
                                }
                                if let Some(id) = assistant_id.as_deref() {
                                    self.finalize_streaming_assistant(id, &response);
                    self.record_step(sid);
                                }
                                self.record_undispatched_streaming_calls(
                                    sid,
                                deferred_calls.iter().cloned(),
                                "the turn was interrupted before the generation completed",
                                &mut turn_results,
                            );
                            for (call, result) in completed_streaming_results {
                                self.record_streaming_concurrent_result(
                                    call,
                                    result,
                                    &mut turn_results,
                                ).await;
                            }
                            return Err(EngineError::Interrupted);
                        }
                    }
                } else {
                    rx.recv().await
                }
            } else if let Some(interrupt_rx) = self.interrupt_rx.clone() {
                tokio::select! {
                    biased;
                    completed = in_flight.next() => {
                        if let Some((call, result)) = completed {
                            completed_streaming_results.push((call, result));
                        }
                        continue;
                    }
                    item = rx.recv() => item,
                    () = wait_for_interrupt_signal(interrupt_rx) => {
                        pump.abort();
                        settle_stream_pump(pump).await;
                        // P1-8: every started invocation records terminal
                        // disposition even across interruption — drain the
                        // read-only in-flight futures and record their actual
                        // results before returning, so none disappear without
                        // a terminal transcript entry.
                        while let Some((call, result)) = in_flight.next().await {
                            completed_streaming_results.push((call, result));
                        }
                        if let Some(id) = assistant_id.as_deref() {
                            self.finalize_streaming_assistant(id, &response);
                self.record_step(sid);
                        }
                        self.record_undispatched_streaming_calls(
                            sid,
                            deferred_calls.iter().cloned(),
                            "the turn was interrupted before the generation completed",
                            &mut turn_results,
                        );
                        for (call, result) in completed_streaming_results {
                            self.record_streaming_concurrent_result(
                                call,
                                result,
                                &mut turn_results,
                            ).await;
                        }
                        return Err(EngineError::Interrupted);
                    }
                }
            } else {
                tokio::select! {
                    biased;
                    completed = in_flight.next() => {
                        if let Some((call, result)) = completed {
                            completed_streaming_results.push((call, result));
                        }
                        continue;
                    }
                    item = rx.recv() => item,
                }
            };
            let Some(item) = item else { break };
            let event = match item {
                Ok(event) => event,
                Err(error) => {
                    pump.abort();
                    settle_stream_pump(pump).await;
                    while let Some((call, result)) = in_flight.next().await {
                        completed_streaming_results.push((call, result));
                    }
                    self.persist_stream_checkpoint(
                        sid,
                        &response,
                        &mut assistant_id,
                        &mut stream_persistence,
                    );
                    self.record_undispatched_streaming_calls(
                        sid,
                        deferred_calls.iter().cloned(),
                        "the model stream ended before the generation reached a terminal event",
                        &mut turn_results,
                    );
                    for (call, result) in completed_streaming_results {
                        self.record_streaming_concurrent_result(call, result, &mut turn_results)
                            .await;
                    }
                    self.record_cut_reply(sid, &response, metadata.cache_retention);
                    return Err(EngineError::Llm(error));
                }
            };
            if stream_persistence.ttft_ms.is_none()
                && matches!(
                    event,
                    crate::llm::LlmStreamEvent::Text(_)
                        | crate::llm::LlmStreamEvent::Reasoning(_)
                        | crate::llm::LlmStreamEvent::ToolCall(_)
                )
            {
                stream_persistence.ttft_ms = Some(request_started.elapsed().as_millis() as u64);
            }
            match event {
                crate::llm::LlmStreamEvent::Response(full) => {
                    let tool_calls = std::mem::take(&mut response.tool_calls);
                    response = full;
                    response.tool_calls.splice(0..0, tool_calls);
                }
                crate::llm::LlmStreamEvent::Text(text) => {
                    response.text.push_str(&text);
                    self.persist_stream_checkpoint(
                        sid,
                        &response,
                        &mut assistant_id,
                        &mut stream_persistence,
                    );
                }
                crate::llm::LlmStreamEvent::Reasoning(text) => {
                    response
                        .reasoning
                        .get_or_insert_with(String::new)
                        .push_str(&text);
                    self.persist_stream_checkpoint(
                        sid,
                        &response,
                        &mut assistant_id,
                        &mut stream_persistence,
                    );
                }
                crate::llm::LlmStreamEvent::ToolCall(mut call) => {
                    streamed_tool_calls = true;
                    let taken: std::collections::HashSet<String> = response
                        .tool_calls
                        .iter()
                        .map(|item| item.id.clone())
                        .collect();
                    if matches!(
                        crate::transcript_plumbing::resolve_reused_tool_call_id(
                            &mut call,
                            &self.transcript,
                            assistant_id.as_deref(),
                            &taken,
                        ),
                        crate::transcript_plumbing::ReusedId::Replay
                    ) {
                        if !response.text.is_empty() {
                            response.text.push_str("\n\n");
                        }
                        response
                            .text
                            .push_str(&crate::transcript_plumbing::duplicate_tool_call_note(&call));
                        continue;
                    }
                    response.tool_calls.push(call.clone());
                    if assistant_id.is_none() {
                        self.transcript.push_assistant("", None, Vec::new());
                        self.transcript
                            .tag_last_assistant_origin(self.llm.message_origin());
                        let message = self
                            .transcript
                            .messages()
                            .last()
                            .expect("assistant just pushed");
                        if let TranscriptMessage::Assistant { id, .. } = message {
                            assistant_id = Some(id.clone());
                        }
                    }
                    if self.max_worker_tool_calls > 0 && is_worker_spawning_tool_call(&call) {
                        worker_calls += 1;
                        if worker_calls > self.max_worker_tool_calls {
                            let warning = format!(
                                "[Subagent limit: rejected worker-spawning tool call {} after limit {}.]",
                                call.name, self.max_worker_tool_calls
                            );
                            response.text.push_str("\n\n");
                            response.text.push_str(&warning);
                            // Stays in the envelope: providers refuse a result without its call.
                            over_limit.insert(call.id.clone(), warning);
                            deferred_calls.push(call);
                            continue;
                        }
                    }

                    // Sessions rule 32: the fourth identical call in a row is an
                    // Ask with reason `repeated_call`, raised by the permission
                    // path when the call is dispatched.
                    if self.stall_guardrail.record_call(&call).is_ask() {
                        self.repeated_call_ids.insert(call.id.clone());
                    }

                    // EFF-009 is a generation-level gate: no model tool call
                    // may reach approval, ToolCallStarted, or execution until
                    // the provider has emitted its terminal completion signal.
                    // This includes read-only calls. A syntactically valid
                    // call is still a partial model artifact when the stream
                    // later ends with an output-limit reason, so keep every
                    // call deferred until `enforce_generation_completeness_gate`
                    // has classified the finalized response below.
                    deferred_calls.push(call);
                }
                crate::llm::LlmStreamEvent::Usage {
                    prompt_tokens,
                    completion_tokens,
                    cache_read_tokens,
                    cache_creation_tokens,
                } => {
                    if stream_persistence.assistant_precommitted {
                        response.prompt_tokens =
                            response.prompt_tokens.saturating_add(prompt_tokens);
                        response.completion_tokens =
                            response.completion_tokens.saturating_add(completion_tokens);
                        response.cache_read_tokens =
                            response.cache_read_tokens.saturating_add(cache_read_tokens);
                        response.cache_creation_tokens = response
                            .cache_creation_tokens
                            .saturating_add(cache_creation_tokens);
                    } else {
                        response.prompt_tokens = prompt_tokens;
                        response.completion_tokens = completion_tokens;
                        response.cache_read_tokens = cache_read_tokens;
                        response.cache_creation_tokens = cache_creation_tokens;
                    }
                }
                crate::llm::LlmStreamEvent::UsageDetail { reasoning_tokens } => {
                    if stream_persistence.assistant_precommitted {
                        stream_persistence.reasoning_tokens = stream_persistence
                            .reasoning_tokens
                            .saturating_add(reasoning_tokens);
                    } else {
                        stream_persistence.reasoning_tokens = reasoning_tokens;
                    }
                }
                crate::llm::LlmStreamEvent::UsageCost { cost_usd } => {
                    stream_persistence.provider_cost_usd =
                        Some(if stream_persistence.assistant_precommitted {
                            stream_persistence.provider_cost_usd.unwrap_or(0.0) + cost_usd
                        } else {
                            cost_usd
                        });
                }
                crate::llm::LlmStreamEvent::RateLimit {
                    remaining_requests,
                    remaining_tokens,
                    reset_requests_secs,
                    reset_tokens_secs,
                } => {
                    stream_persistence.rate_limit =
                        Some(rightkit_agent_engine_protocol::event::RateLimitObserved {
                            remaining_requests,
                            remaining_tokens,
                            reset_requests_secs,
                            reset_tokens_secs,
                        });
                }
                crate::llm::LlmStreamEvent::OutputLimitCheckpoint {
                    finish_reason,
                    acknowledge,
                } => {
                    response.finish_reason = Some(finish_reason);
                    self.persist_stream_checkpoint(
                        sid,
                        &response,
                        &mut assistant_id,
                        &mut stream_persistence,
                    );
                    acknowledge.notify_one();
                }
                // Display only: a live view of a call still streaming. The call itself waits
                // for the complete generation (EFF-009) and never reads this.
                crate::llm::LlmStreamEvent::ToolArgumentsPartial {
                    id,
                    name,
                    arguments_json,
                } => {
                    self.emit(|seq| ProtocolEvent::ToolArgumentsPartial {
                        session_id: sid.to_string(),
                        seq,
                        created_at: now_iso(),
                        call_id: id,
                        name,
                        arguments_json,
                    });
                }
                crate::llm::LlmStreamEvent::Finished(reason) => {
                    response.finish_reason = reason;
                    stream_finished = true;
                }
            }
        }
        if !stream_finished {
            pump.abort();
            settle_stream_pump(pump).await;
            while let Some((call, result)) = in_flight.next().await {
                completed_streaming_results.push((call, result));
            }
            self.persist_stream_checkpoint(
                sid,
                &response,
                &mut assistant_id,
                &mut stream_persistence,
            );
            self.record_undispatched_streaming_calls(
                sid,
                deferred_calls.iter().cloned(),
                "the model stream ended before the generation reached a terminal event",
                &mut turn_results,
            );
            for (call, result) in completed_streaming_results {
                self.record_streaming_concurrent_result(call, result, &mut turn_results)
                    .await;
            }
            return Err(EngineError::Llm(
                "stream ended before a terminal event".into(),
            ));
        }
        while let Some((call, result)) = in_flight.next().await {
            completed_streaming_results.push((call, result));
        }
        settle_stream_pump(pump).await;
        // A reply the provider stopped for safety runs nothing, however its calls arrived.
        if strip_safety_terminated_tool_calls(&mut response) {
            deferred_calls.clear();
            streamed_tool_calls = false;
        }
        // Calls carried only by a `Response` event have not had the cross-turn id check.
        if !streamed_tool_calls
            && crate::host_options::answer_malformed_tool_calls()
            && crate::tool_dispatch_plumbing::classify_generation_completeness(&response)
                == crate::tool_dispatch_plumbing::GenerationCompleteness::Malformed
        {
            let mut taken = std::collections::HashSet::new();
            let mut replayed = Vec::new();
            response.tool_calls.retain_mut(|call| {
                let reuse = crate::transcript_plumbing::resolve_reused_tool_call_id(
                    call,
                    &self.transcript,
                    assistant_id.as_deref(),
                    &taken,
                );
                taken.insert(call.id.clone());
                let replay = matches!(reuse, crate::transcript_plumbing::ReusedId::Replay);
                if replay {
                    replayed.push(crate::transcript_plumbing::duplicate_tool_call_note(call));
                }
                !replay
            });
            for note in replayed {
                response.text.push_str("\n\n");
                response.text.push_str(&note);
            }
        }
        // A malformed reply the host wants answered: every call gets its error result below,
        // and none reaches approval or execution. The turn is marked as streamed, with its
        // assistant entry made here, so the main loop never dispatches these calls either.
        let rejected = if response.tool_calls.is_empty() {
            None
        } else {
            self.answerable_malformed_calls(&mut response, malformed_replies)
        };
        if rejected.is_some() {
            deferred_calls.clear();
            streamed_tool_calls = true;
            self.persist_stream_checkpoint(
                sid,
                &response,
                &mut assistant_id,
                &mut stream_persistence,
            );
        }
        // Apply the completeness gate before finalizing the assistant
        // envelope or dispatching any deferred call. Clearing the queue
        // makes an incomplete streamed generation tool-free downstream.
        let generation_gate = if rejected.is_some() {
            None
        } else {
            enforce_generation_completeness_gate(&mut response)
        };
        if generation_gate.is_some() {
            deferred_calls.clear();
            streamed_tool_calls = false;
        }
        let mut refused = Vec::new();
        deferred_calls.retain(|call| match over_limit.remove(&call.id) {
            Some(warning) => {
                refused.push((call.clone(), warning));
                false
            }
            None => true,
        });
        // The loop detector must decide before the calls run, not after: a
        // hard stop here drops the repeated calls so none of them executes.
        if !deferred_calls.is_empty() {
            match record_tool_calls(loop_detector, &deferred_calls, &self.tools) {
                Some(crate::mop::LoopSignal::Warn(message)) => {
                    *pending_loop_warning = Some(message);
                }
                Some(crate::mop::LoopSignal::HardStop(message)) => {
                    stream_persistence.tool_loop_stopped = true;
                    let reason = crate::stall_strategy::stalled_reason(&message);
                    self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
                        session_id: sid.to_string(),
                        seq,
                        created_at: now_iso(),
                        observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                            id: format!("stalled-{iteration}"),
                            kind: "stalled".into(),
                            subject: sid.to_string(),
                            summary: reason,
                            fields: std::collections::HashMap::new(),
                            created_at: now_iso(),
                        },
                    });
                    deferred_calls.clear();
                    response.tool_calls.clear();
                    streamed_tool_calls = false;
                    if !response.text.trim().is_empty() {
                        response.text.push_str("\n\n");
                    }
                    response.text.push_str(&format!(
                        "[Forced stop: loop detector halted tool execution. {message}.]"
                    ));
                }
                None => {}
            }
        }
        if let Some(id) = assistant_id.as_deref() {
            self.finalize_streaming_assistant(id, &response);
            self.record_step(sid);
        }
        for (call, result) in completed_streaming_results {
            self.record_streaming_concurrent_result(call, result, &mut turn_results)
                .await;
        }
        for (call, summary) in rejected.into_iter().flatten() {
            self.record_tool_error(sid, &call, summary, &mut turn_results);
        }
        for (call, warning) in refused {
            // A forced stop above may have withdrawn the call; then it gets no result either.
            if response.tool_calls.iter().any(|kept| kept.id == call.id) {
                self.record_tool_error(sid, &call, warning, &mut turn_results);
            }
        }

        // CR-08/EFF-009: only now — after the stream has reached a terminal
        // event, completeness has been established, and the assistant
        // envelope has been finalized — is it safe to dispatch these calls.
        // Execute in issue order. A maximal consecutive run of concurrency-safe
        // (read-only) calls overlaps as one bounded batch, exactly as the
        // non-streaming path does (`engine_loop_dispatch.rs`, `ToolRun::Read`);
        // every other call runs alone. Five parallel reads used to cost five
        // serial executions (audit 2026-11-10, LOOP-01). A user interrupt still
        // aborts before any not-yet-started deferred call runs.
        self.begin_edit_check(&deferred_calls);
        let mut index = 0usize;
        while index < deferred_calls.len() {
            if self.conduit.persistence_failure().is_some() {
                // Results could not be stored; do not start more owned work.
                self.account_stopped_reply(sid, &response, &stream_persistence, metadata);
                return Err(EngineError::Interrupted);
            }
            if self.interrupt_is_pending() {
                self.record_undispatched_streaming_calls(
                    sid,
                    deferred_calls[index..].iter().cloned(),
                    "the turn was interrupted before dispatch completed",
                    &mut turn_results,
                );
                self.account_stopped_reply(sid, &response, &stream_persistence, metadata);
                self.settle_stopped_reply(&response.tool_calls, &turn_results, iteration, sid);
                return Err(EngineError::Interrupted);
            }
            // A steer or cancel that arrives while earlier calls ran is read before the next
            // call starts, not after the whole reply: the remaining calls are recorded as not
            // run and the next iteration applies the directive.
            if index > 0 && self.steer_is_pending() {
                let unfinished: Vec<ToolCall> = deferred_calls[index..]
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
                break;
            }
            let mut end = index;
            while end < deferred_calls.len()
                && self.streaming_tool_is_concurrent_safe(&deferred_calls[end])
            {
                end += 1;
            }
            let interrupt_rx = self.interrupt_rx.clone();
            if end - index >= 2 {
                let batch: Vec<&ToolCall> = deferred_calls[index..end].iter().collect();
                let overlapped = self.dispatch_concurrent_batch_bounded(&batch, &mut turn_results);
                if let Some(interrupt_rx) = interrupt_rx {
                    tokio::select! {
                        // Read first: the call being dropped must not take its own approval's cancel path.
                        biased;
                        () = wait_for_interrupt_signal(interrupt_rx) => {
                            self.cancel_open_approvals(sid);
                            // Batch calls without a result were running: they get a
                            // truthful result of their own. Later calls never started.
                            // Materialised first: the filter borrows `turn_results`, and the
                            // body below takes it by `&mut`, so the iterator must not stay live.
                            let interrupted: Vec<_> = deferred_calls[index..end]
                                .iter()
                                .filter(|call| !turn_results.contains_key(&call.id))
                                .cloned()
                                .collect();
                            for call in &interrupted {
                                self.record_tool_error(
                                    sid,
                                    call,
                                    format!(
                                        "Tool call '{}' ({}) was interrupted while it ran: the turn was stopped. \
                                         It only reads, so repeating it is safe, but its result was lost.",
                                        call.id, call.name
                                    ),
                                    &mut turn_results,
                                );
                                self.note_skipped_post_tool_hooks(&call.name);
                            }
                            self.record_undispatched_streaming_calls(
                                sid,
                                deferred_calls[end..].iter().cloned(),
                                "the turn was interrupted before dispatch completed",
                                &mut turn_results,
                            );
                            self.account_stopped_reply(
                                sid,
                                &response,
                                &stream_persistence,
                                metadata,
                            );
                            self.settle_stopped_reply(
                                &response.tool_calls,
                                &turn_results,
                                iteration,
                                sid,
                            );
                            return Err(EngineError::Interrupted);
                        }
                        _ = overlapped => {}
                    }
                } else {
                    overlapped.await;
                }
                index = end;
                continue;
            }
            let call = &deferred_calls[index];
            let serial = self.dispatch_streaming_tool_call(call, &mut turn_results);
            if let Some(interrupt_rx) = interrupt_rx {
                tokio::select! {
                    // Read first: the call being dropped must not take its own approval's cancel path.
                    biased;
                    () = wait_for_interrupt_signal(interrupt_rx) => {
                        // The call that was running had its future dropped: it needs a
                        // result of its own, or the provider sees a tool call with no answer.
                        self.cancel_open_approvals(sid);
                        // Unless only the check of a finished edit was dropped.
                        self.record_unrecorded_edit(sid, &mut turn_results);
                        if !turn_results.contains_key(&call.id) {
                            self.record_tool_error(
                                sid,
                                call,
                                format!(
                                    "Tool call '{}' ({}) was interrupted while it ran: the turn was stopped. \
                                     It may have partly run, so check the state before repeating it.",
                                    call.id, call.name
                                ),
                                &mut turn_results,
                            );
                            self.note_skipped_post_tool_hooks(&call.name);
                        }
                        self.record_undispatched_streaming_calls(
                            sid,
                            deferred_calls[index + 1..].iter().cloned(),
                            "the turn was interrupted before dispatch completed",
                            &mut turn_results,
                        );
                        self.account_stopped_reply(sid, &response, &stream_persistence, metadata);
                        self.settle_stopped_reply(
                            &response.tool_calls,
                            &turn_results,
                            iteration,
                            sid,
                        );
                        return Err(EngineError::Interrupted);
                    }
                    _ = serial => {}
                }
            } else {
                serial.await;
            }
            index += 1;
        }

        stream_persistence.assistant_precommitted = assistant_id.is_some();
        stream_persistence.total_ms = Some(request_started.elapsed().as_millis() as u64);
        Ok((
            response,
            streamed_tool_calls,
            turn_results,
            stream_persistence,
        ))
    }

    /// A stop is read before each tool call starts, so no further call runs under an engine the host
    /// has stopped (for one, because it took back the workspace's trust).
    pub(in crate::engine) fn interrupt_is_pending(&self) -> bool {
        self.interrupt_rx.as_ref().is_some_and(|rx| *rx.borrow())
    }

    /// True while a steer, reprompt or cancel waits in the live-control queue.
    pub(in crate::engine) fn steer_is_pending(&self) -> bool {
        self.steer_rx.as_ref().is_some_and(|rx| !rx.is_empty())
    }

    pub(super) fn persist_stream_checkpoint(
        &mut self,
        sid: &str,
        response: &crate::llm::LlmResponse,
        assistant_id: &mut Option<String>,
        persistence: &mut StreamPersistence,
    ) {
        if assistant_id.is_none()
            && (!response.text.is_empty()
                || response
                    .reasoning
                    .as_ref()
                    .is_some_and(|value| !value.is_empty())
                || !response.tool_calls.is_empty())
        {
            self.transcript.push_assistant("", None, Vec::new());
            self.transcript
                .tag_last_assistant_origin(self.llm.message_origin());
            let message = self
                .transcript
                .messages()
                .last()
                .expect("assistant just pushed");
            if let TranscriptMessage::Assistant { id, .. } = message {
                *assistant_id = Some(id.clone());
            }
        }
        if let Some(id) = assistant_id.as_deref() {
            self.extend_streaming_assistant(id, response, persistence);
        }

        if let Some(reasoning) = response.reasoning.as_deref() {
            let suffix = reasoning
                .get(persistence.reasoning_bytes..)
                .unwrap_or(reasoning);
            if !suffix.is_empty() {
                let text = suffix.to_string();
                self.emit(|seq| ProtocolEvent::AssistantDelta {
                    session_id: sid.to_string(),
                    seq,
                    created_at: now_iso(),
                    text,
                    is_reasoning: true,
                });
            }
            persistence.reasoning_bytes = reasoning.len();
        }

        let suffix = response
            .text
            .get(persistence.text_bytes..)
            .unwrap_or(&response.text);
        if !suffix.is_empty() {
            let text = suffix.to_string();
            self.emit(|seq| ProtocolEvent::AssistantDelta {
                session_id: sid.to_string(),
                seq,
                created_at: now_iso(),
                text,
                is_reasoning: false,
            });
        }
        persistence.text_bytes = response.text.len();
        persistence.assistant_precommitted = assistant_id.is_some();
    }

    /// P1-8/EFF-009: a deferred call that never reached dispatch still sits in
    /// the finalized assistant envelope, so it must record a terminal
    /// disposition instead of dangling. These calls never started - the
    /// generation-level gate ran (or never ran) before any approval,
    /// ToolCallStarted, or execution could occur.
    pub(in crate::engine) fn record_undispatched_streaming_calls(
        &mut self,
        sid: &str,
        calls: impl IntoIterator<Item = ToolCall>,
        reason: &str,
        turn_results: &mut std::collections::HashMap<
            String,
            rightkit_agent_coding_tools::ToolResult,
        >,
    ) {
        for call in calls {
            self.record_tool_error(
                sid,
                &call,
                format!(
                    "Tool call '{}' ({}) was never dispatched: {reason}. \
                     Treat this as a failed tool result and decide the next safe step.",
                    call.id, call.name
                ),
                turn_results,
            );
        }
    }

    /// Bring the streaming assistant message up to `response` by appending only what is new
    /// since the last checkpoint, so a long reply is not copied again on every delta. Falls back
    /// to a full copy when the stored text is not the prefix the checkpoint expects.
    pub(super) fn extend_streaming_assistant(
        &mut self,
        assistant_id: &str,
        response: &crate::llm::LlmResponse,
        persistence: &StreamPersistence,
    ) {
        if let Some(TranscriptMessage::Assistant {
            content,
            reasoning_content,
            tool_calls,
            ..
        }) = self.transcript.assistant_mut(assistant_id)
        {
            match response.text.get(persistence.text_bytes..) {
                Some(suffix) if content.len() == persistence.text_bytes => content.push_str(suffix),
                _ => content.clone_from(&response.text),
            }
            match (&response.reasoning, reasoning_content.as_mut()) {
                (Some(full), Some(stored)) if stored.len() == persistence.reasoning_bytes => {
                    match full.get(persistence.reasoning_bytes..) {
                        Some(suffix) => stored.push_str(suffix),
                        None => stored.clone_from(full),
                    }
                }
                _ => reasoning_content.clone_from(&response.reasoning),
            }
            if tool_calls.len() != response.tool_calls.len() {
                tool_calls.clone_from(&response.tool_calls);
            }
        }
    }

    /// Store the reply just added to the transcript as the next request will repeat it. It goes
    /// before the results of its calls, so a resumed session finds both in the order they were sent.
    pub(in crate::engine) fn record_step(&self, sid: &str) {
        let Some(message @ TranscriptMessage::Assistant { .. }) = self.transcript.messages().last()
        else {
            return;
        };
        let native_reasoning = self.llm.native_reasoning(message);
        self.emit(|seq| ProtocolEvent::AssistantStepRecorded {
            session_id: sid.to_string(),
            seq,
            created_at: now_iso(),
            message: message.clone(),
            native_reasoning,
        });
    }

    pub(super) fn finalize_streaming_assistant(
        &mut self,
        assistant_id: &str,
        response: &crate::llm::LlmResponse,
    ) {
        if let Some(TranscriptMessage::Assistant {
            content,
            reasoning_content,
            tool_calls,
            ..
        }) = self.transcript.assistant_mut(assistant_id)
        {
            content.clone_from(&response.text);
            reasoning_content.clone_from(&response.reasoning);
            tool_calls.clone_from(&response.tool_calls);
        }
    }
}
