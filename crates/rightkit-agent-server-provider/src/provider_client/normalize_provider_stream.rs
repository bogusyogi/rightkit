use super::*;

/// Apply the same terminal content policy to every streaming provider path as
/// the completed path: inline `<think>` blocks are removed from visible text,
/// inline reasoning is combined with provider reasoning, and reasoning-only
/// turns are rejected unless a tool call exists. Visible text remains live;
/// only a possible marker tail and reasoning normalization are deferred.
pub(super) fn normalize_provider_stream(
    inner: rightkit_llm::agent_providers::ProviderResponseStream,
) -> rightkit_llm::agent_providers::ProviderResponseStream {
    Box::pin(async_stream::try_stream! {
        futures_util::pin_mut!(inner);
        let mut normalizer = IncrementalContentNormalizer::default();
        let mut streamed_provider_reasoning = false;
        while let Some(item) = inner.next().await {
            match item? {
                rightkit_llm::agent_providers::ProviderStreamEvent::Text(chunk) => {
                    let visible = normalizer.push_text(&chunk);
                    if !visible.is_empty() {
                        yield rightkit_llm::agent_providers::ProviderStreamEvent::Text(visible);
                    }
                }
                rightkit_llm::agent_providers::ProviderStreamEvent::Reasoning(chunk) => {
                    // Provider reasoning is forwarded as it arrives so it
                    // precedes the answer it led to; only inline `<think>`
                    // reasoning has to wait for the end of the stream.
                    normalizer.push_provider_reasoning(&chunk);
                    streamed_provider_reasoning = true;
                    yield rightkit_llm::agent_providers::ProviderStreamEvent::Reasoning(chunk);
                }
                rightkit_llm::agent_providers::ProviderStreamEvent::ToolCall(call) => {
                    normalizer.note_tool_call();
                    yield rightkit_llm::agent_providers::ProviderStreamEvent::ToolCall(call);
                }
                rightkit_llm::agent_providers::ProviderStreamEvent::Usage {
                    prompt_tokens,
                    completion_tokens,
                    cache_read_tokens,
                    cache_creation_tokens,
                } => {
                    yield rightkit_llm::agent_providers::ProviderStreamEvent::Usage {
                        prompt_tokens,
                        completion_tokens,
                        cache_read_tokens,
                        cache_creation_tokens,
                    };
                }
                rightkit_llm::agent_providers::ProviderStreamEvent::UsageDetail { reasoning_tokens } => {
                    yield rightkit_llm::agent_providers::ProviderStreamEvent::UsageDetail { reasoning_tokens };
                }
                rightkit_llm::agent_providers::ProviderStreamEvent::UsageCost { cost_usd } => {
                    yield rightkit_llm::agent_providers::ProviderStreamEvent::UsageCost { cost_usd };
                }
                rightkit_llm::agent_providers::ProviderStreamEvent::RateLimit(limit) => {
                    yield rightkit_llm::agent_providers::ProviderStreamEvent::RateLimit(limit);
                }
                partial @ rightkit_llm::agent_providers::ProviderStreamEvent::ToolArgumentsPartial { .. } => {
                    yield partial;
                }
                rightkit_llm::agent_providers::ProviderStreamEvent::Finished(reason) => {
                    if is_refusal_finish(&reason) && !normalizer.produced_output() {
                        Err(ProviderError::Provider(MODEL_REFUSAL_MESSAGE.into()))?;
                    }
                    let (text, reasoning) = normalizer
                        .finish(is_output_limit_finish(&reason))
                        .map_err(|message| ProviderError::Provider(message.into()))?;
                    if !text.is_empty() {
                        yield rightkit_llm::agent_providers::ProviderStreamEvent::Text(text);
                    }
                    // Provider reasoning already went out live; the remainder
                    // is the inline `<think>` text it did not carry.
                    let reasoning = if streamed_provider_reasoning {
                        normalizer.inline_reasoning_only()
                } else {
                        reasoning
                    };
                    if let Some(reasoning) = reasoning {
                        yield rightkit_llm::agent_providers::ProviderStreamEvent::Reasoning(reasoning);
                    }
                    yield rightkit_llm::agent_providers::ProviderStreamEvent::Finished(reason);
                    return;
                }
            }
        }
    })
}

/// Whether `messages` ask for the summary of a compaction (the engine's summarizer request).
pub(crate) fn is_summary_request(messages: &[TranscriptMessage]) -> bool {
    matches!(
        messages.first(),
        Some(TranscriptMessage::System { id, .. }) if id == "compaction-system"
    )
}

#[async_trait]
impl LlmClient for ProviderLlmClient {
    async fn complete(&self, messages: &[TranscriptMessage]) -> Result<LlmResponse, String> {
        self.complete_with_metadata(messages, &LlmRequestMetadata::default())
            .await
    }

    async fn complete_with_metadata(
        &self,
        messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
    ) -> Result<LlmResponse, String> {
        let wire: Vec<serde_json::Value> = messages.iter().filter_map(transcript_to_wire).collect();
        let (tool_defs, request_metadata, _lineage) =
            self.prepare_turn_metadata(messages, metadata)?;
        let request_authority = self.request_authority_binding(metadata)?;
        let submission_observer = self.submission_observer();

        let (turn, billed_route, reservation) = match &self.inner {
            ProviderClientInner::Static(client) => (
                self.configure_openai_client(OpenAiCompatClient::clone(client), metadata)?
                    .complete_with_tools_metadata(wire, tool_defs, &request_metadata)
                    .await
                    .map_err(|e| llm_error_message(&e))?,
                None,
                None,
            ),
            ProviderClientInner::Direct {
                route,
                updates,
                scheduler,
                active_requests,
            } => {
                let _active = ActiveInferenceGuard::new(active_requests);
                let route = current_inference_route(route, updates).await;
                let _permit = scheduler
                    .acquire(
                        &route.selection.connection_id,
                        route.selection.route_policy_id.as_deref(),
                    )
                    .await
                    .map_err(str::to_string)?;
                let direct = route
                    .direct_connection
                    .as_ref()
                    .ok_or_else(|| "direct connection state unavailable".to_string())?;
                let addresses = crate::inference_runtime::resolved_direct_addresses(direct)
                    .await
                    .map_err(|error| error.code().to_string())?;
                let auth_header = route.auth_header_name.as_ref().and_then(|name| {
                    route.auth_secret.as_ref().map(|secret| {
                        let value = if name.eq_ignore_ascii_case("authorization") {
                            format!("Bearer {secret}")
                        } else {
                            secret.clone()
                        };
                        (name.clone(), value)
                    })
                });
                let completed = match route.selection.protocol {
                    crate::inference_runtime::InferenceProtocol::OpenaiCompatible => {
                        self.configure_openai_client(
                            OpenAiCompatClient::new_direct(
                                route.selection.model_id.clone(),
                                route.endpoint.clone(),
                                auth_header,
                                route.public_headers.clone(),
                                &addresses,
                            ),
                            metadata,
                        )?
                        .complete_with_tools_metadata(wire, tool_defs, &request_metadata)
                        .await
                    }
                    crate::inference_runtime::InferenceProtocol::AnthropicCompatible => {
                        let client = self.configure_anthropic_client(
                            AnthropicCompatClient::new_direct(
                                route.selection.model_id.clone(),
                                route.endpoint.clone(),
                                auth_header,
                                route.public_headers.clone(),
                                &addresses,
                            ),
                            metadata,
                        )?;
                        // The native client names deferred tools itself.
                        let client = if is_summary_request(messages) {
                            client.with_deferred_tools(Vec::new())
                        } else {
                            client
                        };
                        client
                            .complete_with_tools(
                                wire,
                                tool_defs,
                                request_metadata.max_output_tokens,
                            )
                            .await
                    }
                }
                .map_err(|error| llm_error_message(&error))?;
                (completed, None, None)
            }
            ProviderClientInner::Dynamic { route, admission } => {
                // Register under the route-update gate BEFORE the route is
                // captured inside `attempt_dynamic_route`: the updater holds
                // the same gate across its busy check and durable commit, so
                // a PATCH can never interleave between capture and dispatch.
                // The gate is released immediately; `_active` alone is held
                // across the request.
                let _active = acquire_dynamic_route_admission(admission).await;
                let request_bytes = encoded_bytes(&wire) + encoded_bytes(&tool_defs);
                let (turn, attempt_route, reservation) = attempt_dynamic_route(
                    self.lineage_budget.as_ref(),
                    request_bytes,
                    request_metadata.max_output_tokens,
                    route,
                    AttemptWiring {
                        request_authority,
                        submission_observer,
                        // A summary request names no tool, deferred ones included.
                        options: if is_summary_request(messages) {
                            AnthropicOptions {
                                deferred_tools: DeferredTools(None),
                                ..self.anthropic_options(metadata)
                            }
                        } else {
                            self.anthropic_options(metadata)
                        },
                        thinking_flip: self.thinking_flip(metadata),
                    },
                    |client| {
                        let wire = wire.clone();
                        let tool_defs = tool_defs.clone();
                        let request_metadata = &request_metadata;
                        async move {
                            client
                                .complete_with_tools_metadata(wire, tool_defs, request_metadata)
                                .await
                        }
                    },
                )
                .await?;
                self.publish_active_compaction_policy(&attempt_route.model_id);
                (turn, Some(attempt_route), reservation)
            }
        };

        if let Some(reservation) = reservation {
            let actual_microusd = billed_route
                .as_ref()
                .map(|route| {
                    priced_turn_cost_microusd(
                        route,
                        turn.prompt_tokens,
                        turn.completion_tokens,
                        turn.cache_read_tokens,
                        turn.cache_creation_tokens,
                    )
                })
                .unwrap_or(0);
            reservation.reconcile_microusd(actual_microusd);
        }

        if is_refusal_finish(&turn.finish_reason)
            && turn.text.trim().is_empty()
            && turn.tool_calls.is_empty()
        {
            return Err(MODEL_REFUSAL_MESSAGE.to_string());
        }
        let (text, reasoning) = sanitize_provider_content(
            turn.text,
            turn.reasoning,
            !turn.tool_calls.is_empty()
                || is_output_limit_finish(&turn.finish_reason)
                // A request for no output (the idle cache ping) is answered with usage alone.
                || request_metadata.max_output_tokens == Some(0),
        )?;

        Ok(LlmResponse {
            text,
            reasoning,
            tool_calls: turn.tool_calls,
            finish_reason: turn.finish_reason,
            prompt_tokens: turn.prompt_tokens,
            completion_tokens: turn.completion_tokens,
            cache_read_tokens: turn.cache_read_tokens,
            cache_creation_tokens: turn.cache_creation_tokens,
        })
    }

    async fn stream_with_metadata(
        &self,
        messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
    ) -> Result<LlmResponseStream, String> {
        let wire: Vec<serde_json::Value> = messages.iter().filter_map(transcript_to_wire).collect();
        let (tool_defs, request_metadata, _lineage) =
            self.prepare_turn_metadata(messages, metadata)?;
        let request_authority = self.request_authority_binding(metadata)?;
        let submission_observer = self.submission_observer();

        let provider_stream = match &self.inner {
            ProviderClientInner::Static(client) => self
                .configure_openai_client(OpenAiCompatClient::clone(client), metadata)?
                .stream_with_tools_metadata(wire, tool_defs, &request_metadata)
                .await
                .map_err(|error| llm_error_message(&error))?,
            ProviderClientInner::Dynamic { route, admission } => {
                // CR-09/CR-11: use the stream-specific counterpart to the
                // completed route loop. It performs the same reservation and
                // fallback selection, then keeps later routes available for a
                // pre-emission mid-stream failure.
                //
                // Route-update admission is acquired BEFORE the route is
                // captured (below and again inside
                // `dynamic_stream_with_fallback`), released immediately, and
                // the active-request guard is moved into the returned stream
                // wrapper so the counter stays non-zero for the stream's full
                // lifetime — error, drop, or cancel included — exactly like
                // the Direct arm below.
                let active = acquire_dynamic_route_admission(admission).await;
                let initial_model_id = lock_recover(route, "route").model_id.clone();
                self.publish_active_compaction_policy(&initial_model_id);
                // The stream-specific state machine keeps fallback routes
                // available after headers arrive, but only before any text,
                // reasoning, or tool call has been emitted. It also owns the
                // lineage reservation so a failed pre-emission attempt cannot
                // reconcile usage against the wrong model.
                let stream = dynamic_stream_with_fallback(
                    self.lineage_budget.as_ref(),
                    route,
                    wire,
                    tool_defs,
                    request_metadata,
                    AttemptWiring {
                        request_authority,
                        submission_observer,
                        options: self.anthropic_options(metadata),
                        thinking_flip: self.thinking_flip(metadata),
                    },
                )
                .await?;
                match active {
                    Some(active) => {
                        let wrapped: rightkit_llm::agent_providers::ProviderResponseStream =
                            Box::pin(async_stream::try_stream! {
                                let _active = active;
                                let mut stream = stream;
                                while let Some(event) = stream.next().await {
                                    yield event?;
                                }
                            });
                        wrapped
                    }
                    None => stream,
                }
            }
            ProviderClientInner::Direct {
                route,
                updates,
                scheduler,
                active_requests,
            } => {
                let active = ActiveInferenceGuard::new(active_requests);
                let route = current_inference_route(route, updates).await;
                let permit = scheduler
                    .acquire(
                        &route.selection.connection_id,
                        route.selection.route_policy_id.as_deref(),
                    )
                    .await
                    .map_err(str::to_string)?;
                let direct = route
                    .direct_connection
                    .as_ref()
                    .ok_or_else(|| "direct connection state unavailable".to_string())?;
                let addresses = crate::inference_runtime::resolved_direct_addresses(direct)
                    .await
                    .map_err(|error| error.code().to_string())?;
                let auth_header = route.auth_header_name.as_ref().and_then(|name| {
                    route.auth_secret.as_ref().map(|secret| {
                        let value = if name.eq_ignore_ascii_case("authorization") {
                            format!("Bearer {secret}")
                        } else {
                            secret.clone()
                        };
                        (name.clone(), value)
                    })
                });
                let inner = match route.selection.protocol {
                    crate::inference_runtime::InferenceProtocol::OpenaiCompatible => self
                        .configure_openai_client(
                            OpenAiCompatClient::new_direct(
                                route.selection.model_id.clone(),
                                route.endpoint.clone(),
                                auth_header,
                                route.public_headers.clone(),
                                &addresses,
                            ),
                            metadata,
                        )?
                        .stream_with_tools_metadata(wire, tool_defs, &request_metadata)
                        .await
                        .map_err(|error| llm_error_message(&error))?,
                    crate::inference_runtime::InferenceProtocol::AnthropicCompatible => self
                        .configure_anthropic_client(
                            AnthropicCompatClient::new_direct(
                                route.selection.model_id.clone(),
                                route.endpoint.clone(),
                                auth_header,
                                route.public_headers.clone(),
                                &addresses,
                            ),
                            metadata,
                        )?
                        .stream_with_tools(wire, tool_defs, request_metadata.max_output_tokens)
                        .await
                        .map_err(|error| llm_error_message(&error))?,
                };
                Box::pin(async_stream::try_stream! {
                    let _active = active;
                    let _permit = permit;
                    let mut inner = inner;
                    while let Some(event) = inner.next().await {
                        yield event?;
                    }
                })
            }
        };

        let provider_stream = normalize_provider_stream(provider_stream);
        Ok(Box::pin(provider_stream.map(|event| {
            event
                .map(|event| match event {
                    rightkit_llm::agent_providers::ProviderStreamEvent::Text(text) => {
                        LlmStreamEvent::Text(text)
                    }
                    rightkit_llm::agent_providers::ProviderStreamEvent::Reasoning(text) => {
                        LlmStreamEvent::Reasoning(text)
                    }
                    rightkit_llm::agent_providers::ProviderStreamEvent::ToolCall(call) => {
                        LlmStreamEvent::ToolCall(call)
                    }
                    rightkit_llm::agent_providers::ProviderStreamEvent::Usage {
                        prompt_tokens,
                        completion_tokens,
                        cache_read_tokens,
                        cache_creation_tokens,
                    } => LlmStreamEvent::Usage {
                        prompt_tokens,
                        completion_tokens,
                        cache_read_tokens,
                        cache_creation_tokens,
                    },
                    rightkit_llm::agent_providers::ProviderStreamEvent::UsageDetail {
                        reasoning_tokens,
                    } => LlmStreamEvent::UsageDetail { reasoning_tokens },
                    rightkit_llm::agent_providers::ProviderStreamEvent::UsageCost { cost_usd } => {
                        LlmStreamEvent::UsageCost { cost_usd }
                    }
                    rightkit_llm::agent_providers::ProviderStreamEvent::RateLimit(limit) => {
                        LlmStreamEvent::RateLimit {
                            remaining_requests: limit.remaining_requests,
                            remaining_tokens: limit.remaining_tokens,
                            reset_requests_secs: limit.reset_requests_secs,
                            reset_tokens_secs: limit.reset_tokens_secs,
                        }
                    }
                    rightkit_llm::agent_providers::ProviderStreamEvent::Finished(reason) => {
                        LlmStreamEvent::Finished(reason)
                    }
                    rightkit_llm::agent_providers::ProviderStreamEvent::ToolArgumentsPartial {
                        id,
                        name,
                        arguments_json,
                    } => LlmStreamEvent::ToolArgumentsPartial {
                        id,
                        name,
                        arguments_json,
                    },
                })
                .map_err(|error| llm_error_message(&error))
        })))
    }

    /// CR-33: this is the SAME accumulated `PromotedToolState` this client
    /// serializes onto the wire (`self.promoted_tools`, mutated only at real
    /// turn boundaries in `complete_with_metadata`/`stream_with_metadata`) —
    /// never a fresh one. The engine's CacheTracker digest is built from
    /// whatever this returns, so a wire-visible promotion always produces
    /// the matching digest transition.
    fn replace_tool_registry(&self, tools: Arc<ToolRegistry>) {
        *lock_recover(&self.tools, "tool registry") = tools;
    }

    fn promoted_tool_state_snapshot(
        &self,
    ) -> rightkit_agent_coding_tools::registry::PromotedToolState {
        lock_recover(&self.promoted_tools, "promoted tool state").clone()
    }

    /// Which provider (the route's host) and model the reply came from. Only routes that can
    /// change mid-session report it; a fixed client has nothing to distinguish. Reported only
    /// when the host wants it on replies (`host_options::message_origin_on_replies`).
    fn message_origin(&self) -> Option<rightkit_agent_engine_protocol::MessageOrigin> {
        if !crate::host_options::message_origin_on_replies() {
            return None;
        }
        use rightkit_llm::agent_providers::history_transform::origin_provider;
        match &self.inner {
            ProviderClientInner::Dynamic { route, .. } => {
                let route = lock_recover(route, "route");
                Some(rightkit_agent_engine_protocol::MessageOrigin {
                    provider: origin_provider(&route.base_url),
                    model: route.model_id.clone(),
                })
            }
            ProviderClientInner::Direct { route, .. } => {
                let route = lock_recover(route, "session.inference_route");
                Some(rightkit_agent_engine_protocol::MessageOrigin {
                    provider: origin_provider(&route.endpoint),
                    model: route.selection.model_id.clone(),
                })
            }
            ProviderClientInner::Static(_) => None,
        }
    }

    fn native_reasoning(&self, reply: &TranscriptMessage) -> Option<serde_json::Value> {
        let TranscriptMessage::Assistant {
            content,
            reasoning_content,
            tool_calls,
            ..
        } = reply
        else {
            return None;
        };
        let model = match &self.inner {
            ProviderClientInner::Dynamic { route, .. } => {
                lock_recover(route, "route").model_id.clone()
            }
            ProviderClientInner::Direct { route, .. } => {
                lock_recover(route, "session.inference_route")
                    .selection
                    .model_id
                    .clone()
            }
            ProviderClientInner::Static(_) => String::new(),
        };
        rightkit_llm::agent_providers::reasoning_store::native_of(
            &model,
            reasoning_content.as_deref(),
            tool_calls.first().map(|call| call.id.as_str()),
            content,
        )
    }

    fn can_request_no_output(&self) -> bool {
        match &self.inner {
            ProviderClientInner::Dynamic { route, .. } => {
                route_protocol_is_anthropic(&lock_recover(route, "route")).unwrap_or(false)
            }
            ProviderClientInner::Direct { .. } | ProviderClientInner::Static(_) => false,
        }
    }

    /// Live route identity for prompt-cache break attribution: a PATCHed model
    /// or route changes this between requests, which is an expected break.
    /// Fixed-model clients (`Static`) cannot switch.
    fn active_route_label(&self) -> Option<String> {
        match &self.inner {
            ProviderClientInner::Dynamic { route, .. } => {
                Some(lock_recover(route, "route").model_id.clone())
            }
            ProviderClientInner::Direct { route, .. } => Some(
                lock_recover(route, "session.inference_route")
                    .fingerprint
                    .clone(),
            ),
            ProviderClientInner::Static(_) => None,
        }
    }

    fn image_budget_policy(&self) -> rightkit_agent_engine_core::image_eviction::ImageBudgetPolicy {
        match &self.inner {
            ProviderClientInner::Static(client) => {
                configured_image_budget_policy(client.base_url())
            }
            ProviderClientInner::Direct { route, .. } => configured_image_budget_policy(
                &lock_recover(route, "session.inference_route").endpoint,
            ),
            ProviderClientInner::Dynamic { route, .. } => {
                let route = lock_recover(route, "route");
                configured_image_budget_policy(&route.base_url)
            }
        }
    }

    fn image_request_accounting(
        &self,
        messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
    ) -> rightkit_agent_engine_core::image_eviction::ImageRequestAccounting {
        use rightkit_agent_engine_core::image_eviction::{
            ImageAccountingBasis, ImageRequestAccounting,
        };
        let wire = messages.iter().filter_map(transcript_to_wire).collect();
        // Accounting-only path (image-eviction budget search), not a real
        // outbound turn: read the current promoted state without mutating
        // it — promotion is evaluated only at true turn boundaries, inside
        // `complete_with_metadata`, never here (this may be called many
        // times per candidate during eviction search).
        let tool_registry = lock_recover(&self.tools, "tool registry").clone();
        let tool_defs = {
            let promoted = lock_recover(&self.promoted_tools, "promoted tool state");
            tool_defs_for_messages_checked(tool_registry.as_ref(), &promoted)
        }
        .unwrap_or_default();
        let request_metadata = ProviderRequestMetadata {
            stable_prefix_key: metadata.stable_prefix_key.clone(),
            max_output_tokens: metadata.max_output_tokens,
            ..ProviderRequestMetadata::default()
        };
        let bytes = match &self.inner {
            ProviderClientInner::Static(client) => {
                client.request_body_bytes(wire, tool_defs, &request_metadata)
            }
            ProviderClientInner::Direct { route, .. } => {
                let route = lock_recover(route, "session.inference_route");
                if matches!(
                    route.selection.protocol,
                    crate::inference_runtime::InferenceProtocol::OpenaiCompatible
                ) {
                    OpenAiCompatClient::new(
                        "",
                        route.selection.model_id.clone(),
                        route.endpoint.clone(),
                    )
                    .request_body_bytes(wire, tool_defs, &request_metadata)
                } else {
                    serde_json::to_vec(&serde_json::json!({"messages": wire, "tools": tool_defs}))
                        .map(|body| body.len())
                }
            }
            ProviderClientInner::Dynamic { route, .. } => {
                let route = lock_recover(route, "route").clone();
                build_client(&route).request_body_bytes(wire, tool_defs, &request_metadata)
            }
        }
        .unwrap_or(usize::MAX);
        ImageRequestAccounting {
            body_bytes: bytes,
            basis: ImageAccountingBasis::OpenAiChatCompletionsJsonV1,
        }
    }
}

#[cfg(test)]
mod plan_model_tests {
    use super::*;
    use rightkit_agent_policy::PermissionMode;

    fn route(model: &str) -> SharedProviderRoute {
        Arc::new(Mutex::new(
            ProviderRoute::from_model_auth(
                model,
                "http://127.0.0.1:9/v1",
                rightkit_llm::agent_providers::subscription_auth::ModelAuth::api_key(
                    "k".to_string(),
                ),
            )
            .expect("route"),
        ))
    }

    fn model_of(route: &SharedProviderRoute) -> String {
        route.lock().unwrap().model_id.clone()
    }

    #[test]
    fn plan_mode_uses_the_plan_model_and_approval_restores_the_session_model() {
        let route = route("build-model");
        let mut saved = None;
        apply_plan_model(&route, PermissionMode::Plan, "plan-model", &mut saved);
        assert_eq!(model_of(&route), "plan-model");
        // A repeated plan state changes nothing and does not lose the model to restore.
        apply_plan_model(&route, PermissionMode::Plan, "plan-model", &mut saved);
        assert_eq!(model_of(&route), "plan-model");
        apply_plan_model(&route, PermissionMode::Ask, "plan-model", &mut saved);
        assert_eq!(model_of(&route), "build-model");
        assert_eq!(saved, None);
    }

    #[test]
    fn a_model_switch_made_while_planning_is_kept() {
        let route = route("build-model");
        let mut saved = None;
        apply_plan_model(&route, PermissionMode::Plan, "plan-model", &mut saved);
        route.lock().unwrap().model_id = "user-picked".to_string();
        apply_plan_model(&route, PermissionMode::Ask, "plan-model", &mut saved);
        assert_eq!(model_of(&route), "user-picked");
    }

    #[test]
    fn other_modes_leave_the_route_alone() {
        let route = route("build-model");
        let mut saved = None;
        apply_plan_model(&route, PermissionMode::Ask, "plan-model", &mut saved);
        assert_eq!(model_of(&route), "build-model");
    }
}

#[cfg(test)]
mod context_delivery_tests {
    use super::{context_evidence_values, ContextDelivery};
    use rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1 as State;

    fn delivery() -> ContextDelivery {
        let pull = rightkit_memory_client::membrane::ContextPull {
            text: "fact".into(),
            off_reason: None,
            reason: None,
            detail: serde_json::json!({"sources": [{"id": "m1", "sourceHash": "h1"}]}),
        };
        ContextDelivery::of(&pull, Some("receipt-1".into()))
    }

    #[test]
    fn a_receipt_is_taken_once_and_only_for_an_accepted_submission() {
        let delivery = delivery();
        let reused = delivery.clone();
        assert_eq!(delivery.take_receipt(State::Rejected), None);
        assert_eq!(delivery.take_receipt(State::SubmissionUnknown), None);
        assert_eq!(
            delivery.take_receipt(State::Submitted).as_deref(),
            Some("receipt-1")
        );
        assert_eq!(reused.take_receipt(State::Submitted), None);
    }

    #[test]
    fn the_pulled_items_are_loaded_context_identities() {
        let mut delivery = delivery();
        delivery.digest = "sha256:abc".into();
        let (identities, _) = context_evidence_values(
            State::Submitted,
            Some(delivery),
            rightkit_agent_telemetry::UnavailableReason::InputNotProvided,
        );
        let identities = serde_json::to_string(&identities).expect("evidence");
        assert!(identities.contains("membrane-cli:sha256:abc"));
        assert!(identities.contains("membrane-item:m1@h1"));
    }
}

#[cfg(test)]
mod kept_definitions_tests {
    use super::{DeferredTools, ToolRegistry};
    use std::sync::Arc;

    #[test]
    fn definitions_are_shared_only_while_they_would_be_built_the_same() {
        let registry = Arc::new(ToolRegistry::new().with_lazy_loading(true));
        let tools = DeferredTools(Some(registry.clone()));
        let first = tools.definitions();
        assert_eq!(
            *first,
            rightkit_agent_coding_tools::registry::deferred_tool_defs(&registry)
        );
        assert!(Arc::ptr_eq(&first, &tools.definitions()));
        let other = ToolRegistry::new().with_lazy_loading(true);
        let other = DeferredTools(Some(Arc::new(other))).definitions();
        assert!(!Arc::ptr_eq(&first, &other));
        assert!(DeferredTools(None).definitions().is_empty());
    }
}
