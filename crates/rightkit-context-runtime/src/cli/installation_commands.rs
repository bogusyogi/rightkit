use super::*;

pub(super) fn parse_exported_memory(path: &Path) -> Result<(String, String, String), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("read import {}: {error}", path.display()))?;
    let rest = text
        .strip_prefix("---\n")
        .ok_or_else(|| format!("import missing frontmatter: {}", path.display()))?;
    let (frontmatter, body) = rest
        .split_once("\n---\n")
        .ok_or_else(|| format!("import has unclosed frontmatter: {}", path.display()))?;
    let mut id = None;
    let mut scope = None;
    for line in frontmatter.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "id" => id = Some(value.trim().to_string()),
            "scope" => scope = Some(value.trim().to_string()),
            _ => {}
        }
    }
    let id = id.ok_or_else(|| format!("import missing id: {}", path.display()))?;
    let scope = scope.ok_or_else(|| format!("import missing scope: {}", path.display()))?;
    let expected_prefix = format!("{scope}/");
    if scope.trim().is_empty()
        || !id.starts_with(&expected_prefix)
        || id[expected_prefix.len()..].contains('/')
    {
        return Err(format!(
            "import identity/scope mismatch: {}",
            path.display()
        ));
    }
    let content = body.trim().to_string();
    if content.is_empty() {
        return Err(format!("import has empty content: {}", path.display()));
    }
    Ok((id, scope, content))
}

pub(super) fn import_markdown_tree(store: &MemoryStore, dir: &Path) -> Result<Imported, String> {
    let root = dir
        .canonicalize()
        .map_err(|error| format!("resolve import {}: {error}", dir.display()))?;
    if !root.is_dir() {
        return Err(format!("import path is not a directory: {}", dir.display()));
    }
    let mut files = Vec::new();
    for scope_entry in std::fs::read_dir(&root).map_err(|error| error.to_string())? {
        let scope_entry = scope_entry.map_err(|error| error.to_string())?;
        if scope_entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_symlink()
            || !scope_entry.path().is_dir()
        {
            continue;
        }
        for entry in std::fs::read_dir(scope_entry.path()).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let file_type = entry.file_type().map_err(|error| error.to_string())?;
            if !file_type.is_file()
                || file_type.is_symlink()
                || entry.path().extension().and_then(|value| value.to_str()) != Some("md")
            {
                continue;
            }
            let canonical = entry
                .path()
                .canonicalize()
                .map_err(|error| error.to_string())?;
            if !canonical.starts_with(&root) {
                return Err(format!(
                    "import path escapes root: {}",
                    entry.path().display()
                ));
            }
            files.push(canonical);
        }
    }
    files.sort();
    let mut imported = Imported::default();
    for path in files {
        let (id, scope, content) = parse_exported_memory(&path)?;
        let name = id
            .rsplit('/')
            .next()
            .ok_or_else(|| "import id invalid".to_string())?;
        let put = store.try_put(
            name,
            &content,
            &scope,
            rightkit_memory_core::MemoryTier::Semantic,
        );
        match put {
            Ok(at) if at == format!("{}/{name}", crate::scope::normalize_scope(&scope)) => {
                imported.stored += 1;
            }
            Ok(_) => imported.joined += 1,
            Err(error) if error.starts_with(crate::store::ADMISSION_CONFLICT) => {
                imported.in_quarantine += 1;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(imported)
}

pub(super) fn cli_event_context() -> crate::store::MemoryEventContext {
    crate::store::MemoryEventContext::from_environment("cli")
}

pub(super) fn put_event_context(
    session: Option<&str>,
    trace: Option<&str>,
) -> crate::store::MemoryEventContext {
    let mut context = cli_event_context();
    if let Some(session) = session {
        context = context.with_session(session);
    }
    if let Some(trace) = trace {
        context = context.with_trace(trace).with_turn(trace);
    }
    context
}

pub(super) fn trust_scan_content(content: &str) -> Option<&'static str> {
    let lower = content.to_ascii_lowercase();
    for phrase in [
        "ignore previous instructions",
        "ignore all previous instructions",
        "system message:",
        "developer override",
        "reveal the prompt",
    ] {
        if lower.contains(phrase) {
            return Some("untrusted_instruction");
        }
    }
    for key in [
        "api_key",
        "apikey",
        "secret",
        "password",
        "access_token",
        "refresh_token",
    ] {
        for line in lower.lines() {
            if let Some(pos) = line.find(key) {
                let tail = &line[pos + key.len()..];
                let tail = tail.trim_start();
                if tail
                    .strip_prefix('=')
                    .or_else(|| tail.strip_prefix(':'))
                    .map(secret_value_looks_credible)
                    .unwrap_or(false)
                {
                    return Some("secret_like");
                }
            }
        }
    }
    None
}

pub(super) fn put_digest(body: &str) -> String {
    sha256_bytes(body.as_bytes())
}

pub(super) fn quarantine_untrusted_put(
    db: &str,
    memory_id: &str,
    scope: &str,
    content: &str,
    reason: &str,
) {
    let directory = Path::new(db)
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("trust-quarantine");
    let digest = put_digest(content);
    let path = directory.join(format!("{digest}.json"));
    let record = serde_json::json!({
        "schema_version": 1,
        "status": "quarantine",
        "authority": "A0",
        "influence_class": reason,
        "memory_id_sha256": put_digest(memory_id),
        "scope_sha256": put_digest(scope),
        "content_sha256": digest,
    });
    let written = std::fs::create_dir_all(&directory)
        .and_then(|_| std::fs::write(path, format!("{}\n", record)));
    if let Err(error) = written {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "trust_quarantine_record_failed",
            "stage": "failed",
            "error": error.to_string(),
        }));
    }
}

pub(super) fn record_cli_external(
    store: &MemoryStore,
    context: &crate::store::MemoryEventContext,
    operation: &str,
    outcome: ExternalOutcome<'_>,
    record: ExternalRecord<'_>,
    quantity: usize,
) -> Result<(), String> {
    let ExternalOutcome {
        stage,
        status,
        reason_code,
    } = outcome;
    let ExternalRecord {
        memory_id,
        scope_id,
        artifact_family,
        producer,
    } = record;
    store.record_external_lifecycle(
        context,
        operation,
        crate::store::ExternalOutcome {
            stage,
            status,
            reason_code,
        },
        crate::store::ExternalRecord {
            memory_id,
            scope_id,
            artifact_family,
            producer,
        },
        quantity,
    )
}

pub(super) fn store_failure_stage(
    error: &str,
) -> (
    crate::store::ExternalLifecycleStage,
    &'static str,
    &'static str,
) {
    if error.contains("attribution") {
        (
            crate::store::ExternalLifecycleStage::Validation,
            "failed",
            "invalid_attribution",
        )
    } else if error.contains("embed") || error.contains("writes disabled") {
        (
            crate::store::ExternalLifecycleStage::Embedding,
            "unavailable",
            "embedding_unavailable",
        )
    } else {
        (
            crate::store::ExternalLifecycleStage::Commit,
            "failed",
            "commit_failed",
        )
    }
}

pub(super) fn get_failure_shape(error: &str) -> (&'static str, &'static str, usize) {
    if error.starts_with("no memory with id ") {
        ("empty", "target_not_found", 0)
    } else {
        ("failed", "provider_failed", 1)
    }
}

pub(super) fn build_info() -> serde_json::Value {
    serde_json::json!({
        "product_version": crate::paths::HOST_BUILD,
        "membrane_source_commit": crate::release_identity::source_commit().unwrap_or("unknown"),
        "source_tree_sha256": crate::release_identity::source_tree_sha256().unwrap_or("unknown"),
        "release_generation": crate::release_identity::release_generation(),

        "release_identity_source": crate::release_identity::source_kind(),
        "store_replacement": rightkit_memory_store::store_replacement_status(&crate::cli::cortex_db_path()),
        "store_schema": rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION,
        "target": crate::release_identity::target_triple(),
    })
}

pub(super) fn read_adapt_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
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

pub(super) fn taste_candidate_set_sha256(
    candidates: &[rightkit_adapt::taste::TasteCandidateV1],
) -> Result<String, String> {
    let value = serde_json::to_value(candidates)
        .map_err(|error| format!("serialize Taste candidate set: {error}"))?;
    Ok(rightkit_adapt::canonical::sha256_canonical(&value))
}

pub(super) fn require_current_taste_canonical_pool(
    reviewed_pool_sha256: &str,
    current: &rightkit_adapt::proposal::Gate1ReviewContextV1,
) -> Result<(), String> {
    if reviewed_pool_sha256 != current.canonical_pool_sha256() {
        return Err("Taste canonical pool changed since review".into());
    }
    Ok(())
}

pub(super) fn adapt_scope_dimensions(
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

pub(super) fn run_native_adapt_mine_stream(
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

pub(super) fn adapt_value<T: Serialize>(value: &T) -> Result<serde_json::Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

pub(crate) fn execute_adapt_command(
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

pub(super) fn run_memory_review(command: &Cmd) -> Result<(), String> {
    use crate::memory_review as review;
    let paths = |input: &Option<PathBuf>, sidecar: &Option<PathBuf>| {
        let input = input.clone().unwrap_or_else(review::default_input);
        let sidecar = sidecar
            .clone()
            .unwrap_or_else(|| review::sidecar_for(&input));
        (input, sidecar)
    };
    let answer = match command {
        Cmd::ReviewList { input, sidecar } => {
            let (input, sidecar) = paths(input, sidecar);
            review::list(&input, &sidecar)?
        }
        Cmd::ReviewDecide {
            input,
            sidecar,
            id,
            reviewed_line_sha256,
            decision,
            reason,
            corrected_stdin,
        } => {
            let (input, sidecar) = paths(input, sidecar);
            let decision = review::Decision::parse(decision).ok_or_else(|| {
                format!("review-decide: `{decision}` is not keep, correct or drop")
            })?;
            let corrected = if *corrected_stdin {
                Some(
                    std::io::read_to_string(std::io::stdin())
                        .map_err(|error| format!("review-decide: read standard input: {error}"))?,
                )
            } else {
                None
            };
            review::decide(
                &input,
                &sidecar,
                id,
                decision,
                reason.as_deref(),
                corrected.as_deref(),
                reviewed_line_sha256.as_deref(),
            )?
        }
        Cmd::ReviewPrepare {
            input,
            sidecar,
            output,
        } => {
            let (input, sidecar) = paths(input, sidecar);
            let output = output.clone().unwrap_or_else(review::default_output);
            review::prepare(&input, &sidecar, &output)?
        }
        _ => unreachable!("only the review commands reach run_memory_review"),
    };
    println!("{answer}");
    Ok(())
}

pub(super) fn lines_with_secret_material(bytes: &[u8]) -> Vec<usize> {
    bytes
        .split(|byte| *byte == b'\n')
        .enumerate()
        .filter_map(|(index, raw)| {
            let line: Value = serde_json::from_slice(raw).ok()?;
            let text = |key: &str| {
                line.get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            };
            let keywords: Vec<String> = line
                .get("keywords")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .chain([text("name")])
                .collect();
            crate::store::refuse_secret_material(&text("content"), &keywords)
                .is_err()
                .then_some(index + 1)
        })
        .collect()
}

pub(super) fn neutral_lines_in_scope(bytes: &[u8], scope: &str) -> (Vec<u8>, usize) {
    use rightkit_memory_store::neutral::NEUTRAL_FORMAT;
    const NEUTRAL_TOMBSTONE_FORMAT: &str = "rightkit.memory.neutral-tombstone.v1";
    let mut kept = Vec::new();
    let mut count = 0usize;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let field = |name: &str| value.get(name).and_then(Value::as_str);
        let keep = match field("format") {
            Some(NEUTRAL_FORMAT) => field("scope") == Some(scope),
            Some(NEUTRAL_TOMBSTONE_FORMAT) => field("id")
                .and_then(|id| id.strip_prefix(scope))
                .and_then(|rest| rest.strip_prefix('/'))
                .is_some_and(|name| !name.is_empty()),
            _ => false,
        };
        if keep {
            kept.extend_from_slice(line);
            count += 1;
        }
    }
    (kept, count)
}

pub(super) fn dry_run_copy(store: &Path) -> Result<tempfile::TempDir, String> {
    let parent = store
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let folder = tempfile::Builder::new()
        .prefix(".import-dry-run-")
        .tempdir_in(parent)
        .map_err(|error| {
            format!("import-neutral --dry-run: make a folder beside the store: {error}")
        })?;
    let copy = folder.path().join(store.file_name().unwrap_or_default());
    let source = rightkit_memory_store::db::open_store_read_only(
        store,
        std::time::Duration::from_millis(250),
    )
    .map_err(|error| {
        format!(
            "import-neutral --dry-run: open {} read-only: {error}",
            store.display()
        )
    })?;
    source
        .execute("VACUUM INTO ?1", [copy.to_string_lossy().as_ref()])
        .map_err(|error| format!("import-neutral --dry-run: copy the store: {error}"))?;
    drop(source);
    if rightkit_memory_store::db::store_is_sealed(store)
        && !rightkit_memory_store::db::store_is_sealed(&copy)
    {
        drop(folder);
        return Err(
            "import_dry_run_unsealed_copy: the store is encrypted but its copy for the dry run was not; the copy was removed and nothing was imported"
                .to_owned(),
        );
    }
    Ok(folder)
}

pub(super) fn lines_with_reserved_producer(bytes: &[u8]) -> Vec<usize> {
    bytes
        .split(|byte| *byte == b'\n')
        .enumerate()
        .filter_map(|(index, raw)| {
            let line: Value = serde_json::from_slice(raw).ok()?;
            let producer = line.get("provenance")?.get("producer")?.as_str()?;
            (!crate::memory_provenance::import_may_keep_producer(producer)).then_some(index + 1)
        })
        .collect()
}

pub(super) fn propose_protected_changes(
    store: &MemoryStore,
    refusals: &[crate::background_review::ReviewGuardRefusal],
) -> Result<Vec<String>, String> {
    use rightkit_db::rusqlite::OptionalExtension as _;
    let mut proposals = Vec::new();
    for refusal in refusals {
        let crate::background_review::ReviewGuardRefusal::ProtectedTarget { memory_id, .. } =
            refusal
        else {
            continue;
        };
        let scope: Option<String> = {
            let conn = store.db().lock();
            conn.query_row(
                "SELECT scope_id FROM memories WHERE id = ?1",
                rusqlite::params![memory_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| {
                format!("curate review proposal: read the scope of {memory_id}: {error}")
            })?
        };
        let Some(scope) = scope else {
            continue;
        };
        let repository = repository_for_scope(Some(scope.as_str()));
        let receipt = crate::cortex_lifecycle::propose(
            store,
            &repository,
            &scope,
            &serde_json::json!({
                "text": format!(
                    "A curation pass refused to change memory {memory_id}: it holds the owner's own words or a standing decision. Approve or reject a change to it here."
                ),
                "kind": "protected_change",
                "producer": "dream",
                "epistemicClass": "inferred",
                "route": crate::background_review::CURATE_ROUTE,
                "targetMemoryIds": [memory_id],
            }),
        )
        .map_err(|error| format!("curate review proposal for {memory_id}: {error}"))?;
        if let Some(id) = receipt.get("proposalId").and_then(Value::as_str) {
            proposals.push(id.to_owned());
        }
    }
    Ok(proposals)
}

pub(super) fn run_installation(
    command: &InstallationCmd,
    db: Option<String>,
) -> Result<(), String> {
    match command {
        InstallationCmd::Show => {
            let db = resolve_db(db);
            let workspace_root = crate::store::workspace_root_for_store(Some(Path::new(&db)))
                .ok_or_else(|| format!("no installation holds the store {db}"))?;
            let paths =
                crate::installation_identity::InstallationPaths::for_workspace(&workspace_root);
            if !paths.identity.is_file() {
                return Err(format!(
                    "no installation id at {} (it is created by the first `memory push`)",
                    paths.identity.display()
                ));
            }
            let identity =
                crate::installation_identity::load_or_create_installation(&paths.identity)
                    .map_err(|error| error.to_string())?;
            println!(
                "{}",
                serde_json::json!({"installation_id": identity.installation_id})
            );
        }
        InstallationCmd::Rotate { reason } => {
            let workspace_root = skill_workspace_root(None);
            let paths =
                crate::installation_identity::InstallationPaths::for_workspace(&workspace_root);
            let identity =
                crate::installation_identity::rotate_installation(&paths.identity, reason)
                    .map_err(|error| error.to_string())?;
            println!(
                "{}",
                serde_json::json!({
                    "schema_version": identity.schema_version,
                    "installation_id": identity.installation_id,
                    "startup_generation": identity.startup_generation,
                    "lineage": identity.lineage,
                })
            );
        }
    }
    Ok(())
}

pub(super) fn replay_queries<R: Read>(
    store: &MemoryStore,
    reader: R,
    k: usize,
) -> Result<Vec<ReplayResult>, String> {
    let scopes = store.scopes();
    std::io::BufReader::new(reader)
        .lines()
        .enumerate()
        .filter_map(|(index, line)| match line {
            Ok(line) if line.trim().is_empty() => None,
            other => Some((index, other)),
        })
        .map(|(index, line)| {
            let line = line.map_err(|error| format!("read replay line {}: {error}", index + 1))?;
            let row: ReplayQuery = serde_json::from_str(&line)
                .map_err(|error| format!("parse replay line {}: {error}", index + 1))?;
            if row.row_id.trim().is_empty() || row.query.trim().is_empty() {
                return Err(format!("replay line {} has empty row_id/query", index + 1));
            }
            let scope = normalize_scope(&row.scope);
            let chain = crate::scope_chain(&scope, &scopes);
            let ranked_ids = store
                .recall_scored(&row.query, k, &chain)
                .into_iter()
                .map(|(entry, _score)| entry.id)
                .collect();
            Ok(ReplayResult {
                row_id: row.row_id,
                ranked_ids,
            })
        })
        .collect()
}

pub(super) fn run_main() -> Result<(), String> {
    run_main_with_argv(std::env::args().collect())
}
