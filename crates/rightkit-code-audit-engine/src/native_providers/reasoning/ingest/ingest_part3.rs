use super::*;

pub(super) fn lens_dispatch_plan_with_sizer(
    work: &[PendingLensWork],
    limits: &DispatchLimits,
    sizer: &mut crate::review_runtime::InitialRequestSizer,
) -> Value {
    let output_ceiling = dispatch_output_tokens(limits.seat_token_budget);
    let input_byte_limit = physical_planning_input_bytes(limits.seat_token_budget);
    let mut drafts: Vec<SeatDraft> = Vec::new();
    let mut by_key: BTreeMap<String, usize> = BTreeMap::new();
    let mut sampled = false;
    let mut unshared_request_bytes = 0u64;
    let mut planning_errors = Vec::new();
    for (position, item) in work.iter().enumerate() {
        let packet = &item.request.packet;
        let excerpt_bytes = packet
            .get("excerpts")
            .filter(|value| !value.is_null())
            .and_then(|value| serde_json::to_vec(value).ok())
            .map_or(0, |bytes| bytes.len() as u64);
        let sizes = match sizer.request_sizes(std::slice::from_ref(item)) {
            Ok(sizes) => sizes,
            Err(error) => {
                planning_errors.push(format!(
                    "{} initial request cannot render: {error}",
                    item.provider_id
                ));
                crate::review_runtime::RequestSizes {
                    host_envelope_bytes: u64::MAX,
                    model_visible_input_bytes: u64::MAX,
                }
            }
        };
        let request_bytes = sizes.host_envelope_bytes;
        let model_input_bytes = sizes.model_visible_input_bytes;
        unshared_request_bytes = unshared_request_bytes.saturating_add(request_bytes);
        let adjudicator = item.provider_id == ADJUDICATOR_PROVIDER_ID;
        let bundle = packet
            .pointer("/lensPlan/bundle/id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                if adjudicator {
                    lens_plan::BUNDLE_ADJUDICATION.id.to_owned()
                } else {
                    format!("X:{}", item.provider_id)
                }
            });
        let tier = packet
            .pointer("/lensPlan/bundle/tier")
            .and_then(Value::as_str)
            .unwrap_or("judgment")
            .to_owned();
        let part = item.part().map_or(1, |part| part.number);
        let coverage = packet.get("excerptCoverage");
        if coverage
            .and_then(|value| value.get("coverageMode"))
            .and_then(Value::as_str)
            == Some(coverage_plan::MODE_RISK_SAMPLED)
        {
            sampled = true;
        }
        // Physical sharing crosses historical bundle boundaries only when
        // exact raw excerpts match & executor routes are compatible.
        let route = if lens_plan::lens_id_for_provider(&item.provider_id) == Some("dead-file") {
            "mechanical"
        } else {
            "semantic"
        };
        let excerpt_digest = canonical_digest(&packet["excerpts"]).unwrap_or_default();
        let key = if excerpt_bytes > 0 && !adjudicator && work_readiness_gap(item).is_none() {
            format!("{route}|{excerpt_digest}")
        } else {
            format!("solo|{}|{part}|{position}", item.provider_id)
        };
        let merge = by_key.get(&key).copied().and_then(|index| {
            let mut members = drafts[index].members.clone();
            members.push(position);
            let items = members
                .iter()
                .map(|position| work[*position].clone())
                .collect::<Vec<_>>();
            // Strict physical compatibility, not merely equal path counts.
            let sizes = sizer.shared_request_sizes(&items).ok()??;
            if sizes.host_envelope_bytes > crate::review_runtime::MAX_REQUEST_BYTES as u64 {
                return None;
            }
            fitting_output_tokens(
                limits.seat_token_budget,
                output_ceiling,
                sizes.model_visible_input_bytes,
                minimum_output_tokens(output_ceiling, members.len()).max(
                    items
                        .iter()
                        .map(|item| {
                            super::super::candidate_routing::disposition_output_tokens(
                                &item.request,
                            )
                        })
                        .fold(0u64, u64::saturating_add),
                ),
            )
            .map(|_| (index, sizes))
        });
        if let Some((index, sizes)) = merge {
            let draft = &mut drafts[index];
            draft.members.push(position);
            draft.request_bytes = sizes.host_envelope_bytes;
            draft.model_input_bytes = sizes.model_visible_input_bytes;
            draft.shared_excerpt_bytes_saved = draft
                .shared_excerpt_bytes_saved
                .saturating_add(excerpt_bytes);
        } else {
            by_key.insert(key, drafts.len());
            drafts.push(SeatDraft {
                bundle,
                tier,
                part,
                members: vec![position],
                excerpt_bytes,
                request_bytes,
                model_input_bytes,
                shared_excerpt_bytes_saved: 0,
            });
        }
    }
    drafts.sort_by(|left, right| {
        tier_rank(&left.tier)
            .cmp(&tier_rank(&right.tier))
            .then_with(|| left.bundle.cmp(&right.bundle))
            .then_with(|| left.part.cmp(&right.part))
            .then_with(|| left.members.cmp(&right.members))
    });
    if sampled {
        drafts = breadth_drafts(drafts, work, input_byte_limit);
    }
    let wave_width = limits.wave_width.max(1);
    let mut seats = Vec::new();
    let mut violations = planning_errors;
    let mut bundles: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut total_tokens = 0u64;
    let mut gather_calls = 0u64;
    let mut total_bytes = 0u64;
    let mut total_model_input_bytes = 0u64;
    let mut unique_excerpt_bytes = 0u64;
    let mut shared_excerpt_bytes_saved = 0u64;
    let mut deferred_work = Vec::new();
    let mut selected_packets = Vec::new();
    let mut selected_unshared_bytes = 0u64;
    let initial_call_capacity = limits.max_total_seats.saturating_sub(1).min(
        limits
            .run_token_budget
            .saturating_sub(limits.seat_token_budget)
            / limits.seat_token_budget.max(1),
    );
    for draft in &drafts {
        let number = seats.len() as u64 + 1;
        let gathers = false;
        gather_calls += u64::from(gathers);
        let bytes = draft.request_bytes;
        let model_bytes = draft.model_input_bytes;
        let gather_bytes = 0u64;
        let minimum_output = minimum_output_tokens(output_ceiling, draft.members.len()).max(
            draft
                .members
                .iter()
                .map(|position| {
                    super::super::candidate_routing::disposition_output_tokens(
                        &work[*position].request,
                    )
                })
                .fold(0u64, u64::saturating_add),
        );
        let fitting_output = fitting_output_tokens(
            limits.seat_token_budget,
            output_ceiling,
            model_bytes,
            minimum_output,
        );
        let output_tokens = fitting_output.unwrap_or(minimum_output.min(output_ceiling));
        let tokens = crate::next::estimated_request_tokens(model_bytes, output_tokens);
        let gather_tokens = 0u64;
        let context_reserve = 0u64;
        let context_tokens = crate::next::estimated_request_tokens(context_reserve, 0);
        let readiness_gap = draft_readiness_gap(draft, work);
        let stage_not_ready = draft
            .members
            .iter()
            .any(|position| stage_readiness_gap(&work[*position]).is_some());
        let reason = if readiness_gap.is_some() {
            readiness_gap
        } else if bytes > crate::review_runtime::MAX_REQUEST_BYTES as u64 {
            Some("host-request-byte-ceiling")
        } else if fitting_output.is_none() {
            Some("physical-envelope-headroom")
        } else if seats.len() as u64 >= initial_call_capacity {
            Some("fresh-verification-reserve")
        } else {
            None
        };
        if sampled || stage_not_ready {
            if let Some(reason) = reason {
                for position in &draft.members {
                    let item = &work[*position];
                    deferred_work.push(json!({"providerId":item.provider_id,
                        "packet":item.packet_file_name(),"part":item.part().map_or(1, |part| part.number),
                        "reason":reason,"plannedRequestBytes":bytes,"plannedModelInputBytes":model_bytes,"modelVisibleInputBytes":model_bytes,"estimatedTokens":tokens,"minimumOutputTokens":minimum_output,"outputTokenCeiling":output_ceiling}));
                }
                continue;
            }
        }
        for position in &draft.members {
            let item = &work[*position];
            selected_packets.push(item.packet_file_name());
            if let Ok(bytes) = sizer.request_bytes(std::slice::from_ref(item)) {
                selected_unshared_bytes = selected_unshared_bytes.saturating_add(bytes);
            }
        }
        total_tokens = total_tokens
            .saturating_add(tokens)
            .saturating_add(gather_tokens)
            .saturating_add(context_tokens);
        total_bytes = total_bytes
            .saturating_add(bytes)
            .saturating_add(gather_bytes);
        total_model_input_bytes = total_model_input_bytes.saturating_add(model_bytes);
        unique_excerpt_bytes = unique_excerpt_bytes.saturating_add(draft.excerpt_bytes);
        shared_excerpt_bytes_saved =
            shared_excerpt_bytes_saved.saturating_add(draft.shared_excerpt_bytes_saved);
        let entry = bundles.entry(draft.bundle.clone()).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = entry
            .1
            .saturating_add(tokens)
            .saturating_add(gather_tokens)
            .saturating_add(context_tokens);
        if fitting_output.is_none() {
            violations.push(format!(
                "seat {number} (bundle {} part {}): ~{tokens} estimated tokens exceeds planning allowance {} (physical cap {})",
                draft.bundle, draft.part, physical_planning_limit(limits.seat_token_budget), limits.seat_token_budget
            ));
        }
        if bytes > crate::review_runtime::MAX_REQUEST_BYTES as u64 {
            violations.push(format!(
                "seat {number}: host request {bytes} bytes exceeds {}",
                crate::review_runtime::MAX_REQUEST_BYTES
            ));
        }
        seats.push(json!({
            "seat": number,
            "seatId": format!("seat-{number:03}"),
            "bundle": draft.bundle,
            "tier": draft.tier,
            "wave": (number - 1) / wave_width + 1,
            "part": draft.part,
            "estimatedTokens": tokens,
            "gatherPolicy": "deterministic",
            "initialPhysicalCalls": if gathers { 2 } else { 1 },
            "estimatedInitialTokens": tokens.saturating_add(gather_tokens).saturating_add(context_tokens),
            "evidenceGatherer": if gathers { json!({"role":"alchemist", "modelTier":"mechanical-cheap", "reservedTokens":limits.seat_token_budget}) } else { Value::Null },
            "estimatedInputTokens": crate::next::estimated_request_tokens(model_bytes, 0),
            "outputTokenLimit": output_tokens,
            "outputTokenCeiling": output_ceiling,
            "minimumOutputTokens": minimum_output,
            "perCallTokenAllowance": limits.seat_token_budget,
            "plannedRequestBytes": bytes,
            "plannedModelInputBytes": model_bytes,
            "modelVisibleInputBytes": model_bytes,
            "plannedGatherRequestBytes": gather_bytes,
            "plannedInitialRequestBytes": bytes.saturating_add(gather_bytes),
            "gatheredContextReserveBytes": context_reserve,
            "transportEncoding": if draft.members.len() > 1 { "shared-context-v1" } else { "literal" },
            "packetProjectionEncoding": crate::review_runtime::projection::ENCODING,
            "providers": draft.members.iter().map(|i| work[*i].provider_id.clone()).collect::<Vec<_>>(),
            "lensIds": draft.members.iter().flat_map(|i| work[*i].lens_ids.clone()).collect::<Vec<_>>(),
            "packets": draft.members.iter().map(|i| work[*i].packet_file_name()).collect::<Vec<_>>(),
        }));
    }
    if sampled && !work.is_empty() && seats.is_empty() {
        violations.push(
            "bounded audit has no physical review call with source context admitted".to_owned(),
        );
    }
    let required_seats = seats.len() as u64;
    let waves = required_seats.div_ceil(wave_width);
    let initial_calls = required_seats.saturating_add(gather_calls);
    let followup_calls = u64::from(!seats.is_empty());
    let reserved_calls = initial_calls.saturating_add(followup_calls);
    let initial_reservation_tokens = initial_calls.saturating_mul(limits.seat_token_budget);
    let followup_reserve_tokens = followup_calls.saturating_mul(limits.seat_token_budget);
    if reserved_calls > limits.max_total_seats {
        violations.push(format!(
            "{required_seats} author seats + {gather_calls} cheap gathering calls + {followup_calls} verification/context reserve require {reserved_calls} calls; run cap is {}. Increase call budget or narrow lenses/scope; mandatory coverage was not reduced",
            limits.max_total_seats
        ));
    }
    if initial_reservation_tokens.saturating_add(followup_reserve_tokens) > limits.run_token_budget
    {
        violations.push(format!("initial calls reserve {initial_reservation_tokens} tokens plus {followup_reserve_tokens} verification/context tokens; run budget is {}", limits.run_token_budget));
    }
    let mut overruns = Vec::new();
    let bundle_rows: Vec<Value> = bundles
        .iter()
        .map(|(id, (seat_count, tokens))| {
            let budget = limits.run_token_budget.saturating_mul(u64::from(bundle_share_bp(id))) / 10_000;
            let over = tokens.saturating_sub(budget);
            if over > 0 && budget > 0 {
                // A share is an allocation target, not a limit: only the run
                // budget refuses. The overrun is reported, never fatal alone.
                overruns.push(format!(
                    "bundle {id}: ~{tokens} estimated tokens is {over} over its {budget} allocation target (borrowed from other bundles; the run budget is the limit)"
                ));
            }
            json!({
                "bundle": id,
                "shareBp": bundle_share_bp(id),
                "seats": seat_count,
                "estimatedTokens": tokens,
                "budgetTokens": budget,
                "overBy": over,
            })
        })
        .collect();
    if total_tokens > limits.run_token_budget {
        violations.push(format!(
            "run needs ~{total_tokens} estimated tokens, {} over the run budget of {}{}",
            total_tokens - limits.run_token_budget,
            limits.run_token_budget,
            if overruns.is_empty() {
                String::new()
            } else {
                format!(" ({})", overruns.join("; "))
            }
        ));
    }
    // Logical packet sizes remain diagnostics. Only complete physically
    // rendered requests gate dispatch; pretty logical copies can exceed an
    // exact shared envelope without exceeding physical context limits.
    let legacy = lens_size_report(
        work,
        &LensSizeLimits {
            seat_token_budget: limits.seat_token_budget,
            max_seats: wave_width,
        },
    );
    let per_lens_bytes = legacy["packetBytes"].as_u64().unwrap_or(0);
    let violation_count = violations.len();
    violations.truncate(8);
    if violation_count > violations.len() {
        violations.push(format!(
            "{} further budget violations omitted; increase budgets or narrow scope/lenses",
            violation_count - violations.len()
        ));
    }
    json!({
        "schemaVersion": 1,
        "kind": "legion-lens-dispatch",
        "planDigest": work.first().map(|item| item.request.plan_digest.clone()),
        "estimateBasis": "empirical estimate, not a provider token bound: ceil((canonical prompt UTF8 + system UTF8 + schema JSON UTF8 each once)/2) plus largest fitting output cap up to frozen ceiling, with 1000 tokens per logical lens when ceiling permits; unchanged 15% headroom capped at 1500 tokens; each physical call reserves full allowance & reconciles actual usage",
        "requestEncoding": "runtime-initial-v1",
        "byteBasis": {
            "modelVisibleInputBytes": "canonical prompt UTF8 + system UTF8 + schema JSON UTF8 once; excludes transport/telemetry escaping, controls & execution metadata; provider conversion unknown",
            "plannedRequestBytes": "exact serialized host envelope including transport framing, telemetry escaping, controls & execution metadata",
            "packetBytes": "rendered author physical requests including model, effort, system, schemas, tools, framing & escaping",
            "seatReadBytes": "same planned full physical requests; actual delivery requires authenticated host receipt",
            "perLensPacketBytes": "logical serialized packet envelopes, each retaining its own excerpts",
            "unsharedRequestBytes": "full initial rendered requests if every lens ran alone",
            "uniqueExcerptBytes": "serialized excerpt arrays once per physical seat",
            "sharedExcerptBytesSaved": "serialized excerpt array copies removed by actual shared-context-v1 host encoding",
            "physicalRequestBytesSaved": "unsharedRequestBytes minus planned full shared requests",
        },
        "reasoningBudget": {
            "schemaVersion": 2,
            "totalTokens": limits.run_token_budget,
            "perCallTokens": limits.seat_token_budget,
            "outputTokens": output_ceiling,
            "maxSeats": limits.max_total_seats,
        },
        "coverageMode": if sampled { coverage_plan::MODE_RISK_SAMPLED } else { coverage_plan::MODE_EXHAUSTIVE },
        "boundedAudit": sampled,
        "selectedPackets": selected_packets,
        "deferredPackets": deferred_work.iter().filter_map(|row| row.get("packet")).collect::<Vec<_>>(),
        "deferredWork": deferred_work,
        "plannedSeats": drafts.len(),
        "limits": {
            "seatTokenBudget": limits.seat_token_budget,
            "waveWidth": wave_width,
            "runTokenBudget": limits.run_token_budget,
            "maxTotalSeats": limits.max_total_seats,
        },
        "lenses": legacy["lenses"],
        "bundles": bundle_rows,
        "seats": seats,
        "waves": waves,
        "requiredSeats": required_seats,
        "requiredInitialCalls": initial_calls,
        "gatherCalls": gather_calls,
        "followupReserveCalls": followup_calls,
        "initialCallReservationTokens": initial_reservation_tokens,
        "followupReserveTokens": followup_reserve_tokens,
        "packetBytes": total_bytes,
        "modelVisibleInputBytes": total_model_input_bytes,
        "planningModelInputByteLimit": input_byte_limit,
        "seatReadBytes": total_bytes,
        "perLensPacketBytes": per_lens_bytes,
        "uniqueExcerptBytes": unique_excerpt_bytes,
        "sharedExcerptBytesSaved": shared_excerpt_bytes_saved,
        "unsharedRequestBytes": selected_unshared_bytes,
        "universeUnsharedRequestBytes": unshared_request_bytes,
        "physicalRequestBytesSaved": selected_unshared_bytes.saturating_sub(total_bytes),
        "estimatedTokens": total_tokens,
        "withinLimits": violations.is_empty(),
        "violations": violations,
        "violationCount": violation_count,
        "warnings": overruns,
    })
}

/// `lens-dispatch.json` under `out_dir`: the dispatch plan for the packets in
/// `work` (bundles, waves, tiers, packet files per seat).
pub fn write_lens_dispatch(
    out_dir: &Path,
    work: &[PendingLensWork],
    limits: &DispatchLimits,
) -> Result<Value, AuditError> {
    let plan = lens_dispatch_plan_checked(work, limits)?;
    let bytes = serde_json::to_vec_pretty(&plan).map_err(|error| invalid(error.to_string()))?;
    write_atomic(out_dir, "lens-dispatch.json", &bytes)?;
    Ok(plan)
}

/// Writes lens packets under `packet_dir` (`<out>/lens-packets`): the single
/// `<provider>.json` when a provider's denominator fits one part, otherwise
/// `<provider>.part-NNNN.json` for every part plus `<provider>.index.json`.
/// Stale packet files of a provider (an earlier run with a different part
/// count) are removed first. Returns the same items as `lens_packet_items`.
pub fn write_lens_packets(
    packet_dir: &Path,
    work: &[PendingLensWork],
) -> Result<Vec<Value>, AuditError> {
    let items = lens_packet_items(work, Some(packet_dir))?;
    let mut providers: Vec<&str> = Vec::new();
    for item in work {
        if !providers.contains(&item.provider_id.as_str()) {
            providers.push(item.provider_id.as_str());
        }
    }
    for provider in providers {
        let group: Vec<&PendingLensWork> = work
            .iter()
            .filter(|item| item.provider_id == provider)
            .collect();
        let _ = fs::remove_file(packet_dir.join(format!("{provider}.json")));
        let _ = fs::remove_file(packet_dir.join(format!("{provider}.index.json")));
        for (_, stale) in part_packet_files(packet_dir, provider) {
            let _ = fs::remove_file(stale);
        }
        // The promotion lists are written once per lens, next to
        // `lens-packets/`; packets reference them by `promotionRef`.
        if let Some(promotion) = group.iter().find_map(|item| item.promotion.as_ref()) {
            let run_dir = packet_dir.parent().unwrap_or(packet_dir);
            let bytes =
                serde_json::to_vec(promotion).map_err(|error| invalid(error.to_string()))?;
            write_atomic(run_dir, &promotion_file_name(provider), &bytes)?;
        }
        for item in &group {
            let bytes = serde_json::to_vec(item).map_err(|error| invalid(error.to_string()))?;
            write_atomic(packet_dir, &item.packet_file_name(), &bytes)?;
        }
        if let Some(index) = part_index(&group)? {
            let bytes = serde_json::to_vec(&index).map_err(|error| invalid(error.to_string()))?;
            write_atomic(packet_dir, &format!("{provider}.index.json"), &bytes)?;
        }
    }
    Ok(items)
}

/// Validate persisted execution prerequisites without acquiring a budget lock,
/// creating state, or issuing work. A plan-only directory is not an execution.
pub(crate) fn validate_runtime_prerequisites(
    run_dir: &Path,
    plan: &Value,
) -> Result<(), AuditError> {
    let execution_json = read_json(&run_dir.join("execution.json"))
        .map_err(|error| invalid(format!("execution.json prerequisite: {error}")))?;
    let execution: ExecutionReport = serde_json::from_value(execution_json)
        .map_err(|error| invalid(format!("execution.json is invalid: {error}")))?;
    let stored: ReportV1 =
        rightkit_evidence_contracts::Report::read_any(&read_json(&run_dir.join("report.json"))?)
            .map(|report| report.v1_core())
            .map_err(|error| invalid(format!("report.json is invalid: {error}")))?;
    crate::verify::validate_effect_artifacts(run_dir, plan, &stored, &execution)?;
    let native_plan = verify_persisted_native_plan(plan, &execution, run_dir)?;
    verify_provider_selection_claim(plan, &stored, &execution, native_plan.as_ref(), run_dir)?;
    Ok(())
}

/// Rebuilds the run verdict. Reasoning lenses count as ran only when a lens
/// receipt verifies (MAC, epoch, plan binding, result digest); everything else
/// stays exactly as the original execution reported it.
pub fn recompute_run(run_dir: &Path) -> Result<Recomputed, AuditError> {
    let mut execution: ExecutionReport =
        serde_json::from_value(read_json(&run_dir.join("execution.json"))?)
            .map_err(|error| invalid(format!("execution.json is invalid: {error}")))?;
    let stored: ReportV1 =
        rightkit_evidence_contracts::Report::read_any(&read_json(&run_dir.join("report.json"))?)
            .map(|report| report.v1_core())
            .map_err(|error| invalid(format!("report.json is invalid: {error}")))?;
    let plan = read_json(&run_dir.join("plan.json"))?;
    crate::verify::validate_effect_artifacts(run_dir, &plan, &stored, &execution)?;
    let native_plan = verify_persisted_native_plan(&plan, &execution, run_dir)?;
    let provider_coverage =
        verify_provider_selection_claim(&plan, &stored, &execution, native_plan.as_ref(), run_dir)?;
    verify_or_degrade_visual(&mut execution, native_plan.as_ref(), &plan, &stored)?;
    let loaded = load_receipts(run_dir, &plan, &execution, None)?;
    let lens_parts: BTreeMap<String, PartsProgress> = loaded
        .iter()
        .filter_map(|entry| {
            entry
                .parts
                .clone()
                .map(|progress| (entry.provider.clone(), progress))
        })
        .collect();
    let receipts: Vec<(String, ProviderResult)> = loaded
        .into_iter()
        .map(|entry| (entry.provider, entry.result))
        .collect();
    let repository = stored.targets.first().cloned().unwrap_or_default();
    let original = canonical_report(&repository, &execution)?;

    let ingested: BTreeSet<String> = receipts
        .iter()
        .map(|(provider, _)| provider.clone())
        .collect();
    let mut next = execution.clone();
    let mut resolved = BTreeSet::new();
    let mut partial: BTreeSet<String> = BTreeSet::new();
    let mut confirmed_security: Vec<ConfirmedSecurityFinding> = Vec::new();
    for (provider, result) in &receipts {
        let slot = next
            .results
            .iter_mut()
            .find(|entry| &entry.provider == provider)
            .ok_or_else(|| invalid(format!("{provider} is not part of this run")))?;
        resolved.extend(slot.result.coverage_gaps.iter().cloned());
        resolved.insert(format!("reasoning-lens-pending-host:{provider}"));
        slot.result = result.clone();
        slot.skipped = false;
        if let Some(confirmed) = result.details.get("securityConfirmed") {
            confirmed_security.extend(
                serde_json::from_value::<Vec<ConfirmedSecurityFinding>>(confirmed.clone())
                    .map_err(|error| invalid(format!("{provider}: securityConfirmed: {error}")))?,
            );
        }
        // Only a lens whose packet coverage is proven counts as having run; a
        // partial receipt stays incomplete and carries its own coverage gaps.
        if result.complete {
            resolved.insert(format!("provider-incomplete:{provider}"));
            if let Some(lenses) = result.details.get("lensIds").and_then(Value::as_array) {
                next.lenses_ran.extend(
                    lenses
                        .iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned),
                );
            }
        } else {
            partial.insert(provider.clone());
        }
    }
    // A gap another still-pending provider reports (the shared host-unavailable
    // gap) must survive.
    for entry in &next.results {
        if !ingested.contains(&entry.provider) {
            for gap in &entry.result.coverage_gaps {
                resolved.remove(gap);
            }
        }
    }
    next.gaps.retain(|gap| !resolved.contains(gap));
    for (provider, result) in &receipts {
        if partial.contains(provider) {
            next.gaps.extend(result.coverage_gaps.iter().cloned());
        }
    }
    next.gaps.sort();
    next.gaps.dedup();
    // A partitioned provider with parts still to ingest stays pending.
    next.pending_host.retain(|provider| {
        !ingested.contains(provider)
            || lens_parts
                .get(provider)
                .is_some_and(|progress| !progress.pending.is_empty())
    });
    next.lenses_ran.sort();
    next.lenses_ran.dedup();
    if next.lenses_ran == next.selected_reasoning_lenses {
        next.gaps.retain(|gap| gap != NOT_COMPLETE_GAP);
    }

    let rebuilt = canonical_report(&repository, &next)?;
    let original_gaps: BTreeSet<&String> = original.gaps.iter().collect();
    // Gaps the CLI added outside the engine (input, parity, packet gaps) carry over.
    // Engine-owned gaps (budget, follow-up state) are recomputed below from
    // current evidence; carrying a stored copy forward would pin a stale one.
    let mut gaps: BTreeSet<String> = stored
        .gaps
        .iter()
        .filter(|gap| {
            !original_gaps.contains(gap)
                && !gap.starts_with("reasoning-budget-")
                && !gap.starts_with("security-variant-analysis-pending:")
        })
        .cloned()
        .collect();
    gaps.extend(rebuilt.gaps.iter().cloned());
    let budget_report = crate::next::persisted_budget_report(run_dir)?;
    if let Some(budget) = &budget_report {
        gaps.extend(string_list(budget.get("gaps")));
    }
    let variant_paths = confirmed_paths(&confirmed_security);
    let mut findings = rebuilt.findings.clone();
    let mut followup_claim: Option<Value> = None;
    if !confirmed_security.is_empty() {
        // Variant analysis is required for every surviving finding, and the
        // frozen plan's `confirmedSecurityFinding` denominator was empty, so
        // the lens cannot run inside this run: it runs in the follow-up plan
        // under `<run>/followup/`. The gap clears only when that follow-up is
        // complete and its digest chain (parent plan, confirmed verdicts,
        // signed follow-up plan, MAC'd variant receipt) verifies.
        let state = followup::evaluate(run_dir, &plan, &execution, &confirmed_security);
        followup_claim = Some(state.claim());
        match state {
            followup::FollowupState::Complete(done) => {
                let known: BTreeSet<String> = findings
                    .iter()
                    .map(|finding| finding.id.as_str().to_owned())
                    .collect();
                for finding in done.findings {
                    if known.contains(finding.id.as_str()) {
                        gaps.insert(format!("duplicate-finding-id:{}", finding.id));
                    } else {
                        findings.push(finding);
                    }
                }
                findings.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
            }
            _ => {
                gaps.insert(format!(
                    "security-variant-analysis-pending:{} confirmed finding(s)",
                    confirmed_security.len()
                ));
            }
        }
    }
    let status = if !gaps.is_empty() {
        ReportStatus::Incomplete
    } else if findings.is_empty() {
        ReportStatus::Clean
    } else {
        ReportStatus::Findings
    };

    let mut report = stored;
    report.status = status;
    if let Some(budget) = budget_report {
        report
            .claims
            .insert("reasoningBudget".into(), budget["budget"].clone());
    }
    report.findings = findings;
    report.gaps = gaps.into_iter().collect();
    for (name, value) in rebuilt.claims.iter() {
        report.claims.insert(name.clone(), value.clone());
    }
    for (name, value) in rebuilt.extensions.iter() {
        report.extensions.insert(name.clone(), value.clone());
    }
    let label = match status {
        ReportStatus::Clean => "pass",
        ReportStatus::Findings => "findings",
        _ => "incomplete",
    };
    let plan_complete = report.gaps.is_empty();
    set_derived_provider_coverage(
        &mut report,
        provider_coverage,
        plan_complete,
        next.results.len(),
    );
    let (lens_coverage, sampled_run) = match native_plan.as_ref() {
        Some(native) => lens_coverage_claims(native, &receipts),
        None => (Value::Null, false),
    };
    report.claims.insert("auditStatus".into(), json!(label));
    // Receipts and plan seals are keyed by the invoking user's key custody; no
    // out-of-process signer exists, so no protection against a same-user agent
    // is claimed.
    report
        .claims
        .insert("signingAuthority".into(), json!(SIGNING_AUTHORITY));
    // `coverageMode` is reported separately from the quality outcome: a
    // sampled run keeps its findings/incomplete states, and a clean sampled
    // run is `sampled`, never `proven`.
    report.claims.insert(
        "qualityGate".into(),
        json!(if status != ReportStatus::Clean {
            "unproven"
        } else if sampled_run {
            "sampled"
        } else {
            "proven"
        }),
    );
    report.claims.insert(
        "coverageMode".into(),
        json!(if sampled_run { "sampled" } else { "exhaustive" }),
    );
    if sampled_run {
        report
            .claims
            .insert("auditLabel".into(), json!(SAMPLED_AUDIT_LABEL));
    } else {
        report.claims.remove("auditLabel");
    }
    if lens_coverage.as_object().is_some_and(|map| !map.is_empty()) {
        report.claims.insert("lensCoverage".into(), lens_coverage);
    }
    if !confirmed_security.is_empty() {
        report.claims.insert(
            "securityVariantTrigger".into(),
            json!({
                "selector": "confirmedSecurityFinding",
                "confirmed": confirmed_security,
                "paths": variant_paths,
            }),
        );
    }
    if let Some(claim) = followup_claim {
        report
            .claims
            .insert("securityVariantFollowup".into(), claim);
    }
    report.claims.insert(
        "ingestedLenses".into(),
        json!(ingested.iter().collect::<Vec<_>>()),
    );
    if !lens_parts.is_empty() {
        report.claims.insert("lensParts".into(), json!(lens_parts));
    }
    if let Some(Value::Array(items)) = report.claims.get_mut("lensWork") {
        for item in items {
            let provider = item
                .get("provider")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            if let (Some(provider), Some(object)) = (provider, item.as_object_mut()) {
                if ingested.contains(&provider) {
                    let state = if partial.contains(&provider) {
                        "ingested-partial"
                    } else {
                        "ingested"
                    };
                    object.insert("status".into(), json!(state));
                }
            }
        }
    }
    report.validate()?;
    Ok(Recomputed {
        report,
        pending: next.pending_host.clone(),
        confirmed_security,
        execution: next,
        ingested: ingested.into_iter().collect(),
        lens_parts,
    })
}

/// Per-lens coverage claim (`lensCoverage`) and whether any applicable lens is
/// risk-sampled. `results` are the verified ingested receipts (empty before any
/// ingest). A lens never claims that every lens judged every line: its mode,
/// frozen review set, examined count and per-stratum confidence are reported
/// as they are, and the status stays separate (`coverageMode` versus
/// `auditStatus`/`qualityGate`).
pub fn lens_coverage_claims(
    plan: &AuditPlan,
    results: &[(String, ProviderResult)],
) -> (Value, bool) {
    let mut claims = Map::new();
    let mut sampled = false;
    for provider in &plan.providers {
        if provider.not_applicable() {
            continue;
        }
        let Some(frozen) = provider
            .configuration
            .get("coverage")
            .and_then(coverage_plan::FrozenCoverage::from_value)
        else {
            continue;
        };
        let receipt = results
            .iter()
            .find(|(id, _)| *id == provider.id)
            .map(|(_, result)| result);
        let packet = receipt.and_then(|result| result.details.get("packetCoverage"));
        let merged = packet
            .and_then(|detail| detail.get("sampled"))
            .filter(|v| !v.is_null());
        let review_examined = if frozen.is_sampled() {
            merged
                .and_then(|value| value.get("reviewExamined"))
                .or_else(|| packet.and_then(|detail| detail.get("reviewExamined")))
                .and_then(Value::as_u64)
                .unwrap_or(0)
        } else {
            receipt
                .and_then(|result| result.coverage.as_ref())
                .map_or(0, |coverage| coverage.examined)
        };
        let review_total = merged
            .and_then(|value| value.get("reviewExpected"))
            .or_else(|| packet.and_then(|detail| detail.get("reviewExpected")))
            .and_then(Value::as_u64)
            .unwrap_or(frozen.review_set.len() as u64);
        let complete = receipt.is_some_and(|result| result.complete);
        // Findings by anchor path, for strata and the confidence statement.
        let anchored: Vec<(String, bool)> = receipt
            .and_then(|result| result.details.get("lensFindings"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|finding| {
                        let path = finding.pointer("/anchor/path")?.as_str()?.to_owned();
                        let high = matches!(
                            finding.get("severity").and_then(Value::as_str),
                            Some("high" | "critical")
                        );
                        Some((path, high))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut strata = Vec::new();
        let mut placed: BTreeSet<String> = BTreeSet::new();
        for stratum in frozen.strata.as_array().into_iter().flatten() {
            let name = stratum.get("name").and_then(Value::as_str).unwrap_or("?");
            let population = stratum.get("N").and_then(Value::as_u64).unwrap_or(0);
            let selected = stratum.get("n").and_then(Value::as_u64).unwrap_or(0);
            let paths: BTreeSet<String> = string_list(stratum.get("paths")).into_iter().collect();
            let (total, high) = anchored
                .iter()
                .filter(|(path, _)| paths.contains(path))
                .fold((0u64, 0u64), |(total, high), (_, is_high)| {
                    (total + 1, high + u64::from(*is_high))
                });
            placed.extend(paths.iter().cloned());
            let floor_met = frozen
                .strata
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["name"] == "remainder"))
                .is_none_or(|row| {
                    row["n"].as_u64().unwrap_or(0)
                        >= row["N"]
                            .as_u64()
                            .unwrap_or(0)
                            .min(coverage_plan::SAMPLE_FLOOR as u64)
                });
            let confidence = if frozen.bounded {
                json!({"claim":"none", "basis":"bounded-risk-selection"})
            } else if frozen.is_sampled() && !floor_met {
                json!({"claim":"none", "basis":"sample-floor-not-met"})
            } else if frozen.is_sampled() && complete {
                coverage_plan::stratum_confidence(name, population, selected, high)
            } else if frozen.is_sampled() {
                json!({"claim": "none", "basis": "lens-incomplete"})
            } else {
                json!({"claim": "none", "basis": "exhaustive-lens"})
            };
            strata.push(json!({
                "name": name,
                "N": population,
                "n": selected,
                "findings": total,
                "highFindings": high,
                "confidence": confidence,
            }));
        }
        let promoted_findings = anchored
            .iter()
            .filter(|(path, _)| frozen.is_sampled() && !placed.contains(path))
            .count();
        if promoted_findings > 0 {
            strata.push(json!({
                "name": "promoted",
                "N": review_total.saturating_sub(frozen.review_set.len() as u64),
                "n": review_total.saturating_sub(frozen.review_set.len() as u64),
                "findings": promoted_findings,
                "confidence": {"claim": "none", "basis": "promoted-by-deterministic-findings"},
            }));
        }
        sampled |= frozen.is_sampled();
        claims.insert(
            provider.id.clone(),
            json!({
                "mode": frozen.mode,
                "bundle": frozen.bundle,
                "denominator": frozen.denominator,
                "reviewSet": review_total,
                "reviewSetDigest": frozen.review_set_digest,
                "examined": review_examined,
                "declaredUnsampled": (frozen.denominator as u64).saturating_sub(review_total),
                "excluded": frozen.excluded,
                "boundedAudit": frozen.bounded,
                "mandatoryUniverse": frozen.mandatory_universe,
                "mandatoryDeferred": frozen.mandatory_deferred,
                "seed": frozen.seed,
                "status": match receipt {
                    None => "pending",
                    Some(result) if result.complete => "ingested",
                    Some(_) => "ingested-partial",
                },
                "strata": strata,
            }),
        );
    }
    (Value::Object(claims), sampled)
}

pub(super) fn set_derived_provider_coverage(
    report: &mut ReportV1,
    coverage: Option<Value>,
    plan_complete: bool,
    executed_providers: usize,
) {
    // Stored report claims are presentation data, not an authority source.
    // Rebuild the claim from verified plans or omit it for legacy runs.
    report.claims.remove("providerCoverage");
    if let Some(mut coverage) = coverage {
        if let Some(object) = coverage.as_object_mut() {
            object.insert("planComplete".into(), json!(plan_complete));
            object.insert("executedProviders".into(), json!(executed_providers));
        }
        report.claims.insert("providerCoverage".into(), coverage);
    }
}

/// Reload only authenticated native scope, inventory & deterministic execution.
/// Continuation may rematerialize packets, never compile a new provider universe.
pub fn frozen_reasoning_basis(
    run_dir: &Path,
) -> Result<(FrozenPlan, InventoryEnvelope, ExecutionReport), AuditError> {
    let outer = read_json(&run_dir.join("plan.json"))?;
    let execution: ExecutionReport =
        serde_json::from_value(read_json(&run_dir.join("execution.json"))?)
            .map_err(|error| invalid(format!("execution.json is invalid: {error}")))?;
    let plan = verify_persisted_native_plan(&outer, &execution, run_dir)?
        .ok_or_else(|| invalid("continuation requires a sealed native plan"))?;
    let key = crate::integrity::plan_signing_key_for_run(run_dir)?;
    let frozen = FrozenPlan::restore_verified(
        plan,
        &execution.plan_digest,
        execution
            .plan_signature
            .as_deref()
            .ok_or_else(|| invalid("continuation requires a plan signature"))?,
        &key,
    )?;
    let inventory: InventoryEnvelope = serde_json::from_value(read_json(
        &run_dir.join(super::super::INVENTORY_SNAPSHOT_FILE),
    )?)
    .map_err(|error| invalid(format!("inventory.json is invalid: {error}")))?;
    inventory.validate()?;
    if inventory.repository_id != frozen.plan().repository_id
        || inventory.generation != frozen.plan().inventory_generation
        || inventory.digest != frozen.plan().inventory_digest
    {
        return Err(invalid("continuation inventory differs from sealed plan"));
    }
    let context = outer
        .get("reviewContext")
        .ok_or_else(|| invalid("continuation review context missing"))?;
    let manifest = context
        .get("snapshotManifest")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("continuation requires an immutable source snapshot"))?;
    let snapshot = crate::snapshot::FrozenSnapshot::open(Path::new(manifest))?;
    snapshot.verify_source_current()?;
    if snapshot.manifest.execution_root != Path::new(&frozen.plan().repository_id)
        || context.get("snapshotKey").and_then(Value::as_str)
            != Some(snapshot.manifest.key.as_str())
    {
        return Err(invalid("continuation snapshot differs from sealed plan"));
    }
    for provider in frozen
        .providers()
        .iter()
        .filter(|provider| REASONING_PROVIDER_IDS.contains(&provider.id.as_str()))
    {
        if provider
            .configuration
            .get("reasoning")
            .and_then(|value| value.get("reviewContext"))
            != Some(context)
        {
            return Err(invalid(
                "continuation source context differs from sealed provider",
            ));
        }
    }
    Ok((frozen, inventory, execution))
}

pub(super) fn verify_persisted_native_plan(
    outer: &Value,
    execution: &ExecutionReport,
    run_dir: &Path,
) -> Result<Option<AuditPlan>, AuditError> {
    let Some(native) = outer.get("nativePlan") else {
        return Ok(None);
    };
    if native.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return Err(invalid("nativePlan schema version is unsupported"));
    }
    let digest = native
        .get("digest")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("nativePlan digest is missing"))?;
    let signature = native
        .get("signature")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("nativePlan signature is missing"))?;
    if digest != execution.plan_digest || Some(signature) != execution.plan_signature.as_deref() {
        return Err(invalid("nativePlan does not match execution seal"));
    }
    let plan: AuditPlan = serde_json::from_value(
        native
            .get("plan")
            .cloned()
            .ok_or_else(|| invalid("nativePlan body is missing"))?,
    )
    .map_err(|error| invalid(format!("nativePlan body is invalid: {error}")))?;
    plan.validate_execution_policy()?;
    reject_provider_universe_execution_plan(&plan)?;
    let provider_ids = plan
        .providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect::<Vec<_>>();
    let outer_ids = outer
        .get("providers")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("outer plan provider list is missing"))?
        .iter()
        .map(|item| {
            item.as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| invalid("outer plan provider list is invalid"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if plan.inventory_generation != execution.generation
        || plan.inventory_digest != execution.inventory_digest
        || plan.bounds.get("executionPolicy") != Some(&execution.execution_policy)
        || plan.bounds.get("executionPolicyIdentity") != Some(&execution.execution_policy_identity)
        || outer.get("repository").and_then(Value::as_str) != Some(plan.repository_id.as_str())
        || provider_ids != execution.planned_providers
        || provider_ids != outer_ids
        || outer.pointer("/seal/digest").and_then(Value::as_str) != Some(digest)
        || outer.pointer("/seal/signature").and_then(Value::as_str) != Some(signature)
        || outer
            .pointer("/binding/inventoryDigest")
            .and_then(Value::as_str)
            != Some(execution.inventory_digest.as_str())
    {
        return Err(invalid("nativePlan identity differs from frozen execution"));
    }
    let key = crate::integrity::plan_signing_key_for_run(run_dir)?;
    crate::integrity::verify(&plan, digest, Some(signature), Some(&key))?;
    Ok(Some(plan))
}

pub(super) fn verify_provider_selection_claim(
    outer: &Value,
    stored_report: &ReportV1,
    execution: &ExecutionReport,
    executed_plan: Option<&AuditPlan>,
    run_dir: &Path,
) -> Result<Option<Value>, AuditError> {
    let Some(selection) = outer.get("providerSelection") else {
        return Ok(None);
    };
    if selection.get("complete").and_then(Value::as_bool) != Some(true) {
        return Err(invalid("provider selection universe is incomplete"));
    }
    let scope_plan = selection
        .get("scopePlan")
        .ok_or_else(|| invalid("provider selection has no signed scope plan"))?;
    let digest = scope_plan
        .get("digest")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("provider selection scope-plan digest is missing"))?;
    let signature = scope_plan
        .get("signature")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("provider selection scope-plan signature is missing"))?;
    let frozen: AuditPlan = serde_json::from_value(
        scope_plan
            .get("plan")
            .cloned()
            .ok_or_else(|| invalid("provider selection scope-plan body is missing"))?,
    )
    .map_err(|error| invalid(format!("provider selection scope-plan is invalid: {error}")))?;
    let key = crate::integrity::plan_signing_key_for_run(run_dir)?;
    crate::integrity::verify(&frozen, digest, Some(signature), Some(&key))?;
    if frozen.inventory_generation != execution.generation
        || frozen.inventory_digest != execution.inventory_digest
        || outer.get("repository").and_then(Value::as_str) != Some(frozen.repository_id.as_str())
        || selection.get("inventoryDigest").and_then(Value::as_str)
            != Some(execution.inventory_digest.as_str())
    {
        return Err(invalid(
            "provider selection scope plan differs from the executed inventory",
        ));
    }
    if !verify_provider_universe_binding(&frozen, digest, signature, &key, &execution.plan_digest)?
    {
        // Old, correctly signed scope plans did not distinguish full-universe
        // purpose from an ordinary selected plan. Their coverage is unknown;
        // never upgrade their unsigned selection fields into a full-scope claim.
        return Ok(None);
    }
    let applicable = applicable_provider_ids(&frozen);
    let executed_plan = executed_plan.ok_or_else(|| {
        invalid("provider selection cannot be reconciled without a verified native plan")
    })?;
    let signed_executed = executed_plan
        .providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect::<BTreeSet<_>>();
    let planned_provider_order = provider_ids_in_plan_order(executed_plan);
    let signed_nonfiring = executed_plan
        .excluded_conditional_providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect::<BTreeSet<_>>();
    let full_universe = frozen
        .providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect::<BTreeSet<_>>();
    let full_nonfiring = frozen
        .excluded_conditional_providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect::<BTreeSet<_>>();
    let selected_specs = outer
        .get("providerSpecs")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("outer provider specifications are missing"))?
        .iter()
        .map(|value| {
            value
                .get("id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .ok_or_else(|| invalid("outer provider specification has no id"))
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    let signed_selected = verify_precompile_provider_selection(
        selection,
        &selected_specs,
        &signed_executed,
        &signed_nonfiring,
        &full_universe,
        &full_nonfiring,
    )?;
    let (selected_applicable, excluded) = derive_provider_scope(&applicable, &signed_selected);
    let full_scope = excluded.is_empty();
    if selection.get("applicableProviders") != Some(&json!(applicable))
        || selection.get("selectedApplicableProviders") != Some(&json!(selected_applicable))
        || selection.get("excludedApplicableProviders") != Some(&json!(excluded))
        || selection.get("fullScope").and_then(Value::as_bool) != Some(full_scope)
        || selection.get("excludedConditionalProviders")
            != Some(&json!(frozen.excluded_conditional_providers))
    {
        return Err(invalid(
            "provider selection scope does not reconcile to the signed provider universe",
        ));
    }
    if let Some(report_coverage) = stored_report.claims.get("providerCoverage") {
        let Some(report_coverage) = report_coverage.as_object() else {
            return Err(invalid("stored provider coverage claim is not an object"));
        };
        for (field, expected) in [
            ("fullScope", json!(full_scope)),
            ("applicableProviders", json!(applicable)),
            ("selectedApplicableProviders", json!(selected_applicable)),
            ("excludedApplicableProviders", json!(excluded)),
        ] {
            if report_coverage
                .get(field)
                .is_some_and(|actual| actual != &expected)
            {
                return Err(invalid(format!(
                    "stored provider coverage {field} differs from verified scope"
                )));
            }
        }
    }
    Ok(Some(json!({
        "scope": "frozen-native-provider-plan",
        "fullScope": full_scope,
        "applicableProviders": applicable,
        "selectedApplicableProviders": selected_applicable,
        "excludedApplicableProviders": excluded,
        "requestedOnly": selection.get("requestedOnly").cloned().unwrap_or(json!([])),
        "requestedSkip": selection.get("requestedSkip").cloned().unwrap_or(json!([])),
        "plannedProviders": planned_provider_order,
        "sourcePort": [
            "tools/audit/audit-complete.mjs",
            "tools/audit/audit-run.mjs",
            "tools/audit/audit-finalize.mjs"
        ],
    })))
}

pub(super) fn provider_ids_in_plan_order(plan: &AuditPlan) -> Vec<String> {
    plan.providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect()
}

/// Verify both the signed universe purpose and its binding to the selected
/// plan whose providers actually ran. Returns `false` only for an older signed
/// scope plan with no purpose marker; present-but-invalid markers fail closed.
pub(super) fn verify_provider_universe_binding(
    scope_plan: &AuditPlan,
    digest: &str,
    signature: &str,
    key: &[u8],
    selected_plan_digest: &str,
) -> Result<bool, AuditError> {
    crate::integrity::verify(scope_plan, digest, Some(signature), Some(key))?;
    let Some(binding) = scope_plan.bounds.get(PROVIDER_UNIVERSE_BOUND) else {
        return Ok(false);
    };
    let object = binding
        .as_object()
        .ok_or_else(|| invalid("provider universe marker is not an object"))?;
    if object.len() != 3
        || binding.get("schemaVersion").and_then(Value::as_u64) != Some(1)
        || binding.get("purpose").and_then(Value::as_str) != Some("audit-provider-universe")
    {
        return Err(invalid(
            "provider universe marker is malformed or unsupported",
        ));
    }
    let bound_selected_digest = binding
        .get("selectedPlanDigest")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("provider universe selected-plan binding is missing"))?;
    if !is_sha256_digest(bound_selected_digest) || bound_selected_digest != selected_plan_digest {
        return Err(invalid(
            "provider universe is not bound to the verified selected plan",
        ));
    }
    Ok(true)
}

pub(super) fn is_sha256_digest(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

pub(super) fn reject_provider_universe_execution_plan(plan: &AuditPlan) -> Result<(), AuditError> {
    if plan.bounds.contains_key(PROVIDER_UNIVERSE_BOUND) {
        return Err(invalid(
            "native execution plan carries a provider-universe purpose marker",
        ));
    }
    Ok(())
}

pub(super) fn derive_provider_scope(
    applicable: &BTreeSet<String>,
    selected: &BTreeSet<String>,
) -> (Vec<String>, Vec<String>) {
    (
        applicable.intersection(selected).cloned().collect(),
        applicable.difference(selected).cloned().collect(),
    )
}

/// Check the duplicated selection claim against provider IDs from the already
/// verified native plan. Coverage is always derived from that signed plan,
/// never from the outer report's unsigned provider lists.
pub(super) fn verify_precompile_provider_selection(
    selection: &Value,
    outer_provider_specs: &BTreeSet<String>,
    signed_executed: &BTreeSet<String>,
    signed_nonfiring_conditionals: &BTreeSet<String>,
    full_universe: &BTreeSet<String>,
    full_nonfiring_conditionals: &BTreeSet<String>,
) -> Result<BTreeSet<String>, AuditError> {
    let claimed = selection
        .get("selectedProviderIds")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("provider selection has no selected provider ids"))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| invalid("selected provider id is invalid"))
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    if !signed_executed.is_disjoint(signed_nonfiring_conditionals) {
        return Err(invalid(
            "verified plan lists a conditional provider as both executed and nonfiring",
        ));
    }
    if !signed_executed.is_subset(full_universe)
        || !signed_nonfiring_conditionals.is_subset(full_nonfiring_conditionals)
    {
        return Err(invalid(
            "executed or nonfiring provider ids fall outside the signed full universe",
        ));
    }
    let expected_precompile = signed_executed
        .union(signed_nonfiring_conditionals)
        .cloned()
        .collect::<BTreeSet<_>>();
    if claimed != expected_precompile || outer_provider_specs != &expected_precompile {
        return Err(invalid(
            "precompile provider ids do not reconcile to verified execution and nonfiring conditionals",
        ));
    }
    Ok(signed_executed.clone())
}

pub(super) fn applicable_provider_ids(plan: &AuditPlan) -> BTreeSet<String> {
    plan.providers
        .iter()
        .filter(|provider| {
            let declared = provider
                .configuration
                .get("hostDeclaration")
                .and_then(|value| value.get("declared"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let denominator_count = provider
                .configuration
                .get("denominatorCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let selector = provider.configuration.get("selector");
            let always = selector.is_some_and(|selector| {
                selector.as_str() == Some("always")
                    || selector.get("op").and_then(Value::as_str) == Some("always")
            });
            declared && (denominator_count > 0 || always)
        })
        .map(|provider| provider.id.clone())
        .collect()
}

pub(super) fn verify_or_degrade_visual(
    execution: &mut ExecutionReport,
    native_plan: Option<&AuditPlan>,
    outer_plan: &Value,
    stored_report: &ReportV1,
) -> Result<(), AuditError> {
    let generation = execution.generation.clone();
    let Some(plan) = native_plan else {
        let index = visual_result_index_for_unbound_plan(execution, outer_plan)?;
        let Some(index) = index else {
            return Ok(());
        };
        return mark_visual_unproven(&mut execution.results[index]);
    };
    let Some(provider) = plan
        .providers
        .iter()
        .find(|provider| provider.id == VISUAL_PROVIDER_ID)
    else {
        return Ok(());
    };
    let Some(index) = unique_visual_result_index(&execution.results)? else {
        return Err(invalid(
            "nativePlan selected visual provider but execution result is missing",
        ));
    };
    let slot = &mut execution.results[index];
    if provider.not_applicable() {
        if slot.skipped || slot.result.applicable {
            return Err(invalid(
                "visual execution applicability differs from sealed nativePlan",
            ));
        }
        return Ok(());
    }
    if slot.skipped || !slot.result.applicable {
        return Err(invalid(
            "applicable visual provider was marked skipped or inapplicable",
        ));
    }
    let explicit_spec = provider
        .configuration
        .get("runner")
        .and_then(|runner| runner.get("visual"))
        .and_then(|visual| visual.get("spec"))
        .is_some_and(Value::is_object);
    if explicit_spec {
        if stored_report.targets.first().map(String::as_str) != Some(plan.repository_id.as_str()) {
            return Err(invalid(
                "visual report repository differs from sealed nativePlan",
            ));
        }
        let root = PathBuf::from(&plan.repository_id);
        crate::native_providers::legacy::visual::verify_explicit_visual_execution(
            &root,
            provider,
            &generation,
            &slot.result,
        )
        .map_err(|error| {
            invalid(format!(
                "visual result failed sealed-spec recomputation: {error}"
            ))
        })?;
    }
    Ok(())
}

pub(super) fn unique_visual_result_index(
    results: &[crate::execution::ProviderExecution],
) -> Result<Option<usize>, AuditError> {
    let mut matches = results
        .iter()
        .enumerate()
        .filter(|(_, result)| result.provider == VISUAL_PROVIDER_ID)
        .map(|(index, _)| index);
    let first = matches.next();
    if matches.next().is_some() {
        return Err(invalid(
            "execution contains duplicate visual provider results",
        ));
    }
    Ok(first)
}

pub(super) fn visual_result_index_for_unbound_plan(
    execution: &ExecutionReport,
    outer_plan: &Value,
) -> Result<Option<usize>, AuditError> {
    let selected_in_execution = execution
        .planned_providers
        .iter()
        .any(|provider| provider == VISUAL_PROVIDER_ID);
    let selected_in_outer = outer_plan
        .get("providers")
        .and_then(Value::as_array)
        .is_some_and(|providers| {
            providers
                .iter()
                .any(|provider| provider.as_str() == Some(VISUAL_PROVIDER_ID))
        });
    let index = unique_visual_result_index(&execution.results)?;
    if (selected_in_execution || selected_in_outer) && index.is_none() {
        return Err(invalid(
            "plan selected visual provider but execution result is missing",
        ));
    }
    Ok(index)
}

pub(super) fn mark_visual_unproven(
    slot: &mut crate::execution::ProviderExecution,
) -> Result<(), AuditError> {
    slot.result.complete = false;
    slot.result.status = ProviderStatus::Partial;
    slot.result
        .coverage_gaps
        .push(VISUAL_PLAN_BINDING_UNAVAILABLE.into());
    slot.result.coverage_gaps.sort();
    slot.result.coverage_gaps.dedup();
    slot.result.details.insert(
        "visualVerification".into(),
        json!({"status":"unproven","reason":VISUAL_PLAN_BINDING_UNAVAILABLE}),
    );
    Ok(())
}
