use super::*;

/// Clear system line for the live-only persistence latch event.
pub(in super::super) fn persistence_failed_notice(event: &serde_json::Value) -> String {
    let reason = event
        .get("reason")
        .and_then(serde_json::Value::as_str)
        .filter(|reason| !reason.is_empty())
        .unwrap_or("unknown error");
    format!(
        "Session persistence failed: {reason}. In-flight tools were cancelled and new work is not being saved."
    )
}

/// ISO start time of the last turn this TUI started; the lower bound
/// `/diff turn` passes to the run-changes store.
pub(in super::super) static LAST_TURN_START: std::sync::Mutex<Option<String>> =
    std::sync::Mutex::new(None);

pub(in super::super::super) fn daemon_event_to_timeline_event(
    event: &serde_json::Value,
) -> Option<rightkit_terminal_ui::transcript::timeline::DaemonEvent> {
    use rightkit_terminal_ui::transcript::timeline::{
        DaemonEvent, RunSignal, TaskStatus, ToolStatus,
    };

    let kind = event
        .get("$kind")
        .or_else(|| event.get("kind"))
        .or_else(|| event.get("type"))
        .and_then(serde_json::Value::as_str)?;
    let text = || {
        event
            .get("text")
            .or_else(|| event.get("content"))
            .or_else(|| event.get("message"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let id = |name: &str| {
        event
            .get(name)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let status = |value: Option<&str>| match value.unwrap_or("running") {
        "succeeded" | "completed" | "done" | "passed" => TaskStatus::Succeeded,
        "failed" | "error" => TaskStatus::Failed,
        "cancelled" | "canceled" => TaskStatus::Cancelled,
        _ => TaskStatus::Running,
    };
    let event_status = event.get("status").and_then(serde_json::Value::as_str);
    // Control-plane dispatch records and usage bookkeeping are
    // internal-only: they carry orchestration/ledger data, not transcript
    // content, and must never surface as raw wire labels. The canonical
    // usage ledger itself lives in the durable event row (`/usage` reads
    // it); suppressing here removes only the `[usageUpdated]` diagnostic.
    if matches!(
        kind,
        "dispatchDecided"
            | "orchestrationObservationRecorded"
            | "agentQueryIssued"
            | "agentQueryResponded"
            | "artifactLineageUpdated"
            // Runtime-injected steering (post-edit verification, goal
            // continuation) is model-facing text, never user transcript.
            | "humanSteeringInjected"
            // Background self-review proposals are payload-only internal
            // events; their bare name must never reach the transcript.
            | "selfReviewProposalReceived"
    ) {
        return None;
    }
    // A deliberate cache break (compaction, model switch, explicit tool-set
    // change, idle TTL) is bookkeeping; only a silent money burn is shown.
    if kind == "promptCacheBreak"
        && event.get("expected").and_then(serde_json::Value::as_bool) == Some(true)
    {
        return None;
    }
    Some(match kind {
        "promptCacheBreak" => DaemonEvent::System {
            text: prompt_cache_break_notice(event),
        },
        "persistenceFailed" => DaemonEvent::System {
            text: persistence_failed_notice(event),
        },
        "hookError" => DaemonEvent::System {
            text: hook_error_notice(event),
        },
        // Not shown as a line: the host keeps the latest figures for the
        // footer's context gauge (the full ledger stays in `/usage`).
        "usageUpdated" => {
            // PROV-13: an unpriced model has no cost to show; say so once in the transcript.
            if event.get("costKnown").and_then(serde_json::Value::as_bool) == Some(false)
                && event
                    .get("promptTokens")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
                    > 0
                && !UNPRICED_MODEL_NOTED.swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                return Some(DaemonEvent::System {
                    text: "No price is known for this model, so its cost is not shown and a cost ceiling cannot stop it. Add the model's price to the model metadata to get a cost."
                        .to_string(),
                });
            }
            let number = |field: &str| {
                event
                    .get(field)
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
            };
            DaemonEvent::Usage {
                context_size: number("contextTokens"),
                context_permille: (event
                    .get("contextPercent")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0)
                    * 1000.0)
                    .round() as i64,
                cache_read: number("cacheReadTokens"),
                // `promptTokens` is cumulative UNCACHED input; the footer's
                // hit rate needs every input bucket as its denominator.
                prompt: number("promptTokens")
                    + number("cacheReadTokens")
                    + number("cacheCreationTokens"),
                completion: number("completionTokens"),
                cost_micros: event
                    .get("costKnown")
                    .and_then(serde_json::Value::as_bool)
                    .filter(|known| *known)
                    .and_then(|_| event.get("costUsd").and_then(serde_json::Value::as_f64))
                    .filter(|cost| cost.is_finite() && *cost >= 0.0)
                    .map(|cost| (cost * 1_000_000.0).round() as i64),
                cost_reported: true,
                cost_billed: event
                    .get("costBilled")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                rate_limit: None,
                cache_ttl_ms: None,
            }
        }
        // Per-response accounting: same gauge feed as `usageUpdated`.
        "turnUsage" => {
            let number = |field: &str| {
                event
                    .get(field)
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0)
            };
            DaemonEvent::Usage {
                context_size: number("contextUsedTokens"),
                context_permille: (event
                    .get("contextUsedPct")
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0)
                    * 10.0)
                    .round() as i64,
                cache_read: number("cachedInputTokens"),
                prompt: number("inputTokens"),
                completion: number("outputTokens"),
                cost_micros: None,
                cost_reported: false,
                cost_billed: false,
                // The budget the provider reported and the cache lifetime left (A193-1, A193-2).
                rate_limit: event.get("rateLimit").map(|limit| {
                    let field = |name: &str| limit.get(name).and_then(serde_json::Value::as_u64);
                    rightkit_terminal_ui::observability_pane::ProviderRateLimit {
                        remaining_requests: field("remainingRequests"),
                        remaining_tokens: field("remainingTokens"),
                        reset_requests_secs: field("resetRequestsSecs"),
                        reset_tokens_secs: field("resetTokensSecs"),
                    }
                }),
                cache_ttl_ms: event.get("cacheTtlMs").and_then(serde_json::Value::as_u64),
            }
        }
        // Live shell output: each update carries the new text only; the exec cell appends
        // it and bounds what it keeps. The settled `toolResultAdded` replaces it.
        "toolOutputDelta" => DaemonEvent::ToolUpdated {
            call_id: id("callId"),
            status: ToolStatus::Running,
            output_preview: event
                .get("text")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
        },
        // A live view of a call whose arguments are still streaming (never replayed).
        "toolArgumentsPartial" => DaemonEvent::ToolArgumentsPartial {
            call_id: id("callId"),
            name: id("name"),
            arguments_json: id("argumentsJson"),
        },
        "runFailed" => DaemonEvent::Status(RunSignal::Failed {
            reason: id("error"),
            hint: id("kind"),
        }),
        "providerRetrying" => DaemonEvent::Status(RunSignal::Retrying {
            provider: id("provider"),
            reason: id("reason"),
            attempt: Some((
                event
                    .get("attempt")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0) as u32,
                event
                    .get("maxAttempts")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0) as u32,
            ))
            .filter(|(attempt, max)| *attempt > 0 && *max > 0),
            delay_secs: event
                .get("delayMs")
                .and_then(serde_json::Value::as_u64)
                .filter(|ms| *ms > 0)
                .map(|ms| ms.div_ceil(1000)),
        }),
        "sessionCompactionStarted" => DaemonEvent::Status(RunSignal::Compacting),
        // Vendor account rate-limit telemetry: the host keeps the latest
        // state for the footer; `utilization` is a 0..1 fraction.
        "accountRateLimited" => DaemonEvent::RateLimit {
            status: id("status"),
            account: event
                .get("account")
                .and_then(serde_json::Value::as_str)
                .filter(|account| !account.is_empty())
                .map(str::to_string),
            window: event
                .get("rateLimitType")
                .and_then(serde_json::Value::as_str)
                .filter(|window| !window.is_empty())
                .map(str::to_string),
            resets_at: event.get("resetsAt").and_then(serde_json::Value::as_u64),
            utilization_permille: event
                .get("utilization")
                .and_then(serde_json::Value::as_f64)
                .filter(|used| used.is_finite())
                .map(|used| (used.clamp(0.0, 1.0) * 1000.0).round() as u32),
        },
        "sessionCompacted" => DaemonEvent::Status(RunSignal::Compacted {
            dropped: event
                .get("droppedCount")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0) as i32,
        }),
        "verificationFinished" => DaemonEvent::Status(RunSignal::Verification {
            passed: event
                .get("passed")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            tool: id("tool"),
            issues: event
                .get("issueCount")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0) as i32,
        }),
        "checkRunCompleted" => DaemonEvent::Status(RunSignal::Check {
            passed: event
                .get("passed")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            jury_skipped: event
                .get("jurySkipped")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        }),
        // Admission backpressure is the one retry-after the runtime
        // emits; provider-level retries are tracing-only (no event).
        "overloaded" => DaemonEvent::Status(RunSignal::Retrying {
            provider: String::new(),
            reason: format!("server busy ({})", id("scope")),
            attempt: None,
            delay_secs: event
                .get("retryAfterMs")
                .and_then(serde_json::Value::as_u64)
                .filter(|ms| *ms > 0)
                .map(|ms| ms.div_ceil(1000)),
        }),
        "runInterrupted" => {
            let reason = id("reason");
            DaemonEvent::System {
                text: if reason.is_empty() {
                    "Turn interrupted".to_string()
                } else {
                    format!("Turn interrupted: {reason}")
                },
            }
        }
        "userMessageSubmitted" | "userMessage" => DaemonEvent::UserMessage { text: text() },
        "assistantDelta" | "assistantMessageDelta" => {
            // The runtime streams reasoning summaries on the same event
            // with `isReasoning: true`; they are working notes, not prose.
            if event
                .get("isReasoning")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            {
                DaemonEvent::ReasoningDelta { token: text() }
            } else {
                DaemonEvent::AssistantDelta { token: text() }
            }
        }
        "assistantMessageCompleted" => match event
            .get("message")
            .and_then(|message| message.get("content"))
            .and_then(serde_json::Value::as_str)
        {
            Some(content) => DaemonEvent::AssistantCompleted {
                text: content.to_string(),
            },
            None => DaemonEvent::AssistantSettled,
        },
        "sessionTurnFinished" => DaemonEvent::AssistantSettled,
        "reasoningDelta" | "thinkingDelta" => DaemonEvent::ReasoningDelta { token: text() },
        "reasoningCompleted" | "thinkingCompleted" => DaemonEvent::ReasoningSettled,
        "taskGraphUpdated" => DaemonEvent::TaskGraph {
            todos: event
                .get("tasks")
                .and_then(serde_json::Value::as_array)
                .map(|tasks| {
                    tasks
                        .iter()
                        .filter_map(|t| {
                            let title = t.get("title")?.as_str()?.trim();
                            if title.is_empty() {
                                return None;
                            }
                            let status = match t.get("state").and_then(serde_json::Value::as_str) {
                                Some("done" | "Done") => "completed",
                                Some("inProgress" | "InProgress") => "in_progress",
                                _ => "pending",
                            };
                            Some((title.to_string(), status.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        },
        "toolExecutionStarted" | "toolCallStarted" => {
            // Actual wire schema is nested:
            // `{ "$kind": "toolCallStarted", "call": {id, name,
            // argumentsJson} }`. Flat legacy fields remain as a
            // fallback for `toolExecutionStarted` producers.
            let call = event.get("call");
            let call_str = |field: &str| {
                call.and_then(|c| c.get(field))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            };
            DaemonEvent::ToolStarted {
                call_id: call_str("id").unwrap_or_else(|| id("toolCallId")),
                name: call_str("name").unwrap_or_else(|| id("toolName")),
                args_preview: call_str("argumentsJson")
                    .or_else(|| event.get("arguments").map(ToString::to_string))
                    .unwrap_or_default(),
            }
        }
        "toolExecutionCompleted" | "toolResult" | "toolResultAdded" => {
            // Canonical wire schema nests the settled transcript message:
            // `{ "$kind": "toolResultAdded", "result": { "$kind": "tool",
            //   toolCallId, summary, output?: {preview,truncated},
            //   isError } }`. Flat `toolCallId`/`status`/`content` fields
            // remain as a fallback for legacy `toolExecutionCompleted` /
            // `toolResult` producers.
            let result = event.get("result");
            let result_str = |field: &str| {
                result
                    .and_then(|r| r.get(field))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            };
            let result_error = result
                .and_then(|r| r.get("isError"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            // The stored `output.preview` is the bounded, sanitized
            // presentation of a possibly-large payload; `summary` is the
            // compact fallback when no preview was persisted.
            let preview = result
                .and_then(|r| r.pointer("/output/preview"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .or_else(|| result_str("summary"))
                .unwrap_or_else(text);
            DaemonEvent::ToolUpdated {
                call_id: result_str("toolCallId")
                    .or_else(|| {
                        event
                            .pointer("/call/id")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| id("toolCallId")),
                status: if result_error || matches!(event_status, Some("failed") | Some("error")) {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Succeeded
                },
                output_preview: preview,
            }
        }
        "approvalRequested" | "toolApprovalRequested" => {
            let request_id = event
                .pointer("/call/id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| id("requestId"));
            let summary = event
                .get("call")
                .map(|call| {
                    format!(
                        "{} {}",
                        call["name"].as_str().unwrap_or("tool"),
                        call["argumentsJson"]
                            .as_str()
                            .unwrap_or("[arguments unavailable]")
                    )
                })
                .unwrap_or_else(text);
            match event.get("call") {
                // The canonical nested `call{id,name,argumentsJson}`
                // payload rides along verbatim so the host can build a
                // typed Exec/Patch preview instead of a flattened
                // description.
                Some(call) => DaemonEvent::ToolApprovalRequested {
                    request_id,
                    summary,
                    call_name: call
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    arguments_json: call
                        .get("argumentsJson")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    policy_source: event
                        .get("policySource")
                        .and_then(serde_json::Value::as_str)
                        .filter(|source| !source.trim().is_empty())
                        .map(str::to_owned),
                    proposed_change: event
                        .get("proposedChange")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned),
                    facts: crate::tui_host::approval_facts(event),
                },
                None => DaemonEvent::ApprovalRequested {
                    request_id,
                    summary,
                },
            }
        }
        "approvalResolved" | "toolApprovalResolved" => DaemonEvent::ApprovalResolved {
            request_id: event
                .get("toolCallId")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| id("requestId")),
            approved: event
                .get("approved")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        },
        "credentialRequested" => DaemonEvent::CredentialRequested {
            tool_call_id: id("toolCallId"),
            provider: id("provider"),
        },
        "credentialResolved" => DaemonEvent::CredentialResolved {
            tool_call_id: id("toolCallId"),
            outcome: id("outcome"),
        },
        "mcpElicitationRequested" => {
            let request = event.get("request");
            let payload = request.and_then(|value| value.get("request"));
            let mode = payload
                .and_then(|value| value.get("mode"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("form")
                .to_owned();
            let message = payload
                .and_then(|value| value.get("message"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_owned();
            let schema = payload
                .and_then(|value| value.get("requestedSchema"))
                .map(serde_json::Value::to_string);
            let url = payload
                .and_then(|value| value.get("url"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            DaemonEvent::McpElicitationRequested {
                server_name: request
                    .and_then(|value| value.get("serverName"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                request_id: request
                    .and_then(|value| value.get("id"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                mode,
                message,
                requested_schema: schema,
                url,
                elicitation_id: payload
                    .and_then(|value| value.get("elicitationId"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
            }
        }
        "userQuestionAsked" => {
            let question_id = id("questionId");
            let questions = event
                .get("questions")
                .and_then(serde_json::Value::as_array)
                .map(|questions| {
                    questions
                        .iter()
                        .map(|question| {
                            rightkit_terminal_ui::transcript::timeline::UserQuestionPrompt {
                                header: question
                                    .get("header")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                question: question
                                    .get("question")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                options: question
                                    .get("options")
                                    .and_then(serde_json::Value::as_array)
                                    .map(|options| {
                                        options
                                            .iter()
                                            .filter_map(|option| {
                                                option
                                                    .get("label")
                                                    .and_then(serde_json::Value::as_str)
                                                    .map(str::to_owned)
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                                // Descriptions stay index-aligned with labels: a label-less option is dropped from both.
                                descriptions: question
                                    .get("options")
                                    .and_then(serde_json::Value::as_array)
                                    .map(|options| {
                                        options
                                            .iter()
                                            .filter(|option| {
                                                option
                                                    .get("label")
                                                    .and_then(serde_json::Value::as_str)
                                                    .is_some()
                                            })
                                            .map(|option| {
                                                option
                                                    .get("description")
                                                    .and_then(serde_json::Value::as_str)
                                                    .unwrap_or("")
                                                    .to_owned()
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                                multi_select: question
                                    .get("multiSelect")
                                    .and_then(serde_json::Value::as_bool)
                                    .unwrap_or(false),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            DaemonEvent::UserQuestionAsked {
                question_id,
                questions,
            }
        }
        "userQuestionAnswered" => DaemonEvent::UserQuestionAnswered {
            question_id: id("questionId"),
        },
        "planPresented" => DaemonEvent::PlanPresented {
            plan_id: id("planId"),
            plan: event
                .get("plan")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(text),
        },
        "planResolved" | "planApproved" | "planRejected" => DaemonEvent::PlanResolved {
            plan_id: id("planId"),
            approved: event
                .get("approved")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(kind != "planRejected"),
        },
        "routeDecided" | "modelSelected" => DaemonEvent::RouteDecided {
            project: id("project"),
            model: id("model"),
            actor: id("actor"),
        },
        "taskUpdated" => DaemonEvent::TaskUpdated {
            task_id: id("taskId"),
            label: event
                .get("label")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string(),
            status: status(event_status),
        },
        "subagentUpdated" | "subagentStatus" => DaemonEvent::SubagentUpdated {
            subagent_id: id("subagentId"),
            label: event
                .get("label")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string(),
            status: status(event_status),
        },
        "checkReported" | "verificationCompleted" => DaemonEvent::CheckReported {
            check_id: id("checkId"),
            label: event
                .get("label")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string(),
            passed: event
                .get("passed")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            detail: text(),
        },
        // Unknown meaningful events become a bounded typed diagnostic —
        // a clipped system line — rather than being dropped or crashing
        // the stream.
        _ => {
            let mut detail: String = text().chars().take(200).collect();
            if text().chars().count() > 200 {
                detail.push('…');
            }
            DaemonEvent::System {
                text: if detail.is_empty() {
                    format!("[{kind}]")
                } else {
                    format!("[{kind}] {detail}")
                },
            }
        }
    })
}

/// Providers deliver the reasoning summary when the response completes, so
/// the durable stream carries it after the answer text it preceded. Within
/// one batch, move such reasoning back ahead of the first answer event of
/// its segment (a segment ends at a user message, tool call, or notice) so
/// a replayed turn reads thought, then answer, as it happened.
pub(in super::super) fn reasoning_before_answer(
    events: Vec<rightkit_terminal_ui::transcript::timeline::DaemonEvent>,
) -> Vec<rightkit_terminal_ui::transcript::timeline::DaemonEvent> {
    use rightkit_terminal_ui::transcript::timeline::DaemonEvent;
    let mut out: Vec<DaemonEvent> = Vec::with_capacity(events.len());
    let mut answer_start: Option<usize> = None;
    for event in events {
        match &event {
            DaemonEvent::AssistantDelta { .. } | DaemonEvent::AssistantCompleted { .. } => {
                answer_start.get_or_insert(out.len());
                out.push(event);
            }
            DaemonEvent::ReasoningDelta { .. } | DaemonEvent::ReasoningSettled => {
                match answer_start {
                    Some(at) => {
                        out.insert(at, event);
                        answer_start = Some(at + 1);
                    }
                    None => out.push(event),
                }
            }
            DaemonEvent::UserMessage { .. }
            | DaemonEvent::ToolStarted { .. }
            | DaemonEvent::System { .. } => {
                answer_start = None;
                out.push(event);
            }
            _ => out.push(event),
        }
    }
    out
}

/// Preserve every durable sequence even when its event has no display text.
/// A nonempty tool-only page is not end-of-history.
pub(in super::super) fn history_page_entries(
    events: &[serde_json::Value],
) -> Vec<crate::tui_host::HistoryPageEntry> {
    events
        .iter()
        .map(|event| crate::tui_host::HistoryPageEntry {
            seq: daemon_event_seq_of(event),
            line: agent_event_display_line(event),
        })
        .collect()
}

/// Render one daemon event as a transcript display line, labelling its kind
/// and clipping long text at a character (not byte) boundary. `None` for
/// events with no renderable text.
pub(in super::super) fn agent_event_display_line(event: &serde_json::Value) -> Option<String> {
    let kind = event
        .get("$kind")
        .or_else(|| event.get("kind"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let text = event
        .get("text")
        .or_else(|| event.get("content"))
        .or_else(|| event.pointer("/message/content"))
        .or_else(|| event.pointer("/result/output/preview"))
        .or_else(|| event.pointer("/result/summary"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if text.is_empty() {
        return None;
    }
    let label = match kind {
        "userMessageSubmitted" | "userMessage" => "user",
        "assistantMessageCompleted"
        | "assistantMessage"
        | "assistantDelta"
        | "assistantMessageDelta" => "assistant",
        "toolExecutionCompleted" | "toolResult" | "toolResultAdded" => "tool",
        _ => "event",
    };
    let clipped = if text.chars().count() > AGENT_EVENT_CLIP_CHARS {
        format!(
            "{}…",
            text.chars()
                .take(AGENT_EVENT_CLIP_CHARS)
                .collect::<String>()
        )
    } else {
        text.to_string()
    };
    Some(format!("[{label}] {clipped}"))
}

/// Longest a live delta waits for the committed facts it is anchored to.
pub(in super::super) const LIVE_PROJECTION_HOLD: std::time::Duration =
    std::time::Duration::from_millis(100);

/// Take the viewed session's deltas that are due out of `pending`; those of another session
/// are dropped. `next` is the newest durable seq already shown: a delta anchored past it waits
/// for those facts, so it renders after them, but never longer than the hold.
pub(in super::super) fn ready_projections(
    pending: &mut Vec<(std::time::Instant, serde_json::Value)>,
    session_id: &str,
    next: i64,
) -> Vec<serde_json::Value> {
    let now = std::time::Instant::now();
    let mut ready = Vec::new();
    pending.retain(|(seen, event)| {
        if event.get("sessionId").and_then(serde_json::Value::as_str) != Some(session_id) {
            false
        } else if daemon_event_seq_of(event) <= next
            || now.duration_since(*seen) > LIVE_PROJECTION_HOLD
        {
            ready.push(event.clone());
            false
        } else {
            true
        }
    });
    ready
}

/// Deny every approval, decline every question and stop on a plan that a turn raises after
/// `seen`, and say so. For a turn whose cards nobody can see: it never ends.
pub(in super::super) async fn refuse_unseen_cards(
    host: &super::super::SessionExecutionHost,
    session_id: &str,
    mut seen: i64,
    control: &super::super::RunCancellation,
    notices: &std::sync::Mutex<
        std::collections::VecDeque<rightkit_terminal_ui::transcript::timeline::DaemonEvent>,
    >,
) -> std::convert::Infallible {
    use super::super::hosted_run_session::{apply_unattended_policy, UnattendedInteraction};
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        // A failed read is read again; the card stays unanswered until then.
        let Ok(events) = host.events_after(session_id, seen).await else {
            continue;
        };
        for event in fresh_agent_events(&events, seen) {
            seen = seen.max(daemon_event_seq_of(&event));
            let refused = match apply_unattended_policy(host, session_id, &event, true).await {
                UnattendedInteraction::Continue => continue,
                UnattendedInteraction::ApprovalDenied => "asked for an approval; it was denied",
                UnattendedInteraction::QuestionDeclined => "asked a question; it was declined",
                UnattendedInteraction::PlanEndsRun => {
                    control.requested.cancel();
                    "proposed a plan; its turn was stopped"
                }
            };
            if let Ok(mut queue) = notices.lock() {
                queue.push_back(
                    rightkit_terminal_ui::transcript::timeline::DaemonEvent::System {
                        text: format!("The sub-agent {refused}: a sub-agent chat cannot show it."),
                    },
                );
            }
        }
    }
}

/// Interleave live projections with committed facts. A projection carries
/// the newest durable seq allocated when it was emitted, so it renders
/// after the fact with that seq and before the next one.
pub(in super::super) fn merge_live_projections(
    durable: Vec<serde_json::Value>,
    live: Vec<serde_json::Value>,
) -> Vec<serde_json::Value> {
    let mut merged = Vec::with_capacity(durable.len() + live.len());
    let mut live = live.into_iter().peekable();
    for fact in durable {
        let seq = daemon_event_seq_of(&fact);
        while live
            .peek()
            .is_some_and(|event| daemon_event_seq_of(event) < seq)
        {
            merged.extend(live.next());
        }
        merged.push(fact);
    }
    merged.extend(live);
    merged
}

/// The new last-seen cursor after consuming `events`: the highest sequence
/// present, never moving backwards over an empty or seq-less batch.
pub(in super::super) fn advance_agent_cursor(current: i64, events: &[serde_json::Value]) -> i64 {
    events
        .iter()
        .map(daemon_event_seq_of)
        .fold(current, i64::max)
}

/// Events strictly AFTER `cursor` — the increment a poll delivers, so a
/// viewed agent's transcript is built cursor-first instead of replaying
/// history from 0 every time.
pub(in super::super) fn fresh_agent_events(
    events: &[serde_json::Value],
    cursor: i64,
) -> Vec<serde_json::Value> {
    events
        .iter()
        .filter(|event| daemon_event_seq_of(event) > cursor)
        .cloned()
        .collect()
}

/// The newest `cap` events of `events`, order preserved. Bounded so one poll
/// can never flood the view regardless of how much the worker produced.
pub(in super::super) fn newest_agent_events(
    events: &[serde_json::Value],
    cap: usize,
) -> Vec<&serde_json::Value> {
    let start = events.len().saturating_sub(cap);
    events[start..].iter().collect()
}

/// Map one daemon `AgentRosterRow` (JSON) to a TUI `AgentNode` for the P1-5
/// tree. The daemon is the owner of state, model, and clocks; this only
/// translates, never infers. `status` is `running|done|failed|cancelled`;
/// `WaitingApproval` has no roster source today, so nothing fabricates it.
pub(in super::super) fn agent_node_from_roster(
    row: &serde_json::Value,
    sub_id: String,
) -> rightkit_terminal_ui::nav::AgentNode {
    let role = row
        .get("role")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("subagent")
        .to_string();
    let model = row
        .get("model")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("-")
        .to_string();
    let elapsed_ms = row
        .get("elapsedMs")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let tokens_in = row
        .get("tokensIn")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let tokens_out = row
        .get("tokensOut")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let state = match row
        .get("status")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("done")
    {
        "running" => rightkit_terminal_ui::nav::AgentState::Running,
        "cancelled" | "failed" => rightkit_terminal_ui::nav::AgentState::Stopped,
        _ => rightkit_terminal_ui::nav::AgentState::Done,
    };
    let elapsed_cost = if elapsed_ms > 0 {
        let secs = elapsed_ms / 1000;
        let cost = if tokens_in + tokens_out > 0 {
            format!(" · {tokens_in}→{tokens_out} tok")
        } else {
            String::new()
        };
        format!("{secs}s{cost}")
    } else {
        String::new()
    };
    rightkit_terminal_ui::nav::AgentNode {
        id: rightkit_terminal_ui::nav::AgentId(sub_id),
        name: role,
        model,
        elapsed_cost,
        state,
        children: Vec::new(),
    }
}

/// Hard bound on agent-tree depth: the ancestor guard already terminates
/// cyclic rosters, but a non-cyclic pathological hierarchy must also stay
/// finite — deeper levels are simply not expanded.
pub(in super::super) const AGENT_TREE_MAX_DEPTH: usize = 16;

/// Recursively fold a sub-agent's roster into its node so the TUI agent tree
/// spans the full daemon hierarchy — for either host kind through the
/// shared `SessionExecutionHost::get_session_agents` seam. `seen` holds the
/// ancestor ids so a cyclic roster (a session listing an ancestor as its
/// own descendant) terminates instead of recursing forever; depth is
/// additionally capped by [`AGENT_TREE_MAX_DEPTH`]. The host is the owner
/// of structure; this only reads and translates.
pub(in super::super) async fn build_agent_subtree(
    host: &super::super::SessionExecutionHost,
    sub_session_id: &str,
    seen: &mut Vec<String>,
    node: &mut rightkit_terminal_ui::nav::AgentNode,
) {
    if seen.iter().any(|id| id == sub_session_id) || seen.len() >= AGENT_TREE_MAX_DEPTH {
        return;
    }
    seen.push(sub_session_id.to_string());
    let Ok(roster) = host.get_session_agents(sub_session_id).await else {
        return;
    };
    for row in roster {
        let sub_id = row
            .get("subSessionId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();
        if sub_id.is_empty() || seen.iter().any(|id| id == &sub_id) {
            continue;
        }
        let mut child = agent_node_from_roster(&row, sub_id.clone());
        Box::pin(build_agent_subtree(host, &sub_id, seen, &mut child)).await;
        node.children.push(child);
    }
}

impl EngineTurnHost {
    /// In-session `/onboard`: the SAME flow as `{app} onboard`
    /// (`run_onboard_command` in `main_runtime_entry.rs`) —
    /// `detect_from_config` -> `run_onboarding` with OsKeyStore /
    /// RealReadinessRunner / ConfigPersister. There is exactly one
    /// onboarding implementation; both surfaces reach it.
    ///
    /// # Terminal contention — resolved
    ///
    /// The TUI holds the terminal in raw mode and its input thread reads
    /// the tty concurrently. Before this lane wired a pause seam, raw mode
    /// could be lifted for the flow's line-based prompts but the input
    /// thread could not, so keystrokes raced the prompt. Now the host
    /// shares its input-pause flag with the TUI's input thread
    /// (`attach_input_pause`) and flips it for the whole flow: the thread
    /// stops reading (see `spawn_input_thread` in `tui_host.rs`), the
    /// drive loop drains-and-drops events that were already queued, and
    /// the flag is restored on every exit path via an RAII guard. This
    /// in-session surface is therefore equivalent to `{app} onboard`
    /// in a fresh terminal, not best-effort.
    ///
    /// Credential invariant: this wrapper never touches credential
    /// values — they live inside `run_onboarding`, which stores them via
    /// the OS keychain and never prints them (guarded by onboarding's own
    /// tests). Outcome reporting below only names provider/model/errors,
    /// never secrets.
    pub(in super::super) fn run_onboarding_inline(&self) {
        use crate::main_runtime::onboarding::{
            detect_from_config_with_native_auth, load_current_config, run_onboarding,
            ConfigPersister, OnboardOutcome, PromptIo, RealReadinessRunner, TerminalIo,
        };
        use rightkit_terminal_ui::crossterm::terminal as ct_terminal;

        // Pause the TUI's input thread for the whole flow: raw mode is
        // lifted so the line-based prompts behave, and no crossterm event
        // may race the prompt for a keystroke. The flag stays set until
        // the flow returns and raw mode is re-armed.
        self.pause_input();
        let _pause_guard = crate::tui_host::InputPauseGuard::new(|| self.resume_input());

        let was_raw = ct_terminal::is_raw_mode_enabled().unwrap_or(false);
        if was_raw {
            let _ = ct_terminal::disable_raw_mode();
            // The prompts read cooked lines: with bracketed paste on, a
            // pasted key arrives wrapped in ESC[200~ ... ESC[201~, and focus
            // reporting injects ESC[I / ESC[O into the line.
            let _ = rightkit_terminal_ui::crossterm::execute!(
                std::io::stdout(),
                rightkit_terminal_ui::crossterm::event::DisableBracketedPaste,
                rightkit_terminal_ui::crossterm::event::DisableFocusChange
            );
        }
        println!();
        println!(
            "[hint] onboarding is taking over this terminal for the next few prompts. TUI input is paused; keystrokes go to the prompts. '{app} onboard' in a fresh terminal is equivalent.",
            app = crate::host_identity::app()
        );
        println!();
        let _ = std::io::stdout().flush();

        // `execute_command` is sync inside the session's async runtime, so
        // the async flow runs on a dedicated thread with its own
        // current-thread runtime (a nested `block_on` on the ambient
        // runtime would panic).
        let outcome = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("failed to build onboarding runtime")
                .block_on(async {
                    let mut io = TerminalIo;
                    let config = load_current_config();
                    let backend = rightkit_llm::agent_providers::OsKeyStore;
                    let state = detect_from_config_with_native_auth(&backend, &config).await;
                    if state.needs_onboarding() {
                        io.write(&format!(
                            "{} needs provider configuration before it can run a turn.\n",
                            rightkit_agent_config::app_name()
                        ));
                    } else {
                        io.write(&format!(
                            "{} already has a working configuration — onboarding will confirm before changing anything.\n",
                            rightkit_agent_config::app_name()
                        ));
                    }
                    run_onboarding(
                        &state,
                        &backend,
                        &RealReadinessRunner,
                        &ConfigPersister,
                        &mut io,
                    )
                    .await
                })
        })
        .join()
        .unwrap_or(OnboardOutcome::Failed {
            detail: "onboarding thread panicked".to_string(),
        });

        match outcome {
            OnboardOutcome::Completed { provider, model } => {
                // P1-10: successful onboarding must update provider/model
                // used by later turns in the same TUI process.
                if let Ok(mut turn_model) = self.turn_model.lock() {
                    turn_model.request_switch_for_next_turn(
                        provider.clone(),
                        model.clone(),
                        rightkit_agent_orchestration::coding::PrefixChangeReason::UserRequestedSwitch,
                    );
                }
                println!("Onboarding complete — next turns will use {provider}/{model}.");
                println!("The switch applies to turns started after this point.");
            }
            OnboardOutcome::Cancelled => {
                println!("Onboarding cancelled — nothing was changed.");
            }
            OnboardOutcome::Failed { detail } => {
                println!("Onboarding failed: {detail}");
                println!("Nothing was changed. Fix the error and re-run /onboard.");
            }
        }
        let _ = std::io::stdout().flush();
        if was_raw {
            let _ = ct_terminal::enable_raw_mode();
            // Mirror `rightkit_terminal_ui::terminal::session::set_modes`.
            let _ = rightkit_terminal_ui::crossterm::execute!(
                std::io::stdout(),
                rightkit_terminal_ui::crossterm::event::EnableBracketedPaste
            );
            #[cfg(not(windows))]
            let _ = rightkit_terminal_ui::crossterm::execute!(
                std::io::stdout(),
                rightkit_terminal_ui::crossterm::event::EnableFocusChange
            );
        }
    }

    /// Take the exclusive tty with a bounded acknowledgement. A dead
    /// reader must degrade interaction rather than freezing TUI forever.
    pub(in super::super) fn pause_input(&self) {
        if let Ok(handle) = self.input_pause_handle.lock() {
            if let Some(pause) = handle.as_ref() {
                if !pause.request_with_deadline(std::time::Duration::from_secs(2)) {
                    tracing::warn!(
                        "tui input pause acknowledgement timed out; continuing degraded"
                    );
                }
            }
        }
        // Record that a drain is owed: the drive loop is blocked while this
        // host surface runs, so it cannot drain the stale queued events
        // during the pause. It will read this flag when the command
        // returns and drop them then.
        self.input_drain_pending
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Release the acknowledged pause; the TUI reader resumes on its next
    /// cycle.
    pub(in super::super) fn resume_input(&self) {
        if let Ok(handle) = self.input_pause_handle.lock() {
            if let Some(pause) = handle.as_ref() {
                pause.resume();
            }
        }
    }
}

/// Picker row metadata from one session-list row: age from `updatedAt`,
/// workspace short name from `workspaceRoot`, first-message `preview`.
pub(in super::super) fn session_picker_detail(
    row: &serde_json::Value,
    now_secs: i64,
) -> rightkit_terminal_ui::nav::SessionDetail {
    let field = |key: &str| {
        row.get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let root = field("workspaceRoot");
    let workspace = root
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_string();
    rightkit_terminal_ui::nav::SessionDetail {
        age: session_age_label(&field("updatedAt"), now_secs).unwrap_or_default(),
        workspace,
        preview: field("preview"),
        unread: false,
        pinned: false,
        root,
    }
}

/// Human age such as `3h ago`; `None` when the timestamp does not parse.
pub(in super::super) fn session_age_label(updated_at: &str, now_secs: i64) -> Option<String> {
    let then = rfc3339_utc_secs(updated_at)?;
    let delta = (now_secs - then).max(0);
    Some(match delta {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{}m ago", delta / 60),
        3600..=86_399 => format!("{}h ago", delta / 3600),
        _ => format!("{}d ago", delta / 86_400),
    })
}

/// Unix seconds for an RFC 3339 timestamp (optional fraction, then `Z` or a `+hh:mm`/`-hh:mm`
/// offset); `None` when it does not parse.
pub(in super::super) fn rfc3339_utc_secs(ts: &str) -> Option<i64> {
    rightkit_time::DateTime::parse_rfc3339(ts).map(|parsed| parsed.unix_seconds())
}

impl EngineTurnHost {
    pub(in super::super) fn spawn_turn_inner(
        &self,
        prompt: String,
    ) -> tokio::task::JoinHandle<i32> {
        // 1C: a scoped turn admits only with a selected canonical
        // repository scope, and runs against THAT root — not the
        // process cwd. Refuse before any cancellation state is
        // registered so a rejected spawn never poisons the next turn's
        // settle check; the typed refusal renders in the transcript.
        let workspace = self.active_workspace_root();
        let Some(workspace) = workspace else {
            self.enqueue_text(&format!(
                "This folder can't be opened as a workspace (home or drive root). \
                 Launch {app} inside a project folder, or run `/repo <path>`.",
                app = rightkit_agent_config::app_name()
            ));
            return tokio::spawn(async move { 0 });
        };
        if self.no_model_selected() {
            self.enqueue_text("No model selected — choose one to run this prompt.");
            *self
                .picker_request
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(crate::tui_host::PickerRequest::Model);
            return tokio::spawn(async move { 0 });
        }
        let control = {
            let mut previous = self
                .turn_cancellation
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(previous) = previous.as_ref() {
                if let Err(error) = previous.require_settled() {
                    return tokio::spawn(async move {
                        // Raw stderr would corrupt the live viewport;
                        // the turn's non-zero exit surfaces through
                        // wait_turn, so the error goes to the trace log.
                        tracing::warn!("{error}");
                        1
                    });
                }
            }
            let control = super::super::RunCancellation::new();
            *previous = Some(control.clone());
            // Lower bound for `/diff turn`: receipts captured from here on.
            // Set only once the turn is admitted, so a rejected spawn never
            // hides the running turn's receipts.
            *LAST_TURN_START
                .lock()
                .unwrap_or_else(|error| error.into_inner()) =
                Some(rightkit_agent_engine_protocol::now_iso());
            control
        };
        let session_id = {
            let id = self
                .active_session_id
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if id.is_empty() {
                self.session_id.clone()
            } else {
                id.clone()
            }
        };
        let (provider, model, change) = {
            // A pending route selection (made with no durable session)
            // commits at this turn's admission: queue it on the
            // SessionTurnModel so `begin_turn` attributes it as one
            // boundary change, then hand the effort to the create body.
            let pending = self
                .pending_route
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let mut model = self.turn_model.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((model_id, provider_id, effort_id)) = pending {
                if !model_id.is_empty() {
                    let provider_id = if provider_id.is_empty() {
                        model.provider_id().to_string()
                    } else {
                        provider_id
                    };
                    model.request_switch_for_next_turn(
                        provider_id,
                        model_id,
                        rightkit_agent_orchestration::coding::PrefixChangeReason::UserRequestedSwitch,
                    );
                }
                if let Some(level) = effort_id {
                    *self
                        .selected_effort
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(level);
                }
            }
            let change = model.begin_turn();
            // Admission consumes pending choices. Keep that admitted route
            // as the next chat's default even without an enrolled repository.
            if !model.model_id().is_empty() {
                self.committed_route_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .model = Some(model.model_id().to_string());
            }
            *self
                .committed_provider
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(model.provider_id().to_string());
            (
                model.provider_id().to_string(),
                model.model_id().to_string(),
                change,
            )
        };
        if let Some(change) = change {
            tracing::info!(
                operation = "prefix_change",
                session_id = %change.session_id,
                turn_index = change.turn_index,
                previous_provider_id = change.previous_provider_id.as_deref().unwrap_or(""),
                previous_model_id = change.previous_model_id.as_deref().unwrap_or(""),
                new_provider_id = %change.new_provider_id,
                new_model_id = %change.new_model_id,
                reason = ?change.reason,
                "active model changed; prompt-cache prefix will break"
            );
        }
        let model_for_turn = if model.is_empty() { None } else { Some(model) };
        // Vendor-CLI routes (`claude-code/*`, `antigravity/*`) bypass the
        // session-execution host entirely: turns run through the vendor's
        // installed CLI and their normalized events are projected into
        // the same `host_events` render queue this host drains.
        if let Some(vendor_kind) =
            rightkit_agents::driver_host::vendor_cli::VendorCli::from_provider_id(&provider)
        {
            let events = std::sync::Arc::clone(&self.host_events);
            let conversations = std::sync::Arc::clone(&self.vendor_conversations);
            let permission_mode = self.current_permission_mode();
            let effort = self.admit_effort();
            // The vendor's program never sees a `!{cmd}` the user typed: it runs here, under this
            // host's shell policy and approval card, as on every other route.
            let staged = take_staged_inline_prompt(&prompt);
            return tokio::spawn(async move {
                let Some(prompt) = expand_staged_prompt(
                    prompt,
                    staged,
                    permission_mode,
                    &workspace,
                    &events,
                    &control,
                )
                .await
                else {
                    control.settled();
                    return 0;
                };
                let code = super::super::run_vendor_turn(
                    vendor_kind,
                    super::super::VendorTurn {
                        effort,
                        model: model_for_turn,
                        workspace,
                        prompt,
                        session_id,
                        permission_mode,
                    },
                    events,
                    conversations,
                    control.clone(),
                )
                .await;
                control.settled();
                code
            });
        }
        // 1E: an explicit `/effort` selection commits at this turn's
        // admission via the session-create body; afterwards the session's
        // committed effort is re-asserted on later turns. Model pending
        // state was already consumed above before `begin_turn`.
        let effort = self.admit_effort();
        let mut args = build_turn_args(
            prompt,
            &session_id,
            &provider,
            model_for_turn.as_deref(),
            Some(workspace),
            effort,
            true,
        );
        args.permission_mode = Some(self.current_permission_mode());
        let _ = apply_chat_preset_parts(&session_id, &mut args);
        // #132: a custom command's `allowed-tools` / `model` apply to its own turn only.
        {
            let mut pending = self
                .pending_command_turn
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(overrides) = pending.as_ref() {
                if overrides.apply(
                    &args.prompt,
                    &mut args.allowed_tools,
                    &mut args.tools,
                    &mut args.model,
                ) {
                    *pending = None;
                }
            }
        }
        // A pasted or dropped image file path attaches that image to this turn.
        args.image = crate::tui_image_input::image_paths_in_prompt(
            &args.prompt,
            args.workspace.as_deref().map(std::path::Path::new),
        );
        // A typed prompt with `!{cmd}` markers is expanded inside the turn task, so a card the
        // expansion raises can be answered while the loop keeps running.
        let inline_prompt = take_staged_inline_prompt(&args.prompt);
        let inline_mode = self.current_permission_mode();
        let inline_workspace = args.workspace.clone().unwrap_or_default();
        let readiness_tx = self.readiness_tx.clone();
        let wait_control = control.clone();
        let failure_events = std::sync::Arc::clone(&self.host_events);
        tokio::spawn(async move {
            match expand_staged_prompt(
                std::mem::take(&mut args.prompt),
                inline_prompt,
                inline_mode,
                &inline_workspace,
                &failure_events,
                &wait_control,
            )
            .await
            {
                Some(expanded) => args.prompt = expanded,
                None => {
                    wait_control.settled();
                    return 0;
                }
            }
            // KRN defect #4: await REAL context readiness before this
            // turn is admitted, instead of blocking the first message
            // on a synchronous connect inside admission. Cancellable:
            // a cancel arriving during this wait resolves promptly and
            // never touches `run_session`. Cheap once warm-up already
            // succeeded (shares the same single-flight cache). A no-op
            // under explicit ServiceHost selection, which never builds
            // an InlineHost at all.
            if !crate::main_runtime::service_host_explicitly_selected() {
                tokio::select! {
                    result = ensure_inline_context_ready(&readiness_tx) => {
                        if let Err(error) = result {
                            tracing::warn!("{error}");
                            // Never fail silently: the turn is refused
                            // before admission, so say why in the transcript.
                            if let Ok(mut queue) = failure_events.lock() {
                                queue.push_back(
                                    rightkit_terminal_ui::transcript::timeline::DaemonEvent::System {
                                        text: format!("Turn not started: {error}"),
                                    },
                                );
                            }
                            wait_control.settled();
                            return 1;
                        }
                    }
                    _ = wait_control.cancelled() => {
                        wait_control.settled();
                        return 0;
                    }
                }
            }
            super::super::run_session_controlled(args, control).await
        })
    }

    pub(in super::super) async fn execute_command_inner(&self, name: &str, rest: &str) -> bool {
        if name == "login" || name == "logout" {
            if !matches!(rest.trim(), "github" | "github --open") {
                self.enqueue_text("usage: /login github [--open] | /logout github");
            } else if name == "logout" {
                match crate::github_signin::sign_out() {
                    Ok(()) => self.enqueue_text("GitHub sign-in removed."),
                    Err(error) => self.enqueue_text(&format!("GitHub sign-out failed: {error}")),
                }
            } else {
                self.execute_github_sign_in(rest.trim() == "github --open")
                    .await;
            }
            return false;
        }
        if name == "/quit" {
            return true;
        }
        if name == "/help" {
            // CR-24 fourth surface: help text is generated by iterating
            // COMMAND_REGISTRY (interactive entries only), never a
            // hand-maintained list. Rendered through the transcript
            // queue, never printed around raw mode.
            self.enqueue_text(&render_registry_help(
                rest.split_whitespace().any(|a| a == "--all"),
            ));
            return false;
        }
        if name == "/config" && rest.trim().is_empty() {
            *self
                .picker_request
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(crate::tui_host::PickerRequest::Config);
            return false;
        }
        if name == "/cd" && rest.trim().is_empty() {
            *self
                .picker_request
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                Some(crate::tui_host::PickerRequest::Repository);
            return false;
        }
        if name == "/session" && (rest.trim().is_empty() || rest.trim() == "list") {
            *self
                .picker_request
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                Some(crate::tui_host::PickerRequest::Sessions);
            return false;
        }
        if name == "/agents" && rest.trim().is_empty() {
            *self
                .picker_request
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(crate::tui_host::PickerRequest::Agents);
            return false;
        }
        if name == "/goal" {
            match crate::tui_host::goal_command(self, rest).await {
                Ok(line) => self.enqueue_text(&line),
                Err(reason) => self.enqueue_text(&reason),
            }
            return false;
        }
        if name == "/theme" || name == "/vim" {
            let (key, value) = if name == "/theme" {
                ("theme", rest.trim().to_string())
            } else {
                (
                    "vim",
                    if rest.trim().is_empty() {
                        if self.tui_settings().vim {
                            "off".to_string()
                        } else {
                            "on".to_string()
                        }
                    } else {
                        rest.trim().to_string()
                    },
                )
            };
            if value.is_empty() {
                self.enqueue_text("usage: /theme <auto|dark|light>");
            } else {
                match self.set_tui_setting(key, &value).await {
                    Ok(line) => self.enqueue_text(&line),
                    Err(reason) => self.enqueue_text(&reason),
                }
            }
            return false;
        }
        if name == "/statusline" {
            let value = rest.trim();
            if value.is_empty() {
                let settings = self.tui_settings();
                let shown = if settings.statusline.is_empty()
                    || settings.statusline.iter().any(|item| item == "all")
                {
                    "all".to_string()
                } else {
                    settings.statusline.join(", ")
                };
                self.enqueue_text(&format!(
                    "Footer items: {}\nShown now: {shown}\nChoose with /statusline cwd,model,ctx or /statusline all.",
                    crate::api::STATUSLINE_ITEMS.join(", ")
                ));
            } else {
                match self.set_tui_setting("statusline", value).await {
                    Ok(line) => self.enqueue_text(&line),
                    Err(reason) => self.enqueue_text(&reason),
                }
            }
            return false;
        }
        if name == "/trust" {
            match crate::tui_host::trust_active_workspace(self).await {
                Ok(line) => self.enqueue_text(&line),
                Err(reason) => self.enqueue_text(&reason),
            }
            return false;
        }
        if name == "/insights" {
            match self.insights().await {
                Ok(report) => self.enqueue_text(&report),
                Err(reason) => self.enqueue_text(&reason),
            }
            return false;
        }
        if name == "/diff" {
            match self.workspace_diff(false).await {
                Ok(diff) => self.enqueue_text(&diff),
                Err(reason) => self.enqueue_text(&reason),
            }
            return false;
        }
        if let Some(mut mode) = permission_mode_for_command(name) {
            // `/plan` toggles: a second `/plan` leaves plan mode for Ask.
            if mode == rightkit_agent_policy::PermissionMode::Plan
                && self.permission_mode() == rightkit_agent_policy::PermissionMode::Plan
            {
                mode = rightkit_agent_policy::PermissionMode::Ask;
            }
            self.store_permission_mode(mode);
            self.enqueue_text(&format!(
                "Permission mode: {} (applies from the next turn).",
                mode.display_label()
            ));
            return false;
        }
        if name == "/permissions" {
            // `/permissions <plan|ask|accept-edits|auto-safe>` sets the mode the way `/plan`, `/ask`, `/auto`
            // do; a bypass spelling is refused here and never reaches the daemon.
            if let Some(word) = rest.split_whitespace().next() {
                match crate::api_permissions::permissions_command_mode(word) {
                    Some(Ok(mode)) => {
                        self.store_permission_mode(mode);
                        self.enqueue_text(&format!(
                            "Permission mode: {} (applies from the next turn).",
                            mode.display_label()
                        ));
                        return false;
                    }
                    Some(Err(())) => {
                        self.enqueue_text(
                            "`/permissions` never selects the mode that skips every approval. Use plan, ask, accept-edits or auto-safe; /yolo is the explicit way to skip approvals.",
                        );
                        return false;
                    }
                    None => {}
                }
            }
        }
        if slash_form(name) == "/preset" {
            self.execute_preset_command(rest).await;
            return false;
        }
        if slash_form(name) == "/side" {
            self.execute_side_command(rest).await;
            return false;
        }
        if name == "/model" {
            if rest.is_empty() {
                // RendererHint::Picker honoured for real: bare `/model`
                // requests the actual ModelPicker over the host's real
                // catalog — not a text menu.
                *self
                    .picker_request
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) =
                    Some(crate::tui_host::PickerRequest::Model);
                return false;
            }
            // `/model <n>` (picker number) and `/model <model-id>` both
            // resolve through the shared catalog projection first, then
            // the single route-authority call.
            match resolve_model_selection(&self.current_route_catalog().await, rest) {
                // The resolved provider rides along as the opaque
                // `provider::model` key — the bare model id alone is
                // ambiguous whenever two providers serve the same model.
                Ok(selection) => match self
                    .select_model(&format!(
                        "{}{ROUTE_SELECTION_SEP}{}",
                        selection.provider, selection.model
                    ))
                    .await
                {
                    Ok(()) => {
                        // A no-repo selection is pending, not committed —
                        // say so honestly.
                        if self.pending_route_label().is_some() {
                            self.enqueue_text(&format!(
                                "Model {} will apply to the next session.",
                                selection.model
                            ));
                        } else {
                            self.enqueue_text(&format!("Model set to {}.", selection.model));
                        }
                    }
                    Err(reason) => self.enqueue_text(&reason),
                },
                Err(reason) => self.enqueue_text(&reason),
            }
            return false;
        }
        if slash_form(name) == "/resume" {
            // Resume in place: the TUI lists recent sessions (or switches
            // straight to `<id>`) and replays the transcript. `--last`
            // and a bare `/resume` both open the list.
            let target = rest.trim();
            let request = if target.is_empty() || target.starts_with("--") {
                crate::tui_host::PickerRequest::Sessions
            } else {
                crate::tui_host::PickerRequest::ResumeSession(target.to_string())
            };
            *self
                .picker_request
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(request);
            return false;
        }
        if name == "/repo" {
            self.execute_repo_command(rest).await;
            return false;
        }
        if name == "/effort" {
            if rest.is_empty() {
                // Bare `/effort` requests the effort picker for the
                // committed model — same real ListPicker surface.
                *self
                    .picker_request
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) =
                    Some(crate::tui_host::PickerRequest::Effort);
                return false;
            }
            match self.select_effort(rest).await {
                Ok(()) => {
                    if self.pending_route_label().is_some() {
                        self.enqueue_text(&format!(
                            "Effort {rest} will apply to the next session."
                        ));
                    } else {
                        self.enqueue_text(&format!("Effort set to {rest}."));
                    }
                }
                Err(reason) => self.enqueue_text(&reason),
            }
            return false;
        }
        if name == "/providers" {
            // `/providers` opens the provider/model visibility manager —
            // same modal discipline as `/model`, persisting toggles to
            // model-visibility.json as they happen.
            *self
                .picker_request
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                Some(crate::tui_host::PickerRequest::Providers);
            return false;
        }
        if name == "/onboard" {
            self.run_onboarding_inline();
            return false;
        }
        // P1-1: every other registered command resolves and gates through
        // the shared registry, and EXECUTES through the host's own
        // command surface — SessionExecutionHost::execute_command, which
        // is the same shared dispatch InlineHost and ServiceHost project.
        // No per-surface executor re-implementation and no daemon
        // discovery on the Inline path.
        let name = slash_form(name);
        let input = if rest.is_empty() {
            name.clone()
        } else {
            format!("{name} {rest}")
        };
        let active: Option<String> = Some({
            let id = self
                .active_session_id
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if id.is_empty() {
                self.session_id.clone()
            } else {
                id.clone()
            }
        });
        // A chat is stored when its first message is sent, and these commands read it: before
        // that they answered with "no live session" and an internal id. Store it now, in the
        // mode the footer shows.
        if matches!(name.as_str(), "/permissions" | "/usage" | "/debug-config") {
            if let (Some(id), Some(root), Ok(host)) = (
                active.as_deref(),
                self.active_workspace_root(),
                super::super::SessionExecutionHost::select().await,
            ) {
                if matches!(host.session_snapshot(id).await, Ok(None)) {
                    let (provider, model, effort) = self.next_repository_route();
                    let mut args = build_turn_args(
                        String::new(),
                        id,
                        &provider,
                        model.as_deref(),
                        Some(root.clone()),
                        effort,
                        true,
                    );
                    args.permission_mode = Some(self.current_permission_mode());
                    if let Err(reason) = host.ensure_session(&args, id, &root).await {
                        self.enqueue_text(&reason);
                        return false;
                    }
                }
            }
        }
        let result = if crate::main_runtime::service_host_explicitly_selected() {
            match self.daemon_client().await {
                Ok(client) => client.execute_slash(&input, active.as_deref()).await,
                Err(reason) => Err(reason),
            }
        } else {
            match super::super::SessionExecutionHost::select().await {
                Ok(host) => host.execute_command(&input, active.as_deref()).await,
                Err(reason) => Err(reason),
            }
        };
        match result {
            Ok(result) => {
                let success = result
                    .get("success")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                let output = result
                    .get("output")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                // A `submit_message` result is normally submitted as a turn by
                // `custom_command_prompt` before this path runs; reaching here means
                // the previous turn had not settled, so say so instead of printing
                // a "Committing…" line that nothing follows.
                let submit = result.get("action").and_then(|a| a.get("submit_message"));
                if submit.is_some_and(serde_json::Value::is_string) {
                    self.enqueue_text(&format!(
                        "{name}: the previous turn is still settling; nothing was started. Run {name} again."
                    ));
                } else if output.is_empty() {
                    self.enqueue_text(&format!("[{}]", if success { "ok" } else { "failed" }));
                } else {
                    self.enqueue_text(output);
                }
            }
            Err(reason) => self.enqueue_text(&reason),
        }
        false
    }

    pub(in super::super) async fn refresh_nav_inner(
        &self,
        nav: &mut rightkit_terminal_ui::nav::NavView,
        turn_in_flight: bool,
    ) {
        // The truthful local label: the resolved model once a turn has
        // bound one, else the configured provider — never "-".
        let local_model = {
            let model = self.turn_model.lock().unwrap_or_else(|e| e.into_inner());
            let m = model.model_id();
            if m.is_empty() {
                // No model chosen yet: "-" is the nav's "unknown" marker,
                // so no provider name masquerades as a model.
                "-".to_string()
            } else {
                m.to_string()
            }
        };
        // ServiceHost keeps its transport projection. InlineHost reads
        // sibling sessions from the same in-process composition/store
        // used by run_session, scoped to this workspace.
        let session_rows = if crate::main_runtime::service_host_explicitly_selected() {
            let Ok(client) = self.daemon_client().await else {
                crate::tui_host::feed_local_stub(nav, turn_in_flight, &local_model);
                return;
            };
            let Ok(rows) = client.list_sessions().await else {
                crate::tui_host::feed_local_stub(nav, turn_in_flight, &local_model);
                return;
            };
            rows
        } else {
            // 1C: navigation is scoped by the SELECTED repository
            // root, not the process cwd — the two can differ after a
            // `/repo` switch and must never silently disagree.
            // An unenrolled folder (context off, no canonical scope)
            // still has real sibling sessions: `active_workspace_root`
            // falls back to the folder the active session runs in.
            let workspace_root = self.active_workspace_root();
            // Without a workspace folder (home / filesystem root) or
            // a readable session store there are no sibling rows,
            // but the active session's own sub-agent roster is
            // still real and must reach the agent tree below — never
            // fall back to the childless local stub here.
            match workspace_root {
                Some(workspace_root) => {
                    super::super::InlineHost::list_sessions_for_workspace(&workspace_root)
                        .await
                        .unwrap_or_default()
                }
                None => Vec::new(),
            }
        };
        let active_id = {
            let id = self
                .active_session_id
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if id.is_empty() {
                self.session_id.clone()
            } else {
                id.clone()
            }
        };

        let mut sessions: Vec<rightkit_terminal_ui::nav::SessionSummary> = Vec::new();
        let mut active_row: Option<&serde_json::Value> = None;
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs() as i64)
            .unwrap_or(0);
        let mut details: std::collections::HashMap<
            String,
            rightkit_terminal_ui::nav::SessionDetail,
        > = std::collections::HashMap::new();
        // Pins and the unread tag (B-cxagentcenter): the session open here counts as seen.
        let mut seen_store = crate::session_seen::load();
        let mut seen_changed = false;
        for row in &session_rows {
            // Root sessions only: rows with a parent are sub-agents, which
            // belong in the agent tree, not the session picker.
            let is_subagent = row
                .get("parentSessionId")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| !s.is_empty());
            if is_subagent {
                continue;
            }
            let id = row
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let name = session_picker_label(row).await.unwrap_or_else(|| {
                if id == active_id {
                    "this session".to_string()
                } else {
                    // A generic title names nothing: show when it
                    // last moved and a short id to pick by.
                    let when = row
                        .get("updatedAt")
                        .or_else(|| row.get("createdAt"))
                        .and_then(serde_json::Value::as_str)
                        .map(|t| t.replace('T', " ").chars().take(16).collect::<String>())
                        .unwrap_or_default();
                    let tail: String = id
                        .chars()
                        .rev()
                        .take(8)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    format!("{when} \u{b7} {tail}").trim().to_string()
                }
            });
            let mut detail = session_picker_detail(row, now_secs);
            let updated_at = row
                .get("updatedAt")
                .or_else(|| row.get("createdAt"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if id == active_id {
                seen_changed |= seen_store.mark_seen(id, updated_at);
            }
            detail.unread = id != active_id
                && seen_store.is_unread(id, updated_at, crate::session_seen::process_start());
            detail.pinned = seen_store.is_pinned(id);
            details.insert(id.to_string(), detail);
            if id == active_id {
                active_row = Some(row);
            }
            sessions.push(rightkit_terminal_ui::nav::SessionSummary {
                id: rightkit_terminal_ui::nav::SessionId(id.to_string()),
                name,
            });
        }
        if seen_changed {
            crate::session_seen::save(&seen_store);
        }
        // The fresh TUI session may not have a durable row until its first
        // turn. Keep it selectable, but never auto-switch to a prior row.
        if sessions.is_empty()
            || (!crate::main_runtime::service_host_explicitly_selected()
                && !sessions.iter().any(|session| session.id.0 == active_id))
        {
            sessions.push(rightkit_terminal_ui::nav::SessionSummary {
                id: rightkit_terminal_ui::nav::SessionId(active_id.clone()),
                name: "this session".to_string(),
            });
        }
        let current = sessions
            .iter()
            .find(|s| s.id.0 == active_id)
            .cloned()
            .unwrap_or_else(|| sessions.first().cloned().unwrap());

        // Agent tree: the active session is the root; its roster rows are
        // its sub-agents (model, state, elapsed cost from the daemon),
        // and each sub-agent's roster is folded in recursively so the
        // tree spans the full daemon hierarchy, not one level (P1-5).
        let mut children: Vec<rightkit_terminal_ui::nav::AgentNode> = Vec::new();
        // The agent tree reads rosters through the shared
        // `SessionExecutionHost` seam (`get_session_agents`): InlineHost
        // serves its composed state's roster in-process, ServiceHost the
        // same roster through the client transport — one owner, both
        // host kinds.
        // `select_if_ready`: nav refresh runs on the terminal loop and
        // must never wait on a context build; no state, no roster.
        if let Some(host) = super::super::SessionExecutionHost::select_if_ready() {
            if let Ok(roster) = host.get_session_agents(&active_id).await {
                for row in roster {
                    let sub_id = row
                        .get("subSessionId")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if sub_id.is_empty() {
                        continue;
                    }
                    let mut node = agent_node_from_roster(&row, sub_id.clone());
                    // Recurse into the sub-agent's own roster. Depth is
                    // bounded by AGENT_TREE_MAX_DEPTH AND by the ancestor
                    // `seen` guard — a cyclic roster (a session listing an
                    // ancestor as its own descendant) terminates instead
                    // of recursing forever.
                    let mut seen: Vec<String> = vec![active_id.clone()];
                    build_agent_subtree(&host, &sub_id, &mut seen, &mut node).await;
                    children.push(node);
                }
            }
        }
        let root_model = active_row
            .and_then(|r| r.get("model").and_then(serde_json::Value::as_str))
            .filter(|model| !model.is_empty())
            .unwrap_or(&local_model)
            .to_string();
        self.keeps_warm.store(
            active_row
                .and_then(|r| r.get("keepWarm").and_then(serde_json::Value::as_bool))
                .unwrap_or(false),
            std::sync::atomic::Ordering::Relaxed,
        );
        let root_cost_billed = active_row
            .and_then(|r| r.get("costBilled").and_then(serde_json::Value::as_bool))
            .unwrap_or(false);
        let root_cost = active_row
            .and_then(|r| r.get("costUsd").and_then(serde_json::Value::as_f64))
            .map(|c| {
                if root_cost_billed {
                    format!("${c:.4} billed")
                } else {
                    format!("${c:.4}")
                }
            })
            .unwrap_or_default();
        let root_state = if turn_in_flight {
            rightkit_terminal_ui::nav::AgentState::Running
        } else {
            rightkit_terminal_ui::nav::AgentState::Done
        };
        nav.set_sessions(sessions, Some(current));
        nav.set_session_details(details);
        nav.set_tree(rightkit_terminal_ui::nav::AgentNode {
            id: rightkit_terminal_ui::nav::AgentId(active_id.clone()),
            name: "root agent".to_string(),
            model: root_model,
            elapsed_cost: root_cost,
            state: root_state,
            children,
        });
    }

    pub(in super::super) async fn switch_session_inner(
        &self,
        id: &rightkit_terminal_ui::nav::SessionId,
    ) -> Result<(), String> {
        // Detach, not cancel (invariant AK): re-point the active session
        // so future turns target it; the tree being left keeps running.
        // The durable row is read and VALIDATED FIRST — active session,
        // turn model and selected repository commit together only once
        // the target session's scope is proven. A missing/unreadable row
        // or an invalid restored root leaves every local field as it was:
        // the previous session's repository must never serve the session
        // being entered (the cross-scope defect this ordering removes).
        // There is no cwd fallback and no re-enrollment.
        let host = super::super::SessionExecutionHost::select()
            .await
            .map_err(|reason| format!("session host unavailable: {reason}"))?;
        let row = host
            .session_snapshot(&id.0)
            .await
            .map_err(|reason| format!("session scope could not be read: {reason}"))?;
        let restored = row.as_ref().map(session_snapshot_route);
        // The durable row is authoritative for scope; the in-process
        // root map only backs a session this host just created whose
        // row may not be listed yet.
        let recorded_root = restored
            .as_ref()
            .and_then(|restored| restored.workspace_root.clone())
            .or_else(|| {
                self.session_roots
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&id.0)
                    .cloned()
            });
        let Some(root) = recorded_root else {
            return Err(format!(
                "session {} has no durable repository scope; it was not selected",
                id.0
            ));
        };
        // D18: with context unavailable no repository enrolls, but the
        // session's recorded folder is still a real project — enter it
        // unscoped (its root rides `session_roots`), never refuse it.
        let scope: Option<SelectedRepository> = match resolve_repository_selection(&root) {
            Ok(scope) => Some(scope),
            Err(_) if is_workspace_candidate(std::path::Path::new(&root)) => None,
            Err(reason) => {
                return Err(format!(
                    "session {} repository scope is invalid: {reason}",
                    id.0
                ));
            }
        };
        // Restore the committed route from the SAME durable snapshot:
        // model, provider and effort belong to the session being
        // entered — never inherited from the session being left.
        let (restored_provider, restored_model, restored_effort) = restored
            .map(|restored| (restored.provider_id, restored.model, restored.effort))
            .unwrap_or_default();
        let restored_provider = match (restored_provider, restored_model.as_deref()) {
            (provider @ Some(_), _) => provider,
            // A legacy row proving a model but no provider id resolves
            // ONLY through a uniquely-named route in the shared catalog.
            // Ambiguity or absence is a typed refusal BEFORE any local
            // state moves — a restored model is never paired with the
            // prior session's provider.
            (None, Some(model)) => {
                match unique_route_provider(&self.current_route_catalog().await, model) {
                    Some(provider) => Some(provider),
                    None => {
                        return Err(format!(
                            "session {} durable model '{model}' has no recorded provider \
                             and no unique catalog route resolves one; it was not selected",
                            id.0
                        ));
                    }
                }
            }
            (None, None) => None,
        };
        // The next poll replays the target's newest stored page into the cleared transcript, not its whole
        // history: the cursor starts just below that page and the view pages older history from its first
        // seq in the reader. With no readable page the whole history replays, as before.
        let newest_page = host
            .fetch_history(
                &id.0,
                i64::MAX,
                rightkit_agent_engine_storage::RESUME_PAGE_ROWS,
            )
            .await
            .ok()
            .and_then(|page| {
                page.as_array().cloned().or_else(|| {
                    page.get("events")
                        .and_then(serde_json::Value::as_array)
                        .cloned()
                })
            });
        let floor = newest_page.as_ref().and_then(|events| {
            let oldest = events
                .iter()
                .map(daemon_event_seq_of)
                .filter(|seq| *seq > 0)
                .min()?;
            Some((
                oldest,
                events.len() < rightkit_agent_engine_storage::RESUME_PAGE_ROWS || oldest <= 1,
            ))
        });
        {
            let mut cursors = self
                .timeline_cursors
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match floor {
                Some((oldest, _)) => cursors.insert(id.0.clone(), oldest - 1),
                None => cursors.remove(&id.0),
            };
        }
        *self.resume_floor.lock().unwrap_or_else(|e| e.into_inner()) = floor;
        // All durable reads resolved — commit local state as one unit.
        *self
            .active_session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = id.0.clone();
        *self
            .selected_repository
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = scope.clone();
        self.session_roots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                id.0.clone(),
                scope
                    .as_ref()
                    .map(|scope| scope.root.clone())
                    .unwrap_or(root),
            );
        {
            let mut committed = self
                .committed_route_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // Absent durable fields RESET the corresponding committed
            // field — assigning only `Some` values would leak the
            // previous session's effort/model into this one.
            committed.model = restored_model.clone();
            committed.effort = restored_effort;
        }
        *self
            .committed_provider
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = restored_provider.clone();
        // A route parked for the old session must not leak into the
        // session being entered.
        *self.pending_route.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let mut turn_model = self.turn_model.lock().unwrap_or_else(|e| e.into_inner());
        // The turn model is rebuilt from the durable route outright:
        // attribution now reflects the session being entered, and no
        // provider/model from the session being left survives. A row
        // with no durable route falls back to the host's configured
        // default provider with an empty model — never the previous
        // session's pair.
        *turn_model = rightkit_agent_orchestration::coding::SessionTurnModel::new(
            id.0.clone(),
            restored_provider.unwrap_or_else(|| self.provider.clone()),
            restored_model.unwrap_or_default(),
        );
        Ok(())
    }
}

#[cfg(test)]
mod session_view_tests {
    use super::*;

    #[test]
    fn live_shell_output_goes_on_past_the_first_64_kib() {
        let delta = |text: String| {
            let event =
                serde_json::json!({"$kind": "toolOutputDelta", "callId": "c", "text": text});
            match daemon_event_to_timeline_event(&event) {
                Some(rightkit_terminal_ui::transcript::timeline::DaemonEvent::ToolUpdated {
                    output_preview,
                    ..
                }) => output_preview,
                other => panic!("not a tool update: {other:?}"),
            }
        };
        delta("x".repeat(64 * 1024));
        assert_eq!(delta("last line".into()), "last line");
    }

    #[test]
    fn continue_in_a_workspace_passes_over_sessions_of_another() {
        let here = tempfile::tempdir().unwrap();
        let there = tempfile::tempdir().unwrap();
        let row = serde_json::json!({"workspaceRoot": there.path().to_str().unwrap()});
        assert!(!row_is_in_workspace(&row, here.path().to_str().unwrap()));
        assert!(row_is_in_workspace(&row, there.path().to_str().unwrap()));
    }

    #[tokio::test]
    async fn a_chosen_effort_lasts_in_its_chat_and_is_not_left_pending() {
        let host = EngineTurnHost::new("s".into(), "p".into(), true, true);
        *host.selected_effort.lock().unwrap() = Some("high".into());
        assert_eq!(host.admit_effort().as_deref(), Some("high"));
        assert!(host.selected_effort.lock().unwrap().is_none());
        assert_eq!(host.admit_effort().as_deref(), Some("high"));
        host.committed_route_state.lock().unwrap().effort = Some("low".into());
        assert_eq!(host.admit_effort().as_deref(), Some("low"));
    }

    #[tokio::test]
    async fn stop_cancels_the_chat_turn_when_the_sub_agent_turn_did_not_settle() {
        let host = EngineTurnHost::new("s".into(), "p".into(), true, true);
        let agent = super::super::super::RunCancellation::new();
        agent
            .completion
            .send_replace(Some(Err("feed ended".into())));
        let chat = super::super::super::RunCancellation::new();
        chat.settled();
        *host.agent_turn.lock().unwrap() = Some(agent);
        *host.turn_cancellation.lock().unwrap() = Some(chat.clone());
        let stopped = crate::tui_host::TurnHost::cancel_turn(&host).await;
        assert!(stopped.is_err());
        assert!(chat.requested.is_cancelled());
    }

    #[tokio::test]
    async fn a_stop_that_gave_up_waiting_still_holds_the_sub_agent_turn() {
        let host = EngineTurnHost::new("s".into(), "p".into(), true, true);
        let agent = super::super::super::RunCancellation::new();
        *host.agent_turn.lock().unwrap() = Some(agent.clone());
        let gave_up = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            crate::tui_host::TurnHost::cancel_turn(&host),
        )
        .await;
        assert!(gave_up.is_err());
        assert!(host.agent_turn.lock().unwrap().is_some());
        agent.settled();
        assert!(crate::tui_host::TurnHost::cancel_turn(&host).await.is_ok());
        assert!(host.agent_turn.lock().unwrap().is_none());
    }

    #[test]
    fn a_delta_of_another_chat_is_not_shown_in_this_one() {
        let now = std::time::Instant::now();
        let delta = |session: &str| (now, serde_json::json!({"sessionId": session, "seq": 1}));
        let mut pending = vec![delta("a"), delta("b")];
        let ready = ready_projections(&mut pending, "b", 1);
        assert_eq!(ready, vec![delta("b").1]);
        assert!(pending.is_empty());
    }

    #[test]
    fn a_declared_route_takes_a_model_it_does_not_list() {
        let catalog = vec![CatalogRoute {
            provider: "gw".into(),
            model: "a".into(),
            display_name: "A".into(),
            selectable: true,
            availability_note: None,
            is_default: true,
            capability: None,
        }];
        let route = resolve_picker_route(&catalog, "gw::b", None).unwrap();
        assert_eq!((route.provider.as_str(), route.model.as_str()), ("gw", "b"));
        assert!(resolve_picker_route(&catalog, "other::b", None).is_err());
    }
}
