//! Loading, caching and converting stored generations.
use super::*;

pub(super) fn delta_error(
    context: &RequestContext,
    error: delta_store::ApplyFileDeltaError,
) -> BlueprintError {
    match error {
        delta_store::ApplyFileDeltaError::Cancelled if context.cancellation.deadline_expired() => {
            BlueprintError::deadline()
        }
        delta_store::ApplyFileDeltaError::Cancelled => BlueprintError::cancelled(),
        error => BlueprintError::new("blueprint_delta_failed", error.to_string()),
    }
}

pub(super) fn post_apply_status(db_path: &Path) -> Result<PostApplyStatus, BlueprintError> {
    let connection = store::open_store_read_only(db_path).map_err(store_error)?;
    let envelope = store::read_generation_envelope(&connection)
        .map_err(store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    let manifest = envelope.manifest.unwrap_or(Value::Null);
    let files: i64 = connection
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .map_err(|error| store_error(store::StoreError::Sqlite(error)))?;
    Ok(PostApplyStatus {
        generation_id: manifest
            .get("generationId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        source_hash: manifest
            .get("sourceHash")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        complete: manifest
            .get("complete")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        truncation_reasons: manifest
            .get("truncationReasons")
            .cloned()
            .unwrap_or_else(|| json!([])),
        nodes: manifest
            .pointer("/counts/nodes")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        edges: manifest
            .pointer("/counts/edges")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        files: files as u64,
        source_observation: envelope.source_observation.unwrap_or(Value::Null),
    })
}

/// The whole stored generation for findings and document truth, which read store rows directly. It
/// takes the same refusal and the same one-over-budget-copy discipline as `load_current_shared`: a
/// typed refusal above the row limit, one such load at a time, and none beside a held
/// over-budget copy. The copy is reserved before the load and registered before the reservation
/// ends, so a build or another over-budget load never sees a gap in which it could run beside it.
pub(super) fn load_stored_generation_bounded(
    db_path: &Path,
) -> Result<Arc<store::Generation>, BlueprintError> {
    let connection = store::open_store_read_only(db_path).map_err(store_error)?;
    let (stored_nodes, stored_edges) =
        store::stored_graph_rows(&connection).map_err(store_error)?;
    refuse_oversized_query_load(stored_nodes.saturating_add(stored_edges))?;
    let generation =
        crate::memory::load_held(TRANSIENT_RELEASE_WAIT, generation_busy_error, || {
            store::load_generation(&connection).map_err(store_error)
        })?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    refuse_build_seed(db_path, generation.source_observation.as_ref())?;
    Ok(generation)
}

pub(super) fn generation_busy_error(held: usize) -> BlueprintError {
    let mut error = BlueprintError::new(
        "blueprint_generation_busy",
        "another over-budget Blueprint generation is still in use; retry when it finishes",
    );
    error.details = Some(Box::new(json!({"heldGenerations": held})));
    error
}

pub(super) fn refuse_oversized_query_load(rows: u64) -> Result<(), BlueprintError> {
    if rows <= MAX_QUERY_LOAD_ROWS {
        return Ok(());
    }
    let mut error = BlueprintError::new(
        "blueprint_generation_too_large",
        format!(
            "stored generation of {rows} rows is above the {MAX_QUERY_LOAD_ROWS}-row query limit; answered without loading it"
        ),
    );
    error.details = Some(Box::new(
        json!({"rows": rows, "limitRows": MAX_QUERY_LOAD_ROWS}),
    ));
    Err(error)
}

/// The whole stored generation, materialised, for a reader that needs every row. `rows` is the
/// stored row count the caller already read. A refresh reads through `refresh_view` instead and a
/// routine query through `indexed_read` (#635).
pub(super) fn load_current_with_observation(
    path: &Path,
    rows: u64,
) -> Result<(GraphGeneration, Option<Value>), BlueprintError> {
    refuse_oversized_query_load(rows)?;
    let connection = store::open_store_read_only(path).map_err(store_error)?;
    let generation = crate::memory::without_copy_wait(|| store::load_generation(&connection))
        .map_err(store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    let observation = generation.source_observation.clone();
    from_store_generation(generation).map(|graph| (graph, observation))
}

pub(super) fn cached_bytes(entry: &(PathBuf, CachedGeneration)) -> u64 {
    crate::memory::cache_slot_bytes(entry.1 .1.nodes.len() + entry.1 .1.edges.len())
}

/// Drops what the cache policy names (idle past `GENERATION_CACHE_IDLE`, then least recently used
/// over `GENERATION_CACHE_BYTE_BUDGET`) and returns the freed pages to the OS. Returns whether
/// anything was dropped.
pub(super) fn evict_cached_generations(cache: &mut Vec<(PathBuf, CachedGeneration)>) -> bool {
    let now = Instant::now();
    let slots: Vec<crate::memory::CacheSlot> = cache
        .iter()
        .map(|entry| crate::memory::CacheSlot {
            bytes: cached_bytes(entry),
            idle: now.saturating_duration_since(entry.1 .3),
        })
        .collect();
    let evict = crate::memory::cache_evictions(
        &slots,
        crate::memory::GENERATION_CACHE_BYTE_BUDGET,
        crate::memory::GENERATION_CACHE_IDLE,
    );
    if evict.is_empty() {
        return false;
    }
    let mut index = 0;
    cache.retain(|_| {
        let keep = !evict.contains(&index);
        index += 1;
        keep
    });
    true
}

/// The resident process has no request to evict on once queries stop, so one sweeper thread
/// (started with the first cached generation) applies the idle rule while it sleeps.
pub(super) fn start_generation_cache_sweeper() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("blueprint-generation-cache-sweep".to_string())
            .spawn(|| loop {
                std::thread::sleep(GENERATION_CACHE_SWEEP);
                let evicted = match generation_cache().lock() {
                    Ok(mut cache) => evict_cached_generations(&mut cache),
                    Err(_) => false,
                };
                if evicted {
                    crate::memory::release_unused_memory();
                }
            });
    });
}

pub(super) fn generation_cache() -> &'static Mutex<Vec<(PathBuf, CachedGeneration)>> {
    static CACHE: OnceLock<Mutex<Vec<(PathBuf, CachedGeneration)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

pub(super) fn transient_generations() -> &'static Mutex<Vec<TransientGeneration>> {
    static TRANSIENT: OnceLock<Mutex<Vec<TransientGeneration>>> = OnceLock::new();
    TRANSIENT.get_or_init(|| Mutex::new(Vec::new()))
}

/// Taken by a whole-graph read of a generation that fits the cache and missed it, so two
/// concurrent readers never each materialise the same generation: the second waits, then reuses the
/// first's copy. Always taken before `full_graph_guard`, never inside it.
pub(super) fn query_load_guard() -> std::sync::MutexGuard<'static, ()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Taken instead of `query_load_guard` by a whole-graph read of a generation above the cache
/// budget. It is a separate gate so the bounded wait for a held over-budget copy never stalls a
/// reader of a small repository. Never taken while `query_load_guard` is held, nor the reverse.
pub(super) fn over_budget_load_guard() -> std::sync::MutexGuard<'static, ()> {
    crate::memory::over_budget_load_guard()
}

/// A generation too large to retain is still shared while any caller holds it. The registry keeps
/// only a weak handle, so it never extends the life of the copy.
pub(super) fn remember_transient_generation(
    path: &Path,
    envelope: &store::GenerationEnvelope,
    generation: &Arc<GraphGeneration>,
    observation: &Option<Value>,
) {
    if let Ok(mut transient) = transient_generations().lock() {
        transient
            .retain(|(cached_path, _, weak, _)| cached_path != path && weak.strong_count() > 0);
        transient.push((
            path.to_path_buf(),
            envelope.clone(),
            Arc::downgrade(generation),
            observation.clone(),
        ));
    }
}

/// An over-budget generation is held by its callers, not by the cache, so the load gate alone
/// cannot stop a second one from being materialised beside it. Before loading another, wait
/// (bounded) until no earlier one is still held; a held copy past the wait is a typed refusal
/// rather than a second multi-GB copy.
pub(super) fn wait_for_idle_transient() -> Result<(), BlueprintError> {
    let held = crate::memory::wait_over_budget_copies_released(TRANSIENT_RELEASE_WAIT);
    if held == 0 {
        return Ok(());
    }
    Err(generation_busy_error(held))
}

pub(super) fn reuse_loaded_generation(
    path: &Path,
    envelope: &store::GenerationEnvelope,
) -> Option<(Arc<GraphGeneration>, Option<Value>)> {
    if let Ok(mut cache) = generation_cache().lock() {
        let evicted = evict_cached_generations(&mut cache);
        let hit = cache
            .iter_mut()
            .find(|(cached_path, _)| cached_path == path)
            .and_then(|(_, entry)| {
                if entry.0 == *envelope {
                    entry.3 = Instant::now();
                    Some((Arc::clone(&entry.1), entry.2.clone()))
                } else {
                    None
                }
            });
        drop(cache);
        if evicted {
            crate::memory::release_unused_memory();
        }
        if hit.is_some() {
            return hit;
        }
    }
    let mut transient = transient_generations().lock().ok()?;
    transient.retain(|(_, _, weak, _)| weak.strong_count() > 0);
    transient
        .iter()
        .find(|(cached_path, held, _, _)| cached_path == path && held == envelope)
        .and_then(|(_, _, weak, observation)| {
            weak.upgrade()
                .map(|generation| (generation, observation.clone()))
        })
}

pub(crate) fn load_current_shared(
    path: &Path,
) -> Result<(Arc<GraphGeneration>, Option<Value>), BlueprintError> {
    if !path.exists() {
        return Err(BlueprintError::new(
            "blueprint_store_missing",
            "no persisted Blueprint generation exists",
        ));
    }
    let connection = store::open_store_read_only(path).map_err(store_error)?;
    let envelope = store::read_generation_envelope(&connection)
        .map_err(store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    drop(connection);
    refuse_build_seed(path, envelope.source_observation.as_ref())?;
    if let Some(hit) = reuse_loaded_generation(path, &envelope) {
        return Ok(hit);
    }
    let rows = {
        let connection = store::open_store_read_only(path).map_err(store_error)?;
        let (stored_nodes, stored_edges) =
            store::stored_graph_rows(&connection).map_err(store_error)?;
        stored_nodes.saturating_add(stored_edges)
    };
    refuse_oversized_query_load(rows)?;
    let over_budget = !crate::memory::cache_admits(
        crate::memory::cache_slot_bytes(rows as usize),
        crate::memory::GENERATION_CACHE_BYTE_BUDGET,
    );
    let _one_load = if over_budget {
        None
    } else {
        Some(query_load_guard())
    };
    let _one_over_budget_load = if over_budget {
        Some(over_budget_load_guard())
    } else {
        None
    };
    if let Some(hit) = reuse_loaded_generation(path, &envelope) {
        return Ok(hit);
    }
    let reservation = if over_budget {
        wait_for_idle_transient()?;
        Some(crate::memory::reserve_over_budget_copy())
    } else {
        None
    };
    let (generation, observation) = load_current_with_observation(path, rows)?;
    let generation = Arc::new(generation);
    let bytes = crate::memory::cache_slot_bytes(generation.nodes.len() + generation.edges.len());
    if !crate::memory::cache_admits(bytes, crate::memory::GENERATION_CACHE_BYTE_BUDGET) {
        if let Ok(mut cache) = generation_cache().lock() {
            cache.retain(|(cached_path, _)| cached_path != path);
        }
        crate::memory::release_unused_memory();
        remember_transient_generation(path, &envelope, &generation, &observation);
        let held: Arc<dyn std::any::Any + Send + Sync> = generation.clone();
        match reservation {
            Some(reservation) => reservation.register(&held),
            None => crate::memory::register_over_budget_copy(&held),
        }
        return Ok((generation, observation));
    }
    if let Ok(mut cache) = generation_cache().lock() {
        cache.retain(|(cached_path, _)| cached_path != path);
        cache.push((
            path.to_path_buf(),
            (
                envelope,
                Arc::clone(&generation),
                observation.clone(),
                Instant::now(),
            ),
        ));
        evict_cached_generations(&mut cache);
        drop(cache);
        crate::memory::release_unused_memory();
        start_generation_cache_sweeper();
    }
    Ok((generation, observation))
}

pub(crate) fn ensure_generation(
    request: &BlueprintRequest,
    generation: &GraphGeneration,
) -> Result<(), BlueprintError> {
    ensure_generation_id(request, &generation.generation_id)
}

pub(super) fn ensure_generation_id(
    request: &BlueprintRequest,
    generation_id: &str,
) -> Result<(), BlueprintError> {
    if let Some(expected) = request
        .generation
        .as_deref()
        .or_else(|| request.input.get("generation").and_then(Value::as_str))
    {
        if expected != generation_id {
            return Err(BlueprintError::generation_mismatch(
                expected,
                generation_id.to_owned(),
            ));
        }
    }
    Ok(())
}

/// `export --format html` (#556): write the self-contained Blueprint map of the loaded generation
/// to `map.html` in the graph directory beside the store (`graph_dir`), and answer with where it went. The page is a
/// derived file; the answer carries its path and size, never the page, so the response stays
/// inside its byte bound.
pub(super) fn export_html_map(
    request: &BlueprintRequest,
    context: &RequestContext,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let format = request
        .input
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("html");
    if format == "mermaid" {
        return export_mermaid(request, context, db_path);
    }
    if format != "html" {
        return Err(BlueprintError::invalid(format!(
            "unsupported export format: {format}"
        )));
    }
    let (generation, _) = load_current_shared(db_path)?;
    ensure_generation(request, &generation)?;
    context.check()?;
    let page = crate::html_map::render(
        &generation.generation_id,
        &generation.provider,
        generation.complete,
        &generation.nodes,
        &generation.edges,
    );
    context.check()?;
    let out = db_path.with_file_name("map.html");
    // Each call writes its own temp file, so concurrent exports cannot interleave one page.
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = db_path.with_file_name(format!("map.html.{}-{sequence}.tmp", std::process::id()));
    fs::write(&tmp, page.as_bytes())
        .and_then(|()| fs::rename(&tmp, &out))
        .map_err(|error| BlueprintError::new("blueprint_map_write_failed", error.to_string()))?;
    Ok(json!({
        "kind": "html-map",
        "generationId": generation.generation_id,
        "complete": generation.complete,
        "path": out.to_string_lossy(),
        "bytes": page.len(),
        "nodeCount": generation.nodes.len(),
        "edgeCount": generation.edges.len(),
    }))
}

pub(super) fn export_mermaid(
    request: &BlueprintRequest,
    context: &RequestContext,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let (generation, _) = load_current_shared(db_path)?;
    ensure_generation(request, &generation)?;
    context.check()?;
    let limit = request
        .input
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(60)
        .min(context.bounds.max_paths as u64)
        .max(1) as usize;
    let text = crate::traverse_store::graph_mermaid(
        &generation,
        "architecture",
        &crate::traverse_store::TraverseOptions::default(),
        limit,
    );
    let answer = json!({
        "schemaVersion": 1,
        "kind": "mermaid",
        "view": "architecture",
        "generationId": generation.generation_id,
        "complete": generation.complete,
        "text": text,
    });
    context.check()?;
    crate::export::ensure_response_bytes(&answer, context)?;
    Ok(answer)
}

/// Replace the `not_evaluated` placeholders of an architecture summary answer with the five
/// orientation sections (`owner`, `component`, `config`, `governingClaims`,
/// `derivedConstraints`) for the anchor the request resolved to. A named architecture view carries
/// none of the keys and is left as it is.
pub(super) fn fill_orientation_sections(
    result: &mut Value,
    generation: &GraphGeneration,
    root: &Path,
    db_path: &Path,
) {
    let Some(object) = result.as_object_mut() else {
        return;
    };
    if !object.contains_key("derivedConstraints") {
        return;
    }
    let anchor = object
        .get("resolution")
        .and_then(|resolution| resolution.pointer("/resolved/id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let connection = store::open_store_read_only(db_path).ok();
    let sources = crate::orientation_sections::OrientationSources {
        root,
        generation,
        connection: connection.as_ref(),
    };
    for (key, section) in crate::orientation_sections::sections(&sources, anchor.as_deref()) {
        object.insert(key.to_owned(), section);
    }
}

/// Bring the stored document projection (documents, claims, claim-code edges, supersession) up to
/// the published generation. A projection that cannot be produced is reported in the answer as
/// `state: failed` with its code; it never fails the build or refresh that published the graph.
pub(super) fn ensure_document_projection(
    root: &Path,
    db_path: &Path,
    context: &RequestContext,
) -> Value {
    match refresh_document_projection(root, db_path, context) {
        Ok(summary) => summary,
        Err(error) => json!({"state": "failed", "code": error.code, "message": error.message}),
    }
}

pub(super) fn refresh_document_projection(
    root: &Path,
    db_path: &Path,
    context: &RequestContext,
) -> Result<Value, BlueprintError> {
    let (generation_id, fingerprint, projection) = {
        let connection = store::open_store_read_only(db_path).map_err(store_error)?;
        let envelope = store::read_generation_envelope(&connection)
            .map_err(store_error)?
            .ok_or_else(|| {
                BlueprintError::new(
                    "blueprint_store_missing",
                    "no persisted Blueprint generation exists",
                )
            })?;
        let generation_id = envelope.generation_id().unwrap_or_default().to_owned();
        let source_hash = envelope
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.get("sourceHash"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let fingerprint = format!(
            "v{}:{generation_id}:{source_hash}",
            crate::doc_claims::PROJECTION_VERSION
        );
        let stored = store::document_projection_fingerprint(&connection).map_err(store_error)?;
        if stored.as_deref() == Some(fingerprint.as_str()) {
            return Ok(json!({"state": "current", "generationId": generation_id}));
        }
        let projection = crate::doc_claims::project(&connection, root, &generation_id, context)?;
        (generation_id, fingerprint, projection)
    };
    context.check()?;
    let summary = json!({
        "state": "projected",
        "generationId": generation_id,
        "documents": projection.documents.len(),
        "claims": projection.claims.len(),
        "claimCodeEdges": projection.claim_code_edges.len(),
        "supports": projection.edge_count("supports"),
        "contradicts": projection.edge_count("contradicts"),
        "missingReferences": projection.edge_count("missing_reference"),
        "supersession": projection.document_supersession.len(),
        "omissions": projection.omissions,
    });
    let mut connection = open_store(db_path)?;
    store::replace_document_projection(
        &mut connection,
        &generation_id,
        &fingerprint,
        store::DocumentProjectionRows {
            documents: projection.documents,
            claims: projection.claims,
            claim_code_edges: projection.claim_code_edges,
            document_supersession: projection.document_supersession,
        },
    )
    .map_err(store_error)?;
    Ok(summary)
}

pub(super) fn to_store_generation(
    graph: &GraphGeneration,
    source_observation: Value,
    source_aggregate: &crate::refresh_view::SourceAggregate,
) -> Generation {
    Generation {
        schema_version: Some(graph.schema_version),
        provider: Some(json!({"id": graph.provider, "version": graph.provider_version})),
        manifest: Some(
            json!({"generationId": graph.generation_id, "sourceHash": graph.source_hash, "configDigest": crate::graph::config_digest_for_generation(graph), "complete": graph.complete, "truncationReasons": graph.truncation_reasons}),
        ),
        repo_root: Some(json!(graph.repo_root)),
        augmentation: None,
        source_observation: Some(source_observation),
        nodes: graph
            .nodes
            .iter()
            .map(crate::graph::node_store_value)
            .collect(),
        edges: graph
            .edges
            .iter()
            .filter_map(|value| serde_json::to_value(value).ok())
            .collect(),
        file_reports: graph
            .files
            .iter()
            .filter_map(|value| serde_json::to_value(value).ok())
            .collect(),
        documents: None,
        claims: None,
        claim_code_edges: None,
        document_supersession: None,
        extra: std::collections::BTreeMap::from([(
            crate::refresh_view::SOURCE_AGGREGATE_KEY.to_owned(),
            source_aggregate.to_value(),
        )]),
    }
}

pub(super) fn from_store_generation(value: Generation) -> Result<GraphGeneration, BlueprintError> {
    let manifest = value.manifest.as_ref().ok_or_else(|| {
        BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted generation manifest is missing",
        )
    })?;
    let generation_id = manifest
        .get("generationId")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_corrupt",
                "persisted generation identity is missing",
            )
        })?
        .to_owned();
    let provider = value
        .provider
        .as_ref()
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("native-rust")
        .to_owned();
    let provider_version = value
        .provider
        .as_ref()
        .and_then(|v| v.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("native-rust-1")
        .to_owned();
    Ok(GraphGeneration {
        schema_version: value.schema_version.unwrap_or(graph::GRAPH_SCHEMA_VERSION),
        provider,
        provider_version,
        generation_id,
        source_hash: manifest
            .get("sourceHash")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        repo_root: value
            .repo_root
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        complete: manifest
            .get("complete")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        nodes: value
            .nodes
            .into_iter()
            .map(graph_node_from_store)
            .collect::<Result<_, _>>()?,
        edges: value
            .edges
            .into_iter()
            .map(graph_edge_from_store)
            .collect::<Result<_, _>>()?,
        files: value
            .file_reports
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()
            .map_err(|e| BlueprintError::new("blueprint_store_corrupt", e.to_string()))?,
        truncation_reasons: manifest
            .get("truncationReasons")
            .and_then(Value::as_array)
            .map(|v| {
                v.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        scope_skips: crate::analysis_scope::ScopeSkips::default(),
    })
}

pub(crate) fn graph_node_from_store(
    value: Value,
) -> Result<crate::model::GraphNode, BlueprintError> {
    let Value::Object(mut object) = value else {
        return Err(BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted graph node is not an object",
        ));
    };
    object.retain(|key, _| {
        matches!(
            key.as_str(),
            "id" | "kind" | "path" | "name" | "generationId" | "evidence"
        )
    });
    serde_json::from_value(Value::Object(object))
        .map_err(|error| BlueprintError::new("blueprint_store_corrupt", error.to_string()))
}

pub(crate) fn graph_edge_from_store(
    value: Value,
) -> Result<crate::model::GraphEdge, BlueprintError> {
    let Value::Object(mut object) = value else {
        return Err(BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted graph edge is not an object",
        ));
    };
    object.retain(|key, _| {
        matches!(
            key.as_str(),
            "id" | "kind" | "source" | "target" | "generationId" | "evidence"
        )
    });
    serde_json::from_value(Value::Object(object))
        .map_err(|error| BlueprintError::new("blueprint_store_corrupt", error.to_string()))
}
