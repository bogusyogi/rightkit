//! Incremental refresh: digests, batching and staged publication.
use super::*;

pub(super) fn parse_event_kind(request: &BlueprintRequest) -> Option<EventKind> {
    let name = request
        .input
        .get("eventKind")
        .and_then(Value::as_str)
        .unwrap_or("modify")
        .to_ascii_lowercase();
    match name.as_str() {
        "create" => Some(EventKind::Create),
        "modify" | "changed" => Some(EventKind::Modify),
        "delete" => Some(EventKind::Delete),
        "repair" => Some(EventKind::Repair),
        "rename" => Some(EventKind::Rename),
        _ => None,
    }
}

pub(super) fn request_source_clock(request: &BlueprintRequest) -> i64 {
    request
        .input
        .get("sourceClock")
        .and_then(Value::as_u64)
        .and_then(|clock| i64::try_from(clock).ok())
        .unwrap_or(0)
}

/// Paths whose stored content hash differs from the scanned one, or that exist on one side only.
pub(super) fn digest_delta(
    stored: &[(String, String)],
    files: &[graph::FileRecord],
) -> Vec<String> {
    let strip = |hash: &str| -> String { hash.strip_prefix("xxh128:").unwrap_or(hash).to_owned() };
    let before: HashMap<&str, String> = stored
        .iter()
        .map(|(path, hash)| (path.as_str(), strip(hash)))
        .collect();
    let after: HashMap<&str, String> = files
        .iter()
        .map(|file| (file.path.as_str(), strip(&file.content_hash)))
        .collect();
    let mut paths = before
        .keys()
        .chain(after.keys())
        .copied()
        .collect::<Vec<_>>();
    paths.sort_unstable();
    paths.dedup();
    paths
        .into_iter()
        .filter(|path| before.get(path) != after.get(path))
        .map(str::to_owned)
        .collect()
}

/// A stored file the walk may not read keeps what the graph knows of it. Dropping it would lose it
/// until its next edit, for the watcher saw no change.
pub(super) fn keep_unread_files(
    root: &Path,
    stored: &[(String, String)],
    scan: &mut graph::ScanReport,
) {
    let kept: Vec<graph::FileRecord> = {
        let read: HashSet<&str> = scan.files.iter().map(|file| file.path.as_str()).collect();
        stored
            .iter()
            .filter(|(path, _)| !read.contains(path.as_str()) && scan.could_not_read(path))
            .map(|(path, hash)| identity_file_record(root, path, hash))
            .collect()
    };
    if !kept.is_empty() {
        scan.files.extend(kept);
        scan.files.sort_by(|a, b| a.path.cmp(&b.path));
    }
}

/// True for a file that is there and that this user may not read.
pub(super) fn read_denied(path: &Path) -> bool {
    !path.is_dir() && fs::File::open(path).is_err_and(|error| crate::watch::refused(&error))
}

/// A file record that carries identity only: path and stored hash, no bytes.
pub(super) fn identity_file_record(root: &Path, path: &str, digest: &str) -> graph::FileRecord {
    graph::FileRecord {
        absolute_path: root.join(path),
        path: path.to_owned(),
        bytes: Vec::new(),
        text: None,
        size: 0,
        semantic_content_hash: digest.to_owned(),
        content_hash: digest.to_owned(),
    }
}

pub(super) fn identity_symbol_stub(
    id: String,
    name: String,
    path: String,
    labels: Vec<String>,
) -> crate::model::GraphNode {
    crate::model::GraphNode {
        id,
        kind: "symbol".into(),
        path: Some(path),
        name: Some(name),
        generation_id: String::new(),
        evidence: if labels.is_empty() {
            Vec::new()
        } else {
            vec![json!({ "labels": labels })]
        },
    }
}

pub(super) fn identity_file_stub(path: &str) -> crate::model::GraphNode {
    crate::model::GraphNode {
        id: format!("file:{path}"),
        kind: "file".into(),
        path: Some(path.to_owned()),
        name: None,
        generation_id: String::new(),
        evidence: Vec::new(),
    }
}

/// Apply one change set by rebuilding only the changed files and the files that reference them.
/// The stored graph is read through path and edge indexes (`RefreshView`) and the delta is
/// written in one transaction; the whole generation is never materialised (#635). Untouched
/// source rows keep their content hashes and never pass through a provider.
pub(super) fn incremental_refresh_with_repair(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let log = PhaseLog::new(request);
    // One refresh holds one bounded working set at a time, whichever repository it is for.
    let refresh = crate::memory::refresh_guard();
    let outcome = incremental_refresh_locked(request, context, root, db_path, &log);
    drop(refresh);
    match outcome {
        // An event that changed and persisted nothing leaves its live Git observation for here,
        // where no refresh working set is held, so it never queues unrelated refreshes behind Git.
        Ok(response) if response.get(DEFERRED_OBSERVATION).is_some() => {
            complete_deferred_observation(request, context, root, response)
        }
        other => other,
    }
}

/// Fill the Git fields of a deferred no-op response with a fresh canonical observation, then bound
/// it. Nothing was persisted for this event, so the stored generation is the answer and only the
/// report of the live source state is read here. The deadline and cancellation are checked before
/// the Git command, and the seal time is taken after it, as the in-guard no-op response does.
pub(super) fn complete_deferred_observation(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    mut response: Value,
) -> Result<Value, BlueprintError> {
    context.check()?;
    let observation =
        crate::git_source_observation::git_source_observation(&root.to_string_lossy());
    if let Value::Object(object) = &mut response {
        object.remove(DEFERRED_OBSERVATION);
        if let Some(Value::Object(sealed)) = object.get_mut("sourceObservation") {
            sealed.insert(
                "head".into(),
                json!(observation.as_ref().map(|value| value.head.clone())),
            );
            sealed.insert(
                "dirty".into(),
                json!(observation.as_ref().map(|value| value.dirty)),
            );
            sealed.insert(
                "statusDigest".into(),
                json!(observation
                    .as_ref()
                    .map(|value| value.status_digest.clone())),
            );
            sealed.insert("sealedAtUnixMs".into(), json!(now_unix_ms()));
        }
    }
    bounded_generation_response(request, response)
}

pub(super) fn incremental_refresh_locked(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    log: &PhaseLog<'_>,
) -> Result<Value, BlueprintError> {
    let mut pending = request
        .input
        .get("paths")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let head_marker = pending
        .iter()
        .any(|path| path.as_str() == Some(".git/HEAD"));
    if head_marker {
        pending.clear();
    }
    let unsupported = |reason: &str| {
        let mut error = BlueprintError::new("blueprint_incremental_unsupported", reason);
        error.details = Some(Box::new(
            json!({"preservedGeneration": true, "pendingChanges": pending.clone()}),
        ));
        error
    };
    context.check()?;
    // Dependents an earlier batched refresh left pending are repaired before anything new is
    // applied, so an interrupted run finishes what it committed (bogusyogi/rightkit#2014).
    if db_path.exists() {
        let mut resume_skipped = 0u64;
        repair_pending_dependents(
            request,
            context,
            root,
            db_path,
            RepairStamp::Stored,
            &mut resume_skipped,
        )?;
    }
    let mut view = RefreshView::open(db_path)?;
    if !view.staged_refresh_paths()?.is_empty() {
        // A staged refresh that did not finish rolled back with its transaction; only its label
        // is left, and the changes it carried are rediscovered below from the stored hashes.
        drop(view);
        clear_abandoned_staged_label(db_path)?;
        view = RefreshView::open(db_path)?;
    }
    let stored = view.envelope()?;
    if !stored.complete {
        return Err(unsupported("existing generation is incomplete"));
    }
    let (stored_nodes, stored_edges, stored_files) = view.counts()?;
    log.mark("load", stored_nodes.saturating_add(stored_edges));
    context.check()?;
    // Watcher and explicit callers already identify the changed paths. Keep
    // this path-scoped branch ahead of discovery so a known event never walks
    // the repository just to rediscover the event it supplied.
    // Discovery decides when the scan would leave out a named file the store holds.
    if !pending.is_empty() && !names_left_out_source(request, root, &view, &pending)? {
        return incremental_partial(
            request,
            context,
            root,
            db_path,
            RefreshBase { view, stored },
            Change::Explicit(pending.clone()),
            RefreshMode::Whole,
        );
    }
    // HEAD moved (02.4): the changed paths come from `git diff` plus the dirty list, so a
    // commit of a few files never walks the tree. Full discovery below runs only when Git
    // cannot answer completely.
    if let Some((changed, files)) = head_move_delta(root, &stored, &view, context)? {
        if !changed.is_empty() {
            return incremental_partial(
                request,
                context,
                root,
                db_path,
                RefreshBase { view, stored },
                Change::Discovered {
                    paths: changed,
                    files,
                    repair: HashSet::new(),
                },
                RefreshMode::Whole,
            );
        }
    }
    let mut scan = graph::scan_repository_digests_with_cancellation(
        root,
        &graph::ScanOptions::default(),
        &context.cancellation,
    )
    .map_err(|error| match error {
        graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
            BlueprintError::deadline()
        }
        graph::GraphError::Cancelled => BlueprintError::cancelled(),
        error => BlueprintError::new("blueprint_refresh_scan_failed", error.to_string()),
    })?;
    log.mark("scan", scan.files.len() as u64);
    store::write_scope_skips(db_path, &stored.generation_id, &scan.scope_skips)
        .map_err(store_error)?;
    if scan.traversal_truncated || scan.file_limit_reached {
        return Err(unsupported("change discovery is incomplete"));
    }
    let stored_hashes = view.file_hashes()?;
    keep_unread_files(root, &stored_hashes, &mut scan);
    // The event's own paths are named first: past the cap, the watcher is not told of the rest.
    let own: Vec<String> = pending
        .iter()
        .chain(request.input.get("renameTo"))
        .filter_map(Value::as_str)
        .map(graph::normalize_path)
        .collect();
    let mut unread: Vec<&str> = scan.unread().collect();
    unread.sort_by_key(|entry| {
        !own.iter()
            .any(|path| graph::at_or_under(path, entry) || graph::at_or_under(entry, path))
    });
    let unread: Vec<String> = unread
        .into_iter()
        .take(MAX_UNREAD_PATHS)
        .map(str::to_owned)
        .collect();
    let changed = digest_delta(&stored_hashes, &scan.files);
    if parse_event_kind(request).is_none() {
        return Err(unsupported("event kind lacks incremental implementation"));
    }
    if !changed.is_empty() {
        return incremental_partial(
            request,
            context,
            root,
            db_path,
            RefreshBase { view, stored },
            Change::Discovered {
                paths: changed,
                files: scan.files,
                repair: HashSet::new(),
            },
            RefreshMode::Whole,
        )
        .map(|response| with_unread_paths(request, response, &unread));
    }
    let observation = crate::git_source_observation::git_source_observation(
        &root.to_string_lossy(),
    )
    .map(|value| {
        json!({
            "sourceClock": request.input.get("sourceClock"),
            "eventKind": request.input.get("eventKind"),
            "paths": request.input.get("paths"),
            "head": value.head,
            "dirty": value.dirty,
            "statusDigest": value.status_digest,
            "sealedAtUnixMs": now_unix_ms(),
        })
    });
    let metadata_changed = observation.as_ref().is_some_and(|live| {
        stored
            .observation
            .as_ref()
            .map(|sealed| {
                sealed.get("head") != live.get("head")
                    || sealed.get("dirty") != live.get("dirty")
                    || sealed.get("statusDigest") != live.get("statusDigest")
            })
            .unwrap_or(true)
    });
    if !metadata_changed {
        return bounded_generation_response(
            request,
            json!({
                "schemaVersion":1,"operation":request.method.as_str(),"state":"fresh","refreshMode":"incremental_noop",
                "generationId":stored.generation_id,"repoRoot":root.to_string_lossy(),"storePath":db_path.to_string_lossy(),
                "sourceHash":stored.source_hash,"complete":stored.complete,"truncationReasons":stored.truncation_reasons,
                "counts":{"nodes":stored_nodes,"edges":stored_edges,"files":stored_files},
                "sourceObservation":stored.observation.clone().unwrap_or(Value::Null)
            }),
        )
        .map(|response| with_unread_paths(request, response, &unread));
    }
    let observation =
        observation.ok_or_else(|| unsupported("git source observation unavailable"))?;
    drop(view);
    let mut connection = open_store(db_path)?;
    delta_store::apply_source_observation(
        &mut connection,
        &observation,
        request_source_clock(request),
    )
    .map_err(|error| delta_error(context, error))?;
    let status = post_apply_status(db_path)?;
    bounded_generation_response(
        request,
        json!({
            "schemaVersion": 1, "operation": request.method.as_str(), "state": "fresh",
            "refreshMode": "metadata", "generationId": status.generation_id,
            "repoRoot": root.to_string_lossy(), "storePath": db_path.to_string_lossy(),
            "sourceHash": status.source_hash, "complete": status.complete,
            "truncationReasons": status.truncation_reasons,
            "counts": {"nodes": status.nodes, "edges": status.edges, "files": status.files},
            "invalidatedPaths": [], "reusedFiles": status.files,
            "sourceObservation": status.source_observation,
        }),
    )
    .map(|response| with_unread_paths(request, response, &unread))
}

/// Name the files and folders the discovery could not read, so the service has the watcher look at
/// them again. Left out where the response has no room for it: the refresh itself succeeded.
pub(super) fn with_unread_paths(
    request: &BlueprintRequest,
    response: Value,
    unread: &[String],
) -> Value {
    if unread.is_empty() || !response.is_object() {
        return response;
    }
    let mut named = response.clone();
    named["unreadPaths"] = json!(unread);
    let fits = crate::api::BlueprintResponse::success(
        request.request_id.clone(),
        request.generation.clone(),
        named.clone(),
    )
    .validate(crate::api::Bounds::default())
    .is_ok();
    if fits {
        named
    } else {
        response
    }
}

pub(super) fn head_move_delta(
    root: &Path,
    stored: &StoredEnvelope,
    view: &RefreshView,
    context: &RequestContext,
) -> Result<Option<HeadMoveDelta>, BlueprintError> {
    let Some(observation) = stored.observation.as_ref() else {
        return Ok(None);
    };
    let indexed = observation
        .get("head")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let was_dirty = observation
        .get("dirty")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let Some(current) = crate::head_move::current_head(root) else {
        return Ok(None);
    };
    if indexed.is_empty() || indexed == current {
        return Ok(None);
    }
    let Some(changes) = crate::head_move::changed_paths_after_head_move(root, indexed, was_dirty)
    else {
        return Ok(None);
    };
    let stored_hashes = view.file_hashes()?;
    let known: HashSet<&str> = stored_hashes
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    let ignore = graph::RepoIgnore::for_root(root);
    let all = changes.all_paths();
    let mut files: Vec<graph::FileRecord> = stored_hashes
        .iter()
        .filter(|(path, _)| !all.contains(path))
        .map(|(path, hash)| identity_file_record(root, path, hash))
        .collect();
    for path in &changes.changed {
        context.check()?;
        if !known.contains(path.as_str()) && !ignore.admits_file(path) {
            continue;
        }
        if let Some(file) = stable_explicit_file(root, path)? {
            files.push(file);
        } else if read_denied(&root.join(path)) {
            // Full discovery keeps what is stored of it and reports it unread.
            return Ok(None);
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let changed = digest_delta(&stored_hashes, &files);
    Ok(Some((changed, files)))
}

/// Remove a staged-refresh label that no run is applying any more.
pub(super) fn clear_staged_label(db_path: &Path) -> Result<(), BlueprintError> {
    let connection = open_store(db_path)?;
    crate::store_delta::clear_staged_refresh(&connection)
        .map_err(|error| store_error(StoreError::Sqlite(error)))
}

/// Remove a staged-refresh label left by a run that ended, holding the construction lease while it
/// does. A label under a live construction lease belongs to a build still applying it: the refresh
/// is refused with `blueprint_construction_in_progress` and the label kept.
pub(super) fn clear_abandoned_staged_label(db_path: &Path) -> Result<(), BlueprintError> {
    let lease = db_path.with_file_name(CONSTRUCTION_LEASE_FILE);
    match rightkit_fs::Lease::try_acquire(&lease, &construction_lease_options()) {
        Ok(rightkit_fs::Acquire::Acquired(_held)) => clear_staged_label(db_path),
        Ok(rightkit_fs::Acquire::Held(holder))
            if holder.label == crate::graph_dir::PRUNE_LEASE_LABEL =>
        {
            clear_staged_label(db_path)
        }
        Ok(rightkit_fs::Acquire::Held(holder)) => Err(construction_in_progress(&holder)),
        Err(error) => Err(lease_failed(error)),
    }
}

/// Mark the generation complete in the transaction that publishes a batched build.
pub(super) fn seal_build_complete(
    connection: &rightkit_db::rusqlite::Connection,
) -> Result<(), BlueprintError> {
    let sqlite = |error| store_error(StoreError::Sqlite(error));
    let mut manifest = crate::store_delta::read_manifest(connection)
        .map_err(sqlite)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_corrupt",
                "persisted generation manifest is missing",
            )
        })?;
    let object = manifest.as_object_mut().ok_or_else(|| {
        BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted generation manifest is not an object",
        )
    })?;
    object.insert("complete".into(), json!(true));
    crate::store_delta::write_manifest(connection, &manifest).map_err(sqlite)
}

/// The bytes one partial refresh, and one refresh batch, may materialise: the smaller budget a
/// batched build sets on this thread, else the partial-refresh budget (lowered by
/// `REFRESH_BATCH_BYTES_ENV`).
pub(super) fn refresh_budget_bytes() -> u64 {
    static OVERRIDE: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    BUILD_BATCH_IN_FORCE.with(Cell::get).unwrap_or_else(|| {
        let lowered = *OVERRIDE.get_or_init(|| {
            std::env::var(REFRESH_BATCH_BYTES_ENV)
                .ok()
                .and_then(|value| value.trim().parse::<u64>().ok())
        });
        lowered
            .map(|bytes| bytes.max(crate::memory::ESTIMATED_BYTES_PER_ROW * 2))
            .map_or(crate::memory::PARTIAL_REFRESH_BYTE_BUDGET, |bytes| {
                bytes.min(crate::memory::PARTIAL_REFRESH_BYTE_BUDGET)
            })
    })
}

/// Whether a partial refresh of `rows` rows fits the budget in force on this thread: the
/// partial-refresh budget, or the smaller one a batched build sets.
pub(super) fn refresh_fits(rows: u64) -> bool {
    crate::memory::estimated_graph_bytes(rows) <= refresh_budget_bytes()
}

/// Apply a discovered delta that is too large for one partial refresh, over a graph too large for
/// a full build, as bounded batches of changed files. Each batch is a complete partial refresh
/// against the post-change file set (its own referrers and vanished-target reset), written into
/// one open transaction that later batches read through, so a batch sees the earlier ones and a
/// reader sees none of them: the whole delta publishes with one commit (02.3). Until then the
/// stored generation is untouched and its answers carry the `pending` label. A failure or deadline
/// rolls the whole delta back and the next refresh rediscovers it from the stored file hashes.
/// What the completed batches wrote is kept privately in `refresh-progress/` (see
/// `refresh_progress`), so the next attempt over the same generation applies that prefix again
/// instead of extracting it. The run holds the construction lease throughout and records one line
/// in `refresh-attempts.jsonl`. A batched first build keeps and resumes its progress the same way.
/// Deleted files go first so referrers of a deleted file are reset before later batches read them.
/// A batch whose own rows and referrers still exceed the budget fails with the typed error.
pub(super) fn incremental_batches(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    files: Vec<graph::FileRecord>,
    changed: Vec<String>,
    repair: HashSet<String>,
) -> Result<Value, BlueprintError> {
    let attempt = crate::refresh_progress::Attempt::begin(root, request);
    let trace = ConstructionTrace::begin();
    let leased = match live_construction_holder(db_path) {
        // A build of this process that waits for the refresh guard this refresh holds cannot
        // finish while this one waits for its lease.
        Ok(Some(holder)) if holder.pid == std::process::id() => {
            Err(construction_in_progress(&holder))
        }
        Ok(_) => trace.hold_build_lease(root, request, context),
        Err(error) => Err(error),
    };
    let outcome = leased.and_then(|()| {
        run_batches(
            request,
            context,
            root,
            db_path,
            RefreshDelta {
                files,
                changed,
                repair,
            },
            RefreshRun {
                trace: &trace,
                attempt: &attempt,
            },
        )
    });
    attempt.finish(outcome)
}

pub(super) fn run_batches(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    delta: RefreshDelta,
    run: RefreshRun<'_>,
) -> Result<Value, BlueprintError> {
    let RefreshDelta {
        files,
        changed,
        repair,
    } = delta;
    let batch_bytes = refresh_budget_bytes();
    run.attempt.reach("scan");
    let fingerprint = (
        crate::git_source_observation::git_source_observation(&root.to_string_lossy()),
        refresh_plan_digest(request, &files, &changed, &repair),
    );
    run.attempt.reach("plan");
    let after: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    // The change set arrives in no fixed order (the re-derived paths come from a hash set), and a
    // saved batch is only reusable when the next attempt cuts the same batches, so the order is
    // made a function of the paths alone. Deleted files stay first.
    let mut changed = changed;
    changed.sort_unstable();
    changed.dedup();
    changed.sort_by_key(|path| after.contains(path.as_str()));
    let mut batches: Vec<Vec<String>> = Vec::new();
    let mut batch_rows: Vec<u64> = Vec::new();
    {
        let view = RefreshView::open(db_path)?;
        let budget_rows = batch_bytes / crate::memory::ESTIMATED_BYTES_PER_ROW / 2;
        let mut current: Vec<String> = Vec::new();
        let mut rows = 0u64;
        for path in changed {
            context.check()?;
            let stored_rows = view.rows_for_path(&path)?;
            let cost = if stored_rows == 0 {
                NEW_FILE_ROW_ESTIMATE
            } else {
                stored_rows
            };
            if !current.is_empty() && rows.saturating_add(cost) > budget_rows {
                batches.push(std::mem::take(&mut current));
                batch_rows.push(rows);
                rows = 0;
            }
            rows = rows.saturating_add(cost);
            current.push(path);
        }
        if !current.is_empty() {
            batches.push(current);
            batch_rows.push(rows);
        }
    }
    let total = batches.len();
    let staged_paths: Vec<String> = batches.iter().flatten().cloned().collect();
    run.attempt.planned(total, staged_paths.len());
    if total == 0 {
        return Ok(Value::Null);
    }
    let log = PhaseLog::new(request);
    run.attempt.reach("stage");
    {
        let connection = open_store(db_path)?;
        crate::store_delta::write_staged_refresh(&connection, &staged_paths)
            .map_err(|error| store_error(StoreError::Sqlite(error)))?;
    }
    let published = stage_batches(
        request,
        context,
        root,
        db_path,
        StagePlan {
            files: &files,
            batches,
            batch_rows: &batch_rows,
            repair: &repair,
            log: &log,
            run: &run,
            fingerprint,
        },
    );
    let published = match published {
        Ok(done) => done,
        Err(error) => {
            // The stage rolled back; only its label is left.
            let _ = clear_staged_label(db_path);
            return Err(error);
        }
    };
    run.attempt.reach("repair");
    let mut response = finish_incremental(request, context, root, db_path, &log, published)?;
    if let Some(object) = response.as_object_mut() {
        object.insert("batches".into(), json!(total));
    }
    Ok(response)
}

/// Digest of what every batch of a refresh shares: this build and its extractors, the event, the
/// post-change file set by path (the resolvers ask which files exist), the hashes of the build
/// configuration files they read, the content hash of every file of the delta, and the repair set.
/// A batch's own files are also checked by hash on their own. The delta's hashes belong here
/// because a batch reads the current content of files outside it (framework intelligence reads
/// the other users of a shared domain from the post-change file set, including files of later
/// batches), so a saved batch is only valid while every file of the delta is as it was.
pub(super) fn refresh_plan_digest(
    request: &BlueprintRequest,
    files: &[graph::FileRecord],
    changed: &[String],
    repair: &HashSet<String>,
) -> String {
    let mut digest = crate::refresh_progress::PlanDigest::new();
    digest.field(env!("CARGO_PKG_VERSION"));
    digest.field(graph::PROVIDER_VERSION);
    digest.field(&graph::GRAPH_SCHEMA_VERSION.to_string());
    digest.field(&format!("{:?}", parse_event_kind(request)));
    let delta: HashSet<&str> = changed.iter().map(String::as_str).collect();
    let mut inputs: Vec<(&str, &str)> = files
        .iter()
        .map(|file| {
            let hash = if crate::static_provider::is_build_config_file(&file.path)
                || delta.contains(file.path.as_str())
            {
                file.content_hash.as_str()
            } else {
                ""
            };
            (file.path.as_str(), hash)
        })
        .collect();
    inputs.sort_unstable();
    for (path, hash) in inputs {
        digest.field(path);
        digest.field(hash);
    }
    let mut repair: Vec<&str> = repair.iter().map(String::as_str).collect();
    repair.sort_unstable();
    digest.field("repair");
    for path in repair {
        digest.field(path);
    }
    digest.finish()
}

/// Open the refresh's saved progress for the generation this stage began from. Progress that does
/// not belong to it is deleted. A failure leaves the refresh to run without saved progress.
pub(super) fn open_resume(
    root: &Path,
    stage: &Stage,
    attempt: &crate::refresh_progress::Attempt,
    fingerprint: RefreshFingerprint,
) -> Option<Resume> {
    let (observation, plan_digest) = fingerprint;
    let stored = match stage.view().envelope() {
        Ok(stored) => stored,
        Err(error) => {
            stderr_line!("blueprint refresh progress: base generation unreadable: {error}");
            return None;
        }
    };
    let (generation_id, sealed_at_unix_ms) = if is_build_seed(stored.observation.as_ref()) {
        (BATCHED_BUILD_SEED_DIGEST.to_owned(), None)
    } else {
        let sealed_at = stored
            .observation
            .as_ref()
            .and_then(|sealed| sealed.get("sealedAtUnixMs"))
            .and_then(Value::as_u64);
        (stored.generation_id, sealed_at)
    };
    let header = crate::refresh_progress::Header {
        format_version: crate::refresh_progress::FORMAT_VERSION,
        base_generation: crate::refresh_progress::BaseGeneration {
            generation_id,
            source_hash: stored.source_hash,
            sealed_at_unix_ms,
        },
        source_observation: observation.as_ref().map_or(Value::Null, |observed| {
            json!({"head": observed.head, "dirty": observed.dirty, "statusDigest": observed.status_digest})
        }),
        plan_digest,
    };
    match crate::refresh_progress::Progress::open(root, header) {
        Ok(progress) => {
            attempt.set_saved(progress.saved());
            Some(Resume {
                progress,
                observation,
            })
        }
        Err(message) => {
            stderr_line!("blueprint refresh progress: unavailable: {message}");
            None
        }
    }
}

/// Write a saved batch into the stage as the extraction would have, sealed with this request's
/// clock and observation. `false` when the saved record is unusable, before anything is written.
pub(super) fn reuse_saved_batch(
    request: &BlueprintRequest,
    context: &RequestContext,
    stage: &Stage,
    resume: &mut Resume,
    record: crate::refresh_progress::BatchRecord,
) -> Result<bool, BlueprintError> {
    let index = record.index;
    let mut output = record.output;
    let aggregate = match output.source_aggregate.as_ref() {
        None => None,
        Some(value) => match value
            .get("aggregate")
            .and_then(Value::as_str)
            .and_then(|hash| crate::refresh_view::SourceAggregate::from_value(value, hash))
        {
            Some(aggregate) => Some(aggregate),
            None => {
                resume.progress.reject(index);
                return Ok(false);
            }
        },
    };
    let clock = request_source_clock(request);
    let observation = delta_source_observation(request, resume.observation.as_ref());
    for delta in &mut output.deltas {
        delta.source_clock = Some(clock);
        delta.source_observation = Some(observation.clone());
    }
    let options = ApplyOptions {
        cancellation: Some(context.cancellation.clone()),
        dependent_repairs: output.dependent_repairs,
        ..ApplyOptions::default()
    };
    delta_store::apply_file_deltas_on(&stage.conn, &output.deltas, &options)
        .map_err(|error| delta_error(context, error))?;
    if let (Some(aggregate), false) = (&aggregate, output.deltas.is_empty()) {
        crate::refresh_view::write_source_aggregate(&stage.conn, aggregate)?;
    }
    stage.deferred.set(stage.deferred.get() + output.deferred);
    stage.invalidated.borrow_mut().extend(output.invalidated);
    Ok(true)
}

pub(super) fn stage_batches(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    plan: StagePlan<'_, '_, '_>,
) -> Result<Published, BlueprintError> {
    let StagePlan {
        files,
        batches,
        batch_rows,
        repair,
        log,
        run,
        fingerprint,
    } = plan;
    let total = batches.len();
    let stage = Stage::begin(db_path)?;
    let mut resume = open_resume(root, &stage, run.attempt, fingerprint);
    stage.capture.set(resume.is_some());
    let hashes: HashMap<&str, &str> = if resume.is_some() {
        files
            .iter()
            .map(|file| (file.path.as_str(), file.content_hash.as_str()))
            .collect()
    } else {
        HashMap::new()
    };
    let manifest_only = !repair.is_empty() && {
        let staged: Vec<&String> = batches.iter().flatten().collect();
        manifest_content_edit_only(&stage.view(), files, &staged, repair)
    };
    for (index, batch) in batches.into_iter().enumerate() {
        context.check()?;
        run.attempt.reach("batch");
        run.trace.heartbeat()?;
        let identity: Option<Vec<crate::refresh_progress::PathHash>> = resume.as_ref().map(|_| {
            batch
                .iter()
                .map(|path| crate::refresh_progress::PathHash {
                    path: path.clone(),
                    content_hash: hashes.get(path.as_str()).copied().unwrap_or("").to_owned(),
                })
                .collect()
        });
        let batch_files = batch.len();
        let mut reused = false;
        if let (Some(resume), Some(identity)) = (resume.as_mut(), identity.as_ref()) {
            if let Some(record) = resume.progress.load(index, identity) {
                reused = reuse_saved_batch(request, context, &stage, resume, record)?;
            }
        }
        if !reused {
            let view = stage.view();
            let stored = view.envelope()?;
            // Only the files the batch must derive again are applied; a cleared repair keeps the
            // rows it has. A batch left empty still counts, reports and publishes as planned.
            let paths: Vec<String> = batch
                .into_iter()
                .filter(|path| !(manifest_only && manifest_blind_repair(&view, root, path, repair)))
                .collect();
            if !paths.is_empty() {
                incremental_partial(
                    request,
                    context,
                    root,
                    db_path,
                    RefreshBase { view, stored },
                    Change::Discovered {
                        paths,
                        files: files.to_vec(),
                        repair: repair.clone(),
                    },
                    RefreshMode::Staged(&stage),
                )?;
            }
            if let (Some(resume), Some(identity), Some(output)) =
                (resume.as_mut(), identity, stage.captured.take())
            {
                if let Err(message) = resume.progress.save(index, identity, output) {
                    stderr_line!("blueprint refresh progress: batch {index} not saved: {message}");
                }
            }
        }
        run.attempt.batch_done(
            batch_files,
            batch_rows.get(index).copied().unwrap_or(0),
            reused,
        );
        if let Some(resume) = &resume {
            run.attempt.set_saved(resume.progress.saved());
        }
        log.mark(
            if reused { "batch_reused" } else { "batch" },
            (index + 1) as u64,
        );
    }
    context.check()?;
    run.attempt.reach("publish");
    stage.publish()?;
    run.attempt.mark_published();
    if resume.take().is_some() {
        match crate::refresh_progress::clear(root) {
            Ok(()) => run.attempt.set_saved(0),
            Err(message) => {
                stderr_line!("blueprint refresh progress: not deleted after publish: {message}")
            }
        }
    }
    log.mark("publish", total as u64);
    let invalidated = stage.invalidated.take();
    Ok(Published {
        deferred: stage.deferred.get(),
        reused: files.len().saturating_sub(invalidated.len()),
        invalidated,
    })
}

/// Whether the whole edit a staged refresh applies is the content of manifests it already holds,
/// and every other path it stages is a repair of a file present before and after: no file is
/// created, deleted or renamed, and no source or other configuration file changes.
pub(super) fn manifest_content_edit_only(
    view: &RefreshView,
    files: &[graph::FileRecord],
    staged: &[&String],
    repair: &HashSet<String>,
) -> bool {
    let after: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    let mut edited = false;
    for path in staged {
        let held = after.contains(path.as_str()) && matches!(view.file_hash(path), Ok(Some(_)));
        let manifest = path.rsplit('/').next() == Some("Cargo.toml");
        if !held || !(repair.contains(*path) || manifest) {
            return false;
        }
        edited |= !repair.contains(*path);
    }
    edited
}

/// Whether `path`, a forced repair of a refresh whose edit is manifest content only (see
/// `manifest_content_edit_only`), derives the rows it already has. It must be a Rust file whose
/// stored hash and surface hash exist and whose bytes, read now, hash to the stored hash and hold
/// no `MANIFEST_NEEDLES`. Then no manifest content reaches it: its imports are never resolved
/// through `RustCrates`, and the file-input and framework providers read only its own text and
/// which paths exist, which this edit leaves as they were. A file that cannot be read in full,
/// holds a NUL, or is in doubt in any way is derived again.
pub(super) fn manifest_blind_repair(
    view: &RefreshView,
    root: &Path,
    path: &str,
    repair: &HashSet<String>,
) -> bool {
    if !repair.contains(path)
        || !path.ends_with(".rs")
        || crate::static_provider::is_build_config_file(path)
        || !matches!(view.surface_hash(path), Ok(Some(_)))
    {
        return false;
    }
    let Ok(Some(stored)) = view.file_hash(path) else {
        return false;
    };
    let Ok(Some(file)) = stable_explicit_file(root, path) else {
        return false;
    };
    normalize_digest(&stored) == normalize_digest(&file.content_hash)
        && !file.bytes.contains(&0)
        && !MANIFEST_NEEDLES.iter().any(|needle| {
            file.bytes
                .windows(needle.len())
                .any(|window| window == *needle)
        })
}
