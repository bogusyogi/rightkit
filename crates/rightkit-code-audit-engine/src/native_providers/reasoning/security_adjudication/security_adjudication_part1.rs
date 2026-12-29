use super::*;

/// [`adjudicate_scanner_candidates_isolated`] generalized over
/// [`AdjudicationScope`]. Under [`AdjudicationScope::Batch`] `candidates` are
/// every member of the batch's clusters and `verdicts` cover the cluster
/// representatives only; the result has one row per member.
pub fn adjudicate_scanner_candidates_scoped(
    candidates: &[ScannerCandidate],
    verdicts: &[Value],
    packet_digest: &str,
    policy: ContextPolicy,
    scope: &AdjudicationScope<'_>,
) -> Result<Vec<SecurityVerdict>, SecurityAdjudicationError> {
    validate_candidate_ids(candidates)?;
    let mut by_id: BTreeMap<&str, &ScannerCandidate> = BTreeMap::new();
    for candidate in candidates {
        by_id
            .entry(candidate.finding_id.as_str())
            .or_insert(candidate);
    }
    if let AdjudicationScope::Batch { batch, clusters } = scope {
        let computed = cluster_candidates(candidates)?;
        let mut assigned = BTreeSet::new();
        for cluster in *clusters {
            if !batch.cluster_ids.contains(&cluster.cluster_id)
                || !computed.iter().any(|expected| expected == cluster)
                || cluster
                    .member_ids
                    .iter()
                    .any(|member| !assigned.insert(member.as_str()))
            {
                return Err(SecurityAdjudicationError::CandidateSetup {
                    id: cluster.representative_id.clone(),
                    reason:
                        "batch clusters must preserve evidenced equivalence and unique assignment"
                            .into(),
                });
            }
        }
    }
    // The candidates that need a verdict of their own.
    let adjudicated: Vec<ScannerCandidate> = match scope {
        AdjudicationScope::Batch { clusters, .. } => clusters
            .iter()
            .map(|cluster| {
                by_id
                    .get(cluster.representative_id.as_str())
                    .map(|candidate| (*candidate).clone())
                    .ok_or_else(|| SecurityAdjudicationError::CandidateSetup {
                        id: cluster.representative_id.clone(),
                        reason: format!(
                            "representative of cluster {} is not among the batch candidates",
                            cluster.cluster_id
                        ),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => candidates.to_vec(),
    };
    let shared_context = matches!(scope, AdjudicationScope::Batch { .. });
    let mut items: BTreeMap<String, CandidateAdjudicationItem> = BTreeMap::new();
    for candidate in &adjudicated {
        if !items.contains_key(&candidate.finding_id) {
            items.insert(
                candidate.finding_id.clone(),
                scoped_item(scope, candidate, packet_digest)?,
            );
        }
    }
    // Which candidate each issued context belongs to, to name the other party
    // when a verdict claims a context that is not its own.
    let issued = items
        .iter()
        .map(|(id, item)| (item.context_id.clone(), id.clone()))
        .collect::<BTreeMap<_, _>>();

    let mut closed: BTreeMap<String, SecurityVerdict> = BTreeMap::new();
    let mut claimed_contexts: BTreeMap<String, String> = BTreeMap::new();
    // normal form of a text -> (candidate that wrote it first)
    let mut seen_text: BTreeMap<String, String> = BTreeMap::new();
    for (index, value) in verdicts.iter().enumerate() {
        let id = value
            .get("candidateId")
            .and_then(Value::as_str)
            .ok_or(SecurityAdjudicationError::MissingCandidateId(index))?;
        let candidate = by_id
            .get(id)
            .copied()
            .filter(|_| items.contains_key(id))
            .ok_or_else(|| SecurityAdjudicationError::UnknownCandidate {
                index,
                id: id.to_owned(),
            })?;
        if closed.contains_key(id) {
            return Err(SecurityAdjudicationError::DuplicateVerdict {
                index,
                id: id.to_owned(),
            });
        }
        let item = &items[id];
        let input: SecurityVerdictInput =
            serde_json::from_value(value.clone()).map_err(|error| {
                SecurityAdjudicationError::MalformedVerdict {
                    id: id.to_owned(),
                    reason: error.to_string(),
                }
            })?;

        // Context isolation.
        let attested = value.get("contextId").and_then(Value::as_str);
        match attested {
            Some(context) => {
                if context == generator_context_id(candidate) {
                    return Err(SecurityAdjudicationError::GeneratorContext(id.to_owned()));
                }
                if !shared_context {
                    if let Some(other) = issued.get(context).filter(|other| other.as_str() != id) {
                        return Err(SecurityAdjudicationError::SharedContext {
                            candidate: id.to_owned(),
                            other: other.clone(),
                            context: context.to_owned(),
                        });
                    }
                    if let Some(other) = claimed_contexts.get(context) {
                        return Err(SecurityAdjudicationError::SharedContext {
                            candidate: id.to_owned(),
                            other: other.clone(),
                            context: context.to_owned(),
                        });
                    }
                }
                if context != item.context_id {
                    return Err(SecurityAdjudicationError::UnexpectedContext {
                        candidate: id.to_owned(),
                        expected: item.context_id.clone(),
                        actual: context.to_owned(),
                    });
                }
                claimed_contexts.insert(context.to_owned(), id.to_owned());
            }
            None if policy == ContextPolicy::Attested => {
                return Err(SecurityAdjudicationError::MissingContextAttestation(
                    id.to_owned(),
                ));
            }
            None => {}
        }

        // The evidentiary bar for the verdict kind, then meaningful content.
        let citations = parse_citations(value);
        let cited = citations
            .iter()
            .map(|citation| json!({"file": citation.file, "line": citation.line}))
            .collect::<Vec<_>>();
        let domain_proof = value
            .get("domainProof")
            .cloned()
            .map(serde_json::from_value::<CandidateDomainProof>)
            .transpose()
            .map_err(|error| SecurityAdjudicationError::MalformedVerdict {
                id: id.into(),
                reason: error.to_string(),
            })?;
        let verdict = finalize_for_domain(&item.packet, input.clone(), cited, domain_proof.clone())
            .map_err(|error| wrap(id, error))?;
        let forms = validate_content(candidate, &input, &citations, domain_proof.as_ref())
            .map_err(|error| wrap(id, error))?;
        for (field, form) in forms {
            match seen_text.get(&form) {
                Some(other) if other != id => {
                    return Err(wrap(
                        id,
                        SecurityAdjudicationError::DuplicateContent {
                            candidate: id.to_owned(),
                            other: other.clone(),
                            field,
                        },
                    ));
                }
                Some(_) => {}
                None => {
                    seen_text.insert(form, id.to_owned());
                }
            }
        }
        closed.insert(id.to_owned(), verdict);
    }
    let missing = items
        .keys()
        .filter(|id| !closed.contains_key(id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(SecurityAdjudicationError::MissingVerdicts(
            missing.join(", "),
        ));
    }
    match scope {
        AdjudicationScope::Batch { clusters, .. } => expand_clusters(candidates, clusters, &closed),
        _ => Ok(candidates
            .iter()
            .filter_map(|candidate| closed.remove(candidate.finding_id.as_str()))
            .collect()),
    }
}

/// One row per candidate, copied from its cluster representative's verdict.
/// Every row records its own candidate and `cluster_id` and carries its own
/// digest, so no location is lost to clustering.
pub(super) fn expand_clusters(
    candidates: &[ScannerCandidate],
    clusters: &[Cluster],
    closed: &BTreeMap<String, SecurityVerdict>,
) -> Result<Vec<SecurityVerdict>, SecurityAdjudicationError> {
    let mut cluster_of: BTreeMap<&str, &Cluster> = BTreeMap::new();
    for cluster in clusters {
        for member in &cluster.member_ids {
            cluster_of.insert(member.as_str(), cluster);
        }
    }
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for candidate in candidates {
        if !seen.insert(candidate.finding_id.as_str()) {
            continue;
        }
        let cluster = cluster_of
            .get(candidate.finding_id.as_str())
            .copied()
            .ok_or_else(|| SecurityAdjudicationError::CandidateSetup {
                id: candidate.finding_id.clone(),
                reason: "candidate is not a member of any cluster in this batch".to_owned(),
            })?;
        let representative = closed
            .get(cluster.representative_id.as_str())
            .ok_or_else(|| SecurityAdjudicationError::CandidateSetup {
                id: cluster.representative_id.clone(),
                reason: "cluster representative has no verdict".to_owned(),
            })?;
        let mut row = representative.clone();
        row.candidate_id = candidate.finding_id.clone();
        row.candidate_provider = candidate.provider.clone();
        row.cluster_id = Some(cluster.cluster_id.clone());
        row.verdict_digest = String::new();
        row.verdict_digest = canonical_digest(&row)
            .map_err(|error| SecurityAdjudicationError::Digest(error.to_string()))?;
        rows.push(row);
    }
    Ok(rows)
}

/// Batch entry point kept for compatibility. It fans out to the per-candidate
/// contexts of [`adjudicate_scanner_candidates_isolated`] under
/// [`ContextPolicy::Derived`]: the isolation and content checks apply, but a
/// verdict that names no context is accepted. Hosts that can attest the
/// context each verdict was reached in should call the isolated entry point
/// with [`ContextPolicy::Attested`].
pub fn adjudicate_scanner_candidates(
    candidates: &[ScannerCandidate],
    verdicts: &[Value],
    packet_digest: &str,
) -> Result<Vec<SecurityVerdict>, String> {
    adjudicate_scanner_candidates_isolated(
        candidates,
        verdicts,
        packet_digest,
        ContextPolicy::Derived,
    )
    .map_err(|error| error.to_string())
}

/// The surviving (`TRUE_POSITIVE` / `LIKELY_TRUE_POSITIVE`) verdicts with the
/// scanner location they confirm.
pub fn confirmed_findings(
    candidates: &[ScannerCandidate],
    verdicts: &[SecurityVerdict],
) -> Vec<ConfirmedSecurityFinding> {
    verdicts
        .iter()
        .filter(|verdict| verdict.verdict.is_surviving() && verdict.domain == "security")
        .map(|verdict| {
            let candidate = candidates
                .iter()
                .find(|candidate| candidate.finding_id == verdict.candidate_id);
            ConfirmedSecurityFinding {
                candidate_id: verdict.candidate_id.clone(),
                path: candidate.and_then(|candidate| candidate.path.clone()),
                line: candidate.and_then(|candidate| candidate.line),
                verdict: verdict.verdict,
                severity: verdict.severity.clone(),
                verdict_digest: verdict.verdict_digest.clone(),
            }
        })
        .collect()
}

/// Sorted, unique paths of confirmed findings: the input to the
/// `confirmedSecurityFinding` selector.
pub fn confirmed_paths(confirmed: &[ConfirmedSecurityFinding]) -> Vec<String> {
    confirmed
        .iter()
        .filter_map(|finding| finding.path.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(super) fn chrono_now_rfc3339() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    // Dependency-free RFC3339-ish timestamp (seconds resolution) so this
    // module needs no extra crate; callers that need calendar precision
    // should pass generated_at/context_started_at explicitly.
    format!("1970-01-01T00:00:00Z+{}s", now.as_secs())
}

// ---------------------------------------------------------------------
// Scaled adjudication: triage, clusters, batches, confirmations, spot-checks
// ---------------------------------------------------------------------
//
// At ~1.4k candidates one fresh context per candidate is not affordable, so
// adjudication is staged. Nothing here weakens what a verdict must prove; it
// moves where the per-candidate rigor is spent:
//
// 1. `triage_candidates` closes only provable non-issues, typed
//    `deterministic`, reported as `autoTriaged`, never counted as adjudicated.
// 2. `cluster_candidates` groups identical sinks; every member keeps its own
//    verdict row (`clusterId`).
// 3. `adjudication_batches` groups clusters (rule family, then file locality,
//    at most `MAX_CLUSTERS_PER_BATCH` clusters and `MAX_BATCH_TOKENS`) into one
//    fresh context per batch.
// 4. Every surviving verdict is re-adjudicated alone (`confirmation_items`),
//    a seeded 5% of routine dismissals is re-adjudicated alone
//    (`spot_check_items`; any disagreement voids the batch and reruns it one
//    candidate per context), and high-risk or uncertain dismissals go straight
//    to individual review.
//
// Context identity is host-attested. The context ids issued here are labels a
// host is asked to honour; a verdict echoing one proves nothing about how it
// was reached, so ingest keeps recording the derived-context gap.

/// Most clusters one batch may carry. Bounded by the adjudicator's frozen text
/// output cap (4096 tokens): every representative needs four prose fields and
/// a surviving one an anchored finding, so four verdicts fit with headroom.
pub const MAX_CLUSTERS_PER_BATCH: usize = 4;

/// Estimated-token bound for one batch packet (4 characters per token).
pub const MAX_BATCH_TOKENS: usize = 24_000;

/// Share of routine dismissals re-adjudicated alone, rounded up, at least one
/// per batch that has any.
pub const SPOT_CHECK_PERCENT: usize = 5;

/// Verdict basis of a deterministic triage closure.
pub const DETERMINISTIC_BASIS: &str = "deterministic";

pub const STAGE_BATCH: &str = "batch";

pub const STAGE_CONFIRMATION: &str = "confirmation";

pub const STAGE_SPOT_CHECK: &str = "spotCheck";

pub const STAGE_INDIVIDUAL: &str = "individual";

pub const TRIAGE_RULE_PATH_EXCLUDED: &str = "triage.path-excluded";

pub const TRIAGE_RULE_PLACEHOLDER: &str = "triage.placeholder-value";

pub const TRIAGE_RULE_NATIVE_RESOLVED: &str = "triage.native-resolved";

pub(super) fn digest_of<T: Serialize>(value: &T) -> Result<String, SecurityAdjudicationError> {
    canonical_digest(value).map_err(|error| SecurityAdjudicationError::Digest(error.to_string()))
}

pub(super) fn short_digest(digest: &str) -> String {
    digest
        .trim_start_matches("sha256:")
        .chars()
        .take(16)
        .collect()
}

pub(super) fn estimate_tokens(text: &str) -> usize {
    text.chars().count() / 4 + 1
}

/// Host-supplied facts triage may rely on. Both sets are frozen into the
/// packet, so ingest re-derives triage from exactly what the packet declares.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriageContext {
    /// Paths the lens denominators exclude (the host's own classification).
    #[serde(default)]
    pub excluded_paths: BTreeSet<String>,
    /// [`location_fingerprint`]s a native provider already resolved.
    #[serde(default)]
    pub resolved_fingerprints: BTreeSet<String>,
}

/// A candidate closed by a deterministic rule. It is not an adjudication.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoTriaged {
    pub candidate_id: String,
    pub rule_id: String,
    pub scanner_rule: String,
    pub verdict: SecurityVerdictKind,
    pub basis: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
    pub reason: String,
}

#[derive(Clone, Debug, Default)]
pub struct TriageOutcome {
    pub auto_triaged: Vec<AutoTriaged>,
    pub remaining: Vec<ScannerCandidate>,
}

pub(super) fn lower_path(path: &str) -> String {
    path.trim().replace('\\', "/").to_lowercase()
}

/// Test and fixture paths are never auto-closed: real secrets leak there.
pub(super) fn path_is_test_or_fixture(path: &str) -> bool {
    let lower = lower_path(path);
    let mut parts = lower.split('/').collect::<Vec<_>>();
    let name = parts.pop().unwrap_or_default();
    parts.iter().any(|part| {
        matches!(
            *part,
            "test"
                | "tests"
                | "__tests__"
                | "spec"
                | "specs"
                | "fixture"
                | "fixtures"
                | "__fixtures__"
                | "testdata"
                | "mocks"
                | "__mocks__"
                | "e2e"
        )
    }) || name.starts_with("test_")
        || [
            "_test.go",
            "_test.rs",
            "_test.py",
            ".test.js",
            ".test.ts",
            ".test.tsx",
            ".spec.js",
            ".spec.ts",
            ".spec.tsx",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// Generated, vendored, minified or lock files: what the lens denominators
/// leave out.
pub(super) fn excluded_path_kind(path: &str) -> Option<&'static str> {
    let lower = lower_path(path);
    let mut parts = lower.split('/').collect::<Vec<_>>();
    let name = parts.pop().unwrap_or_default();
    if parts.iter().any(|part| {
        matches!(
            *part,
            "node_modules" | "vendor" | "vendored" | "third_party" | "third-party"
        )
    }) {
        return Some("vendored");
    }
    if parts
        .iter()
        .any(|part| matches!(*part, "generated" | "__generated__"))
        || name.contains(".generated.")
        || name.contains("_generated.")
        || name.ends_with(".pb.go")
        || name.ends_with("_pb2.py")
    {
        return Some("generated");
    }
    if name.ends_with(".min.js") || name.ends_with(".min.css") {
        return Some("minified");
    }
    if name.ends_with(".lock")
        || matches!(
            name,
            "package-lock.json" | "pnpm-lock.yaml" | "npm-shrinkwrap.json" | "go.sum"
        )
    {
        return Some("lock file");
    }
    None
}

pub(super) fn rule_is_secret_like(rule: &str) -> bool {
    let lower = rule.to_lowercase();
    [
        "secret",
        "credential",
        "password",
        "passwd",
        "token",
        "api-key",
        "api_key",
        "apikey",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// Exact, stock placeholder literals. Deliberately narrow: `changeme`,
/// `password` and `secret` are default credentials, not placeholders.
pub(super) const STRICT_PLACEHOLDERS: &[&str] = &[
    "example",
    "sample",
    "dummy",
    "placeholder",
    "notasecret",
    "yourapikey",
    "yourkey",
    "yourtoken",
    "yoursecret",
    "yourpassword",
];

pub(super) fn quoted_literals(text: &str) -> Vec<String> {
    let mut literals = Vec::new();
    let mut quote: Option<char> = None;
    let mut current = String::new();
    for character in text.chars() {
        match quote {
            Some(open) if character == open => {
                literals.push(std::mem::take(&mut current));
                quote = None;
            }
            Some(_) => current.push(character),
            None if character == '"' || character == '\'' => quote = Some(character),
            None => {}
        }
    }
    literals
}

/// True only when the anchored line assigns a secret-shaped rule's value to
/// nothing but stock placeholder literals. A redacted excerpt can hide a real
/// value, so any redaction marker disables the rule.
pub(super) fn placeholder_value(candidate: &ScannerCandidate) -> bool {
    if !rule_is_secret_like(&candidate.rule) {
        return false;
    }
    let Some(excerpt) = candidate.evidence_excerpt.as_deref() else {
        return false;
    };
    if excerpt.to_lowercase().contains("redacted") {
        return false;
    }
    let literals = quoted_literals(excerpt);
    !literals.is_empty()
        && literals.iter().all(|literal| {
            let form = normal_form(literal);
            STRICT_PLACEHOLDERS.contains(&form.as_str())
                || (form.len() >= 4 && form.chars().all(|character| character == 'x'))
        })
}

pub(super) fn normalized_excerpt(candidate: &ScannerCandidate) -> String {
    candidate
        .evidence_excerpt
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Identity of one candidate location: scanner rule, path, line and the
/// normalized anchored text. Native providers record resolutions under it.
pub fn location_fingerprint(candidate: &ScannerCandidate) -> String {
    // A failed digest yields "", which no resolved set contains: triage then
    // leaves the candidate alone.
    digest_of(&json!({
        "kind": "candidate-location",
        "provider": candidate.provider,
        "endLine": candidate.end_line,
        "rule": candidate.rule,
        "path": candidate.path,
        "line": candidate.line,
        "excerpt": normalized_excerpt(candidate),
    }))
    .unwrap_or_default()
}

pub(super) fn resolved_by_native(candidate: &ScannerCandidate, context: &TriageContext) -> bool {
    let fingerprint = location_fingerprint(candidate);
    !fingerprint.is_empty() && context.resolved_fingerprints.contains(&fingerprint)
}

/// Close only provable non-issues. Each closure carries the verdict basis
/// `deterministic` and its rule id; none is an adjudication.
pub fn triage_candidates(
    candidates: &[ScannerCandidate],
    context: &TriageContext,
) -> TriageOutcome {
    let mut outcome = TriageOutcome::default();
    for candidate in candidates {
        let path = candidate.path.as_deref();
        let closure = if path.is_some_and(path_is_test_or_fixture) {
            None
        } else if let Some(kind) = path.and_then(|path| {
            excluded_path_kind(path).or_else(|| {
                context
                    .excluded_paths
                    .contains(&normalize_cited_path(path))
                    .then_some("excluded from the lens denominators")
            })
        }) {
            Some((
                TRIAGE_RULE_PATH_EXCLUDED,
                SecurityVerdictKind::OutOfScope,
                format!("path is a {kind} file, outside the lens denominators"),
            ))
        } else if placeholder_value(candidate) {
            Some((
                TRIAGE_RULE_PLACEHOLDER,
                SecurityVerdictKind::FalsePositive,
                "the matched value is a stock placeholder literal".to_owned(),
            ))
        } else if resolved_by_native(candidate, context) {
            Some((
                TRIAGE_RULE_NATIVE_RESOLVED,
                SecurityVerdictKind::FalsePositive,
                "a native provider already resolved this fingerprint".to_owned(),
            ))
        } else {
            None
        };
        match closure {
            Some((rule_id, verdict, reason)) => outcome.auto_triaged.push(AutoTriaged {
                candidate_id: candidate.finding_id.clone(),
                rule_id: rule_id.to_owned(),
                scanner_rule: candidate.rule.clone(),
                verdict,
                basis: DETERMINISTIC_BASIS.to_owned(),
                path: candidate.path.clone(),
                line: candidate.line,
                reason,
            }),
            None => outcome.remaining.push(candidate.clone()),
        }
    }
    outcome
}

/// Rule family: the first dotted/slashed segment of the scanner rule id.
pub(super) fn rule_family(rule: &str) -> String {
    rule.split(['.', '/', ':'])
        .find(|part| !part.is_empty())
        .unwrap_or(rule)
        .to_lowercase()
}

/// Duplicate observations with identical provider, source anchor & evidence.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cluster {
    pub cluster_id: String,
    pub fingerprint: String,
    pub rule: String,
    pub family: String,
    /// The one member that is adjudicated for the cluster.
    pub representative_id: String,
    /// Every member, representative included, in id order.
    pub member_ids: Vec<String>,
}

pub(super) fn equivalence_source_mapping(mapping: &Value) -> Value {
    let mut context = mapping.clone();
    if let Some(object) = context.as_object_mut() {
        object.remove("id");
    }
    context
}

/// Merge only duplicate observations of the same anchored source instance.
/// Missing evidence or location never establishes semantic equivalence.
pub fn cluster_candidates(
    candidates: &[ScannerCandidate],
) -> Result<Vec<Cluster>, SecurityAdjudicationError> {
    validate_candidate_ids(candidates)?;
    let mut groups: BTreeMap<String, Vec<&ScannerCandidate>> = BTreeMap::new();
    for candidate in candidates {
        let excerpt = normalized_excerpt(candidate);
        let anchored = candidate.path.as_deref().is_some_and(|path| {
            normalized_candidate_path(Path::new(""), path).as_deref() == Some(path)
        }) && candidate.line.is_some_and(|line| line > 0)
            && !excerpt.is_empty()
            && !matches!(
                candidate.location_status.as_str(),
                "invalid" | "conflicting"
            );
        let fingerprint = digest_of(&json!({
            "kind": "candidate-cluster-v2",
            "provider": candidate.provider,
            "rule": candidate.rule,
            "path": candidate.path,
            "line": candidate.line,
            "endLine": candidate.end_line,
            "excerpt": excerpt,
            "sourceContext": equivalence_source_mapping(&candidate.source_mapping),
            "sourceEvidenceDigest": candidate.evidence_digest,
            "instanceId": if anchored { None } else { Some(&candidate.finding_id) },
        }))?;
        groups.entry(fingerprint).or_default().push(candidate);
    }
    let mut clusters = Vec::new();
    for (fingerprint, mut members) in groups {
        members.sort_by(|left, right| {
            (&left.path, left.line, &left.finding_id).cmp(&(
                &right.path,
                right.line,
                &right.finding_id,
            ))
        });
        let representative = members[0];
        let mut member_ids = members
            .iter()
            .map(|member| member.finding_id.clone())
            .collect::<Vec<_>>();
        member_ids.sort();
        clusters.push(Cluster {
            cluster_id: format!("cluster-{}", short_digest(&fingerprint)),
            fingerprint,
            rule: representative.rule.clone(),
            family: rule_family(&representative.rule),
            representative_id: representative.finding_id.clone(),
            member_ids,
        });
    }
    clusters.sort_by(|left, right| left.cluster_id.cmp(&right.cluster_id));
    Ok(clusters)
}

/// One fresh-context batch of clusters.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    pub batch_id: String,
    pub item_id: String,
    /// Requested context label shared by the batch's representatives. It does
    /// not prove a fresh host context exists.
    pub context_id: String,
    pub context_policy: ContextPolicy,
    pub family: String,
    pub cluster_ids: Vec<String>,
    pub estimated_tokens: usize,
    /// The batch work packet a host hands to one fresh adjudicator context.
    pub packet: Value,
}

pub(super) fn cluster_entry(cluster: &Cluster, by_id: &BTreeMap<&str, &ScannerCandidate>) -> Value {
    let representative = by_id.get(cluster.representative_id.as_str()).copied();
    let locations = cluster
        .member_ids
        .iter()
        .map(|member| {
            let candidate = by_id.get(member.as_str()).copied();
            json!({
                "findingId": member,
                "path": candidate.and_then(|candidate| candidate.path.clone()),
                "line": candidate.and_then(|candidate| candidate.line),
                "endLine": candidate.and_then(|candidate| candidate.end_line),
                "sourceMapping": candidate.map(|candidate| &candidate.source_mapping),
                "evidenceDigest": candidate.map(|candidate| &candidate.evidence_digest),
                "locationStatus": candidate.map(|candidate| &candidate.location_status),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "clusterId": cluster.cluster_id,
        "rule": cluster.rule,
        "memberCount": cluster.member_ids.len(),
        "representative": {
            "findingId": cluster.representative_id,
            "provider": representative.map(|candidate| candidate.provider.clone()),
            "rule": representative.map(|candidate| candidate.rule.clone()),
            "severity": representative.map(|candidate| candidate.severity.clone()),
            "path": representative.and_then(|candidate| candidate.path.clone()),
            "line": representative.and_then(|candidate| candidate.line),
            "message": representative.map(|candidate| candidate.message.clone()),
            "excerpt": representative.and_then(|candidate| candidate.evidence_excerpt.clone()),
            "endLine": representative.and_then(|candidate| candidate.end_line),
            "sourceMapping": representative.map(|candidate| &candidate.source_mapping),
            "evidenceDigest": representative.map(|candidate| &candidate.evidence_digest),
            "locationStatus": representative.map(|candidate| &candidate.location_status),
            "domain": representative.map(effective_candidate_domain),
            "requiredEvidence": representative.map(|candidate| domain_required_evidence(effective_candidate_domain(candidate))),
        },
        "memberLocations": locations,
    })
}

pub(super) fn cluster_tokens(
    cluster: &Cluster,
    by_id: &BTreeMap<&str, &ScannerCandidate>,
) -> usize {
    estimate_tokens(&cluster_entry(cluster, by_id).to_string())
}

/// Group clusters by rule family, then file locality, into batches of at most
/// [`MAX_CLUSTERS_PER_BATCH`] clusters and [`MAX_BATCH_TOKENS`] estimated
/// tokens. A single oversize cluster gets a batch of its own. Batches are
/// homogeneous in rule family.
pub fn adjudication_batches(
    clusters: &[Cluster],
    candidates: &[ScannerCandidate],
    packet_digest: &str,
) -> Result<Vec<Batch>, SecurityAdjudicationError> {
    validate_candidate_ids(candidates)?;
    let mut by_id: BTreeMap<&str, &ScannerCandidate> = BTreeMap::new();
    for candidate in candidates {
        by_id
            .entry(candidate.finding_id.as_str())
            .or_insert(candidate);
    }
    let representative_path = |cluster: &Cluster| {
        by_id
            .get(cluster.representative_id.as_str())
            .and_then(|candidate| candidate.path.clone())
            .unwrap_or_default()
    };
    let mut ordered = clusters.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        (
            &left.family,
            representative_path(left),
            &left.rule,
            &left.cluster_id,
        )
            .cmp(&(
                &right.family,
                representative_path(right),
                &right.rule,
                &right.cluster_id,
            ))
    });
    let mut groups: Vec<(String, Vec<&Cluster>, usize)> = Vec::new();
    for cluster in ordered {
        let cost = cluster_tokens(cluster, &by_id);
        let fits = groups.last().is_some_and(|(family, members, tokens)| {
            *family == cluster.family
                && members.len() < MAX_CLUSTERS_PER_BATCH
                && tokens + cost <= MAX_BATCH_TOKENS
        });
        if fits {
            if let Some((_, members, tokens)) = groups.last_mut() {
                members.push(cluster);
                *tokens += cost;
            }
        } else {
            groups.push((cluster.family.clone(), vec![cluster], cost));
        }
    }
    let mut batches = Vec::with_capacity(groups.len());
    for (index, (family, members, tokens)) in groups.into_iter().enumerate() {
        let batch_id = format!("batch-{:04}", index + 1);
        let item_id = adjudication_item_id(packet_digest, &format!("{STAGE_BATCH}:{batch_id}"))?;
        let context_id = format!("adjudicator:{item_id}");
        let packet = json!({
            "schemaVersion": 1,
            "kind": "security-batch-adjudication-packet",
            "parentPacketDigest": packet_digest,
            "batchId": batch_id,
            "family": family,
            "adjudicator": {
                "provider": ADJUDICATOR_PROVIDER_ID,
                "contextId": context_id,
            },
            "requiredEvidenceByCandidateDomain": {"security":domain_required_evidence("security"),"data":domain_required_evidence("data"),"reliability":domain_required_evidence("reliability"),"release":domain_required_evidence("release")},
            "note": "one verdict per cluster representative; it is expanded to every member, which is then confirmed or spot-checked alone",
            "clusters": members
                .iter()
                .map(|cluster| cluster_entry(cluster, &by_id))
                .collect::<Vec<_>>(),
        });
        batches.push(Batch {
            batch_id,
            item_id,
            context_id,
            context_policy: ContextPolicy::Attested,
            family,
            cluster_ids: members
                .iter()
                .map(|cluster| cluster.cluster_id.clone())
                .collect(),
            estimated_tokens: tokens,
            packet,
        });
    }
    Ok(batches)
}

/// Everything derivable from the scanner candidates before any verdict
/// exists. Ingest rebuilds it from the packet and requires equality.
#[derive(Clone, Debug)]
pub struct AdjudicationPlan {
    pub parent_packet_digest: String,
    pub triage_context: TriageContext,
    pub auto_triaged: Vec<AutoTriaged>,
    pub clusters: Vec<Cluster>,
    pub batches: Vec<Batch>,
}

pub fn build_adjudication_plan(
    candidates: &[ScannerCandidate],
    context: &TriageContext,
    parent_packet_digest: &str,
) -> Result<AdjudicationPlan, SecurityAdjudicationError> {
    validate_candidate_ids(candidates)?;
    let triage = triage_candidates(candidates, context);
    let clusters = cluster_candidates(&triage.remaining)?;
    let batches = adjudication_batches(&clusters, &triage.remaining, parent_packet_digest)?;
    Ok(AdjudicationPlan {
        parent_packet_digest: parent_packet_digest.to_owned(),
        triage_context: context.clone(),
        auto_triaged: triage.auto_triaged,
        clusters,
        batches,
    })
}

impl AdjudicationPlan {
    /// The `candidateWorkItems` packet value. Confirmations and spot-checks
    /// depend on batch verdicts, so the packet carries their rules and the
    /// host derives the items with [`required_items`] once batches return.
    pub fn to_value(&self) -> Value {
        json!({
            "parentPacketDigest": self.parent_packet_digest,
            "triage": {
                "basis": DETERMINISTIC_BASIS,
                "context": self.triage_context,
                "autoTriagedCount": self.auto_triaged.len(),
                "autoTriaged": self.auto_triaged,
                "note": "deterministic closures are reported as autoTriaged and never counted as adjudicated",
            },
            "clusters": self.clusters,
            "batches": self.batches,
            "confirmations": {
                "status": "derived-after-batch-stage",
                "rule": "every surviving TRUE_POSITIVE, LIKELY_TRUE_POSITIVE, HARDENING_GAP and MISUSE_HAZARD verdict is re-adjudicated alone in a fresh context before it counts",
                "stage": STAGE_CONFIRMATION,
            },
            "spotChecks": {
                "status": "derived-after-batch-stage",
                "rule": "ceil(5% x routine dismissals) per non-empty batch, digest-seeded, re-adjudicated alone; any disagreement voids the batch and reruns it one candidate per context",
                "percent": SPOT_CHECK_PERCENT,
                "stage": STAGE_SPOT_CHECK,
                "individualStage": STAGE_INDIVIDUAL,
            },
            "limits": {
                "maxClustersPerBatch": MAX_CLUSTERS_PER_BATCH,
                "maxBatchTokens": MAX_BATCH_TOKENS,
            },
        })
    }
}

/// One required single-candidate adjudication, with its isolated work item.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StageItem {
    pub stage: String,
    pub reason: String,
    pub batch_id: Option<String>,
    /// A verdict for this item has already been ingested and validated.
    pub satisfied: bool,
    pub item: CandidateAdjudicationItem,
}

#[derive(Clone, Debug)]
pub(super) struct Requirement {
    pub(super) stage: &'static str,
    pub(super) candidate_id: String,
    pub(super) reason: String,
    pub(super) batch_id: Option<String>,
    pub(super) satisfied: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StageCount {
    pub expected: usize,
    pub ingested: usize,
}

/// What was required and what was ingested, per stage. Passing
/// `security_adjudication` requires `complete`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdjudicationLedger {
    pub batches: StageCount,
    pub confirmations: StageCount,
    pub spot_checks: StageCount,
    pub individual_reviews: StageCount,
    pub auto_triaged: usize,
    /// Candidates holding a final adjudicated row.
    pub adjudicated: usize,
    pub voided_batches: Vec<String>,
    /// Confirmations that disagreed with the verdict they confirm.
    pub contested: Vec<String>,
    /// Submitted items that were not required and so were ignored.
    pub superseded: Vec<String>,
    pub outstanding: Vec<String>,
    pub complete: bool,
}

#[derive(Clone, Debug)]
pub struct AdjudicationOutcome {
    /// Final rows, one per resolved candidate, in candidate order. Candidates
    /// that are provisional, unconfirmed, contested or unresolved have none.
    pub verdicts: Vec<SecurityVerdict>,
    pub auto_triaged: Vec<AutoTriaged>,
    pub ledger: AdjudicationLedger,
}

pub(super) fn high_risk(candidate: &ScannerCandidate) -> bool {
    let severity = candidate.severity.to_lowercase();
    if matches!(severity.as_str(), "critical" | "high" | "error") {
        return true;
    }
    let rule = candidate.rule.to_lowercase();
    rule_is_secret_like(&rule)
        || [
            "inject",
            "rce",
            "exec",
            "deserial",
            "auth",
            "crypto",
            "private-key",
            "privatekey",
        ]
        .iter()
        .any(|marker| rule.contains(marker))
}

/// Ledger `outstanding` entry formats. The `audit next` driver
/// (`crate::next`) parses these strings, so they are produced only here and
/// pinned by `outstanding_formats_are_stable`.
pub(crate) fn outstanding_batch(batch_id: &str, missing: usize) -> String {
    format!("batch:{batch_id}:{missing} cluster representative verdicts missing")
}

/// `spotCheck:<candidateId>` or `confirmation:<candidateId>`.
pub(crate) fn outstanding_stage(stage: &str, candidate_id: &str) -> String {
    format!("{stage}:{candidate_id}")
}

/// `individual:<candidateId>:<reason>`; the reason never contains `:`.
pub(crate) fn outstanding_individual(candidate_id: &str, reason: &str) -> String {
    format!("{STAGE_INDIVIDUAL}:{candidate_id}:{reason}")
}

pub(crate) fn outstanding_contested(candidate_id: &str) -> String {
    format!("contested:{candidate_id}")
}

/// Why a batch dismissal may not stand on the batch verdict alone.
pub(super) fn individual_reason(
    candidate: &ScannerCandidate,
    verdict: SecurityVerdictKind,
) -> Option<&'static str> {
    if !verdict.is_dismissal() {
        None
    } else if high_risk(candidate) {
        Some("high-risk-dismissal")
    } else if verdict == SecurityVerdictKind::LikelyFalsePositive {
        Some("uncertain-dismissal")
    } else {
        None
    }
}

pub(super) fn spot_check_selection(
    parent: &str,
    batch_id: &str,
    rows: &[&SecurityVerdict],
    pool: &[String],
) -> Result<Vec<String>, SecurityAdjudicationError> {
    if pool.is_empty() {
        return Ok(Vec::new());
    }
    let seed = digest_of(&json!({
        "kind": "spot-check-seed",
        "parentPacketDigest": parent,
        "batchId": batch_id,
        "verdicts": rows
            .iter()
            .map(|row| json!([row.candidate_id, row.verdict_digest]))
            .collect::<Vec<_>>(),
    }))?;
    let wanted = (pool.len() * SPOT_CHECK_PERCENT).div_ceil(100).max(1);
    let mut keyed = pool
        .iter()
        .map(|id| {
            Ok((
                digest_of(&json!({"seed": seed, "candidateId": id}))?,
                id.clone(),
            ))
        })
        .collect::<Result<Vec<_>, SecurityAdjudicationError>>()?;
    keyed.sort();
    Ok(keyed.into_iter().take(wanted).map(|(_, id)| id).collect())
}

pub(super) fn check_binding(
    value: &Value,
    id: &str,
    item_id: &str,
    packet_digest: &str,
) -> Result<(), SecurityAdjudicationError> {
    if value.get("workItemId").and_then(Value::as_str) != Some(item_id)
        || value.get("workPacketDigest").and_then(Value::as_str) != Some(packet_digest)
    {
        return Err(SecurityAdjudicationError::MalformedVerdict {
            id: id.to_owned(),
            reason: "verdict is not bound to its isolated work item".to_owned(),
        });
    }
    Ok(())
}

/// The isolated work item for one candidate in a named single-candidate stage
/// (`confirmation`, `spotCheck`, `individual`): the same item
/// [`required_items`] derives, built without re-evaluating a submission. Used
/// by the `audit next` driver, which learns which candidates a stage requires
/// from the ingested adjudication ledger.
pub fn stage_work_item(
    candidate: &ScannerCandidate,
    parent_packet_digest: &str,
    stage: &str,
) -> Result<CandidateAdjudicationItem, SecurityAdjudicationError> {
    scoped_item(
        &AdjudicationScope::Stage(stage),
        candidate,
        parent_packet_digest,
    )
}

pub(super) fn stage_item(
    candidate: &ScannerCandidate,
    parent: &str,
    stage: &'static str,
) -> Result<CandidateAdjudicationItem, SecurityAdjudicationError> {
    scoped_item(&AdjudicationScope::Stage(stage), candidate, parent)
}

pub(super) fn observation_error(id: &str, reason: &str) -> SecurityAdjudicationError {
    SecurityAdjudicationError::CandidateSetup {
        id: id.into(),
        reason: reason.into(),
    }
}

pub(super) fn observation_string<'a>(
    value: &'a Value,
    key: &str,
) -> Result<&'a str, SecurityAdjudicationError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| observation_error(key, "host stage observation field missing"))
}

pub(super) fn candidate_evidence_identity(
    candidate: &ScannerCandidate,
) -> Result<String, SecurityAdjudicationError> {
    if !candidate.evidence_digest.is_empty() {
        Ok(candidate.evidence_digest.clone())
    } else {
        digest_of(candidate)
    }
}

/// Derive only identities physically present in the delivered child packet.
pub(super) fn stage_packet_identities(
    stage_packet: &Value,
) -> Result<(String, String, Vec<String>, Vec<String>), SecurityAdjudicationError> {
    if stage_packet.get("schemaVersion").and_then(Value::as_u64) != Some(1)
        || stage_packet.get("kind").and_then(Value::as_str)
            != Some("legion-audit-adjudication-seat")
    {
        return Err(observation_error(
            "stage",
            "unsupported adjudication seat packet",
        ));
    }
    let stage = observation_string(stage_packet, "stage")?;
    if !matches!(
        stage,
        STAGE_BATCH | STAGE_CONFIRMATION | STAGE_SPOT_CHECK | STAGE_INDIVIDUAL
    ) {
        return Err(observation_error(
            stage,
            "unsupported host adjudication stage",
        ));
    }
    let item = observation_string(stage_packet, "itemId")?;
    let packet = stage_packet
        .get("packet")
        .ok_or_else(|| observation_error(item, "delivered child packet missing"))?;
    let mut representatives = Vec::new();
    let mut members = Vec::new();
    if stage == STAGE_BATCH {
        let clusters = packet
            .get("clusters")
            .and_then(Value::as_array)
            .ok_or_else(|| observation_error(item, "delivered batch clusters missing"))?;
        for cluster in clusters {
            representatives.push(
                observation_string(
                    cluster.get("representative").unwrap_or(&Value::Null),
                    "findingId",
                )?
                .to_owned(),
            );
            for location in cluster
                .get("memberLocations")
                .and_then(Value::as_array)
                .ok_or_else(|| observation_error(item, "delivered cluster members missing"))?
            {
                members.push(observation_string(location, "findingId")?.to_owned());
            }
        }
    } else {
        let candidate = packet
            .get("candidate")
            .ok_or_else(|| observation_error(item, "delivered candidate missing"))?;
        let id = observation_string(candidate, "id")?;
        if stage_packet.get("candidateId").and_then(Value::as_str) != Some(id) {
            return Err(observation_error(item, "stage candidate identity mismatch"));
        }
        representatives.push(id.to_owned());
        members.push(id.to_owned());
    }
    for ids in [&mut representatives, &mut members] {
        ids.sort();
        if ids.is_empty() || ids.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(observation_error(
                item,
                "delivered stage identities must be nonempty and unique",
            ));
        }
    }
    Ok((stage.into(), item.into(), representatives, members))
}

pub(super) fn candidate_source_side(candidate: &ScannerCandidate) -> &str {
    candidate
        .source_mapping
        .get("sourceSide")
        .or_else(|| candidate.source_mapping.pointer("/evidence/0/sourceSide"))
        .and_then(Value::as_str)
        .unwrap_or("selected")
}

pub(super) fn delivered_inline(packet: &Value, candidate: &ScannerCandidate) -> bool {
    let Some(excerpt) = candidate
        .evidence_excerpt
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    else {
        return false;
    };
    let matches = |value: &Value| {
        value.get("path").and_then(Value::as_str) == candidate.path.as_deref()
            && value.get("line").and_then(Value::as_u64) == candidate.line
            && value.get("excerpt").and_then(Value::as_str) == Some(excerpt)
    };
    if packet.pointer("/candidate/id").and_then(Value::as_str)
        == Some(candidate.finding_id.as_str())
    {
        return packet
            .pointer("/candidate/evidence")
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().any(matches));
    }
    packet
        .get("clusters")
        .and_then(Value::as_array)
        .is_some_and(|clusters| {
            clusters.iter().any(|cluster| {
                let contains = cluster
                    .get("memberLocations")
                    .and_then(Value::as_array)
                    .is_some_and(|members| {
                        members.iter().any(|member| {
                            member.get("findingId").and_then(Value::as_str)
                                == Some(candidate.finding_id.as_str())
                        })
                    });
                contains && cluster.get("representative").is_some_and(matches)
            })
        })
}

/// Trusted runtime helper. `host` must be process/transport observations from
/// the host, never copied from model JSON. It derives a child-only receipt;
/// signing/authentication belongs to ingest's per-run epoch sidecar.
pub fn stage_observation(
    stage_packet: &Value,
    verdicts: &[Value],
    host: &Value,
    parent_candidates: &[ScannerCandidate],
) -> Result<Value, SecurityAdjudicationError> {
    validate_candidate_ids(parent_candidates)?;
    let (stage, item, representatives, members) = stage_packet_identities(stage_packet)?;
    if host.get("sent").and_then(Value::as_bool) != Some(true)
        || host.get("processCreated").and_then(Value::as_bool) != Some(true)
        || host.get("error").is_some_and(|value| !value.is_null())
    {
        return Err(observation_error(
            &item,
            "successful observed process and transport required",
        ));
    }
    let context = observation_string(host, "contextId")?;
    let pid = host
        .get("processId")
        .and_then(Value::as_u64)
        .filter(|pid| *pid > 0)
        .ok_or_else(|| observation_error(&item, "observed process ID missing"))?;
    let response = observation_string(host, "responseDigest")?;
    let packet = stage_packet
        .get("packet")
        .ok_or_else(|| observation_error(&item, "child packet missing"))?;
    let mut verdict_digests = serde_json::Map::new();
    for row in verdicts {
        let id = observation_string(row, "candidateId")?;
        if !representatives.iter().any(|expected| expected == id)
            || row.get("stage").and_then(Value::as_str) != Some(stage.as_str())
            || row.get("workItemId").and_then(Value::as_str) != Some(item.as_str())
            || row.get("workPacketDigest").and_then(Value::as_str)
                != Some(digest_of(packet)?.as_str())
        {
            return Err(observation_error(
                id,
                "observed verdict is not bound to the delivered stage",
            ));
        }
        if verdict_digests
            .insert(id.into(), json!(digest_of(row)?))
            .is_some()
        {
            return Err(observation_error(id, "duplicate observed verdict"));
        }
    }
    let mut sources = Vec::new();
    for id in &members {
        let candidate = parent_candidates
            .iter()
            .find(|candidate| &candidate.finding_id == id)
            .ok_or_else(|| observation_error(id, "delivered candidate absent from parent"))?;
        let Some((path, line)) = candidate.path.as_deref().zip(candidate.line) else {
            continue;
        };
        if line == 0
            || matches!(
                candidate.location_status.as_str(),
                "invalid" | "conflicting" | "unknown"
            )
        {
            continue;
        }
        let end = candidate.end_line.unwrap_or(line);
        let raw = host
            .get("deliveredExcerpts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|excerpt| {
                excerpt.get("path").and_then(Value::as_str) == Some(path)
                    && excerpt
                        .get("sourceSide")
                        .and_then(Value::as_str)
                        .unwrap_or("selected")
                        == candidate_source_side(candidate)
                    && excerpt.get("mode").and_then(Value::as_str) == Some("raw")
                    && excerpt.get("truncated").and_then(Value::as_bool) != Some(true)
                    && excerpt
                        .get("redactedRanges")
                        .and_then(Value::as_array)
                        .is_none_or(Vec::is_empty)
                    && excerpt
                        .get("content")
                        .and_then(Value::as_str)
                        .is_some_and(|content| {
                            excerpt
                                .get("startLine")
                                .and_then(Value::as_u64)
                                .zip(excerpt.get("endLine").and_then(Value::as_u64))
                                .is_some_and(|(start, last)| {
                                    last >= start && content.lines().count() as u64 > last - start
                                })
                        })
                    && excerpt
                        .get("startLine")
                        .and_then(Value::as_u64)
                        .is_some_and(|start| start > 0 && start <= line)
                    && excerpt
                        .get("endLine")
                        .and_then(Value::as_u64)
                        .is_some_and(|last| last >= end)
            });
        let (last, delivery_kind, content_digest) = if let Some(raw) = raw {
            (end, "raw-excerpt", digest_of(raw)?)
        } else if delivered_inline(packet, candidate) {
            (
                line,
                "inline-evidence",
                digest_of(&candidate.evidence_excerpt)?,
            )
        } else {
            continue;
        };
        sources.push(json!({"candidateId":id,"path":path,"sourceSide":candidate_source_side(candidate),"startLine":line,"endLine":last,
            "evidenceDigest":candidate_evidence_identity(candidate)?,"deliveryKind":delivery_kind,"contentDigest":content_digest}));
    }
    Ok(
        json!({"schemaVersion":1,"kind":"legion-adjudication-stage-observation","stage":stage,
        "workItemId":item,"workPacketDigest":digest_of(packet)?,"candidateIds":representatives,
        "deliveredCandidateIds":members,"observedContextId":context,"processId":pid,"processCreated":true,
        "processCreationTicks":host.get("processCreationTicks"),"responseDigest":response,"verdictDigests":verdict_digests,
        "deliveredPacketBytes":canonical_json_bytes(packet).map_err(|error| SecurityAdjudicationError::Digest(error.to_string()))?.len(),
        "complete":true,"truncated":false,"sourceDelivery":sources}),
    )
}

/// Consume only observations authenticated by ingest's host epoch sidecar.
/// Missing transport/source receipts are explicit gaps; mismatched identities,
/// tampering, replay, or real context/process reuse are errors. Model context
/// labels remain routing fields and confer no delivery/isolation authority.
pub fn validate_stage_observations(
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    submitted: &[Value],
    observations: &[Value],
) -> Result<Vec<String>, SecurityAdjudicationError> {
    validate_candidate_ids(candidates)?;
    let mut gaps = BTreeSet::new();
    let mut seen_observations = BTreeSet::new();
    let mut contexts = BTreeSet::new();
    let mut processes = BTreeSet::new();
    let mut matched = BTreeSet::new();
    for observation in observations {
        let item = observation_string(observation, "workItemId")?;
        let stage = observation_string(observation, "stage")?;
        if observation.get("schemaVersion").and_then(Value::as_u64) != Some(1)
            || observation.get("kind").and_then(Value::as_str)
                != Some("legion-adjudication-stage-observation")
            || observation.get("complete").and_then(Value::as_bool) != Some(true)
            || observation.get("truncated").and_then(Value::as_bool) != Some(false)
            || observation.get("processCreated").and_then(Value::as_bool) != Some(true)
        {
            return Err(observation_error(
                item,
                "incomplete or malformed authenticated stage observation",
            ));
        }
        let context = observation_string(observation, "observedContextId")?;
        let pid = observation
            .get("processId")
            .and_then(Value::as_u64)
            .filter(|pid| *pid > 0)
            .ok_or_else(|| observation_error(item, "observed process ID missing"))?;
        let response_digest = observation_string(observation, "responseDigest")?;
        if !seen_observations.insert((stage, item, context, response_digest))
            || !contexts.insert(context)
            || !processes.insert((
                pid,
                observation
                    .get("processCreationTicks")
                    .and_then(Value::as_u64),
            ))
        {
            return Err(observation_error(
                item,
                "stage observation replay or actual host context/process reuse",
            ));
        }
        let (packet, mut expected_ids, mut members) = if stage == STAGE_BATCH {
            let batch = plan
                .batches
                .iter()
                .find(|batch| batch.item_id == item)
                .ok_or_else(|| observation_error(item, "observed batch is not in frozen plan"))?;
            let clusters = plan
                .clusters
                .iter()
                .filter(|cluster| batch.cluster_ids.contains(&cluster.cluster_id));
            let mut representatives = Vec::new();
            let mut members = Vec::new();
            for cluster in clusters {
                representatives.push(cluster.representative_id.clone());
                members.extend(cluster.member_ids.clone());
            }
            (batch.packet.clone(), representatives, members)
        } else if matches!(
            stage,
            STAGE_CONFIRMATION | STAGE_SPOT_CHECK | STAGE_INDIVIDUAL
        ) {
            let mut found = None;
            for candidate in candidates {
                let work = stage_work_item(candidate, &plan.parent_packet_digest, stage)?;
                if work.item_id == item {
                    found = Some((
                        serde_json::to_value(work.packet).map_err(|error| {
                            SecurityAdjudicationError::Digest(error.to_string())
                        })?,
                        vec![candidate.finding_id.clone()],
                        vec![candidate.finding_id.clone()],
                    ));
                    break;
                }
            }
            found.ok_or_else(|| {
                observation_error(item, "observed individual stage is not in frozen plan")
            })?
        } else {
            return Err(observation_error(item, "unknown authenticated stage"));
        };
        expected_ids.sort();
        members.sort();
        if observation.get("candidateIds") != Some(&json!(expected_ids))
            || observation.get("deliveredCandidateIds") != Some(&json!(members))
            || observation.get("workPacketDigest").and_then(Value::as_str)
                != Some(digest_of(&packet)?.as_str())
            || observation
                .get("deliveredPacketBytes")
                .and_then(Value::as_u64)
                != Some(
                    canonical_json_bytes(&packet)
                        .map_err(|error| SecurityAdjudicationError::Digest(error.to_string()))?
                        .len() as u64,
                )
        {
            return Err(observation_error(
                item,
                "authenticated delivery differs from exact frozen stage packet",
            ));
        }
        let verdicts = observation
            .get("verdictDigests")
            .and_then(Value::as_object)
            .ok_or_else(|| observation_error(item, "host verdict digest ledger missing"))?;
        let mut active = false;
        for (id, digest) in verdicts {
            if !expected_ids.contains(id) {
                return Err(observation_error(
                    id,
                    "observed nonrepresentative or foreign verdict",
                ));
            }
            let row = submitted.iter().find(|row| {
                row.get("stage").and_then(Value::as_str) == Some(stage)
                    && row.get("workItemId").and_then(Value::as_str) == Some(item)
                    && row.get("candidateId").and_then(Value::as_str) == Some(id.as_str())
            });
            // Prior physical attempts remain authenticated history. Only the
            // exact currently submitted row may supply completion evidence.
            if let Some(row) = row {
                if digest.as_str() == Some(digest_of(row)?.as_str()) {
                    matched.insert((stage.to_owned(), item.to_owned(), id.clone()));
                    active = true;
                }
            }
        }
        if !active {
            continue;
        }
        let source_rows = observation
            .get("sourceDelivery")
            .and_then(Value::as_array)
            .ok_or_else(|| observation_error(item, "host source delivery ledger missing"))?;
        let mut source_ids = BTreeSet::new();
        for source in source_rows {
            let id = observation_string(source, "candidateId")?;
            if !source_ids.insert(id) || !members.iter().any(|member| member == id) {
                return Err(observation_error(
                    id,
                    "duplicate or foreign source delivery",
                ));
            }
            let candidate = candidates
                .iter()
                .find(|candidate| candidate.finding_id == id)
                .ok_or_else(|| observation_error(id, "source candidate absent"))?;
            if source.get("path").and_then(Value::as_str) != candidate.path.as_deref()
                || source.get("sourceSide").and_then(Value::as_str)
                    != Some(candidate_source_side(candidate))
                || source.get("startLine").and_then(Value::as_u64) != candidate.line
                || source.get("evidenceDigest").and_then(Value::as_str)
                    != Some(candidate_evidence_identity(candidate)?.as_str())
            {
                return Err(observation_error(
                    id,
                    "source delivery does not match frozen candidate evidence",
                ));
            }
            observation_string(source, "contentDigest")?;
            if source
                .get("endLine")
                .and_then(Value::as_u64)
                .zip(candidate.end_line.or(candidate.line))
                .is_none_or(|(delivered, required)| delivered < required)
            {
                gaps.insert(format!(
                    "adjudication-source-unread:{stage}:{item}:{id}:required range not delivered"
                ));
            }
        }
        for id in &members {
            let candidate = candidates
                .iter()
                .find(|candidate| &candidate.finding_id == id)
                .ok_or_else(|| observation_error(id, "stage member absent"))?;
            if context == generator_context_id(candidate) {
                return Err(observation_error(
                    id,
                    "actual adjudicator context equals generator context",
                ));
            }
            if !source_ids.contains(id.as_str()) {
                gaps.insert(format!(
                    "adjudication-source-unread:{stage}:{item}:{id}:source evidence not delivered"
                ));
            }
        }
    }
    for row in submitted {
        let stage = observation_string(row, "stage")?;
        let item = observation_string(row, "workItemId")?;
        let id = observation_string(row, "candidateId")?;
        if !matched.contains(&(stage.into(), item.into(), id.into())) {
            gaps.insert(format!("adjudication-host-unverified:{stage}:{item}:{id}:missing authenticated host observation"));
        }
    }
    Ok(gaps.into_iter().collect())
}

/// Validate every submitted verdict of one single-candidate stage that is
/// required; verdicts for candidates that are not required are ignored and
/// recorded as superseded.
pub(super) fn validate_stage(
    stage: &'static str,
    wanted: &BTreeSet<String>,
    values: &[&Value],
    by_id: &BTreeMap<&str, &ScannerCandidate>,
    parent: &str,
    superseded: &mut Vec<String>,
) -> Result<BTreeMap<String, SecurityVerdict>, SecurityAdjudicationError> {
    let mut candidates = Vec::new();
    let mut accepted = Vec::new();
    for (index, value) in values.iter().enumerate() {
        let id = value
            .get("candidateId")
            .and_then(Value::as_str)
            .ok_or(SecurityAdjudicationError::MissingCandidateId(index))?;
        let candidate =
            by_id
                .get(id)
                .copied()
                .ok_or_else(|| SecurityAdjudicationError::UnknownCandidate {
                    index,
                    id: id.to_owned(),
                })?;
        if !wanted.contains(id) {
            superseded.push(format!("{stage}:{id}"));
            continue;
        }
        let item = stage_item(candidate, parent, stage)?;
        check_binding(value, id, &item.item_id, &digest_of(&item.packet)?)?;
        candidates.push(candidate.clone());
        accepted.push((*value).clone());
    }
    let rows = adjudicate_scanner_candidates_scoped(
        &candidates,
        &accepted,
        parent,
        ContextPolicy::Attested,
        &AdjudicationScope::Stage(stage),
    )?;
    Ok(rows
        .into_iter()
        .map(|row| (row.candidate_id.clone(), row))
        .collect())
}

/// Evaluate a full submission (all stages, any order) against the plan.
///
/// Hard errors mean the submission is invalid (forged binding, wrong context,
/// thin or copied text, unknown candidates). A submission that is merely
/// incomplete is not an error: its gaps are in the ledger and the affected
/// candidates have no final row, so they can never count as adjudicated.
pub fn evaluate_adjudication(
    plan: &AdjudicationPlan,
    candidates: &[ScannerCandidate],
    submitted: &[Value],
) -> Result<AdjudicationOutcome, SecurityAdjudicationError> {
    evaluate_internal(plan, candidates, submitted).map(|(outcome, _)| outcome)
}
