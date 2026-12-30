use super::normalize_provider_stream::is_summary_request;
use super::*;

impl ProviderLlmClient {
    /// Inject canonical host federation at client construction. Provider
    /// adapters receive request-local bindings only in Membrane mode, after
    /// metadata supplies exact session/task/request/generation identity.
    pub(crate) fn with_host_request_authority(
        mut self,
        authority: Arc<HostRequestAuthority>,
    ) -> Self {
        self.host_request_authority = Some(authority);
        self
    }

    /// Ask chat routes for structured output matching `schema` (`None` changes nothing).
    pub(crate) fn with_response_schema(mut self, schema: Option<serde_json::Value>) -> Self {
        self.response_schema = schema;
        self
    }

    /// Apply session effort / thinking settings to Anthropic-protocol requests.
    pub(crate) fn with_anthropic_reasoning(mut self, reasoning: AnthropicReasoning) -> Self {
        self.anthropic_reasoning = Some(reasoning);
        self
    }

    /// Install route-update admission on a `Dynamic` client. `gate` is the
    /// session's `route_update_gate` (held by the route updater across its
    /// busy check and durable commit) and `active_requests` is its
    /// `inference_active_requests` counter: each request acquires the gate,
    /// registers an [`ActiveInferenceGuard`], and releases the gate
    /// immediately, so a concurrent update either commits before the request
    /// registers or observes the non-zero counter and refuses. The guard is
    /// held across the whole complete call or the full lifetime of the
    /// returned stream. No-op for non-Dynamic inners, which already carry
    /// their own `active_requests` plumbing.
    pub(crate) fn with_route_admission(
        mut self,
        gate: Arc<tokio::sync::Mutex<()>>,
        active_requests: Arc<AtomicUsize>,
    ) -> Self {
        if let ProviderClientInner::Dynamic { admission, .. } = &mut self.inner {
            *admission = Some(DynamicRouteAdmission {
                gate,
                active_requests,
            });
        }
        self
    }

    pub(super) fn request_authority_binding(
        &self,
        metadata: &LlmRequestMetadata,
    ) -> Result<Option<RequestAuthorityBindingV1>, String> {
        let Some(authority) = self.host_request_authority.as_ref() else {
            return Ok(None);
        };
        // Identity-less requests (the compaction summarizer) carry no task to
        // pull Membrane context for; they go out unbound instead of failing.
        let Some(identity) = metadata.request_identity.as_ref() else {
            return Ok(None);
        };
        if authority.direct_context() {
            if !identity.session_id.trim().is_empty() && !identity.request_id.trim().is_empty() {
                authority.record_unbound_request(&ProviderRequestIdentityV1 {
                    session_id: identity.session_id.clone(),
                    task_id: identity.task_id.clone(),
                    request_id: identity.request_id.clone(),
                    generation: identity.generation,
                });
            }
            return Ok(None);
        }
        if identity.session_id.trim().is_empty()
            || identity.task_id.trim().is_empty()
            || identity.request_id.trim().is_empty()
        {
            return Err(
                ProviderError::Authority(RequestAuthorityErrorV1::Unavailable {
                    reason: "provider request metadata identity is incomplete".to_string(),
                })
                .to_string(),
            );
        }
        Ok(Some(RequestAuthorityBindingV1::new(
            ProviderRequestIdentityV1 {
                session_id: identity.session_id.clone(),
                task_id: identity.task_id.clone(),
                request_id: identity.request_id.clone(),
                generation: identity.generation,
            },
            authority.clone(),
        )))
    }

    pub(super) fn submission_observer(
        &self,
    ) -> Option<rightkit_llm::agent_providers::transport::SubmissionObserver> {
        self.host_request_authority
            .as_ref()
            .filter(|authority| !authority.direct_context())
            .map(|authority| {
                let authority = authority.clone();
                Arc::new(move |submission| authority.observe_submission(submission))
                    as rightkit_llm::agent_providers::transport::SubmissionObserver
            })
    }

    pub(super) fn configure_openai_client(
        &self,
        client: OpenAiCompatClient,
        metadata: &LlmRequestMetadata,
    ) -> Result<OpenAiCompatClient, String> {
        let mut client = client;
        if let Some(binding) = self.request_authority_binding(metadata)? {
            client = client.with_request_authority(binding);
        } else if self
            .host_request_authority
            .as_ref()
            .is_some_and(|authority| authority.direct_context())
        {
            client = client.with_direct_dispatch();
        }
        if let Some(observer) = self.submission_observer() {
            client = client.with_submission_observer(observer);
        }
        Ok(client)
    }

    pub(super) fn anthropic_options(&self, metadata: &LlmRequestMetadata) -> AnthropicOptions {
        AnthropicOptions {
            cache_retention: provider_cache_retention(metadata),
            deferred_tools: DeferredTools(Some(lock_recover(&self.tools, "tool registry").clone())),
            prefix_mismatch: if self.drop_block.load(Ordering::SeqCst) {
                rightkit_llm::agent_providers::ThinkingBlockBinding::DropBlock
            } else {
                rightkit_llm::agent_providers::ThinkingBlockBinding::Error
            },
        }
    }

    /// The session's flip state and name, for the dynamic attempt loops.
    pub(super) fn thinking_flip(&self, metadata: &LlmRequestMetadata) -> ThinkingFlip {
        ThinkingFlip {
            drop_block: self.drop_block.clone(),
            session: metadata
                .request_identity
                .as_ref()
                .map(|identity| identity.session_id.clone())
                .unwrap_or_default(),
        }
    }

    pub(super) fn configure_anthropic_client(
        &self,
        client: AnthropicCompatClient,
        metadata: &LlmRequestMetadata,
    ) -> Result<AnthropicCompatClient, String> {
        let options = self.anthropic_options(metadata);
        let mut client = client
            .with_cache_retention(options.cache_retention)
            .with_deferred_tools(options.deferred_tools.definitions())
            .with_retry_notifier(metadata.retry_notifier.clone());
        if let Some(binding) = self.request_authority_binding(metadata)? {
            client = client.with_request_authority(binding);
        } else if self
            .host_request_authority
            .as_ref()
            .is_some_and(|authority| authority.direct_context())
        {
            client = client.with_direct_dispatch();
        }
        if let Some(observer) = self.submission_observer() {
            client = client.with_submission_observer(observer);
        }
        if let Some(reasoning) = &self.anthropic_reasoning {
            if let Some(effort) = &reasoning.effort {
                client = client.with_effort(effort.clone());
            }
            if let Some(tokens) = reasoning.thinking_budget_tokens {
                client = client.with_thinking_budget_tokens(tokens);
            }
            if reasoning.disable_thinking {
                client = client.with_thinking_disabled();
            }
        }
        Ok(client)
    }
    /// Provider/model attribution for prompt-overhead telemetry
    /// (master-change 5.8). Static boot-time routes carry no live model id
    /// through this seam; dynamic/Direct routes do.
    pub(super) fn telemetry_attribution(&self) -> (Option<String>, Option<String>) {
        match &self.inner {
            ProviderClientInner::Static(_) => (None, None),
            ProviderClientInner::Direct { route, .. } => {
                let route = lock_recover(route, "inference route");
                (
                    Some(route.selection.connection_id.clone()),
                    Some(route.selection.model_id.clone()),
                )
            }
            ProviderClientInner::Dynamic { route, .. } => {
                let route = lock_recover(route, "provider route");
                (None, Some(route.model_id.clone()))
            }
        }
    }

    /// Record the fixed per-request prompt overhead (master-change 5.8):
    /// base system prompt bytes + serialized tool prelude bytes, attributed
    /// to the live route. The token figure is an explicit conservative
    /// estimate, never a billing number.
    pub(super) fn record_prompt_overhead_metric(
        &self,
        messages: &[TranscriptMessage],
        tool_defs: &[serde_json::Value],
    ) {
        let system_prompt_bytes: usize = messages
            .iter()
            .filter_map(|message| match message {
                TranscriptMessage::System { content, .. } => Some(content.len()),
                _ => None,
            })
            .sum();
        let tool_prelude_bytes = encoded_bytes(tool_defs);
        let (provider, model) = self.telemetry_attribution();
        rightkit_agent_telemetry::record_prompt_overhead(
            rightkit_agent_telemetry::PromptOverheadEvent {
                provider,
                model,
                system_prompt_bytes,
                tool_prelude_bytes,
            },
        );
    }

    /// Emit one C-2 observation for every schema that was actually placed in
    /// this provider request.  Counts come from the visible transcript rather
    /// than guessed session totals; pending or externalized results stay
    /// explicitly unavailable.
    pub(super) fn record_tool_schema_observations(
        &self,
        messages: &[TranscriptMessage],
        tool_defs: &[serde_json::Value],
        promoted_names: &std::collections::HashSet<String>,
    ) {
        // Only the newest identities: the telemetry store keeps no more, and naming every message
        // once per tool per request made a long session's cost grow with the square of its length.
        let visible_turn_ids = newest_visible_turn_ids(messages);
        let transcript_counts = {
            let mut tally = lock_recover(&self.transcript_tally, "transcript tool tally");
            tally.read(messages);
            tally.counts()
        };
        for definition in tool_defs {
            let Some(name) = definition["function"]["name"].as_str() else {
                continue;
            };
            let Ok(schema_bytes) = serde_json::to_vec(definition) else {
                continue;
            };
            let counts =
                transcript_counts
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| TranscriptToolCounts {
                        // No call for this schema is a complete zero observation
                        // over the visible transcript window.
                        results_complete: true,
                        bytes_complete: true,
                        ..Default::default()
                    });
            let results_complete = counts.results_complete;
            let bytes_complete = counts.bytes_complete;
            let pending_reason = rightkit_agent_telemetry::UnavailableReason::PendingResult;
            let (success_count, failure_count) = if results_complete {
                (
                    rightkit_agent_telemetry::CountObservationV1::observed(counts.successes),
                    rightkit_agent_telemetry::CountObservationV1::observed(counts.failures),
                )
            } else {
                (
                    rightkit_agent_telemetry::CountObservationV1::unavailable(pending_reason),
                    rightkit_agent_telemetry::CountObservationV1::unavailable(pending_reason),
                )
            };
            let result_bytes_total = if bytes_complete {
                counts
                    .result_bytes
                    .map(rightkit_agent_telemetry::CountObservationV1::observed)
                    .unwrap_or_else(|| {
                        rightkit_agent_telemetry::CountObservationV1::unavailable(
                            rightkit_agent_telemetry::UnavailableReason::NotInstrumented,
                        )
                    })
            } else {
                rightkit_agent_telemetry::CountObservationV1::unavailable(pending_reason)
            };
            rightkit_agent_telemetry::record_tool_schema_observation(
                rightkit_agent_telemetry::ToolSchemaObservationV1::from_schema_bytes(
                    name,
                    name,
                    &schema_bytes,
                    !promoted_names.contains(name),
                    visible_turn_ids.clone(),
                    rightkit_agent_telemetry::CountObservationV1::observed(counts.invocations),
                    success_count,
                    failure_count,
                    result_bytes_total,
                    Vec::new(),
                    rightkit_agent_telemetry::ProvenanceV1::from_evidence(
                        "provider_request_transcript",
                        visible_turn_ids.clone(),
                    ),
                )
                .with_visible_turn_total(messages.len() as u64),
            );
        }
    }

    /// P0-C 2d: record the extended cache/promotion telemetry for one
    /// request — core (always-on) vs. promoted (deferred, scoped) schema
    /// bytes, the promoted count, cumulative promotion events this session,
    /// and the cache-prefix generation with an attributable reason on
    /// change. Kept as a separate sink from `PromptOverheadEvent` (see
    /// `rightkit_agent_telemetry::prompt_overhead::CachePrefixEvent` for why).
    pub(super) fn record_cache_prefix_metric(
        &self,
        tool_defs: &[serde_json::Value],
        promoted_names: &std::collections::HashSet<String>,
        promotion_events_this_turn: &[ToolPromotionEvent],
        prefix_observation: &PrefixObservation,
    ) {
        let core_bytes: usize = tool_defs
            .iter()
            .filter(|def| {
                def["function"]["name"]
                    .as_str()
                    .map(|name| !promoted_names.contains(name))
                    .unwrap_or(true)
            })
            .filter_map(|def| serde_json::to_vec(def).ok().map(|v| v.len()))
            .sum();
        let promoted_bytes: usize = tool_defs
            .iter()
            .filter(|def| {
                def["function"]["name"]
                    .as_str()
                    .map(|name| promoted_names.contains(name))
                    .unwrap_or(false)
            })
            .filter_map(|def| serde_json::to_vec(def).ok().map(|v| v.len()))
            .sum();
        if !promotion_events_this_turn.is_empty() {
            self.promotion_events_total
                .fetch_add(promotion_events_this_turn.len() as u64, Ordering::AcqRel);
        }
        let (provider, model) = self.telemetry_attribution();
        rightkit_agent_telemetry::prompt_overhead::record_cache_prefix_event(
            rightkit_agent_telemetry::prompt_overhead::CachePrefixEvent {
                provider,
                model,
                core_bytes,
                promoted_bytes,
                promoted_count: promoted_names.len(),
                promotion_events_this_session: self.promotion_events_total.load(Ordering::Acquire),
                prefix_generation: prefix_observation.generation,
                prefix_changed: prefix_observation.changed,
                prefix_change_reason: prefix_observation.reason.clone(),
            },
        );
    }

    /// CR-34: the turn-boundary bookkeeping shared by `complete_with_metadata`
    /// and `stream_with_metadata` — accumulate newly-scoped tool promotions,
    /// build the canonical tool schema block, fold it into the stable prefix
    /// key, and record prompt-overhead / cache-prefix telemetry. Before this
    /// lane, streaming skipped all of it (it only accumulated promotions);
    /// now both callers go through the identical path.
    pub(super) fn prepare_turn_metadata(
        &self,
        messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
    ) -> Result<
        (
            Vec<serde_json::Value>,
            ProviderRequestMetadata,
            ProviderRequestLineage,
        ),
        String,
    > {
        // P0-C 2a: turn boundary — accumulate any newly tool_search-scoped
        // tools into the session's monotonic promoted set. Never demotes.
        let promotion_events_this_turn = {
            let mut promoted = lock_recover(&self.promoted_tools, "promoted tool state");
            promoted.accumulate(messages)
        };
        let promoted_snapshot = {
            let promoted = lock_recover(&self.promoted_tools, "promoted tool state");
            promoted.promoted_names().clone()
        };

        // P0-C 2b/2c: canonically-ordered, ceiling-checked tool schema block.
        let tool_registry = lock_recover(&self.tools, "tool registry").clone();
        let tool_defs = {
            let promoted = lock_recover(&self.promoted_tools, "promoted tool state");
            tool_defs_for_messages_checked(tool_registry.as_ref(), &promoted)
        }
        .map_err(|error| error.to_string())?;
        let catalog_snapshot = {
            let mut tracker = lock_recover(&self.tool_catalog_tracker, "tool catalog tracker");
            tracker
                .observe(&tool_defs)
                .map_err(|error| error.to_string())?
        };
        self.record_tool_schema_observations(messages, &tool_defs, &promoted_snapshot);
        self.record_prompt_overhead_metric(messages, &tool_defs);

        // A summary writer is asked for text alone: offered tools, a model may answer with calls
        // and the compaction fails. The session's catalogue above is observed either way.
        let tool_defs = if is_summary_request(messages) {
            Vec::new()
        } else {
            tool_defs
        };

        // P0-C 2c: fold tool_defs into this request's stable_prefix_key
        // (telemetry attribution + OpenAI's official prompt_cache_key hint —
        // see `combined_stable_prefix_key`'s doc comment for exactly what
        // this does and does not cover on the wire).
        let combined_prefix_key =
            combined_stable_prefix_key(metadata.stable_prefix_key.as_deref(), &tool_defs);
        let prefix_observation = if let Some(combined) = combined_prefix_key.as_deref() {
            let mut tracker = lock_recover(&self.cache_prefix, "cache prefix tracker");
            Some(tracker.observe(
                combined,
                metadata.stable_prefix_key.as_deref(),
                &promotion_events_this_turn,
            ))
        } else {
            None
        };
        if let Some(observation) = &prefix_observation {
            self.record_cache_prefix_metric(
                &tool_defs,
                &promoted_snapshot,
                &promotion_events_this_turn,
                observation,
            );
        }

        let catalog_snapshot_generation = catalog_snapshot.generation;
        let catalog_snapshot_digest = catalog_snapshot.digest_hex.clone();
        let request_metadata = ProviderRequestMetadata {
            stable_prefix_key: combined_prefix_key.or_else(|| metadata.stable_prefix_key.clone()),
            max_output_tokens: metadata.max_output_tokens,
            provider_boundary_generation: metadata.provider_boundary_generation,
            context_fingerprint: metadata.context_fingerprint.clone(),
            tool_catalog_generation: Some(catalog_snapshot.generation),
            tool_catalog_digest: Some(catalog_snapshot.digest_hex),
            // Only engine turns carry an identity; the compaction summarizer must stay prose.
            response_schema: metadata
                .request_identity
                .as_ref()
                .and_then(|_| self.response_schema.clone()),
            retry_notifier: metadata.retry_notifier.clone(),
        };
        *lock_recover(&self.request_lineage, "provider request lineage") =
            Some(request_metadata.clone());

        // HCTX-003: record request-scoped lineage. This is the attributable
        // record; the slot above stays only as a convenience diagnostic.
        let (provider, model) = self.telemetry_attribution();
        let lineage = ProviderRequestLineage {
            request_ordinal: self.request_ordinal.fetch_add(1, Ordering::Relaxed),
            provider,
            model,
            tool_catalog_generation: catalog_snapshot_generation,
            tool_catalog_digest: catalog_snapshot_digest,
            provider_boundary_generation: request_metadata.provider_boundary_generation,
            context_fingerprint: request_metadata.context_fingerprint.clone(),
        };
        {
            let mut ledger = lock_recover(&self.lineage_ledger, "provider lineage ledger");
            if ledger.len() == LINEAGE_LEDGER_CAPACITY {
                ledger.pop_front();
            }
            ledger.push_back(lineage.clone());
        }
        Ok((tool_defs, request_metadata, lineage))
    }

    pub fn new(inner: OpenAiCompatClient, tools: Arc<ToolRegistry>) -> Self {
        Self {
            inner: ProviderClientInner::Static(Box::new(inner)),
            tools: Mutex::new(tools),
            host_request_authority: None,
            anthropic_reasoning: None,
            response_schema: None,
            compaction_policy_tx: None,
            role_compact_window: 0,
            compaction_limits_cache: Mutex::new(None),
            lineage_budget: None,
            promoted_tools: Mutex::new(PromotedToolState::new()),
            transcript_tally: Mutex::new(TranscriptToolTally::default()),
            cache_prefix: Mutex::new(CachePrefixTracker::default()),
            promotion_events_total: AtomicU64::new(0),
            tool_catalog_tracker: Mutex::new(ToolCatalogGenerationTracker::default()),
            request_lineage: Mutex::new(None),
            request_ordinal: AtomicU64::new(0),
            lineage_ledger: Mutex::new(std::collections::VecDeque::new()),
            drop_block: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn new_direct(
        route: crate::inference_runtime::ResolvedInferenceRoute,
        scheduler: crate::inference_runtime::InferenceScheduler,
        tools: Arc<ToolRegistry>,
        updates: tokio::sync::mpsc::Receiver<crate::inference_runtime::ResolvedInferenceRoute>,
        active_requests: Arc<AtomicUsize>,
    ) -> Result<Self, String> {
        if !matches!(
            route.selection.authority,
            crate::inference_runtime::InferenceAuthority::Direct
        ) || route.direct_connection.is_none()
        {
            return Err("direct route is not qualified".into());
        }
        Ok(Self {
            inner: ProviderClientInner::Direct {
                route: Arc::new(Mutex::new(route)),
                updates: tokio::sync::Mutex::new(updates),
                scheduler,
                active_requests,
            },
            tools: Mutex::new(tools),
            host_request_authority: None,
            anthropic_reasoning: None,
            response_schema: None,
            compaction_policy_tx: None,
            role_compact_window: 0,
            compaction_limits_cache: Mutex::new(None),
            lineage_budget: None,
            promoted_tools: Mutex::new(PromotedToolState::new()),
            transcript_tally: Mutex::new(TranscriptToolTally::default()),
            cache_prefix: Mutex::new(CachePrefixTracker::default()),
            promotion_events_total: AtomicU64::new(0),
            tool_catalog_tracker: Mutex::new(ToolCatalogGenerationTracker::default()),
            request_lineage: Mutex::new(None),
            request_ordinal: AtomicU64::new(0),
            lineage_ledger: Mutex::new(std::collections::VecDeque::new()),
            drop_block: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn new_dynamic(route: SharedProviderRoute, tools: Arc<ToolRegistry>) -> Self {
        Self {
            inner: ProviderClientInner::Dynamic {
                route,
                admission: None,
            },
            tools: Mutex::new(tools),
            host_request_authority: None,
            anthropic_reasoning: None,
            response_schema: None,
            compaction_policy_tx: None,
            role_compact_window: 0,
            compaction_limits_cache: Mutex::new(None),
            lineage_budget: None,
            promoted_tools: Mutex::new(PromotedToolState::new()),
            transcript_tally: Mutex::new(TranscriptToolTally::default()),
            cache_prefix: Mutex::new(CachePrefixTracker::default()),
            promotion_events_total: AtomicU64::new(0),
            tool_catalog_tracker: Mutex::new(ToolCatalogGenerationTracker::default()),
            request_lineage: Mutex::new(None),
            request_ordinal: AtomicU64::new(0),
            lineage_ledger: Mutex::new(std::collections::VecDeque::new()),
            drop_block: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn new_dynamic_with_compaction_policy_and_lineage_budget(
        route: SharedProviderRoute,
        tools: Arc<ToolRegistry>,
        compaction_policy_tx: tokio::sync::watch::Sender<
            rightkit_agent_engine_core::CompactionModelPolicy,
        >,
        lineage_budget: Arc<rightkit_agent_engine_core::LineageBudget>,
    ) -> Self {
        Self {
            inner: ProviderClientInner::Dynamic {
                route,
                admission: None,
            },
            tools: Mutex::new(tools),
            host_request_authority: None,
            anthropic_reasoning: None,
            response_schema: None,
            compaction_policy_tx: Some(compaction_policy_tx),
            role_compact_window: 0,
            compaction_limits_cache: Mutex::new(None),
            lineage_budget: Some(lineage_budget),
            promoted_tools: Mutex::new(PromotedToolState::new()),
            transcript_tally: Mutex::new(TranscriptToolTally::default()),
            cache_prefix: Mutex::new(CachePrefixTracker::default()),
            promotion_events_total: AtomicU64::new(0),
            tool_catalog_tracker: Mutex::new(ToolCatalogGenerationTracker::default()),
            request_lineage: Mutex::new(None),
            request_ordinal: AtomicU64::new(0),
            lineage_ledger: Mutex::new(std::collections::VecDeque::new()),
            drop_block: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Lower every compaction policy this client publishes to the role's own window.
    pub fn with_role_compact_window(mut self, window: u64) -> Self {
        self.role_compact_window = window;
        self
    }

    pub(super) fn publish_active_compaction_policy(&self, model_id: &str) {
        if let Some(compaction_policy_tx) = &self.compaction_policy_tx {
            let limits = self.context_limits_for_send(model_id);
            let policy = compaction_policy_with_limits(model_id, limits);
            let policy = lower_policy_to_window(policy, self.role_compact_window);
            if compaction_policy_tx.send(policy).is_err() {
                tracing::debug!(model_id, "compaction policy has no receiver");
            }
        }
    }

    /// Process-cwd `[model-limits]`, cached per process and per model id: a send never reloads
    /// config files, and an edit is picked up on the next model switch or new session.
    pub(super) fn context_limits_for_send(
        &self,
        model_id: &str,
    ) -> rightkit_agent_config::ContextLimits {
        let mut cached = lock_recover(&self.compaction_limits_cache, "provider.context_limits");
        match cached.as_ref() {
            Some((id, limits)) if id.as_str() == model_id => *limits,
            _ => {
                let limits = rightkit_agent_server_config::load_current_merged_config()
                    .context_limits_for(model_id);
                *cached = Some((model_id.to_owned(), limits));
                limits
            }
        }
    }
}

pub(super) struct ActiveInferenceGuard(pub(super) Arc<AtomicUsize>);

impl ActiveInferenceGuard {
    pub(super) fn new(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(counter.clone())
    }
}

impl Drop for ActiveInferenceGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// P0-C 2c: fold the canonically-ordered tool-schema bytes into the
/// engine-supplied stable prefix key (built from pinned system messages +
/// day, `pinned_system_prefix_as_stable`), and use the combined key as
/// `ProviderRequestMetadata.stable_prefix_key` for this request.
///
/// Scope, stated precisely after reconciling against
/// repos/cli/fx/src/core/gateway/gateway_json.zig (2c's reference — see
/// `findCacheBreakpoint` / `shouldCacheMessage`): fx's real cache-control
/// breakpoints apply to the `messages` array only — `tools_json` is written
/// verbatim, unmarked, never hashed into anything. This function does NOT
/// touch that mechanism, and does NOT touch `rightkit_agent_engine_core::cache::
/// CacheTracker` / `StableCacheKey` (`engine_loop.rs`) either — those still
/// observe only pinned system messages + day, exactly as before this lane.
/// What this combined key actually reaches: (a) telemetry attribution here
/// and in `CachePrefixTracker`, and (b) OpenAI's official `prompt_cache_key`
/// field (`client.rs`'s `is_official_openai_api()` gate) — a routing hint on
/// OpenAI's first-party endpoint, not a substitute for byte-identical-prefix
/// caching. For OpenRouter/Anthropic-style providers, the actual mechanism
/// that keeps the wire-level `tools` block cache-stable across turns is 2b's
/// canonical ordering plus 2a's monotonic promotion (deterministic,
/// append-only serialization) — not this key. `None` in ⇒ `None` out: no
/// pinned system prefix means no stable identity to key on yet.
pub(super) fn combined_stable_prefix_key(
    base: Option<&str>,
    tool_defs: &[serde_json::Value],
) -> Option<String> {
    let base = base?;
    let tool_bytes = serde_json::to_vec(tool_defs).unwrap_or_default();
    // fnv1a: key is sent to the provider as a prompt_cache_key (persisted provider slots); switching changes the value
    let tool_hash = rightkit_agent_engine_core::cache::fnv1a(&String::from_utf8_lossy(&tool_bytes));
    Some(format!("{base}:tools:{tool_hash:016x}"))
}

#[derive(Clone, Default)]
pub(super) struct TranscriptToolCounts {
    pub(super) invocations: u64,
    pub(super) successes: u64,
    pub(super) failures: u64,
    pub(super) result_bytes: Option<u64>,
    pub(super) results_complete: bool,
    pub(super) bytes_complete: bool,
}

/// Bytes `values` takes as JSON, counted without building the text.
pub(crate) fn encoded_bytes(values: &[serde_json::Value]) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    match serde_json::to_writer(&mut count, values) {
        Ok(()) => count.0,
        Err(_) => 0,
    }
}

/// Message identities one tool-schema observation names, newest last.
const VISIBLE_TURN_IDS_PER_OBSERVATION: usize = 16;

/// The newest messages that reach the wire, in transcript order.
fn newest_visible_turn_ids(messages: &[TranscriptMessage]) -> Vec<String> {
    let mut newest: Vec<String> = messages
        .iter()
        .rev()
        .filter(|message| transcript_to_wire(message).is_some())
        .take(VISIBLE_TURN_IDS_PER_OBSERVATION)
        .map(|message| message.id().to_string())
        .collect();
    newest.reverse();
    newest
}

/// One tool's calls and results in the transcript read so far.
#[derive(Default)]
struct ToolTally {
    invocations: u64,
    successes: u64,
    failures: u64,
    bytes: u64,
    /// A result had no size, or the sum overflowed.
    bytes_unknown: bool,
}

/// The transcript facts of the tool-schema telemetry, kept between requests. A transcript that grew
/// is read from where the last request stopped. One that was compacted, rewound or otherwise
/// rewritten no longer has the marked message in its place, and is read again from the start.
#[derive(Default)]
pub(crate) struct TranscriptToolTally {
    /// Position and identity of the last assistant or tool message read.
    mark: Option<(usize, String)>,
    /// Every call read, by id: its tool, and whether its result was read.
    calls: std::collections::HashMap<String, (String, bool)>,
    tools: BTreeMap<String, ToolTally>,
}

impl TranscriptToolTally {
    fn read(&mut self, messages: &[TranscriptMessage]) {
        let grown = self
            .mark
            .as_ref()
            .is_some_and(|(at, id)| messages.get(*at).is_some_and(|message| message.id() == id));
        if !grown {
            *self = Self::default();
        }
        let from = self.mark.as_ref().map_or(0, |(at, _)| at + 1);
        let mut last = None;
        for (at, message) in messages.iter().enumerate().skip(from) {
            match message {
                TranscriptMessage::Assistant { tool_calls, .. } => {
                    last = Some((at, message.id()));
                    for call in tool_calls {
                        if self.calls.contains_key(&call.id) {
                            continue;
                        }
                        self.calls
                            .insert(call.id.clone(), (call.name.clone(), false));
                        let row = self.tools.entry(call.name.clone()).or_default();
                        row.invocations = row.invocations.saturating_add(1);
                    }
                }
                TranscriptMessage::Tool {
                    tool_call_id,
                    is_error,
                    output,
                    ..
                } => {
                    last = Some((at, message.id()));
                    let Some((tool, settled)) = self.calls.get_mut(tool_call_id) else {
                        continue;
                    };
                    if std::mem::replace(settled, true) {
                        continue;
                    }
                    let row = self.tools.entry(tool.clone()).or_default();
                    if *is_error {
                        row.failures = row.failures.saturating_add(1);
                    } else {
                        row.successes = row.successes.saturating_add(1);
                    }
                    // A result without a retrievable `OutputRef` is not a zero-byte result.
                    let total = output
                        .as_ref()
                        .and_then(|output| u64::try_from(output.size_bytes).ok())
                        .and_then(|size| row.bytes.checked_add(size));
                    match total {
                        Some(total) => row.bytes = total,
                        None => row.bytes_unknown = true,
                    }
                }
                _ => {}
            }
        }
        if let Some((at, id)) = last {
            self.mark = Some((at, id.to_string()));
        }
    }

    fn counts(&self) -> BTreeMap<String, TranscriptToolCounts> {
        self.tools
            .iter()
            .map(|(tool, row)| {
                let results_complete =
                    row.successes.saturating_add(row.failures) == row.invocations;
                let bytes_complete = results_complete && !row.bytes_unknown;
                (
                    tool.clone(),
                    TranscriptToolCounts {
                        invocations: row.invocations,
                        successes: row.successes,
                        failures: row.failures,
                        result_bytes: bytes_complete.then_some(row.bytes),
                        results_complete,
                        bytes_complete,
                    },
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod transcript_tally_tests {
    use super::*;

    fn call(id: &str, tool: &str) -> TranscriptMessage {
        TranscriptMessage::Assistant {
            id: format!("assistant-{id}"),
            created_at: String::new(),
            content: String::new(),
            reasoning_content: None,
            tool_calls: vec![rightkit_agent_engine_protocol::ToolCall {
                extra_content: None,
                id: id.to_string(),
                name: tool.to_string(),
                arguments_json: "{}".to_string(),
            }],
            pinned: false,
            origin: None,
        }
    }

    fn said(id: usize) -> TranscriptMessage {
        TranscriptMessage::User {
            id: format!("user-{id}"),
            created_at: String::new(),
            content: "hello".to_string(),
            trust: None,
            pinned: false,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn an_observation_names_only_the_newest_messages() {
        let messages: Vec<TranscriptMessage> = (0..100).map(said).collect();
        let ids = newest_visible_turn_ids(&messages);
        assert_eq!(ids.len(), VISIBLE_TURN_IDS_PER_OBSERVATION);
        assert_eq!(ids.first().map(String::as_str), Some("user-84"));
        assert_eq!(ids.last().map(String::as_str), Some("user-99"));
    }

    #[test]
    fn a_grown_transcript_counts_each_call_once() {
        let mut tally = TranscriptToolTally::default();
        let mut messages = vec![said(0), call("a", "read_file")];
        tally.read(&messages);
        tally.read(&messages);
        messages.push(said(1));
        messages.push(call("b", "read_file"));
        messages.push(call("c", "search"));
        tally.read(&messages);
        let counts = tally.counts();
        assert_eq!(counts["read_file"].invocations, 2);
        assert_eq!(counts["search"].invocations, 1);
        assert!(!counts["search"].results_complete, "no result was read");
    }

    #[test]
    fn a_rewritten_transcript_is_counted_from_the_start() {
        let mut tally = TranscriptToolTally::default();
        tally.read(&[said(0), call("a", "read_file"), call("b", "read_file")]);
        tally.read(&[said(9), call("b", "read_file")]);
        assert_eq!(tally.counts()["read_file"].invocations, 1);
        tally.read(&[]);
        assert!(tally.counts().is_empty());
    }
}

/// P0-C 2c/2d: one observation of the combined cache-prefix hash.
#[derive(Debug, Clone, Default)]
pub(super) struct PrefixObservation {
    pub(super) generation: u64,
    pub(super) changed: bool,
    pub(super) reason: Option<String>,
}

/// P0-C 2c/2d: tracks the combined stable-prefix hash across turns so a
/// change (a cache break, from the provider's perspective) can be attributed
/// to a reason and reported as a monotonically-increasing generation number.
/// One tracker per `ProviderLlmClient` — i.e. per session's live route.
#[derive(Debug, Default)]
pub(super) struct CachePrefixTracker {
    pub(super) last_hash: Option<u64>,
    pub(super) last_base_key: Option<String>,
    pub(super) generation: u64,
}

impl CachePrefixTracker {
    /// Observe one turn's combined key. `promotion_events_this_turn` — when
    /// non-empty — is treated as the authoritative reason for any change
    /// (tool-schema churn dominates over incidental system-prompt drift in
    /// the same turn, since it's the specific thing this lane makes
    /// visible). Otherwise a changed `base_key` (day rollover or a pinned
    /// system message edit) is attributed to that; any other change is
    /// reported as unattributed drift rather than silently dropped.
    pub(super) fn observe(
        &mut self,
        combined_key: &str,
        base_key: Option<&str>,
        promotion_events_this_turn: &[ToolPromotionEvent],
    ) -> PrefixObservation {
        let hash = rightkit_agent_engine_core::cache::fnv1a(combined_key);
        let changed = self.last_hash != Some(hash);
        if changed {
            self.generation += 1;
        }
        let reason = if !changed {
            None
        } else if !promotion_events_this_turn.is_empty() {
            let names = promotion_events_this_turn
                .iter()
                .map(|event| event.tool_name.as_str())
                .collect::<Vec<_>>()
                .join(",");
            Some(format!("tool-promotion:{names}"))
        } else if self.last_base_key.as_deref() != base_key {
            Some("system-prefix-changed".to_string())
        } else {
            Some("unattributed-prefix-drift".to_string())
        };
        self.last_hash = Some(hash);
        self.last_base_key = base_key.map(str::to_string);
        PrefixObservation {
            generation: self.generation,
            changed,
            reason,
        }
    }
}

pub(super) async fn current_inference_route(
    current: &Arc<Mutex<crate::inference_runtime::ResolvedInferenceRoute>>,
    updates: &tokio::sync::Mutex<
        tokio::sync::mpsc::Receiver<crate::inference_runtime::ResolvedInferenceRoute>,
    >,
) -> crate::inference_runtime::ResolvedInferenceRoute {
    let mut latest = None;
    {
        let mut receiver = updates.lock().await;
        while let Ok(route) = receiver.try_recv() {
            latest = Some(route);
        }
    }
    let mut current = lock_recover(current, "session.inference_route");
    if let Some(route) = latest {
        *current = route;
    }
    current.clone()
}

/// Catalogue policy for `model_id` with the process-cwd `[model-limits]` applied. Out-of-root
/// callers (daemon session start) use this; the per-send publish uses a cached copy of the limits.
pub(crate) fn compaction_policy_for_model(
    model_id: &str,
) -> rightkit_agent_engine_core::CompactionModelPolicy {
    let limits =
        rightkit_agent_server_config::load_current_merged_config().context_limits_for(model_id);
    compaction_policy_with_limits(model_id, limits)
}

/// Lower a compaction policy to a role's own window (`compact-window-tokens`): a larger value, a zero, or a
/// model that already has a smaller window leaves the policy as it is, so a child can compact early but never
/// plan past what its model holds.
pub(crate) fn lower_policy_to_window(
    policy: rightkit_agent_engine_core::CompactionModelPolicy,
    window: u64,
) -> rightkit_agent_engine_core::CompactionModelPolicy {
    if window == 0 {
        return policy;
    }
    match policy.context_window_tokens {
        Some(model_window) if window >= model_window => policy,
        _ => policy.with_user_limits(Some(window), None),
    }
}

/// Catalogue policy for `model_id` with `limits` (user `[model-limits]`) applied over it.
pub(crate) fn compaction_policy_with_limits(
    model_id: &str,
    limits: rightkit_agent_config::ContextLimits,
) -> rightkit_agent_engine_core::CompactionModelPolicy {
    let catalogue = rightkit_llm::agent_providers::compaction_capability(model_id).map_or_else(
        || rightkit_agent_engine_core::CompactionModelPolicy::unknown(model_id),
        |capability| {
            rightkit_agent_engine_core::CompactionModelPolicy::known(
                model_id,
                capability.context_window_tokens,
                capability.compaction_trigger_percent,
                capability.compaction_reserve_tokens,
                capability.compaction_max_output_tokens,
            )
        },
    );
    // The user's `[model-limits]` override the catalogue and give an uncatalogued model a known
    // window; default limits leave the catalogue policy standing.
    let window = limits.context_window.or_else(|| {
        (!catalogue.capacity_known)
            .then_some(rightkit_llm::agent_providers::model_metadata::ASSUMED_CONTEXT_WINDOW)
    });
    catalogue.with_user_limits(window, limits.compaction_trigger_percent)
}

pub(super) fn build_client(route: &ProviderRoute) -> OpenAiCompatClient {
    let mut client = OpenAiCompatClient::new(&route.api_key, &route.model_id, &route.base_url);
    if let Some(effort) = &route.effort {
        client = client.with_effort(effort.clone());
    }
    if let Some(tokens) = route.thinking_budget_tokens {
        client = client.with_reasoning_budget_tokens(tokens);
    }
    if route.disable_thinking {
        client = client.with_reasoning_disabled();
    }
    client = client.with_compat(route.compat.wire);
    client
}

/// Re-resolve provider host immediately before each request, then pin
/// the HTTP client to exactly those validated addresses. This closes DNS-rebinding
/// gaps between route rehydration and request execution while retaining
/// explicit persisted private-route approval.
pub(super) async fn build_checked_client(
    route: &ProviderRoute,
) -> Result<OpenAiCompatClient, Box<ProviderError>> {
    // Native provider auth is resolved only at request construction. This
    // keeps OAuth refresh inside broker's per-provider lock and leaves
    // arbitrary/custom routes on their caller-supplied key path.
    let native_auth = rightkit_llm::agent_providers::find_provider_by_base_url(&route.base_url)
        .filter(|provider| matches!(provider.id, "openai" | "commandcode"))
        .map(|provider| provider.id);
    let mut effective_base_url = route.base_url.clone();
    let mut effective_api_key = route.api_key.clone();
    let mut auth_headers = BTreeMap::new();
    if let Some(provider) = native_auth {
        let resolved_auth = crate::api_provider_auth::resolve_provider_model_auth(provider)
            .await
            .map_err(|message| Box::new(ProviderError::Provider(message)))?;
        if resolved_auth.is_none() && effective_api_key.trim().is_empty() {
            return Err(Box::new(ProviderError::Provider(format!(
                "{provider} is signed out; run `{app} provider login {provider}`",
                app = crate::host_identity::app()
            ))));
        }
        if let Some(auth) = resolved_auth {
            if let Some(api_key) = auth.api_key.filter(|value| !value.trim().is_empty()) {
                effective_api_key = api_key;
            }
            if let Some(base_url) = auth.base_url.filter(|value| !value.trim().is_empty()) {
                effective_base_url = base_url;
            }
            if let Some(headers) = auth.headers {
                auth_headers.extend(headers);
            }
        }
    }
    if route.api_key_required && native_auth.is_none() && effective_api_key.trim().is_empty() {
        return Err(Box::new(ProviderError::Provider(format!(
            "no API key for the route at {}: set the variable its `api-key-env` names \
             (a {key_env}), or save a key for it in Settings > Providers",
            route.base_url,
            key_env = rightkit_agent_config::env_name("<NAME>_API_KEY")
        ))));
    }
    // An empty key here can only come from a route that declared
    // `api-key-required = false`: `engine_config_for_route` refuses
    // key-required routes with no resolved credential before this layer.
    // Keyless routes are intentionally unauthenticated — send no
    // Authorization header rather than failing closed on a credential the
    // route never asked for.
    let auth_header = (!effective_api_key.trim().is_empty()).then(|| {
        (
            "Authorization".to_string(),
            format!("Bearer {effective_api_key}"),
        )
    });

    let url = url::Url::parse(&effective_base_url).map_err(|error| {
        Box::new(ProviderError::Provider(format!(
            "invalid provider URL: {error}"
        )))
    })?;
    let host = url
        .host_str()
        .ok_or_else(|| Box::new(ProviderError::Provider("provider URL has no host".into())))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| Box::new(ProviderError::Provider("provider URL has no port".into())))?;
    let addresses =
        rightkit_agent_policy::resolve_provider_endpoint(host, port, route.approved_private)
            .await
            .map_err(|error| {
                Box::new(ProviderError::Provider(format!(
                    "provider egress rejected: {error}"
                )))
            })?;
    if let Some(provider_slug) =
        rightkit_llm::agent_providers::token_plan_provider_for_base_url(&effective_base_url)
    {
        rightkit_llm::agent_providers::token_plan_auth::reserve_daemon_text_quota(provider_slug)
            .await
            .map_err(|error| {
                Box::new(ProviderError::Provider(format!(
                    "token-plan route unavailable: {error}"
                )))
            })?;
    }

    let mut public_headers = BTreeMap::new();
    // Attribution headers go to every OpenAI-compatible endpoint, or to OpenRouter only when the
    // host set `attribution_for_openrouter_only` (the stricter reading).
    if !rightkit_llm::agent_providers::host::host_options().attribution_for_openrouter_only
        || rightkit_llm::agent_providers::client::url_is_openrouter(&effective_base_url)
    {
        if let Some(homepage) = crate::host_identity::host().homepage() {
            public_headers.insert("HTTP-Referer".to_string(), homepage.to_string());
        }
        public_headers.insert(
            "X-Title".to_string(),
            rightkit_agent_config::app_name().to_string(),
        );
    }
    public_headers.extend(auth_headers);
    let mut client = OpenAiCompatClient::new_direct(
        route.model_id.clone(),
        effective_base_url,
        auth_header,
        public_headers,
        &addresses,
    );
    if let Some(effort) = &route.effort {
        client = client.with_effort(effort.clone());
    }
    if let Some(tokens) = route.thinking_budget_tokens {
        client = client.with_reasoning_budget_tokens(tokens);
    }
    if route.disable_thinking {
        client = client.with_reasoning_disabled();
    }
    client = client.with_compat(route.compat.wire);
    Ok(client)
}

pub(super) fn image_provider_profile(
    base_url: &str,
) -> rightkit_agent_engine_core::image_eviction::ImageProviderProfile {
    use rightkit_agent_engine_core::image_eviction::ImageProviderProfile;
    let host = url::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase));
    match host.as_deref() {
        Some("api.openai.com") => ImageProviderProfile::OpenAi,
        Some("openrouter.ai") => ImageProviderProfile::OpenRouter,
        Some("api.minimax.io") => ImageProviderProfile::MiniMax,
        Some("api.x.ai") => ImageProviderProfile::Xai,
        Some(_) => ImageProviderProfile::Custom,
        None => ImageProviderProfile::Unknown,
    }
}

pub(super) fn configured_image_budget_policy(
    base_url: &str,
) -> rightkit_agent_engine_core::image_eviction::ImageBudgetPolicy {
    let profile = image_provider_profile(base_url);
    let suffix = profile.as_str().to_ascii_uppercase();
    let configured = |kind: &str| {
        std::env::var(rightkit_agent_config::env_name(&format!(
            "IMAGE_REQUEST_{kind}_WATER_BYTES_{suffix}"
        )))
        .ok()
        .or_else(|| {
            std::env::var(rightkit_agent_config::env_name(&format!(
                "IMAGE_REQUEST_{kind}_WATER_BYTES"
            )))
            .ok()
        })
        .and_then(|value| value.parse::<usize>().ok())
    };
    let base = rightkit_llm::agent_providers::find_provider_by_base_url(base_url).map_or_else(
        || rightkit_agent_engine_core::image_eviction::ImageBudgetPolicy::for_profile(profile),
        |provider| {
            rightkit_agent_engine_core::image_eviction::ImageBudgetPolicy::from_provider_metadata(
                profile,
                provider.image_request_high_water_bytes,
                provider.image_request_low_water_bytes,
            )
        },
    );
    base.with_overrides(configured("HIGH"), configured("LOW"))
}

// RIGHTKIT-SERIOUS: ordered failover stays local until async P-1 lands; rightkit-llm FailoverChain is blocking and cannot wrap these async clients (report P-1).
// `attempt_dynamic_route`, `dynamic_stream_with_fallback`, `fallback_attempt_routes`,
// `provider_error_allows_model_fallback` and `stream_error_allows_fallback` are the live
// ordered-fallback chain. The classifier maps onto rightkit-llm `FailoverOn::Custom`
// (failover.rs:95-100) once the async chain is ported.

/// The client for one fallback attempt: OpenAI-style chat completions, or the native Anthropic
/// Messages API. Anthropic's OpenAI-compatibility endpoint supports no prompt caching (nor extended
/// thinking), so a route on `api.anthropic.com` uses the native protocol. Both variants expose the
/// same completed-turn and stream methods.
pub(super) enum AttemptClient {
    OpenAi(OpenAiCompatClient),
    Anthropic(AnthropicCompatClient),
}

impl AttemptClient {
    /// No reasoning on a short side call. The Anthropic client already has thinking off when its
    /// route sets `disable_thinking`.
    pub(super) fn without_reasoning(self) -> Self {
        match self {
            Self::OpenAi(client) => Self::OpenAi(client.with_reasoning_disabled()),
            anthropic => anthropic,
        }
    }

    pub(super) async fn complete_with_tools_metadata(
        self,
        wire: Vec<serde_json::Value>,
        tool_defs: Vec<serde_json::Value>,
        metadata: &ProviderRequestMetadata,
    ) -> Result<rightkit_llm::agent_providers::CompletedTurn, Box<ProviderError>> {
        match self {
            Self::OpenAi(client) => client
                .complete_with_tools_metadata(wire, tool_defs, metadata)
                .await
                .map_err(Box::new),
            Self::Anthropic(client) => client
                .complete_with_tools(wire, tool_defs, metadata.max_output_tokens)
                .await
                .map_err(Box::new),
        }
    }

    pub(super) async fn stream_with_tools_metadata(
        self,
        wire: Vec<serde_json::Value>,
        tool_defs: Vec<serde_json::Value>,
        metadata: &ProviderRequestMetadata,
    ) -> Result<rightkit_llm::agent_providers::ProviderResponseStream, Box<ProviderError>> {
        match self {
            Self::OpenAi(client) => client
                .stream_with_tools_metadata(wire, tool_defs, metadata)
                .await
                .map_err(Box::new),
            Self::Anthropic(client) => client
                .with_retry_notifier(metadata.retry_notifier.clone())
                .stream_with_tools(wire, tool_defs, metadata.max_output_tokens)
                .await
                .map_err(Box::new),
        }
    }
}

/// The provider-side cache lifetime for a request: what the engine asked for, five minutes by default.
/// What the native Anthropic client needs beyond the route: how long to cache, and every deferred tool.
#[derive(Clone)]
pub(super) struct AnthropicOptions {
    pub(super) cache_retention: rightkit_llm::agent_providers::CacheRetention,
    pub(super) deferred_tools: DeferredTools,
    /// What the native client sends as `thinking.block_binding.prefix_mismatch_behavior`.
    pub prefix_mismatch: rightkit_llm::agent_providers::ThinkingBlockBinding,
}

/// The registry whose deferred tools the native Anthropic client may surface. The definitions are
/// about a hundred JSON trees, so they are built when a request to that client is, and dropped with
/// it: no session keeps a copy, and a request to any other provider builds none.
#[derive(Clone)]
pub(crate) struct DeferredTools(pub(crate) Option<Arc<ToolRegistry>>);

impl DeferredTools {
    /// Building the definitions cost about a fifth of a request's own work, so the last few are
    /// kept, shared, and handed out while the registry they came from is the same one and would
    /// define the same tools.
    pub(crate) fn definitions(&self) -> Arc<Vec<serde_json::Value>> {
        let Some(registry) = self.0.as_ref() else {
            return Arc::default();
        };
        static KEPT: Mutex<Vec<KeptDefinitions>> = Mutex::new(Vec::new());
        let names = rightkit_agent_coding_tools::registry::deferred_tool_names(registry);
        let options = (
            rightkit_agent_coding_tools::harness_options::core_diet(),
            rightkit_agent_coding_tools::tool_options::tool_schema_strict_enums(),
        );
        let found = lock_recover(&KEPT, "kept tool definitions")
            .iter()
            .find(|kept| {
                std::ptr::eq(kept.registry.as_ptr(), Arc::as_ptr(registry))
                    && kept.options == options
                    && kept.names == names
            })
            .map(|kept| kept.definitions.clone());
        if let Some(definitions) = found {
            return definitions;
        }
        let definitions = Arc::new(rightkit_agent_coding_tools::registry::deferred_tool_defs(
            registry,
        ));
        let mut kept = lock_recover(&KEPT, "kept tool definitions");
        // An entry whose registry is gone is dead weight: its address cannot be taken again while
        // the entry holds it weakly, so it would never be found.
        kept.retain(|kept| kept.registry.strong_count() > 0);
        if kept.len() >= KEPT_DEFINITIONS {
            kept.remove(0);
        }
        kept.push(KeptDefinitions {
            registry: Arc::downgrade(registry),
            options,
            names,
            definitions: definitions.clone(),
        });
        definitions
    }
}

/// How many registries' definitions are kept: a host with more sessions at work than this builds
/// them again, as it did for every request before.
const KEPT_DEFINITIONS: usize = 4;

struct KeptDefinitions {
    registry: std::sync::Weak<ToolRegistry>,
    options: (bool, bool),
    names: Vec<String>,
    definitions: Arc<Vec<serde_json::Value>>,
}

/// One session's thinking prefix flip: the shared flag and the session name for the log line.
#[derive(Clone)]
pub(super) struct ThinkingFlip {
    pub(super) drop_block: Arc<AtomicBool>,
    pub(super) session: String,
}

/// Flip the session to `drop_block` when `error` is the thinking binding mismatch. True when the
/// caller should retry the same attempt once with `DropBlock`. Every other error, a session
/// already flipped, and `<PREFIX>_THINKING_PREFIX_FLIP=0` return false.
pub(super) fn take_thinking_flip(flip: &ThinkingFlip, error: &ProviderError) -> bool {
    if !rightkit_llm::agent_providers::is_thinking_binding_mismatch(error) {
        return false;
    }
    if std::env::var(rightkit_agent_config::env_name("THINKING_PREFIX_FLIP"))
        .is_ok_and(|value| value == "0")
    {
        return false;
    }
    if flip.drop_block.swap(true, Ordering::SeqCst) {
        return false;
    }
    let detail = error.to_string();
    tracing::warn!(
        session = %flip.session,
        detail = %detail,
        "thinking prefix mismatch: this session now sends drop_block"
    );
    true
}

/// Log the `input_transformations` the provider reported for one request.
pub(super) fn log_input_transformations(model: &str, items: &serde_json::Value) {
    tracing::info!(model, items = %items, "input_transformations");
}

impl AnthropicOptions {
    /// A side call: the five-minute cache and no deferred tools.
    pub(super) fn short() -> Self {
        Self {
            cache_retention: rightkit_llm::agent_providers::CacheRetention::Short,
            deferred_tools: DeferredTools(None),
            prefix_mismatch: rightkit_llm::agent_providers::ThinkingBlockBinding::Error,
        }
    }
}

pub(super) fn provider_cache_retention(
    metadata: &LlmRequestMetadata,
) -> rightkit_llm::agent_providers::CacheRetention {
    use rightkit_agent_engine_core::CacheRetention as Wanted;
    match metadata.cache_retention {
        Some(Wanted::None) => rightkit_llm::agent_providers::CacheRetention::None,
        Some(Wanted::Short) | None => rightkit_llm::agent_providers::CacheRetention::Short,
        Some(Wanted::Long) => rightkit_llm::agent_providers::CacheRetention::Long,
    }
}

/// Whether a route speaks the native Anthropic Messages protocol: its host is Anthropic's own
/// API (always, even with protocol `openai`), or its protocol is `anthropic`. An unrecognised
/// protocol is an error.
pub(super) fn route_protocol_is_anthropic(
    route: &ProviderRoute,
) -> Result<bool, Box<ProviderError>> {
    if route.compat.protocol == RouteProtocol::Invalid {
        return Err(Box::new(ProviderError::Provider(format!(
            "the route at {} has an unrecognised protocol; use \"openai\" or \"anthropic\"",
            route.base_url
        ))));
    }
    let anthropic_host = url::Url::parse(&route.base_url)
        .ok()
        .and_then(|url| {
            url.host_str()
                .map(|host| host.eq_ignore_ascii_case("api.anthropic.com"))
        })
        .unwrap_or(false);
    if anthropic_host {
        return Ok(true);
    }
    Ok(route.compat.protocol == RouteProtocol::Anthropic)
}

/// The native Anthropic client for a route: the provider host is re-resolved and pinned exactly as
/// `build_checked_client` does, and the key goes in `x-api-key`.
pub(super) async fn build_checked_anthropic_client(
    route: &ProviderRoute,
) -> Result<AnthropicCompatClient, Box<ProviderError>> {
    let api_key = route.api_key.trim();
    if route.api_key_required && api_key.is_empty() {
        return Err(Box::new(ProviderError::Provider(format!(
            "no API key for the route at {}: set the variable its `api-key-env` names \
             (a {key_env}), or save a key for it in Settings > Providers",
            route.base_url,
            key_env = rightkit_agent_config::env_name("<NAME>_API_KEY")
        ))));
    }
    let url = url::Url::parse(&route.base_url).map_err(|error| {
        Box::new(ProviderError::Provider(format!(
            "invalid provider URL: {error}"
        )))
    })?;
    let host = url
        .host_str()
        .ok_or_else(|| Box::new(ProviderError::Provider("provider URL has no host".into())))?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| Box::new(ProviderError::Provider("provider URL has no port".into())))?;
    let addresses =
        rightkit_agent_policy::resolve_provider_endpoint(host, port, route.approved_private)
            .await
            .map_err(|error| {
                Box::new(ProviderError::Provider(format!(
                    "provider egress rejected: {error}"
                )))
            })?;
    let auth_header = (!api_key.is_empty()).then(|| ("x-api-key".to_string(), api_key.to_string()));
    let mut client = AnthropicCompatClient::new_direct(
        route.model_id.clone(),
        route.base_url.clone(),
        auth_header,
        BTreeMap::new(),
        &addresses,
    );
    if let Some(effort) = &route.effort {
        client = client.with_effort(effort.clone());
    }
    if let Some(tokens) = route.thinking_budget_tokens {
        client = client.with_thinking_budget_tokens(tokens);
    }
    if route.disable_thinking {
        client = client.with_thinking_disabled();
    }
    Ok(client)
}

/// Build one fallback attempt's client with the request authority (or direct
/// dispatch) and submission observer applied. Shared by every attempt site.
pub(super) async fn build_attempt_client(
    route: &ProviderRoute,
    request_authority: Option<&RequestAuthorityBindingV1>,
    submission_observer: Option<&rightkit_llm::agent_providers::transport::SubmissionObserver>,
    options: AnthropicOptions,
) -> Result<AttemptClient, Box<ProviderError>> {
    let anthropic = route_protocol_is_anthropic(route)?;
    static INPUT_TRANSFORMATION_LOGGER: std::sync::Once = std::sync::Once::new();
    INPUT_TRANSFORMATION_LOGGER.call_once(|| {
        if !rightkit_llm::agent_providers::set_input_transformation_logger(
            log_input_transformations,
        ) {
            tracing::debug!("input transformation logger already installed");
        }
    });
    if anthropic {
        let mut client = build_checked_anthropic_client(route)
            .await?
            .with_cache_retention(options.cache_retention)
            .with_deferred_tools(options.deferred_tools.definitions())
            .with_thinking_block_binding(options.prefix_mismatch);
        if let Some(binding) = request_authority {
            client = client.with_request_authority(binding.clone());
        } else {
            client = client.with_direct_dispatch();
        }
        if let Some(observer) = submission_observer {
            client = client.with_submission_observer(observer.clone());
        }
        return Ok(AttemptClient::Anthropic(client));
    }
    let mut client = build_checked_client(route).await?;
    if let Some(binding) = request_authority {
        client = client.with_request_authority(binding.clone());
    } else {
        client = client.with_direct_dispatch();
    }
    if let Some(observer) = submission_observer {
        client = client.with_submission_observer(observer.clone());
    }
    Ok(AttemptClient::OpenAi(client))
}

/// Output tokens assumed for a metered call that sets no ceiling of its own.
pub(super) const ASSUMED_CALL_OUTPUT_TOKENS: u64 = 32_000;

/// Upper estimate of one metered call in microdollars: the serialized request at two bytes per
/// token and the dearest input rate (a 1-hour cache write is 2x), plus the output ceiling.
pub(super) fn estimated_call_microusd(
    routes: &[ProviderRoute],
    request_bytes: usize,
    max_output_tokens: Option<u32>,
) -> u64 {
    let prompt_tokens = (request_bytes as f64) / 2.0;
    let output_tokens = max_output_tokens.map_or(ASSUMED_CALL_OUTPUT_TOKENS, u64::from) as f64;
    routes
        .iter()
        .filter(|route| {
            rightkit_llm::agent_providers::is_priced_model(&route.model_id)
                && !rightkit_llm::agent_providers::is_subscription_billed_route(&route.base_url)
        })
        .map(|route| {
            let (prompt_price, completion_price) =
                rightkit_llm::agent_providers::price_per_1k(&route.model_id);
            let cost = prompt_tokens / 1000.0 * prompt_price * 2.0
                + output_tokens / 1000.0 * completion_price;
            rightkit_agent_engine_core::usd_to_microusd(cost).unwrap_or(1)
        })
        .max()
        .unwrap_or(1)
}

/// How each attempt of a dynamic-route request builds its client and tracks a thinking-block
/// rebind: the request authority and submission observer applied to the client, the Anthropic
/// options, and the turn's thinking-flip state.
pub(super) struct AttemptWiring {
    pub(super) request_authority: Option<RequestAuthorityBindingV1>,
    pub(super) submission_observer:
        Option<rightkit_llm::agent_providers::transport::SubmissionObserver>,
    pub(super) options: AnthropicOptions,
    pub(super) thinking_flip: ThinkingFlip,
}

/// CR-09/CR-11: the single route-selection-plus-budget attempt loop used by
/// BOTH `complete_with_metadata` and `stream_with_metadata` for a `Dynamic`
/// route. Reserves the lineage budget once (if the route is metered), then
/// tries each fallback-ordered route in turn via `op`, classifying failures
/// with `provider_error_allows_model_fallback` exactly as the completed path
/// always has. The caller gets back the successful value, the route that
/// produced it (for compaction-policy publication and cost pricing), and the
/// still-open reservation — reconciling it is the caller's job, because only
/// the caller knows when the real cost is known: immediately for a completed
/// turn, only at stream-terminus for a streamed one (see `dynamic_stream_with_fallback`).
pub(super) async fn attempt_dynamic_route<T, F, Fut>(
    lineage_budget: Option<&Arc<rightkit_agent_engine_core::LineageBudget>>,
    request_bytes: usize,
    max_output_tokens: Option<u32>,
    route: &SharedProviderRoute,
    wiring: AttemptWiring,
    mut op: F,
) -> Result<
    (
        T,
        ProviderRoute,
        Option<rightkit_agent_engine_core::LineageReservation>,
    ),
    String,
>
where
    F: FnMut(AttemptClient) -> Fut,
    Fut: std::future::Future<Output = Result<T, Box<ProviderError>>>,
{
    let AttemptWiring {
        request_authority,
        submission_observer,
        options,
        thinking_flip,
    } = wiring;
    let route = lock_recover(route, "route").clone();
    let routes = fallback_attempt_routes(&route);
    let is_metered = routes.iter().any(|route| {
        rightkit_llm::agent_providers::is_priced_model(&route.model_id)
            && !rightkit_llm::agent_providers::is_subscription_billed_route(&route.base_url)
    });
    let reservation = match (is_metered, lineage_budget) {
        (true, Some(budget)) => Some(
            budget
                .reserve_estimate_wait(estimated_call_microusd(
                    &routes,
                    request_bytes,
                    max_output_tokens,
                ))
                .await?,
        ),
        _ => None,
    };
    let mut options = options;
    let mut prior_fallback_error: Option<String> = None;
    for (index, attempt_route) in routes.iter().enumerate() {
        let result = loop {
            let result = match build_attempt_client(
                attempt_route,
                request_authority.as_ref(),
                submission_observer.as_ref(),
                options.clone(),
            )
            .await
            {
                Ok(client) => op(client).await,
                Err(error) => return Err(llm_error_message(&error)),
            };
            if let Err(error) = &result {
                if take_thinking_flip(&thinking_flip, error) {
                    options.prefix_mismatch =
                        rightkit_llm::agent_providers::ThinkingBlockBinding::DropBlock;
                    continue;
                }
            }
            break result;
        };
        match result {
            Ok(value) => return Ok((value, attempt_route.clone(), reservation)),
            Err(error) => {
                let error_text = llm_error_message(&error);
                let has_next = index + 1 < routes.len();
                if has_next && provider_error_allows_model_fallback(&error) {
                    prior_fallback_error =
                        Some(format!("{} failed: {error_text}", attempt_route.model_id));
                    continue;
                }
                if let Some(prior) = prior_fallback_error {
                    return Err(format!(
                        "{prior}; {} failed: {error_text}",
                        attempt_route.model_id
                    ));
                }
                return Err(error_text);
            }
        }
    }
    Err("provider completed without an attempt".to_string())
}

/// Establish a dynamic provider stream, then keep eligible fallback routes
/// available until the stream has emitted content or a tool call. A provider
/// can fail after headers have arrived; retrying such a stream after content
/// or a tool effect would duplicate the assistant turn, so only a stream with
/// no visible/side-effectful event may advance to its next route.
pub(super) async fn dynamic_stream_with_fallback(
    lineage_budget: Option<&Arc<rightkit_agent_engine_core::LineageBudget>>,
    route: &SharedProviderRoute,
    wire: Vec<serde_json::Value>,
    tool_defs: Vec<serde_json::Value>,
    request_metadata: ProviderRequestMetadata,
    wiring: AttemptWiring,
) -> Result<rightkit_llm::agent_providers::ProviderResponseStream, String> {
    let AttemptWiring {
        request_authority,
        submission_observer,
        options,
        thinking_flip,
    } = wiring;
    let route = lock_recover(route, "route").clone();
    let routes = fallback_attempt_routes(&route);
    let is_metered = routes.iter().any(|route| {
        rightkit_llm::agent_providers::is_priced_model(&route.model_id)
            && !rightkit_llm::agent_providers::is_subscription_billed_route(&route.base_url)
    });
    let request_bytes = encoded_bytes(&wire) + encoded_bytes(&tool_defs);
    let max_output_tokens = request_metadata.max_output_tokens;
    let reservation = match (is_metered, lineage_budget) {
        (true, Some(budget)) => Some(
            budget
                .reserve_estimate_wait(estimated_call_microusd(
                    &routes,
                    request_bytes,
                    max_output_tokens,
                ))
                .await?,
        ),
        _ => None,
    };

    let mut options = options;
    let mut prior_fallback_error = None;
    let mut first_stream = None;
    let mut first_route = None;
    let mut next_index = 0usize;
    for (index, attempt_route) in routes.iter().enumerate() {
        let result = loop {
            let result = match build_attempt_client(
                attempt_route,
                request_authority.as_ref(),
                submission_observer.as_ref(),
                options.clone(),
            )
            .await
            {
                Ok(client) => {
                    client
                        .stream_with_tools_metadata(
                            wire.clone(),
                            tool_defs.clone(),
                            &request_metadata,
                        )
                        .await
                }
                Err(error) => return Err(llm_error_message(&error)),
            };
            if let Err(error) = &result {
                if take_thinking_flip(&thinking_flip, error) {
                    options.prefix_mismatch =
                        rightkit_llm::agent_providers::ThinkingBlockBinding::DropBlock;
                    continue;
                }
            }
            break result;
        };
        match result {
            Ok(stream) => {
                first_stream = Some(stream);
                first_route = Some(attempt_route.clone());
                next_index = index + 1;
                break;
            }
            Err(error) => {
                if stream_error_allows_fallback(false, index + 1 < routes.len(), &error) {
                    prior_fallback_error = Some(error.to_string());
                    continue;
                }
                return Err(prior_fallback_error.map_or_else(
                    || llm_error_message(&error),
                    |prior| {
                        format!(
                            "{prior}; {} failed: {}",
                            attempt_route.model_id,
                            llm_error_message(&error)
                        )
                    },
                ));
            }
        }
    }

    let Some(first_stream) = first_stream else {
        return Err("provider completed without an attempt".to_string());
    };
    let first_route = first_route.expect("stream route exists when stream exists");
    let remaining_routes = routes[next_index..].to_vec();
    let output = async_stream::stream! {
        let mut reservation = reservation;
        let mut active_route = first_route;
        let mut raw_stream = Some(first_stream);
        let mut routes = remaining_routes;

        'attempts: loop {
            let mut stream = if let Some(stream) = raw_stream.take() {
                stream
            } else {
                let Some(next_route) = routes.first().cloned() else {
                    yield Err(ProviderError::Network("provider stream ended before a fallback route was available".into()));
                    return;
                };
                routes.remove(0);
                active_route = next_route.clone();
                let result = match build_attempt_client(
                    &next_route,
                    request_authority.as_ref(),
                    submission_observer.as_ref(),
                    options.clone(),
                )
                .await
                {
                    Ok(client) => {
                        client
                            .stream_with_tools_metadata(
                                wire.clone(),
                                tool_defs.clone(),
                                &request_metadata,
                            )
                            .await
                    }
                    Err(error) => Err(error),
                };
                match result {
                    Ok(stream) => stream,
                    Err(error) => {
                        if stream_error_allows_fallback(false, !routes.is_empty(), &error) {
                            continue 'attempts;
                        }
                        yield Err(*error);
                        return;
                    }
                }
            };

            let mut emitted = false;
            let mut pending_usage = None;
            while let Some(item) = stream.next().await {
                match item {
                    Ok(rightkit_llm::agent_providers::ProviderStreamEvent::Usage {
                        prompt_tokens,
                        completion_tokens,
                        cache_read_tokens,
                        cache_creation_tokens,
                    }) => {
                        if emitted {
                            if let Some(reservation) = reservation.take() {
                                reservation.reconcile_microusd(priced_turn_cost_microusd(
                                    &active_route,
                                    prompt_tokens,
                                    completion_tokens,
                                    cache_read_tokens,
                                    cache_creation_tokens,
                                ));
                            }
                            yield Ok(rightkit_llm::agent_providers::ProviderStreamEvent::Usage {
                                prompt_tokens,
                                completion_tokens,
                                cache_read_tokens,
                                cache_creation_tokens,
                            });
                        } else {
                            pending_usage = Some((
                                prompt_tokens,
                                completion_tokens,
                                cache_read_tokens,
                                cache_creation_tokens,
                            ));
                        }
                    }
                    Ok(rightkit_llm::agent_providers::ProviderStreamEvent::Finished(reason)) => {
                        if let Some((prompt_tokens, completion_tokens, cache_read_tokens, cache_creation_tokens)) = pending_usage.take() {
                            if let Some(reservation) = reservation.take() {
                                reservation.reconcile_microusd(priced_turn_cost_microusd(
                                    &active_route,
                                    prompt_tokens,
                                    completion_tokens,
                                    cache_read_tokens,
                                    cache_creation_tokens,
                                ));
                            }
                            yield Ok(rightkit_llm::agent_providers::ProviderStreamEvent::Usage {
                                prompt_tokens,
                                completion_tokens,
                                cache_read_tokens,
                                cache_creation_tokens,
                            });
                        }
                        yield Ok(rightkit_llm::agent_providers::ProviderStreamEvent::Finished(reason));
                        return;
                    }
                    Ok(event) => {
                        if matches!(
                            &event,
                            rightkit_llm::agent_providers::ProviderStreamEvent::Text(_)
                                | rightkit_llm::agent_providers::ProviderStreamEvent::Reasoning(_)
                                | rightkit_llm::agent_providers::ProviderStreamEvent::ToolCall(_)
                        ) {
                            emitted = true;
                            if let Some((prompt_tokens, completion_tokens, cache_read_tokens, cache_creation_tokens)) = pending_usage.take() {
                                if let Some(reservation) = reservation.take() {
                                    reservation.reconcile_microusd(priced_turn_cost_microusd(
                                        &active_route,
                                        prompt_tokens,
                                        completion_tokens,
                                        cache_read_tokens,
                                        cache_creation_tokens,
                                    ));
                                }
                                yield Ok(rightkit_llm::agent_providers::ProviderStreamEvent::Usage {
                                    prompt_tokens,
                                    completion_tokens,
                                    cache_read_tokens,
                                    cache_creation_tokens,
                                });
                            }
                        }
                        yield Ok(event);
                    }
                    Err(error) => {
                        if stream_error_allows_fallback(emitted, !routes.is_empty(), &error) {
                            raw_stream = None;
                            continue 'attempts;
                        }
                        yield Err(error);
                        return;
                    }
                }
            }

            let error = ProviderError::Sse("provider stream ended before completion".into());
            if stream_error_allows_fallback(emitted, !routes.is_empty(), &error) {
                raw_stream = None;
                continue 'attempts;
            }
            yield Err(error);
            return;
        }
    };
    Ok(Box::pin(output))
}

/// CR-09: compute the actual spend for a completed/streamed turn's usage
/// figures against its billed route, in microUSD, for reservation
/// reconciliation. Zero for a non-priced or subscription-billed route.
pub(super) fn priced_turn_cost_microusd(
    route: &ProviderRoute,
    prompt_tokens: u32,
    completion_tokens: u32,
    cache_read_tokens: u32,
    cache_creation_tokens: u32,
) -> u64 {
    if !rightkit_llm::agent_providers::is_priced_model(&route.model_id)
        || rightkit_llm::agent_providers::is_subscription_billed_route(&route.base_url)
    {
        return 0;
    }
    let (prompt_price, completion_price) =
        rightkit_llm::agent_providers::price_per_1k(&route.model_id);
    // Cache reads and writes are priced per model (0.025x to 0.1x for reads). A
    // flat 0.1x made read-heavy runs reach the cost ceiling several times early.
    let (cache_read_price, cache_write_price) =
        rightkit_llm::agent_providers::cache_price_per_1k(&route.model_id)
            .unwrap_or((prompt_price * 0.1, prompt_price * 1.25));
    let (input_factor, output_factor) =
        match rightkit_llm::agent_providers::long_context_tier(&route.model_id) {
            Some((threshold, input, output))
                if u64::from(prompt_tokens)
                    + u64::from(cache_read_tokens)
                    + u64::from(cache_creation_tokens)
                    > threshold =>
            {
                (input, output)
            }
            _ => (1.0, 1.0),
        };
    let cost = ((prompt_tokens as f64 / 1000.0) * prompt_price
        + (cache_read_tokens as f64 / 1000.0) * cache_read_price
        + (cache_creation_tokens as f64 / 1000.0) * cache_write_price)
        * input_factor
        + (completion_tokens as f64 / 1000.0) * completion_price * output_factor;
    rightkit_agent_engine_core::usd_to_microusd(cost).unwrap_or(0)
}

pub(super) fn fallback_attempt_routes(route: &ProviderRoute) -> Vec<ProviderRoute> {
    let mut routes = vec![ProviderRoute {
        api_key: route.api_key.clone(),
        model_id: route.model_id.clone(),
        base_url: route.base_url.clone(),
        effort: route.effort.clone(),
        thinking_budget_tokens: route.thinking_budget_tokens,
        disable_thinking: route.disable_thinking,
        fallback_models: Vec::new(),
        approved_private: route.approved_private,
        api_key_required: false,
        compat: route.compat,
    }];
    for model in fallback_models_for_primary(&route.fallback_models, &route.model_id) {
        routes.push(ProviderRoute {
            api_key: route.api_key.clone(),
            model_id: model,
            base_url: route.base_url.clone(),
            effort: route.effort.clone(),
            thinking_budget_tokens: route.thinking_budget_tokens,
            disable_thinking: route.disable_thinking,
            fallback_models: Vec::new(),
            approved_private: route.approved_private,
            api_key_required: false,
            compat: route.compat,
        });
    }
    routes
}

pub(super) fn fallback_models_for_primary(models: &[String], primary: &str) -> Vec<String> {
    let mut out = Vec::new();
    for model in models {
        let trimmed = model.trim();
        if trimmed.is_empty() || trimmed == primary || out.iter().any(|m| m == trimmed) {
            continue;
        }
        out.push(trimmed.to_string());
    }
    out
}

/// A second route is a second paid request for the same turn, so it is allowed only when the first provably did no
/// work: the request never left (connect failure, pre-send capacity refusal) or the provider gave an explicit
/// refusal (HTTP 400, 401 or 403, the typed `Auth`, or `QuotaExceeded`: a quota/billing refusal is definite and
/// unbilled, and another route or account may have credit). Everything else may have been delivered and billed, or is
/// not a definite refusal, and gets no fallback: 408, 425, 429 (typed `RateLimited` too), any 5xx, a post-send
/// `Network` error, a cut stream (`Sse`), `DeliveryUncertain`, and an in-body `Provider` error. A retryable 5xx
/// (500, 502, 503, 504, 529) on the shared stream-establishment ladder was already retried on the same route, so
/// the turn is given up rather than failed over; any other 5xx, and a 5xx on a path with no ladder (Codex
/// streams, non-streamed requests), may have been billed.
pub(super) fn provider_error_allows_model_fallback(error: &ProviderError) -> bool {
    match error {
        ProviderError::Http { status, .. } => matches!(*status, 400 | 401 | 403),
        ProviderError::NotDelivered(_) | ProviderError::Auth => true,
        // A quota/billing refusal is definite and unbilled; another route or account may have credit.
        ProviderError::QuotaExceeded(_) => true,
        // The request reached the provider before these, or the refusal is not definite: never replay it.
        ProviderError::RateLimited { .. }
        | ProviderError::Provider(_)
        | ProviderError::Network(_)
        | ProviderError::Sse(_)
        | ProviderError::DeliveryUncertain { .. } => false,
        ProviderError::Capacity(CapacityError::CapacityUnavailable { .. })
        | ProviderError::Capacity(CapacityError::FinalInsertionOverBudget { .. }) => true,
        ProviderError::Capacity(CapacityError::ContinuationReauthorizationRequired) => false,
        ProviderError::Authority(_) => false,
        ProviderError::IncompleteOutput { .. } => false,
    }
}

pub(super) fn stream_error_allows_fallback(
    emitted_visible_or_side_effect: bool,
    has_next_route: bool,
    error: &ProviderError,
) -> bool {
    !emitted_visible_or_side_effect && has_next_route && provider_error_allows_model_fallback(error)
}

/// The text a `ProviderError` carries to the engine. The engine classifies overflow from this string, so a
/// provider-reported context overflow (for example a Groq 400 "reduce the length of the messages") gets a stable
/// "context length exceeded" prefix and compacts instead of failing the run.
pub(super) fn llm_error_message(error: &ProviderError) -> String {
    if rightkit_llm::agent_providers::transport::classify_context_overflow(error) {
        format!("context length exceeded: {error}")
    } else {
        error.to_string()
    }
}

/// A completion the model declined: Anthropic ends it with `stop_reason: "refusal"` and no content. It is
/// reported as what it is (and never re-asked) instead of as a reasoning-only reply.
pub(super) const MODEL_REFUSAL_MESSAGE: &str =
    "the model declined to answer this request (stop_reason: refusal); rephrase it or try another model";

pub(super) fn is_refusal_finish(reason: &Option<String>) -> bool {
    reason
        .as_deref()
        .is_some_and(|reason| reason.eq_ignore_ascii_case("refusal"))
}

/// The provider stopped at its output limit. A reply cut there may have nothing visible left (a
/// cut-off tool call is dropped by the adapter, EFF-009); that is not a reasoning-only reply, so it
/// reaches the engine as an empty, incomplete turn and gets the output-limit retry.
pub(super) fn is_output_limit_finish(reason: &Option<String>) -> bool {
    reason.as_deref().is_some_and(|reason| {
        matches!(
            reason.trim().to_ascii_lowercase().as_str(),
            "length" | "max_tokens" | "max_output_tokens" | "token_limit" | "output_limit"
        )
    })
}

pub(super) fn sanitize_provider_content(
    text: String,
    reasoning: Option<String>,
    has_tool_calls: bool,
) -> Result<(String, Option<String>), String> {
    let (text, inline_reasoning) = strip_think_tags(&text);
    let reasoning = match (
        reasoning.filter(|value| !value.trim().is_empty()),
        inline_reasoning,
    ) {
        (Some(existing), Some(inline)) if existing.trim() != inline.trim() => {
            Some(format!("{}\n\n{}", existing.trim(), inline.trim()))
        }
        (Some(existing), _) => Some(existing.trim().to_string()),
        (None, Some(inline)) => Some(inline),
        (None, None) => None,
    };

    if text.trim().is_empty() && !has_tool_calls {
        return Err(rightkit_llm::agent_providers::transport::REASONING_ONLY_MESSAGE.to_string());
    }

    Ok((text, reasoning))
}

pub(super) const OPEN_THINK_TAG: &str = "<think>";

pub(super) const CLOSE_THINK_TAG: &str = "</think>";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StreamContentMode {
    Visible,
    Thinking,
}

/// Incremental counterpart to [`strip_think_tags`]. Only a possible split tag
/// is held between provider chunks; confirmed visible text is returned at
/// once, while thought content is captured separately. The parser is ASCII
/// case-insensitive for the provider markers and removes orphan `</think>`
/// closers just like the completed path.
pub(super) struct IncrementalContentNormalizer {
    pub(super) mode: StreamContentMode,
    pub(super) candidate: String,
    pub(super) thought: String,
    pub(super) inline_reasoning: String,
    pub(super) provider_reasoning: String,
    pub(super) leading_or_trailing_whitespace: String,
    pub(super) visible_started: bool,
    pub(super) has_tool_calls: bool,
}

impl Default for IncrementalContentNormalizer {
    fn default() -> Self {
        Self {
            mode: StreamContentMode::Visible,
            candidate: String::new(),
            thought: String::new(),
            inline_reasoning: String::new(),
            provider_reasoning: String::new(),
            leading_or_trailing_whitespace: String::new(),
            visible_started: false,
            has_tool_calls: false,
        }
    }
}

impl IncrementalContentNormalizer {
    pub(super) fn expected_tags(&self) -> &'static [&'static str] {
        match self.mode {
            StreamContentMode::Visible => &[OPEN_THINK_TAG, CLOSE_THINK_TAG],
            StreamContentMode::Thinking => &[CLOSE_THINK_TAG],
        }
    }

    pub(super) fn candidate_is_prefix(&self) -> bool {
        let candidate = self.candidate.to_ascii_lowercase();
        self.expected_tags()
            .iter()
            .any(|tag| tag.starts_with(&candidate))
    }

    pub(super) fn append_visible(&mut self, text: &str, output: &mut String) {
        for character in text.chars() {
            if !self.visible_started {
                if character.is_whitespace() {
                    continue;
                }
                self.visible_started = true;
            }
            if character.is_whitespace() {
                self.leading_or_trailing_whitespace.push(character);
            } else {
                if !self.leading_or_trailing_whitespace.is_empty() {
                    output.push_str(&self.leading_or_trailing_whitespace);
                    self.leading_or_trailing_whitespace.clear();
                }
                output.push(character);
            }
        }
    }

    pub(super) fn append_mode_text(&mut self, text: &str, output: &mut String) {
        match self.mode {
            StreamContentMode::Visible => self.append_visible(text, output),
            StreamContentMode::Thinking => self.thought.push_str(text),
        }
    }

    pub(super) fn close_thought(&mut self) {
        self.inline_reasoning.push_str(self.thought.trim());
        self.thought.clear();
    }

    pub(super) fn resolve_candidate(&mut self, output: &mut String) {
        loop {
            let lower = self.candidate.to_ascii_lowercase();
            if self.mode == StreamContentMode::Visible && lower == OPEN_THINK_TAG {
                self.candidate.clear();
                self.mode = StreamContentMode::Thinking;
                self.thought.clear();
                return;
            }
            if self.mode == StreamContentMode::Visible && lower == CLOSE_THINK_TAG {
                // Provider occasionally prefixes visible content with an
                // orphan closer. The completed path removes every one.
                self.candidate.clear();
                return;
            }
            if self.mode == StreamContentMode::Thinking && lower == CLOSE_THINK_TAG {
                self.candidate.clear();
                self.close_thought();
                self.mode = StreamContentMode::Visible;
                return;
            }
            if self.candidate_is_prefix() {
                return;
            }

            // Candidate no longer matches a marker. Preserve only its longest
            // suffix that could begin a marker, then emit the confirmed
            // prefix in the current mode. Tag candidates are <= 8 bytes, so
            // this delimiter tail stays bounded even with arbitrary chunks.
            let chars: Vec<char> = self.candidate.chars().collect();
            let mut keep = 0usize;
            for suffix_len in (1..=chars.len()).rev() {
                let suffix: String = chars[chars.len() - suffix_len..].iter().collect();
                let suffix = suffix.to_ascii_lowercase();
                if self
                    .expected_tags()
                    .iter()
                    .any(|tag| tag.starts_with(&suffix))
                {
                    keep = suffix_len;
                    break;
                }
            }
            let flush_len = chars.len().saturating_sub(keep);
            let flush: String = chars[..flush_len].iter().collect();
            self.candidate = chars[flush_len..].iter().collect();
            self.append_mode_text(&flush, output);
            if self.candidate.is_empty() {
                return;
            }
        }
    }

    pub(super) fn push_text(&mut self, text: &str) -> String {
        let mut output = String::new();
        for character in text.chars() {
            if self.candidate.is_empty() {
                if character == '<' {
                    self.candidate.push(character);
                } else {
                    self.append_mode_text(&character.to_string(), &mut output);
                }
            } else {
                self.candidate.push(character);
                self.resolve_candidate(&mut output);
            }
        }
        output
    }

    pub(super) fn push_provider_reasoning(&mut self, text: &str) {
        self.provider_reasoning.push_str(text);
    }

    /// Inline `<think>` reasoning alone (provider reasoning excluded).
    pub(super) fn inline_reasoning_only(&self) -> Option<String> {
        let inline = self.inline_reasoning.trim();
        let provider = self.provider_reasoning.trim();
        if inline.is_empty() || inline == provider {
            None
        } else if provider.is_empty() {
            Some(inline.to_string())
        } else {
            // Continues the provider text already streamed, so the engine's
            // concatenation equals the completed path's combined reasoning.
            Some(format!("\n\n{inline}"))
        }
    }

    pub(super) fn note_tool_call(&mut self) {
        self.has_tool_calls = true;
    }

    /// Whether the turn produced any visible text or tool call so far.
    pub(super) fn produced_output(&self) -> bool {
        self.visible_started || self.has_tool_calls
    }

    pub(super) fn finish(
        &mut self,
        cut_off: bool,
    ) -> Result<(String, Option<String>), &'static str> {
        let mut output = String::new();
        if !self.candidate.is_empty() {
            let candidate = std::mem::take(&mut self.candidate);
            self.append_mode_text(&candidate, &mut output);
        }
        if self.mode == StreamContentMode::Thinking {
            self.close_thought();
        }
        // A completed response trims the visible text as a whole. Leading
        // whitespace is discarded as it arrives; this tail is discarded only
        // now, after the provider has declared the turn finished.
        self.leading_or_trailing_whitespace.clear();
        if !self.visible_started && !self.has_tool_calls && !cut_off {
            return Err(rightkit_llm::agent_providers::transport::REASONING_ONLY_MESSAGE);
        }
        let provider = self.provider_reasoning.trim();
        let inline = self.inline_reasoning.trim();
        let reasoning = match (provider.is_empty(), inline.is_empty()) {
            (false, false) if provider != inline => Some(format!("{provider}\n\n{inline}")),
            (false, _) => Some(provider.to_string()),
            (true, false) => Some(inline.to_string()),
            (true, true) => None,
        };
        Ok((output, reasoning))
    }
}
