use super::*;

/// Convert one admitted job into a typed learner execution, then close the
/// scheduler attempt without exposing semantic content to Cortex.
pub fn execute_background_review(
    scheduler: &BackgroundReviewScheduler,
    job: &BackgroundReviewJobV1,
    learner: &dyn BackgroundReviewLearner,
    proposal_sink: Option<&dyn BackgroundReviewProposalSink>,
    observed_at_unix_ms: u64,
) -> BackgroundReviewExecutionV1 {
    if !scheduler.is_active_job(&job.job_id) {
        return BackgroundReviewExecutionV1 {
            schema_version: BackgroundReviewExecutionV1::SCHEMA_VERSION,
            job_id: job.job_id.clone(),
            kind: job.kind,
            status: BackgroundReviewExecutionStatusV1::Blocked,
            proposals: Vec::new(),
            reason: Some(BackgroundReviewReasonV1::InvalidJob),
        };
    }

    let (status, proposals, reason, completion) = match learner.execute(job) {
        BackgroundReviewLearnerResult::Proposals(proposals) => {
            if proposals
                .iter()
                .any(|proposal| proposal.validate().is_err())
            {
                (
                    BackgroundReviewExecutionStatusV1::Failed,
                    Vec::new(),
                    Some(BackgroundReviewReasonV1::InvalidProposal),
                    BackgroundReviewCompletion::FailedWithReason(
                        BackgroundReviewReasonV1::InvalidProposal,
                    ),
                )
            } else if proposals.is_empty() {
                (
                    BackgroundReviewExecutionStatusV1::Proposals,
                    proposals,
                    None,
                    BackgroundReviewCompletion::Completed,
                )
            } else {
                match proposal_sink {
                    Some(sink) => match sink.submit(job, &proposals) {
                        Ok(()) => (
                            BackgroundReviewExecutionStatusV1::Proposals,
                            proposals,
                            None,
                            BackgroundReviewCompletion::Completed,
                        ),
                        Err(reason) => (
                            BackgroundReviewExecutionStatusV1::Failed,
                            Vec::new(),
                            Some(reason),
                            BackgroundReviewCompletion::FailedWithReason(reason),
                        ),
                    },
                    None => (
                        BackgroundReviewExecutionStatusV1::Failed,
                        Vec::new(),
                        Some(BackgroundReviewReasonV1::ProposalSinkUnavailable),
                        BackgroundReviewCompletion::FailedWithReason(
                            BackgroundReviewReasonV1::ProposalSinkUnavailable,
                        ),
                    ),
                }
            }
        }
        BackgroundReviewLearnerResult::Blocked(reason) => (
            BackgroundReviewExecutionStatusV1::Blocked,
            Vec::new(),
            Some(reason),
            BackgroundReviewCompletion::FailedWithReason(reason),
        ),
        BackgroundReviewLearnerResult::Failed(reason) => (
            BackgroundReviewExecutionStatusV1::Failed,
            Vec::new(),
            Some(reason),
            BackgroundReviewCompletion::FailedWithReason(reason),
        ),
    };
    let _ = scheduler.finish_with_completion(&job.job_id, completion, observed_at_unix_ms);
    BackgroundReviewExecutionV1 {
        schema_version: BackgroundReviewExecutionV1::SCHEMA_VERSION,
        job_id: job.job_id.clone(),
        kind: job.kind,
        status,
        proposals,
        reason,
    }
}

pub fn deterministic_job_id(
    signal: &BackgroundReviewActivitySignalV1,
    kind: BackgroundReviewJobKindV1,
) -> String {
    let basis = format!(
        "{}|{}|{}|{}",
        kind.as_str(),
        signal.session_id,
        signal.turn_id,
        signal.observed_at_unix_ms
    );
    format!(
        "background-job-{}",
        digest_str(&basis).trim_start_matches("sha256:")
    )
}

/// Flatten one wire event into the analyzer's protocol-neutral view.
pub fn analyzer_event(
    event: &BackgroundReviewSessionEventV1,
) -> rightkit_memory_core::review::DeterministicReviewEventV1 {
    rightkit_memory_core::review::DeterministicReviewEventV1 {
        event_id: event.event_id.clone(),
        seq: event.seq,
        scope_id: event.scope_id.clone(),
        content_hash: event.content_hash.clone(),
        text: rightkit_memory_core::review::review_payload_text(&event.payload),
    }
}

/// Inverse of [`protocol_event`], so the provider can reuse Cortex's own
/// foreground gate rather than restating it.
pub fn core_event(event: &BackgroundReviewSessionEventV1) -> SessionEvent {
    SessionEvent {
        schema_version: event.schema_version,
        session_id: event.session_id.clone(),
        seq: event.seq,
        event_id: event.event_id.clone(),
        event_type: event.event_type.clone(),
        payload: event.payload.clone(),
        scope_id: event.scope_id.clone(),
        authority: event.authority.clone(),
        influence_class: event.influence_class.clone(),
        lifecycle: event.lifecycle.clone(),
        retention: event.retention.clone(),
        provenance: event
            .provenance
            .iter()
            .map(|item| rightkit_memory_core::ProvenanceRef {
                source: item.source.clone(),
                source_event_ids: item.source_event_ids.clone(),
                producer: item.producer.clone(),
            })
            .collect(),
        occurred_at_ms: event.occurred_at_ms,
        recorded_at_ms: event.recorded_at_ms,
        content_hash: event.content_hash.clone(),
    }
}

/// Translate the wire foreground signal into Cortex's three-state signal.  The
/// emission id is synthesized from the range because the wire contract carries
/// only the range; identity of the foreground writer is not invented.
pub fn core_foreground_state(
    state: &BackgroundReviewForegroundMemoryStateV1,
    session_id: &str,
) -> ForegroundMemoryStateV1 {
    match state {
        BackgroundReviewForegroundMemoryStateV1::Unavailable => {
            ForegroundMemoryStateV1::Unavailable
        }
        BackgroundReviewForegroundMemoryStateV1::AvailableNoEmission => {
            ForegroundMemoryStateV1::AvailableNoEmission
        }
        BackgroundReviewForegroundMemoryStateV1::AvailableEmission { range } => {
            ForegroundMemoryStateV1::AvailableEmission(ForegroundMemoryEmissionV1 {
                emission_id: format!(
                    "foreground-emission-{session_id}-{}-{}",
                    range.start_seq, range.end_seq
                ),
                session_id: session_id.to_string(),
                start_seq: range.start_seq,
                end_seq: range.end_seq,
            })
        }
    }
}

/// Build authenticated provider request from Cortex-owned bounded input.
pub fn build_background_semantic_review_request(
    job: &BackgroundReviewJobV1,
    input: &BackgroundSemanticReviewInputV1,
    per_turn_budget_remaining: u64,
    aggregate_budget_remaining: u64,
    deadline_unix_ms: u64,
) -> Result<BackgroundSemanticReviewRequestV1, BackgroundSemanticReviewProviderError> {
    let (selected_events, review_input_selection) =
        if job.kind == BackgroundReviewJobKindV1::AdaptBehavioralReview {
            let max_input_tokens = per_turn_budget_remaining
                .min(aggregate_budget_remaining)
                .min(usize::MAX as u64) as usize;
            let selection = select_review_input(
                &input.cursor,
                &input.events,
                &input.reviewed_baseline,
                ReviewInputSelectionLimitsV1 {
                    max_input_tokens,
                    novelty_floor: REVIEW_INPUT_NOVELTY_FLOOR,
                },
            )
            .map_err(|error| BackgroundSemanticReviewProviderError::Protocol(error.to_string()))?;
            let receipt = protocol_selection(&selection.receipt);
            (selection.events, Some(receipt))
        } else {
            (input.events.clone(), None)
        };
    let events = selected_events
        .iter()
        .map(protocol_event)
        .collect::<Vec<_>>();
    let foreground_memory_state = match &input.foreground_memory_state {
        ForegroundMemoryStateV1::Unavailable => {
            BackgroundReviewForegroundMemoryStateV1::Unavailable
        }
        ForegroundMemoryStateV1::AvailableNoEmission => {
            BackgroundReviewForegroundMemoryStateV1::AvailableNoEmission
        }
        ForegroundMemoryStateV1::AvailableEmission(emission) => {
            BackgroundReviewForegroundMemoryStateV1::AvailableEmission {
                range: BackgroundReviewEventRangeV1 {
                    start_seq: emission.start_seq,
                    end_seq: emission.end_seq,
                },
            }
        }
    };
    let request = BackgroundSemanticReviewRequestV1 {
        schema_version: BackgroundSemanticReviewRequestV1::SCHEMA_VERSION,
        job_id: job.job_id.clone(),
        job_kind: job.kind,
        session_id: input.cursor.session_id.clone(),
        task_id: input.task_id.clone(),
        turn_id: job.turn_id.clone(),
        cursor: BackgroundReviewCursorV1 {
            session_id: input.cursor.session_id.clone(),
            last_seq: input.cursor.last_seq,
        },
        events,
        review_input_selection,
        foreground_memory_state,
        per_turn_budget_remaining,
        aggregate_budget_remaining,
        deadline_unix_ms,
        restricted_capabilities: vec![
            BACKGROUND_SEMANTIC_CAPABILITY.to_string(),
            "no_durable_writes".to_string(),
        ],
    };
    request
        .validate()
        .map_err(|error| BackgroundSemanticReviewProviderError::Protocol(error.to_string()))?;
    Ok(request)
}

pub fn protocol_selection(
    selection: &rightkit_memory_core::review::ReviewInputSelectionV1,
) -> BackgroundReviewInputSelectionV1 {
    BackgroundReviewInputSelectionV1 {
        schema_version: BackgroundReviewInputSelectionV1::SCHEMA_VERSION,
        candidates_considered: selection
            .candidates_considered
            .iter()
            .map(|candidate| BackgroundReviewInputSelectionCandidateV1 {
                event_id: candidate.event_id.clone(),
                seq: candidate.seq,
                novelty_score: candidate.novelty_score,
                estimated_input_tokens: candidate.estimated_input_tokens,
            })
            .collect(),
        selected: selection.selected.clone(),
        skipped: selection
            .skipped
            .iter()
            .map(|entry| BackgroundReviewInputSelectionSkippedV1 {
                event_id: entry.event_id.clone(),
                reason: match entry.reason {
                    rightkit_memory_core::review::ReviewInputSelectionSkipReasonV1::BudgetExhausted => {
                        BackgroundReviewInputSelectionSkipReasonV1::BudgetExhausted
                    }
                    rightkit_memory_core::review::ReviewInputSelectionSkipReasonV1::BelowNoveltyFloor => {
                        BackgroundReviewInputSelectionSkipReasonV1::BelowNoveltyFloor
                    }
                },
            })
            .collect(),
        quiet_period: selection.quiet_period,
    }
}

pub fn protocol_event(event: &SessionEvent) -> BackgroundReviewSessionEventV1 {
    BackgroundReviewSessionEventV1 {
        schema_version: event.schema_version,
        session_id: event.session_id.clone(),
        seq: event.seq,
        event_id: event.event_id.clone(),
        event_type: event.event_type.clone(),
        payload: event.payload.clone(),
        scope_id: event.scope_id.clone(),
        authority: event.authority.clone(),
        influence_class: event.influence_class.clone(),
        lifecycle: event.lifecycle.clone(),
        retention: event.retention.clone(),
        provenance: event
            .provenance
            .iter()
            .map(|item| BackgroundReviewProvenanceRefV1 {
                source: item.source.clone(),
                source_event_ids: item.source_event_ids.clone(),
                producer: item.producer.clone(),
            })
            .collect(),
        occurred_at_ms: event.occurred_at_ms,
        recorded_at_ms: event.recorded_at_ms,
        content_hash: event.content_hash.clone(),
    }
}

pub fn safe_selected_cursor(
    request: &BackgroundSemanticReviewRequestV1,
    proposed: &BackgroundReviewCursorV1,
) -> BackgroundReviewCursorV1 {
    let Some(selection) = request.review_input_selection.as_ref() else {
        return proposed.clone();
    };
    let selected = selection
        .selected
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let mut contiguous = request.cursor.last_seq;
    let mut candidates = selection.candidates_considered.iter().collect::<Vec<_>>();
    candidates.sort_by_key(|candidate| candidate.seq);
    for candidate in candidates {
        if candidate.seq != contiguous.saturating_add(1) {
            if candidate.seq > contiguous {
                break;
            }
            continue;
        }
        if !selected.contains(candidate.event_id.as_str()) {
            break;
        }
        contiguous = candidate.seq;
    }
    BackgroundReviewCursorV1 {
        session_id: proposed.session_id.clone(),
        last_seq: proposed.last_seq.min(contiguous),
    }
}

pub fn proposal_ref<T: serde::Serialize>(
    proposal_id: &str,
    proposal: &T,
) -> BackgroundReviewProposalRefV1 {
    BackgroundReviewProposalRefV1 {
        proposal_id: proposal_id.to_string(),
        proposal_digest: digest_str(&canonical_json_of(proposal)),
    }
}

pub fn execution_reason(reason: BackgroundReviewReasonV1) -> BackgroundReviewReasonV1 {
    match reason {
        BackgroundReviewReasonV1::ModelInputUnavailable
        | BackgroundReviewReasonV1::SemanticProviderNotWired
        | BackgroundReviewReasonV1::ProposalSinkUnavailable
        | BackgroundReviewReasonV1::ForegroundMemoryEmissionSignalUnavailable
        | BackgroundReviewReasonV1::CursorInputUnavailable
        | BackgroundReviewReasonV1::InvalidProposal
        | BackgroundReviewReasonV1::InvalidJob
        | BackgroundReviewReasonV1::Failed => reason,
        _ => BackgroundReviewReasonV1::Failed,
    }
}

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

impl BackgroundReviewScheduler {
    /// Construct scheduler from already validated configuration.
    pub fn new(config: BackgroundReviewConfigV1) -> Result<Self, BackgroundReviewConfigError> {
        config
            .validate()
            .map_err(BackgroundReviewConfigError::Invalid)?;
        Ok(Self {
            config: Some(config),
            config_state: ConfigState::Ready,
            state: Mutex::new(SchedulerState::default()),
        })
    }

    /// Construct fail-closed scheduler that records startup reason.
    pub fn disabled(reason: BackgroundReviewReasonV1, observed_at_unix_ms: u64) -> Self {
        let config_state = match reason {
            BackgroundReviewReasonV1::ConfigUnavailable => ConfigState::Unavailable,
            BackgroundReviewReasonV1::ConfigInvalid => ConfigState::Invalid,
            _ => ConfigState::Invalid,
        };
        let scheduler = Self {
            config: None,
            config_state,
            state: Mutex::new(SchedulerState::default()),
        };
        scheduler.record_observation(crate::background_review::RecordObservationArgs {
            job_id: None,
            kind: None,
            status: BackgroundReviewStatusV1::Deferred,
            reason,
            observed_at_unix_ms,
            attempt: 0,
            input_tokens: 0,
        });
        scheduler
    }

    /// Read configuration from path; unreadable or invalid input never runs a job.
    pub fn from_config_path(path: impl AsRef<Path>, observed_at_unix_ms: u64) -> Self {
        let path = path.as_ref();
        match fs::read_to_string(path) {
            Ok(contents) => match BackgroundReviewConfigV1::from_json(&contents) {
                Ok(config) => Self::new(config).unwrap_or_else(|_| {
                    Self::disabled(BackgroundReviewReasonV1::ConfigInvalid, observed_at_unix_ms)
                }),
                Err(BackgroundReviewConfigError::Invalid(_))
                | Err(BackgroundReviewConfigError::Json(_))
                | Err(BackgroundReviewConfigError::Io(_)) => {
                    Self::disabled(BackgroundReviewReasonV1::ConfigInvalid, observed_at_unix_ms)
                }
            },
            Err(_) => Self::disabled(
                BackgroundReviewReasonV1::ConfigUnavailable,
                observed_at_unix_ms,
            ),
        }
    }

    /// Resolve workspace configuration path.
    pub fn config_path_for_workspace(workspace_root: impl AsRef<Path>) -> PathBuf {
        workspace_root.as_ref().join(DEFAULT_CONFIG_RELATIVE_PATH)
    }

    /// Read fail-closed configuration beneath workspace root.
    pub fn from_workspace_root(workspace_root: impl AsRef<Path>, observed_at_unix_ms: u64) -> Self {
        let path = Self::config_path_for_workspace(workspace_root);
        Self::from_config_path(path, observed_at_unix_ms)
    }

    /// Return loaded configuration, if configuration was readable and valid.
    pub fn config(&self) -> Option<BackgroundReviewConfigV1> {
        self.config.clone()
    }

    /// Mark whether background work is authorized. Deactivation cancels all admitted work
    /// synchronously.
    pub fn set_hub_active(&self, active: bool, observed_at_unix_ms: u64) {
        let mut state = self.state.lock().expect("background review state poisoned");
        let was_active = state.hub_active;
        state.hub_active = active;
        if active || !was_active {
            return;
        }
        self.cancel_all_locked(
            &mut state,
            BackgroundReviewReasonV1::HubInactive,
            observed_at_unix_ms,
        );
    }

    /// Mark foreground work. Starting foreground work pre-empts admitted review jobs.
    pub fn set_foreground_active(&self, active: bool, observed_at_unix_ms: u64) {
        let mut state = self.state.lock().expect("background review state poisoned");
        state.foreground_active = active;
        if active {
            self.cancel_all_locked(
                &mut state,
                BackgroundReviewReasonV1::ForegroundPreempted,
                observed_at_unix_ms,
            );
        }
    }

    /// Add activity units used by activity gate. Counter saturates on overflow.
    pub fn record_activity(&self, activity_units: u64) {
        let mut state = self.state.lock().expect("background review state poisoned");
        state.activity_units = state.activity_units.saturating_add(activity_units);
    }

    /// Report why no review was admitted at an idle checkpoint.
    pub fn observe_idle(&self, observed_at_unix_ms: u64) {
        let mut state = self.state.lock().expect("background review state poisoned");
        let reason = match self.config_state {
            ConfigState::Unavailable => BackgroundReviewReasonV1::ConfigUnavailable,
            ConfigState::Invalid => BackgroundReviewReasonV1::ConfigInvalid,
            ConfigState::Ready if !self.config.as_ref().is_some_and(|config| config.enabled) => {
                BackgroundReviewReasonV1::Disabled
            }
            ConfigState::Ready if !state.hub_active => BackgroundReviewReasonV1::HubInactive,
            ConfigState::Ready if state.foreground_active => {
                BackgroundReviewReasonV1::ForegroundPreempted
            }
            ConfigState::Ready if !state.active.is_empty() => {
                BackgroundReviewReasonV1::AlreadyRunning
            }
            ConfigState::Ready
                if state.last_started_at_unix_ms.is_some_and(|started| {
                    observed_at_unix_ms.saturating_sub(started)
                        < self
                            .config
                            .as_ref()
                            .expect("ready configuration exists")
                            .min_elapsed_ms
                }) =>
            {
                BackgroundReviewReasonV1::TimeGate
            }
            ConfigState::Ready
                if state.activity_units
                    < self
                        .config
                        .as_ref()
                        .expect("ready configuration exists")
                        .activity_threshold =>
            {
                BackgroundReviewReasonV1::ActivityGate
            }
            ConfigState::Ready => BackgroundReviewReasonV1::NoEligibleWork,
        };
        self.observe_locked(crate::background_review::ObserveLockedArgs {
            state: &mut state,
            job_id: None,
            kind: None,
            status: BackgroundReviewStatusV1::Deferred,
            reason,
            observed_at_unix_ms,
            attempt: 0,
            input_tokens: 0,
            turn_id: None,
        });
    }

    /// Ask scheduler to admit one resident-owned job.
    pub fn start(
        &self,
        job: BackgroundReviewJobV1,
        observed_at_unix_ms: u64,
    ) -> BackgroundReviewDecision {
        let mut state = self.state.lock().expect("background review state poisoned");
        if job.validate().is_err() {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::InvalidJob,
                observed_at_unix_ms,
            );
        }
        let Some(config) = self.config.as_ref() else {
            let reason = match self.config_state {
                ConfigState::Unavailable => BackgroundReviewReasonV1::ConfigUnavailable,
                ConfigState::Invalid | ConfigState::Ready => {
                    BackgroundReviewReasonV1::ConfigInvalid
                }
            };
            return self.defer_locked(&mut state, &job, reason, observed_at_unix_ms);
        };
        if !config.enabled {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::Disabled,
                observed_at_unix_ms,
            );
        }
        if !state.hub_active {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::HubInactive,
                observed_at_unix_ms,
            );
        }
        if state.foreground_active {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::ForegroundPreempted,
                observed_at_unix_ms,
            );
        }
        let identity = JobIdentity::from_job(&job);
        if state
            .job_identities
            .get(&job.job_id)
            .is_some_and(|existing| existing != &identity)
        {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::InvalidJob,
                observed_at_unix_ms,
            );
        }
        // A completed job id is terminal. Replaying it cannot be treated as
        // retry because only failed/cancelled attempts may consume retry slot.
        if state.completed_jobs.contains(&job.job_id) {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::RetryLimit,
                observed_at_unix_ms,
            );
        }
        if state.active.contains_key(&job.kind) {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::AlreadyRunning,
                observed_at_unix_ms,
            );
        }
        if state.last_started_at_unix_ms.is_some_and(|started| {
            observed_at_unix_ms.saturating_sub(started) < config.min_elapsed_ms
        }) {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::TimeGate,
                observed_at_unix_ms,
            );
        }
        if state.activity_units < config.activity_threshold {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::ActivityGate,
                observed_at_unix_ms,
            );
        }
        let prior_attempts = state.attempts.get(&job.job_id).copied().unwrap_or_default();
        if prior_attempts >= MAX_ATTEMPTS {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::RetryLimit,
                observed_at_unix_ms,
            );
        }
        if state
            .turn_input_tokens
            .get(&job.turn_id)
            .copied()
            .unwrap_or_default()
            .saturating_add(job.input_tokens)
            > config.per_turn_input_budget
        {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::PerTurnBudgetExceeded,
                observed_at_unix_ms,
            );
        }
        if state
            .aggregate_input_tokens
            .saturating_add(job.input_tokens)
            > config.aggregate_input_budget
        {
            return self.defer_locked(
                &mut state,
                &job,
                BackgroundReviewReasonV1::AggregateBudgetExceeded,
                observed_at_unix_ms,
            );
        }
        let attempt = prior_attempts + 1;
        state.job_identities.insert(job.job_id.clone(), identity);
        state.attempts.insert(job.job_id.clone(), attempt);
        state
            .turn_input_tokens
            .entry(job.turn_id.clone())
            .and_modify(|tokens| *tokens = tokens.saturating_add(job.input_tokens))
            .or_insert(job.input_tokens);
        state.aggregate_input_tokens = state
            .aggregate_input_tokens
            .saturating_add(job.input_tokens);
        state.last_started_at_unix_ms = Some(observed_at_unix_ms);
        state.activity_units = 0;
        let kind = job.kind;
        state.active.insert(
            kind,
            ActiveJob {
                job: job.clone(),
                attempt,
            },
        );
        self.observe_locked(crate::background_review::ObserveLockedArgs {
            state: &mut state,
            job_id: Some(job.job_id.clone()),
            kind: Some(kind),
            status: BackgroundReviewStatusV1::Started,
            reason: BackgroundReviewReasonV1::Started,
            observed_at_unix_ms,
            attempt,
            input_tokens: job.input_tokens,
            turn_id: Some(&job.turn_id),
        });
        BackgroundReviewDecision::Started { attempt }
    }

    /// Finish admitted job. Returns false when no matching active job exists.
    pub fn finish(
        &self,
        job_id: &str,
        completion: BackgroundReviewCompletion,
        observed_at_unix_ms: u64,
    ) -> bool {
        self.finish_with_completion(job_id, completion, observed_at_unix_ms)
    }

    /// Finish admitted job while preserving a typed learner/provider reason.
    pub fn finish_with_completion(
        &self,
        job_id: &str,
        completion: BackgroundReviewCompletion,
        observed_at_unix_ms: u64,
    ) -> bool {
        let mut state = self.state.lock().expect("background review state poisoned");
        let Some(kind) = state
            .active
            .iter()
            .find_map(|(kind, active)| (active.job.job_id == job_id).then_some(*kind))
        else {
            return false;
        };
        let active = state
            .active
            .remove(&kind)
            .expect("active job found before removal");
        let turn_input_tokens = state
            .turn_input_tokens
            .get(&active.job.turn_id)
            .copied()
            .unwrap_or_default();
        let (status, reason) = match completion {
            BackgroundReviewCompletion::Completed => (
                BackgroundReviewStatusV1::Completed,
                BackgroundReviewReasonV1::Completed,
            ),
            BackgroundReviewCompletion::Failed => (
                BackgroundReviewStatusV1::Failed,
                BackgroundReviewReasonV1::Failed,
            ),
            BackgroundReviewCompletion::FailedWithReason(reason) => {
                (BackgroundReviewStatusV1::Failed, reason)
            }
        };
        if matches!(completion, BackgroundReviewCompletion::Completed) {
            state.completed_jobs.insert(active.job.job_id.clone());
        }
        self.observe_locked_with_turn_tokens(
            crate::background_review::ObserveLockedWithTurnTokensArgs {
                state: &mut state,
                job_id: Some(active.job.job_id),
                kind: Some(kind),
                status,
                reason,
                observed_at_unix_ms,
                attempt: active.attempt,
                input_tokens: active.job.input_tokens,
                turn_input_tokens,
            },
        );
        true
    }

    /// Report a typed deferral when no valid job can be constructed from the
    /// host signal. No token budget is reserved.
    pub fn observe_deferred(&self, reason: BackgroundReviewReasonV1, observed_at_unix_ms: u64) {
        let mut state = self.state.lock().expect("background review state poisoned");
        self.observe_locked(crate::background_review::ObserveLockedArgs {
            state: &mut state,
            job_id: None,
            kind: None,
            status: BackgroundReviewStatusV1::Deferred,
            reason,
            observed_at_unix_ms,
            attempt: 0,
            input_tokens: 0,
            turn_id: None,
        });
    }

    /// Return true only for a job admitted by this scheduler. Learner
    /// execution must never bypass this check.
    pub fn is_active_job(&self, job_id: &str) -> bool {
        self.state
            .lock()
            .expect("background review state poisoned")
            .active
            .values()
            .any(|active| active.job.job_id == job_id)
    }

    /// Persist queued observations through a caller-owned durable sink. Queue
    /// entries remain intact when sink validation or IO fails.
    pub fn persist_observations<S: BackgroundReviewObservationSink + ?Sized>(
        &self,
        sink: &S,
    ) -> Result<usize, BackgroundReviewSinkError> {
        let mut state = self.state.lock().expect("background review state poisoned");
        if state.observations.is_empty() {
            return Ok(0);
        }
        let receipts = state
            .observations
            .iter()
            .cloned()
            .map(BackgroundReviewObservationReceiptV1::from_observation)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| BackgroundReviewSinkError::Invalid(error.to_string()))?;
        sink.append(&receipts)?;
        let count = receipts.len();
        state.observations.drain(..count);
        Ok(count)
    }

    /// Cancel admitted job and emit content-free cancellation observation.
    pub fn cancel(&self, job_id: &str, observed_at_unix_ms: u64) -> bool {
        let mut state = self.state.lock().expect("background review state poisoned");
        let Some(kind) = state
            .active
            .iter()
            .find_map(|(kind, active)| (active.job.job_id == job_id).then_some(*kind))
        else {
            return false;
        };
        let active = state
            .active
            .remove(&kind)
            .expect("active job found before removal");
        let turn_input_tokens = state
            .turn_input_tokens
            .get(&active.job.turn_id)
            .copied()
            .unwrap_or_default();
        self.observe_locked_with_turn_tokens(
            crate::background_review::ObserveLockedWithTurnTokensArgs {
                state: &mut state,
                job_id: Some(active.job.job_id),
                kind: Some(kind),
                status: BackgroundReviewStatusV1::Cancelled,
                reason: BackgroundReviewReasonV1::Cancelled,
                observed_at_unix_ms,
                attempt: active.attempt,
                input_tokens: active.job.input_tokens,
                turn_input_tokens,
            },
        );
        true
    }

    /// Return number of currently admitted jobs.
    pub fn active_count(&self) -> usize {
        self.state
            .lock()
            .expect("background review state poisoned")
            .active
            .len()
    }

    /// Return aggregate input reservation consumed over scheduler lifetime.
    pub fn aggregate_input_tokens(&self) -> u64 {
        self.state
            .lock()
            .expect("background review state poisoned")
            .aggregate_input_tokens
    }

    /// Return unreserved per-turn and aggregate input budget. Missing config
    /// remains explicit instead of becoming an unbounded request.
    pub fn budget_remaining(&self, turn_id: &str) -> Option<(u64, u64)> {
        let config = self.config.as_ref()?;
        let state = self.state.lock().expect("background review state poisoned");
        let turn_used = state.turn_input_tokens.get(turn_id).copied().unwrap_or(0);
        Some((
            config.per_turn_input_budget.saturating_sub(turn_used),
            config
                .aggregate_input_budget
                .saturating_sub(state.aggregate_input_tokens),
        ))
    }

    /// Drain observations in emission order.
    pub fn drain_observations(&self) -> Vec<BackgroundReviewObservationV1> {
        let mut state = self.state.lock().expect("background review state poisoned");
        state.observations.drain(..).collect()
    }

    pub(crate) fn defer_locked(
        &self,
        state: &mut SchedulerState,
        job: &BackgroundReviewJobV1,
        reason: BackgroundReviewReasonV1,
        observed_at_unix_ms: u64,
    ) -> BackgroundReviewDecision {
        let attempt = state.attempts.get(&job.job_id).copied().unwrap_or_default();
        let job_id = (!job.job_id.trim().is_empty()).then(|| job.job_id.clone());
        let kind = job_id.as_ref().map(|_| job.kind);
        self.observe_locked(crate::background_review::ObserveLockedArgs {
            state,
            job_id,
            kind,
            status: BackgroundReviewStatusV1::Deferred,
            reason,
            observed_at_unix_ms,
            attempt,
            input_tokens: job.input_tokens,
            turn_id: Some(&job.turn_id),
        });
        BackgroundReviewDecision::Deferred { reason }
    }

    pub(crate) fn cancel_all_locked(
        &self,
        state: &mut SchedulerState,
        reason: BackgroundReviewReasonV1,
        observed_at_unix_ms: u64,
    ) {
        let mut active_jobs: Vec<_> = state.active.drain().map(|(_, active)| active).collect();
        active_jobs.sort_by(|left, right| {
            left.job
                .job_id
                .cmp(&right.job.job_id)
                .then_with(|| left.job.kind.as_str().cmp(right.job.kind.as_str()))
        });
        for active in active_jobs {
            let turn_input_tokens = state
                .turn_input_tokens
                .get(&active.job.turn_id)
                .copied()
                .unwrap_or_default();
            self.observe_locked_with_turn_tokens(
                crate::background_review::ObserveLockedWithTurnTokensArgs {
                    state,
                    job_id: Some(active.job.job_id),
                    kind: Some(active.job.kind),
                    status: BackgroundReviewStatusV1::Cancelled,
                    reason,
                    observed_at_unix_ms,
                    attempt: active.attempt,
                    input_tokens: active.job.input_tokens,
                    turn_input_tokens,
                },
            );
        }
    }
}
