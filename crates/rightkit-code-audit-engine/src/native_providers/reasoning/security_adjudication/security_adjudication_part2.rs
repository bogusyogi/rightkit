use super::*;

pub(super) fn evaluate_internal(
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    submitted: &[Value],
) -> Result<(AdjudicationOutcome, Vec<Requirement>), SecurityAdjudicationError> {
    let parent = plan.parent_packet_digest.as_str();
    validate_candidate_ids(candidates)?;
    let mut by_id: BTreeMap<&str, &ScannerCandidate> = BTreeMap::new();
    for candidate in candidates {
        by_id
            .entry(candidate.finding_id.as_str())
            .or_insert(candidate);
    }
    let clusters: BTreeMap<&str, &Cluster> = plan
        .clusters
        .iter()
        .map(|cluster| (cluster.cluster_id.as_str(), cluster))
        .collect();
    let mut batch_of: BTreeMap<&str, &str> = BTreeMap::new();
    for batch in &plan.batches {
        for cluster_id in &batch.cluster_ids {
            if let Some(cluster) = clusters.get(cluster_id.as_str()) {
                for member in &cluster.member_ids {
                    batch_of.insert(member.as_str(), batch.batch_id.as_str());
                }
            }
        }
    }

    // Partition the submission by stage.
    let mut batch_values: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    let mut spot_values: Vec<&Value> = Vec::new();
    let mut individual_values: Vec<&Value> = Vec::new();
    let mut confirmation_values: Vec<&Value> = Vec::new();
    let mut submitted_keys = BTreeSet::new();
    for (index, value) in submitted.iter().enumerate() {
        let id = value
            .get("candidateId")
            .and_then(Value::as_str)
            .ok_or(SecurityAdjudicationError::MissingCandidateId(index))?
            .to_owned();
        if !by_id.contains_key(id.as_str()) {
            return Err(SecurityAdjudicationError::UnknownCandidate { index, id });
        }
        let malformed = |reason: &str| SecurityAdjudicationError::MalformedVerdict {
            id: id.clone(),
            reason: reason.to_owned(),
        };
        let stage = value.get("stage").and_then(Value::as_str);
        if !submitted_keys.insert((stage, id.clone())) {
            return Err(SecurityAdjudicationError::DuplicateVerdict { index, id });
        }
        match stage {
            Some(STAGE_BATCH) => {
                let batch_id = value
                    .get("batchId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| malformed("batch verdict requires batchId"))?;
                let batch = plan
                    .batches
                    .iter()
                    .find(|batch| batch.batch_id == batch_id)
                    .ok_or_else(|| malformed("batch verdict names an unknown batch"))?;
                let representatives = batch
                    .cluster_ids
                    .iter()
                    .filter_map(|id| clusters.get(id.as_str()))
                    .map(|cluster| cluster.representative_id.as_str())
                    .collect::<BTreeSet<_>>();
                if !representatives.contains(id.as_str()) {
                    return Err(malformed(
                        "batch verdict must name a representative in this batch",
                    ));
                }
                if batch_values
                    .get(batch.batch_id.as_str())
                    .is_some_and(|values| {
                        values.iter().any(|value| {
                            value.get("candidateId").and_then(Value::as_str) == Some(id.as_str())
                        })
                    })
                {
                    return Err(SecurityAdjudicationError::DuplicateVerdict { index, id });
                }
                batch_values
                    .entry(batch.batch_id.as_str())
                    .or_default()
                    .push(value);
            }
            Some(STAGE_SPOT_CHECK) => spot_values.push(value),
            Some(STAGE_INDIVIDUAL) => individual_values.push(value),
            Some(STAGE_CONFIRMATION) => confirmation_values.push(value),
            Some(_) => return Err(malformed("unknown adjudication stage")),
            None => return Err(malformed("verdict requires its stage")),
        }
    }

    let mut outstanding: Vec<String> = Vec::new();
    let mut superseded: Vec<String> = Vec::new();
    let mut requirements: Vec<Requirement> = Vec::new();

    // Stage 1: batches. A batch is adjudicated only once every cluster
    // representative has its verdict.
    let mut batch_rows: BTreeMap<&str, Vec<SecurityVerdict>> = BTreeMap::new();
    let mut batches_ingested = 0usize;
    for batch in &plan.batches {
        let batch_digest = digest_of(&batch.packet)?;
        let batch_clusters = batch
            .cluster_ids
            .iter()
            .filter_map(|id| clusters.get(id.as_str()).copied().cloned())
            .collect::<Vec<_>>();
        let values = batch_values
            .get(batch.batch_id.as_str())
            .cloned()
            .unwrap_or_default();
        let mut present = BTreeSet::new();
        for value in &values {
            if let Some(id) = value.get("candidateId").and_then(Value::as_str) {
                check_binding(value, id, &batch.item_id, &batch_digest)?;
                present.insert(id.to_owned());
            }
        }
        let missing = batch_clusters
            .iter()
            .filter(|cluster| !present.contains(&cluster.representative_id))
            .count();
        if missing > 0 {
            outstanding.push(outstanding_batch(&batch.batch_id, missing));
            continue;
        }
        let members = batch_clusters
            .iter()
            .flat_map(|cluster| cluster.member_ids.iter())
            .filter_map(|id| by_id.get(id.as_str()).copied().cloned())
            .collect::<Vec<_>>();
        let verdicts = values
            .iter()
            .map(|value| (*value).clone())
            .collect::<Vec<_>>();
        let rows = adjudicate_scanner_candidates_scoped(
            &members,
            &verdicts,
            parent,
            batch.context_policy,
            &AdjudicationScope::Batch {
                batch,
                clusters: &batch_clusters,
            },
        )?;
        batches_ingested += 1;
        batch_rows.insert(batch.batch_id.as_str(), rows);
    }

    // Stage 2a: spot-checks of routine dismissals, per batch.
    let mut spot_required: BTreeMap<String, String> = BTreeMap::new();
    for batch in &plan.batches {
        let Some(rows) = batch_rows.get(batch.batch_id.as_str()) else {
            continue;
        };
        let mut pool = Vec::new();
        for row in rows {
            let Some(candidate) = by_id.get(row.candidate_id.as_str()).copied() else {
                continue;
            };
            if row.verdict.is_dismissal() && individual_reason(candidate, row.verdict).is_none() {
                pool.push(row.candidate_id.clone());
            }
        }
        pool.sort();
        let all = rows.iter().collect::<Vec<_>>();
        for id in spot_check_selection(parent, &batch.batch_id, &all, &pool)? {
            spot_required.insert(id, batch.batch_id.clone());
        }
    }
    let spot_wanted = spot_required.keys().cloned().collect::<BTreeSet<_>>();
    let spot_rows = validate_stage(
        STAGE_SPOT_CHECK,
        &spot_wanted,
        &spot_values,
        &by_id,
        parent,
        &mut superseded,
    )?;
    let mut voided: BTreeSet<String> = BTreeSet::new();
    for (id, batch_id) in &spot_required {
        match spot_rows.get(id) {
            Some(row) if !row.verdict.is_dismissal() => {
                voided.insert(batch_id.clone());
            }
            Some(_) => {}
            None => {}
        }
        requirements.push(Requirement {
            stage: STAGE_SPOT_CHECK,
            candidate_id: id.clone(),
            reason: "seeded spot-check of a routine dismissal".to_owned(),
            batch_id: Some(batch_id.clone()),
            satisfied: spot_rows.contains_key(id),
        });
        if !spot_rows.contains_key(id) {
            outstanding.push(outstanding_stage(STAGE_SPOT_CHECK, id));
        }
    }

    // Stage 2b: individual review of high-risk or uncertain dismissals, and a
    // one-candidate-per-context rerun of every voided batch.
    let mut individual_required: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
    for batch in &plan.batches {
        let Some(rows) = batch_rows.get(batch.batch_id.as_str()) else {
            continue;
        };
        let void = voided.contains(&batch.batch_id);
        for row in rows {
            let Some(candidate) = by_id.get(row.candidate_id.as_str()).copied() else {
                continue;
            };
            let reason = if void {
                Some("voided-batch")
            } else {
                individual_reason(candidate, row.verdict)
            };
            if let Some(reason) = reason {
                individual_required.insert(
                    row.candidate_id.clone(),
                    (reason.to_owned(), Some(batch.batch_id.clone())),
                );
            }
        }
    }
    let individual_wanted = individual_required.keys().cloned().collect::<BTreeSet<_>>();
    let individual_rows = validate_stage(
        STAGE_INDIVIDUAL,
        &individual_wanted,
        &individual_values,
        &by_id,
        parent,
        &mut superseded,
    )?;
    for (id, (reason, batch_id)) in &individual_required {
        let satisfied = individual_rows.contains_key(id);
        requirements.push(Requirement {
            stage: STAGE_INDIVIDUAL,
            candidate_id: id.clone(),
            reason: reason.clone(),
            batch_id: batch_id.clone(),
            satisfied,
        });
        if !satisfied {
            outstanding.push(outstanding_individual(id, reason));
        }
    }

    // Stage 3: confirmation of every surviving verdict, wherever it came from.
    // `first` is the verdict a candidate stands on before confirmation.
    let mut first: BTreeMap<String, SecurityVerdict> = BTreeMap::new();
    // Rows that stand on the batch verdict alone, and so only count once the
    // batch's spot-checks are all in.
    let mut batch_standing: BTreeSet<String> = BTreeSet::new();
    for batch in &plan.batches {
        let Some(rows) = batch_rows.get(batch.batch_id.as_str()) else {
            continue;
        };
        for row in rows {
            if let Some(individual) = individual_rows.get(&row.candidate_id) {
                let mut individual = individual.clone();
                individual.cluster_id = row.cluster_id.clone();
                individual.verdict_digest = String::new();
                individual.verdict_digest = digest_of(&individual)?;
                first.insert(row.candidate_id.clone(), individual);
            } else if !individual_required.contains_key(&row.candidate_id) {
                first.insert(row.candidate_id.clone(), row.clone());
                batch_standing.insert(row.candidate_id.clone());
            }
        }
    }
    let confirmation_wanted = first
        .iter()
        .filter(|(_, row)| row.verdict.needs_confirmation())
        .map(|(id, _)| id.clone())
        .collect::<BTreeSet<_>>();
    let confirmation_rows = validate_stage(
        STAGE_CONFIRMATION,
        &confirmation_wanted,
        &confirmation_values,
        &by_id,
        parent,
        &mut superseded,
    )?;
    let mut contested = Vec::new();
    for id in &confirmation_wanted {
        let satisfied = confirmation_rows.contains_key(id);
        requirements.push(Requirement {
            stage: STAGE_CONFIRMATION,
            candidate_id: id.clone(),
            reason: "single-candidate confirmation of a surviving verdict".to_owned(),
            batch_id: batch_of.get(id.as_str()).map(|batch| (*batch).to_owned()),
            satisfied,
        });
        match confirmation_rows.get(id) {
            None => outstanding.push(outstanding_stage(STAGE_CONFIRMATION, id)),
            Some(row) if !row.verdict.needs_confirmation() => {
                contested.push(id.clone());
                outstanding.push(outstanding_contested(id));
            }
            Some(_) => {}
        }
    }

    // Final rows: a candidate counts only through a verdict that has passed
    // every stage it requires.
    let unchecked_batches = requirements
        .iter()
        .filter(|requirement| requirement.stage == STAGE_SPOT_CHECK && !requirement.satisfied)
        .filter_map(|requirement| requirement.batch_id.clone())
        .collect::<BTreeSet<_>>();
    let mut finals: BTreeMap<String, SecurityVerdict> = BTreeMap::new();
    for (id, row) in &first {
        let unchecked = batch_standing.contains(id)
            && batch_of
                .get(id.as_str())
                .is_some_and(|batch| unchecked_batches.contains(*batch));
        if unchecked {
            continue;
        }
        if confirmation_wanted.contains(id) {
            if let Some(confirmed) = confirmation_rows
                .get(id)
                .filter(|confirmed| confirmed.verdict.needs_confirmation())
            {
                let mut confirmed = confirmed.clone();
                confirmed.cluster_id = row.cluster_id.clone();
                confirmed.verdict_digest = String::new();
                confirmed.verdict_digest = digest_of(&confirmed)?;
                finals.insert(id.clone(), confirmed);
            }
        } else {
            finals.insert(id.clone(), row.clone());
        }
    }
    let ordered = candidates
        .iter()
        .filter_map(|candidate| finals.remove(candidate.finding_id.as_str()))
        .collect::<Vec<_>>();

    let triaged = plan
        .auto_triaged
        .iter()
        .map(|entry| entry.candidate_id.as_str())
        .collect::<BTreeSet<_>>();
    let mut accounted = ordered
        .iter()
        .map(|row| row.candidate_id.as_str())
        .collect::<BTreeSet<_>>();
    accounted.extend(triaged.iter().copied());
    let unaccounted = candidates
        .iter()
        .filter(|candidate| !accounted.contains(candidate.finding_id.as_str()))
        .count();
    let expected_count = |stage: &str| {
        requirements
            .iter()
            .filter(|requirement| requirement.stage == stage)
            .count()
    };
    let ingested_count = |stage: &str| {
        requirements
            .iter()
            .filter(|requirement| requirement.stage == stage && requirement.satisfied)
            .count()
    };
    let voided_batches = voided.into_iter().collect::<Vec<_>>();
    let ledger = AdjudicationLedger {
        batches: StageCount {
            expected: plan.batches.len(),
            ingested: batches_ingested,
        },
        confirmations: StageCount {
            expected: expected_count(STAGE_CONFIRMATION),
            ingested: ingested_count(STAGE_CONFIRMATION),
        },
        spot_checks: StageCount {
            expected: expected_count(STAGE_SPOT_CHECK),
            ingested: ingested_count(STAGE_SPOT_CHECK),
        },
        individual_reviews: StageCount {
            expected: expected_count(STAGE_INDIVIDUAL),
            ingested: ingested_count(STAGE_INDIVIDUAL),
        },
        auto_triaged: plan.auto_triaged.len(),
        adjudicated: ordered.len(),
        voided_batches,
        contested,
        superseded,
        complete: outstanding.is_empty() && unaccounted == 0,
        outstanding,
    };
    Ok((
        AdjudicationOutcome {
            verdicts: ordered,
            auto_triaged: plan.auto_triaged.clone(),
            ledger,
        },
        requirements,
    ))
}

/// Every single-candidate adjudication the submission so far requires, with
/// its isolated work item. Batches come first; call again after each round of
/// verdicts, because spot-check disagreements and survivors from individual
/// reviews create more required items.
pub fn required_items(
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    submitted: &[Value],
) -> Result<Vec<StageItem>, SecurityAdjudicationError> {
    let (_, requirements) = evaluate_internal(plan, candidates, submitted)?;
    validate_candidate_ids(candidates)?;
    let mut by_id: BTreeMap<&str, &ScannerCandidate> = BTreeMap::new();
    for candidate in candidates {
        by_id
            .entry(candidate.finding_id.as_str())
            .or_insert(candidate);
    }
    requirements
        .into_iter()
        .map(|requirement| {
            let candidate = by_id
                .get(requirement.candidate_id.as_str())
                .copied()
                .ok_or_else(|| SecurityAdjudicationError::CandidateSetup {
                    id: requirement.candidate_id.clone(),
                    reason: "required item names an unknown candidate".to_owned(),
                })?;
            Ok(StageItem {
                stage: requirement.stage.to_owned(),
                reason: requirement.reason,
                batch_id: requirement.batch_id,
                satisfied: requirement.satisfied,
                item: stage_item(candidate, &plan.parent_packet_digest, requirement.stage)?,
            })
        })
        .collect()
}

pub(super) fn items_of_stage(
    stage: &str,
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    submitted: &[Value],
) -> Result<Vec<StageItem>, SecurityAdjudicationError> {
    Ok(required_items(plan, candidates, submitted)?
        .into_iter()
        .filter(|item| item.stage == stage)
        .collect())
}

/// Single-candidate confirmations of every surviving batch or individual verdict.
pub fn confirmation_items(
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    submitted: &[Value],
) -> Result<Vec<StageItem>, SecurityAdjudicationError> {
    items_of_stage(STAGE_CONFIRMATION, plan, candidates, submitted)
}

/// The digest-seeded spot-checks of routine dismissals.
pub fn spot_check_items(
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    submitted: &[Value],
) -> Result<Vec<StageItem>, SecurityAdjudicationError> {
    items_of_stage(STAGE_SPOT_CHECK, plan, candidates, submitted)
}

/// Individual review: high-risk or uncertain dismissals and voided-batch reruns.
pub fn individual_review_items(
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    submitted: &[Value],
) -> Result<Vec<StageItem>, SecurityAdjudicationError> {
    items_of_stage(STAGE_INDIVIDUAL, plan, candidates, submitted)
}
