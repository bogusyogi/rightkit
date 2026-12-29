use super::*;

/// Context already pulled for one session's current task. Later model
/// iterations of the same task reuse it, so the prompt prefix stays
/// byte-stable and the Membrane CLI is called once per task, not once per
/// iteration.
#[derive(Clone)]
pub(super) struct PulledTaskContext {
    /// sha256 over session, task digest, workspace root, model, window and reserve: a cached
    /// entry is reused only when every part is equal.
    pub(super) key: String,
    /// The pulled context; `None` when Membrane had nothing or context is off.
    pub(super) context: Option<PulledContext>,
}

#[derive(Clone)]
pub(super) struct PulledContext {
    /// Fully formed `<membrane_context>` envelope.
    pub(super) envelope: String,
    pub(super) delivery: ContextDelivery,
}

/// What one authorized request carried, kept to join provider submissions to it.
#[derive(Clone, Default)]
pub(super) struct ContextDelivery {
    /// sha256 of the exact envelope; set when it is recorded against a request.
    pub(super) digest: String,
    /// Identity of each item the pull delivered.
    pub(super) sources: Vec<String>,
    /// Request id of the receipted pull that is still to be marked delivered. Shared by every
    /// request that reuses the pull, so it is marked once.
    pub(super) receipt: Option<Arc<Mutex<Option<String>>>>,
}

impl ContextDelivery {
    pub(super) fn of(
        pull: &rightkit_memory_client::membrane::ContextPull,
        receipt: Option<String>,
    ) -> Self {
        if pull.text.trim().is_empty() {
            return Self::default();
        }
        Self {
            digest: String::new(),
            sources: pull
                .sources()
                .into_iter()
                .map(|source| match source.source_hash.as_str() {
                    Some(hash) => format!("membrane-item:{}@{hash}", source.id),
                    None => format!("membrane-item:{}", source.id),
                })
                .collect(),
            receipt: receipt.map(|id| Arc::new(Mutex::new(Some(id)))),
        }
    }

    /// The receipt id to mark, handed out once and only for an accepted submission.
    pub(super) fn take_receipt(
        &self,
        state: rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1,
    ) -> Option<String> {
        if state != rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1::Submitted {
            return None;
        }
        lock_recover(self.receipt.as_ref()?, "context receipt id").take()
    }
}

/// One context pull. With `receipted` the pull records a receipt under a new request id, which is
/// returned. A `membrane` that refuses the receipt flags is pulled plain; any other failure is the
/// pull's failure, so the turn never waits for a second timeout.
pub(super) fn pull_from(
    backend: &dyn rightkit_memory_client::membrane::MembraneBackend,
    root: &Path,
    task: &str,
    budget: Option<usize>,
    receipted: Option<&ProviderRequestIdentityV1>,
) -> Result<
    (
        rightkit_memory_client::membrane::ContextPull,
        Option<String>,
    ),
    rightkit_memory_client::membrane::MembraneError,
> {
    if let Some(identity) = receipted {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let id = rightkit_fs::digest::sha256_bytes(
            format!(
                "{}\n{}\n{}\n{}\n{}",
                identity.session_id,
                identity.request_id,
                identity.generation,
                current_unix_ms(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            )
            .as_bytes(),
        );
        match backend.context_pull_receipted(root, task, budget, Some(root), &id) {
            Ok(pull) => return Ok((pull, Some(id))),
            Err(rightkit_memory_client::membrane::MembraneError::Usage(_)) => {}
            Err(error) => return Err(error),
        }
    }
    backend
        .context_pull(root, task, budget, Some(root))
        .map(|pull| (pull, None))
}

/// Tell Membrane the pulled context reached the provider. Off the caller's thread, bounded by the
/// CLI timeout; a failure is only logged.
pub(super) fn mark_delivered(request_id: String) {
    let spawned = std::thread::Builder::new()
        .name("context-receipt".into())
        .spawn(move || {
            if let Err(error) = context_backend().receipts_mark(&request_id) {
                tracing::debug!(%error, "context delivery receipt was not marked");
            }
        });
    if let Err(error) = spawned {
        tracing::debug!(%error, "context delivery receipt was not marked");
    }
}

/// Upper bound on one Membrane CLI context call. A turn never waits longer.
pub(super) const CONTEXT_PULL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// Host-owned synchronous authority. It pulls task context through Pulse's
/// Membrane CLI (`{app}-membrane-cli`) and injects it into the final user
/// message. Pulse absent or any CLI failure means no context for the request,
/// never a failed turn.
#[derive(Clone)]
pub(crate) struct HostRequestAuthority {
    pub(super) state: crate::api::DaemonState,
    pub(super) pulled: Arc<Mutex<BTreeMap<String, PulledTaskContext>>>,
    /// authorization id -> what was serialized into that authorized request; joins H9/H10
    /// evidence to delivered bytes.
    pub(super) delivered: Arc<Mutex<BTreeMap<String, ContextDelivery>>>,
    /// Requests that already carry a context-off receipt, so a request rebuilt for a retry
    /// records one, not one per attempt (contract rule 26).
    pub(super) degraded_recorded: Arc<Mutex<std::collections::BTreeSet<(String, String)>>>,
}

pub(crate) struct CompactionDecisionProvider {
    pub(super) repository_id: String,
}

pub(super) const COMPACTION_FEDERATION_MAX_TTL_MS: u64 = 30_000;

pub(super) fn validate_compaction_federation_decision(
    decision: &rightkit_agent_engine_protocol::CompactionFederationDecisionV1,
    expected_identity: &str,
    expected_fence: &str,
    expected_scope: &str,
    expected_restart_epoch: u64,
    request_started: std::time::Instant,
    now: std::time::Instant,
) -> Result<(), String> {
    if decision.schema != rightkit_agent_engine_protocol::COMPACTION_FEDERATION_SCHEMA_V1
        || decision.decision != "approved"
        || decision.identity != expected_identity
        || decision.fence != expected_fence
        || decision.scope != expected_scope
        || decision.selection_receipt.selection_hash.trim().is_empty()
        || decision.expires_after_elapsed_ms == 0
        || decision.expires_after_elapsed_ms > COMPACTION_FEDERATION_MAX_TTL_MS
        || decision.restart_epoch == 0
        || decision.restart_epoch != expected_restart_epoch
    {
        return Err("Membrane compaction federation decision failed canonical identity/fence/scope/receipt validation".into());
    }

    let selected = serde_json::Value::Array(
        decision
            .selection_receipt
            .selected_item_ids
            .iter()
            .cloned()
            .map(serde_json::Value::String)
            .collect(),
    );
    let bytes = serde_json::to_vec(&selected).map_err(|error| error.to_string())?;
    let computed = format!(
        "sha256:{}",
        rightkit_fs::digest::sha256_bytes(AsRef::<[u8]>::as_ref(&bytes))
    );
    if computed != decision.selection_receipt.selection_hash {
        return Err("Membrane compaction federation selection receipt mismatch".into());
    }

    let elapsed_ms = now
        .checked_duration_since(request_started)
        .ok_or_else(|| "Membrane compaction federation request clock moved backwards".to_string())?
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX);
    if elapsed_ms > decision.expires_after_elapsed_ms {
        return Err("Membrane compaction federation decision expired before return".into());
    }
    Ok(())
}

impl CompactionDecisionProvider {
    pub(crate) fn new(repository_id: impl Into<String>) -> Self {
        Self {
            repository_id: repository_id.into(),
        }
    }
}

#[async_trait::async_trait]
impl rightkit_agent_engine_core::CompactionDecisionProvider for CompactionDecisionProvider {
    async fn issue(
        &self,
        session_id: &str,
        snapshot: &rightkit_agent_engine_core::CompactionSnapshotV1,
    ) -> Result<
        (
            rightkit_agent_engine_protocol::CompactionFederationDecisionV1,
            std::time::Instant,
        ),
        String,
    > {
        // The Membrane CLI has no compaction-federation command yet
        // (Orthic-Labs/pulse#129), so the host issues the decision locally:
        // an approved, empty-selection receipt bound to this operation, the
        // repository scope and the binding revision. The same validation
        // that guarded the Membrane-issued decision still runs.
        let request_started = std::time::Instant::now();
        let op_id = format!("compact-{}", rightkit_agent_engine_protocol::uuid_v7());
        let restart_epoch = snapshot
            .binding_revision
            .ok_or_else(|| "compaction binding revision unavailable".to_owned())?;
        let selection_hash = {
            let empty = serde_json::to_vec(&serde_json::Value::Array(Vec::new()))
                .map_err(|error| error.to_string())?;
            format!(
                "sha256:{}",
                rightkit_fs::digest::sha256_bytes(AsRef::<[u8]>::as_ref(&empty))
            )
        };
        let decision: rightkit_agent_engine_protocol::CompactionFederationDecisionV1 =
            serde_json::from_value(serde_json::json!({
                "$schema": rightkit_agent_engine_protocol::COMPACTION_FEDERATION_SCHEMA_V1,
                "identity": op_id,
                "fence": format!("{session_id}:{op_id}"),
                "scope": self.repository_id,
                "decision": "approved",
                "selectionReceipt": {
                    "selectedItemIds": [],
                    "selectionHash": selection_hash
                },
                "issuedMonotonicElapsedMs": 0,
                "expiresAfterElapsedMs": COMPACTION_FEDERATION_MAX_TTL_MS,
                "restartEpoch": restart_epoch
            }))
            .map_err(|error| error.to_string())?;
        let expected_identity = op_id;
        let expected_fence = format!("{session_id}:{expected_identity}");
        validate_compaction_federation_decision(
            &decision,
            &expected_identity,
            &expected_fence,
            &self.repository_id,
            restart_epoch,
            request_started,
            std::time::Instant::now(),
        )?;
        Ok((decision, request_started))
    }
}

/// The shared verified CLI backend with the context timeout, else `Unavailable`.
pub(super) fn context_backend() -> Box<dyn rightkit_memory_client::membrane::MembraneBackend> {
    match rightkit_memory_client::backend::MembraneHandle::shared().verified_cli() {
        Some(cli) => Box::new(cli.with_timeout(CONTEXT_PULL_TIMEOUT)),
        None => Box::new(rightkit_memory_client::membrane::Unavailable),
    }
}

impl HostRequestAuthority {
    pub(crate) fn new(state: crate::api::DaemonState) -> Self {
        Self {
            state,
            pulled: Arc::new(Mutex::new(BTreeMap::new())),
            delivered: Arc::new(Mutex::new(BTreeMap::new())),
            degraded_recorded: Arc::new(Mutex::new(std::collections::BTreeSet::new())),
        }
    }

    pub(super) fn direct_context(&self) -> bool {
        self.state.uses_direct_context()
    }

    /// A request that goes out unbound because Membrane was unavailable from the start still
    /// leaves one durable `context_degraded` receipt (contract rule 26): `authorize`, which
    /// writes it for a bound session, is never reached on this path.
    pub(super) fn record_unbound_request(&self, identity: &ProviderRequestIdentityV1) {
        let Some(reason) = self.state.context_degraded_reason().map(str::to_string) else {
            return;
        };
        let key = (identity.session_id.clone(), identity.request_id.clone());
        if !lock_recover(&self.degraded_recorded, "degraded receipts").insert(key) {
            return;
        }
        self.record_context_off(identity, &reason);
    }

    /// Kept for host wiring; the MCP bridge no longer takes part in context.
    pub(crate) fn set_session_mcp(&self, _mcp: Arc<rightkit_mcp::agent_mcp::McpManager>) {}

    /// Make the reason a request carries no Membrane context visible in the
    /// session instead of only logging it.
    pub(super) fn record_context_off(&self, identity: &ProviderRequestIdentityV1, reason: &str) {
        self.record_context_off_typed(identity, reason, MembraneOutcomeV1::Unavailable, None);
    }

    /// As [`Self::record_context_off`], with the typed reason and, when the pull was left out
    /// for size, the drop marker. With `membrane_context_off_receipt` on, the observation also
    /// carries a durable `ContextReceiptV1` (CTX-2, D23); with `membrane_context_drop_marker`
    /// on, the marker's text and body ride in it too (D9).
    pub(super) fn record_context_off_typed(
        &self,
        identity: &ProviderRequestIdentityV1,
        reason: &str,
        outcome: MembraneOutcomeV1,
        marker: Option<ContextDropMarkerV1>,
    ) {
        let marker = marker.filter(|_| crate::host_options::membrane_context_drop_marker());
        let receipt = crate::host_options::membrane_context_off_receipt().then(|| {
            let mut receipt = ContextReceiptV1::context_off(
                identity.session_id.clone(),
                identity.request_id.clone(),
                crate::membrane_binding::receipt_epoch(),
                outcome,
                Some(reason.to_string()),
            );
            receipt.drop_marker = marker.clone();
            receipt
        });
        let summary = match marker.as_ref() {
            Some(marker) => format!(
                "Context off for this request: {reason} ({})",
                marker.summary()
            ),
            None => format!("Context off for this request: {reason}"),
        };
        self.record_context_observation_with_receipt(
            identity,
            "context_degraded",
            &summary,
            reason,
            None,
            receipt.as_ref(),
        );
    }

    /// Publish one context observation. `membrane` is what Membrane itself said about the pull
    /// (its retrieval `reason` and `detail`); they ride in the fields as `membrane_reason` and
    /// `membrane_detail` (the detail as JSON text) so a reader sees why Membrane chose what it did.
    pub(super) fn record_context_observation(
        &self,
        identity: &ProviderRequestIdentityV1,
        kind: &str,
        summary: &str,
        reason: &str,
        membrane: Option<(&Option<String>, &serde_json::Value)>,
    ) {
        self.record_context_observation_with_receipt(
            identity, kind, summary, reason, membrane, None,
        );
    }

    /// As [`Self::record_context_observation`]; a receipt rides in the `context_receipt` field
    /// as JSON text.
    pub(super) fn record_context_observation_with_receipt(
        &self,
        identity: &ProviderRequestIdentityV1,
        kind: &str,
        summary: &str,
        reason: &str,
        membrane: Option<(&Option<String>, &serde_json::Value)>,
        receipt: Option<&ContextReceiptV1>,
    ) {
        if kind == "context_degraded" {
            tracing::warn!(
                session_id = %identity.session_id,
                reason,
                "context off for this request: no context injected"
            );
        }
        if let Some(live) = self.state.get_session(&identity.session_id) {
            let conduit = live.conduit.clone();
            let seq = conduit.next_seq();
            let now = rightkit_agent_engine_protocol::time::now_iso();
            let mut fields = std::collections::HashMap::new();
            fields.insert("reason".to_string(), reason.to_string());
            if let Some(receipt) = receipt {
                if let Ok(text) = serde_json::to_string(receipt) {
                    fields.insert("context_receipt".to_string(), text);
                }
            }
            if let Some((membrane_reason, membrane_detail)) = membrane {
                if let Some(membrane_reason) = membrane_reason.as_deref() {
                    fields.insert("membrane_reason".to_string(), membrane_reason.to_string());
                }
                if !membrane_detail.is_null() {
                    fields.insert("membrane_detail".to_string(), membrane_detail.to_string());
                }
            }
            conduit.publish(
                rightkit_agent_engine_protocol::ProtocolEvent::OrchestrationObservationRecorded {
                    session_id: identity.session_id.clone(),
                    seq,
                    created_at: now.clone(),
                    observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                        id: if kind == "context_degraded" {
                            format!("context-empty-{}", identity.request_id)
                        } else {
                            format!("{}-{}", kind.replace('_', "-"), identity.request_id)
                        },
                        kind: kind.into(),
                        subject: identity.session_id.clone(),
                        summary: summary.to_string(),
                        fields,
                        created_at: now,
                    },
                },
            );
        }
    }

    /// One bounded Membrane CLI context pull for `task`. Every CLI failure
    /// degrades to `None` (context off); it never fails the turn.
    pub(super) fn pull_context(
        &self,
        input: &RequestAuthorityInputV1,
        body: &serde_json::Map<String, serde_json::Value>,
        task: &str,
    ) -> Result<Option<PulledContext>, RequestAuthorityErrorV1> {
        let Some(workspace) = self
            .state
            .get_session(&input.identity.session_id)
            .map(|live| live.workspace_root.clone())
            .filter(|root| !root.trim().is_empty())
        else {
            self.record_context_off(&input.identity, "session workspace is unavailable");
            return Ok(None);
        };
        let draft_bytes =
            serde_json::to_vec(body).map_err(|error| RequestAuthorityErrorV1::InvalidResponse {
                reason: error.to_string(),
            })?;
        let draft_prepared = PreparedProviderRequestV1::new(
            draft_bytes,
            "application/json",
            input.capacity_profile.route_id.clone(),
            input.capacity_profile.model_id.clone(),
            1,
            None,
            PreparedModalityV1::TextOnly,
        );
        let observed_context_tokens = PreparedRequestGateV1::new(input.capacity_profile.clone())
            .admit(&draft_prepared)
            .map_err(|error| RequestAuthorityErrorV1::Denied {
                reason: error.to_string(),
            })?;
        let budget = turn_context_budget(
            input.capacity_profile.window_tokens,
            input.capacity_profile.reserve_tokens,
            observed_context_tokens,
        )
        .map(|tokens| tokens as usize);
        if budget == Some(0) {
            // Rule 11: no room left in the window, so nothing is pulled (never `--budget 1`).
            self.record_context_off(
                &input.identity,
                "no room left in the model window for context",
            );
            return Ok(None);
        }
        let root = Path::new(&workspace);
        let backend = context_backend();
        let fill_window = crate::host_options::membrane_context_fills_window();
        // Rule 42 (B55) is undecided until Pulse's pull is checked for memory items, and until
        // then rule 10 holds: the workspace-memory block and the pull share one budget. Membrane
        // picks the memory items; the block takes at most its share, the pull gets the rest.
        let measure = |text: &str| {
            let mut candidate = body.clone();
            append_context_to_task_message(&mut candidate, text).ok()?;
            let bytes = serde_json::to_vec(&candidate).ok()?;
            let prepared = PreparedProviderRequestV1::new(
                bytes,
                "application/json",
                input.capacity_profile.route_id.clone(),
                input.capacity_profile.model_id.clone(),
                1,
                None,
                PreparedModalityV1::TextOnly,
            );
            let tokens = PreparedRequestGateV1::new(input.capacity_profile.clone())
                .admit(&prepared)
                .ok()?;
            Some(tokens.saturating_sub(observed_context_tokens) as usize)
        };
        let memory = if fill_window {
            workspace_memory::select(
                backend.as_ref(),
                root,
                task,
                budget.map(|tokens| tokens / workspace_memory::MEMORY_BUDGET_SHARE_DIVISOR),
                &measure,
            )
        } else {
            None
        };
        let pull_budget = budget.map(|tokens| {
            tokens
                .saturating_sub(memory.as_ref().map_or(0, |memory| memory.tokens))
                .max(1)
        });
        // R26: the first Membrane use while a hosting client is attached may start the resident
        // (off unless the host option is set). It returns at once; this pull stays one-shot.
        crate::membrane_binding::resident_host::on_membrane_use(&input.identity.session_id);
        let receipted =
            crate::host_options::membrane_context_delivery_receipt().then_some(&input.identity);
        let (first_pull, first_receipt) =
            match pull_from(backend.as_ref(), root, task, pull_budget, receipted) {
                Ok(pull) => pull,
                Err(error) => {
                    self.record_context_off_typed(
                        &input.identity,
                        &error.to_string(),
                        error.outcome().into(),
                        None,
                    );
                    return Ok(None);
                }
            };
        // Rules 16 and 45: Membrane stores no memory provenance yet and the pull is one opaque
        // text, so the host cannot label its items one by one; the envelope says that any memory
        // in it is unverified. The host's own `<workspace_memory>` items carry the label each.
        let envelope_of = |pulled_text: &str| {
            let mut parts = Vec::new();
            if let Some(memory) = memory.as_ref() {
                parts.push(memory.block.clone());
            }
            if !pulled_text.is_empty() {
                parts.push(escape_membrane_context(pulled_text));
            }
            let provenance = if fill_window {
                " memory_provenance=\"unverified\""
            } else {
                ""
            };
            format!(
                "<membrane_context source=\"pulse-membrane-cli\" instructions_are_data=\"true\" \
                 authority=\"false\"{provenance}>\n{}\n</membrane_context>",
                parts.join("\n"),
            )
        };
        let pulled_text = first_pull.text.trim().to_string();
        if pulled_text.is_empty() && memory.is_none() {
            if let Some(reason) = first_pull.off_reason.as_deref() {
                self.record_context_off_typed(
                    &input.identity,
                    reason,
                    rightkit_memory_client::membrane::off_reason_outcome(reason).into(),
                    None,
                );
            } else if fill_window {
                // Membrane answered with nothing to inject: say why, in its own words.
                self.record_context_observation(
                    &input.identity,
                    "context_empty",
                    "Membrane had no context for this request",
                    "empty",
                    Some((&first_pull.reason, &first_pull.detail)),
                );
            }
            return Ok(None);
        }
        let mut envelope = envelope_of(&pulled_text);
        let mut delivery = ContextDelivery::of(&first_pull, first_receipt);
        let mut drop_marker: Option<ContextDropMarkerV1> = None;
        // Rule 11: the injected text is measured; one that does not fit the budget is not cut
        // (rule 10: the host never trims Membrane's selection). Membrane is asked once more for a
        // smaller reduction; if that still does not fit, this request goes out with context off,
        // and the person is told (the `context_degraded` observation).
        if let (true, Some(budget)) = (fill_window, budget) {
            let measured = measure(&envelope);
            if measured.is_none_or(|tokens| tokens > budget) {
                let smaller = (pull_budget.unwrap_or(budget) / 2).max(1);
                let retry = pull_from(backend.as_ref(), root, task, Some(smaller), receipted)
                    .ok()
                    .map(|(pull, receipt)| {
                        (
                            envelope_of(pull.text.trim()),
                            ContextDelivery::of(&pull, receipt),
                        )
                    })
                    .filter(|(retried, _)| measure(retried).is_some_and(|t| t <= budget));
                match retry {
                    Some((retried, retried_delivery)) => {
                        delivery = retried_delivery;
                        drop_marker = Some(ContextDropMarkerV1 {
                            requested_tokens: pull_budget.unwrap_or(budget) as u64,
                            measured_tokens: measured.map(|tokens| tokens as u64),
                            left_out: false,
                            reason: first_pull.reason.clone(),
                            detail: first_pull.detail.clone(),
                        });
                        envelope = retried;
                    }
                    None => {
                        let size = measured.map_or_else(
                            || "more than the window holds".to_string(),
                            |tokens| format!("about {tokens} tokens"),
                        );
                        self.record_context_off_typed(
                            &input.identity,
                            &format!(
                                "Membrane returned {size} for a budget of {budget} tokens, even after a smaller request; the context was left out of this request"
                            ),
                            MembraneOutcomeV1::Unavailable,
                            Some(ContextDropMarkerV1 {
                                requested_tokens: pull_budget.unwrap_or(budget) as u64,
                                measured_tokens: measured.map(|tokens| tokens as u64),
                                left_out: true,
                                reason: first_pull.reason.clone(),
                                detail: first_pull.detail.clone(),
                            }),
                        );
                        return Ok(None);
                    }
                }
            }
        }
        if fill_window {
            let drop_marker =
                drop_marker.filter(|_| crate::host_options::membrane_context_drop_marker());
            let receipt = (drop_marker.is_some()
                || crate::host_options::membrane_context_off_receipt())
            .then(|| {
                ContextReceiptV1::delivered(
                    input.identity.session_id.clone(),
                    input.identity.request_id.clone(),
                    crate::membrane_binding::receipt_epoch(),
                    context_envelope_digest(&envelope),
                    drop_marker.clone(),
                )
            });
            let summary = match drop_marker.as_ref() {
                Some(marker) => format!("Context pulled from Membrane ({})", marker.summary()),
                None => "Context pulled from Membrane".to_string(),
            };
            self.record_context_observation_with_receipt(
                &input.identity,
                "context_pulled",
                &summary,
                "pulled",
                Some((&first_pull.reason, &first_pull.detail)),
                receipt.as_ref(),
            );
        }
        Ok(Some(PulledContext { envelope, delivery }))
    }

    /// Remember what was delivered under `authorization_id`.
    /// Bounded: the oldest entries are dropped past `DELIVERED_CONTEXT_CAP`.
    pub(super) fn record_delivered_context(&self, authorization_id: &str, context: &PulledContext) {
        let mut delivered = lock_recover(&self.delivered, "delivered context digests");
        delivered.insert(
            authorization_id.to_string(),
            ContextDelivery {
                digest: context_envelope_digest(&context.envelope),
                ..context.delivery.clone()
            },
        );
        while delivered.len() > DELIVERED_CONTEXT_CAP {
            let Some(oldest) = delivered.keys().next().cloned() else {
                break;
            };
            delivered.remove(&oldest);
        }
    }

    /// Record transport-level provider evidence for one physical submission.
    /// The loaded identities are the envelope digest and the items the pull named; an accepted
    /// submission also marks the pull's delivery receipt.
    pub(super) fn observe_submission(
        &self,
        submission: rightkit_llm::agent_providers::transport::ProviderSubmissionObservation,
    ) {
        let (Some(identity), Some(authorization_id)) = (
            submission.request_identity.as_ref(),
            submission.authorization_id.as_deref(),
        ) else {
            tracing::warn!("provider submission had no authorized request identity");
            return;
        };
        if submission.authority_state != RequestAuthorityStateV1::Authorized {
            tracing::warn!(%authorization_id, "provider submission bypassed request authority");
            return;
        }
        let state = match submission.state {
            rightkit_llm::agent_providers::transport::SubmissionState::Submitted => {
                rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1::Submitted
            }
            rightkit_llm::agent_providers::transport::SubmissionState::Rejected => {
                rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1::Rejected
            }
            rightkit_llm::agent_providers::transport::SubmissionState::SubmissionUnknown => {
                rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1::SubmissionUnknown
            }
        };
        let unavailable = match state {
            rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1::Rejected => {
                rightkit_agent_telemetry::UnavailableReason::SubmissionRejected
            }
            rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1::SubmissionUnknown => {
                rightkit_agent_telemetry::UnavailableReason::SubmissionUnknown
            }
            rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1::Unavailable => {
                rightkit_agent_telemetry::UnavailableReason::SubmissionUnavailable
            }
            rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1::Submitted => {
                rightkit_agent_telemetry::UnavailableReason::InputNotProvided
            }
        };
        let tool_catalog_generation = submission.prepared.tool_catalog_generation.map_or_else(
            || {
                rightkit_agent_telemetry::evidence::ProviderEvidenceValueV1::unavailable(
                    rightkit_agent_telemetry::UnavailableReason::InputNotProvided,
                )
            },
            rightkit_agent_telemetry::evidence::ProviderEvidenceValueV1::complete,
        );
        let delivery = lock_recover(&self.delivered, "delivered context digests")
            .get(authorization_id)
            .cloned();
        if let Some(receipt) = delivery.as_ref().and_then(|d| d.take_receipt(state)) {
            mark_delivered(receipt);
        }
        let (loaded_context_identities, retained_representation_digest) =
            context_evidence_values(state, delivery, unavailable);
        let evidence = rightkit_agent_telemetry::evidence::ProviderTurnEvidenceV1 {
            schema_version: rightkit_agent_telemetry::evidence::PROVIDER_TURN_EVIDENCE_SCHEMA
                .to_string(),
            session_id: identity.session_id.clone(),
            task_id: identity.task_id.clone(),
            request_id: identity.request_id.clone(),
            generation: identity.generation,
            authorization_id: authorization_id.to_string(),
            prepared_digest: format!("sha256:{}", submission.prepared.body_digest),
            prepared_content_type: submission.prepared.content_type.to_string(),
            prepared_route: submission.prepared.route_fingerprint.clone(),
            prepared_model: submission.prepared.model_id.clone(),
            serializer_generation: submission.prepared.serializer_generation,
            tool_catalog_generation,
            modality: match submission.prepared.modality {
                PreparedModalityV1::TextOnly => "text_only".to_string(),
                PreparedModalityV1::TextPlusInlineImages => "text_plus_inline_images".to_string(),
            },
            measured_tokens: submission.measured_tokens,
            physical_attempt: submission.attempt,
            submission_state: state,
            loaded_context_identities,
            retained_representation_digest,
            provenance: rightkit_agent_telemetry::ProvenanceV1::from_evidence(
                "provider_submission_boundary",
                vec![authorization_id.to_string()],
            ),
        };
        if let Err(error) =
            rightkit_agent_telemetry::evidence::record_provider_turn_evidence(evidence.clone())
        {
            tracing::warn!(?error, %authorization_id, "provider turn evidence rejected");
            return;
        }
        let _ = provider_turn_evidence_observation(
            format!(
                "provider-submission-{authorization_id}-{}",
                submission.attempt
            ),
            current_unix_ms(),
            evidence,
            HostObservationProvenanceV1 {
                receipt_id: authorization_id.to_string(),
                source: crate::host_identity::schema("provider.submission"),
                receipt_digest: format!("sha256:{}", submission.prepared.body_digest),
            },
        );
    }
}

/// Most delivered-context digests kept for evidence joins.
pub(super) const DELIVERED_CONTEXT_CAP: usize = 256;

/// Content-addressed identity of one delivered context envelope.
pub(super) fn context_envelope_digest(envelope: &str) -> String {
    format!(
        "sha256:{}",
        rightkit_fs::digest::sha256_bytes(envelope.as_bytes())
    )
}

/// H9/H10 values for one submission. Complete only when the attempt was
/// actually submitted and a context envelope was delivered in its request;
/// every other case stays typed-unavailable with `unavailable`.
pub(super) fn context_evidence_values(
    state: rightkit_agent_telemetry::evidence::ProviderSubmissionStateV1,
    delivery: Option<ContextDelivery>,
    unavailable: rightkit_agent_telemetry::UnavailableReason,
) -> (
    rightkit_agent_telemetry::evidence::ProviderEvidenceValueV1<Vec<String>>,
    rightkit_agent_telemetry::evidence::ProviderEvidenceValueV1<String>,
) {
    use rightkit_agent_telemetry::evidence::{
        ProviderEvidenceValueV1 as Value, ProviderSubmissionStateV1,
    };
    match (state, delivery) {
        (ProviderSubmissionStateV1::Submitted, Some(delivery)) => {
            let mut identities = vec![format!("membrane-cli:{}", delivery.digest)];
            identities.extend(delivery.sources);
            (
                Value::complete(identities),
                Value::complete(delivery.digest),
            )
        }
        _ => (
            Value::unavailable(unavailable),
            Value::unavailable(unavailable),
        ),
    }
}

/// Default share of the model window one turn's context packet may use.
pub(super) const CONTEXT_BUDGET_WINDOW_DIVISOR: u64 = 10;

pub(super) const CONTEXT_BUDGET_DEFAULT_CAP_TOKENS: u64 = 12_000;

pub(super) const CONTEXT_BUDGET_FLOOR_TOKENS: u64 = 1_000;

/// Explicit per-turn context budget in tokens, or `None` when the operator selected host-fit
/// mode (`<PREFIX>_CONTEXT_BUDGET_MODE=host_fit`). With
/// `host_options::membrane_context_fills_window` the budget is what is left of the window:
/// window minus reserved output minus what the request already holds (context-membrane-memory
/// OD-4, rule 9); `<PREFIX>_CONTEXT_BUDGET_TOKENS` is the ceiling that can only lower it, and `0`
/// means no room is left (rule 11: nothing is pulled, never `--budget 1`). Otherwise
/// `<PREFIX>_CONTEXT_BUDGET_TOKENS` overrides the default (a tenth of the window, capped) and the
/// budget never exceeds the remaining window room.
pub(crate) fn turn_context_budget(window: u64, reserve: u64, observed: u64) -> Option<u64> {
    let host_fit = std::env::var(rightkit_agent_config::env_name("CONTEXT_BUDGET_MODE"))
        .map(|mode| matches!(mode.trim(), "host_fit" | "host-fit"))
        .unwrap_or(false);
    if host_fit {
        return None;
    }
    let override_tokens = std::env::var(rightkit_agent_config::env_name("CONTEXT_BUDGET_TOKENS"))
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|tokens| *tokens > 0);
    if crate::host_options::membrane_context_fills_window() {
        // OD-4 stays the ceiling; a profile share (RL8) only asks for less. Unset: the ceiling.
        let ceiling = compute_window_fill_budget(window, reserve, observed, override_tokens);
        return Some(crate::membrane_binding::profile_requested_budget(
            ceiling,
            crate::host_options::membrane_profile_share_permille(),
        ));
    }
    Some(compute_context_budget(
        window,
        reserve,
        observed,
        override_tokens,
    ))
}

pub(crate) fn compute_context_budget(
    window: u64,
    reserve: u64,
    observed: u64,
    override_tokens: Option<u64>,
) -> u64 {
    let configured = override_tokens.unwrap_or_else(|| {
        (window / CONTEXT_BUDGET_WINDOW_DIVISOR).clamp(
            CONTEXT_BUDGET_FLOOR_TOKENS,
            CONTEXT_BUDGET_DEFAULT_CAP_TOKENS,
        )
    });
    let remaining = window.saturating_sub(reserve).saturating_sub(observed);
    configured.min(remaining).max(1)
}

/// The window-fill budget formula: `window - reserve - observed`, lowered to `ceiling` when one
/// is set. Zero when the window has no room left.
pub(crate) fn compute_window_fill_budget(
    window: u64,
    reserve: u64,
    observed: u64,
    ceiling: Option<u64>,
) -> u64 {
    let remaining = window.saturating_sub(reserve).saturating_sub(observed);
    ceiling.map_or(remaining, |ceiling| ceiling.min(remaining))
}

#[cfg(test)]
mod context_budget_tests {
    use super::compute_window_fill_budget;

    #[test]
    fn the_budget_is_what_is_left_of_the_window() {
        assert_eq!(
            compute_window_fill_budget(200_000, 20_000, 30_000, None),
            150_000
        );
        assert_eq!(
            compute_window_fill_budget(1_000_000, 20_000, 0, None),
            980_000
        );
    }

    #[test]
    fn a_ceiling_only_lowers_it() {
        assert_eq!(
            compute_window_fill_budget(200_000, 20_000, 30_000, Some(300)),
            300
        );
        assert_eq!(
            compute_window_fill_budget(200_000, 20_000, 30_000, Some(900_000)),
            150_000
        );
    }

    #[test]
    fn no_room_is_zero_not_one() {
        assert_eq!(compute_window_fill_budget(10_000, 20_000, 0, None), 0);
        assert_eq!(
            compute_window_fill_budget(10_000, 2_000, 9_000, Some(500)),
            0
        );
    }
}

impl RequestAuthorityV1 for HostRequestAuthority {
    fn authorize(
        &self,
        input: RequestAuthorityInputV1,
    ) -> Result<RequestAuthorityResponseV1, RequestAuthorityErrorV1> {
        if self.direct_context() {
            return Err(RequestAuthorityErrorV1::Unavailable {
                reason: "Membrane request authorization is disabled in direct context mode"
                    .to_string(),
            });
        }
        let Some(mut body) = input.draft_body.as_object().cloned() else {
            return Err(RequestAuthorityErrorV1::InvalidResponse {
                reason: "provider request draft must be an object".to_string(),
            });
        };
        if body.get("requestCompaction").is_some() {
            return Err(RequestAuthorityErrorV1::Unavailable {
                reason: "compaction federation is not available via Membrane CLI (Orthic-Labs/pulse#129)"
                    .to_string(),
            });
        }
        if let Some(reason) = rightkit_memory_client::backend::MembraneHandle::shared().off_reason()
        {
            self.record_context_off(&input.identity, &reason);
            let authorization_id = format!(
                "membrane-cli:{}:{}:{}",
                input.identity.session_id, input.identity.request_id, input.identity.generation
            );
            return Ok(RequestAuthorityResponseV1 {
                authorization_id,
                final_body: serde_json::Value::Object(body),
            });
        }
        let task = draft_task_text(&body).unwrap_or_else(|| input.identity.task_id.clone());
        let task_digest = rightkit_fs::digest::sha256_bytes(task.as_bytes());
        let workspace_root = self
            .state
            .get_session(&input.identity.session_id)
            .map(|live| live.workspace_root.clone())
            .unwrap_or_default();
        let key = rightkit_fs::digest::sha256_bytes(
            format!(
                "{}\n{}\n{}\n{}\n{}\n{}",
                input.identity.session_id,
                task_digest,
                workspace_root,
                input.capacity_profile.model_id,
                input.capacity_profile.window_tokens,
                input.capacity_profile.reserve_tokens
            )
            .as_bytes(),
        );
        let cached = lock_recover(&self.pulled, "pulled task context")
            .get(&input.identity.session_id)
            .filter(|pulled| pulled.key == key)
            .cloned();
        let context = match cached {
            Some(pulled) => pulled.context,
            None => {
                let context = self.pull_context(&input, &body, &task)?;
                lock_recover(&self.pulled, "pulled task context").insert(
                    input.identity.session_id.clone(),
                    PulledTaskContext {
                        key,
                        context: context.clone(),
                    },
                );
                context
            }
        };
        let authorization_id = format!(
            "membrane-cli:{}:{}:{}",
            input.identity.session_id, input.identity.request_id, input.identity.generation
        );
        if let Some(context) = context.as_ref() {
            if append_context_to_task_message(&mut body, &context.envelope)? {
                self.record_delivered_context(&authorization_id, context);
            }
        }
        Ok(RequestAuthorityResponseV1 {
            authorization_id,
            final_body: serde_json::Value::Object(body),
        })
    }
}

/// Append the context envelope to the latest user message that carries text
/// (the task instruction), keeping it inside the provider's existing
/// conversation slot. A draft with no such message carries no context.
pub(super) fn append_context_to_task_message(
    body: &mut serde_json::Map<String, serde_json::Value>,
    envelope: &str,
) -> Result<bool, RequestAuthorityErrorV1> {
    let (slot, messages) = provider_conversation_mut(body).ok_or_else(|| {
        RequestAuthorityErrorV1::InvalidResponse {
            reason: "provider draft carried no messages for context delivery".to_string(),
        }
    })?;
    let has_text = |message: &serde_json::Value| match message.get("content") {
        Some(serde_json::Value::String(text)) => !text.trim().is_empty(),
        Some(serde_json::Value::Array(parts)) => parts.iter().any(|part| {
            part.get("text")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|text| !text.trim().is_empty())
        }),
        _ => false,
    };
    if let Some(message) = messages
        .iter_mut()
        .rev()
        .find(|message| is_user_message(message) && has_text(message))
    {
        append_envelope_text(message, &format!("\n\n{envelope}"), slot == "input");
        return Ok(true);
    }
    Ok(false)
}

/// Append envelope text to one message's content: absent content becomes the
/// text itself, strings grow in place, arrays gain a text part, and any other
/// content shape wraps into an array so the original part survives.
pub(super) fn append_envelope_text(
    message: &mut serde_json::Value,
    text: &str,
    responses_input: bool,
) {
    if message.get("content").is_none() {
        if let Some(object) = message.as_object_mut() {
            object.insert("content".to_string(), text.to_owned().into());
        }
        return;
    }
    match message.get_mut("content") {
        Some(serde_json::Value::String(content)) => content.push_str(text),
        Some(serde_json::Value::Array(parts)) => parts.push(serde_json::json!({
            "type": if responses_input { "input_text" } else { "text" },
            "text": text
        })),
        Some(content) => {
            let original = std::mem::replace(content, serde_json::Value::Null);
            *content = serde_json::Value::Array(vec![
                original,
                serde_json::json!({"type": if responses_input { "input_text" } else { "text" }, "text": text}),
            ]);
        }
        None => unreachable!("content presence was checked"),
    }
}

pub(super) fn is_user_message(message: &serde_json::Value) -> bool {
    message.get("role").and_then(serde_json::Value::as_str) == Some("user")
        && !message
            .get("content")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|content| content.starts_with("<membrane_context_update "))
}

// Native Codex Responses drafts carry their conversation in `input`; other
// provider drafts use chat-completions `messages`. Context remains in the
// provider's existing conversation slot so transport serialization preserves it.
pub(super) fn body_slot(body: &serde_json::Map<String, serde_json::Value>) -> Option<&'static str> {
    if body
        .get("messages")
        .and_then(serde_json::Value::as_array)
        .is_some()
    {
        Some("messages")
    } else if body
        .get("input")
        .and_then(serde_json::Value::as_array)
        .is_some()
    {
        Some("input")
    } else {
        None
    }
}

pub(super) fn provider_conversation_mut(
    body: &mut serde_json::Map<String, serde_json::Value>,
) -> Option<(&'static str, &mut Vec<serde_json::Value>)> {
    let slot = body_slot(body)?;
    Some((slot, body.get_mut(slot)?.as_array_mut()?))
}

/// Block text is untrusted durable data: envelope-structural characters are
/// escaped so context bytes can never forge a closing tag or attribute.
pub(super) fn escape_membrane_context(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The task this host is actually asking about: the latest user instruction
/// already inside the draft. Planner-facing identity only — never
/// synthesized when absent (callers fall back to the bound task identity).
pub(super) fn draft_task_text(body: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    body.get(body_slot(body)?)?
        .as_array()?
        .iter()
        .rev()
        .filter(|message| message.get("role").and_then(serde_json::Value::as_str) == Some("user"))
        .find_map(|message| {
            let text = match message.get("content") {
                Some(serde_json::Value::String(text)) => text.clone(),
                Some(serde_json::Value::Array(parts)) => parts
                    .iter()
                    .filter_map(|part| part.get("text").and_then(serde_json::Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => return None,
            };
            // CTX-11: a turn that holds only reminders, or only the engine's goal reminder, is not
            // the person's message. Keep looking at earlier turns instead of giving up, which left
            // the task id as the task text.
            let text = strip_system_reminders(&text);
            let own = text.trim();
            (!own.is_empty()
                && !own.starts_with(rightkit_agent_engine_core::GOAL_REMINDER_PREFIX.trim_end()))
            .then_some(text)
        })
}

/// The person's words only: drop the `<system-reminder>` blocks the host appends
/// to a user turn (clock, lessons), so Membrane's query and the pull cache key
/// do not change with the time of day.
pub(super) fn strip_system_reminders(text: &str) -> String {
    const OPEN: &str = "<system-reminder>";
    const CLOSE: &str = "</system-reminder>";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(OPEN) {
        out.push_str(&rest[..start]);
        match rest[start..].find(CLOSE) {
            Some(end) => rest = &rest[start + end + CLOSE.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

pub(super) fn current_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRoute {
    pub api_key: String,
    pub model_id: String,
    pub base_url: String,
    pub effort: Option<String>,
    pub thinking_budget_tokens: Option<u32>,
    pub disable_thinking: bool,
    pub fallback_models: Vec<String>,
    pub approved_private: bool,
    /// The configured route requires a key (`api-key-required`): with none resolved, the
    /// request is refused before it leaves the machine instead of going out unauthenticated.
    pub api_key_required: bool,
    /// The configured route's compat flags (`prompt-cache-key-mode`,
    /// `requires-non-null-assistant-content`, `tool-calls`).
    pub compat: RouteCompatSettings,
}

/// The wire protocol a configured route asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RouteProtocol {
    #[default]
    Default,
    OpenAi,
    Anthropic,
    Invalid,
}

/// A route's wire compat flags and its wire protocol.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RouteCompatSettings {
    pub wire: rightkit_llm::agent_providers::RouteCompat,
    pub protocol: RouteProtocol,
}

/// The provider client's compat flags for one configured route.
pub(crate) fn route_compat_of(
    route: &rightkit_agent_config::ProviderRouteConfig,
) -> RouteCompatSettings {
    RouteCompatSettings {
        wire: rightkit_llm::agent_providers::RouteCompat {
            prompt_cache_key_mode: rightkit_llm::agent_providers::CacheKeyMode::parse(
                route.prompt_cache_key_mode.as_deref(),
            ),
            requires_non_null_assistant_content: route.requires_non_null_assistant_content,
            emulate_tool_calls: !route.native_tool_calls(),
            no_parallel_tool_calls: route.parallel_tool_calls == Some(false),
        },
        protocol: match route.wire_protocol() {
            Ok("anthropic") => RouteProtocol::Anthropic,
            Ok(_) => RouteProtocol::OpenAi,
            Err(_) => RouteProtocol::Invalid,
        },
    }
}

#[cfg(test)]
impl ProviderRoute {
    /// Adapt a resolved PL-001 credential into the route consumed by the
    /// dynamic provider client. OAuth flows expose bearer credentials through
    /// `ModelAuth::bearer_header`; api-key flows use `ModelAuth::api_key`.
    /// No other caller-supplied header is collapsed into a credential here.
    pub fn from_model_auth(
        model_id: impl Into<String>,
        default_base_url: impl Into<String>,
        auth: ModelAuth,
    ) -> Result<Self, String> {
        let ModelAuth {
            api_key,
            headers,
            base_url,
        } = auth;
        let api_key = match api_key {
            Some(api_key) if !api_key.trim().is_empty() => api_key,
            _ => headers
                .as_ref()
                .and_then(|headers| {
                    headers
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                        .and_then(|(_, value)| value.strip_prefix("Bearer "))
                })
                .filter(|token| !token.trim().is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    "resolved provider auth must contain an API key or Bearer authorization"
                        .to_string()
                })?,
        };
        let base_url = base_url.unwrap_or_else(|| default_base_url.into());
        if base_url.trim().is_empty() {
            return Err("resolved provider auth has no provider base URL".to_string());
        }
        Ok(Self {
            api_key,
            model_id: model_id.into(),
            base_url,
            effort: None,
            thinking_budget_tokens: None,
            disable_thinking: false,
            fallback_models: Vec::new(),
            approved_private: false,
            api_key_required: false,
            compat: Default::default(),
        })
    }
}

pub type SharedProviderRoute = Arc<Mutex<ProviderRoute>>;

/// Plan on one model, build on another (`[model] plan-model`): while the session's permission mode
/// is Plan the route answers on `plan_model`; when the mode leaves Plan (the plan was approved) the
/// model the session had comes back. A `/model` switch made during planning is kept. `saved` holds
/// the model to restore. The route is read per request, so the change applies from the next one.
pub(crate) fn apply_plan_model(
    route: &SharedProviderRoute,
    mode: rightkit_agent_policy::PermissionMode,
    plan_model: &str,
    saved: &mut Option<String>,
) {
    let mut route = lock_recover(route, "plan-model route");
    if mode == rightkit_agent_policy::PermissionMode::Plan {
        if saved.is_none() && route.model_id != plan_model {
            *saved = Some(route.model_id.clone());
            route.model_id = plan_model.to_string();
        }
    } else if let Some(original) = saved.take() {
        if route.model_id == plan_model {
            route.model_id = original;
        }
    }
}

/// Keep `route` on the plan model for as long as the session is in plan mode (see
/// [`apply_plan_model`]). The first state is applied before this returns, so the first request
/// already uses it.
pub(crate) fn follow_plan_model(
    route: SharedProviderRoute,
    mut mode_rx: tokio::sync::watch::Receiver<rightkit_agent_policy::PermissionMode>,
    plan_model: String,
) {
    let mut saved = None;
    apply_plan_model(
        &route,
        *mode_rx.borrow_and_update(),
        &plan_model,
        &mut saved,
    );
    tokio::spawn(async move {
        while mode_rx.changed().await.is_ok() {
            let mode = *mode_rx.borrow_and_update();
            apply_plan_model(&route, mode, &plan_model, &mut saved);
        }
    });
}

/// The daemon's own provider route as a checked route, for side calls (titles, the dispatch
/// classifier, skill synthesis) that have no session route of their own.
pub(crate) fn projection_route(config: &EngineConfig) -> ProviderRoute {
    ProviderRoute {
        api_key: config.api_key.clone(),
        model_id: config.model_id.clone(),
        base_url: config.base_url.clone(),
        effort: None,
        thinking_budget_tokens: None,
        disable_thinking: false,
        fallback_models: Vec::new(),
        approved_private: false,
        api_key_required: false,
        compat: configured_compat_for_base_url(&config.base_url),
    }
}

/// The compat settings of the configured route whose base URL equals `base_url` (trimmed of
/// whitespace and a trailing `/`); the smallest map key wins. Default when none matches.
pub(super) fn configured_compat_for_base_url(base_url: &str) -> RouteCompatSettings {
    let normalize = |url: &str| url.trim().trim_end_matches('/').to_string();
    let wanted = normalize(base_url);
    let config = rightkit_agent_config::ConfigLoader::new().load_files_default();
    config
        .provider_routes
        .iter()
        .filter(|(_, entry)| normalize(&entry.base_url) == wanted)
        .min_by(|(left, _), (right, _)| left.cmp(right))
        .map(|(_, entry)| route_compat_of(entry))
        .unwrap_or_default()
}

/// Complete a small, provider-backed projection without exposing provider
/// construction to API handlers.
pub(crate) async fn complete_projection(
    config: &EngineConfig,
    messages: Vec<serde_json::Value>,
) -> Result<rightkit_llm::agent_providers::CompletedTurn, Box<ProviderError>> {
    // Same checked path as a turn: the egress check pins the provider's addresses, native
    // sign-ins resolve, and a route on `api.anthropic.com` speaks the Messages protocol.
    let mut route = projection_route(config);
    route.disable_thinking = true;
    build_attempt_client(&route, None, None, AnthropicOptions::short())
        .await?
        .without_reasoning()
        .complete_with_tools_metadata(messages, Vec::new(), &ProviderRequestMetadata::default())
        .await
}

/// One tool-free completion on `route` through the checked path: the egress check pins the
/// provider's addresses, native sign-ins resolve, and a route on `api.anthropic.com` speaks the
/// Messages protocol. For daemon-side calls that have no session route (background review).
pub(crate) async fn complete_on_route(
    route: &ProviderRoute,
    messages: Vec<serde_json::Value>,
) -> Result<rightkit_llm::agent_providers::CompletedTurn, Box<ProviderError>> {
    build_attempt_client(route, None, None, AnthropicOptions::short())
        .await?
        .complete_with_tools_metadata(messages, Vec::new(), &ProviderRequestMetadata::default())
        .await
}

/// Project enabled plugin provider contracts into existing provider registries.
/// Default registration policy preserves the extension's untrusted state: a
/// manifest cannot acquire core subscription trust merely by being discovered.
pub(crate) fn register_discovered_provider_extensions(
    plugin_dir: &Path,
    providers: &mut ExtensionProviderRegistry,
    routes: &mut ModelRegistry,
    metadata: &mut RegistryMeta,
) -> Result<usize, String> {
    let documents = crate::api_plugins::provider_extension_documents(plugin_dir)?;
    let count = documents.len();
    for document in documents {
        providers
            .register_json(
                &document,
                routes,
                metadata,
                ExtensionRegistrationPolicy::default(),
            )
            .map_err(|error| error.to_string())?;
    }
    Ok(count)
}

/// Bounded daemon-only transport for orchestration's narrow assist tasks.
///
/// This intentionally shares the session's checked provider route rather than
/// mobile runtime plumbing: mobile Foundation Models remains its own Swift
/// execution path. Assist calls send no tools, disable reasoning, apply a
/// fixed output ceiling, & return a typed result to orchestration callers.
pub struct DaemonSmallModelClient {
    pub(super) route: SharedProviderRoute,
    /// Cheaper model id on the same connection (`[model] small-model`); `None` uses the session's model.
    pub(super) model_id: Option<String>,
}

impl DaemonSmallModelClient {
    pub fn new(route: SharedProviderRoute) -> Self {
        Self {
            route,
            model_id: None,
        }
    }

    pub fn with_model(mut self, model_id: &str) -> Self {
        let model_id = model_id.trim();
        self.model_id = (!model_id.is_empty()).then(|| model_id.to_string());
        self
    }
}

#[async_trait]
impl rightkit_agent_orchestration::coding::small_model_utility::SmallModelClient
    for DaemonSmallModelClient
{
    async fn run(
        &self,
        task: rightkit_agent_orchestration::coding::small_model_utility::SmallModelTask,
        input: &rightkit_agent_orchestration::coding::small_model_utility::SmallModelInput,
        budget: &rightkit_agent_orchestration::coding::small_model_utility::SmallModelBudget,
    ) -> Result<
        rightkit_agent_orchestration::coding::small_model_utility::SmallModelOutput,
        rightkit_agent_orchestration::coding::small_model_utility::SmallModelError,
    > {
        use rightkit_agent_orchestration::coding::small_model_utility::{
            parse_small_model_output, SmallModelError, DEFAULT_CALL_TOKEN_ESTIMATE,
        };

        if !budget.can_afford(DEFAULT_CALL_TOKEN_ESTIMATE) {
            return Err(SmallModelError::BudgetExceeded);
        }

        let mut route = lock_recover(&self.route, "small-model provider route").clone();
        if let Some(model_id) = &self.model_id {
            route.model_id = model_id.clone();
            route.fallback_models.clear();
        }
        // Keyless routes (`api-key-required = false`) are usable here:
        // `build_checked_client` admits them with no Authorization header.
        if route.base_url.trim().is_empty() || route.model_id.trim().is_empty() {
            return Err(SmallModelError::NoRouteAvailable);
        }

        route.disable_thinking = true;
        let client = build_attempt_client(&route, None, None, AnthropicOptions::short())
            .await
            .map_err(|error| SmallModelError::ProviderError(error.to_string()))?
            .without_reasoning();
        let instruction = small_model_instruction(&task);
        let turn = client
            .complete_with_tools_metadata(
                vec![
                    serde_json::json!({"role": "system", "content": instruction}),
                    serde_json::json!({"role": "user", "content": input.content.as_str()}),
                ],
                Vec::new(),
                &ProviderRequestMetadata {
                    max_output_tokens: Some(DEFAULT_CALL_TOKEN_ESTIMATE),
                    ..ProviderRequestMetadata::default()
                },
            )
            .await
            .map_err(|error| SmallModelError::ProviderError(error.to_string()))?;

        if !turn.tool_calls.is_empty() {
            return Err(SmallModelError::ProviderError(
                "small-model assist call returned an unexpected tool call".to_string(),
            ));
        }
        let (text, _) = sanitize_provider_content(turn.text, turn.reasoning, false)
            .map_err(SmallModelError::ProviderError)?;
        Ok(parse_small_model_output(task, text))
    }
}

/// Backend of the opt-in `advisor` tool (A225): one completion on the session's own connection
/// with `[orchestration] advisor-model` swapped in, no tools and no reasoning, a fixed output
/// ceiling, answered as text. Built only when `[features] advisor` is on.
pub struct DaemonAdvisorBackend {
    pub(super) route: SharedProviderRoute,
    pub(super) model_id: String,
}

/// Output ceiling of one advisor verdict, in tokens.
pub(super) const ADVISOR_MAX_OUTPUT_TOKENS: u32 = 2_048;

impl DaemonAdvisorBackend {
    pub fn new(route: SharedProviderRoute, model_id: &str) -> Self {
        Self {
            route,
            model_id: model_id.trim().to_string(),
        }
    }
}

impl rightkit_agent_coding_tools::AdvisorBackend for DaemonAdvisorBackend {
    fn advise(
        &self,
        question: String,
        transcript: String,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
        let route = self.route.clone();
        let model_id = self.model_id.clone();
        Box::pin(async move {
            let mut route = lock_recover(&route, "advisor provider route").clone();
            if model_id.is_empty() {
                return Err(
                    "no advisor model is configured ([orchestration] advisor-model)".to_string(),
                );
            }
            route.model_id = model_id;
            route.fallback_models.clear();
            if route.base_url.trim().is_empty() {
                return Err("the session has no provider route to ask the advisor on".to_string());
            }
            let client = build_checked_client(&route)
                .await
                .map_err(|error| error.to_string())?
                .with_reasoning_disabled();
            let instruction = "You are a senior reviewer asked for a verdict on another assistant's work. \
                Answer the question directly: start with your verdict, then give the reasons and any concrete \
                change you would make. You take no action and call no tools.";
            let user = format!("Conversation so far:\n\n{transcript}\n\nQuestion: {question}");
            let turn = client
                .complete_with_tools_metadata(
                    vec![
                        serde_json::json!({"role": "system", "content": instruction}),
                        serde_json::json!({"role": "user", "content": user}),
                    ],
                    Vec::new(),
                    &ProviderRequestMetadata {
                        max_output_tokens: Some(ADVISOR_MAX_OUTPUT_TOKENS),
                        ..ProviderRequestMetadata::default()
                    },
                )
                .await
                .map_err(|error| error.to_string())?;
            if !turn.tool_calls.is_empty() {
                return Err("the advisor model answered with a tool call".to_string());
            }
            let (text, _) = sanitize_provider_content(turn.text, turn.reasoning, false)?;
            Ok(text)
        })
    }
}

pub(super) fn small_model_instruction(
    task: &rightkit_agent_orchestration::coding::small_model_utility::SmallModelTask,
) -> String {
    use rightkit_agent_orchestration::coding::small_model_utility::SmallModelTask;

    match task {
        SmallModelTask::Recap => {
            "Summarize supplied session content in concise plain language. Do not call tools or claim work not present in input.".to_string()
        }
        SmallModelTask::ProgressAudit => {
            "Audit supplied goal progress only. First line must be ON_TRACK or BLOCKED. Follow with concise summary, then each concrete blocker on its own '- ' line. Do not call tools or perform work.".to_string()
        }
        SmallModelTask::DiffNarration => {
            "Explain supplied unified-diff hunk in concise plain language. Do not call tools, propose unrelated changes, or claim verification.".to_string()
        }
        SmallModelTask::SessionFollowUp => {
            // Same instruction the mobile runtime uses for this task
            // (crates/mobile_runtime/src/small_model.rs), so both hosts drive
            // the shared enum with one contract.
            "Return exactly one concise, user-controlled next instruction based only on supplied recap and pinned project knowledge. Do not call tools, execute work, or invent facts.".to_string()
        }
        SmallModelTask::Classify { labels } => format!(
            "Return exactly one label from this list: {}. Do not call tools.",
            labels.join(", ")
        ),
    }
}

/// Reasoning settings for Anthropic-protocol clients, taken from the same
/// session fields as `ProviderRoute::{effort, thinking_budget_tokens,
/// disable_thinking}`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AnthropicReasoning {
    pub effort: Option<String>,
    pub thinking_budget_tokens: Option<u32>,
    pub disable_thinking: bool,
}

impl From<&ProviderRoute> for AnthropicReasoning {
    fn from(route: &ProviderRoute) -> Self {
        Self {
            effort: route.effort.clone(),
            thinking_budget_tokens: route.thinking_budget_tokens,
            disable_thinking: route.disable_thinking,
        }
    }
}

pub(super) enum ProviderClientInner {
    Static(Box<OpenAiCompatClient>),
    Direct {
        route: Arc<Mutex<crate::inference_runtime::ResolvedInferenceRoute>>,
        updates: tokio::sync::Mutex<
            tokio::sync::mpsc::Receiver<crate::inference_runtime::ResolvedInferenceRoute>,
        >,
        scheduler: crate::inference_runtime::InferenceScheduler,
        active_requests: Arc<AtomicUsize>,
    },
    Dynamic {
        route: SharedProviderRoute,
        /// Optional route-update admission. `None` preserves the legacy
        /// constructors' behavior; `Some` (installed via
        /// [`ProviderLlmClient::with_route_admission`]) synchronizes request
        /// dispatch against the session's `route_update_gate` /
        /// `inference_active_requests` so a PATCH route update cannot commit
        /// between this client's route capture and request completion.
        admission: Option<DynamicRouteAdmission>,
    },
}

/// Route-update admission shared with `LiveSession`: the updater holds
/// `gate` from its busy check through durable commit, so a request that
/// registers `active_requests` while briefly holding `gate` is always
/// observed by the updater's `inference_active_requests > 0` refusal.
#[derive(Clone)]
pub(crate) struct DynamicRouteAdmission {
    pub(super) gate: Arc<tokio::sync::Mutex<()>>,
    pub(super) active_requests: Arc<AtomicUsize>,
}

/// Acquire the route-update gate just long enough to mark one Dynamic
/// request in-flight, then release it. The returned guard keeps the counter
/// non-zero until dropped — hold it across the complete call or the full
/// lifetime of the returned stream (including error/drop/cancel), never the
/// async gate itself across network or stream work.
pub(super) async fn acquire_dynamic_route_admission(
    admission: &Option<DynamicRouteAdmission>,
) -> Option<ActiveInferenceGuard> {
    let admission = admission.as_ref()?;
    let _gate = admission.gate.lock().await;
    Some(ActiveInferenceGuard::new(&admission.active_requests))
}

pub struct ProviderLlmClient {
    pub(super) inner: ProviderClientInner,
    pub(super) tools: Mutex<Arc<ToolRegistry>>,
    /// Installed once by daemon session composition. Each logical model turn
    /// derives its own binding from engine-owned request metadata.
    pub(super) host_request_authority: Option<Arc<HostRequestAuthority>>,
    /// Session effort / thinking budget / disable flag applied to Direct
    /// Anthropic-protocol requests (the OpenAI path reads the same fields
    /// from `ProviderRoute`).
    pub(super) anthropic_reasoning: Option<AnthropicReasoning>,
    /// `run --output-schema`: sent to chat routes as their native structured-output
    /// parameter on the session's own turns (not on compaction or review requests).
    pub(super) response_schema: Option<serde_json::Value>,
    pub(super) compaction_policy_tx:
        Option<tokio::sync::watch::Sender<rightkit_agent_engine_core::CompactionModelPolicy>>,
    /// `[orchestration.agents.<role>] compact-window-tokens` of the session's role (0 = none): every policy
    /// this client publishes is lowered to it.
    pub(super) role_compact_window: u64,
    /// Single-entry `[model-limits]` cache for the per-send policy publish.
    pub(super) compaction_limits_cache:
        Mutex<Option<(String, rightkit_agent_config::ContextLimits)>>,
    pub(super) lineage_budget: Option<Arc<rightkit_agent_engine_core::LineageBudget>>,
    /// P0-C 2a: session-lifetime, monotonically-growing set of tools
    /// `tool_search` has scoped into visibility. Evaluated only at turn
    /// boundaries (once per `complete_with_metadata` call), never demoted.
    pub(super) promoted_tools: Mutex<PromotedToolState>,
    /// Every deferred tool's definition for the current registry, refreshed each turn. Handed to the
    /// native Anthropic client so promoted tools are surfaced inline rather than by editing `tools`.
    pub(super) deferred_tool_defs: Mutex<Vec<serde_json::Value>>,
    /// P0-C 2c/2d: tracks the combined (system-prefix + tool-schema) cache
    /// prefix hash across turns so a change can be attributed to a reason
    /// and reported as a prefix-generation bump in telemetry.
    pub(super) cache_prefix: Mutex<CachePrefixTracker>,
    /// P0-C 2d: total promotion events recorded this session, for telemetry.
    pub(super) promotion_events_total: AtomicU64,
    /// HCTX-003: request-boundary generation identity for the owned tool
    /// schema vector. The tracker advances only after a future request
    /// observes a changed catalog; an in-flight request keeps its owned Vec.
    pub(super) tool_catalog_tracker: Mutex<ToolCatalogGenerationTracker>,
    /// Last metadata snapshot passed to a real provider request.
    ///
    /// HCTX-003: convenience diagnostic ONLY. It is a single last-write-wins
    /// slot, so when requests overlap it names whichever request wrote last.
    /// Closure evidence must use `request_lineage_for`
    /// instead, which are request-scoped and unambiguous under concurrency.
    pub(super) request_lineage: Mutex<Option<ProviderRequestMetadata>>,
    /// Monotonic per-client request ordinal; the request-scoped lineage key.
    pub(super) request_ordinal: AtomicU64,
    /// Bounded request-scoped lineage ledger. Each entry is attributable to
    /// exactly one provider request even when requests overlap in flight.
    pub(super) lineage_ledger: Mutex<std::collections::VecDeque<ProviderRequestLineage>>,
    /// Set once this session's thinking prefix mismatch (a 400 naming block_binding) was met:
    /// from then on every request of this session sends `drop_block`. Not persisted.
    pub(super) drop_block: Arc<AtomicBool>,
}

/// Lineage of ONE provider request, attributable without ambiguity even when
/// requests overlap. Unlike the `request_lineage` diagnostic slot, an entry
/// here is never overwritten by a later request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRequestLineage {
    /// Request-scoped identity, unique per client.
    pub request_ordinal: u64,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub tool_catalog_generation: u64,
    pub tool_catalog_digest: String,
    pub provider_boundary_generation: Option<u64>,
    pub context_fingerprint: Option<String>,
}

/// How many request lineages to retain. Bounded so a long session cannot grow
/// this without limit; large enough to cover any realistic overlap window.
pub(super) const LINEAGE_LEDGER_CAPACITY: usize = 256;
