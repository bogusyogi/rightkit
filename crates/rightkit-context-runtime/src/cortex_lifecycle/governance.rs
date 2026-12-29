use super::*;

pub(super) fn admit_temporal(
    store: &MemoryStore,
    proposal_id: &str,
    scope: &str,
    payload: &Value,
) -> Result<Value> {
    let utility = MemoryStore::admission_utility_eligibility(payload);
    if utility["eligible"] != true {
        return Ok(json!({
            "outcome":"utility_ineligible",
            "proposalId":proposal_id,
            "canonicalMutation":false,
            "utilityEligibility":utility
        }));
    }
    let mut fact: TemporalFact =
        serde_json::from_value(payload["temporalFact"].clone()).map_err(|_| {
            fail(
                "temporal_fact_invalid",
                "stored temporal proposal is malformed",
            )
        })?;
    bind_temporal_scope(&fact, scope)?;
    fact.scope_id = scope.to_owned();
    validate_fact_proposal(&fact).map_err(|message| fail("temporal_fact_invalid", message))?;
    let policy = &payload["cardinalityPolicy"];
    let cardinality = policy.get("cardinality").and_then(Value::as_str);
    if policy.get("policyVersion").and_then(Value::as_str) != Some("cortex.temporal-cardinality.v1")
        || policy.get("predicate").and_then(Value::as_str) != Some(fact.predicate.as_str())
        || policy.get("source").and_then(Value::as_str) != Some("explicit_single_valued_predicates")
        || !matches!(cardinality, Some("single" | "multi"))
    {
        return Err(fail(
            "temporal_fact_invalid",
            "temporal cardinality policy is missing or inconsistent",
        ));
    }
    let observed_at = fact.observed_at.clone();
    let record = TemporalValidityV1 {
        record_id: fact.fact_id,
        subject: fact.subject,
        predicate: fact.predicate,
        object: fact.object,
        scope_id: fact.scope_id,
        authority: "A4".into(),
        valid_at: TemporalInstantV1::known(fact.valid_from),
        recorded_at: TemporalInstantV1::known(crate::time::now_iso()),
        invalid_at: fact.valid_until,
        superseded_by: None,
        revoked: false,
        independently_verified: true,
        expires_at: fact.expires_at,
    };
    store
        .temporal_facts()
        .record_validity_observed(record, cardinality == Some("single"), Some(&observed_at))
        .map_err(storage)?;
    temporal_admission_receipt(store, scope, payload)?
        .ok_or_else(|| storage("temporal admission committed without readable canonical receipt"))
}

pub(super) fn apply_suppression(store: &MemoryStore, effect: &ReviewedEffectV1) -> Result<Value> {
    let hash = digest_str(&serde_json::to_string(effect).map_err(storage)?);
    let nonce_key = digest_str(
        &serde_json::to_string(&(
            &effect.key_id,
            &effect.repository_id,
            &effect.scope_id,
            &effect.nonce,
        ))
        .map_err(storage)?,
    );
    let mut db = store.db().lock();
    ensure_memory_schema(&db).map_err(storage)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    let previous: Option<(String, String)> = tx
        .query_row(
            "SELECT effect_hash,receipt_json FROM cortex_reviewed_controls_v1 WHERE nonce_key=?1",
            [&nonce_key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    if let Some((previous, receipt)) = previous {
        if previous != hash {
            return Err(fail(
                "cortex_review_replay_conflict",
                "nonce already binds another effect",
            ));
        }
        return serde_json::from_str(&receipt).map_err(storage);
    }
    let record: Option<MemoryEffectRecord> = tx.query_row(
        "SELECT content,authority,lifecycle_state,superseded_by,effective_from_ms,effective_until_ms,expires_at_ms
         FROM memories WHERE id=?1 AND scope_id=?2",
        params![effect.target_id,effect.scope_id],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?)))
        .optional().map_err(storage)?;
    let Some((content, authority, lifecycle, superseded, from, until, expiry)) = record else {
        return Err(fail(
            "memory_unavailable",
            "record unavailable in caller scope",
        ));
    };
    if digest_str(&content) != effect.expected_content_hash {
        return Err(fail("memory_version_conflict", "record content changed"));
    }
    if effect.operation == "resume" {
        let now = crate::time::now_millis() as i64;
        if authority == "A0"
            || lifecycle != "active"
            || superseded.is_some()
            || from.is_some_and(|t| now < t)
            || until.is_some_and(|t| now >= t)
            || expiry.is_some_and(|t| now >= t)
        {
            return Err(fail(
                "memory_ineligible",
                "record is not currently eligible for suppression reversal",
            ));
        }
    }
    let previous_revision: Option<String> = tx
        .query_row(
            "SELECT decision_hash FROM cortex_recall_suppression_v1 WHERE memory_id=?1",
            [&effect.target_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    if effect.expected_control_revision.as_deref()
        != Some(previous_revision.as_deref().unwrap_or("none"))
    {
        return Err(fail(
            "cortex_control_version_conflict",
            "suppression decision changed; fresh authorization is required",
        ));
    }
    let suppressed = effect.operation == "suppress";
    tx.execute("INSERT INTO cortex_recall_suppression_v1 VALUES(?1,?2,?3,?4,?5)
        ON CONFLICT(memory_id) DO UPDATE SET scope_id=excluded.scope_id,content_hash=excluded.content_hash,
        suppressed=excluded.suppressed,decision_hash=excluded.decision_hash",
        params![effect.target_id,effect.scope_id,effect.expected_content_hash,suppressed as i64,hash]).map_err(storage)?;
    let receipt = json!({"schemaVersion":1,"operation":effect.operation,"memoryId":effect.target_id,
        "contentHash":effect.expected_content_hash,"suppressed":suppressed,"decisionHash":hash,
        "cortexStoreId":store.cortex_store_id(),"authorityChanged":false,"payloadErased":false});
    tx.execute(
        "INSERT INTO cortex_reviewed_controls_v1 VALUES(?1,?2,?3)",
        params![
            nonce_key,
            hash,
            serde_json::to_string(&receipt).map_err(storage)?
        ],
    )
    .map_err(storage)?;
    tx.commit().map_err(storage)?;
    Ok(receipt)
}

pub fn resolve_memory(
    store: &MemoryStore,
    scope: &str,
    id: &str,
    expected: &str,
    offset: usize,
    max_chars: usize,
) -> Result<Value> {
    if id.is_empty() || max_chars == 0 || max_chars > 12_000 {
        return Err(fail(
            "memory_envelope_invalid",
            "id and a bounded character limit are required",
        ));
    }
    let mut db = store.db().lock();
    ensure_memory_schema(&db).map_err(storage)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(storage)?;
    type LifecycleRow = (
        String,
        String,
        String,
        String,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<String>,
        String,
        String,
        String,
        String,
    );
    let row: Option<LifecycleRow> = tx.query_row(
        "SELECT content,authority,lifecycle_state,source_ids,effective_from_ms,effective_until_ms,expires_at_ms,
          superseded_by,record_type,producer,sensitivity,derivation FROM memories WHERE id=?1 AND scope_id=?2", params![id,scope],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?,r.get(10)?,r.get(11)?)))
        .optional().map_err(storage)?;
    let Some((
        content,
        authority,
        lifecycle,
        sources,
        from,
        until,
        expiry,
        superseded,
        kind,
        producer,
        sensitivity,
        derivation_column,
    )) = row
    else {
        return Err(fail(
            "memory_unavailable",
            "record unavailable in caller scope",
        ));
    };
    let suppressed: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM cortex_recall_suppression_v1 WHERE memory_id=?1 AND suppressed=1)", [id], |r| r.get(0)).map_err(storage)?;
    let now = crate::time::now_millis() as i64;
    if authority == "A0"
        || lifecycle != "active"
        || superseded.is_some()
        || suppressed
        || from.is_some_and(|t| now < t)
        || until.is_some_and(|t| now >= t)
        || expiry.is_some_and(|t| now >= t)
    {
        return Err(fail(
            "memory_ineligible",
            "record is not currently eligible for agent resolution",
        ));
    }
    let hash = digest_str(&content);
    let expected_norm = expected.strip_prefix("sha256:").unwrap_or(expected);
    let source_rows = agent_memory_sources_for_on(&tx, id).map_err(storage)?;
    let matched_source = source_rows.iter().find(|row| {
        row.raw_sha256
            .strip_prefix("sha256:")
            .unwrap_or(&row.raw_sha256)
            == expected_norm
    });
    if hash.strip_prefix("sha256:").unwrap_or(&hash) != expected_norm && matched_source.is_none() {
        return Err(fail(
            "memory_version_conflict",
            "expected full-content hash no longer matches",
        ));
    }
    let (served, served_hash, served_from): (String, String, &str) =
        if hash.strip_prefix("sha256:").unwrap_or(&hash) == expected_norm {
            (content, hash, "canonical")
        } else {
            let source = matched_source.ok_or_else(|| {
                fail(
                    "memory_version_conflict",
                    "expected full-content hash no longer matches",
                )
            })?;
            let text = String::from_utf8(source.raw_body.clone()).map_err(|_| {
                fail(
                    "memory_unavailable",
                    "immutable source bytes are not valid UTF-8",
                )
            })?;
            (text, source.raw_sha256.clone(), "immutableSource")
        };
    let matched_request_id = matched_source.map(|row| row.request_id.clone());
    let total = served.chars().count();
    if offset > total {
        return Err(fail(
            "memory_envelope_invalid",
            "offset is beyond the record",
        ));
    }
    let body = served
        .chars()
        .skip(offset)
        .take(max_chars)
        .collect::<String>();
    let end = offset + body.chars().count();
    tx.execute(
        "UPDATE memories SET access_count=access_count+1 WHERE id=?1",
        [id],
    )
    .map_err(storage)?;
    tx.commit().map_err(storage)?;
    Ok(
        json!({"schemaVersion":1,"id":id,"cortexStoreId":store.cortex_store_id(),
        "contentHash":served_hash,"content":body,"offset":offset,"nextOffset":if end < total {Some(end)} else {None},
        "totalChars":total,"complete":offset==0 && end==total,"pageComplete":true,"authority":authority,"lifecycle":lifecycle,
        "sourceRecord":{"present":!source_rows.is_empty(),
            "requestIds":source_rows.iter().map(|row| row.request_id.clone()).collect::<Vec<_>>(),
            "matchedRequestId":matched_request_id,"served":served_from},
        "scopeId":scope,"recordType":kind,"sourceRefs":serde_json::from_str::<Value>(&sources).map_err(storage)?,
        "supportCount":crate::store::provenance_support_count(
            &serde_json::from_str::<Vec<Value>>(&sources).unwrap_or_default()
                .iter().map(Value::to_string).collect::<Vec<_>>()),
        "provenanceAvailability":if sources.trim() != "[]" && !sources.trim().is_empty() {"explicit"} else {"unavailable_legacy"},
        "originProducer":producer,
        "sensitivity":sensitivity,
        "derivation":if derivation_column != rightkit_memory_store::memdb::UNAVAILABLE_LEGACY {
            serde_json::from_str::<Value>(&derivation_column).unwrap_or(Value::String(derivation_column))
        } else if let Some(parent) = superseded.as_deref() {
            json!({"supersededBy":parent})
        } else {
            Value::String(rightkit_memory_store::memdb::UNAVAILABLE_LEGACY.to_string())
        },
        "observedResolution":true,"verifiedHelped":false}),
    )
}

/// CTX-040 minimal named/versioned retrieval recipe. Recipe selection changes
/// retrieval only; fallback must be explicit & every bound/projection is
/// echoed in receipt.
pub fn recall_recipe(store: &MemoryStore, scope: &str, args: &Value) -> Result<Value> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| fail("memory_recipe_invalid", "query is required"))?;
    let recipe = args
        .get("recipe")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            fail(
                "memory_recipe_invalid",
                "recipe name and version are required",
            )
        })?;
    let requested_name = recipe.get("name").and_then(Value::as_str).unwrap_or("");
    let requested_version = recipe.get("version").and_then(Value::as_u64).unwrap_or(0);
    if requested_name.is_empty() || requested_version == 0 {
        return Err(fail(
            "memory_recipe_invalid",
            "recipe name and positive version are required",
        ));
    }
    let supported = requested_name == "cortex.hybrid" && requested_version == 1;
    let fallback_allowed = recipe
        .get("allowFallback")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !supported && !fallback_allowed {
        return Err(fail(
            "memory_recipe_unsupported",
            format!("unsupported recall recipe {requested_name}@{requested_version}"),
        ));
    }
    let bounds = args.get("bounds").and_then(Value::as_object);
    let requested_items = bounds
        .and_then(|value| value.get("maxItems"))
        .and_then(Value::as_u64)
        .unwrap_or(8);
    let requested_preview = bounds
        .and_then(|value| value.get("maxPreviewChars"))
        .and_then(Value::as_u64)
        .unwrap_or(320);
    let max_items = requested_items.clamp(1, 32) as usize;
    let max_preview = requested_preview.min(2_000) as usize;
    let projection = args
        .get("projection")
        .and_then(Value::as_str)
        .unwrap_or("preview");
    if !matches!(projection, "metadata" | "preview") {
        return Err(fail(
            "memory_recipe_invalid",
            "projection must be metadata or preview",
        ));
    }
    let scopes = vec![scope.to_owned()];
    // A named recipe resolves to a frozen configuration of existing lanes. Keep
    // relationship expansion off here: CTX-040 may select lexical/vector recall,
    // but it cannot implicitly enable the CTX-039 evidence-path capability.
    let cancellation = tokio_util::sync::CancellationToken::new();
    // The store's own completeness envelope is the single source of truth for
    // considered/returned/dropped counts and drop causes (cancellation, tail
    // truncation, scope narrowing, etc). Recomputing those counts here from
    // `hits.len()` alone would let this surface's envelope silently disagree
    // with the store's — thread the store's envelope through unchanged.
    let (hits, _, completeness) = store.recall_scored_detailed_timed_cancellable(
        query,
        max_items,
        &scopes,
        false,
        &cancellation,
    );
    let actual_recipe = json!({
        "name":"cortex.hybrid",
        "version":1,
        "lanes":["lexical","vector"],
        "graphTraversal":false,
        "maxItems":max_items,
        "maxPreviewChars":max_preview,
        "projection":projection
    });
    let recipe_digest = digest_str(&serde_json::to_string(&actual_recipe).map_err(storage)?);
    let items = hits
        .into_iter()
        .map(|hit| {
            let entry = hit.entry;
            let score = hit.score;
            let content_hash = digest_str(&entry.content);
            let resolver = format!(
                "membrane_memory_read:membrane_memory:get:{}:{}",
                entry.id, content_hash
            );
            let mut item = json!({
                "id":entry.id,
                "scopeId":entry.scope_id,
                "tier":entry.tier,
                "score":score,
                "contentHash":content_hash,
                "resolver":resolver
            });
            if projection == "preview" {
                item["preview"] =
                    json!(entry.content.chars().take(max_preview).collect::<String>());
            }
            item
        })
        .collect::<Vec<_>>();
    // CTX-038: the agent-visible recall surface must carry an honest
    // completeness envelope, not just items + recipe metadata. Reuse the
    // canonical Cortex envelope vocabulary (CortexCompletenessV1) so this
    // surface cannot silently disagree with the lower-level store envelope
    // it is built on.
    let completeness = serde_json::to_value(&completeness).map_err(storage)?;
    Ok(json!({
        "schemaVersion":1,
        "operation":"recall",
        "items":items,
        "completeness":completeness,
        "receipt":{
            "schemaVersion":1,
            "policyVersion":"cortex.recall-recipe.v1",
            "recipeDigest":recipe_digest,
            "requested":{"name":requested_name,"version":requested_version},
            "actual":{
                "name":"cortex.hybrid",
                "version":1,
                "lanes":["lexical","vector"],
                "graphTraversal":false
            },
            "fallback":{
                "used":!supported,
                "reason":if supported {Value::Null} else {json!("unsupported_requested_recipe")}
            },
            "bounds":{
                "requested":{"maxItems":requested_items,"maxPreviewChars":requested_preview},
                "actual":{"maxItems":max_items,"maxPreviewChars":max_preview}
            },
            "projection":{"requested":projection,"actual":projection},
            "retrievalOnly":true,
            "scopeId":scope
        }
    }))
}

pub fn promote_checkpoint(
    store: &MemoryStore,
    repository: &str,
    scope: &str,
    id: &str,
) -> Result<Value> {
    let checkpoint = store
        .load_checkpoint(id, crate::time::now_millis() as i64)
        .map_err(storage)?;
    if checkpoint.repository_id != repository || checkpoint.scope_id != scope {
        return Err(fail(
            "checkpoint_scope_denied",
            "checkpoint does not match caller",
        ));
    }
    propose(
        store,
        repository,
        scope,
        &json!({"text":checkpoint.summary,"kind":"episodic",
        "producer":"checkpoint","epistemicClass":"reported",
        "scopeId":scope,"checkpointId":checkpoint.checkpoint_id,"sessionId":checkpoint.session_id,
        "sourceRefs":checkpoint.source_refs,"worktreeRevision":checkpoint.worktree_rev}),
    )
}

pub fn drain_background_proposals(
    store: &MemoryStore,
    repository: &str,
    path: &std::path::Path,
    limit: usize,
) -> Result<Value> {
    use rightkit_memory_core::review::{
        validate_semantic_curation_proposals, MemoryCandidateV1, SemanticCurationProposalV1,
    };
    if limit == 0 {
        return Err(fail(
            "memory_envelope_invalid",
            "drain limit must be greater than zero",
        ));
    }
    let body = std::fs::read_to_string(path).map_err(|_| {
        fail(
            "cortex_storage_unavailable",
            "background proposal file is unavailable",
        )
    })?;
    let lines: Vec<&str> = body.lines().collect();
    let total_lines = lines.len();
    let cursor_path = {
        let mut name = path.as_os_str().to_owned();
        name.push(".cursor");
        std::path::PathBuf::from(name)
    };
    let mut cursor_start = std::fs::read_to_string(&cursor_path)
        .ok()
        .and_then(|raw| raw.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if cursor_start > total_lines {
        cursor_start = 0;
    }
    let mut considered = 0usize;
    let mut proposed = 0usize;
    let mut proposal_ids = Vec::new();
    let mut failures = Vec::new();
    let mut consumed = cursor_start;
    for (index, line) in lines.iter().enumerate().skip(cursor_start) {
        if considered >= limit {
            break;
        }
        consumed = index + 1;
        let line_no = index + 1;
        if line.trim().is_empty() {
            continue;
        }
        considered += 1;
        let record: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => {
                failures.push(json!({"line":line_no,"code":"proposal_emission_text_required"}));
                continue;
            }
        };
        let outcome = (|| {
            let kind = record.get("kind").and_then(Value::as_str).unwrap_or("");
            let proposal = record.get("proposal").cloned().unwrap_or(Value::Null);
            match kind {
                "semantic_curation" => {
                    let curation: SemanticCurationProposalV1 = serde_json::from_value(proposal)
                        .map_err(|_| {
                            fail(
                                "proposal_emission_text_required",
                                "malformed curation record",
                            )
                        })?;
                    validate_semantic_curation_proposals(std::slice::from_ref(&curation)).map_err(
                        |_| fail("proposal_emission_text_required", "invalid curation record"),
                    )?;
                    let evidence: Vec<String> = curation
                        .evidence
                        .iter()
                        .flat_map(|item| {
                            item.memory_ids
                                .iter()
                                .chain(item.source_event_ids.iter())
                                .cloned()
                        })
                        .take(64)
                        .collect();
                    let text = format!(
                        "Stage 1 {:?} review for memories [{}] per evidence [{}] (curation {})",
                        curation.kind,
                        curation.target_memory_ids.join(","),
                        evidence.join(","),
                        curation.proposal_id,
                    );
                    propose(
                        store,
                        repository,
                        &curation.scope_id,
                        &json!({
                            "text": text,
                            "kind": "semantic_curation",
                            "producer": "dream",
                            "epistemicClass": "inferred",
                            "curationId": curation.proposal_id,
                            "curationKind": format!("{:?}", curation.kind),
                            "targetMemoryIds": curation.target_memory_ids,
                            "jobId": record.get("jobId"),
                        }),
                    )
                }
                "memory_candidate" => {
                    let candidate: MemoryCandidateV1 =
                        serde_json::from_value(proposal).map_err(|_| {
                            fail(
                                "proposal_emission_text_required",
                                "malformed candidate record",
                            )
                        })?;
                    if candidate.content.trim().is_empty() || candidate.scope_id.trim().is_empty() {
                        return Err(fail(
                            "proposal_emission_text_required",
                            "candidate carries no content or scope",
                        ));
                    }
                    propose(
                        store,
                        repository,
                        &candidate.scope_id,
                        &json!({
                            "text": candidate.content,
                            "kind": "episodic",
                            "producer": "episodic",
                            "epistemicClass": "reported",
                            "candidateId": candidate.candidate_id,
                            "sessionId": candidate.session_id,
                            "fromSeq": candidate.from_seq,
                            "toSeq": candidate.to_seq,
                            "sourceEventIds": candidate.source_event_ids,
                            "sourceContentHashes": candidate.source_content_hashes,
                            "jobId": record.get("jobId"),
                        }),
                    )
                }
                "adapt_proposal" => {
                    let adapt: rightkit_adapt::learner::AdaptLearnerProposalV1 =
                        serde_json::from_value(proposal).map_err(|_| {
                            fail(
                                "proposal_emission_text_required",
                                "malformed adapt proposal record",
                            )
                        })?;
                    adapt.validate().map_err(|_| {
                        fail(
                            "proposal_emission_text_required",
                            "invalid adapt proposal record",
                        )
                    })?;
                    let scope = crate::scope::normalize_scope(&adapt.scope_id);
                    propose(
                        store,
                        repository,
                        &scope,
                        &json!({
                            "text": adapt.summary,
                            "kind": "adapt_review",
                            "producer": "adapt_native",
                            "epistemicClass": "inferred",
                            "adaptProposalId": adapt.proposal_id,
                            "findingClass": adapt.finding_class.as_str(),
                            "sessionId": adapt.session_id,
                            "fromSeq": adapt.first_seq,
                            "toSeq": adapt.last_seq.saturating_add(1),
                            "sourceEventIds": adapt.evidence.source_event_ids,
                            "sourceContentHashes": adapt.evidence.source_content_hashes,
                            "jobId": record.get("jobId"),
                        }),
                    )
                }
                _ => Err(fail(
                    "proposal_emission_text_required",
                    "unknown background proposal kind",
                )),
            }
        })();
        match outcome {
            Ok(receipt) => {
                proposed += 1;
                if let Some(id) = receipt.get("proposalId").and_then(Value::as_str) {
                    proposal_ids.push(id.to_owned());
                }
            }
            Err(error) => failures.push(json!({"line":line_no,"code":error.code})),
        }
    }
    std::fs::write(&cursor_path, consumed.to_string()).map_err(storage)?;
    Ok(
        json!({"schemaVersion":1,"operation":"drain_background_proposals",
        "considered":considered,"proposed":proposed,"failed":failures.len(),
        "proposalIds":proposal_ids,"failures":failures,
        "complete":consumed >= total_lines}),
    )
}

pub(crate) fn drain_installation_background_proposals(
    store: &MemoryStore,
    limit: usize,
) -> Result<Value> {
    if limit == 0 {
        return Err(fail(
            "memory_envelope_invalid",
            "drain limit must be greater than zero",
        ));
    }
    let Some(root) = crate::adapt_service::learner_workspace_root(store) else {
        return Err(fail(
            "background_proposal_root_unavailable",
            "background proposal workspace root is unavailable",
        ));
    };
    let Some(path) = crate::adapt_service::learner_proposals_path(store) else {
        return Err(fail(
            "background_proposal_root_unavailable",
            "background proposal workspace root is unavailable",
        ));
    };
    if !path.is_file() {
        return Err(fail(
            "background_proposal_queue_absent",
            "background proposal queue is absent",
        ));
    }
    let repository = rightkit_context_federation::root::canonical_repository_id(&root);
    drain_background_proposals(store, &repository, &path, limit)
}
