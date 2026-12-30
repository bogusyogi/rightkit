use super::*;

/// Merges several result documents of the adjudicator into one result. The
/// adjudication evaluator needs the cumulative verdict set, so staged results
/// (batch stage, confirmation stage, ...) are ingested as one: verdict rows
/// are the union keyed by (`workItemId`, `stage`); a repeated key is rejected,
/// duplicate or conflicting alike. Findings and withdrawals are the union by
/// `id` (identical repeats collapse, differing repeats are rejected) and
/// `details` keys must agree. Header fields must be identical.
pub fn merge_adjudication_results(results: &[Value]) -> Result<Value, AuditError> {
    let Some(first) = results.first() else {
        return Err(invalid("no adjudication results to merge"));
    };
    if results.len() == 1 {
        return Ok(first.clone());
    }
    let who = format!("adjudication results for {ADJUDICATOR_PROVIDER_ID}");
    for result in results {
        for field in [
            "kind",
            "schemaVersion",
            "provider",
            "packetDigest",
            "planDigest",
        ] {
            if result.get(field) != first.get(field) {
                return Err(invalid(format!(
                    "{who}: `{field}` differs between results; results of one batch must share it"
                )));
            }
        }
        if result.get("complete").and_then(Value::as_bool) != Some(true) {
            return Err(invalid(format!(
                "{who}: every merged result must attest complete examination of its stage"
            )));
        }
    }
    let mut verdicts: Vec<Value> = Vec::new();
    // A batch work item carries one row per cluster representative, so the
    // candidate is part of the row identity.
    let mut seen_rows: BTreeSet<(String, String, String)> = BTreeSet::new();
    let mut findings: BTreeMap<String, Value> = BTreeMap::new();
    let mut finding_rank: BTreeMap<String, u8> = BTreeMap::new();
    let mut withdrawn: BTreeMap<String, Value> = BTreeMap::new();
    let mut details = Map::new();
    for result in results {
        for row in array_field(result, "verdicts", &who)? {
            let stage = row
                .get("stage")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let item = row
                .get("workItemId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .or_else(|| {
                    let candidate = row.get("candidateId").and_then(Value::as_str)?;
                    let batch = row.get("batchId").and_then(Value::as_str).unwrap_or("");
                    Some(format!("{batch}|{candidate}"))
                })
                .ok_or_else(|| invalid(format!("{who}: verdict row has no workItemId")))?;
            let candidate = row
                .get("candidateId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if !seen_rows.insert((item.clone(), stage.clone(), candidate.clone())) {
                return Err(invalid(format!(
                    "{who}: duplicate or conflicting verdict row for workItemId {item} stage {stage} candidate {candidate}"
                )));
            }
            verdicts.push(row);
        }
        // A later single-candidate stage re-states the adjudicated finding it
        // confirms; that restatement supersedes the batch's. Any other
        // disagreement between results is a conflict.
        let stage_rank = |stage: &str| match stage {
            "batch" => 0u8,
            "spotCheck" => 1,
            "confirmation" => 2,
            "individual" => 3,
            _ => 0,
        };
        let mut candidate_rank: BTreeMap<String, u8> = BTreeMap::new();
        for row in array_field(result, "verdicts", &who)? {
            if let (Some(candidate), Some(stage)) = (
                row.get("candidateId").and_then(Value::as_str),
                row.get("stage").and_then(Value::as_str),
            ) {
                let rank = stage_rank(stage);
                let entry = candidate_rank.entry(candidate.to_owned()).or_insert(rank);
                *entry = (*entry).max(rank);
            }
        }
        for (field, into) in [("findings", &mut findings), ("withdrawn", &mut withdrawn)] {
            for entry in array_field(result, field, &who)? {
                let id = string_field(&entry, "id", &format!("{who} {field}"))?.to_owned();
                match into.get(&id) {
                    Some(existing) if *existing != entry => {
                        let candidate = id.strip_prefix("adjudicated:");
                        let rank = candidate
                            .and_then(|candidate| candidate_rank.get(candidate))
                            .copied();
                        let existing_rank = finding_rank.get(&id).copied().unwrap_or(0);
                        match (field, rank) {
                            ("findings", Some(rank)) if rank > existing_rank => {
                                finding_rank.insert(id.clone(), rank);
                                into.insert(id, entry);
                            }
                            ("findings", Some(rank)) if rank < existing_rank => {}
                            _ => {
                                return Err(invalid(format!(
                                    "{who}: conflicting {field} entries for id {id}"
                                )));
                            }
                        }
                    }
                    Some(_) => {}
                    None => {
                        if field == "findings" {
                            if let Some(rank) = id
                                .strip_prefix("adjudicated:")
                                .and_then(|candidate| candidate_rank.get(candidate))
                            {
                                finding_rank.insert(id.clone(), *rank);
                            }
                        }
                        into.insert(id, entry);
                    }
                }
            }
        }
        if let Some(Value::Object(map)) = result.get("details") {
            for (key, value) in map {
                match details.get(key) {
                    Some(existing) if existing != value => {
                        return Err(invalid(format!(
                            "{who}: conflicting details.{key} between results"
                        )));
                    }
                    _ => {
                        details.insert(key.clone(), value.clone());
                    }
                }
            }
        }
    }
    let mut merged = first.clone();
    if let Some(object) = merged.as_object_mut() {
        object.insert("verdicts".into(), Value::Array(verdicts));
        object.insert(
            "findings".into(),
            Value::Array(findings.into_values().collect()),
        );
        object.insert(
            "withdrawn".into(),
            Value::Array(withdrawn.into_values().collect()),
        );
        if !details.is_empty() {
            object.insert("details".into(), Value::Object(details));
        }
    }
    Ok(merged)
}

/// Ingests several adjudicator result files as one merged result (see
/// `merge_adjudication_results`).
pub fn ingest_adjudication_result_files(
    run_dir: &Path,
    result_files: &[PathBuf],
) -> Result<IngestedLens, AuditError> {
    let results = result_files
        .iter()
        .map(|file| read_json(file))
        .collect::<Result<Vec<_>, _>>()?;
    let merged = merge_adjudication_results(&results)?;
    ingest_lens_result(run_dir, ADJUDICATOR_PROVIDER_ID, &merged)
}

/// Reads `result_file` and ingests it. See `ingest_lens_result`.
pub fn ingest_lens_result_file(
    run_dir: &Path,
    provider_id: &str,
    result_file: &Path,
) -> Result<IngestedLens, AuditError> {
    let result = read_json(result_file)?;
    ingest_lens_result(run_dir, provider_id, &result)
}

// ---------------------------------------------------------------------------
// Verdict recomputation
// ---------------------------------------------------------------------------

/// The verdict rebuilt from the original execution and the ingested receipts.
#[derive(Clone, Debug)]
pub struct Recomputed {
    pub report: ReportV1,
    pub execution: ExecutionReport,
    /// Providers whose lens is backed by a verified ingested receipt.
    pub ingested: Vec<String>,
    /// Reasoning providers still `pending-host`, including partitioned
    /// providers with parts not yet ingested (see `lens_parts`).
    pub pending: Vec<String>,
    /// Surviving security verdicts from ingested adjudication receipts: the
    /// trigger for variant analysis.
    pub confirmed_security: Vec<ConfirmedSecurityFinding>,
    /// Part progress of every partitioned provider with at least one
    /// ingested part (also reported as the `lensParts` report claim).
    pub lens_parts: BTreeMap<String, PartsProgress>,
}

pub(super) fn verify_ingested(
    provider: &str,
    result: &ProviderResult,
    key: &[u8],
    epoch: &str,
    execution: &ExecutionReport,
) -> Result<(), AuditError> {
    let who = format!("lens receipt for {provider}");
    let receipt: ReasoningReceipt = serde_json::from_value(
        result
            .details
            .get("executionReceipt")
            .cloned()
            .ok_or_else(|| invalid(format!("{who}: result carries no receipt")))?,
    )
    .map_err(|error| invalid(format!("{who}: {error}")))?;
    verify_authenticated_receipt(&receipt, key)
        .map_err(|error| invalid(format!("{who}: {error}")))?;
    if receipt
        .authentication
        .get("epochDigest")
        .and_then(Value::as_str)
        != Some(epoch)
    {
        return Err(invalid(format!("{who}: minted under a different epoch")));
    }
    let mut bare = result.clone();
    bare.details.remove("executionReceipt");
    let bare_digest = canonical_digest(&bare).map_err(|error| invalid(error.to_string()))?;
    if bare_digest != receipt.result_digest {
        return Err(invalid(format!("{who}: result was altered after ingest")));
    }
    if receipt.provider_id != provider
        || result.provider.to_string() != provider
        || receipt.plan_digest != execution.plan_digest
        || receipt.inventory_digest != execution.inventory_digest
        || receipt.inventory_generation != execution.generation
        || receipt.complete != result.complete
        || receipt.status != result.status
        || receipt.gaps != result.coverage_gaps
        || (receipt.complete && !receipt.gaps.is_empty())
    {
        return Err(invalid(format!(
            "{who}: not bound to this run or its completeness is inconsistent"
        )));
    }
    if !execution
        .pending_host
        .iter()
        .any(|pending| pending == provider)
    {
        return Err(invalid(format!(
            "{who}: provider was not pending-host in this run"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Receipts: single and per-part
// ---------------------------------------------------------------------------

/// Progress of a partitioned provider.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartsProgress {
    pub total: u32,
    pub ingested: Vec<u32>,
    pub pending: Vec<u32>,
}

/// One provider's verified receipt state: the result the verdict is rebuilt
/// from (the union over parts for a partitioned provider) and its progress.
pub(super) struct LoadedReceipt {
    pub(super) provider: String,
    pub(super) result: ProviderResult,
    pub(super) parts: Option<PartsProgress>,
}

/// Merges the verified per-part results of one provider into the single
/// provider-level result: examined coverage is the union of the ingested
/// parts' paths (plus split files whose every chunk was covered), the provider
/// is complete only when every part is ingested and nothing is omitted or
/// unscheduled, and the outstanding work is named in the gaps.
pub(super) fn merge_parts(
    provider: &str,
    mut parts: Vec<(u32, u32, ProviderResult)>,
    ownership: Option<&BTreeMap<u32, ReasoningInvocation>>,
) -> Result<(ProviderResult, PartsProgress), AuditError> {
    let who = format!("lens receipts for {provider}");
    if let Some(ownership) = ownership {
        let mut candidates_seen = BTreeSet::new();
        for request in ownership.values() {
            if let Some(context) = request
                .packet
                .get("candidateContext")
                .filter(|value| !value.is_null())
            {
                let candidates: Vec<ScannerCandidate> = serde_json::from_value(context.clone())
                    .map_err(|error| {
                        invalid(format!("{who}: malformed candidate ownership: {error}"))
                    })?;
                for candidate in candidates {
                    if super::super::candidate_routing::target_provider(&candidate).as_deref()
                        != Some(provider)
                        || !candidates_seen.insert((candidate.provider, candidate.finding_id))
                    {
                        return Err(invalid(format!(
                            "{who}: duplicate or misrouted candidate ownership"
                        )));
                    }
                }
            }
        }
    }
    parts.sort_by_key(|(number, _, _)| *number);
    let total = parts
        .first()
        .map(|(_, total, _)| *total)
        .ok_or_else(|| invalid(format!("{who}: no parts")))?;
    let template = parts[0].2.clone();
    let template_coverage = template
        .coverage
        .clone()
        .ok_or_else(|| invalid(format!("{who}: part result carries no coverage")))?;

    let mut examined_paths: BTreeSet<String> = BTreeSet::new();
    let mut chunk_state: BTreeMap<String, (u64, BTreeSet<u64>)> = BTreeMap::new();
    let mut omitted: BTreeMap<String, String> = BTreeMap::new();
    let mut over_ceiling = Value::Null;
    let mut finding_refs: Vec<FindingRef> = Vec::new();
    let mut finding_ids: BTreeSet<String> = BTreeSet::new();
    let mut lens_findings: Vec<Value> = Vec::new();
    let mut withdrawn: Vec<Value> = Vec::new();
    let mut titles = Map::new();
    let mut messages = Map::new();
    let mut locations = Map::new();
    let mut evidence = Map::new();
    let mut anchors_verified = 0u64;
    let mut part_receipts: Vec<Value> = Vec::new();
    let mut ingest_parts: Vec<Value> = Vec::new();
    let mut semantic_reviews: Vec<(u32, Value)> = Vec::new();
    let mut change_risks: Vec<(u32, Value)> = Vec::new();
    let mut ingested: Vec<u32> = Vec::new();
    let mut inherited_gaps = BTreeSet::new();
    // Risk-sampled lenses: review-set expectation and alias credit.
    let mut sampled_meta: Option<(usize, usize, usize, String, String, usize)> = None;
    let mut alias_pairs: Vec<(String, String)> = Vec::new();
    let mut candidate_dispositions = BTreeMap::new();
    let mut seen_parts = BTreeSet::new();

    for (number, file_total, result) in &parts {
        if !seen_parts.insert(*number) {
            return Err(invalid(format!("{who}: duplicate part {number}")));
        }
        if let Some(ownership) = ownership {
            let request = ownership
                .get(number)
                .ok_or_else(|| invalid(format!("{who}: unknown part {number}")))?;
            verify_result_packet(request, result)?;
            inherited_gaps.extend(
                super::super::pending_candidate_review_gaps(request, result).map_err(invalid)?,
            );
        }
        for row in result
            .details
            .get("candidateDispositions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let identity = (
                string_field(row, "provider", &who)?.to_owned(),
                string_field(row, "candidateId", &who)?.to_owned(),
            );
            if candidate_dispositions
                .insert(identity, row.clone())
                .is_some()
            {
                return Err(invalid(format!(
                    "{who}: duplicate candidate disposition across parts"
                )));
            }
        }
        let coverage = result
            .coverage
            .as_ref()
            .ok_or_else(|| invalid(format!("{who}: part {number} carries no coverage")))?;
        let packet_coverage = result
            .details
            .get("packetCoverage")
            .ok_or_else(|| invalid(format!("{who}: part {number} records no packet coverage")))?;
        let recorded_number = packet_coverage
            .pointer("/part/number")
            .and_then(Value::as_u64);
        let recorded_total = packet_coverage
            .pointer("/part/total")
            .and_then(Value::as_u64);
        if recorded_number != Some(u64::from(*number))
            || recorded_total != Some(u64::from(*file_total))
            || *file_total != total
            || coverage.denominator_digest != template_coverage.denominator_digest
            || coverage.expected != template_coverage.expected
        {
            return Err(invalid(format!(
                "{who}: part {number} is not consistent with the other parts of this run"
            )));
        }
        ingested.push(*number);
        // Only this deliberate part-scope gap is resolved by unioning parts.
        // Authentication, unresolved verification & source delivery gaps survive.
        let scope_gap = format!("reasoning-part-scope:{provider}:part {number}/{total}");
        inherited_gaps.extend(
            result
                .coverage_gaps
                .iter()
                .chain(coverage.gaps.iter())
                .filter(|gap| *gap != &scope_gap)
                .cloned(),
        );
        if !result.complete && result.coverage_gaps.is_empty() && coverage.gaps.is_empty() {
            inherited_gaps.insert(format!(
                "reasoning-part-incomplete:{provider}:part {number}/{total}"
            ));
        }
        if over_ceiling.is_null() {
            if let Some(value) = packet_coverage.get("overCeiling").filter(|v| !v.is_null()) {
                over_ceiling = value.clone();
            }
        }
        examined_paths.extend(string_list(packet_coverage.get("examinedPaths")));
        if packet_coverage.get("coverageMode").and_then(Value::as_str)
            == Some(coverage_plan::MODE_RISK_SAMPLED)
        {
            let field = |name: &str| {
                packet_coverage
                    .get(name)
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize
            };
            let meta = (
                field("reviewExpected"),
                field("declaredUnsampled"),
                field("excluded"),
                packet_coverage
                    .get("reviewSetDigest")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                packet_coverage
                    .get("bundle")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                field("unpromotedCount"),
            );
            if let Some(existing) = &sampled_meta {
                if *existing != meta {
                    return Err(invalid(format!(
                        "{who}: part {number} disagrees on the frozen review set"
                    )));
                }
            } else {
                sampled_meta = Some(meta);
            }
            for item in packet_coverage
                .get("aliasedPaths")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let (Some(path), Some(of)) = (
                    item.get("path").and_then(Value::as_str),
                    item.get("of").and_then(Value::as_str),
                ) {
                    alias_pairs.push((path.to_owned(), of.to_owned()));
                }
            }
        } else if sampled_meta.is_some()
            && packet_coverage.get("basis").and_then(Value::as_str) != Some("candidate-context")
        {
            return Err(invalid(format!(
                "{who}: part {number} mixes risk-sampled and exhaustive packets"
            )));
        }
        for item in packet_coverage
            .get("chunkedPaths")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let (Some(path), Some(chunk), Some(chunks)) = (
                item.get("path").and_then(Value::as_str),
                item.get("chunk").and_then(Value::as_u64),
                item.get("chunks").and_then(Value::as_u64),
            ) else {
                return Err(invalid(format!(
                    "{who}: part {number} has a malformed chunk record"
                )));
            };
            let state = chunk_state
                .entry(path.to_owned())
                .or_insert((chunks, BTreeSet::new()));
            if state.0 != chunks {
                return Err(invalid(format!(
                    "{who}: part {number} disagrees on the chunk count of {path}"
                )));
            }
            state.1.insert(chunk);
        }
        for item in packet_coverage
            .get("omittedPaths")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(path) = item.get("path").and_then(Value::as_str) {
                omitted.insert(
                    path.to_owned(),
                    item.get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("omitted")
                        .to_owned(),
                );
            }
        }
        for finding in &result.findings {
            if !finding_ids.insert(finding.id.as_str().to_owned()) {
                return Err(invalid(format!(
                    "{who}: finding id {} appears in more than one part",
                    finding.id
                )));
            }
            finding_refs.push(finding.clone());
        }
        let detail_array = |field: &str| {
            result
                .details
                .get(field)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        lens_findings.extend(detail_array("lensFindings"));
        withdrawn.extend(detail_array("withdrawnFindings"));
        for (field, target) in [
            ("findingTitles", &mut titles),
            ("findingMessages", &mut messages),
            ("findingLocations", &mut locations),
            ("findingEvidence", &mut evidence),
        ] {
            if let Some(Value::Object(map)) = result.details.get(field) {
                for (key, value) in map {
                    target.insert(key.clone(), value.clone());
                }
            }
        }
        anchors_verified += result
            .details
            .get("ingest")
            .and_then(|ingest| ingest.get("anchorsVerified"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let receipt = result.details.get("executionReceipt");
        part_receipts.push(json!({
            "part": number,
            "receiptId": receipt.and_then(|r| r.get("receiptId")),
            "requestId": receipt.and_then(|r| r.get("requestId")),
        }));
        ingest_parts.push(json!({
            "part": number,
            "packetDigest": result.details.get("ingest").and_then(|i| i.get("packetDigest")),
        }));
        if let Some(review) = result.details.get("semanticReview") {
            semantic_reviews.push((*number, review.clone()));
        }
        if let Some(risk) = result.details.get("changeRisk") {
            change_risks.push((*number, risk.clone()));
        }
    }

    let mut covered = examined_paths;
    let mut partial: Vec<String> = Vec::new();
    for (path, (chunks, seen)) in &chunk_state {
        if covered.contains(path) {
            continue;
        }
        if (1..=*chunks).all(|chunk| seen.contains(&chunk)) {
            covered.insert(path.clone());
        } else {
            partial.push(path.clone());
        }
    }
    for (alias, canonical) in &alias_pairs {
        if covered.contains(canonical) {
            covered.insert(alias.clone());
        }
    }
    for path in omitted.keys() {
        covered.remove(path);
    }
    let expected = template_coverage.expected;
    // Risk-sampled: complete against the frozen review set; numeric `examined`
    // credits the declared-unsampled paths so expected == denominator count
    // stays exact (the honest split is in packetCoverage and `lensCoverage`).
    let (review_expected, declared_unsampled) = match &sampled_meta {
        Some((review, declared, _, _, _, _)) => (*review as u64, *declared as u64),
        None => (expected, 0),
    };
    let review_examined = (covered.len() as u64).min(review_expected);
    let examined = (review_examined + declared_unsampled).min(expected);
    let pending: Vec<u32> = (1..=total).filter(|n| !ingested.contains(n)).collect();

    let mut gaps = inherited_gaps.into_iter().collect::<Vec<_>>();
    if !pending.is_empty() {
        gaps.push(format!(
            "reasoning-parts-pending:{provider}:{}/{}",
            ingested.len(),
            total
        ));
    }
    if let Some(object) = over_ceiling.as_object() {
        gaps.push(format!(
            "reasoning-denominator-over-ceiling:{provider}:{} parts required, ceiling {}, {} paths unscheduled",
            object.get("requiredParts").and_then(Value::as_u64).unwrap_or(0),
            object.get("ceiling").and_then(Value::as_u64).unwrap_or(0),
            object.get("unscheduledPathCount").and_then(Value::as_u64).unwrap_or(0),
        ));
    }
    if pending.is_empty() && review_examined < review_expected {
        gaps.push(format!(
            "reasoning-excerpt-coverage:{provider}:{review_examined}/{review_expected} {}paths examined ({} omitted, {} partially covered)",
            if sampled_meta.is_some() { "review-set " } else { "" },
            omitted.len(),
            partial.len()
        ));
    }
    if let Some((_, _, _, _, _, capped)) = &sampled_meta {
        if *capped > 0 {
            gaps.push(format!("lens-promotion-capped:{capped}"));
        }
    }
    let complete = gaps.is_empty() && examined >= expected;

    let mut details: BTreeMap<String, Value> = BTreeMap::new();
    details.insert("reasoningHostState".into(), json!("ingested"));
    details.insert(
        "lensIds".into(),
        template
            .details
            .get("lensIds")
            .cloned()
            .unwrap_or(Value::Array(Vec::new())),
    );
    details.insert("lensFindings".into(), Value::Array(lens_findings));
    details.insert(
        "candidateDispositions".into(),
        Value::Array(candidate_dispositions.into_values().collect()),
    );
    details.insert("withdrawnFindings".into(), Value::Array(withdrawn));
    details.insert("findingTitles".into(), Value::Object(titles));
    details.insert("findingMessages".into(), Value::Object(messages));
    details.insert("findingLocations".into(), Value::Object(locations));
    details.insert("findingEvidence".into(), Value::Object(evidence));
    details.insert(
        "ingest".into(),
        json!({
            "host": INGEST_HOST,
            "epochDigest": template.details.get("ingest").and_then(|i| i.get("epochDigest")),
            "anchorsVerified": anchors_verified,
            "parts": ingest_parts,
        }),
    );
    details.insert("partReceipts".into(), Value::Array(part_receipts));
    let sampled_detail =
        sampled_meta
            .as_ref()
            .map(|(review, declared, excluded, digest, bundle, capped)| {
                json!({
                    "coverageMode": coverage_plan::MODE_RISK_SAMPLED,
                    "reviewExpected": review,
                    "reviewExamined": review_examined,
                    "declaredUnsampled": declared,
                    "excluded": excluded,
                    "reviewSetDigest": digest,
                    "bundle": bundle,
                    "unpromoted": capped,
                })
            });
    details.insert(
        "packetCoverage".into(),
        json!({
            "basis": "bounded-excerpts",
            "examined": examined,
            "expected": expected,
            "sampled": sampled_detail,
            "partsTotal": total,
            "partsIngested": ingested,
            "partsPending": pending,
            "omittedPaths": omitted
                .iter()
                .map(|(path, reason)| json!({"path": path, "reason": reason}))
                .collect::<Vec<_>>(),
            "partiallyCoveredPaths": partial,
            "overCeiling": over_ceiling,
        }),
    );
    if !semantic_reviews.is_empty() {
        details.insert(
            "semanticReview".into(),
            merge_semantic_reviews(&semantic_reviews, !pending.is_empty()),
        );
    }
    if !change_risks.is_empty() {
        details.insert("changeRisk".into(), merge_change_risks(&change_risks));
    }

    let result = ProviderResult {
        schema_version: 1,
        provider: template.provider.clone(),
        applicable: true,
        required: template.required,
        status: if complete {
            ProviderStatus::Complete
        } else {
            ProviderStatus::Partial
        },
        complete,
        coverage: Some(Coverage {
            denominator_digest: template_coverage.denominator_digest.clone(),
            expected,
            examined,
            gaps: gaps.clone(),
        }),
        findings: finding_refs,
        coverage_gaps: gaps,
        degradation: Vec::new(),
        details,
    };
    result
        .validate()
        .map_err(|error| invalid(format!("{who}: {error}")))?;
    Ok((
        result,
        PartsProgress {
            total,
            ingested,
            pending,
        },
    ))
}

/// Union of per-part semantic reviews: any unproven part (or an outstanding
/// part) leaves the axis unproven; otherwise findings > pass > not-applicable.
pub(super) fn merge_semantic_reviews(reviews: &[(u32, Value)], parts_pending: bool) -> Value {
    let axis = reviews
        .iter()
        .find_map(|(_, review)| review.get("axis").and_then(Value::as_str))
        .unwrap_or("");
    let statuses: Vec<&str> = reviews
        .iter()
        .filter_map(|(_, review)| review.get("status").and_then(Value::as_str))
        .collect();
    let status = if parts_pending || statuses.contains(&"unproven") {
        "unproven"
    } else if statuses.contains(&"findings") {
        "findings"
    } else if statuses.contains(&"pass") {
        "pass"
    } else {
        "not-applicable"
    };
    let mut reasons = reviews
        .iter()
        .map(|(number, review)| {
            format!(
                "part {number}: {}",
                review.get("reason").and_then(Value::as_str).unwrap_or("")
            )
        })
        .collect::<Vec<_>>();
    if parts_pending {
        reasons.push("some packet parts are not yet reviewed".to_owned());
    }
    let sources = reviews
        .iter()
        .flat_map(|(_, review)| {
            review
                .get("sources")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    json!({"axis": axis, "status": status, "reason": reasons.join("; "), "sources": sources})
}

/// Union of per-part change-risk records: the most severe reversibility wins
/// (`one-way` > `unknown` > `reversible`), reasons and evidence concatenate.
pub(super) fn merge_change_risks(risks: &[(u32, Value)]) -> Value {
    let reversibilities: Vec<&str> = risks
        .iter()
        .filter_map(|(_, risk)| risk.get("reversibility").and_then(Value::as_str))
        .collect();
    let reversibility = if reversibilities.contains(&"one-way") {
        "one-way"
    } else if reversibilities.contains(&"unknown") {
        "unknown"
    } else {
        "reversible"
    };
    let join = |field: &str| {
        let mut seen = Vec::new();
        for (_, risk) in risks {
            if let Some(text) = risk.get(field).and_then(Value::as_str) {
                if !seen.contains(&text) {
                    seen.push(text);
                }
            }
        }
        seen.join("; ")
    };
    let evidence = |field: &str| {
        let mut out: Vec<Value> = Vec::new();
        for (_, risk) in risks {
            for item in risk
                .get(field)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if !out.contains(item) {
                    out.push(item.clone());
                }
            }
        }
        out
    };
    json!({
        "reversibility": reversibility,
        "blastRadius": join("blastRadius"),
        "reason": join("reason"),
        "beforeEvidence": evidence("beforeEvidence"),
        "afterEvidence": evidence("afterEvidence"),
    })
}

/// Loads and verifies every lens receipt (optionally only `only`'s). A
/// partitioned provider's `<provider>.part-NNNN.json` receipts are each
/// verified independently (MAC, epoch, plan binding, result digest) and then
/// merged into one provider-level result.
pub(super) fn bound_packet_ownership(
    run_dir: &Path,
    plan: &Value,
    execution: &ExecutionReport,
    provider: &str,
) -> Result<BTreeMap<u32, ReasoningInvocation>, AuditError> {
    let dir = run_dir.join(LENS_PACKET_DIR);
    let single = dir.join(format!("{provider}.json"));
    let parts = part_packet_files(&dir, provider);
    if single.is_file() && !parts.is_empty() {
        return Err(invalid(format!(
            "lens packets for {provider} mix whole-lens & part packets"
        )));
    }
    let files = if single.is_file() {
        vec![(0, single)]
    } else {
        parts
    };
    let mut ownership = BTreeMap::new();
    let mut identities = BTreeSet::new();
    let mut total = None;
    for (number, file) in files {
        let work = parse_packet(&file)?;
        let request = &work.request;
        request.validate().map_err(invalid)?;
        if work.provider_id != provider
            || request.provider_id != provider
            || work.status != "pending-host"
            || request.plan_digest != execution.plan_digest
            || request.inventory_generation != execution.generation
            || request.inventory_digest != execution.inventory_digest
            || request.plan_signature != execution.plan_signature.clone().unwrap_or_default()
            || request.request_id != expected_request_id(&work)?
        {
            return Err(invalid(format!(
                "lens packet for {provider} differs from frozen request binding"
            )));
        }
        match request.part() {
            Some(part) if number > 0 && part.number == number && number <= part.total => {
                if total.is_some_and(|total| total != part.total) {
                    return Err(invalid("logical packet parts disagree on total"));
                }
                total = Some(part.total);
            }
            None if number == 0 => {}
            _ => return Err(invalid("logical packet part identity is invalid")),
        }
        if (request.packet.pointer("/part/kind").and_then(Value::as_str)
            == Some("candidate-context")
            || request
                .packet
                .pointer("/excerptCoverage/basis")
                .and_then(Value::as_str)
                == Some("candidate-context"))
            && !super::super::candidate_routing::is_candidate_part(request)
        {
            return Err(invalid(
                "logical candidate continuation has invalid role or source shape",
            ));
        }
        verify_review_binding(
            run_dir,
            plan,
            provider,
            &request.packet,
            &request.denominator_paths,
        )?;
        if let Some(configuration) = plan
            .pointer("/nativePlan/plan/providers")
            .and_then(Value::as_array)
            .and_then(|providers| {
                providers
                    .iter()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(provider))
            })
            .and_then(|entry| entry.get("configuration"))
        {
            if configuration
                .get("denominatorDigest")
                .and_then(Value::as_str)
                != Some(request.denominator_digest.as_str())
                || configuration
                    .get("denominatorCount")
                    .and_then(Value::as_u64)
                    != Some(request.denominator_count)
            {
                return Err(invalid(
                    "logical packet denominator differs from frozen provider",
                ));
            }
        }
        if let Some(context) = request
            .packet
            .get("candidateContext")
            .filter(|context| !context.is_null())
        {
            let candidates: Vec<ScannerCandidate> = serde_json::from_value(context.clone())
                .map_err(|error| invalid(error.to_string()))?;
            for candidate in candidates {
                if super::super::candidate_routing::target_provider(&candidate).as_deref()
                    != Some(provider)
                    || !identities.insert((candidate.provider, candidate.finding_id))
                {
                    return Err(invalid(
                        "duplicate or misrouted candidate ownership in logical packets",
                    ));
                }
            }
        }
        if ownership.insert(number, work.request).is_some() {
            return Err(invalid("duplicate logical packet part"));
        }
    }
    if let Some(total) = total {
        if ownership.len() != total as usize
            || !(1..=total).all(|number| ownership.contains_key(&number))
        {
            return Err(invalid("logical packet manifest is missing a continuation"));
        }
    }
    if ownership.is_empty() {
        return Err(invalid(format!("no logical packets for {provider}")));
    }
    Ok(ownership)
}

pub(super) fn verify_result_packet(
    request: &ReasoningInvocation,
    result: &ProviderResult,
) -> Result<(), AuditError> {
    let digest = canonical_digest(&request.packet).map_err(|error| invalid(error.to_string()))?;
    if result
        .details
        .get("ingest")
        .and_then(|ingest| ingest.get("packetDigest"))
        .and_then(Value::as_str)
        != Some(digest.as_str())
        || result
            .details
            .get("executionReceipt")
            .and_then(|receipt| receipt.get("requestId"))
            .and_then(Value::as_str)
            != Some(request.request_id.as_str())
        || result.coverage.as_ref().is_none_or(|coverage| {
            coverage.denominator_digest != request.denominator_digest
                || coverage.expected != request.denominator_count
        })
    {
        return Err(invalid(
            "ingested result does not correspond to its bound logical packet",
        ));
    }
    if let Some(part) = request.part() {
        if result
            .details
            .get("packetCoverage")
            .and_then(|coverage| coverage.pointer("/part/number"))
            .and_then(Value::as_u64)
            != Some(u64::from(part.number))
            || result
                .details
                .get("packetCoverage")
                .and_then(|coverage| coverage.pointer("/part/total"))
                .and_then(Value::as_u64)
                != Some(u64::from(part.total))
        {
            return Err(invalid(
                "ingested result changes logical packet part identity",
            ));
        }
    }
    if super::super::candidate_routing::is_candidate_part(request) {
        let detail = result
            .details
            .get("packetCoverage")
            .ok_or_else(|| invalid("candidate part has no packet coverage"))?;
        if result
            .coverage
            .as_ref()
            .is_none_or(|coverage| coverage.examined != 0)
            || detail.get("basis").and_then(Value::as_str) != Some("candidate-context")
            || [
                "examinedPaths",
                "chunkedPaths",
                "omittedPaths",
                "truncatedPaths",
            ]
            .iter()
            .any(|field| detail.get(field) != Some(&json!([])))
        {
            return Err(invalid(
                "candidate continuation cannot claim source coverage",
            ));
        }
    }
    Ok(())
}

pub(super) fn load_receipts(
    run_dir: &Path,
    plan: &Value,
    execution: &ExecutionReport,
    only: Option<&str>,
) -> Result<Vec<LoadedReceipt>, AuditError> {
    let dir = run_dir.join(LENS_RECEIPT_DIR);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let plan_epoch = plan
        .pointer("/epoch/digest")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("lens receipts are present but the run records no epoch"))?;
    let (key, digest) = load_epoch(run_dir)?;
    if digest != plan_epoch {
        return Err(invalid(
            "epoch key does not match the epoch recorded in plan.json",
        ));
    }
    let mut files = fs::read_dir(&dir)
        .map_err(|error| io(error, "could not list lens receipts"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".json") && !name.starts_with('.'))
        })
        .collect::<Vec<_>>();
    files.sort();
    let mut singles: Vec<LoadedReceipt> = Vec::new();
    let mut grouped: BTreeMap<String, Vec<(u32, u32, ProviderResult)>> = BTreeMap::new();
    let mut ownership = BTreeMap::new();
    for file in files {
        let value = read_json(&file)?;
        let provider = value
            .get("provider")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(format!("{} names no provider", file.display())))?
            .to_owned();
        if only.is_some_and(|only| only != provider) {
            continue;
        }
        if !ownership.contains_key(&provider) {
            ownership.insert(
                provider.clone(),
                bound_packet_ownership(run_dir, plan, execution, &provider)?,
            );
        }
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let part = value
            .get("part")
            .filter(|part| !part.is_null())
            .map(|part| {
                (
                    part.get("number").and_then(Value::as_u64),
                    part.get("total").and_then(Value::as_u64),
                )
            });
        let result: ProviderResult =
            serde_json::from_value(value.get("result").cloned().unwrap_or(Value::Null))
                .map_err(|error| invalid(format!("{}: {error}", file.display())))?;
        match part {
            None => {
                if name != format!("{provider}.json") {
                    return Err(invalid(format!(
                        "{} is filed under the wrong provider",
                        file.display()
                    )));
                }
                verify_ingested(&provider, &result, &key, &digest, execution)?;
                let request = ownership[&provider]
                    .get(&0)
                    .ok_or_else(|| invalid("whole-lens receipt has no whole-lens packet"))?;
                verify_result_packet(request, &result)?;
                if super::super::pending_candidate_review_gaps(request, &result)
                    .map_err(invalid)?
                    .iter()
                    .any(|gap| !result.coverage_gaps.contains(gap))
                {
                    return Err(invalid("whole-lens result omits pending candidate gaps"));
                }
                singles.push(LoadedReceipt {
                    provider,
                    result,
                    parts: None,
                });
            }
            Some((Some(number), Some(total))) => {
                let (number, total) = match (u32::try_from(number), u32::try_from(total)) {
                    (Ok(number), Ok(total)) if number >= 1 && number <= total => (number, total),
                    _ => {
                        return Err(invalid(format!(
                            "{} records an invalid part number",
                            file.display()
                        )));
                    }
                };
                if name != format!("{provider}.part-{number:04}.json") {
                    return Err(invalid(format!(
                        "{} is filed under the wrong provider or part",
                        file.display()
                    )));
                }
                verify_ingested(&provider, &result, &key, &digest, execution)?;
                grouped
                    .entry(provider)
                    .or_default()
                    .push((number, total, result));
            }
            Some(_) => {
                return Err(invalid(format!(
                    "{} records an invalid part",
                    file.display()
                )));
            }
        }
    }
    for (provider, parts) in grouped {
        if singles.iter().any(|single| single.provider == provider) {
            return Err(invalid(format!(
                "lens receipts for {provider} mix a whole-lens receipt with part receipts"
            )));
        }
        let (result, progress) = merge_parts(&provider, parts, ownership.get(&provider))?;
        singles.push(LoadedReceipt {
            provider,
            result,
            parts: Some(progress),
        });
    }
    singles.sort_by(|left, right| left.provider.cmp(&right.provider));
    Ok(singles)
}

// ---------------------------------------------------------------------------
// Packet files and the part index
// ---------------------------------------------------------------------------

pub const LENS_INDEX_KIND: &str = "legion-lens-packet-index";

/// The `<provider>.index.json` for a partitioned provider: every part, its
/// packet digest and request id, and the paths homed in it. `None` for a
/// provider whose denominator fits one un-numbered packet.
pub(super) fn part_index(items: &[&PendingLensWork]) -> Result<Option<Value>, AuditError> {
    let Some(first) = items.first() else {
        return Ok(None);
    };
    if first.part().is_none() {
        return Ok(None);
    }
    let mut parts = Vec::new();
    for item in items {
        let Some(part) = item.part() else {
            return Err(invalid(format!(
                "{} mixes numbered and un-numbered packets",
                item.provider_id
            )));
        };
        let meta = item
            .request
            .packet
            .get("part")
            .cloned()
            .unwrap_or(Value::Null);
        let paths = meta.get("paths").cloned().unwrap_or(Value::Null);
        parts.push(json!({
            "part": part.number,
            "file": item.packet_file_name(),
            "packetDigest": canonical_digest(&item.request.packet)
                .map_err(|error| invalid(error.to_string()))?,
            "requestId": item.request.request_id,
            "pathCount": paths.as_array().map_or(0, Vec::len),
            "pathsDigest": meta.get("pathsDigest"),
            "paths": paths,
            "continuedPaths": meta.get("continuedPaths"),
            "chunkCount": item
                .request
                .packet
                .get("excerpts")
                .and_then(Value::as_array)
                .map_or(0, Vec::len),
            "omitted": item.request.packet.pointer("/excerptCoverage/omittedPaths"),
        }));
    }
    let meta = first
        .request
        .packet
        .get("part")
        .cloned()
        .unwrap_or(Value::Null);
    Ok(Some(json!({
        "schemaVersion": 1,
        "kind": LENS_INDEX_KIND,
        "provider": first.provider_id,
        "planDigest": first.request.plan_digest,
        "denominatorDigest": first.request.denominator_digest,
        "denominatorCount": first.request.denominator_count,
        "totalParts": items.len(),
        "requiredParts": meta.get("requiredParts"),
        "overCeiling": meta.get("overCeiling"),
        "parts": parts,
    })))
}

/// Per-provider status items for pending lens work, in the shape the CLI
/// reports (`provider`, `lensIds`, `status`, `packet`, `packetDigest`,
/// `planDigest`), plus for a partitioned provider `parts` (each with its
/// packet path, digest and path count), `partsTotal` and `index`. `packet` is
/// the single packet, or the first part, so existing consumers keep working.
/// `packet_dir` is where the packets were (or will be) written.
pub fn lens_packet_items(
    work: &[PendingLensWork],
    packet_dir: Option<&Path>,
) -> Result<Vec<Value>, AuditError> {
    let mut order: Vec<&str> = Vec::new();
    for item in work {
        if !order.contains(&item.provider_id.as_str()) {
            order.push(item.provider_id.as_str());
        }
    }
    let mut out = Vec::new();
    for provider in order {
        let items: Vec<&PendingLensWork> = work
            .iter()
            .filter(|item| item.provider_id == provider)
            .collect();
        let first = items[0];
        let path_of =
            |item: &PendingLensWork| packet_dir.map(|dir| dir.join(item.packet_file_name()));
        let digest_of = |item: &PendingLensWork| {
            canonical_digest(&item.request.packet).map_err(|error| invalid(error.to_string()))
        };
        let mut entry = json!({
            "provider": first.provider_id,
            "lensIds": first.lens_ids,
            "status": "pending-host",
            "packet": path_of(first),
            "packetDigest": digest_of(first)?,
            "planDigest": first.request.plan_digest,
        });
        if first.part().is_some() {
            let mut listed = Vec::new();
            for item in items.iter().copied() {
                let meta = item
                    .request
                    .packet
                    .get("part")
                    .cloned()
                    .unwrap_or(Value::Null);
                listed.push(json!({
                    "part": item.part().map(|part| part.number),
                    "packet": path_of(item),
                    "packetDigest": digest_of(item)?,
                    "requestId": item.request.request_id,
                    "pathCount": meta.get("paths").and_then(Value::as_array).map_or(0, Vec::len),
                    "status": "pending-host",
                }));
            }
            let meta = first
                .request
                .packet
                .get("part")
                .cloned()
                .unwrap_or(Value::Null);
            entry["partsTotal"] = json!(items.len());
            entry["requiredParts"] = meta.get("requiredParts").cloned().unwrap_or(Value::Null);
            entry["overCeiling"] = meta.get("overCeiling").cloned().unwrap_or(Value::Null);
            entry["index"] =
                json!(packet_dir.map(|dir| dir.join(format!("{provider}.index.json"))));
            entry["parts"] = Value::Array(listed);
        }
        out.push(entry);
    }
    Ok(out)
}

/// Limits a lens packet set is gated against before the plan is frozen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LensSizeLimits {
    /// Largest estimated token count one seat (one packet part) may carry.
    pub seat_token_budget: u64,
    /// Most seats (packet parts, summed over every lens) the host can run.
    pub max_seats: u64,
}

/// Default per-seat token budget (estimated tokens of one seat, 150k).
pub const DEFAULT_SEAT_TOKEN_BUDGET: u64 = coverage_plan::DEFAULT_SEAT_TOKEN_BUDGET;

/// Default host child-agent cap (`CHILD_AGENTS_MAX` in the Audit manual).
pub const DEFAULT_MAX_SEATS: u64 = coverage_plan::WAVE_WIDTH;

/// Default total admission budget: estimated rendered input plus reserved output
/// across every call, including follow-ups, verification & retries. Cached input
/// is a subset of input; actual overruns reconcile without refunding spend.
pub const DEFAULT_RUN_TOKEN_BUDGET: u64 = coverage_plan::DEFAULT_RUN_TOKEN_BUDGET;

/// Default cap on seats across all waves.
pub const DEFAULT_MAX_TOTAL_SEATS: u64 = coverage_plan::DEFAULT_MAX_TOTAL_SEATS;

/// Estimated tokens for `bytes` of packet JSON. A labelled estimate
/// (bytes / 4), not a tokenizer count.
pub fn estimate_tokens(bytes: u64) -> u64 {
    bytes.div_ceil(4)
}

/// Per-lens packet size report for a pending-work set: packet bytes, estimated
/// tokens, parts and required seats, plus `violations` naming every lens part
/// over the per-seat budget (refusing), and `warnings` for a total seat count over
/// the host cap (waves, not refusal). Pure and
/// deterministic; `violations` is empty exactly when the set fits `limits`.
pub fn lens_size_report(work: &[PendingLensWork], limits: &LensSizeLimits) -> Value {
    let mut order: Vec<&str> = Vec::new();
    for item in work {
        if !order.contains(&item.provider_id.as_str()) {
            order.push(item.provider_id.as_str());
        }
    }
    let mut lenses = Vec::new();
    let mut violations = Vec::new();
    let mut total_seats = 0u64;
    let mut total_bytes = 0u64;
    for provider in order {
        let mut part_sizes: Vec<(u32, u64)> = Vec::new();
        for item in work.iter().filter(|item| item.provider_id == provider) {
            // Full delivered packet envelope: request/schema/contracts included.
            let bytes = serde_json::to_vec_pretty(item)
                .map(|bytes| bytes.len() as u64)
                .unwrap_or(0);
            part_sizes.push((item.part().map_or(1, |part| part.number), bytes));
        }
        let bytes: u64 = part_sizes.iter().map(|(_, bytes)| bytes).sum();
        let seats = part_sizes.len() as u64;
        let largest = part_sizes.iter().max_by_key(|(_, bytes)| *bytes);
        let largest_tokens = largest.map_or(0, |(_, bytes)| estimate_tokens(*bytes));
        for (number, part_bytes) in &part_sizes {
            let tokens = estimate_tokens(*part_bytes);
            if tokens > limits.seat_token_budget {
                violations.push(format!(
                    "{provider} part {number}: ~{tokens} estimated tokens exceeds the per-seat budget of {}",
                    limits.seat_token_budget
                ));
            }
        }
        total_seats += seats;
        total_bytes += bytes;
        lenses.push(json!({
            "provider": provider,
            "parts": seats,
            "requiredSeats": seats,
            "packetBytes": bytes,
            "estimatedTokens": estimate_tokens(bytes),
            "largestPartBytes": largest.map_or(0, |(_, bytes)| *bytes),
            "largestPartEstimatedTokens": largest_tokens,
        }));
    }
    // Seats run in waves, so a total over the child-agent cap costs time, not
    // correctness: warn. Only a part no single seat can read refuses the freeze.
    let mut warnings = Vec::new();
    if total_seats > limits.max_seats {
        warnings.push(format!(
            "{total_seats} seats required (one per packet part) exceeds the host child-agent cap of {}; dispatch in waves",
            limits.max_seats
        ));
    }
    json!({
        "estimateBasis": "estimate: packet JSON bytes / 4",
        "limits": {
            "seatTokenBudget": limits.seat_token_budget,
            "maxSeats": limits.max_seats,
        },
        "lenses": lenses,
        "requiredSeats": total_seats,
        "packetBytes": total_bytes,
        "estimatedTokens": estimate_tokens(total_bytes),
        "withinLimits": violations.is_empty(),
        "violations": violations,
        "warnings": warnings,
    })
}

/// Limits a bundled dispatch plan is gated against.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DispatchLimits {
    /// Largest estimated token count one seat may carry.
    pub seat_token_budget: u64,
    /// Seats per wave (`CHILD_AGENTS_MAX`).
    pub wave_width: u64,
    /// Estimated input + reserved output tokens across all calls, including retries.
    pub run_token_budget: u64,
    /// Seats across all waves; the plan refuses past it.
    pub max_total_seats: u64,
}

impl Default for DispatchLimits {
    fn default() -> Self {
        Self {
            seat_token_budget: DEFAULT_SEAT_TOKEN_BUDGET,
            wave_width: DEFAULT_MAX_SEATS,
            run_token_budget: DEFAULT_RUN_TOKEN_BUDGET,
            max_total_seats: DEFAULT_MAX_TOTAL_SEATS,
        }
    }
}

pub(super) fn bundle_share_bp(id: &str) -> u32 {
    lens_plan::COVERAGE_BUNDLES
        .iter()
        .chain(std::iter::once(&lens_plan::BUNDLE_ADJUDICATION))
        .find(|bundle| bundle.id == id)
        .map_or(0, |bundle| bundle.budget_share_bp)
}

pub(super) fn tier_rank(tier: &str) -> u8 {
    match tier {
        "judgment" => 0,
        "specialist" => 1,
        _ => 2,
    }
}

/// Exact top-level packet fields eligible for physical sharing. The complete
/// logical packet & digest remain unchanged for delivery/ingest verification.
pub const SHARED_PACKET_FIELDS: &[&str] = &[
    "excerpts",
    "binding",
    "reviewContext",
    "sourceSides",
    "inventoryRef",
    "triggerEvidence",
    "part",
    "excerptCoverage",
    "reportSchemaBody",
    "semanticReviewContract",
    "changeRiskContract",
];

pub fn compact_shared_packet(packet: &Value, shared: &Value) -> Result<Value, AuditError> {
    let fields = shared
        .as_object()
        .ok_or_else(|| invalid("shared packet context must be an object"))?;
    let mut compact = packet.clone();
    for (field, value) in fields {
        if !SHARED_PACKET_FIELDS.contains(&field.as_str()) || packet.get(field) != Some(value) {
            return Err(invalid(
                "shared context must preserve exact original packet fields",
            ));
        }
        compact[field] = json!({"$sharedContext":field});
    }
    Ok(compact)
}

/// Physical shared-context-v1 payload consumed by the trusted host. Sharing
/// requires exact excerpt arrays; other identical metadata is transported once.
pub fn shared_seat_payload(work: &[PendingLensWork]) -> Result<Option<Value>, AuditError> {
    if !(2..=8).contains(&work.len()) {
        return Ok(None);
    }
    let Some(excerpts) = work[0]
        .request
        .packet
        .get("excerpts")
        .filter(|value| value.is_array())
    else {
        return Ok(None);
    };
    let mechanical = |item: &PendingLensWork| {
        lens_plan::lens_id_for_provider(&item.provider_id) == Some("dead-file")
    };
    if work.iter().any(|item| {
        item.provider_id == ADJUDICATOR_PROVIDER_ID
            || mechanical(item) != mechanical(&work[0])
            || item.request.packet.get("excerpts") != Some(excerpts)
    }) {
        return Ok(None);
    }
    let mut shared = json!({"excerpts":excerpts});
    for field in SHARED_PACKET_FIELDS
        .iter()
        .copied()
        .filter(|field| *field != "excerpts")
    {
        let Some(value) = work[0]
            .request
            .packet
            .get(field)
            .filter(|value| !value.is_null())
        else {
            continue;
        };
        if work
            .iter()
            .all(|item| item.request.packet.get(field) == Some(value))
            && value.to_string().len() > json!({"$sharedContext":field}).to_string().len()
        {
            shared[field] = value.clone();
        }
    }
    let mut requests = Vec::new();
    let mut identities = BTreeSet::new();
    for item in work {
        if !identities.insert(item.request.request_id.as_str()) {
            return Err(invalid("duplicate request IDs in shared seat"));
        }
        let compact = compact_shared_packet(&item.request.packet, &shared)?;
        let lens = lens_plan::lens_id_for_provider(&item.provider_id);
        let mut request = json!({"requestId":item.request.request_id,"providerId":item.provider_id,"contract":item.request.contract,
            "planDigest":item.request.plan_digest,"packetDigest":canonical_digest(&item.request.packet).map_err(|error|invalid(error.to_string()))?,
            "packet":compact});
        // Preserve the signed per-lens schema in its packet & transport it
        // once. Legacy packets without it still need the generated schema.
        if item.request.packet["reportSchemaBody"].is_object() {
            request["findingSchemaRef"] = json!("packet.reportSchemaBody");
        } else {
            request["findingSchema"] = json!(lens.and_then(lens_schemas::lens_report_schema));
        }
        requests.push(request);
    }
    Ok(Some(
        json!({"sharedContext":shared,"sharedContextDigest":canonical_digest(&shared).map_err(|error|invalid(error.to_string()))?,"lenses":requests}),
    ))
}

pub(super) struct SeatDraft {
    pub(super) bundle: String,
    pub(super) tier: String,
    pub(super) part: u32,
    pub(super) members: Vec<usize>,
    pub(super) excerpt_bytes: u64,
    pub(super) request_bytes: u64,
    pub(super) model_input_bytes: u64,
    pub(super) shared_excerpt_bytes_saved: u64,
}

/// Stage prerequisites are frozen inputs, not successful empty reviews.
/// Keep unavailable candidate generation distinct from a checked empty set.
pub(super) fn stage_readiness_gap(item: &PendingLensWork) -> Option<&'static str> {
    let (field, unavailable, empty) = if item.provider_id == ADJUDICATOR_PROVIDER_ID {
        (
            "scannerCandidates",
            "scanner-candidates-unavailable",
            "scanner-candidates-empty",
        )
    } else if lens_plan::lens_id_for_provider(&item.provider_id) == Some("variant-analysis") {
        (
            "variantSeeds",
            "variant-seeds-unavailable",
            "variant-seeds-empty",
        )
    } else {
        return None;
    };
    match item.request.packet.get(field).and_then(Value::as_array) {
        None => Some(unavailable),
        Some(rows) if rows.is_empty() => Some(empty),
        Some(_) => None,
    }
}

pub(super) fn work_readiness_gap(item: &PendingLensWork) -> Option<&'static str> {
    if let Some(gap) = stage_readiness_gap(item) {
        return Some(gap);
    }
    if item.provider_id == ADJUDICATOR_PROVIDER_ID {
        // Nonempty candidates require staged work. Child packets carry their
        // signed evidence excerpts; missing source stays unknown & can use
        // runtime's verified audit.read_file tools. This is task readiness,
        // never excerpt-byte credit or proof source was delivered/reviewed.
        return None;
    }
    if item.provider_id == item.request.provider_id
        && super::super::candidate_routing::is_candidate_part(&item.request)
    {
        return None;
    }
    let has_source = item
        .request
        .packet
        .get("excerpts")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                row.get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|content| !content.trim().is_empty())
            })
        });
    (!has_source).then_some("selected-source-empty")
}

pub(super) fn draft_readiness_gap(
    draft: &SeatDraft,
    work: &[PendingLensWork],
) -> Option<&'static str> {
    draft
        .members
        .iter()
        .find_map(|position| work_readiness_gap(&work[*position]))
}

pub(super) fn breadth_drafts(
    mut pending: Vec<SeatDraft>,
    work: &[PendingLensWork],
    input_byte_limit: u64,
) -> Vec<SeatDraft> {
    // Group formation is already complete & independent of capacity. Each
    // round gives every affordable provider a turn before continuations.
    let mut ordered = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let mut represented = BTreeSet::new();
        let mut retained = Vec::new();
        let before = ordered.len();
        for draft in pending {
            let eligible = draft.model_input_bytes <= input_byte_limit
                && draft_readiness_gap(&draft, work).is_none();
            let introduces_provider = draft
                .members
                .iter()
                .any(|position| !represented.contains(work[*position].provider_id.as_str()));
            if eligible && introduces_provider {
                for position in &draft.members {
                    represented.insert(work[*position].provider_id.as_str());
                }
                ordered.push(draft);
            } else {
                retained.push(draft);
            }
        }
        if ordered.len() == before {
            ordered.extend(retained);
            break;
        }
        pending = retained;
    }
    ordered
}

/// Bundled dispatch plan for a pending-work set: lens packets that read the
/// same excerpt part (same bundle, part number, review set, mode) share one
/// seat answering every lens using the host's shared-context-v1 encoding,
/// writing one result file per provider. Seats are ordered judgment tier
/// first and scheduled in waves of `wave_width`. The plan refuses (a
/// `violations` entry) when a seat exceeds the seat budget, the run exceeds
/// its estimated token budget, or the run needs more than `max_total_seats`
/// seats, and reports how far over each bundle is. Pure and deterministic.
///
/// `estimatedTokens` counts canonical prompt, system & schema once, plus output
/// reserve; serialized host-envelope bytes remain separate diagnostics. Exact shared
/// excerpts are charged once only when the host consumes that encoding.
/// Bytes / 2 is an empirical estimate, not a provider bound; each physical call preflights again.
pub(crate) fn dispatch_output_tokens(seat_token_budget: u64) -> u64 {
    crate::next::DEFAULT_OUTPUT_TOKENS.min((seat_token_budget / 4).max(1))
}

/// A short single-lens review needs a 1000-token output opportunity when its
/// frozen ceiling permits it. Shared calls retain this opportunity per lens.
pub(crate) fn minimum_output_tokens(output_ceiling: u64, lenses: usize) -> u64 {
    output_ceiling
        .min(1000)
        .saturating_mul(lenses.max(1) as u64)
}

/// Largest actual output cap fitting this physical request. This empirical
/// input estimate is not a provider bound; physical reservation stays whole.
pub(crate) fn fitting_output_tokens(
    per_call: u64,
    output_ceiling: u64,
    model_input_bytes: u64,
    minimum_output: u64,
) -> Option<u64> {
    let output = physical_planning_limit(per_call)
        .saturating_sub(crate::next::estimated_request_tokens(model_input_bytes, 0))
        .min(output_ceiling);
    (output > 0 && output >= minimum_output).then_some(output)
}

pub(crate) fn physical_planning_limit(per_call: u64) -> u64 {
    // Reserve tokenization/host overhead headroom without reducing the
    // physical ledger allowance. Actual host usage still reconciles to cap.
    per_call.saturating_sub((per_call * 15 / 100).min(1500))
}

/// Largest model-visible input estimate that fits dispatch after its
/// meaningful single-lens output floor & host/tokenization headroom. Dispatch
/// chooses the largest fitting actual output cap up to its frozen ceiling.
pub(crate) fn physical_planning_input_bytes(per_call: u64) -> u64 {
    physical_planning_limit(per_call)
        .saturating_sub(minimum_output_tokens(dispatch_output_tokens(per_call), 1))
        .saturating_mul(crate::next::MODEL_INPUT_BYTES_PER_TOKEN)
}

pub fn lens_dispatch_plan(work: &[PendingLensWork], limits: &DispatchLimits) -> Value {
    lens_dispatch_plan_checked(work, limits).unwrap_or_else(|error| {
        json!({
            "schemaVersion": 1,
            "kind": "legion-lens-dispatch",
            "status": "incomplete",
            "withinLimits": false,
            "error": error.to_string(),
            "violations": [format!("source admission failed: {error}")],
            "seats": [],
        })
    })
}

/// Integrity failures are errors, never budget violations an override can waive.
pub fn lens_dispatch_plan_checked(
    work: &[PendingLensWork],
    limits: &DispatchLimits,
) -> Result<Value, AuditError> {
    let mut sizer = crate::review_runtime::InitialRequestSizer::default();
    sizer.with_operation(|sizer| Ok(lens_dispatch_plan_with_sizer(work, limits, sizer)))
}
