use super::*;

/// Evict from `history` down to `cap` (production call sites always pass
/// `EFFECTIVENESS_HISTORY_CAP`; the parameter exists so tests can exercise eviction without
/// pushing tens of thousands of rows), oldest-first, without ever dropping a row that
/// establishes a verified `Contradicted` veto (mirrors `MemoryUsageRecord::is_veto`'s private
/// predicate, which store.rs cannot call directly from outside `cortex-core`). A single
/// front-to-back pass keeps this O(history.len()) rather than O(n^2) from repeated `Vec::remove`.
///
/// Today this buffer only ever receives `MemoryUsageRecord::legacy` rows (see the single push
/// site in `record_run`), which always have `outcome: None` and can therefore never satisfy the
/// veto predicate — so this is currently a no-op safety net rather than an observed behavior
/// change. It guarantees that if a verified per-candidate row is ever folded into this buffer in
/// the future, the cap cannot silently un-veto an entry that a controlled experiment or observed
/// contradiction flagged.
///
/// If `cap` is smaller than the number of veto rows present, the veto rows are all kept and
/// `history` ends up longer than `cap` — a deliberate soft-floor: veto correctness is chosen over
/// strict cap enforcement in that (self-limiting, since a veto requires a verified negative
/// signal) edge case.
pub(super) fn evict_effectiveness_history(history: &mut Vec<MemoryUsageRecord>, cap: usize) {
    if history.len() <= cap {
        return;
    }
    let mut to_drop = history.len() - cap;
    let mut kept = Vec::with_capacity(history.len());
    for record in history.drain(..) {
        let is_veto = record.verified
            && record.injected
            && matches!(record.outcome, Some(Outcome::Contradicted));
        if to_drop > 0 && !is_veto {
            to_drop -= 1;
            continue;
        }
        kept.push(record);
    }
    *history = kept;
}

pub(super) fn utility_recall_score(entry: &MemoryEntry, semantic_score: f32) -> f32 {
    let utility = entry.score.clamp(0.0, 1.0) as f32;
    let frequency = ((entry.access_count as f32 + 1.0_f32).ln() * 0.01_f32).min(0.04_f32);
    (semantic_score * (0.9_f32 + utility * 0.1_f32) + frequency).clamp(0.0_f32, 1.0_f32)
}

/// Derived support from the canonical provenance union; repeated refs add no support.
pub fn provenance_support_count(source_refs: &[String]) -> usize {
    source_refs.iter().collect::<HashSet<_>>().len()
}

pub(super) fn admission_material_difference(left: &str, right: &str) -> bool {
    fn signature(text: &str) -> (bool, BTreeMap<String, usize>) {
        let mut negated = false;
        let mut material = BTreeMap::new();
        for token in text.split(|ch: char| {
            !ch.is_alphanumeric()
                && !matches!(
                    ch,
                    '_' | ':' | '.' | '/' | '\\' | '-' | '\'' | '\u{2019}' | '+' | '%'
                )
        }) {
            let token = token.trim_matches(|ch| matches!(ch, ':' | '\'' | '\u{2019}'));
            let token = token.trim_end_matches('.');
            if !token.chars().any(char::is_alphanumeric) {
                continue;
            }
            let lower = token.to_lowercase();
            negated |= matches!(
                lower.as_str(),
                "not"
                    | "no"
                    | "never"
                    | "without"
                    | "cannot"
                    | "disable"
                    | "disabled"
                    | "disables"
                    | "disabling"
            ) || lower.ends_with("n't")
                || lower.ends_with("n\u{2019}t");
            let camel_case = token
                .chars()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|pair| pair[0].is_lowercase() && pair[1].is_uppercase());
            if token.chars().any(|ch| ch.is_numeric())
                || token.contains('_')
                || token.contains("::")
                || token.contains('.')
                || token.contains('/')
                || token.contains('\\')
                || camel_case
            {
                *material.entry(token.to_owned()).or_insert(0) += 1;
            }
        }
        (negated, material)
    }
    signature(left) != signature(right)
}

/// The answer to a put whose text was not stored, because the memory `id` says the same.
pub(crate) fn joined_answer(id: &str) -> serde_json::Value {
    serde_json::json!({
        "put": id,
        "joined": true,
        "note": format!("the text was not stored: it joined {id}, which keeps its own text"),
    })
}

pub(super) fn legacy_put_result(disposition: AdmissionDispositionV1) -> Result<String, String> {
    match disposition {
        AdmissionDispositionV1::Inserted { id } => Ok(id),
        AdmissionDispositionV1::NoOp { existing_id } => Ok(existing_id),
        AdmissionDispositionV1::UpdateMetadataOnly { existing_id } => Ok(existing_id),
        AdmissionDispositionV1::ConflictQuarantined {
            candidate_id,
            conflicts_with,
            similarity,
        } => Err(format!(
            "{ADMISSION_CONFLICT}{candidate_id} was not admitted as active truth — \
             near-identical to {conflicts_with} (similarity {similarity:.3}); the \
             candidate is preserved in quarantine for review, not silently discarded"
        )),
    }
}

/// CTX-010: subsystems permitted to originate a lifecycle review signal. A
/// closed set, so an unknown origin string is refused rather than recorded as
/// unattributed evidence.
/// CTX-010 delivery identity, derived from the signal itself rather than
/// supplied by the caller. Fields are length-prefixed before hashing so no
/// value's own bytes can be read as a field boundary (`reason="a|b"` with one
/// target must not collide with `reason="a"` and a `|b`-suffixed target).
///
/// Identity is deliberately (origin, memory target, scope target, reason,
/// observed time): those are exactly the facts that make one observation the
/// same observation. `recorded_at_ms` is excluded — it is when *we* wrote the
/// row, so including it would make every redelivery a fresh key and defeat
/// idempotency entirely.
pub fn derive_lifecycle_review_signal_key(
    origin: &str,
    memory_id: Option<&str>,
    scope_id: Option<&str>,
    reason: &str,
    observed_at_ms: i64,
) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(b"membrane.cortex.lifecycle-review-signal.v1");
    for field in [Some(origin), memory_id, scope_id, Some(reason)] {
        match field {
            Some(value) => {
                hasher.update(&[1u8]);
                hasher.update(&(value.len() as u64).to_le_bytes());
                hasher.update(value.as_bytes());
            }
            None => hasher.update(&[0u8]),
        }
    }
    hasher.update(&observed_at_ms.to_le_bytes());
    format!("ctx010.{}", hasher.finalize())
}

pub(super) fn derived_producer_kind(metadata: &MemoryRecordMetadata) -> Option<&'static str> {
    match (metadata.producer.as_str(), metadata.record_type.as_str()) {
        ("dream_memory", _) | (_, "consolidated_memory") => Some("consolidated"),
        _ => None,
    }
}

pub(super) fn classify_derivation(
    metadata: &MemoryRecordMetadata,
    lifecycle: &MemoryLifecycleInputV1,
) -> String {
    if let Some(parent) = lifecycle.supersedes.as_deref() {
        return serde_json::json!({ "kind": "supersession", "supersedes": parent }).to_string();
    }
    if let Some(kind) = derived_producer_kind(metadata) {
        return serde_json::json!({
            "kind": kind,
            "producer": metadata.producer,
            "recordType": metadata.record_type,
        })
        .to_string();
    }
    DERIVATION_ORIGINAL.to_owned()
}

pub(super) fn classify_sensitivity(quarantined: bool) -> &'static str {
    if quarantined {
        SENSITIVITY_RESTRICTED
    } else {
        SENSITIVITY_UNCLASSIFIED
    }
}

pub(super) fn finish_lexical_recall(
    mut ranked: Vec<(MemoryEntry, f32)>,
    limit: usize,
    extra_cause: Option<&str>,
) -> (Vec<(MemoryEntry, f32)>, CortexCompletenessV1) {
    let considered = ranked.len();
    ranked.truncate(limit);
    let dropped = considered.saturating_sub(ranked.len());
    let mut completeness = if dropped == 0 {
        CortexCompletenessV1::exact(considered, ranked.len(), 0)
    } else {
        CortexCompletenessV1 {
            schema_version: 1,
            state: CortexCompletenessState::LowerBound,
            causes: vec!["lexical_ceiling_truncated".to_owned()],
            considered_count: considered,
            returned_count: ranked.len(),
            dropped_count: dropped,
            counts_exact: false,
        }
    };
    if let Some(cause) = extra_cause {
        completeness.causes.insert(0, cause.to_owned());
    }
    (ranked, completeness)
}

pub(super) fn nonempty_bounded(value: &str, max_chars: usize) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.chars().take(max_chars).collect())
}

pub(super) fn registry_token(value: &str, fallback: &str) -> String {
    let token = value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '_' | '.' | ':')
            {
                character
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(80)
        .collect::<String>();
    if token.is_empty() {
        fallback.to_string()
    } else {
        token
    }
}

pub(super) fn opaque_token(value: &str, prefix: &str) -> String {
    let value = value.trim();
    let canonical_prefixes = [format!("{prefix}-"), format!("{prefix}.")];
    if canonical_prefixes.iter().any(|opaque_prefix| {
        value.strip_prefix(opaque_prefix).is_some_and(|digest| {
            matches!(digest.len(), 32 | 64)
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
    }) {
        value.to_string()
    } else {
        format!("{prefix}-{}", &content_hash(value)[..32])
    }
}

pub(crate) fn opaque_correlation_token(value: &str, prefix: &str) -> String {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let canonical_uuid = bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        });
    if canonical_uuid {
        return lower;
    }
    let opaque_prefix = format!("{prefix}-");
    if let Some(digest) = value.strip_prefix(&opaque_prefix) {
        if digest.len() == 32
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return value.to_string();
        }
    }
    format!("{prefix}-{}", &content_hash(value)[..32])
}

pub(super) fn stable_artifact_id(memory_id: &str) -> String {
    format!("memory.{}", &content_hash(memory_id)[..32])
}

pub(super) fn normalized_session(context: &MemoryEventContext) -> String {
    context
        .session_id
        .as_deref()
        .map(|value| opaque_correlation_token(value, "session"))
        .unwrap_or_else(|| {
            opaque_correlation_token(&format!("system-session:{}", context.surface), "session")
        })
}

pub(super) fn normalized_trace(context: &MemoryEventContext, seed: &str) -> String {
    context
        .trace_id
        .as_deref()
        .map(|value| opaque_correlation_token(value, "trace"))
        .unwrap_or_else(|| opaque_correlation_token(seed, "trace"))
}

pub(super) fn normalized_turn(context: &MemoryEventContext, trace_id: &str) -> String {
    context
        .turn_id
        .as_deref()
        .map(|value| opaque_correlation_token(value, "turn"))
        .unwrap_or_else(|| opaque_correlation_token(trace_id, "turn"))
}

pub(super) fn lifecycle_event(
    base: LifecycleBase<'_>,
    event_id: String,
    trace_id: &str,
    phase: &str,
    status: &str,
    reason_code: Option<&str>,
    links: Vec<ContextEventLink>,
) -> ContextEvent {
    let LifecycleBase {
        attribution,
        ts,
        context,
        metadata,
        operation,
        scope_id,
        memory_id,
        quantity,
    } = base;
    ContextEvent {
        schema_version: 1,
        event_id: event_id.clone(),
        ts: ts.to_string(),
        installation_id: attribution.installation_id.clone(),
        service_instance_id: attribution.service_instance_id.clone(),
        workspace_id: attribution.workspace_id.clone(),
        client: registry_token(&context.surface, "unknown"),
        client_version: None,
        producer: registry_token(&metadata.producer, "manual"),
        producer_version: None,
        session_id: normalized_session(context),
        turn_id: Some(normalized_turn(context, trace_id)),
        trace_id: trace_id.to_string(),
        span_id: opaque_correlation_token(&event_id, "span"),
        parent_span_id: None,
        artifact_family: registry_token(&metadata.artifact_family, "memory"),
        provider: "cortex".to_string(),
        provider_version: Some(crate::paths::HOST_BUILD.to_string()),
        release_generation: Some(crate::release_identity::release_generation()),
        phase: phase.to_string(),
        operation: operation.to_string(),
        status: status.to_string(),
        reason_code: reason_code.map(|value| registry_token(value, "unknown")),
        scope_id: scope_id.map(|value| opaque_token(value, "scope")),
        artifact_id: memory_id.map(stable_artifact_id),
        artifact_sha256: None,
        traffic_class: "production".to_string(),
        policy_version: None,
        policy_activation_sha256: None,
        cohort: None,
        task_class: None,
        source_generation: None,
        duration_ms: None,
        quantity: Some(quantity as i64),
        token_count: None,
        char_count: None,
        meta: None,
        measurements: Vec::new(),
        links,
    }
}

pub(super) fn terminal_lifecycle_events(
    base: LifecycleBase<'_>,
    base_id: &str,
    stage: ExternalLifecycleStage,
    terminal_status: &str,
    reason_code: Option<&str>,
) -> Vec<ContextEvent> {
    let LifecycleBase {
        attribution,
        ts,
        context,
        metadata,
        operation,
        scope_id,
        memory_id,
        quantity,
    } = base;
    let trace_id = normalized_trace(context, base_id);
    let mut events = Vec::new();
    if matches!(operation, "write" | "update" | "delete") {
        events.push(lifecycle_event(
            LifecycleBase {
                attribution,
                ts,
                context,
                metadata,
                operation,
                scope_id,
                memory_id,
                quantity,
            },
            format!("{base_id}.write.requested"),
            &trace_id,
            "write.requested",
            "expected",
            None,
            Vec::new(),
        ));
    }
    let mut pair = |phase: &str, terminal_phase: &str, status: &str, reason: Option<&str>| {
        let start_id = format!("{base_id}.{phase}");
        events.push(lifecycle_event(
            LifecycleBase {
                attribution,
                ts,
                context,
                metadata,
                operation,
                scope_id,
                memory_id,
                quantity,
            },
            start_id.clone(),
            &trace_id,
            phase,
            "started",
            None,
            Vec::new(),
        ));
        events.push(lifecycle_event(
            LifecycleBase {
                attribution,
                ts,
                context,
                metadata,
                operation,
                scope_id,
                memory_id,
                quantity,
            },
            format!("{base_id}.{terminal_phase}"),
            &trace_id,
            terminal_phase,
            status,
            reason,
            vec![ContextEventLink {
                relation: "terminal_of".to_string(),
                target_event_id: start_id,
            }],
        ));
    };

    match operation {
        "read" => pair(
            "provider.started",
            "provider.terminal",
            terminal_status,
            reason_code,
        ),
        "write" | "update" | "delete" => {
            let validation_status = if stage == ExternalLifecycleStage::Validation {
                terminal_status
            } else {
                "success"
            };
            let validation_reason = (stage == ExternalLifecycleStage::Validation)
                .then_some(reason_code)
                .flatten();
            pair(
                "validation.started",
                "validation.terminal",
                validation_status,
                validation_reason,
            );
            if stage == ExternalLifecycleStage::Validation {
                return events;
            }
            if operation != "delete" && terminal_status != "skipped" {
                let embedding_status = if stage == ExternalLifecycleStage::Embedding {
                    terminal_status
                } else {
                    "success"
                };
                let embedding_reason = (stage == ExternalLifecycleStage::Embedding)
                    .then_some(reason_code)
                    .flatten();
                pair(
                    "embedding.started",
                    "embedding.terminal",
                    embedding_status,
                    embedding_reason,
                );
                if stage == ExternalLifecycleStage::Embedding {
                    return events;
                }
            }
            pair(
                "commit.started",
                "commit.terminal",
                terminal_status,
                reason_code,
            );
        }
        _ => {}
    }
    events
}

pub(super) fn operation_shape(
    event_kind: &str,
) -> (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
) {
    match event_kind {
        "put" => ("commit.terminal", "write", "success", None),
        "update" => ("commit.terminal", "update", "success", None),
        "delete" => ("commit.terminal", "delete", "success", None),
        "get" => ("candidate.retrieved", "read", "success", None),
        "inject" => ("block.delivered", "read", "success", None),
        "curate_consolidate" => ("transform.terminal", "transform", "success", None),
        "curate_prune" => ("transform.terminal", "delete", "success", None),
        "curate_quarantine" => ("transform.terminal", "transform", "success", None),
        "quarantine_restore" => ("transform.terminal", "transform", "success", None),
        "outcome_success" => ("turn.outcome", "evaluate", "success", None),
        "outcome_failure" => ("turn.outcome", "evaluate", "failed", Some("task_failed")),
        _ => (
            "commit.terminal",
            "evaluate",
            "unknown",
            Some("unmapped_operation"),
        ),
    }
}

pub(super) fn metadata_for_on(
    conn: &rusqlite::Connection,
    memory_id: &str,
) -> rusqlite::Result<MemoryRecordMetadata> {
    let current = conn
        .query_row(
            "SELECT artifact_family, producer, record_type FROM memories WHERE id=?1",
            rusqlite::params![memory_id],
            |row| {
                Ok(MemoryRecordMetadata {
                    artifact_family: row.get(0)?,
                    producer: row.get(1)?,
                    record_type: row.get(2)?,
                })
            },
        )
        .optional()?;
    if let Some(current) = current {
        return Ok(current);
    }
    Ok(MemoryRecordMetadata::default())
}

pub(super) fn log_memory_event(
    attribution: &OperationAttribution,
    conn: &rusqlite::Connection,
    event: MemoryEvent<'_>,
) -> rusqlite::Result<()> {
    log_memory_event_with_meta(attribution, conn, event, None)
}

pub(super) fn log_memory_event_with_meta(
    attribution: &OperationAttribution,
    conn: &rusqlite::Connection,
    event: MemoryEvent<'_>,
    meta: Option<serde_json::Value>,
) -> rusqlite::Result<()> {
    let MemoryEvent {
        kind: event_kind,
        memory_id,
        scope_id,
        context,
        quantity,
        metadata,
    } = event;
    let ts = crate::time::now_iso();
    let session_id = normalized_session(context);
    let trace_id = normalized_trace(context, &format!("legacy-{event_kind}-{ts}"));
    let turn_id = normalized_turn(context, &trace_id);
    let mut lifecycle_context = context.clone();
    lifecycle_context.session_id = Some(session_id.clone());
    lifecycle_context.trace_id = Some(trace_id.clone());
    let meta_json = meta
        .map(|value| value.to_string())
        .unwrap_or_else(|| "{}".to_string());
    conn.execute(
        "INSERT INTO memory_event_log
         (ts, event_kind, memory_id, surface, session_id, trace_id, scope_id, quantity, meta)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        rusqlite::params![
            ts,
            event_kind,
            memory_id,
            context.surface,
            session_id,
            trace_id,
            scope_id,
            quantity as i64,
            meta_json,
        ],
    )?;
    let legacy_rowid = conn.last_insert_rowid();
    let event_id = format!(
        "memory-event.{}.{}",
        attribution.installation_id, legacy_rowid
    );
    let client = registry_token(&context.surface, "unknown");
    let artifact_id = memory_id.map(stable_artifact_id);
    conn.execute(
        "UPDATE memory_event_log
         SET event_uid=?1, installation_id=?2, client=?3, turn_id=?4,
             artifact_id=?5, identity_status='observed'
         WHERE event_id=?6",
        rusqlite::params![
            event_id,
            attribution.installation_id,
            client,
            turn_id,
            artifact_id,
            legacy_rowid,
        ],
    )?;
    if let (Some(memory_id), Some(artifact_id)) = (memory_id, artifact_id.as_deref()) {
        conn.execute(
            "INSERT OR IGNORE INTO memory_identity
             (memory_id, artifact_id, origin_event_uid, installation_id, client,
              session_id, turn_id, trace_id, identity_status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'observed', ?9)",
            rusqlite::params![
                memory_id,
                artifact_id,
                event_id,
                attribution.installation_id,
                client,
                session_id,
                turn_id,
                trace_id,
                ts,
            ],
        )?;
    }
    let metadata = match (metadata, memory_id) {
        (Some(metadata), _) => metadata.clone(),
        (None, Some(memory_id)) => metadata_for_on(conn, memory_id)?,
        (None, None) => MemoryRecordMetadata::default(),
    };
    let events = match event_kind {
        "put" | "update" => terminal_lifecycle_events(
            LifecycleBase {
                attribution,
                ts: &ts,
                context: &lifecycle_context,
                metadata: &metadata,
                operation: if event_kind == "update" {
                    "update"
                } else {
                    "write"
                },
                scope_id,
                memory_id,
                quantity,
            },
            &event_id,
            ExternalLifecycleStage::Commit,
            "success",
            None,
        ),
        "delete" => terminal_lifecycle_events(
            LifecycleBase {
                attribution,
                ts: &ts,
                context: &lifecycle_context,
                metadata: &metadata,
                operation: "delete",
                scope_id,
                memory_id,
                quantity,
            },
            &event_id,
            ExternalLifecycleStage::Commit,
            "success",
            None,
        ),
        "get" => {
            let mut events = terminal_lifecycle_events(
                LifecycleBase {
                    attribution,
                    ts: &ts,
                    context: &lifecycle_context,
                    metadata: &metadata,
                    operation: "read",
                    scope_id,
                    memory_id,
                    quantity,
                },
                &event_id,
                ExternalLifecycleStage::Provider,
                "success",
                None,
            );
            events.insert(
                1,
                lifecycle_event(
                    LifecycleBase {
                        attribution,
                        ts: &ts,
                        context: &lifecycle_context,
                        metadata: &metadata,
                        operation: "read",
                        scope_id,
                        memory_id,
                        quantity,
                    },
                    format!("{event_id}.candidate.retrieved"),
                    &trace_id,
                    "candidate.retrieved",
                    "success",
                    None,
                    Vec::new(),
                ),
            );
            events
        }
        _ => {
            let (phase, operation, status, reason_code) = operation_shape(event_kind);
            vec![lifecycle_event(
                LifecycleBase {
                    attribution,
                    ts: &ts,
                    context: &lifecycle_context,
                    metadata: &metadata,
                    operation,
                    scope_id,
                    memory_id,
                    quantity,
                },
                event_id,
                &trace_id,
                phase,
                status,
                reason_code,
                Vec::new(),
            )]
        }
    };
    append_context_events_on(conn, &ContextEventBatch { events })
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    Ok(())
}

pub(super) fn default_embedder() -> (Arc<dyn Embedder>, Option<String>, bool) {
    let issue = "the search model is not loaded (recall is lexical and graph-only)".to_owned();
    (Arc::new(HashEmbedder::new()), Some(issue), true)
}

pub(super) fn embedding_to_quantized_blob(v: &[f32]) -> Vec<u8> {
    rightkit_memory_core::QuantizedVector::quantize(v).to_bytes()
}

pub(super) fn quantized_blob_to_embedding(b: &[u8]) -> Option<Vec<f32>> {
    rightkit_memory_core::QuantizedVector::from_bytes(b).map(|q| q.dequantize())
}

pub(super) fn validate_embedding(
    vector: Vec<f32>,
    expected_dim: usize,
) -> Result<Vec<f32>, String> {
    if vector.len() != expected_dim {
        return Err(format!(
            "invalid embedding dimension: expected {expected_dim}, got {}",
            vector.len()
        ));
    }
    if !vector.iter().all(|value| value.is_finite()) {
        return Err("invalid embedding contains non-finite values".into());
    }
    if vector.iter().all(|value| *value == 0.0) {
        return Err("invalid embedding is a zero vector".into());
    }
    Ok(vector)
}

pub(super) fn skill_frontmatter_description(body: &str) -> String {
    if !body.trim_start().starts_with("---") {
        return String::new();
    }
    let mut parts = body.splitn(3, "---");
    let (_, Some(fm), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
        return String::new();
    };
    let lines: Vec<&str> = fm.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let stripped = line.trim();
        if !stripped.to_lowercase().starts_with("description:") {
            continue;
        }
        let value = stripped
            .split_once(':')
            .map(|pair| pair.1)
            .unwrap_or("")
            .trim();
        if matches!(value, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
            let mut collected = Vec::new();
            for cont in &lines[i + 1..] {
                if !cont.trim().is_empty() && !cont.starts_with(' ') && !cont.starts_with('\t') {
                    break;
                }
                let t = cont.trim();
                if !t.is_empty() {
                    collected.push(t);
                }
            }
            return collected.join(" ");
        }
        return value.trim_matches('"').trim_matches('\'').to_string();
    }
    String::new()
}

pub(crate) fn restore_skill_privacy_placeholders(
    body: &str,
    privacy_values: &BTreeMap<String, String>,
) -> (String, usize, usize) {
    const PREFIX: &str = "{{membrane-private:";
    const SUFFIX: &str = "}}";
    let mut output = String::with_capacity(body.len());
    let mut remainder = body;
    let mut restored = 0usize;
    let mut unresolved = 0usize;
    while let Some(start) = remainder.find(PREFIX) {
        output.push_str(&remainder[..start]);
        let candidate = &remainder[start + PREFIX.len()..];
        let Some(end) = candidate.find(SUFFIX) else {
            output.push_str(&remainder[start..]);
            remainder = "";
            break;
        };
        let key = &candidate[..end];
        if valid_privacy_key(key) {
            if let Some(value) = privacy_values.get(key) {
                output.push_str(value);
                restored += 1;
            } else {
                output.push_str(PREFIX);
                output.push_str(key);
                output.push_str(SUFFIX);
                unresolved += 1;
            }
        } else {
            output.push_str(PREFIX);
            output.push_str(key);
            output.push_str(SUFFIX);
            unresolved += 1;
        }
        remainder = &candidate[end + SUFFIX.len()..];
    }
    output.push_str(remainder);
    (output, restored, unresolved)
}

pub(super) fn valid_privacy_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

pub(super) fn diagnostic_node(id: &str) -> MemoryNode {
    MemoryNode {
        id: id.to_string(),
        content: String::new(),
        created_at: String::new(),
        valid_from: String::new(),
        valid_to: None,
    }
}

pub(super) fn skill_library_segment_ok(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 128
        && !segment.starts_with('.')
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub fn read_skill_library(library_root: &Path) -> Result<SkillLibraryEntries, String> {
    let manifest_path = library_root.join("library").join("manifest.json");
    let bytes = std::fs::read(&manifest_path).map_err(|error| {
        format!(
            "skill library manifest {}: {error}",
            manifest_path.display()
        )
    })?;
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "skill library manifest {}: {error}",
            manifest_path.display()
        )
    })?;
    if manifest["schema"].as_u64() != Some(1)
        || manifest["package"]["kind"].as_str() != Some("skill-library")
    {
        return Err(format!(
            "skill library manifest {}: not a schema 1 skill-library manifest",
            manifest_path.display()
        ));
    }
    let version = manifest["package"]["version"]
        .as_str()
        .filter(|version| skill_library_segment_ok(&version.replace('.', "-")))
        .ok_or_else(|| "skill library manifest: no package version".to_owned())?
        .to_owned();
    let mut skills = Vec::new();
    for skill in manifest["skills"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let text = |key: &str| skill[key].as_str().unwrap_or_default().to_owned();
        let (id, path) = (text("id"), text("path"));
        let mut segments = path.split('/');
        let path_ok = segments.next() == Some("library")
            && segments.clone().count() == 2
            && segments.all(skill_library_segment_ok);
        let skill_md_sha256 = skill["files"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .find(|file| file["path"].as_str() == Some("SKILL.md"))
            .and_then(|file| file["sha256"].as_str())
            .unwrap_or_default()
            .to_owned();
        if !skill_library_segment_ok(&id) || !path_ok || skill_md_sha256.len() != 64 {
            return Err(format!("skill library manifest: entry {id:?} is not valid"));
        }
        skills.push(SkillLibraryEntry {
            id,
            version: text("version"),
            digest: text("digest"),
            path,
            description: text("description"),
            skill_md_sha256,
        });
    }
    Ok(SkillLibraryEntries {
        version,
        manifest_sha256: sha256_bytes(&bytes),
        skills,
    })
}

pub(super) fn content_hash(content: &str) -> String {
    let mut h = Sha256Hasher::new();
    h.update(content.as_bytes());
    h.finalize()
}

pub(super) fn identified_vector_path(conn: &rusqlite::Connection) -> Option<PathBuf> {
    let main = conn.path().map(PathBuf::from)?;
    if main.as_os_str().is_empty()
        || rightkit_memory_store::db::key_provider_installed()
        || rightkit_memory_store::db::store_is_sealed(&main)
    {
        return None;
    }
    let mut name = main.file_name()?.to_os_string();
    name.push(IDENTIFIED_VECTOR_FILE_SUFFIX);
    Some(main.with_file_name(name))
}

pub(super) fn put_identified_vector(
    conn: &rusqlite::Connection,
    record_id: &str,
    scope: &str,
    revision: &str,
    content: &str,
    pipeline_id: &str,
    vector: &[f32],
) -> Result<(), String> {
    let Some(path) = identified_vector_path(conn) else {
        return Ok(());
    };
    let mut store = rightkit_embed::VectorStore::open(&path, vector.len())
        .map_err(|error| format!("identified vector store {}: {error}", path.display()))?;
    store
        .put_identified(
            record_id,
            revision,
            &rightkit_embed::VectorIdentity {
                scope: scope.to_owned(),
                content_hash: content_hash(content),
                pipeline_id: pipeline_id.to_owned(),
                stored_form: IDENTIFIED_VECTOR_FORM.to_owned(),
            },
            vector,
            &rightkit_embed::ExecutionIdentity {
                backend: pipeline_id.to_owned(),
                binary: crate::paths::HOST_COMPONENT.to_owned(),
                accelerator: String::new(),
                parity: None,
            },
        )
        .map(|_| ())
        .map_err(|error| format!("identified vector write for {record_id}: {error}"))
}

pub(crate) fn purge_identified_vector(
    conn: &rusqlite::Connection,
    record_id: &str,
) -> Result<(), String> {
    let Some(path) = identified_vector_path(conn) else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let scopes: Vec<String> = {
        let mut statement = conn
            .prepare("SELECT scope_id FROM memories WHERE id = ?1")
            .map_err(|error| format!("identified vector purge lookup for {record_id}: {error}"))?;
        let rows = statement
            .query_map(rusqlite::params![record_id], |row| row.get::<_, String>(0))
            .map_err(|error| format!("identified vector purge lookup for {record_id}: {error}"))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| format!("identified vector purge lookup for {record_id}: {error}"))?
    };
    if scopes.is_empty() {
        return Ok(());
    }
    let mut store = rightkit_embed::VectorStore::open(&path, rightkit_embed::DEFAULT_VECTOR_DIM)
        .map_err(|error| format!("identified vector store {}: {error}", path.display()))?;
    for scope in scopes {
        store
            .purge_record(&scope, record_id)
            .map_err(|error| format!("identified vector purge for {record_id}: {error}"))?;
    }
    Ok(())
}

pub(super) fn purge_all_identified_vectors(conn: &rusqlite::Connection) -> Result<(), String> {
    let Some(path) = identified_vector_path(conn) else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let pairs: Vec<(String, String)> = {
        let mut statement = conn
            .prepare("SELECT scope_id, id FROM memories")
            .map_err(|error| format!("identified vector purge listing: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| format!("identified vector purge listing: {error}"))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| format!("identified vector purge listing: {error}"))?
    };
    let mut store = rightkit_embed::VectorStore::open(&path, rightkit_embed::DEFAULT_VECTOR_DIM)
        .map_err(|error| format!("identified vector store {}: {error}", path.display()))?;
    for (scope, id) in pairs {
        store
            .purge_record(&scope, &id)
            .map_err(|error| format!("identified vector purge for {id}: {error}"))?;
    }
    Ok(())
}

pub(super) fn valid_opaque_id(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.is_ascii()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
        && value.as_bytes()[0].is_ascii_alphanumeric()
}

pub(super) fn valid_registry_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._:-".contains(&byte)
        })
        && (value.as_bytes()[0].is_ascii_lowercase() || value.as_bytes()[0].is_ascii_digit())
}

pub(super) fn memory_batch_request_hash(
    request: &MemoryBatchRequest,
) -> Result<String, MemoryBatchError> {
    let encoded = serde_json::to_vec(request)
        .map_err(|_| MemoryBatchError::Invalid("request is not canonical JSON".into()))?;
    Ok(sha256_bytes(&encoded))
}

pub(super) fn memory_batch_item_hash(item: &MemoryBatchItem) -> Result<String, MemoryBatchError> {
    let encoded = serde_json::to_vec(item)
        .map_err(|_| MemoryBatchError::Invalid("item is not canonical JSON".into()))?;
    Ok(sha256_bytes(&encoded))
}

pub(super) fn memory_batch_tier(value: &str) -> Result<MemoryTier, MemoryBatchError> {
    match value {
        "Working" => Ok(MemoryTier::Working),
        "Episodic" => Ok(MemoryTier::Episodic),
        "Semantic" => Ok(MemoryTier::Semantic),
        _ => Err(MemoryBatchError::Invalid("tier is not registered".into())),
    }
}

pub(super) fn claims_reserved_adapt_authority(item: &MemoryBatchItem) -> bool {
    item.artifact_family == "adapt"
        || item.producer == "adapt_native"
        || item.record_type == "taste_preference"
        || item.client == "membrane_adapt"
        || (item.lifecycle.authority.as_deref() == Some("A2")
            && item.lifecycle.influence_class.as_deref() == Some("behavioral_directive"))
}

pub(super) fn taste_authority(tier: rightkit_adapt::authority::PrecedenceTier) -> &'static str {
    match tier {
        rightkit_adapt::authority::PrecedenceTier::CurrentExplicitUserInstruction
        | rightkit_adapt::authority::PrecedenceTier::SafetyOrganizationPolicy
        | rightkit_adapt::authority::PrecedenceTier::ExplicitRepositoryPolicy => "A1",
        rightkit_adapt::authority::PrecedenceTier::ExplicitScopedUserPreference
        | rightkit_adapt::authority::PrecedenceTier::ExplicitGlobalUserPreference => "A2",
        rightkit_adapt::authority::PrecedenceTier::InferredScopedUserPreference
        | rightkit_adapt::authority::PrecedenceTier::InferredGlobalUserPreference => "A3",
        rightkit_adapt::authority::PrecedenceTier::TrustedImportedPreference => "A4",
        rightkit_adapt::authority::PrecedenceTier::ProvisionalCandidate => "A5",
    }
}

pub(super) fn taste_influence(influence: rightkit_adapt::record::InfluenceClass) -> &'static str {
    match influence {
        rightkit_adapt::record::InfluenceClass::BehavioralDirective => "behavioral_directive",
        rightkit_adapt::record::InfluenceClass::Provisional => "provisional",
        rightkit_adapt::record::InfluenceClass::ReferenceOnly => "reference",
    }
}

pub(super) fn dream_snapshot_digest(mut rows: Vec<DreamSnapshotRow>) -> String {
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hash = Sha256Hasher::new();
    let mut field = |bytes: &[u8]| {
        hash.update(&bytes.len().to_le_bytes());
        hash.update(bytes);
    };
    for (id, tier, content, keywords, score_bits, created_at, access_count, scope_id) in rows {
        field(id.as_bytes());
        field(tier.as_bytes());
        field(content.as_bytes());
        field(keywords.as_bytes());
        field(&score_bits.to_le_bytes());
        field(created_at.as_bytes());
        field(&access_count.to_le_bytes());
        field(scope_id.as_bytes());
    }
    hash.finalize()
}

pub(super) fn dream_registry_digest(entries: &[MemoryEntry]) -> Result<String, String> {
    let rows = entries
        .iter()
        .map(|entry| {
            Ok((
                entry.id.clone(),
                serde_json::to_string(&entry.tier)
                    .map_err(|error| format!("serialize dream tier: {error}"))?,
                entry.content.clone(),
                serde_json::to_string(&entry.keywords)
                    .map_err(|error| format!("serialize dream keywords: {error}"))?,
                entry.score.to_bits(),
                entry.created_at.clone(),
                i64::from(entry.access_count),
                entry.scope_id.clone(),
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(dream_snapshot_digest(rows))
}

pub(super) fn dream_database_digest(
    connection: &rusqlite::Connection,
    eligible_ids: &HashSet<String>,
) -> Result<String, String> {
    let mut statement = connection
        .prepare(
            "SELECT id, tier, content, keywords, score, created_at, access_count, scope_id
             FROM memories ORDER BY id",
        )
        .map_err(|error| format!("prepare dream corpus snapshot: {error}"))?;
    let rows = statement
        .query_map([], |row| {
            let score = row.get::<_, f64>(4)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                score.to_bits(),
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, String>(7)?,
            ))
        })
        .and_then(|mapped| mapped.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(|error| format!("read dream corpus snapshot: {error}"))?;
    Ok(dream_snapshot_digest(
        rows.into_iter()
            .filter(|row| eligible_ids.contains(&row.0))
            .collect(),
    ))
}

pub(super) fn recall_eligible_ids_on(
    connection: &rusqlite::Connection,
    as_of_ms: i64,
    include_expired: bool,
) -> rusqlite::Result<HashSet<String>> {
    let expiry_clause = if include_expired {
        ""
    } else {
        " AND (effective_from_ms IS NULL OR effective_from_ms <= ?1) AND (effective_until_ms IS NULL OR ?1 < effective_until_ms) AND (expires_at_ms IS NULL OR ?1 < expires_at_ms)"
    };
    let query = format!(
        "SELECT id FROM memories WHERE NOT EXISTS (SELECT 1 FROM cortex_recall_suppression_v1 s WHERE s.memory_id=memories.id AND s.suppressed=1) AND authority IN ('A1','A2','A3','A4','A5') AND ((lifecycle_state='active' AND superseded_by IS NULL) OR (lifecycle_state='superseded' AND superseded_by IS NOT NULL AND effective_until_ms IS NOT NULL AND ?1 < effective_until_ms)){expiry_clause}"
    );
    connection
        .prepare(&query)?
        .query_map(rusqlite::params![as_of_ms], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()
}

pub(super) fn recall_eligible_ids_among(
    connection: &rusqlite::Connection,
    as_of_ms: i64,
    include_expired: bool,
    candidate_ids: &[String],
) -> rusqlite::Result<HashSet<String>> {
    lifecycle_visible_ids_among(
        connection,
        as_of_ms,
        include_expired,
        candidate_ids,
        "AND authority IN ('A1','A2','A3','A4','A5')",
    )
}

pub(super) fn lifecycle_visible_ids_among(
    connection: &rusqlite::Connection,
    as_of_ms: i64,
    include_expired: bool,
    candidate_ids: &[String],
    authority_clause: &str,
) -> rusqlite::Result<HashSet<String>> {
    if candidate_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let expiry_clause = if include_expired {
        ""
    } else {
        " AND (effective_from_ms IS NULL OR effective_from_ms <= ?1) AND (effective_until_ms IS NULL OR ?1 < effective_until_ms) AND (expires_at_ms IS NULL OR ?1 < expires_at_ms)"
    };
    let mut eligible = HashSet::with_capacity(candidate_ids.len());
    for chunk in candidate_ids.chunks(RECALL_ELIGIBILITY_ID_CHUNK) {
        let placeholders = (0..chunk.len())
            .map(|i| format!("?{}", i + 2))
            .collect::<Vec<_>>()
            .join(",");
        let query = format!(
            "SELECT id FROM memories WHERE id IN ({placeholders}) AND NOT EXISTS (SELECT 1 FROM cortex_recall_suppression_v1 s WHERE s.memory_id=memories.id AND s.suppressed=1) {authority_clause} AND ((lifecycle_state='active' AND superseded_by IS NULL) OR (lifecycle_state='superseded' AND superseded_by IS NOT NULL AND effective_until_ms IS NOT NULL AND ?1 < effective_until_ms)){expiry_clause}"
        );
        let mut statement = connection.prepare(&query)?;
        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
        params.push(&as_of_ms);
        for id in chunk {
            params.push(id);
        }
        let rows = statement.query_map(params.as_slice(), |row| row.get::<_, String>(0))?;
        for row in rows {
            eligible.insert(row?);
        }
    }
    Ok(eligible)
}

pub(super) fn expired_curation_ids_on(
    connection: &rusqlite::Connection,
    as_of_ms: i64,
) -> rusqlite::Result<HashSet<String>> {
    connection
        .prepare(
            "SELECT id FROM memories
             WHERE authority IN ('A1','A2','A3','A4','A5')
               AND lifecycle_state='active' AND superseded_by IS NULL
               AND ((effective_until_ms IS NOT NULL AND effective_until_ms <= ?1)
                 OR (expires_at_ms IS NOT NULL AND expires_at_ms <= ?1))",
        )?
        .query_map(rusqlite::params![as_of_ms], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()
}

pub(super) fn db_path(db: &MemDb) -> Option<PathBuf> {
    db.lock()
        .query_row("PRAGMA database_list", [], |row| row.get::<_, String>(2))
        .ok()
        .and_then(|path| {
            let trimmed = path.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            }
        })
}

pub(crate) fn workspace_root_for_store(db_path: Option<&Path>) -> Option<PathBuf> {
    let db_path = db_path?;
    db_path
        .ancestors()
        .find(|ancestor| ancestor.file_name().is_some_and(|name| name == "tools"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

pub fn operation_attribution_for_store(
    db_path: Option<&Path>,
) -> Result<OperationAttribution, String> {
    let Some(workspace_root) = workspace_root_for_store(db_path) else {
        let installation_id = rightkit_logs::identity::random_uuid();
        let service_instance_id = rightkit_logs::identity::random_uuid();
        return OperationAttribution::new(
            &installation_id,
            &service_instance_id,
            &format!("ws.{}", &content_hash("workspace.unknown")[..32]),
        )
        .map_err(|error| error.to_string());
    };
    let paths = crate::installation_identity::InstallationPaths::for_workspace(&workspace_root);
    let identity = crate::installation_identity::load_or_create_installation(&paths.identity)
        .map_err(|error| format!("load operation installation identity: {error}"))?;
    let service_instance_id = crate::service::resident_service_id()
        .map(str::to_owned)
        .or_else(|| crate::paths::host_env("SERVICE_INSTANCE_ID").ok())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(rightkit_logs::identity::random_uuid);
    let workspace_seed = crate::paths::host_env("WORKSPACE_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            workspace_root
                .file_name()
                .map(|value| value.to_string_lossy().to_ascii_lowercase())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "unknown".to_string())
        });
    OperationAttribution::new(
        &identity.installation_id,
        &service_instance_id,
        &format!("ws.{}", &content_hash(&workspace_seed)[..32]),
    )
    .map_err(|error| error.to_string())
}

impl MemoryStore {
    /// Backed by an ephemeral in-memory database (tests / no home dir).
    pub fn new() -> Self {
        Self::open(MemDb::open_in_memory())
    }

    /// Load persisted entries from `db` and write through to it.
    pub fn open(db: MemDb) -> Self {
        Self::try_open(db).unwrap_or_else(|e| panic!("memory registry load failed: {e}"))
    }

    pub fn try_open(db: MemDb) -> Result<Self, String> {
        let attribution = operation_attribution_for_store(db_path(&db).as_deref())?;
        Self::try_open_with_operation_attribution_mode(db, attribution, true, None)
    }

    pub fn try_open_with_embedder(db: MemDb, embedder: Arc<dyn Embedder>) -> Result<Self, String> {
        let attribution = operation_attribution_for_store(db_path(&db).as_deref())?;
        Self::try_open_with_operation_attribution_mode(db, attribution, true, Some(embedder))
    }

    pub fn try_open_lexical(db: MemDb) -> Result<Self, String> {
        let attribution = operation_attribution_for_store(db_path(&db).as_deref())?;
        Self::try_open_with_operation_attribution_mode(db, attribution, false, None)
    }

    pub fn open_with_operation_attribution(db: MemDb, attribution: OperationAttribution) -> Self {
        Self::try_open_with_operation_attribution(db, attribution)
            .unwrap_or_else(|error| panic!("memory registry load failed: {error}"))
    }

    pub fn try_open_with_operation_attribution(
        db: MemDb,
        attribution: OperationAttribution,
    ) -> Result<Self, String> {
        Self::try_open_with_operation_attribution_mode(db, attribution, true, None)
    }

    pub(super) fn try_open_with_operation_attribution_mode(
        db: MemDb,
        attribution: OperationAttribution,
        initialize_embedder: bool,
        supplied_embedder: Option<Arc<dyn Embedder>>,
    ) -> Result<Self, String> {
        let initialization_started = std::time::Instant::now();
        let schema_started = std::time::Instant::now();
        if initialize_embedder {
            crate::cortex_lifecycle::ensure_memory_schema(&db.lock())
                .map_err(|error| format!("Cortex lifecycle schema: {error}"))?;
        } else {
            let conn = db.lock();
            let version = rightkit_db::user_version(&conn)
                .map_err(|error| format!("Cortex schema version unreadable: {error}"))?;
            if version != rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION {
                return Err(format!(
                    "Cortex schema version {version} is not readable by lexical owner (expected {})",
                    rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION
                ));
            }
            conn.query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='memories'",
                [],
                |_| Ok(()),
            )
            .map_err(|error| format!("Cortex memories table unavailable: {error}"))?;
        }
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "cortex_store_initialization",
            "stage": "schema",
            "elapsedMs": schema_started.elapsed().as_millis() as u64,
        }));
        let mut registry = if initialize_embedder {
            MemoryRegistry::new_indexed()
        } else {
            MemoryRegistry::new()
        };
        let db_path = db_path(&db);
        let embedder_started = std::time::Instant::now();
        let (embedder, embedder_issue, writes_enabled) = if initialize_embedder {
            if let Some(embedder) = supplied_embedder {
                (embedder, None, true)
            } else {
                default_embedder()
            }
        } else {
            (
                Arc::new(HashEmbedder::new()) as Arc<dyn Embedder>,
                Some("foreground lexical owner: embedding backend not initialized".to_owned()),
                false,
            )
        };
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "cortex_store_initialization",
            "stage": "embedder",
            "elapsedMs": embedder_started.elapsed().as_millis() as u64,
            "requested": initialize_embedder,
        }));
        let hydration_started = std::time::Instant::now();
        {
            let conn = db.lock();
            type HydrationRow = (
                String,
                String,
                String,
                String,
                f64,
                String,
                i64,
                Option<Vec<u8>>,
                String,
                Option<String>,
            );
            let rows: Vec<HydrationRow> = conn
                .prepare(
                    "SELECT id, tier, content, keywords, score, created_at, access_count, embedding_q, scope_id, embed_model \
                     FROM memories",
                )
                .and_then(|mut stmt| {
                    stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, f64>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, i64>(6)?,
                            r.get::<_, Option<Vec<u8>>>(7)?,
                            r.get::<_, String>(8)?,
                            r.get::<_, Option<String>>(9)?,
                        ))
                    })
                    .and_then(|rows| rows.collect())
                })
                .map_err(|e| format!("registry row load failed: {e}"))?;
            let row_count = rows.len();
            let current_model = initialize_embedder.then(|| embedder.model_id());
            let mut foreign_model_rows = 0usize;
            for (
                id,
                tier,
                content,
                keywords,
                score,
                created_at,
                access_count,
                embedding_q,
                scope_id,
                embed_model,
            ) in rows
            {
                let foreign = matches!(
                    (current_model, embed_model.as_deref()),
                    (Some(current), Some(stored)) if stored != current
                );
                foreign_model_rows += usize::from(foreign);
                let embedding = match embedding_q {
                    Some(blob) => Some(quantized_blob_to_embedding(&blob).ok_or_else(|| {
                        format!("registry row {id:?} has invalid quantized embedding")
                    })?),
                    None => None,
                };
                let tier = serde_json::from_str(&tier)
                    .map_err(|e| format!("registry row {id:?} has invalid tier: {e}"))?;
                let keywords = serde_json::from_str(&keywords)
                    .map_err(|e| format!("registry row {id:?} has invalid keywords: {e}"))?;
                if access_count < 0 {
                    return Err(format!("registry row {id:?} has negative access_count"));
                }
                registry.insert(MemoryEntry {
                    id,
                    tier,
                    content,
                    keywords,
                    score,
                    created_at,
                    access_count: access_count as u32,
                    embedding: embedding.filter(|_| !foreign),
                    scope_id,
                });
            }
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "cortex_store_initialization",
                "stage": "hydration",
                "elapsedMs": hydration_started.elapsed().as_millis() as u64,
                "rowCount": row_count,
                "foreignModelRows": foreign_model_rows,
            }));
        }
        let store = Self {
            registry: Arc::new(RwLock::new(registry)),
            db,
            db_path,
            embedder,
            query_embedding_cache: Arc::new(Mutex::new(QueryEmbeddingCache::default())),
            routing_policy: Arc::new(Mutex::new(RoutingPolicy::new())),
            effectiveness_history: Arc::new(Mutex::new(Vec::new())),
            pending_injections: Arc::new(Mutex::new(Vec::new())),
            last_route: Arc::new(Mutex::new(None)),
            last_recall_status: Arc::new(Mutex::new(None)),
            last_recall_lexical_mode: Arc::new(Mutex::new(None)),
            dream_status: Arc::new(Mutex::new(DreamStatus {
                agent_id: "dream-memory".into(),
                status: "idle".into(),
                model: DreamAgentPolicy::restricted().model,
                shell_allowed: false,
                read_count: 0,
                consolidated_count: 0,
                pruned_count: 0,
                quarantined_count: 0,
                duplicate_quarantined_count: 0,
            })),
            embedder_issue,
            writes_enabled,
            last_persist_error: Arc::new(Mutex::new(None)),
            operation_attribution: attribution,
        };
        if initialize_embedder && store.embedder.model_id() != "hash-256" {
            let embedder = store.embedder.clone();
            std::thread::Builder::new()
                .name("cortex-embedder-warmup".to_string())
                .spawn(move || {
                    let started = std::time::Instant::now();
                    crate::lifecycle_log::emit(serde_json::json!({
                        "event": "cortex_embedder_readiness",
                        "stage": "started",
                    }));
                    match embedder.try_embed_query("Membrane semantic readiness") {
                        Ok(_) => crate::lifecycle_log::emit(serde_json::json!({
                            "event": "cortex_embedder_readiness",
                            "stage": "ready",
                            "elapsedMs": started.elapsed().as_millis() as u64,
                        })),
                        Err(error) => crate::lifecycle_log::emit(serde_json::json!({
                            "event": "cortex_embedder_readiness",
                            "stage": "failed",
                            "elapsedMs": started.elapsed().as_millis() as u64,
                            "error": error,
                        })),
                    }
                })
                .map_err(|error| format!("start Cortex embedder warmup: {error}"))?;
        }
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "cortex_store_initialization",
            "stage": "complete",
            "elapsedMs": initialization_started.elapsed().as_millis() as u64,
        }));
        Ok(store)
    }

    pub(crate) fn with_embedder(&self, embedder: Arc<dyn Embedder>) -> Self {
        Self {
            embedder,
            embedder_issue: None,
            ..self.clone()
        }
    }

    pub fn record_external_lifecycle(
        &self,
        context: &MemoryEventContext,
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
        if !matches!(operation, "read" | "write" | "update" | "delete")
            || !matches!(
                status,
                "success" | "empty" | "skipped" | "failed" | "timeout" | "unavailable"
            )
            || reason_code.trim().is_empty()
            || !crate::context_telemetry::registered_artifact_family(artifact_family)
            || !valid_registry_token(producer)
        {
            return Err("external lifecycle attribution is invalid".into());
        }
        let base_id = format!("external.{}", rightkit_logs::identity::random_uuid());
        let ts = crate::time::now_iso();
        let metadata = MemoryRecordMetadata {
            artifact_family: artifact_family.to_string(),
            producer: producer.to_string(),
            record_type: "external_attempt".to_string(),
        };
        let events = terminal_lifecycle_events(
            LifecycleBase {
                attribution: &self.operation_attribution,
                ts: &ts,
                context,
                metadata: &metadata,
                operation,
                scope_id,
                memory_id,
                quantity,
            },
            &base_id,
            stage,
            status,
            Some(reason_code),
        );
        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|error| {
            self.persist_error(format!("external lifecycle transaction failed: {error}"))
        })?;
        append_context_events_on(&tx, &ContextEventBatch { events }).map_err(|error| {
            self.persist_error(format!("external lifecycle append failed: {error}"))
        })?;
        tx.commit().map_err(|error| {
            self.persist_error(format!("external lifecycle commit failed: {error}"))
        })?;
        drop(conn);
        self.flush_event_outbox()?;
        Ok(())
    }

    pub(super) fn persist_entry_with_record_on(
        &self,
        conn: &rusqlite::Connection,
        entry: &MemoryEntry,
        updated_at: &str,
        source_ids: &[String],
        metadata: &MemoryRecordMetadata,
    ) -> Result<(), String> {
        self.persist_entry_with_record_lifecycle_on(
            conn,
            entry,
            updated_at,
            source_ids,
            metadata,
            &MemoryLifecycleInputV1::default(),
        )
    }

    pub(super) fn persist_entry_with_record_lifecycle_on(
        &self,
        conn: &rusqlite::Connection,
        entry: &MemoryEntry,
        updated_at: &str,
        source_ids: &[String],
        metadata: &MemoryRecordMetadata,
        lifecycle: &MemoryLifecycleInputV1,
    ) -> Result<(), String> {
        refuse_secret_material(&entry.content, &entry.keywords)?;
        lifecycle.validate()?;
        if !self.writes_enabled {
            let err = self.embedder_issue.clone().unwrap_or_else(|| {
                "memory writes disabled because the configured embedder is unavailable".into()
            });
            self.set_last_persist_error(err.clone());
            return Err(err);
        }
        let tier = serde_json::to_string(&entry.tier).unwrap_or_else(|_| "\"Episodic\"".into());
        let keywords = serde_json::to_string(&entry.keywords).unwrap_or_else(|_| "[]".into());
        let stored_producer: Option<String> = conn
            .query_row(
                "SELECT producer FROM memories WHERE id = ?1",
                rusqlite::params![entry.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| self.persist_error(format!("memory producer lookup failed: {e}")))?;
        if let Some(stored) = stored_producer {
            if crate::memory_provenance::is_reserved_producer(&stored)
                && !crate::memory_provenance::is_reserved_producer(&metadata.producer)
            {
                return Err(self.persist_error(format!(
                    "memory persist refused for {}: the row was pushed ({stored}) and only a push may rewrite it",
                    entry.id
                )));
            }
        }
        let source_ids = serde_json::to_string(source_ids)
            .map_err(|e| self.persist_error(format!("memory provenance encode failed: {e}")))?;
        let blob_q = entry.embedding.as_deref().map(embedding_to_quantized_blob);
        conn.execute(
            "INSERT INTO memories
                 (id, tier, content, keywords, score, created_at, updated_at, access_count, embedding_q, scope_id, content_hash, embed_model, source_ids, artifact_family, producer, record_type, authority, influence_class, effective_from_ms, effective_until_ms, expires_at_ms, review_after_ms, priority_class, confidence, confidence_basis, sensitivity, derivation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, COALESCE(?17, 'A2'), COALESCE(?18, 'reference'), ?19, ?20, ?21, ?22, COALESCE(?23, 'normal'), ?24, ?25, ?27, ?28)
             ON CONFLICT(id) DO UPDATE SET
                 tier=excluded.tier, content=excluded.content, keywords=excluded.keywords,
                 score=excluded.score, updated_at=excluded.updated_at,
                 embedding_q=excluded.embedding_q, scope_id=excluded.scope_id,
                 content_hash=excluded.content_hash, embed_model=excluded.embed_model,
                 source_ids=excluded.source_ids, artifact_family=excluded.artifact_family,
                 producer=excluded.producer, record_type=excluded.record_type,
                 authority=COALESCE(?17, memories.authority),
                 influence_class=COALESCE(?18, memories.influence_class),
                 effective_from_ms=COALESCE(excluded.effective_from_ms, memories.effective_from_ms),
                 effective_until_ms=COALESCE(excluded.effective_until_ms, memories.effective_until_ms),
                 expires_at_ms=COALESCE(excluded.expires_at_ms, memories.expires_at_ms),
                 review_after_ms=COALESCE(excluded.review_after_ms, memories.review_after_ms),
                 priority_class=CASE WHEN ?26 THEN excluded.priority_class ELSE memories.priority_class END,
                 confidence=COALESCE(excluded.confidence, memories.confidence),
                 confidence_basis=COALESCE(excluded.confidence_basis, memories.confidence_basis),
                 -- CTX-004: a re-write is an admission too; it re-binds the
                 -- classification from the evidence THIS write carries. It can
                 -- never leave (or restore) the unavailable marker on a live row.
                 sensitivity=excluded.sensitivity, derivation=excluded.derivation",
            rusqlite::params![
                entry.id,
                tier,
                entry.content,
                keywords,
                entry.score,
                entry.created_at,
                updated_at,
                entry.access_count as i64,
                blob_q,
                entry.scope_id,
                content_hash(&entry.content),
                self.embedder.model_id(),
                source_ids,
                metadata.artifact_family,
                metadata.producer,
                metadata.record_type,
                lifecycle.authority.as_deref(),
                lifecycle.influence_class.as_deref(),
                lifecycle.effective_from_ms,
                lifecycle.effective_until_ms,
                lifecycle.expires_at_ms,
                lifecycle.review_after_ms,
                lifecycle.priority_class.as_deref(),
                lifecycle.confidence,
                lifecycle.confidence_basis.as_deref(),
                lifecycle.priority_class.is_some(),
                classify_sensitivity(false),
                classify_derivation(metadata, lifecycle),
            ],
        )
        .map_err(|e| self.persist_error(format!("memory persist failed for {}: {e}", entry.id)))?;
        if entry.scope_id.starts_with("virtual:") {
            rightkit_memory_store::memdb::stamp_named_scopes_on(conn).map_err(|e| {
                self.persist_error(format!("memory scope stamp failed for {}: {e}", entry.id))
            })?;
        }
        if let Some(embedding) = entry.embedding.as_deref() {
            put_identified_vector(
                conn,
                &entry.id,
                &entry.scope_id,
                updated_at,
                &entry.content,
                self.embedder.model_id(),
                embedding,
            )
            .map_err(|e| self.persist_error(e))?;
        }
        conn.execute(
            "DELETE FROM deletions WHERE id = ?1",
            rusqlite::params![entry.id],
        )
        .map_err(|e| {
            self.persist_error(format!(
                "memory tombstone cleanup failed for {}: {e}",
                entry.id
            ))
        })?;
        conn.execute(
            "DELETE FROM links WHERE src_id = ?1",
            rusqlite::params![entry.id],
        )
        .map_err(|e| self.persist_error(format!("link cleanup failed for {}: {e}", entry.id)))?;
        for dst in crate::markdown::wikilinks(&entry.content) {
            conn.execute(
                "INSERT INTO links (src_id, dst_slug) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                rusqlite::params![entry.id, dst],
            )
            .map_err(|e| {
                self.persist_error(format!("link persist failed for {}: {e}", entry.id))
            })?;
        }
        self.sync_fts5_projection_on(conn, &entry.id)?;
        Ok(())
    }

    /// Makes the lexical index match the `memories` row, which may be gone.
    pub(super) fn sync_fts5_projection_on(
        &self,
        conn: &rusqlite::Connection,
        id: &str,
    ) -> Result<(), String> {
        let row: Option<(String, String, String, String, String, String)> = conn
            .query_row(
                "SELECT record_type, scope_id, lifecycle_state, authority, content, keywords
                   FROM memories WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| self.persist_error(format!("fts5 sync lookup failed for {id}: {e}")))?;
        let Some((record_type, scope_id, lifecycle, authority, content, keywords)) = row else {
            return rightkit_memory_store::Fts5Projection::new(conn)
                .delete(id)
                .map_err(|e| self.persist_error(format!("fts5 removal failed for {id}: {e}")));
        };
        rightkit_memory_store::Fts5Projection::new(conn)
            .upsert_within(&rightkit_memory_store::Fts5Document {
                record_id: id.to_string(),
                record_type,
                session_id: None,
                scope_id,
                lifecycle,
                authority,
                content,
                keywords,
            })
            .map_err(|e| self.persist_error(format!("fts5 sync failed for {id}: {e}")))
    }

    pub fn backfill_links(&self) -> (usize, usize) {
        let conn = self.db.lock();
        conn.execute("DELETE FROM links", []).unwrap_or_default();
        let rows: Vec<(String, String)> = match conn.prepare("SELECT id, content FROM memories") {
            Ok(mut stmt) => stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map(|it| it.flatten().collect())
                .unwrap_or_default(),
            Err(_) => return (0, 0),
        };
        let mut edges = 0usize;
        for (id, content) in &rows {
            for dst in crate::markdown::wikilinks(content) {
                if conn
                    .execute(
                        "INSERT INTO links (src_id, dst_slug) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                        rusqlite::params![id, dst],
                    )
                    .unwrap_or(0)
                    > 0
                {
                    edges += 1;
                }
            }
        }
        let resolvable = conn
            .query_row(
                "SELECT COUNT(DISTINCT dst_slug) FROM links l \
                 WHERE EXISTS (SELECT 1 FROM memories m WHERE m.id = l.dst_slug OR m.id LIKE '%/' || l.dst_slug)",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize;
        (edges, resolvable)
    }
}
