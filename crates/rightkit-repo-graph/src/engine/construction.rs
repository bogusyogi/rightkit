//! Full builds, leases, construction receipts and store recovery.
use super::*;

/// A missing, incompatible or corrupt store is rebuilt in process, in bounded batches whenever the
/// tree is large or its graph would not fit the full-build budget. An incomplete scan cannot be
/// batched and builds the whole graph; when its estimated `rows` (the stored rows, or
/// `NEW_FILE_ROW_ESTIMATE` a scanned file, whichever is larger) exceed the full-build budget, the
/// rebuild is deferred with the typed error naming the scan's truncation reasons, and any stored
/// generation is left in place.
pub(super) fn defer_oversized_rebuild(
    rows: u64,
    preserved_generation: bool,
    truncation_reasons: &[String],
) -> Result<(), BlueprintError> {
    if crate::memory::full_graph_fits(rows) {
        return Ok(());
    }
    let mut error = BlueprintError::new(
        "blueprint_incremental_deferred_memory_budget",
        format!(
            "rebuild from an incomplete scan of about {rows} rows needs about {} MiB, above the {} MiB budget; deferred until the scan is complete ({})",
            crate::memory::estimated_graph_bytes(rows) / (1024 * 1024),
            crate::memory::FULL_GRAPH_BYTE_BUDGET / (1024 * 1024),
            truncation_reasons.join(", ")
        ),
    );
    error.details = Some(Box::new(json!({
        "preservedGeneration": preserved_generation, "trigger": "incomplete scan",
        "estimatedRows": rows, "truncationReasons": truncation_reasons,
        "estimatedBytes": crate::memory::estimated_graph_bytes(rows),
        "byteBudget": crate::memory::FULL_GRAPH_BYTE_BUDGET,
    })));
    Err(error)
}

/// Fill `generation_leaf` from the `files` table, the identity snapshot and changes callers read.
pub(super) fn rebuild_leaf_ledger(
    connection: &rightkit_db::rusqlite::Connection,
) -> Result<(), BlueprintError> {
    let mut statement = connection
        .prepare(
            "SELECT path, content_hash FROM files WHERE content_hash IS NOT NULL ORDER BY path",
        )
        .map_err(|error| BlueprintError::new("blueprint_build_failed", error.to_string()))?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| BlueprintError::new("blueprint_build_failed", error.to_string()))?;
    let mut leaf_files = Vec::new();
    for row in rows {
        let (path, content_hash) =
            row.map_err(|error| BlueprintError::new("blueprint_build_failed", error.to_string()))?;
        leaf_files.push(crate::merkle_ledger::LedgerFile {
            path,
            content_digest: content_hash,
        });
    }
    drop(statement);
    crate::merkle_ledger::compute_full_ledger(connection, &leaf_files)
        .map_err(|error| BlueprintError::new("blueprint_build_failed", error.to_string()))?;
    Ok(())
}

/// Build a large tree without materialising its graph (#635). The tree is scanned by digest only, an
/// empty generation is sealed that no reader can mistake for current, and every file is applied as
/// a bounded batch of one staged refresh that publishes with a single commit. `None` when the tree
/// is small and its graph fits the full-build budget, or its scan is incomplete and fits it, and
/// the whole-graph build applies. A build that fails puts back the store it set aside.
pub(super) fn batched_full_build(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    verified_reason: VerifiedConstructionReason,
    trace: &ConstructionTrace,
) -> Result<Option<Value>, BlueprintError> {
    let scan = graph::scan_repository_digests_with_cancellation(
        root,
        &graph::ScanOptions::default(),
        &context.cancellation,
    )
    .map_err(|error| match error {
        graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
            BlueprintError::deadline()
        }
        graph::GraphError::Cancelled => BlueprintError::cancelled(),
        error => BlueprintError::new("blueprint_build_failed", error.to_string()),
    })?;
    let estimated_rows = (scan.files.len() as u64)
        .saturating_mul(NEW_FILE_ROW_ESTIMATE)
        .max(countable_rows(db_path).unwrap_or(0));
    if scan.traversal_truncated || scan.file_limit_reached {
        defer_oversized_rebuild(
            estimated_rows,
            !matches!(verified_reason, VerifiedConstructionReason::GraphMissing)
                && db_path.is_file(),
            &scan.truncation_reasons,
        )?;
        return Ok(None);
    }
    if scan.files.is_empty()
        || (scan.files.len() < BATCHED_BUILD_MIN_FILES
            && crate::memory::full_graph_fits(estimated_rows))
    {
        return Ok(None);
    }
    context.check()?;
    let carried_snapshots = if matches!(
        verified_reason,
        VerifiedConstructionReason::IncompatibleGeneration
            | VerifiedConstructionReason::NewerSchema
    ) && db_path.exists()
    {
        store::read_named_snapshots(db_path)
    } else {
        Vec::new()
    };
    trace.stage("quarantine");
    let quarantined_to = quarantine_unusable_store(db_path, verified_reason)?;
    trace.quarantined(quarantined_to.as_deref());
    trace.stage("batched-apply");
    let graph::ScanReport {
        files, scope_skips, ..
    } = scan;
    let state = match apply_seeded_build(
        request,
        context,
        root,
        db_path,
        files,
        &carried_snapshots,
        trace,
    ) {
        Ok(state) => state,
        Err(error) => {
            if let Some(quarantined) = quarantined_to.as_deref() {
                restore_quarantined_store(quarantined, db_path)?;
            }
            return Err(error);
        }
    };
    trace.stage("publish");
    let status = post_apply_status(db_path)?;
    store::write_scope_skips(db_path, &status.generation_id, &scope_skips).map_err(store_error)?;
    {
        let connection = open_store(db_path)?;
        rebuild_leaf_ledger(&connection)?;
    }
    crate::memory::release_unused_memory();
    let summary = BuildSummary {
        state,
        source_hash: status.source_hash,
        complete: status.complete,
        truncation_reasons: status.truncation_reasons,
        nodes: status.nodes,
        edges: status.edges,
        files: status.files,
        observation: status.source_observation,
    };
    finish_build(
        request,
        context,
        root,
        db_path,
        verified_reason,
        BuiltGeneration {
            generation_id: &status.generation_id,
            quarantined_to: quarantined_to.as_deref(),
            summary,
        },
        trace,
    )
    .map(|mut value| {
        if let Some(object) = value.as_object_mut() {
            object.insert("buildMode".into(), json!("batched"));
        }
        Some(value)
    })
}

/// Seal an empty, incomplete generation whose observation matches no repository state, holding the
/// named snapshots carried from a replaced store, then apply every file as bounded batches whose
/// single commit seals it complete. Returns the answer's state: `fresh`, or `stale` while repairs
/// are pending.
pub(super) fn apply_seeded_build(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    files: Vec<graph::FileRecord>,
    carried_snapshots: &[store::NamedSnapshotRow],
    trace: &ConstructionTrace,
) -> Result<&'static str, BlueprintError> {
    let seed = GraphGeneration {
        schema_version: graph::GRAPH_SCHEMA_VERSION,
        provider: "native-rust".into(),
        provider_version: graph::PROVIDER_VERSION.into(),
        generation_id: format!("xxh128:batched-build-seed-{}", now_unix_ms()),
        source_hash: crate::refresh_view::SourceAggregate::empty().hash(),
        repo_root: root.to_string_lossy().into_owned(),
        complete: false,
        nodes: Vec::new(),
        edges: Vec::new(),
        files: Vec::new(),
        truncation_reasons: Vec::new(),
        scope_skips: Default::default(),
    };
    {
        let mut connection = open_store(db_path)?;
        let observation = json!({
            "sourceClock": Value::Null, "eventKind": Value::Null, "paths": [],
            "head": Value::Null, "dirty": true, "statusDigest": BATCHED_BUILD_SEED_DIGEST,
            "sealedAtUnixMs": now_unix_ms(),
        });
        store::save_generation_with(
            &mut connection,
            &to_store_generation(
                &seed,
                observation,
                &crate::refresh_view::SourceAggregate::empty(),
            ),
            |transaction| store::restore_named_snapshots(transaction, carried_snapshots),
        )
        .map_err(store_error)?;
    }
    context.check()?;
    let changed: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    let _refresh = crate::memory::refresh_guard();
    let _budget = BatchedBuildBudget::set();
    let attempt = crate::refresh_progress::Attempt::begin(root, request);
    let outcome = run_batches(
        request,
        context,
        root,
        db_path,
        RefreshDelta {
            files,
            changed,
            repair: HashSet::new(),
        },
        RefreshRun {
            trace,
            attempt: &attempt,
        },
    );
    let response = attempt.finish(outcome)?;
    Ok(
        if response.get("state").and_then(Value::as_str) == Some("fresh") {
            "fresh"
        } else {
            "stale"
        },
    )
}

/// Put the store a failed batched build set aside back in place of the build's seed, sidecars
/// included, so its named snapshots stay on disk and the next request rebuilds from it. Without a
/// set-aside store the seed stays: it reads as missing and is built again.
pub(super) fn restore_quarantined_store(
    quarantined: &Path,
    db_path: &Path,
) -> Result<(), BlueprintError> {
    let sidecar = |path: &Path, suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let failed = |error: std::io::Error| {
        BlueprintError::new("blueprint_store_restore_failed", error.to_string())
    };
    for suffix in ["-wal", "-shm", "-journal"] {
        if let Err(error) = fs::remove_file(sidecar(db_path, suffix)) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(failed(error));
            }
        }
    }
    fs::rename(quarantined, db_path).map_err(failed)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let from = sidecar(quarantined, suffix);
        if from.exists() {
            fs::rename(&from, sidecar(db_path, suffix)).map_err(failed)?;
        }
    }
    Ok(())
}

pub(super) fn build_and_publish(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    context.check()?;
    let trace = ConstructionTrace::begin();
    trace.hold_build_lease(root, request, context)?;
    context.check()?;
    let verified_reason = match verified_construction_reason(db_path)? {
        Some(verified) => verified,
        None => {
            // No construction runs: the lease is released so the refresh does not see its own
            // holder as a build in progress.
            drop(trace);
            return match unchanged_generation_response(request, root, db_path)? {
                Some(unchanged) => Ok(unchanged),
                None => incremental_refresh_with_repair(request, context, root, db_path),
            };
        }
    };
    record_construction_event(
        root,
        request,
        verified_reason,
        db_path,
        &trace,
        ConstructionEvent {
            phase: "started",
            generation: None,
            quarantined_to: None,
            error: None,
        },
    )?;
    let outcome = construct_and_publish(request, context, root, db_path, verified_reason, &trace);
    if let Err(error) = &outcome {
        let _ = record_construction_event(
            root,
            request,
            verified_reason,
            db_path,
            &trace,
            ConstructionEvent {
                phase: "failed",
                generation: None,
                quarantined_to: trace.quarantined_to.borrow().as_deref(),
                error: Some(error),
            },
        );
    }
    outcome
}

pub(super) fn construct_and_publish(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    verified_reason: VerifiedConstructionReason,
    trace: &ConstructionTrace,
) -> Result<Value, BlueprintError> {
    if let Some(built) =
        batched_full_build(request, context, root, db_path, verified_reason, trace)?
    {
        return Ok(built);
    }
    trace.stage("graph");
    // One whole-graph materialisation at a time (#635). Taken after any refresh guard, never
    // before one.
    let full_graph = crate::memory::try_full_graph_guard(crate::memory::OVER_BUDGET_COPY_WAIT)
        .map_err(generation_busy_error)?;
    // Keep graph construction synchronous so no detached worker can outlive
    // this call; its checkpoints observe request cancellation & deadline.
    // The scan is taken here (as `build_generation_with_cancellation` does) so the sealed source
    // identity is the aggregate a refresh updates by delta, from the files this build read.
    let options = GraphOptions::default();
    let built = fs::canonicalize(root)
        .map_err(|error| graph::GraphError::Root(error.to_string()))
        .and_then(|canonical| {
            let scan = graph::scan_repository_with_cancellation(
                &canonical,
                &options.scan,
                &context.cancellation,
            )?;
            let aggregate = crate::refresh_view::SourceAggregate::from_files(&scan.files);
            graph::build_generation_from_files_with_cancellation(
                &canonical,
                scan,
                &options,
                &context.cancellation,
            )
            .map(|graph| (graph, aggregate, canonical))
        });
    let (mut graph, source_aggregate, canonical) = match built {
        Ok(built) => built,
        Err(error) => {
            return Err(match error {
                graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
                    BlueprintError::deadline()
                }
                graph::GraphError::Cancelled => BlueprintError::cancelled(),
                error => BlueprintError::new("blueprint_build_failed", error.to_string()),
            });
        }
    };
    graph.source_hash = source_aggregate.hash();
    trace.stage("store");
    context.check()?;
    let generation_id = graph.generation_id.clone();
    // Gap 3 (lane STORE2): persist head/dirty with the generation at build
    // time, matching legacy `identityFromStore`'s `envelope.sourceObservation`
    // (`{ head, dirty }`), rather than leaving snapshot/changes callers to
    // recompute git state live at query time.
    //
    // Lane WIRE2 (NCL-02, git-source-observation.mjs row): this used to call
    // `lib_application_snapshots::current_git_identity`, a second,
    // independently drifted git observer (different porcelain exclusion set,
    // no statusDigest) -- exactly the split the legacy module's header
    // comment warns against. Build time and freshness-receipt time must run
    // the identical observer, so this calls the canonical
    // `git_source_observation` port directly and also persists its
    // `statusDigest`, the bounded worktree fingerprint freshness comparisons
    // are built on.
    //
    // The observation is taken after the whole-graph guard and the whole graph build, so a HEAD,
    // index or worktree change that landed while this build queued is seen by it. It runs in a
    // scoped worker beside the store work, so its git subprocess pair is not waited for in series;
    // the worker is joined only after the graph, its stored copy, the aggregate and the guard are
    // released, and the scope joins it on every path out, so none outlives this call. The worker
    // starts after the graph was read, so a source change made while it was read is not covered by
    // the observation: the tree is digest-scanned again after the join and a different source hash
    // refuses the seal. Any error before the commit puts a set-aside store back.
    let root_text = root.to_string_lossy().into_owned();
    let observation_for = |git: Option<&crate::git_source_observation::GitSourceObservation>| {
        json!({
            "sourceClock": request.input.get("sourceClock").cloned().unwrap_or(Value::Null),
            "eventKind": request.input.get("eventKind").cloned().unwrap_or(Value::Null),
            "paths": request.input.get("paths").cloned().unwrap_or_else(|| json!([])),
            "head": git.map(|observation| observation.head.clone()),
            "dirty": git.map(|observation| observation.dirty),
            "statusDigest": git.map(|observation| observation.status_digest.clone()),
            "sealedAtUnixMs": now_unix_ms(),
        })
    };
    let (summary, quarantined_to) = std::thread::scope(
        |scope| -> Result<(BuildSummary, Option<PathBuf>), BlueprintError> {
            // A worker that cannot be launched is not an error: the same observation is taken in
            // line at the join point, after the guard is released.
            // A panic is caught at the worker boundary and reported through the join, so an early
            // return that never joins the worker cannot make the scope itself panic.
            let observer = std::thread::Builder::new()
                .name("blueprint-git-observation".into())
                .spawn_scoped(scope, || {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        crate::git_source_observation::git_source_observation(&root_text)
                    }))
                    .map_err(|_| ())
                })
                .ok();
            // Named snapshots are records, not derived rows: they are read before the old store is
            // set aside and written back into the new one (01.1).
            let carried_snapshots = if matches!(
                verified_reason,
                VerifiedConstructionReason::IncompatibleGeneration
                    | VerifiedConstructionReason::NewerSchema
            ) && db_path.exists()
            {
                store::read_named_snapshots(db_path)
            } else {
                Vec::new()
            };
            let quarantined_to = quarantine_unusable_store(db_path, verified_reason)?;
            trace.quarantined(quarantined_to.as_deref());
            // Everything from here to the commit runs in one closure that owns the connection and
            // the transaction, so both are dropped when it returns, error or not, before a
            // set-aside store is put back over the file they held.
            let staged = (|| -> Result<BuildSummary, BlueprintError> {
                let mut connection = open_store(db_path)?;
                // Nothing between the graph build and the store write observed
                // cancellation; a shutdown firing during the SQLite write otherwise
                // stays invisible until the next checkpoint.
                context.check()?;
                // The whole generation is staged in this one transaction with a placeholder
                // observation no row, summary or reader depends on, and nothing is published
                // until the commit below carries the observed seal with it.
                let pending = json!({
                    "sourceClock": Value::Null, "eventKind": Value::Null, "paths": [],
                    "head": Value::Null, "dirty": true, "statusDigest": WHOLE_GRAPH_PENDING_DIGEST,
                    "sealedAtUnixMs": now_unix_ms(),
                });
                let transaction = connection
                    .transaction()
                    .map_err(|error| store_error(error.into()))?;
                let stored = to_store_generation(&graph, pending, &source_aggregate);
                store::save_generation_in(&transaction, &stored, |transaction| {
                    write_surface_and_refs(transaction, root, &graph, context)
                })
                .map_err(store_error)?;
                drop(stored);
                store::restore_named_snapshots(&transaction, &carried_snapshots)
                    .map_err(store_error)?;
                store::write_scope_skips_on(&transaction, &generation_id, &graph.scope_skips)
                    .map_err(store_error)?;
                // Gap 2 (lane STORE2): populate `generation_leaf` from the just-written
                // `files` table so snapshot/changes leaf identity comes from the same
                // table legacy's `identityFromStore` reads (`generation_leaf WHERE
                // kind='file'`), instead of native callers reading `files` directly.
                rebuild_leaf_ledger(&transaction)?;
                // The legacy build publishes generated human docs after its graph/store
                // commit. Native builds have the same side effect through the Rust port;
                // `lib_generated_docs` reads the just-published generation directly when
                // retired JSON projection files are absent. A docs conflict is a typed
                // successful result with fallback output, matching the legacy contract.
                let mut summary = BuildSummary {
                    state: "fresh",
                    source_hash: graph.source_hash.clone(),
                    complete: graph.complete,
                    truncation_reasons: json!(graph.truncation_reasons),
                    nodes: graph.nodes.len() as u64,
                    edges: graph.edges.len() as u64,
                    files: graph.files.len() as u64,
                    observation: Value::Null,
                };
                // The rows are staged: nothing below reads the graph, so free it and let the next
                // queued build start before this one joins its observation and commits.
                drop((graph, source_aggregate));
                drop(full_graph);
                let git_identity = match observer {
                    Some(worker) => {
                        let panicked = || {
                            BlueprintError::new(
                                "blueprint_build_failed",
                                "git source observation worker panicked",
                            )
                        };
                        worker
                            .join()
                            .map_err(|_| panicked())?
                            .map_err(|_| panicked())?
                    }
                    None => crate::git_source_observation::git_source_observation(&root_text),
                };
                // The observation was taken after the graph was read, so it cannot vouch for a
                // source change made while the graph was read. The tree is digest-scanned again
                // with the build's root and options, now that the observation is in hand, and a
                // different source hash refuses the seal: the status it would carry describes a
                // tree the staged graph is not of. Truncation is the build's own, as the same
                // options bound both scans.
                let rescanned = graph::scan_repository_digests_with_cancellation(
                    &canonical,
                    &options.scan,
                    &context.cancellation,
                )
                .map_err(|error| match error {
                    graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
                        BlueprintError::deadline()
                    }
                    graph::GraphError::Cancelled => BlueprintError::cancelled(),
                    error => BlueprintError::new("blueprint_build_failed", error.to_string()),
                })?;
                let observed_hash =
                    crate::refresh_view::SourceAggregate::from_files(&rescanned.files).hash();
                drop(rescanned);
                if observed_hash != summary.source_hash {
                    return Err(source_changed_during_build(
                        &summary.source_hash,
                        &observed_hash,
                    ));
                }
                context.check()?;
                let observation = observation_for(git_identity.as_ref());
                store::replace_source_observation(&transaction, &observation)
                    .map_err(store_error)?;
                context.check()?;
                // The last step that can fail: a commit that returns an error published nothing,
                // and nothing after it returns one, so a restore never meets committed data.
                transaction
                    .commit()
                    .map_err(|error| store_error(error.into()))?;
                drop(connection);
                summary.observation = observation;
                Ok(summary)
            })();
            match staged {
                Ok(summary) => Ok((summary, quarantined_to)),
                Err(error) => {
                    // The connection and transaction are gone, so the set-aside store goes back
                    // as it does after a failed batched build; the named snapshots it holds
                    // stay on disk and the next request rebuilds from it.
                    if let Some(quarantined) = quarantined_to.as_deref() {
                        restore_quarantined_store(quarantined, db_path).map_err(
                            |mut restore| {
                                restore.details = Some(Box::new(json!({
                                    "failedBuild": {"code": &error.code, "message": &error.message},
                                })));
                                restore
                            },
                        )?;
                        trace.quarantined(None);
                    }
                    Err(error)
                }
            }
        },
    )?;
    trace.stage("publish");
    finish_build(
        request,
        context,
        root,
        db_path,
        verified_reason,
        BuiltGeneration {
            generation_id: &generation_id,
            quarantined_to: quarantined_to.as_deref(),
            summary,
        },
        trace,
    )
}

/// A build whose tree changed while its graph was read: its staged rows are of a tree that is no
/// longer there, so nothing is sealed and the build can be asked for again.
pub(super) fn source_changed_during_build(expected: &str, observed: &str) -> BlueprintError {
    let mut error = BlueprintError::new(
        "blueprint_source_changed",
        "repository source changed while the generation was built; retry the build",
    );
    error.retryable = true;
    error.details = Some(Box::new(
        json!({"expectedSourceHash": expected, "observedSourceHash": observed}),
    ));
    error
}

pub(super) fn finish_build(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    verified_reason: VerifiedConstructionReason,
    built: BuiltGeneration<'_>,
    trace: &ConstructionTrace,
) -> Result<Value, BlueprintError> {
    let BuiltGeneration {
        generation_id,
        quarantined_to,
        summary,
    } = built;
    record_construction_event(
        root,
        request,
        verified_reason,
        db_path,
        trace,
        ConstructionEvent {
            phase: "succeeded",
            generation: Some(generation_id),
            quarantined_to,
            error: None,
        },
    )?;
    if let Some(graph) = db_path.parent() {
        crate::graph_dir::record_volume(root, graph);
        crate::graph_dir::remove_replaced_stores(graph, &mut Default::default());
    }
    context.check()?;
    // Generated human docs (`docs/` + README pointer) mutate the user's working
    // tree, so they are opt-in (`generateDocs: true`); a default build only
    // writes Blueprint's own store under `.agent/`.
    let generate_docs_requested = request
        .input
        .get("generateDocs")
        .or_else(|| request.input.get("generate-docs"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if generate_docs_requested {
        // The product doc is written from the stored claims, so they are projected first. A
        // projection that fails is reported by the answer's `documentProjection` below.
        let _ = ensure_document_projection(root, db_path, context);
    }
    let docs_value = if generate_docs_requested {
        let docs_options = crate::lib_generated_docs::GenerateDocsOptions {
            no_readme_link: request
                .input
                .get("noReadmeLink")
                .or_else(|| request.input.get("no-readme-link"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            dry_run: request
                .input
                .get("docsDryRun")
                .or_else(|| request.input.get("docs-dry-run"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        // Docs generation is a bounded but uncancellable phase; at least refuse
        // to enter it once shutdown has been requested.
        context.check()?;
        let docs_result = crate::lib_generated_docs::generate_docs(root, docs_options)
            .map_err(|error| BlueprintError::new("blueprint_docs_failed", error.to_string()))?;
        json!({
            "mode": docs_result.mode,
            "conflicts": docs_result.conflicts,
            "wrote": docs_result.wrote,
            "fallback": docs_result.fallback,
            "readme": docs_result.readme.map(|mode| json!({"mode": match mode {
                crate::lib_generated_docs::ReadmePointerMode::Absent => "absent",
                crate::lib_generated_docs::ReadmePointerMode::Created => "created",
                crate::lib_generated_docs::ReadmePointerMode::Updated => "updated",
            }})),
            "retired": docs_result.retired,
            "plan": docs_result.plan.iter().map(|file| json!({
                "path": file.path,
                "action": match file.action {
                    crate::lib_generated_docs::DocAction::Created => "created",
                    crate::lib_generated_docs::DocAction::Changed => "changed",
                    crate::lib_generated_docs::DocAction::Unchanged => "unchanged",
                    crate::lib_generated_docs::DocAction::Removed => "removed",
                },
            })).collect::<Vec<_>>(),
        })
    } else {
        json!({"mode": "skipped", "conflicts": [], "wrote": [], "fallback": [], "readme": null, "retired": [], "plan": []})
    };
    context.check()?;
    bounded_generation_response(
        request,
        json!({
            "schemaVersion": 1,
            "operation": request.method.as_str(),
            "state": summary.state,
            "generationId": generation_id,
            "repoRoot": root.to_string_lossy(),
            "storePath": db_path.to_string_lossy(),
            "sourceHash": summary.source_hash,
            "complete": summary.complete,
            "truncationReasons": summary.truncation_reasons,
            "counts": {"nodes": summary.nodes, "edges": summary.edges, "files": summary.files},
            "sourceClock": request.input.get("sourceClock").cloned().unwrap_or(Value::Null),
            "eventKind": request.input.get("eventKind").cloned().unwrap_or(Value::Null),
            "sourceObservation": summary.observation,
            "docsResult": docs_value,
        }),
    )
}

/// Fill `files.surface_hash` and `files.surface_symbols` (02.1) and the raw reference rows (`refs`, 02.6) for every code file
/// of a complete build, inside the transaction that publishes the graph. Each file is read once
/// and only when its bytes still match the digest the graph was built from, so a file edited since
/// the scan keeps a NULL hash (a changed surface) and no rows. Memory holds one file's nodes at a
/// time. A cancelled request stops early; what is missing reads as a changed surface.
pub(super) fn write_surface_and_refs(
    connection: &rightkit_db::rusqlite::Connection,
    root: &Path,
    graph: &GraphGeneration,
    context: &RequestContext,
) -> Result<(), StoreError> {
    let mut node_indexes: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut digests: HashMap<&str, &str> = HashMap::new();
    for (index, node) in graph.nodes.iter().enumerate() {
        let Some(path) = node.path.as_deref() else {
            continue;
        };
        if node.kind == "file" {
            if let Some(digest) = node
                .evidence
                .first()
                .and_then(|evidence| evidence.get("contentHash"))
                .and_then(Value::as_str)
            {
                digests.insert(path, digest);
            }
        } else {
            node_indexes.entry(path).or_default().push(index);
        }
    }
    let mut resolved_names: HashMap<&str, std::collections::BTreeSet<String>> = HashMap::new();
    for edge in graph
        .edges
        .iter()
        .filter(|edge| edge.kind == "CALLS" && edge.target.is_some())
    {
        let first = edge.evidence.first();
        if let (Some(path), Some(name)) = (
            first
                .and_then(|evidence| evidence.get("path"))
                .and_then(Value::as_str),
            first
                .and_then(|evidence| evidence.get("callName"))
                .and_then(Value::as_str),
        ) {
            resolved_names
                .entry(path)
                .or_default()
                .insert(name.to_owned());
        }
    }
    let mut paths: Vec<&str> = digests
        .keys()
        .copied()
        .filter(|path| graph::is_code_path(path))
        .collect();
    paths.sort_unstable();
    for path in paths {
        if context.cancellation.is_cancelled() {
            break;
        }
        let absolute = root.join(path);
        let too_large = fs::metadata(&absolute)
            .map(|metadata| metadata.len() > MAX_SOURCE_FILE_BYTES)
            .unwrap_or(true);
        if too_large {
            continue;
        }
        let Ok(bytes) = fs::read(&absolute) else {
            continue;
        };
        if normalize_digest(&crate::identity::content_digest(&bytes))
            != normalize_digest(digests[path])
        {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let nodes: Vec<crate::model::GraphNode> = node_indexes
            .get(path)
            .map(|indexes| {
                indexes
                    .iter()
                    .map(|index| graph.nodes[*index].clone())
                    .collect()
            })
            .unwrap_or_default();
        let snapshot = crate::surface_hash::compute(path, &nodes, Some(text.as_ref()));
        connection.execute(
            "UPDATE files SET surface_hash = ?1, surface_symbols = ?2 WHERE path = ?3",
            rightkit_db::rusqlite::params![snapshot.hash, snapshot.stored_symbols(), path],
        )?;
        crate::ref_rows::apply_ref_update(
            connection,
            path,
            &crate::ref_rows::RefUpdate {
                rows: crate::ref_rows::extract_refs(path, &text),
                resolved_names: resolved_names.get(path).cloned().unwrap_or_default(),
            },
        )?;
    }
    Ok(())
}

/// Sets an unusable store aside as `<db>.corrupt-<unix-ms>` (unreadable store) or
/// `<db>.replaced-<unix-ms>` (newer or incompatible schema, which is never labelled corrupt,
/// MDP-011/MDP-047) (main file and sidecars; nothing is deleted here) and returns where it went.
/// Either is deleted once a later build has published (`finish_build`) unless it cannot be read or
/// holds a named snapshot the new store lacks. The caller's request id and the verified
/// reason are recorded in `full-constructions.jsonl`.
pub(super) fn quarantine_unusable_store(
    db_path: &Path,
    reason: VerifiedConstructionReason,
) -> Result<Option<PathBuf>, BlueprintError> {
    if !matches!(
        reason,
        VerifiedConstructionReason::UnrecoverableCorruption
            | VerifiedConstructionReason::NewerSchema
            | VerifiedConstructionReason::IncompatibleGeneration
    ) || !db_path.exists()
    {
        return Ok(None);
    }
    let options = match reason {
        VerifiedConstructionReason::UnrecoverableCorruption => {
            rightkit_db::QuarantineOptions::default()
        }
        _ => rightkit_db::QuarantineOptions {
            name: rightkit_db::QuarantineStamp::Custom(|at| {
                let millis = at
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_millis())
                    .unwrap_or_default();
                format!(".replaced-{millis}")
            }),
            ..rightkit_db::QuarantineOptions::default()
        },
    };
    rightkit_db::quarantine_database_opts(db_path, &options)
        .map(Some)
        .map_err(|error| {
            BlueprintError::new("blueprint_store_quarantine_failed", error.to_string())
        })
}

pub(super) fn construction_lease_options() -> rightkit_fs::LeaseOptions {
    rightkit_fs::LeaseOptions::new(BUILD_LEASE_TTL).label("repo-graph construction")
}

pub(super) fn construction_in_progress(holder: &rightkit_fs::LeaseInfo) -> BlueprintError {
    let mut error = BlueprintError::new(
        "blueprint_construction_in_progress",
        format!(
            "process {} is already building this repository's graph",
            holder.pid
        ),
    );
    error.details = Some(Box::new(json!({"holderPid": holder.pid})));
    error
}

pub(super) fn lease_failed(error: impl std::fmt::Display) -> BlueprintError {
    BlueprintError::new("blueprint_construction_lease_failed", error.to_string())
}

/// The live holder of the build lease beside the store at `db_path`, while a build runs.
pub(super) fn live_construction_holder(
    db_path: &Path,
) -> Result<Option<rightkit_fs::LeaseInfo>, BlueprintError> {
    rightkit_fs::Lease::peek(&db_path.with_file_name(CONSTRUCTION_LEASE_FILE))
        .map(|record| {
            record.filter(|holder| {
                holder.label != crate::graph_dir::PRUNE_LEASE_LABEL
                    && !holder.staleness().is_stale()
            })
        })
        .map_err(lease_failed)
}

/// Whether a request of this method reads the stored generation, so that an absent or unreadable
/// store may be a build that has not yet published its seed.
pub(super) fn reads_stored_generation(method: Operation) -> bool {
    matches!(
        method,
        Operation::Embed
            | Operation::FindingsGet
            | Operation::FindingsExplain
            | Operation::FindingsEvidencePack
            | Operation::FindingsBaselineCapture
            | Operation::FindingsBaselineList
            | Operation::FindingsSarif
            | Operation::DocumentTruth
            | Operation::SnapshotGet
            | Operation::SnapshotList
            | Operation::Changes
            | Operation::Search
            | Operation::Resolve
            | Operation::Recall
            | Operation::Expand
            | Operation::Impact
            | Operation::Path
            | Operation::Architecture
            | Operation::Neighborhood
            | Operation::Traverse
            | Operation::FreshnessObserve
            | Operation::FreshnessBarrier
            | Operation::FreshnessReconcile
            | Operation::FreshnessOverlay
            | Operation::Export
    )
}

/// Whether the store at `db_path` holds a committed generation whose envelope can be read: the
/// same test `status` applies before it reports a generation. A store that is absent, has no
/// schema, has no envelope row, or holds a partly written envelope is not readable.
pub(super) fn committed_generation_readable(db_path: &Path) -> bool {
    db_path.exists()
        && store::open_store_read_only(db_path)
            .ok()
            .and_then(|connection| store::read_generation_envelope(&connection).ok().flatten())
            .is_some_and(|envelope| graph_metadata_from_envelope(envelope).is_ok())
}

/// A read that failed for want of a readable generation, while a live holder owns the construction
/// lease, is answered as that build in flight (`blueprint_construction_in_progress`), as `status`
/// answers `building`. Every other failure is returned unchanged: a readable committed generation
/// (an earlier one included) keeps its own answer, and with no live holder, or a lease that cannot
/// be read, the missing or corrupt refusal stands. Nothing is written.
pub(super) fn report_build_in_flight(db_path: &Path, error: BlueprintError) -> BlueprintError {
    if error.code != "blueprint_store_missing" && error.code != "blueprint_store_corrupt" {
        return error;
    }
    if committed_generation_readable(db_path) {
        return error;
    }
    match live_construction_holder(db_path) {
        Ok(Some(holder)) => construction_in_progress(&holder),
        _ => error,
    }
}

/// No reader answers from a batched build's seed: `blueprint_construction_in_progress` while its
/// builder holds the lease, `blueprint_store_missing` once it is gone, as before any build.
pub(crate) fn refuse_build_seed(
    db_path: &Path,
    observation: Option<&Value>,
) -> Result<(), BlueprintError> {
    if !is_build_seed(observation) {
        return Ok(());
    }
    Err(match live_construction_holder(db_path)? {
        Some(holder) => construction_in_progress(&holder),
        None => BlueprintError::new(
            "blueprint_store_missing",
            "the last build of this repository's graph did not finish; a refresh builds it again",
        ),
    })
}

pub(super) fn construction_receipts_path(root: &Path) -> PathBuf {
    crate::graph_dir::graph_dir(root).join("full-constructions.jsonl")
}

pub(super) fn append_construction_row(path: &Path, record: &Value) -> Result<(), BlueprintError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            BlueprintError::new("blueprint_construction_receipt_failed", error.to_string())
        })?;
    }
    let mut line = record.to_string().into_bytes();
    line.push(b'\n');
    rightkit_fs::append_record(
        path,
        &line,
        rightkit_fs::AppendOptions::default().durable(false),
    )
    .map(|_| ())
    .map_err(|error| {
        BlueprintError::new("blueprint_construction_receipt_failed", error.to_string())
    })
}

/// Marks every construction that began in a process that is gone and never wrote a terminal row as
/// `abandoned`, so a killed build leaves a reason on disk. Its stage and elapsed time are the last
/// `progress` row the dead process wrote and the span up to it, not the time of this sweep. A row from this process or from a live
/// one is left alone: its build may still be running. It runs once per repository for each
/// process, on that process's first request for it that finds the build lease free, and holds the
/// lease while it reads and writes the file, so no other sweep or construction appends meanwhile.
/// It keeps the rows of the last `CONSTRUCTION_RECEIPTS_KEPT` constructions, rewriting the file
/// through a temporary file and a rename when there are more.
pub(super) fn record_abandoned_constructions(root: &Path) {
    static SWEPT: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    let swept = SWEPT.get_or_init(Mutex::default);
    if swept
        .lock()
        .map(|swept| swept.contains(root))
        .unwrap_or(true)
    {
        return;
    }
    let path = construction_receipts_path(root);
    if !path.is_file() {
        if let Ok(mut swept) = swept.lock() {
            swept.insert(root.to_path_buf());
        }
        return;
    }
    let lease = crate::graph_dir::graph_dir(root).join(CONSTRUCTION_LEASE_FILE);
    let Ok(rightkit_fs::Acquire::Acquired(_held)) =
        rightkit_fs::Lease::try_acquire(&lease, &construction_lease_options())
    else {
        return;
    };
    if let Ok(mut swept) = swept.lock() {
        swept.insert(root.to_path_buf());
    }
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    let mut rows: Vec<Value> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let finished: HashSet<&str> = rows
        .iter()
        .filter(|row| {
            matches!(
                row.get("phase").and_then(Value::as_str),
                Some("succeeded" | "failed" | "abandoned")
            )
        })
        .filter_map(|row| row.get("constructionId").and_then(Value::as_str))
        .collect();
    let own = std::process::id();
    let mut abandoned = Vec::new();
    for row in &rows {
        if row.get("phase").and_then(Value::as_str) != Some("started") {
            continue;
        }
        let Some(id) = row.get("constructionId").and_then(Value::as_str) else {
            continue;
        };
        let Some(pid) = row
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
        else {
            continue;
        };
        if finished.contains(id) || pid == own || rightkit_fs::process_alive(pid) {
            continue;
        }
        let began = row.get("startedAtUnixMs").and_then(Value::as_u64);
        let last_seen = rows.iter().rfind(|seen| {
            seen.get("phase").and_then(Value::as_str) == Some("progress")
                && seen.get("constructionId").and_then(Value::as_str) == Some(id)
        });
        let stage = last_seen
            .and_then(|seen| seen.get("stage").cloned())
            .unwrap_or_else(|| json!("scan"));
        let last_seen_ms = last_seen
            .and_then(|seen| seen.get("atUnixMs").and_then(Value::as_u64))
            .or(began);
        let record = json!({
            "schemaVersion":1,"phase":"abandoned","constructionId":id,"pid":pid,
            "caller":row.get("caller").cloned().unwrap_or(Value::Null),
            "verifiedReason":row.get("verifiedReason").cloned().unwrap_or(Value::Null),
            "evidence":row.get("evidence").cloned().unwrap_or(Value::Null),
            "resultingGeneration":Value::Null,
            "stage":stage,
            "error":{"code":"construction_abandoned","message":"the process that began this construction ended before it wrote a result"},
            "elapsedMs":began.zip(last_seen_ms).map(|(began, seen)| seen.saturating_sub(began)),
            "lastSeenUnixMs":last_seen_ms,
            "observedAtUnixMs":now_unix_ms(),
            "startedAtUnixMs":began,
        });
        let _ = append_construction_row(&path, &record);
        abandoned.push(record);
    }
    rows.extend(abandoned);
    let mut seen = HashSet::new();
    let constructions: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.get("constructionId").and_then(Value::as_str))
        .filter(|id| seen.insert(*id))
        .collect();
    if constructions.len() <= CONSTRUCTION_RECEIPTS_KEPT {
        return;
    }
    let kept: HashSet<&str> = constructions[constructions.len() - CONSTRUCTION_RECEIPTS_KEPT..]
        .iter()
        .copied()
        .collect();
    let mut text = String::new();
    for row in rows.iter().filter(|row| {
        row.get("constructionId")
            .and_then(Value::as_str)
            .is_some_and(|id| kept.contains(id))
    }) {
        text.push_str(&row.to_string());
        text.push('\n');
    }
    let _ = rightkit_fs::atomic_write_private(&path, text.as_bytes());
}

pub(super) fn record_construction_event(
    root: &Path,
    request: &BlueprintRequest,
    reason: VerifiedConstructionReason,
    db_path: &Path,
    trace: &ConstructionTrace,
    event: ConstructionEvent<'_>,
) -> Result<(), BlueprintError> {
    let ConstructionEvent {
        phase,
        generation,
        quarantined_to,
        error,
    } = event;
    let evidence = match reason {
        VerifiedConstructionReason::GraphMissing => {
            json!({"storePath":db_path,"storeExisted":false})
        }
        VerifiedConstructionReason::UnrecoverableCorruption => {
            json!({"storePath":db_path,"storeExisted":true,"generationReadable":false,"quarantinedTo":quarantined_to})
        }
        VerifiedConstructionReason::IncompatibleGeneration => {
            json!({"storePath":db_path,"storeExisted":true,"incompatibleGeneration":true,"supportedGraphSchema":graph::GRAPH_SCHEMA_VERSION,"quarantinedTo":quarantined_to})
        }
        VerifiedConstructionReason::NewerSchema => {
            json!({"storePath":db_path,"storeExisted":true,"newerSchema":true,"supportedSchema":crate::migrations::SCHEMA_VERSION,"quarantinedTo":quarantined_to})
        }
    };
    let receipts = construction_receipts_path(root);
    if phase == "started" {
        *trace.receipts.borrow_mut() = Some(receipts.clone());
    }
    let elapsed_ms = u64::try_from(trace.started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let record = json!({
        "schemaVersion":1,"phase":phase,"constructionId":trace.id,"pid":std::process::id(),
        "caller":{"requestId":request.request_id,"operation":request.method.as_str()},
        "verifiedReason":reason.code(),"evidence":evidence,"resultingGeneration":generation,
        "stage":trace.stage.get(),"elapsedMs":elapsed_ms,
        "error":error.map(|error| json!({"code":error.code,"message":error.to_string()})),
        "startedAtUnixMs":now_unix_ms().saturating_sub(elapsed_ms),
    });
    append_construction_row(&receipts, &record)
}
