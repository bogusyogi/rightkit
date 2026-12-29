//! Bounded responses, status, doctor, repair and freshness receipts.
use super::*;

// Detailed omissions remain in the durable generation. Project only as many
// as fit on wire, accounting for the actual response envelope & UTF-8 bytes.
//
// When no receipt listing is left to shrink and the response is still over the byte ceiling,
// it is trimmed the way `query::fit_any_result` trims other operations (largest collections
// halved, each cut recorded as a `byte_ceiling` omission with its count), then the remaining
// free-form receipt fields are cut; the response carries `truncated: true` and `byteCeiling`.
// The answer is never refused for size alone (#601); the limit values are unchanged.
/// A status answer is never refused for its size (#601): when trimming its receipts cannot bring it
/// inside the bound, it is reduced to the fields a caller decides on, marked `truncated`.
pub(super) fn bounded_status_response(
    request: &BlueprintRequest,
    value: Value,
) -> Result<Value, BlueprintError> {
    const ESSENTIAL: [&str; 14] = [
        "schemaVersion",
        "operation",
        "state",
        "fresh",
        "indexedRevision",
        "currentHead",
        "generationId",
        "sourceHash",
        "repoRoot",
        "storePath",
        "complete",
        "refreshCommand",
        "storeModifiedAtMs",
        "storeAgeSecs",
    ];
    let essentials: serde_json::Map<String, Value> = ESSENTIAL
        .iter()
        .filter_map(|field| {
            value
                .get(*field)
                .map(|node| ((*field).to_owned(), node.clone()))
        })
        .collect();
    match bounded_generation_response(request, value) {
        Err(error) if error.code == "blueprint_oversized" => {
            let mut reduced = Value::Object(essentials);
            reduced["truncated"] = json!(true);
            reduced["omissions"] = json!([{
                "reason": "response_projection",
                "field": "status_receipts",
                "count": 1,
            }]);
            Ok(reduced)
        }
        other => other,
    }
}

pub(super) fn bounded_generation_response(
    request: &BlueprintRequest,
    mut value: Value,
) -> Result<Value, BlueprintError> {
    let count = value["truncationReasons"].as_array().map_or(0, Vec::len);
    value["truncationReasonCount"] = json!(count);
    value["truncationReasonsOmitted"] = json!(0);
    // Receipt listings are not data channels. A large enrolled repository can invalidate thousands
    // of paths in one refresh, and the freshness receipt of `status` carries every changed path
    // (`freshnessReceipt.staleSources.paths`, #601). Without projection the listing alone overflows
    // the response bound and the answer is refused. Record authoritative counts up front so each
    // listing can shrink without losing the truth.
    const RECEIPT_LISTS: [&str; 4] = [
        "invalidatedPaths",
        "changedPaths",
        "pendingChanges",
        "freshnessReceipt.staleSources.paths",
    ];
    for field in RECEIPT_LISTS {
        if let Some(length) = receipt_list(&value, field).map(Vec::len) {
            set_receipt_counter(&mut value, field, "Count", json!(length));
            set_receipt_counter(&mut value, field, "Omitted", json!(0));
        }
    }
    // `omissions` is keyed by field: each shrink rewrites that field's single
    // entry with its cumulative count. Appending per iteration left several
    // cumulative entries for a re-shrunk field (double-counting on sum), and
    // the truncationReasons branch previously overwrote the array entirely,
    // dropping receipt-field omissions recorded in earlier iterations.
    fn record_omission(value: &mut Value, field: &str, omitted: u64) {
        let mut omissions = value
            .get("omissions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        omissions.retain(|entry| entry.get("field").and_then(Value::as_str) != Some(field));
        if omitted > 0 {
            omissions
                .push(json!({"reason": "response_projection", "field": field, "count": omitted}));
        }
        value["omissions"] = json!(omissions);
    }
    loop {
        let response = crate::api::BlueprintResponse::success(
            request.request_id.clone(),
            request.generation.clone(),
            value.clone(),
        );
        match response.validate(crate::api::Bounds::default()) {
            Ok(()) => return Ok(value),
            Err(error) => {
                if let Some(reasons) = value["truncationReasons"].as_array_mut() {
                    if reasons.pop().is_some() {
                        let omitted = count - reasons.len();
                        value["truncationReasonsOmitted"] = json!(omitted);
                        record_omission(&mut value, "truncationReasons", omitted as u64);
                        continue;
                    }
                }
                // Shrink the largest receipt listing geometrically so the
                // loop re-validates O(log n) times rather than once per path.
                let largest = RECEIPT_LISTS
                    .iter()
                    .filter_map(|field| {
                        receipt_list(&value, field).map(|list| (*field, list.len()))
                    })
                    .filter(|(_, length)| *length > 0)
                    .max_by_key(|(_, length)| *length)
                    .map(|(field, _)| field);
                let Some(field) = largest else {
                    if error.code != "blueprint_oversized" {
                        return Err(error);
                    }
                    return trim_to_byte_ceiling(request, value, error);
                };
                let kept = {
                    let list = receipt_list_mut(&mut value, field)
                        .expect("largest receipt field is an array");
                    list.truncate(list.len() / 2);
                    list.len()
                };
                let total = receipt_counter(&value, field, "Count")
                    .and_then(Value::as_u64)
                    .unwrap_or(kept as u64);
                let omitted = total.saturating_sub(kept as u64);
                set_receipt_counter(&mut value, field, "Omitted", json!(omitted));
                record_omission(&mut value, field, omitted);
            }
        }
    }
}

/// Records `omitted` more cut items for `field` in the response's `omissions` receipt, in the
/// single cumulative `byte_ceiling` entry per field that `query::fit_any_result` keeps.
pub(super) fn add_byte_ceiling_omission(value: &mut Value, field: &str, omitted: u64) {
    if !value.get("omissions").is_some_and(Value::is_array) {
        value["omissions"] = json!([]);
    }
    let Some(omissions) = value["omissions"].as_array_mut() else {
        return;
    };
    if let Some(existing) = omissions
        .iter_mut()
        .find(|entry| entry["reason"] == "byte_ceiling" && entry["field"] == field)
    {
        existing["count"] = json!(existing["count"].as_u64().unwrap_or(0) + omitted);
    } else {
        omissions.push(json!({"reason": "byte_ceiling", "field": field, "count": omitted}));
    }
}

/// A response that is over the byte ceiling with no receipt listing left to shrink. Marks it
/// truncated, halves its largest collections (`query::fit_to_byte_ceiling`), then cuts the
/// free-form receipt fields (`sourceObservation`, `freshnessReceipt`, `detail`), largest first:
/// a long string is halved, anything else is dropped to `null`. Every cut is recorded in
/// `omissions` (`byte_ceiling`, field, count; a string's count is its removed characters). Only
/// if the response still cannot fit does it return `error`, the size failure that sent it here.
pub(super) fn trim_to_byte_ceiling(
    request: &BlueprintRequest,
    mut value: Value,
    error: BlueprintError,
) -> Result<Value, BlueprintError> {
    let bounds = crate::api::Bounds::default();
    let fits = |candidate: &Value| {
        crate::api::BlueprintResponse::success(
            request.request_id.clone(),
            request.generation.clone(),
            candidate.clone(),
        )
        .validate(bounds)
        .is_ok()
    };
    value["truncated"] = json!(true);
    value["byteCeiling"] = json!(bounds.max_response_bytes);
    query::fit_to_byte_ceiling(&mut value, bounds.max_response_bytes, request);
    for _ in 0..64 {
        if fits(&value) {
            return Ok(value);
        }
        let Some(field) = ["sourceObservation", "freshnessReceipt", "detail"]
            .into_iter()
            .filter_map(|field| {
                value.get(field).filter(|node| !node.is_null()).map(|node| {
                    (
                        field,
                        serde_json::to_vec(node).map_or(0, |bytes| bytes.len()),
                    )
                })
            })
            .max_by_key(|(_, size)| *size)
            .map(|(field, _)| field)
        else {
            break;
        };
        let node = value[field].take();
        let (replacement, omitted) = match node {
            Value::String(text) if text.len() > 256 => {
                let mut keep = text.len() / 2;
                while !text.is_char_boundary(keep) {
                    keep -= 1;
                }
                let removed = text[keep..].chars().count();
                (Value::String(text[..keep].to_string()), removed)
            }
            Value::String(text) => (Value::Null, text.chars().count()),
            Value::Object(map) => (Value::Null, map.len()),
            Value::Array(list) => (Value::Null, list.len()),
            other => (other, 0),
        };
        value[field] = replacement;
        if omitted == 0 {
            break;
        }
        add_byte_ceiling_omission(&mut value, field, omitted as u64);
    }
    if fits(&value) {
        Ok(value)
    } else {
        Err(error)
    }
}

/// A receipt listing at a dotted path below the response root, such as
/// `freshnessReceipt.staleSources.paths`.
pub(super) fn receipt_list<'a>(value: &'a Value, field: &str) -> Option<&'a Vec<Value>> {
    field
        .split('.')
        .try_fold(value, |node, part| node.get(part))
        .and_then(Value::as_array)
}

pub(super) fn receipt_list_mut<'a>(
    value: &'a mut Value,
    field: &str,
) -> Option<&'a mut Vec<Value>> {
    field
        .split('.')
        .try_fold(value, |node, part| node.get_mut(part))
        .and_then(Value::as_array_mut)
}

/// Counter sitting beside a receipt listing: `<leaf><suffix>` in the listing's parent object,
/// so `invalidatedPaths` keeps `invalidatedPathsCount` at the root and `paths` gets `pathsCount`
/// beside it in `staleSources`.
pub(super) fn receipt_counter<'a>(
    value: &'a Value,
    field: &str,
    suffix: &str,
) -> Option<&'a Value> {
    let (parent, leaf) = field.rsplit_once('.').unwrap_or(("", field));
    let parent_value = if parent.is_empty() {
        value
    } else {
        parent
            .split('.')
            .try_fold(value, |node, part| node.get(part))?
    };
    parent_value.get(format!("{leaf}{suffix}"))
}

pub(super) fn set_receipt_counter(value: &mut Value, field: &str, suffix: &str, counter: Value) {
    let (parent, leaf) = field.rsplit_once('.').unwrap_or(("", field));
    let target = if parent.is_empty() {
        Some(value)
    } else {
        parent
            .split('.')
            .try_fold(value, |node, part| node.get_mut(part))
    };
    if let Some(target) = target {
        target[format!("{leaf}{suffix}")] = counter;
    }
}

pub(super) fn status(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    context.check()?;
    // Before the build's seed is committed no generation is readable: the store is absent, a
    // file without schema, a readable schema without rows, or a partly written envelope. A live
    // construction holder proves a build in flight through every one of those windows, so each
    // answers `building` without invented metadata; with no live holder each answers as before.
    if !db_path.exists() {
        return Ok(status_before_seed(request, root, db_path, "missing", None));
    }
    // Status is admission metadata, not a graph query. Reading every node,
    // edge, and file row made Pull freshness proportional to repository size.
    let connection = match store::open_store_read_only(db_path).map_err(store_error) {
        Ok(connection) => connection,
        Err(error) if error.code == "blueprint_store_corrupt" => {
            return Ok(status_before_seed(
                request,
                root,
                db_path,
                "corrupt",
                Some(error.message),
            ));
        }
        Err(error) => return Err(error),
    };
    let envelope = match store::read_generation_envelope(&connection).map_err(store_error) {
        Ok(Some(envelope)) => envelope,
        Ok(None) => return Ok(status_before_seed(request, root, db_path, "missing", None)),
        Err(error) if error.code == "blueprint_store_corrupt" => {
            return Ok(status_before_seed(
                request,
                root,
                db_path,
                "corrupt",
                Some(error.message),
            ));
        }
        Err(error) => return Err(error),
    };
    let (generation, source_observation) = match graph_metadata_from_envelope(envelope) {
        Ok(value) => value,
        Err(error) if error.code == "blueprint_store_corrupt" => {
            return Ok(status_before_seed(
                request,
                root,
                db_path,
                "corrupt",
                Some(error.message),
            ));
        }
        Err(error) => return Err(error),
    };
    // `liveObservation:false` keeps the read strictly on the sealed
    // generation basis — used by resident callers that hold their own
    // watcher/maintenance observation and must not pay a live fingerprint.
    // Default stays a staged live observation bounded by this request's
    // remaining deadline rather than a mandatory whole-worktree scan.
    let observation = if request
        .input
        .get("liveObservation")
        .and_then(Value::as_bool)
        == Some(false)
    {
        FreshnessObservation::Sealed
    } else {
        // Status answers from the envelope and the receipt. Its live observation is capped well
        // inside any request deadline, so a slow worktree or a running build never turns the
        // answer into `deadline_exceeded` (bogusyogi/rightkit#2017): evidence that does not
        // arrive in time is reported as `unknown` with `observationIncomplete`, never guessed.
        let caller_budget = request
            .input
            .get("observationBudgetMs")
            .and_then(Value::as_u64)
            .map(Duration::from_millis)
            .unwrap_or(STATUS_LIVE_OBSERVATION_BUDGET);
        FreshnessObservation::LiveBounded(
            context
                .deadline
                .remaining()
                .min(STATUS_LIVE_OBSERVATION_BUDGET)
                .min(caller_budget),
        )
    };
    let freshness = generation_freshness_receipt(
        root,
        &generation.generation_id,
        source_observation.as_ref(),
        None,
        observation,
    );
    // A batched build in flight is answered from its seed at once, never waited for
    // (bogusyogi/rightkit#2017): `building` while its builder holds the lease, and `missing` once
    // the builder is gone and the seed waits to be built again.
    let building = is_build_seed(source_observation.as_ref());
    if building && live_construction_holder(db_path)?.is_none() {
        return Ok(status_value(
            StatusTarget {
                request,
                root,
                db_path,
            },
            "missing",
            None,
            None,
            None,
            None,
        ));
    }
    let state = match freshness.get("freshness").and_then(Value::as_str) {
        _ if building => "building",
        Some("fresh") => "fresh",
        Some("changed_since_generation") => "stale",
        Some("unknown") => "unknown",
        _ => "unavailable",
    };
    Ok(status_value(
        StatusTarget {
            request,
            root,
            db_path,
        },
        state,
        Some(&generation),
        source_observation.as_ref(),
        None,
        Some(freshness),
    ))
}

/// The status of a store with no readable generation: `building` while a live construction holder
/// owns the lease, otherwise `state` (`missing` or `corrupt`) with its `detail`. Nothing but the
/// state is reported for a build that has not sealed its seed. A lease that cannot be read never
/// delays or fails the answer; it is treated as no live holder.
pub(super) fn status_before_seed(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
    state: &str,
    detail: Option<String>,
) -> Value {
    let building = matches!(live_construction_holder(db_path), Ok(Some(_)));
    if building {
        status_value(
            StatusTarget {
                request,
                root,
                db_path,
            },
            "building",
            None,
            None,
            None,
            None,
        )
    } else {
        status_value(
            StatusTarget {
                request,
                root,
                db_path,
            },
            state,
            None,
            None,
            detail,
            None,
        )
    }
}

pub(super) fn graph_metadata_from_envelope(
    envelope: store::GenerationEnvelope,
) -> Result<(GraphGeneration, Option<Value>), BlueprintError> {
    let manifest = envelope.manifest.as_ref().ok_or_else(|| {
        BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted generation manifest is missing",
        )
    })?;
    let generation_id = manifest
        .get("generationId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_corrupt",
                "persisted generation identity is missing",
            )
        })?
        .to_owned();
    let provider = envelope
        .provider
        .as_ref()
        .and_then(|value| value.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("native-rust")
        .to_owned();
    let provider_version = envelope
        .provider
        .as_ref()
        .and_then(|value| value.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("native-rust-1")
        .to_owned();
    let source_observation = envelope.source_observation.clone();
    Ok((
        GraphGeneration {
            schema_version: envelope
                .schema_version
                .unwrap_or(graph::GRAPH_SCHEMA_VERSION),
            provider,
            provider_version,
            generation_id,
            source_hash: manifest
                .get("sourceHash")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            repo_root: envelope
                .repo_root
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            complete: manifest
                .get("complete")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            nodes: Vec::new(),
            edges: Vec::new(),
            files: Vec::new(),
            truncation_reasons: manifest
                .get("truncationReasons")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            scope_skips: crate::analysis_scope::ScopeSkips::default(),
        },
        source_observation,
    ))
}

/// The request a status answers and the store it reads.
pub(super) struct StatusTarget<'a> {
    pub(super) request: &'a BlueprintRequest,
    pub(super) root: &'a Path,
    pub(super) db_path: &'a Path,
}

pub(super) fn status_value(
    target: StatusTarget<'_>,
    state: &str,
    generation: Option<&GraphGeneration>,
    source_observation: Option<&Value>,
    detail: Option<String>,
    freshness: Option<Value>,
) -> Value {
    let StatusTarget {
        request,
        root,
        db_path,
    } = target;
    // The indexed revision and the current HEAD, read from the receipt (never from rows), so a
    // caller can say what the graph was built from and what the repository is at now.
    let indexed_revision = freshness
        .as_ref()
        .and_then(|receipt| receipt.pointer("/generation/indexed_revision"))
        .cloned()
        .unwrap_or(Value::Null);
    let current_head = freshness
        .as_ref()
        .and_then(|receipt| receipt.pointer("/current/vcs_revision"))
        .cloned()
        .unwrap_or(Value::Null);
    json!({
        "schemaVersion": 1,
        "operation": request.method.as_str(),
        "state": state,
        "fresh": state == "fresh",
        "indexedRevision": indexed_revision,
        "currentHead": current_head,
        "generationId": generation.map(|g| g.generation_id.clone()),
        "sourceHash": generation.map(|g| g.source_hash.clone()),
        "repoRoot": root.to_string_lossy(),
        "storePath": db_path.to_string_lossy(),
        "detail": detail,
        "complete": generation.map(|g| g.complete),
        "truncationReasons": generation.map(|g| g.truncation_reasons.clone()).unwrap_or_default(),
        "sourceObservation": source_observation.cloned(),
        "freshnessReceipt": freshness,
        // What brings the graph current, so a stale answer says how to fix it (#601).
        "refreshCommand": match state {
            "fresh" | "building" => Value::Null,
            "missing" | "corrupt" => json!("pulse blueprint build"),
            _ => json!("pulse blueprint refresh"),
        },
        // Last write to the graph store (the database and its WAL), the closest wall-clock
        // evidence of the last build or refresh: the store records no build time of its own.
        // Null when the store is absent or its time unreadable; never guessed (#555).
        "storeModifiedAtMs": store_modified_ms(db_path),
        "storeAgeSecs": store_modified_ms(db_path).map(|modified| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_millis())
                .unwrap_or(0);
            (now.saturating_sub(modified) / 1000) as u64
        }),
        // The newest attempt of the large-delta refresh: how far it got and what it kept.
        "lastRefreshAttempt": crate::refresh_progress::last_attempt(root),
    })
}

/// Newest modification time, in milliseconds since the epoch, of the graph store file and its
/// write-ahead log. `None` when neither can be read.
pub(super) fn store_modified_ms(db_path: &Path) -> Option<u128> {
    let wal = {
        let mut name = db_path.as_os_str().to_owned();
        name.push("-wal");
        PathBuf::from(name)
    };
    [db_path, wal.as_path()]
        .into_iter()
        .filter_map(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        })
        .filter_map(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_millis())
        .max()
}

pub(super) fn doctor(request: &BlueprintRequest, root: &Path) -> Result<Value, BlueprintError> {
    let out_dir = request
        .input
        .get("outDir")
        .and_then(Value::as_str)
        .unwrap_or(".agent");
    let diagnostics = crate::lib_operations_doctor::collect_store_diagnostics(&store_path(root));
    Ok(json!({
        "schemaVersion": diagnostics.schema_version,
        "operation": request.method.as_str(),
        "state": diagnostics.state,
        "errors": diagnostics.errors,
        "warnings": diagnostics.warnings,
        "reasons": diagnostics.reasons.iter().map(|reason| json!({"code": reason.code, "severity": reason.severity, "message": reason.message})).collect::<Vec<_>>(),
        "repoRoot": root.to_string_lossy(),
        "outDir": out_dir,
    }))
}

pub(super) fn repair(request: &BlueprintRequest, root: &Path) -> Result<Value, BlueprintError> {
    let out_dir = request
        .input
        .get("outDir")
        .and_then(Value::as_str)
        .unwrap_or(".agent");
    let diagnostics = crate::lib_operations_doctor::collect_store_diagnostics(&store_path(root));
    let reasons = diagnostics
        .reasons
        .iter()
        .map(|reason| crate::lib_operations_repair::DoctorReason {
            code: reason.code.clone(),
            severity: reason.severity.clone(),
        })
        .collect::<Vec<_>>();
    let plan = crate::lib_operations_repair::build_repair_plan(
        &root.to_string_lossy(),
        out_dir,
        &diagnostics.state,
        &reasons,
    );
    Ok(json!({
        "schemaVersion": plan.schema_version,
        "operation": request.method.as_str(),
        "root": plan.root,
        "outDir": out_dir,
        "graphState": plan.graph_state,
        "actions": plan.actions.iter().map(|action| json!({"id": action.id, "kind": action.kind, "command": action.command, "reversible": action.reversible, "reason": action.reason})).collect::<Vec<_>>(),
    }))
}

pub(super) fn architecture_changes(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    context.check()?;
    let connection = store::open_store_read_only(db_path).map_err(store_error)?;
    let envelope = store::read_generation_envelope(&connection)
        .map_err(store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    refuse_build_seed(db_path, envelope.source_observation.as_ref())?;
    let (generation, source_observation) = graph_metadata_from_envelope(envelope)?;
    ensure_generation_id(request, &generation.generation_id)?;
    let limit = request
        .input
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(100);
    let snapshot = request.input.get("snapshot").and_then(Value::as_str);
    let since_generation = request.input.get("sinceGeneration").and_then(Value::as_str);
    let head = request
        .input
        .get("head")
        .and_then(Value::as_str)
        .unwrap_or("HEAD");
    let treeish_pair = match request.input.get("treeish") {
        Some(Value::String(base)) => Some((base.as_str(), head)),
        Some(Value::Object(map)) => {
            let base = map
                .get("base")
                .or_else(|| map.get("from"))
                .and_then(Value::as_str);
            let treeish_head = map
                .get("head")
                .or_else(|| map.get("to"))
                .and_then(Value::as_str)
                .unwrap_or(head);
            base.map(|value| (value, treeish_head))
        }
        _ => None,
    };
    let mut value = crate::lib_application_snapshots::changes_since_reference(
        &connection,
        root,
        snapshot,
        since_generation,
        treeish_pair,
        limit,
    )?;
    if let Value::Object(object) = &mut value {
        object.insert("view".into(), json!("changes"));
        object.insert(
            "generationId".into(),
            json!(generation.generation_id.clone()),
        );
        // One indexed lookup per stale candidate, not a load of every indexed path.
        let is_indexed = |path: &str| {
            // A failed read counts as indexed, so a stale file is never hidden by it.
            !matches!(
                connection.query_row("SELECT 1 FROM files WHERE path = ?1", [path], |_| Ok(())),
                Err(rightkit_db::rusqlite::Error::QueryReturnedNoRows)
            )
        };
        object.insert(
            "freshnessReceipt".into(),
            generation_freshness_receipt(
                root,
                &generation.generation_id,
                source_observation.as_ref(),
                Some(&is_indexed),
                FreshnessObservation::LiveBounded(context.deadline.remaining()),
            ),
        );
    }
    context.check()?;
    Ok(value)
}

/// Build the freshness receipt for a sealed generation. The receipt compares
/// the sealed-at basis against a bounded live VCS observation (`git rev-parse
/// HEAD` plus `git status --porcelain=v1 -z`, each time- and output-bounded),
/// so a repository edit after the last refresh surfaces as
/// `changed_since_generation` instead of an old-fresh result. Reads stay
/// non-mutating: the probe is read-only, and changed-path enumeration runs
/// lazily only when drift is detected. `indexed_paths`, when supplied,
/// confines `staleSources` to paths this generation actually indexed.
pub(crate) fn generation_freshness_receipt(
    root: &Path,
    generation_id: &str,
    source_observation: Option<&Value>,
    indexed_paths: Option<&dyn Fn(&str) -> bool>,
    observation: FreshnessObservation,
) -> Value {
    let started = Instant::now();
    let receipt = generation_freshness_receipt_untimed(
        root,
        generation_id,
        source_observation,
        indexed_paths,
        observation,
    );
    crate::answer_label::add_freshness(started.elapsed());
    receipt
}

pub(super) fn generation_freshness_receipt_untimed(
    root: &Path,
    generation_id: &str,
    source_observation: Option<&Value>,
    indexed_paths: Option<&dyn Fn(&str) -> bool>,
    observation: FreshnessObservation,
) -> Value {
    let indexed_revision = source_observation
        .and_then(|value| value.get("head").or_else(|| value.get("baseCommit")))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let indexed_fingerprint = source_observation
        .and_then(|value| {
            value
                .get("statusDigest")
                .or_else(|| value.get("worktreeFingerprint"))
        })
        .and_then(Value::as_str)
        .map(str::to_owned);
    let basis = crate::freshness::GenerationFreshnessBasis {
        indexed_revision,
        indexed_worktree_fingerprint: indexed_fingerprint,
    };
    let observation_started = Instant::now();
    let (current, observation_incomplete) = match observation {
        FreshnessObservation::Sealed => (crate::freshness::CurrentSourceState::default(), false),
        FreshnessObservation::LiveBounded(budget) => {
            let state = crate::freshness_observation::observe_current_vcs_state_bounded(
                root,
                basis.indexed_revision.as_deref(),
                budget,
            );
            // HEAD was observed but the worktree fingerprint never completed:
            // incomplete evidence, distinguishable from "git absent".
            let incomplete = !state.available && state.vcs_revision.is_some();
            (state, incomplete)
        }
    };
    let live_observed = current.available;
    let enumeration_budget = match observation {
        FreshnessObservation::LiveBounded(budget) => {
            budget.saturating_sub(observation_started.elapsed())
        }
        FreshnessObservation::Sealed => Duration::ZERO,
    };
    let changed_basis = basis.clone();
    let changed_current = current.clone();
    let receipt = crate::freshness_receipt::build_freshness_receipt(
        Some(generation_id.to_owned()),
        None,
        basis,
        current,
        move || {
            crate::freshness_observation::changed_paths_for_freshness_bounded(
                root,
                &changed_basis,
                &changed_current,
                enumeration_budget,
            )
        },
        |path| indexed_paths.is_none_or(|is_indexed| is_indexed(path)),
    );
    let mut value = serde_json::to_value(receipt).unwrap_or_else(|_| json!({"schema":"BlueprintFreshnessReceiptV1","generationId":generation_id,"freshness":"unavailable"}));
    if let Value::Object(object) = &mut value {
        let sealed_at = source_observation
            .and_then(|observation| observation.get("sealedAtUnixMs"))
            .and_then(Value::as_u64);
        object.insert(
            "observationMode".into(),
            json!(if live_observed {
                "live_observation"
            } else {
                "sealed_generation"
            }),
        );
        object.insert("liveSourceObserved".into(), json!(live_observed));
        if observation_incomplete {
            object.insert("observationIncomplete".into(), json!(true));
        }
        object.insert(
            "sealedAtUnixMs".into(),
            sealed_at.map_or(Value::Null, Value::from),
        );
        object.insert(
            "ageMs".into(),
            sealed_at
                .map(|sealed| now_unix_ms().saturating_sub(sealed))
                .map_or(Value::Null, Value::from),
        );
    }
    value
}

/// Drive query-time stale-source suppression from a freshness receipt. A
/// `changed_since_generation` verdict marks every changed path stale for the
/// served generation; an incomplete enumeration suppresses the whole
/// generation rather than guessing which rows remain trustworthy. Other
/// verdicts leave the request untouched.
pub(super) fn apply_freshness_suppression(request: &mut BlueprintRequest, receipt: &Value) {
    if receipt.get("freshness").and_then(Value::as_str) != Some("changed_since_generation") {
        return;
    }
    let stale = receipt.get("staleSources");
    let paths = stale
        .and_then(|value| value.get("paths"))
        .cloned()
        .unwrap_or_else(|| json!([]));
    let whole_generation = stale
        .and_then(|value| value.get("complete"))
        .and_then(Value::as_bool)
        == Some(false);
    if !request.input.is_object() {
        request.input = json!({});
    }
    request.input["staleSourcePaths"] = paths;
    request.input["staleWholeGeneration"] = json!(whole_generation);
}
