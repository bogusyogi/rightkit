use super::*;

impl FrozenFiles<'_> {
    /// Verifies an anchor `{path, line, text}`: the path is in the frozen
    /// inventory, the file bytes still match the frozen digest, and `text`
    /// occurs verbatim starting on `line`. Returns the anchored path and line.
    pub(super) fn check(
        &self,
        who: &str,
        anchor: Option<&Value>,
    ) -> Result<(String, u64), AuditError> {
        let object = anchor.and_then(Value::as_object).ok_or_else(|| {
            invalid(format!(
                "{who}: a code anchor {{path, line, text}} is required"
            ))
        })?;
        let path = object
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid(format!("{who}: anchor.path is required")))?;
        let line = object
            .get("line")
            .and_then(Value::as_u64)
            .filter(|line| *line >= 1)
            .ok_or_else(|| invalid(format!("{who}: anchor.line must be a 1-based line number")))?;
        let text = object
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| {
                invalid(format!(
                    "{who}: anchor.text must be non-empty verbatim code"
                ))
            })?;
        if !safe_relative(path) {
            return Err(invalid(format!(
                "{who}: anchor.path {path} is not a safe relative path"
            )));
        }
        let side = object
            .get("sourceSide")
            .and_then(Value::as_str)
            .or_else(|| self.source_sides.get(path).map(String::as_str))
            .unwrap_or("selected");
        let bytes = if let Some(snapshot) = self.snapshot {
            let selected_side = match side {
                "selected" => crate::snapshot::SnapshotSide::Selected,
                "base"
                    if snapshot.manifest.scope.changed_paths.contains(path)
                        && snapshot.manifest.base_files.contains_key(path) =>
                {
                    crate::snapshot::SnapshotSide::Base
                }
                _ => {
                    return Err(invalid(format!(
                        "{who}: source side {side} not available for {path}"
                    )))
                }
            };
            snapshot.read(path, selected_side, 32 * 1024 * 1024)?
        } else {
            if side != "selected" {
                return Err(invalid("base anchor requires immutable snapshot"));
            }
            let expected = self.digests.get(path).ok_or_else(|| {
                invalid(format!(
                    "{who}: anchor path {path} is not in the frozen inventory"
                ))
            })?;
            let bytes = fs::read(self.root.join(path))
                .map_err(|error| io(error, &format!("{who}: could not read anchor file {path}")))?;
            let actual = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
            if &actual != expected {
                return Err(AuditError::SourceDrift(format!(
                    "{who}: {path} differs from the frozen revision"
                )));
            }
            bytes
        };
        let content = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
        let needle = text.replace("\r\n", "\n");
        // Newline offsets are indexed once, so each match is mapped to its line in O(log n).
        let newlines: Vec<usize> = content
            .bytes()
            .enumerate()
            .filter(|(_, byte)| *byte == b'\n')
            .map(|(index, _)| index)
            .collect();
        let lines: BTreeSet<u64> = content
            .match_indices(needle.as_str())
            .map(|(index, _)| (newlines.partition_point(|at| *at < index) + 1) as u64)
            .collect();
        if lines.contains(&line) {
            return Ok((path.to_owned(), line));
        }
        Err(invalid(format!(
            "{who}: anchor text does not appear verbatim at {path}:{line} in the frozen file"
        )))
    }
}

pub(super) fn evidence_covers(evidence: &[Value], path: &str, line: u64) -> bool {
    evidence.iter().filter_map(Value::as_str).any(|entry| {
        let Some((entry_path, range)) = entry.rsplit_once(':') else {
            return false;
        };
        if entry_path != path {
            return false;
        }
        let (start, end) = range.split_once('-').unwrap_or((range, range));
        match (start.parse::<u64>(), end.parse::<u64>()) {
            (Ok(start), Ok(end)) => start <= line && line <= end,
            _ => false,
        }
    })
}

pub(super) fn ensure_variant_anchor_in_scope(
    provider_id: &str,
    denominator_paths: &[String],
    anchor_path: &str,
    label: &str,
) -> Result<(), AuditError> {
    if provider_id == followup::VARIANT_PROVIDER_ID
        && !denominator_paths.iter().any(|path| path == anchor_path)
    {
        return Err(invalid(format!(
            "{label}: variant anchor {anchor_path} is outside the frozen analysis scope"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Ingest
// ---------------------------------------------------------------------------

/// What an accepted ingest minted.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestedLens {
    pub provider: String,
    pub lens_ids: Vec<String>,
    pub findings: usize,
    pub withdrawn: usize,
    pub anchors_verified: usize,
    /// Denominator paths the packet proves were examined (see `packet_coverage`).
    pub examined: u64,
    pub expected: u64,
    pub complete: bool,
    pub coverage_gaps: Vec<String>,
    pub receipt_id: String,
    pub receipt_path: String,
    /// For a part of a multi-part provider: the part just ingested. The
    /// `examined`/`complete`/`coverage_gaps` above are then the PROVIDER-level
    /// aggregate over every ingested part, so the outstanding work is named
    /// (`reasoning-parts-pending:<provider>:<ingested>/<total>`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts_total: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts_ingested: Option<u32>,
    /// Part numbers still awaiting ingest.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts_pending: Vec<u32>,
}

/// Coverage derived from what the lens packet carried, never from the
/// submitter's attestation.
pub(super) struct PacketCoverage {
    pub(super) examined: u64,
    pub(super) gaps: Vec<String>,
    pub(super) detail: Value,
}

/// The risk-sampled fields a packet's `excerptCoverage` carries.
pub(super) struct SampledPacket {
    pub(super) bundle: String,
    pub(super) review_set_digest: String,
    pub(super) review_set_count: usize,
    /// Loaded from the promotion file by `load_promotion`; packets carry only
    /// counts, the digest and the file reference.
    pub(super) promoted: Vec<String>,
    /// Frozen sampled paths displaced by the promotion.
    pub(super) displaced: Vec<String>,
    pub(super) promoted_count: usize,
    pub(super) displaced_count: usize,
    pub(super) promotion_ref: Option<String>,
    pub(super) promotion_digest: Option<String>,
    /// Promotable paths the run budget could not take.
    pub(super) unpromoted: usize,
    pub(super) effective_review_set_digest: Option<String>,
    pub(super) declared_unsampled: usize,
    pub(super) excluded: usize,
    /// (alias path, canonical path)
    pub(super) aliases: Vec<(String, String)>,
}

impl SampledPacket {
    pub(super) fn from_coverage(coverage: Option<&Value>) -> Option<Self> {
        let coverage = coverage?;
        if coverage.get("coverageMode").and_then(Value::as_str)
            != Some(coverage_plan::MODE_RISK_SAMPLED)
        {
            return None;
        }
        let aliases = coverage
            .get("aliasedPaths")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        Some((
                            item.get("path")?.as_str()?.to_owned(),
                            item.get("of")?.as_str()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            bundle: coverage
                .get("bundle")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            review_set_digest: coverage
                .get("reviewSetDigest")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            review_set_count: coverage
                .get("reviewSetCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            promoted: Vec::new(),
            displaced: Vec::new(),
            promoted_count: coverage
                .get("promotedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            displaced_count: coverage
                .get("displacedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            promotion_ref: coverage
                .get("promotionRef")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            promotion_digest: coverage
                .get("promotionDigest")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            unpromoted: coverage
                .get("unpromotedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            effective_review_set_digest: coverage
                .get("effectiveReviewSetDigest")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            declared_unsampled: coverage
                .get("declaredUnsampledCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            excluded: coverage
                .get("excludedCount")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
            aliases,
        })
    }

    /// Loads the promoted and displaced lists from the run-level promotion
    /// file the packet references. Fails closed: a missing file, a file that
    /// is not the provider's own, a digest that differs from the packet's, or
    /// counts that differ from the packet's reject the packet.
    pub(super) fn load_promotion(
        &mut self,
        run_dir: &Path,
        provider_id: &str,
    ) -> Result<(), AuditError> {
        let (reference, claimed) = match (&self.promotion_ref, &self.promotion_digest) {
            (Some(reference), Some(digest)) => (reference.clone(), digest.clone()),
            (None, None) => {
                if self.promoted_count != 0 || self.displaced_count != 0 || self.unpromoted != 0 {
                    return Err(invalid(format!(
                        "lens packet for {provider_id} counts promoted, displaced or unpromoted paths but names no promotion file"
                    )));
                }
                return Ok(());
            }
            _ => {
                return Err(invalid(format!(
                    "lens packet for {provider_id} carries only one of promotionRef and promotionDigest"
                )))
            }
        };
        if reference != promotion_file_name(provider_id) {
            return Err(invalid(format!(
                "lens packet for {provider_id} names an unexpected promotion file {reference}"
            )));
        }
        let document = read_json(&run_dir.join(&reference)).map_err(|error| {
            invalid(format!(
                "promotion file {reference} for {provider_id} is missing or unreadable: {error}"
            ))
        })?;
        let promoted = string_list(document.get("promoted"));
        let displaced = string_list(document.get("displaced"));
        let unpromoted = string_list(document.get("unpromoted"));
        let findings = document.get("findings").cloned().unwrap_or(Value::Null);
        let recomputed = promotion_digest_of(&promoted, &displaced, &unpromoted, &findings);
        let stored = document.get("digest").and_then(Value::as_str);
        if recomputed.as_deref() != Some(claimed.as_str()) || stored != Some(claimed.as_str()) {
            return Err(invalid(format!(
                "promotion file {reference} for {provider_id} does not match the packet's promotionDigest"
            )));
        }
        if promoted.len() != self.promoted_count
            || displaced.len() != self.displaced_count
            || unpromoted.len() != self.unpromoted
        {
            return Err(invalid(format!(
                "promotion file {reference} for {provider_id} disagrees with the packet's promotion counts"
            )));
        }
        self.promoted = promoted;
        self.displaced = displaced;
        Ok(())
    }

    /// Paths the lens must examine: the frozen review set, minus the sampled
    /// paths promotion displaced, plus the promoted paths.
    pub(super) fn review_expected(&self) -> usize {
        (self.review_set_count + self.promoted.len()).saturating_sub(self.displaced.len())
    }

    /// The provider-level gap for promotion the run budget capped.
    pub(super) fn promotion_gap(&self) -> Option<String> {
        (self.unpromoted > 0).then(|| format!("lens-promotion-capped:{}", self.unpromoted))
    }

    pub(super) fn annotate(&self, object: &mut Map<String, Value>) {
        object.insert(
            "coverageMode".into(),
            json!(coverage_plan::MODE_RISK_SAMPLED),
        );
        object.insert("bundle".into(), json!(self.bundle));
        object.insert("reviewSetDigest".into(), json!(self.review_set_digest));
        object.insert("reviewSetCount".into(), json!(self.review_set_count));
        object.insert("reviewExpected".into(), json!(self.review_expected()));
        object.insert("promotedPaths".into(), json!(self.promoted));
        object.insert("displacedPaths".into(), json!(self.displaced));
        object.insert("unpromotedCount".into(), json!(self.unpromoted));
        object.insert("declaredUnsampled".into(), json!(self.declared_unsampled));
        object.insert("excluded".into(), json!(self.excluded));
        object.insert(
            "aliasedPaths".into(),
            Value::Array(
                self.aliases
                    .iter()
                    .map(|(alias, of)| json!({"path": alias, "of": of}))
                    .collect(),
            ),
        );
    }
}

/// The frozen coverage plan of `provider_id` from the persisted native plan.
pub(super) fn frozen_coverage_for(
    plan: &Value,
    provider_id: &str,
) -> Option<coverage_plan::FrozenCoverage> {
    plan.pointer("/nativePlan/plan/providers")?
        .as_array()?
        .iter()
        .find(|provider| provider.get("id").and_then(Value::as_str) == Some(provider_id))?
        .pointer("/configuration/coverage")
        .and_then(coverage_plan::FrozenCoverage::from_value)
}

/// A risk-sampled lens packet must carry exactly the review set the plan
/// froze; promotions may only add paths inside the frozen denominator.
pub(super) fn verify_review_binding(
    run_dir: &Path,
    plan: &Value,
    provider_id: &str,
    packet: &Value,
    denominator_paths: &[String],
) -> Result<(), AuditError> {
    let Some(frozen) = frozen_coverage_for(plan, provider_id).filter(|f| f.is_sampled()) else {
        return Ok(());
    };
    let coverage = packet.get("excerptCoverage").filter(|v| v.is_object());
    let mut carried = SampledPacket::from_coverage(coverage).ok_or_else(|| {
        invalid(format!(
            "lens packet for {provider_id} does not carry the frozen risk-sampled review set"
        ))
    })?;
    carried.load_promotion(run_dir, provider_id)?;
    if carried.review_set_digest != frozen.review_set_digest
        || carried.review_set_count != frozen.review_set.len()
    {
        return Err(invalid(format!(
            "lens packet for {provider_id} review set differs from the frozen plan"
        )));
    }
    let denominator: BTreeSet<&str> = denominator_paths.iter().map(String::as_str).collect();
    if carried
        .promoted
        .iter()
        .any(|path| !denominator.contains(path.as_str()) || frozen.review_set.contains(path))
    {
        return Err(invalid(format!(
            "lens packet for {provider_id} promotes a path outside the frozen denominator or already in the review set"
        )));
    }
    // Displacement only ever removes frozen sampled paths: never a path outside
    // the frozen review set and never a mandatory path.
    if carried
        .displaced
        .iter()
        .any(|path| !frozen.review_set.contains(path) || frozen.mandatory.contains(path))
    {
        return Err(invalid(format!(
            "lens packet for {provider_id} displaces a path outside the frozen sampled set or a mandatory path"
        )));
    }
    // The review set the packet claims to examine must re-derive from the
    // frozen plan, the displaced paths and the promoted paths alone.
    if let Some(carried_digest) = &carried.effective_review_set_digest {
        let expected = coverage_plan::effective_review_set_digest(
            &frozen.review_set,
            &carried.displaced,
            &carried.promoted,
        )?;
        if *carried_digest != expected {
            return Err(invalid(format!(
                "lens packet for {provider_id} effective review set does not match the frozen review set, displaced and promoted paths"
            )));
        }
    }
    Ok(())
}

pub(super) fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Examined coverage for one packet. `bounded-excerpts` packets count only
/// denominator paths whose excerpt is present and untruncated; omitted and
/// truncated paths become a coverage gap. `candidate-verdicts` packets (the
/// security adjudicator) are covered only when every scanner candidate got a
/// verdict. A packet that records no basis proves nothing.
pub(super) fn packet_coverage(
    provider_id: &str,
    sampled: Option<SampledPacket>,
    packet: &Value,
    denominator_paths: &[String],
    candidates_supplied: bool,
    part: Option<LensPartRef>,
) -> PacketCoverage {
    let expected = denominator_paths.len() as u64;
    let coverage = packet
        .get("excerptCoverage")
        .filter(|value| value.is_object());
    let basis = coverage
        .and_then(|value| value.get("basis"))
        .and_then(Value::as_str)
        .unwrap_or("unrecorded");
    match basis {
        "candidate-context" => {
            // This part owns only scanner dispositions. Every source path &
            // chunk must still be proved by source parts in the final union.
            let part = part.unwrap_or(LensPartRef {
                number: 0,
                total: 0,
            });
            PacketCoverage {
                examined: 0,
                gaps: vec![format!(
                    "reasoning-part-scope:{provider_id}:part {}/{}",
                    part.number, part.total
                )],
                detail: json!({"basis":basis,"examined":0,"expected":expected,
                    "part":{"number":part.number,"total":part.total},
                    "examinedPaths":[],"chunkedPaths":[],"omittedPaths":[],"truncatedPaths":[]}),
            }
        }
        "bounded-excerpts" => {
            let mut included = string_list(coverage.and_then(|value| {
                value
                    .get("materializedPaths")
                    .or_else(|| value.get("examinedPaths"))
            }))
            .into_iter()
            .collect::<BTreeSet<_>>();
            if let Some(sampled) = &sampled {
                // Identical-content aliases are credited with their canonical
                // path's excerpt.
                for (alias, canonical) in &sampled.aliases {
                    if included.contains(canonical) {
                        included.insert(alias.clone());
                    }
                }
            }
            let truncated = string_list(coverage.and_then(|value| value.get("truncatedPaths")));
            // A truncated excerpt never counts, even when the path is also listed as materialized.
            for path in &truncated {
                included.remove(path);
            }
            let examined = denominator_paths
                .iter()
                .filter(|path| included.contains(*path))
                .count() as u64;
            let omitted = coverage
                .and_then(|value| value.get("omittedPaths"))
                .cloned()
                .unwrap_or(Value::Array(Vec::new()));
            if let Some(part) = part {
                // A part proves only what it carries. Provider-level
                // completeness is the union over parts (`merge_parts`).
                let denominator: BTreeSet<&str> =
                    denominator_paths.iter().map(String::as_str).collect();
                let examined_paths = denominator_paths
                    .iter()
                    .filter(|path| included.contains(*path))
                    .cloned()
                    .collect::<Vec<_>>();
                let chunked: Vec<Value> = coverage
                    .and_then(|value| value.get("chunkedPaths"))
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter(|item| {
                                item.get("path")
                                    .and_then(Value::as_str)
                                    .is_some_and(|path| denominator.contains(path))
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                let part_meta = packet.get("part").cloned().unwrap_or(Value::Null);
                let mut detail = json!({
                    "basis": basis,
                    "examined": examined,
                    "expected": expected,
                    "part": {"number": part.number, "total": part.total},
                    "requiredParts": part_meta.get("requiredParts"),
                    "overCeiling": part_meta.get("overCeiling"),
                    "partPaths": part_meta.get("paths"),
                    "examinedPaths": examined_paths,
                    "chunkedPaths": chunked,
                    "omittedPaths": omitted,
                    "truncatedPaths": truncated,
                });
                if let (Some(sampled), Some(object)) = (&sampled, detail.as_object_mut()) {
                    sampled.annotate(object);
                }
                return PacketCoverage {
                    examined,
                    gaps: vec![format!(
                        "reasoning-part-scope:{provider_id}:part {}/{}",
                        part.number, part.total
                    )],
                    detail,
                };
            }
            // A risk-sampled lens is judged against its frozen review set;
            // paths outside it are declared unsampled, not gaps. The numeric
            // `examined` credits them so the provider-level reconciliation
            // (expected == denominator count) stays exact; the honest split is
            // in `detail` and the `lensCoverage` claim.
            let review_expected = sampled
                .as_ref()
                .map_or(expected, |sampled| sampled.review_expected() as u64);
            let mut gaps = if examined < review_expected {
                vec![format!(
                    "reasoning-excerpt-coverage:{provider_id}:{examined}/{review_expected} {}paths examined ({} omitted, {} truncated)",
                    if sampled.is_some() { "review-set " } else { "" },
                    omitted.as_array().map_or(0, Vec::len),
                    truncated.len()
                )]
            } else {
                Vec::new()
            };
            gaps.extend(sampled.as_ref().and_then(SampledPacket::promotion_gap));
            let credited = match &sampled {
                Some(sampled) => (examined + sampled.declared_unsampled as u64).min(expected),
                None => examined,
            };
            let mut detail = json!({
                "basis": basis,
                "examined": examined,
                "expected": expected,
                "omittedPaths": omitted,
                "truncatedPaths": truncated,
            });
            if let (Some(sampled), Some(object)) = (&sampled, detail.as_object_mut()) {
                sampled.annotate(object);
                object.insert("reviewExamined".into(), json!(examined));
            }
            PacketCoverage {
                examined: credited,
                gaps,
                detail,
            }
        }
        "candidate-verdicts" => {
            let examined = if candidates_supplied { expected } else { 0 };
            PacketCoverage {
                examined,
                gaps: if candidates_supplied {
                    Vec::new()
                } else {
                    vec![format!("scanner-candidates-unavailable:{provider_id}")]
                },
                detail: json!({"basis": basis, "examined": examined, "expected": expected}),
            }
        }
        _ => PacketCoverage {
            examined: 0,
            gaps: vec![format!("excerpt-coverage-unrecorded:{provider_id}")],
            detail: json!({"basis": "unrecorded", "examined": 0, "expected": expected}),
        },
    }
}

pub(in super::super) fn expected_request_id(work: &PendingLensWork) -> Result<String, AuditError> {
    let request = &work.request;
    let packet_digest =
        canonical_digest(&request.packet).map_err(|error| invalid(error.to_string()))?;
    let signature = if request.plan_signature.is_empty() {
        Value::Null
    } else {
        Value::String(request.plan_signature.clone())
    };
    let identity = json!({
        "invocationEpoch": "pending-host",
        "packetDigest": packet_digest,
        "providerId": request.provider_id,
        "contract": request.contract,
        "planDigest": request.plan_digest,
        "planSignature": signature,
        "repositoryId": request.repository_id,
        "inventoryGeneration": request.inventory_generation,
        "inventoryDigest": request.inventory_digest,
        "denominatorDigest": request.denominator_digest,
        "denominatorCount": request.denominator_count,
        "denominatorPaths": request.denominator_paths,
    });
    canonical_digest(&identity).map_err(|error| invalid(error.to_string()))
}

pub(super) fn string_field<'a>(
    value: &'a Value,
    field: &str,
    who: &str,
) -> Result<&'a str, AuditError> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("{who}: `{field}` is required")))
}

pub(super) fn array_field(value: &Value, field: &str, who: &str) -> Result<Vec<Value>, AuditError> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => Ok(items.clone()),
        Some(_) => Err(invalid(format!("{who}: `{field}` must be an array"))),
    }
}

pub(super) fn parse_packet(path: &Path) -> Result<PendingLensWork, AuditError> {
    serde_json::from_value(read_json(path)?)
        .map_err(|error| invalid(format!("lens packet is invalid: {error}")))
}

/// `<provider>.part-NNNN.json` files under `dir`, sorted by part number.
pub(super) fn part_packet_files(dir: &Path, provider_id: &str) -> Vec<(u32, PathBuf)> {
    let prefix = format!("{provider_id}.part-");
    let mut files = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let number = name
                .strip_prefix(prefix.as_str())?
                .strip_suffix(".json")?
                .parse::<u32>()
                .ok()?;
            Some((number, entry.path()))
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

/// Finds the lens packet a result was produced from. A single un-numbered
/// packet is `<provider>.json`; a partitioned provider has
/// `<provider>.part-NNNN.json` files plus `<provider>.index.json`, and the
/// result's `packetDigest` selects the part (the index is only a hint; the
/// part file's own digest decides).
pub(super) fn locate_packet(
    run_dir: &Path,
    provider_id: &str,
    result: &Value,
) -> Result<PendingLensWork, AuditError> {
    let dir = run_dir.join(LENS_PACKET_DIR);
    let single = dir.join(format!("{provider_id}.json"));
    let parts = part_packet_files(&dir, provider_id);
    if single.is_file() {
        if !parts.is_empty() {
            return Err(invalid(format!(
                "lens packets for {provider_id} are ambiguous: both {provider_id}.json and numbered parts exist; rerun `legion audit --out`"
            )));
        }
        let work = parse_packet(&single)?;
        if let Some(part) = work.part() {
            return Err(invalid(format!(
                "{provider_id}.json is part {}/{} of a partitioned lens; part packets must be filed as {provider_id}.part-NNNN.json (rerun `legion audit --out` with a current CLI)",
                part.number, part.total
            )));
        }
        return Ok(work);
    }
    if parts.is_empty() {
        return parse_packet(&single);
    }
    let wanted = result.get("packetDigest").and_then(Value::as_str);
    let hinted = read_json(&dir.join(format!("{provider_id}.index.json")))
        .ok()
        .and_then(|index| {
            index
                .get("parts")?
                .as_array()?
                .iter()
                .find(|entry| entry.get("packetDigest").and_then(Value::as_str) == wanted)
                .and_then(|entry| entry.get("part")?.as_u64())
        })
        .and_then(|number| u32::try_from(number).ok());
    let mut ordered = parts.clone();
    if let Some(hint) = hinted {
        ordered.sort_by_key(|(number, _)| *number != hint);
    }
    for (number, path) in ordered {
        let work = parse_packet(&path)?;
        let digest =
            canonical_digest(&work.request.packet).map_err(|error| invalid(error.to_string()))?;
        if Some(digest.as_str()) == wanted {
            return match work.part() {
                Some(part) if part.number == number => Ok(work),
                _ => Err(invalid(format!(
                    "{} does not carry part number {number}",
                    path.display()
                ))),
            };
        }
    }
    Err(invalid(format!(
        "lens result for {provider_id}: packetDigest does not match any of the {} lens packet parts",
        parts.len()
    )))
}

/// Validates a lens result against the frozen run and, when accepted, writes a
/// MAC'd receipt to `<run>/lens-receipts/<provider>.json` (or
/// `<provider>.part-NNNN.json` for one part of a partitioned lens).
///
/// Result shape (`kind: legion-lens-result`):
/// `{schemaVersion:1, kind, provider, packetDigest, planDigest, complete:true,
///   findings:[{...lens schema fields, anchor:{path,line,text}}],
///   withdrawn:[{id, reason, disproof:{path,line,text}}],
///   verdicts:[{candidateId, verdict, ...}]  (legacy.security.adjudication only:
///     exactly one per packet `scannerCandidates` entry; a surviving verdict
///     also needs a finding with id `adjudicated:{candidateId}`),
///   details:{semanticReview?, changeRisk?}}`
///
/// `complete:true` only attests the submitter finished. Examined coverage is
/// computed from the paths the packet carried: omitted or truncated excerpts
/// leave a coverage gap and the receipt is `partial`, not `complete`.
pub fn ingest_lens_result(
    run_dir: &Path,
    provider_id: &str,
    result: &Value,
) -> Result<IngestedLens, AuditError> {
    if !REASONING_PROVIDER_IDS.contains(&provider_id) {
        return Err(invalid(format!(
            "{provider_id} is not a reasoning provider"
        )));
    }
    let who = format!("lens result for {provider_id}");

    // --- the frozen run -----------------------------------------------------
    let plan = read_json(&run_dir.join("plan.json"))?;
    let seal_digest = plan
        .pointer("/seal/digest")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("plan.json has no seal digest"))?;
    let revision = plan
        .pointer("/binding/repositoryRevision")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("plan.json has no repository revision"))?;
    let plan_epoch = plan
        .pointer("/epoch/digest")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("this run records no epoch; rerun `legion audit --out`"))?;
    let root = PathBuf::from(
        plan.get("repository")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("plan.json has no repository root"))?,
    );
    let (key, digest) = load_epoch(run_dir)?;
    if digest != plan_epoch {
        return Err(invalid(
            "epoch key does not match the epoch recorded in plan.json",
        ));
    }
    let execution: ExecutionReport =
        serde_json::from_value(read_json(&run_dir.join("execution.json"))?)
            .map_err(|error| invalid(format!("execution.json is invalid: {error}")))?;
    let stored_report: ReportV1 =
        rightkit_evidence_contracts::Report::read_any(&read_json(&run_dir.join("report.json"))?)
            .map(|report| report.v1_core())
            .map_err(|error| invalid(format!("report.json is invalid: {error}")))?;
    crate::verify::validate_effect_artifacts(run_dir, &plan, &stored_report, &execution)?;
    let slot = execution
        .results
        .iter()
        .find(|entry| entry.provider == provider_id)
        .ok_or_else(|| invalid(format!("{provider_id} is not part of this run")))?;
    if !execution
        .pending_host
        .iter()
        .any(|pending| pending == provider_id)
    {
        return Err(invalid(format!(
            "{provider_id} was not pending-host in this run"
        )));
    }
    let required = slot.result.required;

    // --- the lens packet -----------------------------------------------------
    let work = locate_packet(run_dir, provider_id, result)?;
    let part = work.part();
    let request = &work.request;
    request.validate().map_err(|error| {
        invalid(format!(
            "{error}; only signed plans can be ingested (set AUDIT_PLAN_SIGNING_KEY)"
        ))
    })?;
    if work.provider_id != provider_id
        || request.provider_id != provider_id
        || work.status != "pending-host"
    {
        return Err(invalid("lens packet does not belong to this provider"));
    }
    if request.plan_digest != seal_digest || request.inventory_generation != revision {
        return Err(invalid(
            "lens packet is not bound to this run's frozen plan",
        ));
    }
    if request.request_id != expected_request_id(&work)? {
        return Err(invalid(
            "lens packet binding was altered after the run froze",
        ));
    }
    if (request.packet.pointer("/part/kind").and_then(Value::as_str) == Some("candidate-context")
        || request
            .packet
            .pointer("/excerptCoverage/basis")
            .and_then(Value::as_str)
            == Some("candidate-context"))
        && !super::super::candidate_routing::is_candidate_part(request)
    {
        return Err(invalid(
            "candidate-context continuation has invalid role or source shape",
        ));
    }
    verify_review_binding(
        run_dir,
        &plan,
        provider_id,
        &request.packet,
        &request.denominator_paths,
    )?;
    let packet_digest =
        canonical_digest(&request.packet).map_err(|error| invalid(error.to_string()))?;

    // --- the submitted result ------------------------------------------------
    if result.get("kind").and_then(Value::as_str) != Some(LENS_RESULT_KIND)
        || result.get("schemaVersion").and_then(Value::as_u64) != Some(1)
    {
        return Err(invalid(format!(
            "{who}: kind must be {LENS_RESULT_KIND} with schemaVersion 1"
        )));
    }
    if string_field(result, "provider", &who)? != provider_id {
        return Err(invalid(format!("{who}: provider does not match")));
    }
    if string_field(result, "packetDigest", &who)? != packet_digest {
        return Err(invalid(format!(
            "{who}: packetDigest does not match the lens packet (expected {packet_digest})"
        )));
    }
    if string_field(result, "planDigest", &who)? != request.plan_digest {
        return Err(invalid(format!(
            "{who}: planDigest does not match the frozen plan"
        )));
    }
    if result.get("complete").and_then(Value::as_bool) != Some(true) {
        return Err(invalid(format!(
            "{who}: must attest complete examination of the packet denominator; leave the lens pending instead"
        )));
    }
    let findings = array_field(result, "findings", &who)?;
    let withdrawn = array_field(result, "withdrawn", &who)?;
    let extra_details = match result.get("details") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(invalid(format!("{who}: `details` must be an object"))),
    };
    if let Some(key) = extra_details.keys().find(|key| {
        !matches!(
            key.as_str(),
            "semanticReview" | "changeRisk" | "candidateDispositions"
        )
    }) {
        return Err(invalid(format!(
            "{who}: details.{key} is not an accepted detail"
        )));
    }

    // --- findings against the lens schema -------------------------------------
    if let Some(lens) = lens_plan::lens_id_for_provider(provider_id) {
        lens_schemas::validate_lens_output(lens, &findings).map_err(|errors| {
            invalid(format!(
                "{who}: report-schema validation failed: {}",
                errors
                    .iter()
                    .map(|error| format!("{}: {}", error.field, error.reason))
                    .collect::<Vec<_>>()
                    .join("; ")
            ))
        })?;
    }

    // --- anchors against the frozen bytes ---------------------------------------
    let snapshot = plan
        .pointer("/reviewContext/snapshotManifest")
        .and_then(Value::as_str)
        .map(|path| crate::snapshot::FrozenSnapshot::open(Path::new(path)))
        .transpose()?;
    if let Some(snapshot) = &snapshot {
        let native = verify_persisted_native_plan(&plan, &execution, run_dir)?
            .ok_or_else(|| invalid("snapshot ingestion requires a sealed native plan"))?;
        let sealed_context = native
            .providers
            .iter()
            .find(|provider| provider.id.as_str() == provider_id)
            .and_then(|provider| provider.configuration.get("reasoning"))
            .and_then(|reasoning| reasoning.get("reviewContext"));
        if sealed_context != plan.get("reviewContext") {
            return Err(invalid(
                "anchor review context differs from sealed provider configuration",
            ));
        }
        snapshot.verify_source_current()?;
        if plan
            .pointer("/reviewContext/snapshotKey")
            .and_then(Value::as_str)
            != Some(snapshot.manifest.key.as_str())
        {
            return Err(invalid(
                "anchor snapshot key differs from frozen review context",
            ));
        }
    }
    // Restore the exact native inventory scope from the verified snapshot,
    // never from model-authored denominator paths or a mutable outer scope.
    let inventory = FilesystemInventorySource::new(&root)?
        .with_only_paths(
            snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.manifest.scope.inventory_filter()),
        )
        .inventory(&request.repository_id)?;
    if inventory.generation != request.inventory_generation
        || inventory.digest != request.inventory_digest
    {
        return Err(AuditError::SourceDrift(
            "the scoped snapshot no longer matches the frozen inventory; rerun the audit".into(),
        ));
    }
    let frozen = FrozenFiles {
        root: &root,
        snapshot: snapshot.as_ref(),
        source_sides: request
            .packet
            .get("sourceSides")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| invalid(format!("packet sourceSides malformed: {error}")))?
            .unwrap_or_default(),
        digests: inventory
            .entries
            .iter()
            .filter_map(|entry| {
                entry
                    .digest
                    .clone()
                    .map(|digest| (entry.path.clone(), digest))
            })
            .collect(),
    };
    let mut anchors_verified = 0usize;
    let mut seen_ids = BTreeSet::new();
    let mut finding_refs = Vec::new();
    let mut titles = Map::new();
    let mut messages = Map::new();
    let mut locations = Map::new();
    let mut finding_evidence = Map::new();
    for (index, finding) in findings.iter().enumerate() {
        let id = string_field(finding, "id", &format!("{who} finding {index}"))?;
        let label = format!("{who} finding {id}");
        if !seen_ids.insert(id.to_owned()) {
            return Err(invalid(format!("{label}: duplicate finding id")));
        }
        let (path, line) = frozen.check(&label, finding.get("anchor"))?;
        ensure_variant_anchor_in_scope(provider_id, &request.denominator_paths, &path, &label)?;
        let evidence = finding
            .get("evidence")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if !evidence_covers(&evidence, &path, line) {
            return Err(invalid(format!(
                "{label}: evidence must include a file:line entry covering the anchor {path}:{line}"
            )));
        }
        anchors_verified += 1;
        finding_refs.push(FindingRef {
            id: FindingId::new(id)?,
            severity: finding
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_owned(),
        });
        titles.insert(
            id.to_owned(),
            json!(finding
                .get("title")
                .or_else(|| finding.get("action"))
                .and_then(Value::as_str)
                .unwrap_or("Lens finding")),
        );
        messages.insert(
            id.to_owned(),
            json!(finding
                .get("failureScenario")
                .and_then(Value::as_str)
                .unwrap_or("Lens reported a finding")),
        );
        locations.insert(id.to_owned(), Value::Array(evidence));
        // Lens triage fields the lens schema defines, carried into the
        // public finding's evidence (the full finding stays in
        // `details.lensFindings`). Existing summary keys are unchanged.
        let mut triage = Map::new();
        for field in LENS_TRIAGE_FIELDS {
            if let Some(value) = finding.get(*field) {
                triage.insert((*field).to_owned(), value.clone());
            }
        }
        finding_evidence.insert(id.to_owned(), Value::Object(triage));
    }
    if let Some(part) = part {
        ensure_ids_unique_across_parts(run_dir, provider_id, part.number, &seen_ids)?;
    }
    for (index, entry) in withdrawn.iter().enumerate() {
        let id = string_field(entry, "id", &format!("{who} withdrawn {index}"))?;
        let label = format!("{who} withdrawn {id}");
        string_field(entry, "reason", &label)?;
        // A withdrawal is only accepted with the verbatim line that disproves the claim.
        let (path, _) = frozen.check(&label, entry.get("disproof"))?;
        ensure_variant_anchor_in_scope(provider_id, &request.denominator_paths, &path, &label)?;
        anchors_verified += 1;
    }

    // --- security verdicts (adjudicator only) --------------------------------------
    let submitted_verdicts = array_field(result, "verdicts", &who)?;
    let mut candidates_supplied = false;
    let mut verdict_details: Option<(Value, Value)> = None;
    // Staged adjudication: the per-stage ledger and any gaps it implies.
    let mut adjudication_ledger: Option<Value> = None;
    let mut ledger_gaps: Vec<String> = Vec::new();
    let stage_observations = if provider_id == ADJUDICATOR_PROVIDER_ID {
        runtime_adjudication(run_dir, request, &key, &digest)?
    } else {
        Vec::new()
    };
    let mut stage_context_attested = false;
    if provider_id == ADJUDICATOR_PROVIDER_ID {
        match request.packet.get("scannerCandidates") {
            Some(Value::Array(items))
                if request
                    .packet
                    .get("candidateWorkItems")
                    .is_some_and(|work| work.get("batches").is_some()) =>
            {
                // Triage, clusters, batches, confirmations and spot-checks:
                // rebuild the plan from the packet's own candidates and
                // frozen triage context, require it to match the packet, and
                // evaluate every submitted stage against it.
                let candidates: Vec<ScannerCandidate> =
                    serde_json::from_value(Value::Array(items.clone()))
                        .map_err(|error| invalid(format!("{who}: packet candidates: {error}")))?;
                let parent_packet_digest = adjudication_parent_packet_digest(&request.packet)
                    .map_err(|error| invalid(format!("{who}: {error}")))?;
                let triage_context: TriageContext = serde_json::from_value(
                    request
                        .packet
                        .pointer("/candidateWorkItems/triage/context")
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                )
                .map_err(|error| invalid(format!("{who}: triage context: {error}")))?;
                let plan =
                    build_adjudication_plan(&candidates, &triage_context, &parent_packet_digest)
                        .map_err(|error| invalid(format!("{who}: {error}")))?;
                if request.packet.get("candidateWorkItems") != Some(&plan.to_value()) {
                    return Err(invalid(format!(
                        "{who}: adjudication plan does not match the batch candidates and parent packet digest"
                    )));
                }
                let stage_gaps = super::super::security_adjudication::validate_stage_observations(
                    &plan,
                    &candidates,
                    &submitted_verdicts,
                    &stage_observations,
                )
                .map_err(|error| invalid(format!("{who}: {error}")))?;
                stage_context_attested = !stage_observations.is_empty() && stage_gaps.is_empty();
                ledger_gaps.extend(stage_gaps);
                let mut outcome = evaluate_adjudication(&plan, &candidates, &submitted_verdicts)
                    .map_err(|error| invalid(format!("{who}: {error}")))?;
                if !stage_context_attested {
                    outcome.ledger.complete = false;
                }
                for verdict in outcome
                    .verdicts
                    .iter()
                    .filter(|verdict| verdict.verdict.is_surviving())
                {
                    let finding_id = format!("adjudicated:{}", verdict.candidate_id);
                    if !seen_ids.contains(&finding_id) {
                        return Err(invalid(format!(
                            "{who}: surviving verdict for {} needs an anchored finding with id {finding_id}",
                            verdict.candidate_id
                        )));
                    }
                }
                let confirmed = if stage_context_attested {
                    confirmed_findings(&candidates, &outcome.verdicts)
                } else {
                    Vec::new()
                };
                verdict_details = Some((
                    serde_json::to_value(&outcome.verdicts)
                        .map_err(|error| invalid(error.to_string()))?,
                    serde_json::to_value(&confirmed).map_err(|error| invalid(error.to_string()))?,
                ));
                let ledger = &outcome.ledger;
                if !ledger.complete {
                    let listed = ledger
                        .outstanding
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("; ");
                    ledger_gaps.push(format!(
                        "adjudication-incomplete:{provider_id}:{} outstanding item(s), {} contested, {} batch(es) voided; first: {listed}",
                        ledger.outstanding.len(),
                        ledger.contested.len(),
                        ledger.voided_batches.len()
                    ));
                }
                adjudication_ledger = Some(json!({
                    "ledger": ledger,
                    "autoTriaged": outcome.auto_triaged,
                }));
                candidates_supplied = true;
            }
            Some(Value::Array(items)) => {
                let candidates: Vec<ScannerCandidate> =
                    serde_json::from_value(Value::Array(items.clone()))
                        .map_err(|error| invalid(format!("{who}: packet candidates: {error}")))?;
                let parent_packet_digest = if request.packet.get("candidateWorkItems").is_some() {
                    let parent_packet_digest =
                        adjudication_parent_packet_digest(&request.packet)
                            .map_err(|error| invalid(format!("{who}: {error}")))?;
                    let child_work = adjudication_work_items(&candidates, &parent_packet_digest)
                        .map_err(|error| invalid(format!("{who}: {error}")))?;
                    let expected_child_binding = json!({
                        "parentPacketDigest": parent_packet_digest,
                        "items": child_work,
                    });
                    if request.packet.get("candidateWorkItems") != Some(&expected_child_binding) {
                        return Err(invalid(format!(
                            "{who}: isolated candidate work items do not match the batch candidates and parent packet digest"
                        )));
                    }
                    for (index, verdict) in submitted_verdicts.iter().enumerate() {
                        let candidate_id = verdict
                                .get("candidateId")
                                .and_then(Value::as_str)
                                .ok_or_else(|| {
                                    invalid(format!(
                                        "{who}: verdict {index} is missing candidateId for its isolated work item"
                                    ))
                                })?;
                        let item = child_work
                                .iter()
                                .find(|item| item.packet.candidate.id == candidate_id)
                                .ok_or_else(|| {
                                    invalid(format!(
                                        "{who}: verdict {index} names candidate {candidate_id} without isolated work"
                                    ))
                                })?;
                        let expected_packet_digest = canonical_digest(&item.packet)
                            .map_err(|error| invalid(error.to_string()))?;
                        if verdict.get("workItemId").and_then(Value::as_str)
                            != Some(item.item_id.as_str())
                            || verdict.get("workPacketDigest").and_then(Value::as_str)
                                != Some(expected_packet_digest.as_str())
                        {
                            return Err(invalid(format!(
                                "{who}: verdict for {candidate_id} is not bound to its isolated work item"
                            )));
                        }
                    }
                    parent_packet_digest
                } else {
                    // Historical packets contain only the batch candidate
                    // list. Keep their Derived behavior readable; the gap
                    // below still prevents a freshness claim.
                    packet_digest.clone()
                };
                let verdicts = adjudicate_scanner_candidates(
                    &candidates,
                    &submitted_verdicts,
                    &parent_packet_digest,
                )
                .map_err(|error| invalid(format!("{who}: {error}")))?;
                for verdict in verdicts
                    .iter()
                    .filter(|verdict| verdict.verdict.is_surviving())
                {
                    let finding_id = format!("adjudicated:{}", verdict.candidate_id);
                    if !seen_ids.contains(&finding_id) {
                        return Err(invalid(format!(
                            "{who}: surviving verdict for {} needs an anchored finding with id {finding_id}",
                            verdict.candidate_id
                        )));
                    }
                }
                // Legacy derived contexts carry no authenticated stage isolation.
                // Keep raw findings, but never promote them to host-confirmed.
                let confirmed: Vec<ConfirmedSecurityFinding> = Vec::new();
                verdict_details = Some((
                    serde_json::to_value(&verdicts).map_err(|error| invalid(error.to_string()))?,
                    serde_json::to_value(&confirmed).map_err(|error| invalid(error.to_string()))?,
                ));
                candidates_supplied = true;
            }
            Some(Value::Null) if submitted_verdicts.is_empty() => {
                if request
                    .packet
                    .get("candidateWorkItems")
                    .is_some_and(|value| !value.is_null())
                {
                    return Err(invalid(format!(
                        "{who}: unavailable scanner candidates require candidateWorkItems: null"
                    )));
                }
            }
            Some(_) => {
                return Err(invalid(format!(
                    "{who}: scannerCandidates must be an array or null"
                )));
            }
            None if submitted_verdicts.is_empty() => {
                if request
                    .packet
                    .get("candidateWorkItems")
                    .is_some_and(|value| !value.is_null())
                {
                    return Err(invalid(format!(
                        "{who}: unavailable scanner candidates require candidateWorkItems: null"
                    )));
                }
            }
            _ => {
                return Err(invalid(format!(
                    "{who}: verdicts submitted but the packet carries no scanner candidates"
                )));
            }
        }
    } else if !submitted_verdicts.is_empty() {
        return Err(invalid(format!(
            "{who}: only {ADJUDICATOR_PROVIDER_ID} accepts verdicts"
        )));
    }
    let mut sampled_packet = SampledPacket::from_coverage(
        request
            .packet
            .get("excerptCoverage")
            .filter(|value| value.is_object()),
    );
    if let Some(sampled_packet) = sampled_packet.as_mut() {
        sampled_packet.load_promotion(run_dir, provider_id)?;
    }
    let mut coverage = packet_coverage(
        provider_id,
        sampled_packet,
        &request.packet,
        &request.denominator_paths,
        candidates_supplied,
        part,
    );
    coverage.gaps.append(&mut ledger_gaps);
    coverage
        .gaps
        .extend(super::super::required_packet_gaps(request));
    if let Some(frozen) = frozen_coverage_for(&plan, provider_id) {
        if !frozen.mandatory_deferred.is_empty() {
            coverage.gaps.push(format!(
                "lens-mandatory-deferred:{provider_id}:{}",
                frozen.mandatory_deferred.len()
            ));
            coverage.detail["mandatoryDeferred"] = json!(frozen.mandatory_deferred);
        }
    }
    let verification = runtime_verification(run_dir, request, &key, &digest)?;
    if stage_observations.is_empty() {
        coverage.gaps.extend(verification_result_gaps(
            provider_id,
            verification.as_ref(),
            &findings,
            &withdrawn,
            &frozen,
        )?);
    }
    let delivery = runtime_delivery(run_dir, request, &key, &digest)?;
    if delivery.is_none() && stage_observations.is_empty() {
        coverage.gaps.push(format!(
            "delivery-unverified:{provider_id}:missing authenticated host transport receipt"
        ));
        coverage.examined = 0;
        coverage.detail["examined"] = json!(0);
        coverage.detail["examinedPaths"] = json!([]);
    }
    // Trigger witnesses are frozen before sampling; packets cannot replace
    // them with model-authored or post-freeze trigger claims.
    if let Some(provider) = plan
        .pointer("/nativePlan/plan/providers")
        .and_then(Value::as_array)
        .and_then(|providers| {
            providers
                .iter()
                .find(|provider| provider.get("id").and_then(Value::as_str) == Some(provider_id))
        })
    {
        if provider
            .pointer("/configuration/triggerEvidence")
            .filter(|value| !value.is_null())
            != request
                .packet
                .get("triggerEvidence")
                .filter(|value| !value.is_null())
        {
            coverage
                .gaps
                .push(format!("trigger-binding-mismatch:{provider_id}"));
        }
    }
    if let Some(witnesses) = request
        .packet
        .pointer("/triggerEvidence/mandatoryWitnessPaths")
        .and_then(Value::as_array)
    {
        let materialized: BTreeSet<String> = string_list(
            request
                .packet
                .pointer("/excerptCoverage/materializedPaths")
                .or_else(|| request.packet.pointer("/excerptCoverage/examinedPaths")),
        )
        .into_iter()
        .collect();
        let review: BTreeSet<String> = string_list(
            request
                .packet
                .pointer("/part/paths")
                .or_else(|| request.packet.pointer("/excerptCoverage/selectedPaths")),
        )
        .into_iter()
        .collect();
        for witness in witnesses.iter().filter_map(Value::as_str) {
            // Multi-part requests prove their own part; other parts reconcile
            // through their exact selected-path denominator.
            if (part.is_none() || review.contains(witness)) && !materialized.contains(witness) {
                coverage.gaps.push(format!(
                    "trigger-witness-undelivered:{provider_id}:{witness}"
                ));
            }
        }
    }
    // The batch entry point adjudicates under `ContextPolicy::Derived`: the
    // per-candidate context id is derived from the packet digest and the
    // candidate id, so naming it proves nothing about the context the verdict
    // was reached in. Record that as a coverage gap so the result can never be
    // read as a fresh-context attestation.
    let mut adjudication_context: Option<Value> = None;
    if provider_id == ADJUDICATOR_PROVIDER_ID
        && candidates_supplied
        && !submitted_verdicts.is_empty()
        && !stage_context_attested
    {
        let unnamed = submitted_verdicts
            .iter()
            .filter(|verdict| verdict.get("contextId").and_then(Value::as_str).is_none())
            .count();
        coverage.gaps.push(format!(
            "adjudication-context-derived:{provider_id}:{} verdicts under derived context policy, {unnamed} naming no context; not a fresh-context attestation",
            submitted_verdicts.len()
        ));
        adjudication_context = Some(json!({
            "policy": "derived",
            "attested": false,
            "verdicts": submitted_verdicts.len(),
            "verdictsNamingNoContext": unnamed,
        }));
    }
    let mut complete = coverage.gaps.is_empty();
    let mut status = if complete {
        ProviderStatus::Complete
    } else {
        ProviderStatus::Partial
    };

    // --- build the result and the MAC'd receipt ----------------------------------
    let expected = request.denominator_count;
    let mut details: BTreeMap<String, Value> = BTreeMap::new();
    details.insert("reasoningHostState".into(), json!("ingested"));
    details.insert("lensIds".into(), json!(work.lens_ids));
    details.insert("lensFindings".into(), Value::Array(findings.clone()));
    if let Some(dispositions) = result.get("candidateDispositions") {
        details.insert("candidateDispositions".into(), dispositions.clone());
    }
    details.insert("withdrawnFindings".into(), Value::Array(withdrawn.clone()));
    details.insert("findingTitles".into(), Value::Object(titles));
    details.insert("findingMessages".into(), Value::Object(messages));
    details.insert("findingLocations".into(), Value::Object(locations));
    details.insert("findingEvidence".into(), Value::Object(finding_evidence));
    details.insert(
        "ingest".into(),
        json!({
            "host": INGEST_HOST,
            "epochDigest": digest,
            "packetDigest": packet_digest,
            "anchorsVerified": anchors_verified,
        }),
    );
    details.insert("packetCoverage".into(), coverage.detail.clone());
    if let Some(evidence) = delivery {
        details.insert("deliveryEvidence".into(), evidence);
    }
    if let Some(evidence) = verification {
        details.insert("verificationEvidence".into(), evidence);
    }
    if !stage_observations.is_empty() {
        details.insert(
            "adjudicationDeliveryEvidence".into(),
            json!(stage_observations),
        );
        details.insert("rawAdjudicationVerdicts".into(), json!(submitted_verdicts));
    }
    if let Some((verdicts, confirmed)) = verdict_details {
        details.insert("securityVerdicts".into(), verdicts);
        details.insert("securityConfirmed".into(), confirmed);
    }
    if let Some(context) = adjudication_context {
        details.insert("adjudicationContext".into(), context);
    }
    if let Some(ledger) = adjudication_ledger {
        details.insert("adjudicationLedger".into(), ledger);
    }
    for (field, value) in extra_details {
        details.insert(field, value);
    }
    let provider = ProviderId::new(provider_id)?;
    let mut provider_result = ProviderResult {
        schema_version: 1,
        provider,
        applicable: true,
        required,
        status,
        complete,
        coverage: Some(Coverage {
            denominator_digest: request.denominator_digest.clone(),
            expected,
            examined: coverage.examined,
            gaps: coverage.gaps.clone(),
        }),
        findings: finding_refs,
        coverage_gaps: coverage.gaps.clone(),
        degradation: Vec::new(),
        details,
    };
    let candidate_gaps =
        super::super::pending_candidate_review_gaps(request, &provider_result).map_err(invalid)?;
    if !candidate_gaps.is_empty() {
        coverage.gaps.extend(candidate_gaps);
        complete = false;
        status = ProviderStatus::Partial;
        provider_result.complete = complete;
        provider_result.status = status;
        provider_result.coverage_gaps = coverage.gaps.clone();
        if let Some(value) = provider_result.coverage.as_mut() {
            value.gaps = coverage.gaps.clone();
        }
    }
    provider_result
        .validate()
        .map_err(|error| invalid(format!("{who}: {error}")))?;
    let result_digest =
        canonical_digest(&provider_result).map_err(|error| invalid(error.to_string()))?;
    let receipt_id = format!(
        "ingest-{}",
        canonical_digest(&json!({"requestId": request.request_id, "resultDigest": result_digest}))
            .map_err(|error| invalid(error.to_string()))?
            .trim_start_matches("sha256:")
            .chars()
            .take(32)
            .collect::<String>()
    );
    let mut receipt = ReasoningReceipt {
        schema_version: REASONING_RECEIPT_SCHEMA_VERSION,
        kind: REASONING_RECEIPT_KIND.into(),
        receipt_id: receipt_id.clone(),
        request_id: request.request_id.clone(),
        provider_id: provider_id.into(),
        contract: request.contract.clone(),
        plan_digest: request.plan_digest.clone(),
        plan_signature: request.plan_signature.clone(),
        repository_id: request.repository_id.clone(),
        inventory_generation: request.inventory_generation.clone(),
        inventory_digest: request.inventory_digest.clone(),
        denominator_digest: request.denominator_digest.clone(),
        denominator_count: request.denominator_count,
        result_digest,
        status,
        complete,
        gaps: coverage.gaps.clone(),
        authentication: Value::Null,
    };
    receipt.authentication =
        authenticate_receipt(&receipt, &key, INGEST_HOST, &digest).map_err(invalid)?;
    let paths: BTreeSet<&String> = request.denominator_paths.iter().collect();
    let denominator = InventoryDenominator {
        entries: inventory
            .entries
            .iter()
            .filter(|entry| paths.contains(&entry.path))
            .cloned()
            .collect(),
        digest: request.denominator_digest.clone(),
    };
    let response = ReasoningHostResponse {
        result: provider_result,
        receipt,
    };
    // The same reconciliation the in-process host path runs: receipt binding,
    // MAC, lens schema, semantic-review and change-risk validation.
    let accepted = verify_response(request, &denominator, &response, &key)
        .map_err(|error| invalid(format!("{who} rejected: {error}")))?;

    let mut stored = json!({
        "schemaVersion": 1,
        "kind": "legion-lens-receipt",
        "provider": provider_id,
        "result": accepted,
    });
    let receipt_name = match part {
        Some(part) => {
            stored["part"] = json!({"number": part.number, "total": part.total});
            format!("{provider_id}.part-{:04}.json", part.number)
        }
        None => format!("{provider_id}.json"),
    };
    let path = write_atomic(
        &run_dir.join(LENS_RECEIPT_DIR),
        &receipt_name,
        &serde_json::to_vec_pretty(&stored).map_err(|error| invalid(error.to_string()))?,
    )?;
    if provider_id == super::super::followup::VARIANT_PROVIDER_ID
        && plan.get("followupOf").is_some()
    {
        // The follow-up's variant pass is accounted for in a sealed ledger
        // written by the host, never taken from the model's say-so alone.
        super::super::followup::record_variant_pass(
            run_dir,
            &plan,
            &request.packet,
            result,
            part.map(|part| part.number),
        )?;
    }
    let mut ingested = IngestedLens {
        provider: provider_id.into(),
        lens_ids: work.lens_ids.clone(),
        findings: findings.len(),
        withdrawn: withdrawn.len(),
        anchors_verified,
        examined: coverage.examined,
        expected,
        complete,
        coverage_gaps: coverage.gaps,
        receipt_id,
        receipt_path: path.to_string_lossy().into_owned(),
        part: None,
        parts_total: None,
        parts_ingested: None,
        parts_pending: Vec::new(),
    };
    if let Some(part) = part {
        // Report the PROVIDER-level state after this part: the union over
        // every ingested part, with the outstanding work named.
        let loaded = load_receipts(run_dir, &plan, &execution, Some(provider_id))?;
        let merged = loaded
            .iter()
            .find(|entry| entry.provider == provider_id)
            .ok_or_else(|| invalid(format!("{who}: the ingested part receipt did not load")))?;
        ingested.examined = merged
            .result
            .coverage
            .as_ref()
            .map_or(0, |coverage| coverage.examined);
        ingested.complete = merged.result.complete;
        ingested.coverage_gaps = merged.result.coverage_gaps.clone();
        ingested.part = Some(part.number);
        if let Some(progress) = &merged.parts {
            ingested.parts_total = Some(progress.total);
            ingested.parts_ingested = Some(progress.ingested.len() as u32);
            ingested.parts_pending = progress.pending.clone();
        }
    }
    Ok(ingested)
}

/// Rejects a part whose finding ids collide with another ingested part's:
/// the consolidated report keys findings by id.
pub(super) fn ensure_ids_unique_across_parts(
    run_dir: &Path,
    provider_id: &str,
    part_number: u32,
    ids: &BTreeSet<String>,
) -> Result<(), AuditError> {
    let dir = run_dir.join(LENS_RECEIPT_DIR);
    let prefix = format!("{provider_id}.part-");
    for entry in fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(other) = name
            .strip_prefix(prefix.as_str())
            .and_then(|rest| rest.strip_suffix(".json"))
            .and_then(|number| number.parse::<u32>().ok())
        else {
            continue;
        };
        if other == part_number {
            continue;
        }
        let Ok(value) = read_json(&entry.path()) else {
            continue;
        };
        let used = value
            .pointer("/result/details/lensFindings")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|finding| finding.get("id").and_then(Value::as_str));
        for id in used {
            if ids.contains(id) {
                return Err(invalid(format!(
                    "finding id {id} is already used by part {other} of {provider_id}; ids must be unique across parts (prefix with p{part_number:04}-)"
                )));
            }
        }
    }
    Ok(())
}
