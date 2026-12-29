use super::*;

pub fn read_adapt_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("read Adapt input: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Adapt input must be a regular file".into());
    }
    let mut body = Vec::new();
    file.take(1_048_577)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() > 1_048_576 {
        return Err("Adapt input exceeds 1 MiB".into());
    }
    serde_json::from_slice(&body).map_err(|error| format!("parse Adapt input: {error}"))
}

pub fn taste_candidate_set_sha256(
    candidates: &[rightkit_adapt::taste::TasteCandidateV1],
) -> Result<String, String> {
    let value = serde_json::to_value(candidates)
        .map_err(|error| format!("serialize Taste candidate set: {error}"))?;
    Ok(rightkit_adapt::canonical::sha256_canonical(&value))
}

pub fn require_current_taste_canonical_pool(
    reviewed_pool_sha256: &str,
    current: &rightkit_adapt::proposal::Gate1ReviewContextV1,
) -> Result<(), String> {
    if reviewed_pool_sha256 != current.canonical_pool_sha256() {
        return Err("Taste canonical pool changed since review".into());
    }
    Ok(())
}

pub fn adapt_scope_dimensions(
    values: &[String],
) -> Result<rightkit_adapt::scope::ScopeDimensions, String> {
    let mut raw = std::collections::BTreeMap::new();
    for value in values {
        let Some((key, item)) = value.split_once('=') else {
            return Err(format!(
                "invalid Adapt dimension `{value}`; expected KEY=VALUE"
            ));
        };
        if raw.insert(key.to_string(), item.to_string()).is_some() {
            return Err(format!("duplicate Adapt dimension `{key}`"));
        }
    }
    rightkit_adapt::scope::ScopeDimensions::normalize(&raw).map_err(|error| error.to_string())
}

pub fn run_native_adapt_mine(request: NativeAdaptMineRequest) -> Result<serde_json::Value, String> {
    use rightkit_adapt::cli_api;

    if request.scope.trim().is_empty() || request.min_recurrence < 1 {
        return Err("invalid native Adapt mine request".into());
    }
    let mut events = Vec::new();
    let mut taste_candidates = Vec::new();
    let mut omissions = Vec::new();
    let mut taste_review_sources = Vec::new();
    let mut sources: Vec<(PathBuf, Option<String>)> = request
        .transcripts
        .into_iter()
        .map(|path| (path, request.host.clone()))
        .collect();
    sources.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    sources.dedup();
    if sources.is_empty() {
        return Err("Adapt mine requires at least one transcript source".into());
    }
    for (transcript, source_host) in sources {
        let prefix = match rightkit_agent_transcript::parse_prefix_receipt(
            &transcript,
            source_host.as_deref(),
        ) {
            Ok(prefix) => prefix,
            Err(error) => {
                omissions.push(serde_json::json!({
                    "host": source_host, "path": transcript, "stage": "receipt", "reason": error.to_string(),
                }));
                continue;
            }
        };
        let normalized = match rightkit_agent_transcript::parse_source_events(
            &transcript,
            source_host.as_deref(),
        ) {
            Ok(events) => events,
            Err(error) => {
                omissions.push(serde_json::json!({
                    "host": source_host, "path": transcript, "stage": "normalize", "reason": error.to_string(),
                }));
                continue;
            }
        };
        taste_review_sources.push(TasteReviewSourceV1 {
            path: std::fs::canonicalize(&transcript).map_err(|error| {
                format!(
                    "canonicalize Taste source {}: {error}",
                    transcript.display()
                )
            })?,
            host: source_host.clone(),
            prefix_digest: prefix.receipt.prefix_digest.clone(),
            stream_id: None,
            tip_seq: None,
        });
        taste_candidates.extend(rightkit_adapt::taste::extract_candidates_with_source(
            &normalized,
            &request.scope,
            &prefix.receipt.prefix_digest,
        ));
        for event in &normalized {
            match rightkit_adapt::insights::TranscriptEventV1::try_from(event) {
                Ok(event) => events.push(event),
                Err(reason) => omissions.push(serde_json::json!({
                    "event_id": event.event_id, "reason": reason,
                })),
            }
        }
    }
    taste_candidates.sort_by(|left, right| left.candidate_id.cmp(&right.candidate_id));
    taste_candidates.dedup_by(|left, right| left.candidate_id == right.candidate_id);
    let taste_review = TasteReviewInputV1 {
        contract: TASTE_REVIEW_INPUT_CONTRACT.into(),
        scope: request.scope,
        sources: taste_review_sources,
        candidate_set_sha256: taste_candidate_set_sha256(&taste_candidates)?,
    };
    let response = cli_api::handle_mine(&cli_api::MineRequest {
        events,
        min_recurrence: request.min_recurrence,
    });
    Ok(serde_json::json!({
        "response": response,
        "taste_candidates": taste_candidates,
        "taste_review": taste_review,
        "omissions": omissions,
    }))
}

pub fn run_native_adapt_mine_stream(
    store: &MemoryStore,
    session_ids: &[String],
    scope: &str,
    min_recurrence: u32,
) -> Result<serde_json::Value, String> {
    use crate::adapt_observations::session_transcript as stream;
    use rightkit_adapt::cli_api;

    if scope.trim().is_empty() || min_recurrence < 1 {
        return Err("invalid native Adapt mine-session request".into());
    }
    let db = rightkit_memory_store::AbsorbedStore::new(store.db().clone())
        .map_err(|error| format!("open absorbed store: {error}"))?;
    let mut events = Vec::new();
    let mut taste_candidates = Vec::new();
    let mut omissions = Vec::new();
    let mut taste_review_sources = Vec::new();
    let mut sessions: Vec<String> = session_ids.to_vec();
    sessions.sort();
    sessions.dedup();
    if sessions.is_empty() {
        return Err("Adapt mine-session requires at least one session id".into());
    }
    for session_id in sessions {
        match stream::session_forgotten(store, &session_id) {
            Ok(true) => {
                omissions.push(serde_json::json!({
                    "session_id": session_id, "stage": "stream",
                    "reason": "session transcript stream is forgotten",
                }));
                continue;
            }
            Ok(false) => {}
            Err(error) => {
                omissions.push(serde_json::json!({
                    "session_id": session_id, "stage": "stream",
                    "reason": error.detail(),
                }));
                continue;
            }
        }
        let tip = match stream::tip(&db, &session_id) {
            Ok(tip) if tip.last_seq > 0 => tip,
            Ok(_) => {
                omissions.push(serde_json::json!({
                    "session_id": session_id, "stage": "stream",
                    "reason": "session has no committed transcript events",
                }));
                continue;
            }
            Err(error) => {
                omissions.push(serde_json::json!({
                    "session_id": session_id, "stage": "stream",
                    "reason": error.detail(),
                }));
                continue;
            }
        };
        let rows = match db.events_range(&session_id, 1, tip.last_seq + 1) {
            Ok(rows) => rows,
            Err(error) => {
                omissions.push(serde_json::json!({
                    "session_id": session_id, "stage": "stream",
                    "reason": format!("read absorbed stream: {error}"),
                }));
                continue;
            }
        };
        let native_rows: Vec<(u64, serde_json::Value)> =
            rows.into_iter().map(|row| (row.seq, row.payload)).collect();
        let host = stream::stream_host(&native_rows);
        let normalized = rightkit_agent_transcript::parse_absorbed_rows_for_host(
            &host,
            &session_id,
            &tip.prefix_digest,
            &native_rows,
        );
        if normalized.is_empty() {
            omissions.push(serde_json::json!({
                "session_id": session_id, "stage": "normalize",
                "reason": "absorbed stream yielded no normalizable events",
            }));
            continue;
        }
        taste_review_sources.push(TasteReviewSourceV1 {
            path: PathBuf::new(),
            host: Some(host),
            prefix_digest: tip.prefix_digest.clone(),
            stream_id: Some(session_id.clone()),
            tip_seq: Some(tip.last_seq),
        });
        taste_candidates.extend(rightkit_adapt::taste::extract_candidates_with_source(
            &normalized,
            scope,
            &tip.prefix_digest,
        ));
        for event in &normalized {
            match rightkit_adapt::insights::TranscriptEventV1::try_from(event) {
                Ok(event) => events.push(event),
                Err(reason) => omissions.push(serde_json::json!({
                    "event_id": event.event_id, "reason": reason,
                })),
            }
        }
    }
    taste_candidates.sort_by(|left, right| left.candidate_id.cmp(&right.candidate_id));
    taste_candidates.dedup_by(|left, right| left.candidate_id == right.candidate_id);
    let taste_review = TasteReviewInputV1 {
        contract: TASTE_REVIEW_INPUT_CONTRACT.into(),
        scope: scope.to_string(),
        sources: taste_review_sources,
        candidate_set_sha256: taste_candidate_set_sha256(&taste_candidates)?,
    };
    let response = cli_api::handle_mine(&cli_api::MineRequest {
        events,
        min_recurrence,
    });
    Ok(serde_json::json!({
        "response": response,
        "taste_candidates": taste_candidates,
        "taste_review": taste_review,
        "omissions": omissions,
    }))
}

pub fn adapt_value<T: Serialize>(value: &T) -> Result<serde_json::Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

pub fn execute_adapt_command(
    command: AdaptCmd,
    resident: Option<&MemoryStore>,
    deployed: Option<&DeployedRuntime>,
) -> Result<serde_json::Value, String> {
    use rightkit_adapt::cli_api;

    match command {
        AdaptCmd::ProposalPlan { store, input } => {
            let request: crate::adapt::AdaptProposalPlanRequestV1 = read_adapt_json(&input)?;
            let plan = crate::adapt::execute_adapt_proposal_plan(&store, request)
                .map_err(|error| format!("execute Adapt proposal plan: {error}"))?;
            adapt_value(&serde_json::json!({
                "contract": crate::adapt::ADAPT_PROPOSAL_SERVICE_CONTRACT,
                "plan": plan,
            }))
        }
        AdaptCmd::Mine {
            transcripts,
            host,
            scope,
            min_recurrence,
        } => adapt_value(&run_native_adapt_mine(NativeAdaptMineRequest {
            transcripts,
            host,
            scope,
            min_recurrence,
        })?),
        AdaptCmd::MineSession {
            session_ids,
            scope,
            min_recurrence,
        } => {
            let store = resident.ok_or("membrane_unavailable { hub_inactive }")?;
            adapt_value(&run_native_adapt_mine_stream(
                store,
                &session_ids,
                &scope,
                min_recurrence,
            )?)
        }
        AdaptCmd::Review { input, issue_ids } => {
            let value: serde_json::Value = read_adapt_json(&input)?;
            let mined: cli_api::MineResponse =
                serde_json::from_value(value.get("response").cloned().unwrap_or(value))
                    .map_err(|error| format!("parse Adapt mine response: {error}"))?;
            adapt_value(&cli_api::handle_review(&cli_api::ReviewRequest {
                issue_ids,
                issues: mined.issues,
            }))
        }
        AdaptCmd::ReviewTaste {
            input,
            installation_id,
            canonical_pool_sha256,
            created_at,
        } => {
            let value: serde_json::Value = read_adapt_json(&input)?;
            let review: TasteReviewInputV1 = serde_json::from_value(
                value.get("taste_review").cloned().ok_or_else(||
                    "Taste review input lacks native source bindings; bare candidate JSON is not authoritative".to_string())?
            ).map_err(|error| format!("parse Adapt Taste source bindings: {error}"))?;
            if review.contract != TASTE_REVIEW_INPUT_CONTRACT || review.scope.trim().is_empty() {
                return Err("invalid Adapt Taste review source contract".into());
            }
            for source in &review.sources {
                if let Some(stream_id) = source.stream_id.as_deref() {
                    if !source.path.as_os_str().is_empty() || source.tip_seq.is_none() {
                        return Err(format!("invalid Taste stream source binding: {stream_id}"));
                    }
                    continue;
                }
                let canonical = std::fs::canonicalize(&source.path).map_err(|error| {
                    format!(
                        "canonicalize Taste review source {}: {error}",
                        source.path.display()
                    )
                })?;
                if !source.path.is_absolute() || canonical != source.path {
                    return Err("Taste review source paths must be canonical absolute paths".into());
                }
            }
            let mut candidates = Vec::new();
            for source in &review.sources {
                if let Some(stream_id) = source.stream_id.as_deref() {
                    use crate::adapt_observations::session_transcript as stream;
                    let tip_seq = source.tip_seq.ok_or_else(|| {
                        format!("invalid Taste stream source binding: {stream_id}")
                    })?;
                    let store = resident.ok_or("membrane_unavailable { hub_inactive }")?;
                    if stream::session_forgotten(store, stream_id)
                        .map_err(|error| error.detail())?
                    {
                        return Err(format!("Taste stream source is forgotten: {stream_id}"));
                    }
                    let db = rightkit_memory_store::AbsorbedStore::new(store.db().clone())
                        .map_err(|error| format!("open absorbed store: {error}"))?;
                    let tip =
                        stream::tip_at(&db, stream_id, tip_seq).map_err(|error| error.detail())?;
                    if tip.prefix_digest != source.prefix_digest {
                        return Err(format!("Taste stream source digest changed: {stream_id}"));
                    }
                    let rows = db
                        .events_range(stream_id, 1, tip_seq + 1)
                        .map_err(|error| format!("re-read Taste stream {stream_id}: {error}"))?;
                    let native_rows: Vec<(u64, serde_json::Value)> =
                        rows.into_iter().map(|row| (row.seq, row.payload)).collect();
                    // A source recorded before hosts were recorded for streams is CodeRight's.
                    let host = source.host.as_deref().unwrap_or(
                        rightkit_context_protocol::session_transcript::SESSION_TRANSCRIPT_HOST,
                    );
                    let normalized = rightkit_agent_transcript::parse_absorbed_rows_for_host(
                        host,
                        stream_id,
                        &tip.prefix_digest,
                        &native_rows,
                    );
                    candidates.extend(rightkit_adapt::taste::extract_candidates_with_source(
                        &normalized,
                        &review.scope,
                        &tip.prefix_digest,
                    ));
                    continue;
                }
                let prefix = rightkit_agent_transcript::parse_prefix_receipt(
                    &source.path,
                    source.host.as_deref(),
                )
                .map_err(|error| {
                    format!("verify Taste source {}: {error}", source.path.display())
                })?;
                if prefix.receipt.prefix_digest != source.prefix_digest {
                    return Err(format!(
                        "Taste source digest changed: {}",
                        source.path.display()
                    ));
                }
                let normalized = rightkit_agent_transcript::parse_source_events(
                    &source.path,
                    source.host.as_deref(),
                )
                .map_err(|error| {
                    format!("reparse Taste source {}: {error}", source.path.display())
                })?;
                candidates.extend(rightkit_adapt::taste::extract_candidates_with_source(
                    &normalized,
                    &review.scope,
                    &prefix.receipt.prefix_digest,
                ));
            }
            candidates.sort_by(|left, right| left.candidate_id.cmp(&right.candidate_id));
            candidates.dedup_by(|left, right| left.candidate_id == right.candidate_id);
            if taste_candidate_set_sha256(&candidates)? != review.candidate_set_sha256 {
                return Err("Taste candidate set does not match reverified native sources".into());
            }
            let store = resident.ok_or("membrane_unavailable { hub_inactive }")?;
            if installation_id != store.installation_id() {
                return Err("Adapt installation identity mismatch".into());
            }
            let gate1 = store
                .taste_gate1_review_context()
                .map_err(|error| format!("load complete Taste Gate 1 context: {error}"))?;
            let canonical_pool_sha256 =
                canonical_pool_sha256.unwrap_or_else(|| gate1.canonical_pool_sha256().to_string());
            let manifest = rightkit_adapt::proposal::build_pending_manifest(
                &candidates,
                &installation_id,
                &canonical_pool_sha256,
                &created_at,
                &gate1,
            )
            .map_err(|error| format!("build Taste review manifest: {error}"))?;
            adapt_value(&manifest)
        }
        AdaptCmd::AdjudicateTaste {
            manifest,
            decisions,
            validated_at,
        } => {
            let pending: rightkit_adapt::manifest::PreferenceManifestV1 =
                read_adapt_json(&manifest)?;
            let adjudication: rightkit_adapt::proposal::SemanticAdjudicationV1 =
                read_adapt_json(&decisions)?;
            if adjudication.validated_at != validated_at {
                return Err("validated-at must match the semantic adjudication".into());
            }
            let verified = if adjudication.contract_version
                == rightkit_adapt::proposal::USER_TASTE_REVIEW_CONTRACT
            {
                rightkit_adapt::proposal::verify_user_taste_review(&pending, adjudication)
            } else {
                let trust_path = deployed
                    .map(|runtime| runtime.semantic_adjudicator_trust.as_path())
                    .ok_or_else(|| {
                        "deployed semantic-adjudicator trust is unavailable".to_string()
                    })?;
                let trust =
                    rightkit_adapt::proposal::SemanticAdjudicatorTrustStoreV1::load(trust_path)
                        .map_err(|error| format!("load semantic-adjudicator trust: {error}"))?;
                rightkit_adapt::proposal::verify_semantic_adjudication(
                    &pending,
                    adjudication,
                    &trust,
                )
            }
            .map_err(|error| format!("verify Taste semantic adjudication: {error}"))?;
            let finalised = rightkit_adapt::proposal::adjudicate_manifest(&pending, &verified)
                .map_err(|error| format!("adjudicate Taste manifest: {error}"))?;
            adapt_value(&finalised)
        }
        AdaptCmd::Apply { manifest, dry_run } => {
            let manifest: rightkit_adapt::manifest::PreferenceManifestV1 =
                read_adapt_json(&manifest)?;
            let local_review = manifest
                .semantic_adjudication
                .as_ref()
                .is_some_and(|value| {
                    value.contract_version == rightkit_adapt::proposal::USER_TASTE_REVIEW_CONTRACT
                });
            let trust = if local_review {
                None
            } else {
                let trust_path = deployed
                    .map(|runtime| runtime.semantic_adjudicator_trust.as_path())
                    .ok_or_else(|| {
                        "deployed semantic-adjudicator trust is unavailable".to_string()
                    })?;
                Some(
                    rightkit_adapt::proposal::SemanticAdjudicatorTrustStoreV1::load(trust_path)
                        .map_err(|error| format!("load semantic-adjudicator trust: {error}"))?,
                )
            };
            rightkit_adapt::proposal::verify_final_manifest_adjudication_or_local(
                &manifest,
                trust.as_ref(),
            )
            .map_err(|error| format!("verify Taste semantic adjudication before apply: {error}"))?;
            let store = resident.ok_or("membrane_unavailable { hub_inactive }")?;
            if manifest.installation_id != store.installation_id() {
                return Err("Adapt installation identity mismatch".into());
            }
            if dry_run {
                let manifest_record_payloads: std::collections::BTreeMap<String, String> = manifest
                    .records
                    .iter()
                    .map(|record| (record.id.clone(), record.payload_sha256.clone()))
                    .collect();
                let gate1 = store
                    .taste_gate1_review_context_excluding(&manifest_record_payloads)
                    .map_err(|error| format!("reload complete Taste Gate 1 context: {error}"))?;
                require_current_taste_canonical_pool(&manifest.canonical_pool_sha256, &gate1)?;
            }
            let response = cli_api::handle_apply(&cli_api::ApplyRequest {
                manifest: manifest.clone(),
                dry_run,
            });
            if !response.valid || dry_run || response.accepted_record_ids.is_empty() {
                return adapt_value(&serde_json::json!({"response": response}));
            }
            let receipt = store
                .try_put_verified_adapt_taste_manifest(&manifest, trust.as_ref())
                .map_err(|error| error.to_string())?;
            adapt_value(&serde_json::json!({
                "response": response,
                "cortex_receipt": receipt,
            }))
        }
        AdaptCmd::ApplyInsights {
            input,
            installation_id,
            dry_run,
        } => {
            let issues: Vec<rightkit_adapt::insights::sealed_issue::SealedInsightIssueV1> =
                read_adapt_json(&input)?;
            for issue in &issues {
                issue.verify().map_err(|error| {
                    format!("sealed Insight {} invalid: {error:?}", issue.issue_id)
                })?;
            }
            let mut ids: Vec<String> = issues.iter().map(|issue| issue.issue_id.clone()).collect();
            ids.sort();
            ids.dedup();
            if ids.len() != issues.len() {
                return Err("duplicate sealed Insight issue id".into());
            }
            let batch_material = serde_json::to_value(&ids)
                .map_err(|error| format!("issue ids serialize: {error}"))?;
            let batch_id = format!(
                "{}{}",
                crate::store::ADAPT_INSIGHTS_BATCH_PREFIX,
                rightkit_adapt::canonical::sha256_canonical(&batch_material)
            );
            let envelopes = insight_admission_requests(&issues, &installation_id);
            if dry_run || issues.is_empty() {
                return adapt_value(&serde_json::json!({
                    "valid": true,
                    "dry_run": dry_run,
                    "batch_id": batch_id,
                    "admission_requests": envelopes,
                }));
            }
            let store = resident.ok_or("membrane_unavailable { hub_inactive }")?;
            let receipt = store
                .try_put_verified_adapt_insights(&issues)
                .map_err(|error| error.to_string())?;
            adapt_value(&serde_json::json!({
                "valid": true,
                "batch_id": batch_id,
                "admission_requests": envelopes,
                "cortex_receipt": receipt,
            }))
        }
        AdaptCmd::Recall {
            query,
            k,
            scope,
            dimensions,
        } => {
            let store = resident.ok_or("membrane_unavailable { hub_inactive }")?;
            let dimensions = adapt_scope_dimensions(&dimensions)?;
            crate::adapt_service::inspect_preferences(
                store, &query, &scope, dimensions, None, None, k,
            )
        }
        AdaptCmd::Status { scope } => crate::adapt_service::status(
            resident.ok_or("membrane_unavailable { hub_inactive }")?,
            &scope,
            None,
        ),
        AdaptCmd::InspectIssues { scope, limit } => crate::adapt_service::inspect_issues(
            resident.ok_or("membrane_unavailable { hub_inactive }")?,
            &scope,
            limit,
        ),
        AdaptCmd::Compare { input } => {
            let request: rightkit_adapt::comparison::CandidateComparisonV1 =
                read_adapt_json(&input)?;
            let decision = rightkit_adapt::comparison::compare(&request)?;
            let receipt = crate::adapt_service::journal(
                resident.ok_or("membrane_unavailable { hub_inactive }")?,
                &request.scope,
                "adapt.comparison",
                &request.comparison_id,
                adapt_value(&decision)?,
            )?;
            Ok(serde_json::json!({"decision":decision,"receipt":receipt}))
        }
        AdaptCmd::GuardEligibility { input } => {
            let request: rightkit_adapt::guard_rollout::GuardTransitionRequestV1 =
                read_adapt_json(&input)?;
            let decision = rightkit_adapt::guard_rollout::evaluate(&request)?;
            let receipt = crate::adapt_service::journal(
                resident.ok_or("membrane_unavailable { hub_inactive }")?,
                &request.proposed_scope,
                "adapt.guard_eligibility",
                &decision.request_sha256,
                adapt_value(&decision)?,
            )?;
            Ok(serde_json::json!({"decision":decision,"receipt":receipt}))
        }
        AdaptCmd::Report { input } => {
            let request: cli_api::ReportRequest = read_adapt_json(&input)?;
            adapt_value(&cli_api::handle_report(&request))
        }
        AdaptCmd::Benchmark { input } => {
            let body = std::fs::read_to_string(&input)
                .map_err(|error| format!("read Adapt benchmark {}: {error}", input.display()))?;
            let request = match serde_json::from_str::<cli_api::BenchmarkRequest>(&body) {
                Ok(request) => request,
                Err(_) => {
                    let mut corpus = Vec::new();
                    for (index, line) in body.lines().enumerate() {
                        if line.trim().is_empty() {
                            continue;
                        }
                        let value: serde_json::Value =
                            serde_json::from_str(line).map_err(|error| {
                                format!("parse portable benchmark line {}: {error}", index + 1)
                            })?;
                        corpus.push(
                            rightkit_adapt::benchmark::portable_case_from_value(&value).map_err(
                                |error| format!("portable benchmark line {}: {error}", index + 1),
                            )?,
                        );
                    }
                    cli_api::BenchmarkRequest { corpus }
                }
            };
            adapt_value(&cli_api::handle_benchmark(&request))
        }
        AdaptCmd::Doctor { input } => {
            let request = match input {
                Some(input) => read_adapt_json(&input)?,
                None => {
                    return crate::adapt_service::status(
                        resident.ok_or("membrane_unavailable { hub_inactive }")?,
                        "global",
                        None,
                    );
                }
            };
            adapt_value(&cli_api::handle_doctor(&request))
        }
        AdaptCmd::ContextCost { input } => {
            let request: cli_api::ContextCostRequest = read_adapt_json(&input)?;
            let response = cli_api::handle_context_cost(&request)
                .map_err(|error| format!("analyze Adapt context cost: {error}"))?;
            adapt_value(&response)
        }
    }
}
