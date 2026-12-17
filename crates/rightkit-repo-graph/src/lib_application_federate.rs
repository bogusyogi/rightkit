//! Native port of `Operation::Federate`, mirroring `service.mjs`'s
//! `federate` operation and `blueprint/src/lib/federation/index.mjs`'s
//! `routeFederatedQuery`/`composeFederatedSlices`.
//!
//! Cross-repo routing here reuses the existing per-request confinement
//! (`engine::confined_root`, which requires `input.repoRoot` to equal the
//! request's own canonical scope root) by building and fully re-validating
//! one independent `BlueprintRequest`/`RequestContext` pair per repository
//! through `BlueprintApi::dispatch`, rather than composing a second planner.
//! Each repo's slice is confined to its own root exactly as a standalone
//! call to that operation would be.
//!
//! Scoped deviation (recorded in this lane's receipt): legacy's named
//! federation `group` config (`defineFederationGroup`) is not accepted --
//! this lane only accepts `input.repositories`/`input.allowedRepoIds` (the
//! shipped callers confirmed by LIB5's blocker note all pass repositories
//! explicitly, not a named group).
//!
//! Gap 4 (lane STORE2, closed): `contractBridges`/`traces` are now produced
//! by `crate::contract_registry::{build_contract_registry, stitch_contract_traces}`
//! -- the same native port `membrane-federation`'s `lib_federation_index.rs`
//! already calls (`rightkit_repo_graph::contract_registry::stitch_contract_traces`).
//! `membrane-federation` depends on `membrane-blueprint`, so this crate calls
//! `contract_registry` directly rather than through `membrane-federation`
//! (a `membrane-blueprint -> membrane-federation` edge would be circular).
//! Each federated repository's own persisted generation (loaded read-only
//! from that repo's own store, independent of the per-repo query slice
//! result) is converted into a `contract_registry::Generation` and stitched
//! across every repository exactly as `build_contract_registry`/
//! `stitch_contract_traces` already do for the single-crate case.

use crate::api::{BlueprintApi, BlueprintError, BlueprintRequest, CancellationToken, Deadline};
use crate::contract_registry::{self, ContractEdge, ContractNode};
use crate::model::{Operation, MIN_DEADLINE_MS};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

fn contract_node_from_json(node: &Value) -> ContractNode {
    ContractNode {
        id: node
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        labels: node
            .get("labels")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        name: node.get("name").and_then(Value::as_str).map(str::to_owned),
        method: node
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned),
        route_path: node
            .get("routePath")
            .and_then(Value::as_str)
            .map(str::to_owned),
        domain_identity_address: node
            .get("domainIdentity")
            .and_then(|d| d.get("address"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        contract_schema: node.get("contractSchema").cloned().filter(|v| !v.is_null()),
        contract_roles: node
            .get("contractRoles")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .or_else(|| {
                node.get("contractRole")
                    .and_then(Value::as_str)
                    .map(|r| vec![r.to_owned()])
            })
            .unwrap_or_default(),
        portable_id: node
            .get("portableId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        evidence: node.get("evidence").cloned().unwrap_or(json!([])),
    }
}

fn contract_edge_from_json(edge: &Value) -> ContractEdge {
    ContractEdge {
        kind: edge
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        source: edge
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        target: edge
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    }
}

/// Why one repository contributed no contracts to the stitched projection.
enum ContractSource {
    NoGeneration,
    TooLarge { rows: u64, limit: u64 },
    Busy { held: usize },
    Unreadable(String),
}

/// Load one repo's own persisted generation, read-only, and convert it into
/// a `contract_registry::ContractRegistry`. Every reason a repository gives no
/// registry is returned, so the caller names what it left out instead of
/// dropping it silently.
fn contract_registry_for_repo(
    repo_root: &str,
    repo_id: &str,
) -> Result<contract_registry::ContractRegistry, ContractSource> {
    let db_path = crate::security::canonical_root(Path::new(repo_root))
        .ok()
        .map(|root| crate::graph_dir::graph_db_path(&root))
        .ok_or(ContractSource::NoGeneration)?;
    if !db_path.exists() {
        return Err(ContractSource::NoGeneration);
    }
    let connection = crate::store::open_store_read_only(&db_path)
        .map_err(|error| ContractSource::Unreadable(error.to_string()))?;
    let generation = crate::memory::load_held(
        crate::memory::OVER_BUDGET_COPY_WAIT,
        |held| ContractSource::Busy { held },
        || {
            crate::store::load_generation(&connection).map_err(|error| match error {
                crate::store::StoreError::GenerationTooLarge { rows, limit } => {
                    ContractSource::TooLarge { rows, limit }
                }
                other => ContractSource::Unreadable(other.to_string()),
            })
        },
    )?
    .ok_or(ContractSource::NoGeneration)?;
    let contract_generation = contract_registry::Generation {
        generation_id: generation.generation_id().map(str::to_owned),
        nodes: generation
            .nodes
            .iter()
            .map(contract_node_from_json)
            .collect(),
        edges: generation
            .edges
            .iter()
            .map(contract_edge_from_json)
            .collect(),
    };
    Ok(contract_registry::build_contract_registry(
        &contract_generation,
        Some(repo_id),
    ))
}

fn bridge_to_json(bridge: &contract_registry::Bridge) -> Value {
    json!({
        "id": bridge.id,
        "contractKey": bridge.contract_key,
        "kind": bridge.kind,
        "address": bridge.address,
        "consumer": { "repoId": bridge.consumer_repo_id, "nodeId": bridge.consumer_node_id, "generationId": bridge.consumer_generation_id },
        "provider": { "repoId": bridge.provider_repo_id, "nodeId": bridge.provider_node_id, "generationId": bridge.provider_generation_id },
        "evidence": bridge.evidence,
    })
}

fn trace_to_json(trace: &contract_registry::Trace) -> Value {
    json!({
        "id": trace.id,
        "contractKey": trace.contract_key,
        "steps": trace.steps.iter().map(|s| json!({"repoId": s.repo_id, "nodeId": s.node_id, "role": s.role, "generationId": s.generation_id})).collect::<Vec<_>>(),
        "evidence": trace.evidence,
    })
}

/// Ids of the nodes one repository's slice reached, across its results.
fn slice_node_ids(slice: &Value) -> BTreeSet<String> {
    slice
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|result| result.get("nodes").and_then(Value::as_array))
        .flatten()
        .filter_map(|node| node.get("id").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

const ALLOWED_OPERATIONS: [&str; 4] = ["search", "recall", "impact", "architecture"];

fn fail(code: &'static str, message: impl Into<String>) -> BlueprintError {
    BlueprintError::new(code, message.into())
}

struct RepoSpec {
    repo_id: String,
    repo_root: String,
    generation: Option<String>,
}

/// Share of the remaining request time given to the per-repository queries; the rest is kept for
/// stitching contracts across the repositories' own stored generations.
const QUERY_SHARE_PERCENT: u64 = 75;
/// Least time left for loading one more repository's generation when stitching contracts.
const STITCH_MIN_REMAINING_MS: u64 = 250;

/// Route one query across the named repositories, each with the request's own deadline.
pub fn execute_federate(
    request: &BlueprintRequest,
    cancellation: &CancellationToken,
) -> Result<Value, BlueprintError> {
    execute_federate_within(request, cancellation, None)
}

/// Route one query across the named repositories inside the request's overall `deadline`. Each
/// repository is given an equal share of the time left (so sixteen whole-graph loads cannot run
/// one after another past the request deadline and discard every answer); a repository that finds
/// no share left, and a contract stitch that finds no time left, are recorded as omissions and
/// the slices that were answered are returned.
pub fn execute_federate_within(
    request: &BlueprintRequest,
    cancellation: &CancellationToken,
    deadline: Option<Deadline>,
) -> Result<Value, BlueprintError> {
    let repositories_value = request
        .input
        .get("repositories")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if repositories_value.is_empty() || repositories_value.len() > 16 {
        return Err(fail(
            "federation_bounds_invalid",
            "federation requires 1 to 16 explicit repositories",
        ));
    }
    let mut repositories = Vec::with_capacity(repositories_value.len());
    let mut seen_ids = BTreeSet::new();
    for entry in &repositories_value {
        let repo_id = entry
            .get("repoId")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                fail(
                    "repository_duplicate",
                    "each federated repository needs one unique repoId",
                )
            })?
            .to_owned();
        if !seen_ids.insert(repo_id.clone()) {
            return Err(fail(
                "repository_duplicate",
                "each federated repository needs one unique repoId",
            ));
        }
        let repo_root = entry
            .get("repoRoot")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                fail(
                    "repository_duplicate",
                    "each federated repository needs a repoRoot",
                )
            })?
            .to_owned();
        let generation = entry
            .get("generation")
            .and_then(Value::as_str)
            .map(str::to_owned);
        repositories.push(RepoSpec {
            repo_id,
            repo_root,
            generation,
        });
    }

    let allowed: BTreeSet<String> = match request
        .input
        .get("allowedRepoIds")
        .and_then(Value::as_array)
    {
        Some(values) => values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        None => repositories.iter().map(|r| r.repo_id.clone()).collect(),
    };
    for repo in &repositories {
        if !allowed.contains(&repo.repo_id) {
            return Err(fail(
                "repository_not_allowed",
                format!(
                    "repo {} is outside the explicit federation allowlist",
                    repo.repo_id
                ),
            ));
        }
    }

    let operation_name = request
        .input
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("recall");
    if !ALLOWED_OPERATIONS.contains(&operation_name) {
        return Err(fail(
            "federation_operation_invalid",
            format!("unsupported federated operation {operation_name}"),
        ));
    }
    let operation = Operation::parse(operation_name).ok_or_else(|| {
        fail(
            "federation_operation_invalid",
            format!("unsupported federated operation {operation_name}"),
        )
    })?;

    let query_input = request
        .input
        .get("query")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let mut slices = Vec::with_capacity(repositories.len());
    let operation_target = crate::engine::native_blueprint_operation();
    let total_repositories = repositories.len() as u64;
    let remaining_ms = |left: Deadline| left.remaining().as_millis() as u64;
    for (index, repo) in repositories.iter().enumerate() {
        let mut child_deadline_ms = request.deadline_ms;
        if let Some(deadline) = deadline {
            let remaining_ms = remaining_ms(deadline);
            let share =
                remaining_ms * QUERY_SHARE_PERCENT / 100 / (total_repositories - index as u64);
            if share < MIN_DEADLINE_MS {
                slices.push(json!({
                    "repoId": repo.repo_id,
                    "repoRoot": repo.repo_root,
                    "generationId": "unavailable",
                    "receiptId": Value::Null,
                    "results": [],
                    "omissions": [{
                        "reason": "repository_skipped_deadline",
                        "repoId": repo.repo_id,
                        "remainingMs": remaining_ms,
                    }],
                    "contracts": [],
                }));
                continue;
            }
            child_deadline_ms = child_deadline_ms.min(share);
        }
        let mut child_input = query_input.clone();
        if let Value::Object(map) = &mut child_input {
            map.insert("repoRoot".into(), json!(repo.repo_root));
            map.insert("repoId".into(), json!(repo.repo_id));
            if let Some(generation) = &repo.generation {
                map.insert("generation".into(), json!(generation));
            }
        }
        let mut child_request = BlueprintRequest::new(
            format!("{}-federate-{}", request.request_id, repo.repo_id),
            operation,
            repo.repo_root.clone(),
        );
        child_request.input = child_input;
        child_request.repo_id = Some(repo.repo_id.clone());
        child_request.generation = repo.generation.clone();
        child_request.deadline_ms = child_deadline_ms;
        let response = operation_target.dispatch(child_request, cancellation.clone());
        let observed_generation = response.generation.clone();
        let response_error = response.error;
        let result = response.result;
        let (generation_id, results, omissions, receipt_id, contracts) = if response.ok {
            let result = result.unwrap_or(Value::Null);
            let generation_id = result
                .get("generationId")
                .cloned()
                .or_else(|| observed_generation.map(Value::String))
                .or_else(|| repo.generation.clone().map(Value::String))
                .unwrap_or_else(|| json!("unavailable"));
            let mut omissions = result
                .get("omissions")
                .cloned()
                .unwrap_or_else(|| json!([]));
            if !omissions.is_array() {
                omissions = json!([{
                    "reason": "malformed_omissions",
                    "repoId": repo.repo_id,
                    "detail": "native Blueprint omissions must be an array",
                }]);
            }
            let results = if result.is_null() {
                json!([])
            } else {
                json!([result.clone()])
            };
            let receipt_id = result
                .get("freshnessReceipt")
                .and_then(|receipt| receipt.get("receiptId"))
                .cloned()
                .or_else(|| result.get("freshnessReceiptId").cloned())
                .unwrap_or(Value::Null);
            let contracts = result
                .get("contracts")
                .cloned()
                .unwrap_or_else(|| json!([]));
            (generation_id, results, omissions, receipt_id, contracts)
        } else {
            let error = response_error.unwrap_or_else(|| {
                fail("blueprint_unavailable", "native Blueprint request failed")
            });
            let generation_id = observed_generation
                .map(Value::String)
                .or_else(|| repo.generation.clone().map(Value::String))
                .unwrap_or_else(|| json!("unavailable"));
            let omissions = json!([{
                "reason": "repository_query_failed",
                "repoId": repo.repo_id,
                "code": error.code,
                "message": error.message,
            }]);
            (generation_id, json!([]), omissions, Value::Null, json!([]))
        };
        slices.push(json!({
            "repoId": repo.repo_id,
            "repoRoot": repo.repo_root,
            "generationId": generation_id,
            "receiptId": receipt_id,
            "results": results,
            "omissions": omissions,
            "contracts": contracts,
        }));
    }

    let repos: Vec<Value> = slices
        .iter()
        .map(|slice| {
            json!({
                "repoId": slice["repoId"],
                "repoRoot": slice["repoRoot"],
                "generationId": slice["generationId"],
            })
        })
        .collect();

    // Gap 4 (lane STORE2): stitch contract bridges/traces across each
    // repository's own persisted generation, exactly as
    // `contract_registry::stitch_contract_traces` already does for the
    // single-repo case.
    let mut federation_omissions: Vec<Value> = Vec::new();
    let mut registries = Vec::with_capacity(repositories.len());
    for repo in &repositories {
        if deadline.is_some_and(|left| remaining_ms(left) < STITCH_MIN_REMAINING_MS) {
            federation_omissions.push(json!({
                "reason": "contract_stitching_skipped_deadline",
                "repoId": repo.repo_id,
                "detail": "no time left to load this repository's generation for contract stitching",
            }));
            continue;
        }
        match contract_registry_for_repo(&repo.repo_root, &repo.repo_id) {
            Ok(registry) => registries.push(registry),
            Err(ContractSource::NoGeneration) => federation_omissions.push(json!({
                "reason": "repository_generation_unavailable",
                "repoId": repo.repo_id,
                "detail": "no persisted Blueprint generation to source contracts from",
            })),
            Err(ContractSource::TooLarge { rows, limit }) => federation_omissions.push(json!({
                "reason": "repository_generation_too_large",
                "repoId": repo.repo_id,
                "rows": rows,
                "limitRows": limit,
                "detail": "the repository's contracts are left out of the stitched projection: its stored generation is above the whole-graph read limit",
            })),
            Err(ContractSource::Busy { held }) => federation_omissions.push(json!({
                "reason": "repository_generation_busy",
                "repoId": repo.repo_id,
                "heldGenerations": held,
                "detail": "the repository's contracts are left out of the stitched projection: another over-budget generation was still in use",
            })),
            Err(ContractSource::Unreadable(detail)) => federation_omissions.push(json!({
                "reason": "repository_generation_unreadable",
                "repoId": repo.repo_id,
                "detail": detail,
            })),
        }
    }
    let stitching = contract_registry::stitch_contract_traces(&registries);

    let mut cross_repo_impact: Vec<Value> = Vec::new();
    if operation == Operation::Impact {
        for bridge in &stitching.bridges {
            let (Some(provider_repo), Some(consumer_repo)) = (
                bridge.provider_repo_id.as_deref(),
                bridge.consumer_repo_id.as_deref(),
            ) else {
                continue;
            };
            let reached = slices
                .iter()
                .find(|slice| slice["repoId"].as_str() == Some(provider_repo))
                .map(slice_node_ids)
                .unwrap_or_default();
            if !reached.contains(&bridge.provider_node_id) {
                continue;
            }
            let Some(consumer) = repositories
                .iter()
                .find(|repo| repo.repo_id == consumer_repo)
            else {
                continue;
            };
            if deadline.is_some_and(|left| remaining_ms(left) < STITCH_MIN_REMAINING_MS) {
                federation_omissions.push(json!({
                    "reason": "cross_repo_impact_skipped_deadline",
                    "repoId": consumer.repo_id,
                    "bridgeId": bridge.id,
                }));
                continue;
            }
            let mut input = query_input.clone();
            if let Value::Object(map) = &mut input {
                map.insert("seed".into(), json!(bridge.consumer_node_id));
                map.insert("target".into(), json!(bridge.consumer_node_id));
                map.insert("repoRoot".into(), json!(consumer.repo_root));
                map.insert("repoId".into(), json!(consumer.repo_id));
            }
            let mut child = BlueprintRequest::new(
                format!("{}-federate-impact-{}", request.request_id, bridge.id),
                Operation::Impact,
                consumer.repo_root.clone(),
            );
            child.input = input;
            child.repo_id = Some(consumer.repo_id.clone());
            child.generation = consumer.generation.clone();
            child.deadline_ms = request.deadline_ms;
            let response = operation_target.dispatch(child, cancellation.clone());
            let entry = if response.ok {
                let result = response.result.unwrap_or(Value::Null);
                let mut files: Vec<String> = result
                    .get("nodes")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|node| node.get("kind").and_then(Value::as_str) == Some("file"))
                    .filter_map(|node| node.get("path").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect();
                files.sort();
                files.dedup();
                json!({
                    "bridgeId": bridge.id,
                    "contractKind": bridge.kind,
                    "address": bridge.address,
                    "providerRepoId": provider_repo,
                    "providerNodeId": bridge.provider_node_id,
                    "consumerRepoId": consumer_repo,
                    "consumerNodeId": bridge.consumer_node_id,
                    "consumerFiles": files,
                    "omissions": result.get("omissions").cloned().unwrap_or_else(|| json!([])),
                })
            } else {
                let error = response.error.unwrap_or_else(|| {
                    fail("blueprint_unavailable", "native Blueprint request failed")
                });
                json!({
                    "bridgeId": bridge.id,
                    "contractKind": bridge.kind,
                    "address": bridge.address,
                    "providerRepoId": provider_repo,
                    "consumerRepoId": consumer_repo,
                    "consumerFiles": [],
                    "omissions": [{
                        "reason": "repository_query_failed",
                        "repoId": consumer_repo,
                        "code": error.code,
                        "message": error.message,
                    }],
                })
            };
            cross_repo_impact.push(entry);
        }
    }

    let bridges_json: Vec<Value> = stitching.bridges.iter().map(bridge_to_json).collect();
    let traces_json: Vec<Value> = stitching.traces.iter().map(trace_to_json).collect();
    let budget = crate::api::Bounds::default()
        .for_request(request)
        .max_response_bytes
        .saturating_sub(1536);
    let measure = |value: &Value| serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len());
    let stripped: Vec<Value> = slices
        .iter()
        .map(|slice| {
            let mut slice = slice.clone();
            slice["results"] = json!([]);
            slice
        })
        .collect();
    let fixed = measure(&json!({
        "repos": repos,
        "slices": stripped,
        "contractBridges": bridges_json,
        "traces": traces_json,
        "crossRepoImpact": cross_repo_impact,
        "omissions": federation_omissions,
    })) + 512;
    let per_result = (budget.saturating_sub(fixed) / (2 * slices.len().max(1))).max(512);
    for slice in slices.iter_mut() {
        if let Some(results) = slice["results"].as_array_mut() {
            for result in results {
                crate::query::fit_to_byte_ceiling(result, per_result, request);
            }
        }
    }

    let mut answer = json!({
        "schemaVersion": 1,
        "kind": "federated",
        "groupName": Value::Null,
        "repos": repos,
        "plannerAuthority": "external",
        "selection": "unranked_repository_slices",
        "slices": slices,
        "results": slices.iter().map(|slice| json!({"repoId": slice["repoId"], "generationId": slice["generationId"], "results": slice["results"]})).collect::<Vec<_>>(),
        "contractBridges": bridges_json,
        "traces": traces_json,
        "crossRepoImpact": cross_repo_impact,
        "omissions": federation_omissions,
    });
    for field in ["results", "slices"] {
        if measure(&answer) + 256 <= budget {
            break;
        }
        let count = answer[field].as_array().map_or(0, Vec::len);
        for index in 0..count {
            let cut = answer[field][index]["results"]
                .as_array()
                .map_or(0, Vec::len);
            if cut == 0 {
                continue;
            }
            answer[field][index]["results"] = json!([]);
            if let Some(omissions) = answer["omissions"].as_array_mut() {
                omissions.push(json!({
                    "reason": "byte_ceiling",
                    "field": format!("{field}.{index}.results"),
                    "count": cut,
                }));
            }
        }
    }
    Ok(answer)
}
