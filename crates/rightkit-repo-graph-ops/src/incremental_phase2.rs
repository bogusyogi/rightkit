//! Native port of `blueprint/src/lib/incremental-phase2.mjs` and `lib/phase2-completion.mjs`,
//! and the operations `phase2_plan`, `phase2_verify` and `phase2_seal`.
//!
//! Phase 2 is the judgment layer over a generation: a verdict per verifiable document claim and
//! a six-dimension understanding of the repository. A verdict or dimension is reusable while the
//! content digests of the files it depends on, and (for a dimension) the verdicts it depends on,
//! are unchanged. The queue the legacy build wrote to `queue.json` is the stored `claims` of the
//! document projection here, with the code paths their `claim_code_edges` name as candidate
//! files; the verdicts, the understanding, the plan and the reconciliation decisions are JSON
//! files in the repository's `phase2` state directory.

use crate::api::{BlueprintError, BlueprintRequest, RequestContext};
use crate::delta_store::PendingDomains;
use crate::model::Operation;
use crate::store;
use rightkit_db::rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use xxhash_rust::xxh3::xxh3_128;

pub const PHASE2_INCREMENTAL_VERSION: u64 = 1;
pub const DIMENSIONS: [&str; 6] = [
    "architecture",
    "interfaces",
    "health",
    "contract",
    "security",
    "solid",
];
const VERIFIABLE_STATUSES: [&str; 5] = [
    "implemented",
    "stale",
    "contradict",
    "decision",
    "canonical",
];
const UNDERSTANDING_SHAPE: [(&str, &[&str]); 6] = [
    (
        "architecture",
        &[
            "stack",
            "components",
            "dataFlow",
            "entryPoints",
            "stateStores",
            "externalDeps",
            "deployableUnits",
            "externalServices",
            "infrastructure",
            "crossCutting",
            "capabilityCoverage",
            "flows",
            "coverageGaps",
        ],
    ),
    (
        "interfaces",
        &[
            "publicApi",
            "moduleInterfaces",
            "dataContracts",
            "configKeys",
            "extensionPoints",
            "fragileContracts",
        ],
    ),
    (
        "health",
        &[
            "oversized",
            "slop",
            "hotspots",
            "duplication",
            "coupling",
            "untested",
            "deadWeight",
            "top10",
        ],
    ),
    (
        "contract",
        &[
            "invariants",
            "constraints",
            "assumptions",
            "entropy",
            "decisions",
        ],
    ),
    (
        "security",
        &[
            "trustBoundaries",
            "secrets",
            "injectionSurface",
            "authz",
            "dataProtection",
            "dangerousPatterns",
            "posture",
        ],
    ),
    ("solid", &["dimensions", "scorecard", "top5"]),
];

/// JSON text with every object's keys in sorted order, the input of a fingerprint.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(canonical_json)
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Object(map) => {
            let sorted: BTreeMap<&String, &Value> = map.iter().collect();
            format!(
                "{{{}}}",
                sorted
                    .iter()
                    .map(|(key, value)| format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap_or_default(),
                        canonical_json(value)
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// `xxh128:` plus the XXH3-128 of the canonical JSON of `value`.
pub fn fingerprint(value: &Value) -> String {
    format!("xxh128:{:032x}", xxh3_128(canonical_json(value).as_bytes()))
}

fn unique_sorted<I: IntoIterator<Item = String>>(values: I) -> Vec<String> {
    values
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        Some(_) => true,
    }
}

/// Content digest per indexed path of a generation's file nodes (the evidence entry that names a
/// path and a content hash).
pub fn graph_file_hashes(nodes: &[crate::model::GraphNode]) -> HashMap<String, String> {
    let mut hashes = HashMap::new();
    for node in nodes {
        if node.kind != "file" {
            continue;
        }
        let evidence = node.evidence.iter().find(|item| {
            item.get("path").and_then(Value::as_str).is_some()
                && item.get("contentHash").and_then(Value::as_str).is_some()
        });
        let path = evidence
            .and_then(|item| item.get("path").and_then(Value::as_str))
            .or(node.path.as_deref());
        if let (Some(path), Some(hash)) = (
            path,
            evidence.and_then(|item| item.get("contentHash").and_then(Value::as_str)),
        ) {
            hashes.insert(path.to_owned(), hash.to_owned());
        }
    }
    hashes
}

/// The claims a verdict is owed for: a verifiable status, or candidate files.
pub fn eligible_claims(claims: &[Value]) -> Vec<&Value> {
    claims
        .iter()
        .filter(|claim| {
            claim
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|status| VERIFIABLE_STATUSES.contains(&status))
                || claim
                    .get("candidateFiles")
                    .and_then(Value::as_array)
                    .is_some_and(|files| !files.is_empty())
        })
        .collect()
}

/// A claim's evidence inputs and the fingerprint that decides whether a verdict is reusable.
#[derive(Debug, Clone)]
pub struct ClaimDescriptor {
    pub claim_id: String,
    pub input_files: Vec<String>,
    pub input_fingerprint: String,
    pub missing_inputs: Vec<String>,
}

pub fn claim_descriptor(claim: &Value, hashes: &HashMap<String, String>) -> ClaimDescriptor {
    let mut files = strings(claim.get("candidateFiles"));
    if let Some(source) = claim.get("source").and_then(Value::as_str) {
        files.push(source.to_owned());
    }
    let input_files = unique_sorted(files);
    let inputs: Vec<Value> = input_files
        .iter()
        .map(|path| json!({"path": path, "contentHash": hashes.get(path)}))
        .collect();
    let missing_inputs = input_files
        .iter()
        .filter(|path| !hashes.contains_key(*path))
        .cloned()
        .collect();
    ClaimDescriptor {
        claim_id: claim
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        input_fingerprint: fingerprint(&json!({
            "schemaVersion": PHASE2_INCREMENTAL_VERSION,
            "claim": {
                "id": claim.get("id"), "source": claim.get("source"), "line": claim.get("line"),
                "status": claim.get("status"), "text": claim.get("text"),
            },
            "inputs": inputs,
        })),
        input_files,
        missing_inputs,
    }
}

/// The fingerprint of the evidence a claim stands on.
pub fn claim_evidence_fingerprint(claim: &Value, hashes: &HashMap<String, String>) -> String {
    claim_descriptor(claim, hashes).input_fingerprint
}

fn semantic_verdict(verdict: &Value) -> Value {
    let Value::Object(map) = verdict else {
        return Value::Null;
    };
    let mut semantic = Map::new();
    for (key, value) in map {
        if ![
            "inputFiles",
            "inputFingerprint",
            "reconciliationFingerprint",
            "sourceGenerationId",
        ]
        .contains(&key.as_str())
        {
            semantic.insert(key.clone(), value.clone());
        }
    }
    Value::Object(semantic)
}

pub fn verdict_result_fingerprint(verdict: &Value) -> String {
    fingerprint(&json!({
        "schemaVersion": PHASE2_INCREMENTAL_VERSION, "verdict": semantic_verdict(verdict),
    }))
}

pub fn reconcile_input_fingerprint(verdict: &Value) -> String {
    fingerprint(&json!({
        "schemaVersion": PHASE2_INCREMENTAL_VERSION, "kind": "reconciliation",
        "verdict": semantic_verdict(verdict),
    }))
}

/// A stored reconciliation decision is current while its recorded fingerprint still describes
/// today's verdict.
pub fn is_reconciliation_decision_current(verdict: &Value, decision: Option<&Value>) -> bool {
    let Some(decision) = decision else {
        return false;
    };
    if decision.get("decision").is_none_or(Value::is_null) {
        return false;
    }
    decision
        .get("inputFingerprint")
        .and_then(Value::as_str)
        .is_some_and(|stored| stored == reconcile_input_fingerprint(verdict))
}

struct DimensionDescriptor {
    input_files: Vec<String>,
    input_verdict_ids: Vec<String>,
    missing_files: Vec<String>,
    missing_verdicts: Vec<String>,
    file_inventory_fingerprint: String,
    input_fingerprint: String,
}

fn dimension_descriptor(
    dimension: &str,
    metadata: &Value,
    hashes: &HashMap<String, String>,
    verdicts_by_id: &HashMap<String, Value>,
) -> DimensionDescriptor {
    let input_files = unique_sorted(strings(metadata.get("inputFiles")));
    let input_verdict_ids = unique_sorted(strings(metadata.get("inputVerdictIds")));
    let files: Vec<Value> = input_files
        .iter()
        .map(|path| json!({"path": path, "contentHash": hashes.get(path)}))
        .collect();
    let verdicts: Vec<Value> = input_verdict_ids
        .iter()
        .map(|id| {
            json!({"claimId": id,
                "resultFingerprint": verdicts_by_id.get(id).map(verdict_result_fingerprint)})
        })
        .collect();
    let mut paths: Vec<&String> = hashes.keys().collect();
    paths.sort();
    DimensionDescriptor {
        missing_files: input_files
            .iter()
            .filter(|path| !hashes.contains_key(*path))
            .cloned()
            .collect(),
        missing_verdicts: input_verdict_ids
            .iter()
            .filter(|id| !verdicts_by_id.contains_key(*id))
            .cloned()
            .collect(),
        file_inventory_fingerprint: fingerprint(&json!({
            "schemaVersion": PHASE2_INCREMENTAL_VERSION,
            "kind": "repository-file-inventory", "paths": paths,
        })),
        input_fingerprint: fingerprint(&json!({
            "schemaVersion": PHASE2_INCREMENTAL_VERSION, "dimension": dimension,
            "files": files, "verdicts": verdicts,
        })),
        input_files,
        input_verdict_ids,
    }
}

fn verdict_items(envelope: Option<&Value>) -> HashMap<String, Value> {
    envelope
        .and_then(|value| value.get("verdicts"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item
                        .get("claimId")
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)?;
                    Some((id.to_owned(), item.clone()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The incremental plan: which verdicts and dimensions are reusable and which need work.
pub fn build_incremental_plan(
    generation_id: Option<&str>,
    hashes: &HashMap<String, String>,
    claims: &[Value],
    verdict_envelope: Option<&Value>,
    understanding: Option<&Value>,
) -> Value {
    let previous = verdict_items(verdict_envelope);
    let mut reused_verdicts: HashMap<String, Value> = HashMap::new();
    let mut reuse = Vec::new();
    let mut verify = Vec::new();
    for claim in eligible_claims(claims) {
        let descriptor = claim_descriptor(claim, hashes);
        let prior = previous.get(&descriptor.claim_id);
        let reusable = prior.is_some_and(|prior| {
            prior.get("inputFingerprint").and_then(Value::as_str)
                == Some(descriptor.input_fingerprint.as_str())
        }) && descriptor.missing_inputs.is_empty();
        if reusable {
            let mut reused = prior.cloned().unwrap_or(Value::Null);
            reused["inputFiles"] = json!(descriptor.input_files);
            reused["inputFingerprint"] = json!(descriptor.input_fingerprint);
            reused_verdicts.insert(descriptor.claim_id.clone(), reused.clone());
            reuse.push(reused);
        } else {
            let mut entry = claim.clone();
            entry["claimId"] = json!(descriptor.claim_id);
            entry["inputFiles"] = json!(descriptor.input_files);
            entry["inputFingerprint"] = json!(descriptor.input_fingerprint);
            entry["missingInputs"] = json!(descriptor.missing_inputs);
            entry["reason"] = json!(if !descriptor.missing_inputs.is_empty() {
                "missing_input"
            } else if prior.is_some() {
                "input_changed"
            } else {
                "cold_start"
            });
            verify.push(entry);
        }
    }
    let mut reused_dimensions = Vec::new();
    let mut synthesize = Vec::new();
    for dimension in DIMENSIONS {
        let metadata = understanding
            .and_then(|value| value.pointer(&format!("/incremental/dimensions/{dimension}")));
        let present = truthy(understanding.and_then(|value| value.get(dimension)));
        let Some(metadata) = metadata.filter(|_| present) else {
            synthesize.push(json!({"dimension": dimension, "reason": "cold_start"}));
            continue;
        };
        let descriptor = dimension_descriptor(dimension, metadata, hashes, &reused_verdicts);
        let dependency_missing =
            !descriptor.missing_files.is_empty() || !descriptor.missing_verdicts.is_empty();
        let dependency_set_empty =
            descriptor.input_files.is_empty() && descriptor.input_verdict_ids.is_empty();
        let shape_changed = metadata
            .get("fileInventoryFingerprint")
            .and_then(Value::as_str)
            != Some(descriptor.file_inventory_fingerprint.as_str());
        let unchanged = metadata.get("inputFingerprint").and_then(Value::as_str)
            == Some(descriptor.input_fingerprint.as_str());
        if !dependency_missing && !dependency_set_empty && !shape_changed && unchanged {
            reused_dimensions.push(dimension);
        } else {
            let reason = if dependency_missing {
                "affected_dependency"
            } else if shape_changed {
                "repository_shape_changed"
            } else if dependency_set_empty {
                "missing_dependencies"
            } else {
                "input_changed"
            };
            synthesize.push(json!({"dimension": dimension, "reason": reason,
                "missingFiles": descriptor.missing_files,
                "missingVerdicts": descriptor.missing_verdicts}));
        }
    }
    let complete = verify.is_empty() && synthesize.is_empty();
    json!({
        "schemaVersion": PHASE2_INCREMENTAL_VERSION,
        "sourceGenerationId": generation_id,
        "verdicts": {"reuse": reuse, "verify": verify},
        "dimensions": {"reuse": reused_dimensions, "synthesize": synthesize},
        "complete": complete,
    })
}

/// The claims whose verdict has to be (re)computed.
pub fn requeue_changed_verdicts(
    hashes: &HashMap<String, String>,
    claims: &[Value],
    verdict_envelope: Option<&Value>,
) -> Vec<Value> {
    build_incremental_plan(None, hashes, claims, verdict_envelope, None)["verdicts"]["verify"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn invalid(message: String) -> BlueprintError {
    BlueprintError::new(
        "phase2_seal_invalid",
        format!("phase2_seal_invalid: {message}"),
    )
}

/// Bind supplied verdicts and understanding to the current generation: each eligible claim needs
/// a verdict whose evidence exists, each dimension needs content and declared dependencies that
/// exist. Returns the sealed `(verdicts, understanding)` envelopes.
pub fn seal_phase2_artifacts(
    generation_id: Option<&str>,
    hashes: &HashMap<String, String>,
    claims: &[Value],
    verdict_envelope: Option<&Value>,
    understanding: Option<&Value>,
) -> Result<(Value, Value), BlueprintError> {
    let source_generation_id = generation_id
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("graph generationId is missing".into()))?;
    let supplied = verdict_items(verdict_envelope);
    let mut sealed = Vec::new();
    let mut sealed_by_id: HashMap<String, Value> = HashMap::new();
    for claim in eligible_claims(claims) {
        let id = claim.get("id").and_then(Value::as_str).unwrap_or_default();
        let given = supplied
            .get(id)
            .ok_or_else(|| invalid(format!("verdict missing for {id}")))?;
        let descriptor = claim_descriptor(claim, hashes);
        if !descriptor.missing_inputs.is_empty() {
            return Err(invalid(format!(
                "evidence missing for {id}: {}",
                descriptor.missing_inputs.join(", ")
            )));
        }
        let mut verdict = given.clone();
        verdict["claimId"] = json!(id);
        verdict["inputFiles"] = json!(descriptor.input_files);
        verdict["inputFingerprint"] = json!(descriptor.input_fingerprint);
        verdict["reconciliationFingerprint"] = json!(reconcile_input_fingerprint(&verdict));
        sealed_by_id.insert(id.to_owned(), verdict.clone());
        sealed.push(verdict);
    }
    let mut dimension_metadata = Map::new();
    for dimension in DIMENSIONS {
        if !truthy(understanding.and_then(|value| value.get(dimension))) {
            return Err(invalid(format!("understanding.{dimension} is missing")));
        }
        let metadata = understanding
            .and_then(|value| value.pointer(&format!("/incremental/dimensions/{dimension}")))
            .filter(|value| truthy(Some(*value)))
            .ok_or_else(|| invalid(format!("incremental metadata missing for {dimension}")))?;
        let descriptor = dimension_descriptor(dimension, metadata, hashes, &sealed_by_id);
        if descriptor.input_files.is_empty() && descriptor.input_verdict_ids.is_empty() {
            return Err(invalid(format!("{dimension} declares no dependencies")));
        }
        if !descriptor.missing_files.is_empty() || !descriptor.missing_verdicts.is_empty() {
            let missing: Vec<String> = descriptor
                .missing_files
                .iter()
                .chain(descriptor.missing_verdicts.iter())
                .cloned()
                .collect();
            return Err(invalid(format!(
                "{dimension} has missing dependencies: {}",
                missing.join(", ")
            )));
        }
        dimension_metadata.insert(
            dimension.to_owned(),
            json!({
                "inputFiles": descriptor.input_files,
                "inputVerdictIds": descriptor.input_verdict_ids,
                "inputFingerprint": descriptor.input_fingerprint,
                "fileInventoryFingerprint": descriptor.file_inventory_fingerprint,
            }),
        );
    }
    let mut verdicts = match verdict_envelope {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    verdicts.insert("sourceGenerationId".into(), json!(source_generation_id));
    verdicts.insert(
        "incrementalSchemaVersion".into(),
        json!(PHASE2_INCREMENTAL_VERSION),
    );
    verdicts.insert("verdicts".into(), Value::Array(sealed));
    let mut understanding_out = match understanding {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    understanding_out.insert("sourceGenerationId".into(), json!(source_generation_id));
    understanding_out.insert(
        "incremental".into(),
        json!({"schemaVersion": PHASE2_INCREMENTAL_VERSION, "dimensions": dimension_metadata}),
    );
    Ok((Value::Object(verdicts), Value::Object(understanding_out)))
}

/// The directory holding a repository's phase-2 artifacts.
pub fn phase2_dir(root: &Path) -> PathBuf {
    crate::graph_dir::repo_state_dir(root).join("phase2")
}

/// A JSON artifact that may be absent or unreadable.
#[derive(Debug, Clone)]
pub struct Artifact {
    pub state: &'static str,
    pub value: Option<Value>,
    pub error: Option<String>,
}

pub fn read_artifact(path: &Path) -> Artifact {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Artifact {
            state: "missing",
            value: None,
            error: None,
        },
        Err(error) => Artifact {
            state: "corrupt",
            value: None,
            error: Some(error.to_string()),
        },
        Ok(text) => match serde_json::from_str(&text) {
            Ok(value) => Artifact {
                state: "present",
                value: Some(value),
                error: None,
            },
            Err(error) => Artifact {
                state: "corrupt",
                value: None,
                error: Some(error.to_string()),
            },
        },
    }
}

/// Write `value` as pretty JSON, atomically (a temporary file renamed over the target).
pub fn write_json_atomic(path: &Path, value: &Value) -> Result<(), BlueprintError> {
    let failed = |error: std::io::Error| {
        BlueprintError::new(
            "phase2_write_failed",
            format!("{}: {error}", path.display()),
        )
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let temporary = path.with_extension(format!("tmp-{}-{stamp}", std::process::id()));
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
    );
    let outcome = fs::write(&temporary, text).and_then(|()| fs::rename(&temporary, path));
    if outcome.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    outcome.map_err(failed)
}

fn sqlite_error(error: rightkit_db::rusqlite::Error) -> BlueprintError {
    BlueprintError::new("blueprint_store_corrupt", error.to_string())
}

/// What a phase-2 operation reads from the store.
pub struct Phase2Inputs {
    pub generation_id: String,
    pub hashes: HashMap<String, String>,
    pub claims: Vec<Value>,
}

/// The generation id, the indexed file digests and the claim queue of the store at `db_path`.
pub fn load_inputs(db_path: &Path) -> Result<Phase2Inputs, BlueprintError> {
    if !db_path.exists() {
        return Err(BlueprintError::new(
            "phase2_invalid",
            "phase2_invalid: the graph store is missing; run blueprint build first",
        ));
    }
    let connection =
        store::open_store_read_only(db_path).map_err(crate::engine_support::store_error)?;
    let generation_id = store::read_generation_envelope(&connection)
        .map_err(crate::engine_support::store_error)?
        .and_then(|envelope| envelope.generation_id().map(str::to_owned))
        .ok_or_else(|| {
            BlueprintError::new(
                "phase2_invalid",
                "phase2_invalid: the graph store holds no generation; run blueprint build first",
            )
        })?;
    if store::document_projection_fingerprint(&connection)
        .map_err(crate::engine_support::store_error)?
        .is_none()
    {
        return Err(BlueprintError::new(
            "phase2_invalid",
            "phase2_invalid: the document projection is missing; run blueprint build first",
        ));
    }
    let mut hashes = HashMap::new();
    {
        let mut statement = connection
            .prepare("SELECT path, content_hash FROM files WHERE content_hash IS NOT NULL")
            .map_err(sqlite_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(sqlite_error)?;
        for row in rows {
            let (path, hash) = row.map_err(sqlite_error)?;
            hashes.insert(path, hash);
        }
    }
    let mut candidates: HashMap<String, BTreeSet<String>> = HashMap::new();
    {
        let mut statement = connection
            .prepare(
                "SELECT claim_id, evidence_code_path FROM claim_code_edges \
                 WHERE evidence_code_path IS NOT NULL",
            )
            .map_err(sqlite_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(sqlite_error)?;
        for row in rows {
            let (claim, path) = row.map_err(sqlite_error)?;
            candidates.entry(claim).or_default().insert(path);
        }
    }
    let mut claims = Vec::new();
    {
        let mut statement = connection
            .prepare(
                "SELECT id, document_id, source, line, text, status, sha1 FROM claims ORDER BY rowid",
            )
            .map_err(sqlite_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(sqlite_error)?;
        for row in rows {
            let (id, document_id, source, line, text, status, sha1) = row.map_err(sqlite_error)?;
            let files: Vec<String> = candidates
                .get(&id)
                .map(|set| set.iter().cloned().collect())
                .unwrap_or_default();
            claims.push(json!({
                "id": id, "documentId": document_id, "source": source, "line": line,
                "text": text, "status": status, "sha1": sha1, "candidateFiles": files,
            }));
        }
    }
    Ok(Phase2Inputs {
        generation_id,
        hashes,
        claims,
    })
}

struct Supplied {
    verdicts: Option<Value>,
    understanding: Option<Value>,
}

fn supplied_artifacts(request: &BlueprintRequest, root: &Path) -> Supplied {
    let dir = phase2_dir(root);
    let pick = |key: &str, file: &str| -> Option<Value> {
        request
            .input
            .get(key)
            .filter(|value| !value.is_null())
            .cloned()
            .or_else(|| read_artifact(&dir.join(file)).value)
    };
    Supplied {
        verdicts: pick("verdicts", "verdicts.json"),
        understanding: pick("understanding", "understanding.json"),
    }
}

fn plan_for(inputs: &Phase2Inputs, supplied: &Supplied) -> Value {
    build_incremental_plan(
        Some(&inputs.generation_id),
        &inputs.hashes,
        &inputs.claims,
        supplied.verdicts.as_ref(),
        supplied.understanding.as_ref(),
    )
}

fn set_state(connection: &Connection, key: &str, value: &str) -> Result<(), BlueprintError> {
    connection
        .execute(
            "INSERT INTO watch_state(key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map(|_| ())
        .map_err(sqlite_error)
}

fn current_generation_id(connection: &Connection) -> Option<String> {
    store::read_generation_envelope(connection)
        .ok()
        .flatten()
        .and_then(|envelope| envelope.generation_id().map(str::to_owned))
}

fn plan_counts(plan: &Value) -> (usize, usize) {
    let count = |pointer: &str| {
        plan.pointer(pointer)
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    };
    (count("/verdicts/verify"), count("/dimensions/synthesize"))
}

/// Clear the `doc` pending mark once its deterministic work is current (`completePendingDocDomain`).
/// The plan is always persisted; when it is complete the artifacts are resealed and the `semantic`
/// mark is cleared too, otherwise the pending judgment is recorded in `watch_state`. A mark that a
/// newer generation superseded is never cleared (`superseded`).
pub fn complete_pending_doc_domain(root: &Path, db_path: &Path) -> Result<Value, BlueprintError> {
    let mut connection = crate::engine_support::open_store(db_path)?;
    let pending: String = connection
        .query_row(
            "SELECT value FROM watch_state WHERE key = 'domains_pending'",
            [],
            |row| row.get(0),
        )
        .unwrap_or_default();
    if !PendingDomains::from_stored(&pending)
        .domains()
        .iter()
        .any(|domain| domain == "doc")
    {
        return Ok(
            json!({"state": "noop", "generationId": current_generation_id(&connection),
            "phase2Complete": null}),
        );
    }
    let inputs = load_inputs(db_path)?;
    let supplied = Supplied {
        verdicts: read_artifact(&phase2_dir(root).join("verdicts.json")).value,
        understanding: read_artifact(&phase2_dir(root).join("understanding.json")).value,
    };
    let plan = plan_for(&inputs, &supplied);
    let complete = plan["complete"].as_bool().unwrap_or(false);
    if current_generation_id(&connection).as_deref() != Some(inputs.generation_id.as_str()) {
        return Ok(
            json!({"state": "superseded", "generationId": inputs.generation_id,
            "phase2Complete": complete}),
        );
    }
    write_json_atomic(&phase2_dir(root).join("phase2-plan.json"), &plan)?;
    if complete {
        let (verdicts, understanding) = seal_phase2_artifacts(
            Some(&inputs.generation_id),
            &inputs.hashes,
            &inputs.claims,
            supplied.verdicts.as_ref(),
            supplied.understanding.as_ref(),
        )?;
        write_json_atomic(&phase2_dir(root).join("verdicts.json"), &verdicts)?;
        write_json_atomic(&phase2_dir(root).join("understanding.json"), &understanding)?;
    }
    let transaction = connection.transaction().map_err(sqlite_error)?;
    if current_generation_id(&transaction).as_deref() != Some(inputs.generation_id.as_str()) {
        return Ok(
            json!({"state": "superseded", "generationId": inputs.generation_id,
            "phase2Complete": complete}),
        );
    }
    clear_domains(&transaction, complete)?;
    write_completion_state(&transaction, complete, &inputs.generation_id, &plan)?;
    transaction.commit().map_err(sqlite_error)?;
    let (verify, synthesize) = plan_counts(&plan);
    Ok(json!({
        "state": if complete { "complete" } else { "doc_current_phase2_pending" },
        "generationId": inputs.generation_id, "phase2Complete": complete,
        "verify": verify, "synthesize": synthesize,
    }))
}

fn clear_domains(connection: &Connection, clear_semantic: bool) -> Result<(), BlueprintError> {
    let stored: String = connection
        .query_row(
            "SELECT value FROM watch_state WHERE key = 'domains_pending'",
            [],
            |row| row.get(0),
        )
        .unwrap_or_default();
    let mut domains = PendingDomains::from_stored(&stored);
    domains.clear("doc");
    if clear_semantic {
        domains.clear("semantic");
    }
    match domains.to_stored() {
        Some(value) => set_state(connection, "domains_pending", &value),
        None => connection
            .execute("DELETE FROM watch_state WHERE key = 'domains_pending'", [])
            .map(|_| ())
            .map_err(sqlite_error),
    }
}

fn write_completion_state(
    connection: &Connection,
    complete: bool,
    generation_id: &str,
    plan: &Value,
) -> Result<(), BlueprintError> {
    let (verify, synthesize) = plan_counts(plan);
    set_state(
        connection,
        "phase2_completion_state",
        if complete {
            "reused"
        } else {
            "pending_judgment"
        },
    )?;
    set_state(connection, "phase2_completion_generation", generation_id)?;
    set_state(connection, "phase2_pending_verdicts", &verify.to_string())?;
    set_state(
        connection,
        "phase2_pending_dimensions",
        &synthesize.to_string(),
    )
}

fn phase2_plan(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let inputs = load_inputs(db_path)?;
    let supplied = supplied_artifacts(request, root);
    let plan = plan_for(&inputs, &supplied);
    let write = request.input.get("write").and_then(Value::as_bool) != Some(false);
    let plan_path = phase2_dir(root).join("phase2-plan.json");
    if write {
        write_json_atomic(&plan_path, &plan)?;
    }
    let completion = if request
        .input
        .get("completePending")
        .and_then(Value::as_bool)
        == Some(true)
    {
        Some(complete_pending_doc_domain(root, db_path)?)
    } else {
        None
    };
    let complete = plan["complete"].as_bool().unwrap_or(false);
    let (verify, synthesize) = plan_counts(&plan);
    let mut out = match plan {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    out.insert("operation".into(), json!(request.method.as_str()));
    out.insert(
        "state".into(),
        json!(if complete { "reusable" } else { "pending" }),
    );
    out.insert(
        "counts".into(),
        json!({"verify": verify, "synthesize": synthesize,
        "eligibleClaims": eligible_claims(&inputs.claims).len(), "claims": inputs.claims.len()}),
    );
    out.insert(
        "planPath".into(),
        if write {
            json!(plan_path.to_string_lossy())
        } else {
            Value::Null
        },
    );
    if let Some(completion) = completion {
        out.insert("completion".into(), completion);
    }
    Ok(Value::Object(out))
}

fn phase2_seal(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let inputs = load_inputs(db_path)?;
    let supplied = supplied_artifacts(request, root);
    let (verdicts, understanding) = seal_phase2_artifacts(
        Some(&inputs.generation_id),
        &inputs.hashes,
        &inputs.claims,
        supplied.verdicts.as_ref(),
        supplied.understanding.as_ref(),
    )?;
    let dir = phase2_dir(root);
    write_json_atomic(&dir.join("verdicts.json"), &verdicts)?;
    write_json_atomic(&dir.join("understanding.json"), &understanding)?;
    let plan = build_incremental_plan(
        Some(&inputs.generation_id),
        &inputs.hashes,
        &inputs.claims,
        Some(&verdicts),
        Some(&understanding),
    );
    write_json_atomic(&dir.join("phase2-plan.json"), &plan)?;
    let complete = plan["complete"].as_bool().unwrap_or(false);
    if complete {
        let mut connection = crate::engine_support::open_store(db_path)?;
        let transaction = connection.transaction().map_err(sqlite_error)?;
        clear_domains(&transaction, true)?;
        write_completion_state(&transaction, true, &inputs.generation_id, &plan)?;
        transaction.commit().map_err(sqlite_error)?;
    }
    Ok(json!({
        "schemaVersion": 1,
        "operation": request.method.as_str(),
        "state": if complete { "sealed" } else { "incomplete" },
        "sourceGenerationId": inputs.generation_id,
        "verdicts": verdicts["verdicts"].as_array().map_or(0, Vec::len),
        "dimensions": understanding.pointer("/incremental/dimensions")
            .and_then(Value::as_object).map_or(0, Map::len),
        "complete": complete,
        "docs": "skipped",
    }))
}

fn missing_understanding_fields(understanding: &Value) -> Vec<String> {
    let mut missing = Vec::new();
    for (dimension, fields) in UNDERSTANDING_SHAPE {
        match understanding.get(dimension) {
            Some(section @ Value::Object(_)) => {
                for field in fields {
                    if !section.get(*field).is_some_and(Value::is_array) {
                        missing.push(format!("{dimension}.{field}"));
                    }
                }
            }
            _ => missing.push(dimension.to_owned()),
        }
    }
    let non_empty = |pointer: &str| {
        understanding
            .pointer(pointer)
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
    };
    if !non_empty("/architecture/components") {
        missing.push("architecture.components(non-empty)".into());
    }
    if !non_empty("/architecture/dataFlow") {
        missing.push("architecture.dataFlow(non-empty)".into());
    }
    if canonical_json(understanding).contains("\"pending\":true") {
        missing.push("pending stubs".into());
    }
    missing
}

fn phase2_verify(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let inputs = load_inputs(db_path)?;
    let dir = phase2_dir(root);
    let understanding_artifact = match request
        .input
        .get("understanding")
        .filter(|value| !value.is_null())
    {
        Some(value) => Artifact {
            state: "present",
            value: Some(value.clone()),
            error: None,
        },
        None => read_artifact(&dir.join("understanding.json")),
    };
    let verdicts_artifact = match request
        .input
        .get("verdicts")
        .filter(|value| !value.is_null())
    {
        Some(value) => Artifact {
            state: "present",
            value: Some(value.clone()),
            error: None,
        },
        None => read_artifact(&dir.join("verdicts.json")),
    };
    let generation_id = inputs.generation_id.as_str();
    let mut reasons: Vec<Value> = Vec::new();
    let mut complete = understanding_artifact.state == "present";
    let understanding = understanding_artifact.value.as_ref();
    match understanding_artifact.state {
        "missing" => reasons.push(json!({"code": "missing_understanding", "severity": "blocker",
            "message": "Phase 2 understanding is missing; continue with verification and synthesis."})),
        "corrupt" => reasons.push(json!({"code": "corrupt_understanding", "severity": "blocker",
            "message": understanding_artifact.error})),
        _ => {
            if understanding.and_then(|value| value.get("sourceGenerationId")).and_then(Value::as_str)
                != Some(generation_id)
            {
                complete = false;
                reasons.push(json!({"code": "stale_understanding", "severity": "blocker",
                    "message": "understanding was synthesized from a different graph generation; rerun Phase 2."}));
            }
        }
    }
    if complete {
        let fields = missing_understanding_fields(understanding.unwrap_or(&Value::Null));
        if !fields.is_empty() {
            complete = false;
            reasons.push(json!({"code": "incomplete_understanding", "severity": "blocker",
                "fields": fields,
                "message": "Phase 2 synthesis is incomplete; all six dimensions and a real component flow are mandatory."}));
        }
    }
    let envelope = verdicts_artifact
        .value
        .as_ref()
        .filter(|value| value.is_object());
    let verdict_list: Option<Vec<Value>> = match verdicts_artifact.value.as_ref() {
        Some(Value::Array(items)) => Some(items.clone()),
        Some(Value::Object(map)) => map.get("verdicts").and_then(Value::as_array).cloned(),
        _ => None,
    };
    match &verdict_list {
        None => {
            complete = false;
            reasons.push(json!({
                "code": if verdicts_artifact.state == "corrupt" { "corrupt_verdicts" } else { "missing_verdicts" },
                "severity": "blocker",
                "message": "Phase 2 verdicts are missing or invalid; claim verification has not completed."}));
        }
        Some(_) => {
            if envelope
                .and_then(|value| value.get("sourceGenerationId"))
                .and_then(Value::as_str)
                != Some(generation_id)
            {
                complete = false;
                reasons.push(json!({"code": "stale_verdicts", "severity": "blocker",
                    "message": "verdicts are not bound to the current graph generation; rerun claim verification."}));
            }
        }
    }
    let plan = build_incremental_plan(
        Some(generation_id),
        &inputs.hashes,
        &inputs.claims,
        envelope,
        understanding,
    );
    if !plan["complete"].as_bool().unwrap_or(false) {
        complete = false;
        let (verify, synthesize) = plan_counts(&plan);
        reasons.push(json!({"code": "incremental_phase2_pending", "severity": "blocker",
            "verify": verify, "synthesize": synthesize,
            "message": "Phase 2 has evidence-dependent verification or synthesis misses; process the phase2 plan and seal the result."}));
    }
    let divergences: Vec<&Value> = verdict_list
        .iter()
        .flatten()
        .filter(|item| {
            matches!(
                item.get("verdict").and_then(Value::as_str),
                Some("contradicted") | Some("stale")
            )
        })
        .collect();
    let mut phase4 = "not_required";
    if !divergences.is_empty() {
        let reconcile = read_artifact(&dir.join("reconcile.json"));
        let entries: Vec<Value> = match reconcile.value {
            Some(Value::Array(items)) => items,
            Some(Value::Object(map)) => map
                .get("entries")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let decisions: HashMap<&str, &Value> = entries
            .iter()
            .filter_map(|entry| Some((entry.get("claimId").and_then(Value::as_str)?, entry)))
            .collect();
        let current = divergences.iter().all(|item| {
            let id = item
                .get("claimId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            is_reconciliation_decision_current(item, decisions.get(id).copied())
        });
        phase4 = if current { "complete" } else { "pending" };
        if !current {
            reasons.push(json!({"code": "pending_reconciliation", "severity": "blocker",
                "count": divergences.len(),
                "message": "Phase 4 has unresolved code and document decisions requiring the user's call."}));
        }
    }
    Ok(json!({
        "schemaVersion": 1,
        "operation": request.method.as_str(),
        "state": if complete && phase4 != "pending" { "complete" } else { "incomplete" },
        "generationId": generation_id,
        "phases": {"phase2": if complete { "complete" } else { "incomplete" }, "phase4": phase4},
        "reasons": reasons,
    }))
}

/// Dispatch of the phase-2 operations.
pub fn execute(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    context.check()?;
    match request.method {
        Operation::Phase2Plan => phase2_plan(request, root, db_path),
        Operation::Phase2Verify => phase2_verify(request, root, db_path),
        Operation::Phase2Seal => phase2_seal(request, root, db_path),
        other => Err(BlueprintError::new(
            "unsupported_operation",
            format!("{} is not a phase-2 operation", other.as_str()),
        )),
    }
}
