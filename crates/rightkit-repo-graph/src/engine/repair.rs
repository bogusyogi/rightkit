//! Partial refresh, dependent repair and per-file deltas.
use super::*;

/// The answer to a partial refresh whose deltas are committed: repair the dependents it deferred
/// (a deadline or cancel leaves the rest recorded for the next refresh, so it is reported, not
/// returned as a failure of the committed delta) and describe the store.
pub(super) fn finish_incremental(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    log: &PhaseLog<'_>,
    published: Published,
) -> Result<Value, BlueprintError> {
    let mut skipped_dependent_repairs = 0u64;
    let pending_dependent_repairs = if published.deferred == 0 {
        0
    } else {
        // The delta is committed. A deadline or cancel during the repairs leaves the rest
        // recorded for the next refresh, so it is reported, not returned as a failure of the
        // committed delta. Any other error is returned.
        match repair_pending_dependents(
            request,
            context,
            root,
            db_path,
            RepairStamp::Request,
            &mut skipped_dependent_repairs,
        ) {
            Ok(()) => 0,
            Err(error)
                if error.code == BlueprintError::deadline().code
                    || error.code == BlueprintError::cancelled().code =>
            {
                RefreshView::open(db_path)?.dependent_repairs()?.paths.len() as u64
            }
            Err(error) => return Err(error),
        }
    };
    log.mark("dependent_repairs", published.deferred as u64);
    // A dropped dependent is never repaired, so the graph is not complete until a refresh says so.
    let state = if pending_dependent_repairs == 0 && skipped_dependent_repairs == 0 {
        "fresh"
    } else {
        "stale"
    };
    let status = post_apply_status(db_path)?;
    log.mark("status", 0);
    let mut response = bounded_generation_response(
        request,
        json!({
            "schemaVersion": 1, "operation": request.method.as_str(), "state": state,
            "refreshMode": "incremental",
            "deferredDependents": published.deferred, "pendingDependentRepairs": pending_dependent_repairs,
            "generationId": status.generation_id, "repoRoot": root.to_string_lossy(), "storePath": db_path.to_string_lossy(),
            "sourceHash": status.source_hash, "complete": status.complete, "truncationReasons": status.truncation_reasons,
            "counts": {"nodes": status.nodes, "edges": status.edges, "files": status.files},
            "sourceClock": request.input.get("sourceClock").cloned().unwrap_or(Value::Null), "eventKind": request.input.get("eventKind").cloned().unwrap_or(Value::Null),
            "invalidatedPaths": published.invalidated, "reusedFiles": published.reused, "sourceObservation": status.source_observation
        }),
    )?;
    if skipped_dependent_repairs > 0 {
        if let Some(object) = response.as_object_mut() {
            object.insert(
                "skippedDependentRepairs".into(),
                json!(skipped_dependent_repairs),
            );
        }
    }
    Ok(response)
}

/// Repair the dependents a refresh recorded as pending, in bounded batches (bogusyogi/rightkit#2014).
///
/// A refresh whose late dependents exceed `PARTIAL_REFRESH_BYTE_BUDGET`, over a graph too large
/// for a full build, commits the changed files and their referrers and records the dependents
/// with the node ids that delta removed. Each batch here re-reads its dependents' stored facts,
/// resets non-call edges to those removed ids (as the one-transaction path does), re-resolves
/// calls against the committed post-change symbols, and in one transaction writes the repair
/// deltas and removes the batch from the pending set. Progress persists batch by batch, so a
/// deadline or cancel leaves the rest recorded and the next refresh resumes here.
/// A dependent whose stored facts are missing leaves the pending set and is counted in `skipped`.
///
/// `stamp` says whose source clock and observation the repair deltas carry. Right after the
/// triggering delta it is the request's (`RepairStamp::Request`). A resume before a new request's
/// changes are applied keeps the store's own (`RepairStamp::Stored`), so a store whose repairs
/// finish but whose new changes then fail never reads as caught up to that request.
pub(super) fn repair_pending_dependents(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    stamp: RepairStamp,
    skipped: &mut u64,
) -> Result<(), BlueprintError> {
    // Smaller than a partial refresh's batches: a repair batch is one transaction, and one that
    // cannot finish inside a request deadline would roll back on every attempt. Unmeasured.
    let budget_rows =
        crate::memory::PARTIAL_REFRESH_BYTE_BUDGET / crate::memory::ESTIMATED_BYTES_PER_ROW / 8;
    let log = PhaseLog::new(request);
    // Repair passes never add or remove files, so the file set and the observation are read once.
    let mut snapshot: Option<(
        HashSet<String>,
        Option<crate::git_source_observation::GitSourceObservation>,
    )> = None;
    loop {
        context.check()?;
        let view = RefreshView::open(db_path)?;
        let pending = view.dependent_repairs()?;
        if pending.is_empty() {
            return Ok(());
        }
        let (after_paths, observation) = match snapshot.take() {
            Some(cached) => cached,
            None => (
                view.file_paths()?.into_iter().collect::<HashSet<String>>(),
                crate::git_source_observation::git_source_observation(&root.to_string_lossy()),
            ),
        };
        let mut batch: Vec<String> = Vec::new();
        let mut done: Vec<String> = Vec::new();
        let mut rows = 0u64;
        for path in &pending.paths {
            if !after_paths.contains(path) {
                // Deleted since it was recorded: nothing is left to repair.
                done.push(path.clone());
                continue;
            }
            let cost = view.rows_for_path(path)?.max(1);
            if !batch.is_empty()
                && (rows.saturating_add(cost) > budget_rows
                    || batch.len() >= DEPENDENT_REPAIR_BATCH_MAX_FILES)
            {
                break;
            }
            rows = rows.saturating_add(cost);
            batch.push(path.clone());
        }
        let stored_clock = view.applied_clock()?;
        let vanished: HashSet<&str> = pending.vanished.iter().map(String::as_str).collect();
        let mut facts_by_path: HashMap<String, graph::FileFacts> = HashMap::new();
        for path in &batch {
            context.check()?;
            if let Some(mut facts) = view.facts(path)? {
                facts.edges.retain(|edge| {
                    !(crate::framework_refresh::is_framework_edge(edge)
                        && edge
                            .target
                            .as_deref()
                            .is_some_and(|target| vanished.contains(target)))
                });
                for edge in facts.edges.iter_mut() {
                    if edge.kind != "CALLS"
                        && edge
                            .target
                            .as_deref()
                            .is_some_and(|target| vanished.contains(target))
                    {
                        graph::unresolve_edge(edge);
                    }
                }
                facts_by_path.insert(path.clone(), facts);
            } else {
                // The one-transaction path refuses here; a pending repair that refused would block
                // every later refresh, so it is dropped and counted, and the refresh reads stale.
                *skipped += 1;
                stderr_line!(
                    "{}",
                    json!({"event":"blueprint_dependent_repair_skipped","path":path,"reason":"stored source facts unavailable"})
                );
            }
            done.push(path.clone());
        }
        let mut call_names = HashSet::new();
        for facts in facts_by_path.values() {
            for edge in &facts.edges {
                if edge.kind != "CALLS" {
                    continue;
                }
                if let Some(name) = edge
                    .evidence
                    .first()
                    .and_then(|evidence| evidence.get("callName"))
                    .and_then(Value::as_str)
                {
                    call_names.insert(name.to_owned());
                }
            }
        }
        // Every stored symbol is post-change: the triggering delta is committed and a dependent's
        // own symbols did not change, so the stored rows are the resolution set.
        let mut stand_ins: Vec<crate::model::GraphNode> = Vec::new();
        for (name, entries) in view.symbols_named(&call_names)? {
            for (id, path, labels) in entries {
                stand_ins.push(identity_symbol_stub(id, name.clone(), path, labels));
            }
        }
        for path in &after_paths {
            stand_ins.push(identity_file_stub(path));
        }
        let resolution_index = graph::symbol_index(stand_ins.iter());
        let module_index = crate::module_resolution::JsPathIndex::new(root, &after_paths);
        for facts in facts_by_path.values_mut() {
            graph::resolve_file_facts_edges_with_modules(
                facts,
                &resolution_index,
                Some(&module_index),
            );
        }
        // A repair rewrites derived rows of files whose content did not change, so the sealed
        // identity stays as stored; only the repaired files need their hash, for their deltas.
        let source_hash = view.envelope()?.source_hash;
        let config_files = view.config_files()?;
        let mut source_files: Vec<graph::FileRecord> = Vec::with_capacity(facts_by_path.len());
        for path in facts_by_path.keys() {
            if let Some(hash) = view.file_hash(path)? {
                source_files.push(identity_file_record(root, path, &hash));
            }
        }
        drop(view);
        let config_digest = crate::static_provider::build_config_digest(
            &config_files
                .iter()
                .map(|(path, hash)| crate::static_provider::ConfigDigestInput {
                    path,
                    content_hash: Some(hash),
                })
                .collect::<Vec<_>>(),
        );
        let source_clock = match stamp {
            RepairStamp::Request => request_source_clock(request),
            RepairStamp::Stored => stored_clock,
        };
        let source_files_by_path: HashMap<&str, &graph::FileRecord> = source_files
            .iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        let mut repaired = facts_by_path.keys().cloned().collect::<Vec<_>>();
        repaired.sort();
        let mut deltas = Vec::with_capacity(repaired.len());
        for path in &repaired {
            context.check()?;
            let mut delta = file_delta_from_graph(
                path,
                EventKind::Repair,
                facts_by_path.remove(path),
                source_files_by_path.get(path.as_str()).copied(),
                Vec::new(),
                DeltaStamp {
                    source_clock,
                    source_hash: &source_hash,
                    config_digest: config_digest.clone(),
                    observation: observation.clone(),
                },
                request,
            )?;
            if stamp == RepairStamp::Stored {
                // Keep the stored observation: the apply falls back to it when a delta carries none.
                delta.source_observation = None;
            }
            deltas.push(delta);
        }
        let mut connection = open_store(db_path)?;
        delta_store::apply_file_deltas(
            &mut connection,
            &deltas,
            ApplyOptions {
                cancellation: Some(context.cancellation.clone()),
                dependent_repairs: Some(crate::store_delta::DependentRepairsUpdate {
                    add: crate::store_delta::DependentRepairs::default(),
                    done,
                }),
                ..ApplyOptions::default()
            },
        )
        .map_err(|error| delta_error(context, error))?;
        log.mark("dependent_repair_batch", repaired.len() as u64);
        crate::memory::release_unused_memory();
        snapshot = Some((after_paths, observation));
    }
}

/// The unchanged files a change set makes derive again: those whose Rust edges follow a changed
/// `Cargo.toml`, crate root or file set, and those whose file-input edges follow which named files
/// exist. `changed` holds the event's paths whose content differs from the stored; a path saved
/// with the same content moves no edge and widens nothing. The answer holds only files present
/// before and after that the event does not change itself.
pub(super) fn rederive_scope_for(
    view: &RefreshView,
    root: &Path,
    files: &dyn graph::FileLookup,
    rust_crates: &std::sync::OnceLock<std::sync::Arc<graph::rust_crates::RustCrates>>,
    changed: &[String],
    before_paths: &dyn graph::FileLookup,
    after_paths: &dyn graph::FileLookup,
) -> Result<HashSet<String>, BlueprintError> {
    let structural: std::collections::BTreeSet<String> = changed
        .iter()
        .filter(|path| before_paths.contains(path) != after_paths.contains(path))
        .cloned()
        .collect();
    let mut wanted = graph::rust_crates::RustCrates::rederive_scope(
        files,
        rust_crates,
        changed,
        &structural,
        &|paths| view.referencing_paths(paths).ok(),
    );
    if !structural.is_empty() {
        wanted.extend(crate::providers::file_inputs::readers_of(
            root,
            files,
            &structural,
        ));
        let deleted: Vec<String> = structural
            .iter()
            .filter(|path| !after_paths.contains(path))
            .cloned()
            .collect();
        wanted.extend(view.input_readers(&deleted)?);
    }
    Ok(wanted
        .into_iter()
        .filter(|path| {
            before_paths.contains(path)
                && after_paths.contains(path)
                && !changed.contains(path)
                // One kept without being read has nothing to derive from; refusing would block it all.
                && !read_denied(&root.join(path))
        })
        .collect())
}

/// Gives the identity records of `paths` that carry no hash the stored one, for a refresh that
/// hands its whole file list to the batches. Only the named paths read a stored hash.
pub(super) fn hydrate_paths(
    view: &RefreshView,
    files: &mut [graph::FileRecord],
    paths: &[String],
) -> Result<(), BlueprintError> {
    let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
    for file in files
        .iter_mut()
        .filter(|file| file.content_hash.is_empty() && wanted.contains(file.path.as_str()))
    {
        if let Some(hash) = view.file_hash(&file.path)? {
            file.content_hash = hash.clone();
            file.semantic_content_hash = hash;
        }
    }
    Ok(())
}

/// The paths an explicit event creates and the paths it removes from the stored file set.
pub(super) fn event_file_changes(
    event_kind: EventKind,
    paths: &[String],
    rename_to: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    match event_kind {
        EventKind::Delete => (Vec::new(), paths.to_vec()),
        EventKind::Rename => (
            rename_to.map(str::to_owned).into_iter().collect(),
            paths.first().cloned().into_iter().collect(),
        ),
        _ => (paths.to_vec(), Vec::new()),
    }
}

pub(super) fn explicit_identity(
    view: &RefreshView,
    root: &Path,
    event_kind: EventKind,
    paths: &[String],
    rename_to: Option<&str>,
    observed: &HashMap<String, graph::FileRecord>,
) -> Result<ExplicitIdentityDelta, BlueprintError> {
    let before_paths: HashSet<String> = view.file_paths()?.into_iter().collect();
    let mut after_paths = before_paths.clone();
    match event_kind {
        EventKind::Delete => {
            for path in paths {
                after_paths.remove(path);
            }
        }
        EventKind::Rename => {
            after_paths.remove(&paths[0]);
            if let Some(destination) = rename_to {
                after_paths.insert(destination.to_owned());
            }
        }
        _ => {
            for path in paths {
                after_paths.insert(path.clone());
            }
        }
    }
    let event_paths: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let config_hashes: HashMap<String, String> = view.config_files()?.into_iter().collect();
    let mut files: Vec<graph::FileRecord> = before_paths
        .iter()
        .filter(|path| !event_paths.contains(path.as_str()))
        .map(|path| {
            identity_file_record(
                root,
                path,
                config_hashes.get(path).map_or("", String::as_str),
            )
        })
        .collect();
    files.extend(observed.values().cloned());
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((before_paths, after_paths, files))
}

/// The source aggregate of the stored files with the event's `paths` replaced by their `current`
/// records: the base a refresh seals when the store carries no aggregate that matches its
/// manifest (a store sealed before aggregates). It is built from the stored rows, never the disk,
/// so a file changed on disk whose event is not applied yet keeps its stored hash in it and its
/// own later delta replaces the entry it really holds.
pub(super) fn stored_source_aggregate(
    view: &RefreshView,
    root: &Path,
    paths: &[String],
    current: &[Option<&graph::FileRecord>],
) -> Result<crate::refresh_view::SourceAggregate, BlueprintError> {
    let event: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let mut files: Vec<graph::FileRecord> = view
        .file_hashes()?
        .into_iter()
        .filter(|(path, _)| !event.contains(path.as_str()))
        .map(|(path, hash)| identity_file_record(root, &path, &hash))
        .collect();
    files.extend(current.iter().flatten().map(|file| (*file).clone()));
    Ok(crate::refresh_view::SourceAggregate::from_files(&files))
}

/// The stored generation a refresh starts from.
pub(super) struct RefreshBase {
    pub(super) view: RefreshView,
    pub(super) stored: StoredEnvelope,
}

pub(super) fn incremental_partial(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    base: RefreshBase,
    change: Change,
    mode: RefreshMode<'_>,
) -> Result<Value, BlueprintError> {
    let RefreshBase { view, stored } = base;
    let batched = matches!(mode, RefreshMode::Staged(_));
    let pending_report: Vec<Value> = match &change {
        Change::Explicit(pending) => pending.clone(),
        Change::Discovered { paths, .. } => paths.iter().cloned().map(Value::String).collect(),
    };
    let unsupported = |reason: &str| {
        let mut error = BlueprintError::new("blueprint_incremental_unsupported", reason);
        error.details = Some(Box::new(
            json!({"preservedGeneration": true, "pendingChanges": pending_report.clone()}),
        ));
        error
    };
    let log = PhaseLog::new(request);
    let Some(requested_kind) = parse_event_kind(request) else {
        return Err(unsupported("event kind lacks incremental implementation"));
    };
    // A discovered change set is a difference against the stored hashes, whatever event named the
    // refresh: a rename sent to batches arrives as its two ends, applied as ordinary changes.
    let event_kind =
        if requested_kind == EventKind::Rename && matches!(change, Change::Discovered { .. }) {
            EventKind::Modify
        } else {
            requested_kind
        };
    let forced_repair: HashSet<String> = match &change {
        Change::Discovered { repair, .. } => repair.clone(),
        Change::Explicit(_) => HashSet::new(),
    };
    let (mut paths, discovered_files) = match change {
        Change::Explicit(pending) => (
            pending
                .iter()
                .filter_map(Value::as_str)
                .map(graph::normalize_path)
                .collect::<Vec<_>>(),
            None,
        ),
        Change::Discovered { paths, files, .. } => (paths, Some(files)),
    };
    if paths.iter().any(|path| {
        path.is_empty()
            || path.starts_with('/')
            || path.split('/').any(|part| part == "..")
            || path.starts_with(".agent/")
    }) {
        return Err(unsupported("pending path is outside incremental scope"));
    }
    paths.dedup();
    let discovered = discovered_files.is_some();
    let rename_to = if event_kind == EventKind::Rename {
        if discovered {
            return Err(unsupported("rename requires old & new paths"));
        }
        let destination = request
            .input
            .get("renameTo")
            .and_then(Value::as_str)
            .map(graph::normalize_path);
        match (paths.len(), destination) {
            (1, Some(destination)) if !destination.is_empty() => {
                paths.push(destination);
                Some(paths[1].clone())
            }
            (2, None) => Some(paths[1].clone()),
            (2, Some(destination)) if destination == paths[1] => Some(destination),
            _ => return Err(unsupported("rename requires old & new paths")),
        }
    } else {
        paths.sort();
        None
    };
    if paths.is_empty() {
        return Err(unsupported("explicit event set is empty"));
    }
    context.check()?;

    // Paths only: no stored hash or evidence is read for a file the event does not name.
    let mut observed = HashMap::<String, graph::FileRecord>::new();
    let mut changed_paths = Vec::new();
    let mut noop_paths = Vec::new();
    let mut discovered_identity: Option<(HashSet<String>, Vec<graph::FileRecord>)> = None;
    if let Some(files) = discovered_files {
        // A discovered change set is already a difference against the stored hashes, and the
        // digest-only scan is the post-change identity of every file.
        let after: HashSet<String> = files.iter().map(|file| file.path.clone()).collect();
        let mut files = files;
        // The batch's own paths are sealed against their stored hashes, so they carry them.
        hydrate_paths(&view, &mut files, &paths)?;
        discovered_identity = Some((after, files));
        changed_paths = paths.clone();
    } else {
        // A path the stored graph never held and the disk no longer has is an editor or atomic-save
        // temp file that came and went: nothing to apply, so it is dropped from the event rather
        // than failing the refresh (chokidar folds such unlink+add pairs; Watchman settles them).
        let mut vanished = HashSet::<String>::new();
        if event_kind == EventKind::Delete {
            // A delete of a folder (a move to the Recycle Bin or out of the repository arrives as
            // one event for the folder) is a delete of every stored file beneath it; a delete of a
            // path with no stored file and no stored child never held anything.
            let mut expanded = Vec::with_capacity(paths.len());
            for path in &paths {
                if view.file_hash(path)?.is_some() {
                    expanded.push(path.clone());
                    continue;
                }
                let children = view.paths_under(path)?;
                if children.is_empty() {
                    vanished.insert(path.clone());
                } else {
                    expanded.extend(children);
                }
            }
            expanded.sort();
            expanded.dedup();
            paths = expanded;
            paths.extend(vanished.iter().cloned());
        }
        for path in &paths {
            if vanished.contains(path) {
                continue;
            }
            let is_deleted = event_kind == EventKind::Delete
                || (event_kind == EventKind::Rename && Some(path.as_str()) != rename_to.as_deref());
            if is_deleted {
                continue;
            }
            context.check()?;
            let was_stored = view.file_hash(path)?.is_some();
            match stable_explicit_file(root, path) {
                Ok(Some(file)) => {
                    observed.insert(path.clone(), file);
                }
                Ok(None) if event_kind != EventKind::Rename && !was_stored => {
                    vanished.insert(path.clone());
                }
                Ok(None) => return Err(unsupported(&format!("source path is absent: {path}"))),
                Err(error) => return Err(error),
            }
        }
        if !vanished.is_empty() {
            paths.retain(|path| !vanished.contains(path));
        }
        for path in &paths {
            let previous = view.file_hash(path)?;
            let current_digest = observed.get(path).map(|file| file.content_hash.as_str());
            let same_digest = previous
                .as_deref()
                .zip(current_digest)
                .is_some_and(|(before, after)| normalize_digest(before) == normalize_digest(after));
            if event_kind != EventKind::Repair
                && event_kind != EventKind::Rename
                && same_digest
                && !forced_repair.contains(path)
            {
                noop_paths.push(path.clone());
            } else {
                changed_paths.push(path.clone());
            }
        }
        if event_kind == EventKind::Modify && paths.iter().any(|path| !observed.contains_key(path))
        {
            return Err(unsupported("modify path is absent from repository"));
        }
    }
    log.mark("observe", observed.len() as u64);

    // A rename whose source is unknown to the stored graph (for example an atomic save that
    // renames an untracked temp file over a source path), or whose source survives the event,
    // cannot be applied as one path-scoped delta. Decide that before anything is written and
    // rebuild the root, rather than applying part of it and failing as unsupported.
    if event_kind == EventKind::Rename {
        let old = &paths[0];
        let old_survives = rename_to.as_deref() == Some(old.as_str());
        if old_survives || view.file_hash(old)?.is_none() {
            let (before_paths, after_paths, source_files) = explicit_identity(
                &view,
                root,
                event_kind,
                &paths,
                rename_to.as_deref(),
                &observed,
            )?;
            // No full-build fallback for a valid graph (02.3): both ends of the rename are
            // applied as ordinary discovered changes against the post-change file set.
            let mut rename_ends = vec![old.clone()];
            rename_ends.extend(rename_to.clone());
            // The re-derive scope of both ends is computed here, once; the batches carry it.
            let mut repair: HashSet<String> = {
                let file_map: std::collections::BTreeMap<String, &graph::FileRecord> = source_files
                    .iter()
                    .map(|file| (file.path.clone(), file))
                    .collect();
                let crates = std::sync::OnceLock::new();
                rederive_scope_for(
                    &view,
                    root,
                    &file_map,
                    &crates,
                    &rename_ends,
                    &before_paths,
                    &after_paths,
                )?
            };
            repair.extend(
                rename_ends
                    .iter()
                    .filter(|path| before_paths.contains(*path) && after_paths.contains(*path))
                    .cloned(),
            );
            let ends: HashSet<String> = rename_ends.iter().cloned().collect();
            rename_ends.extend(repair.iter().filter(|path| !ends.contains(*path)).cloned());
            drop(view);
            return incremental_batches(
                request,
                context,
                root,
                db_path,
                source_files,
                rename_ends,
                repair,
            );
        }
    }

    // The sealed identity is the stored aggregate with the event's files replaced: only the
    // event's paths are read, so the cost follows the change and not the repository.
    let (sealed, stored_base) = {
        let event_set: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let discovered_index: HashMap<&str, &graph::FileRecord> = match &discovered_identity {
            Some((_, files)) => files
                .iter()
                .filter(|file| event_set.contains(file.path.as_str()))
                .map(|file| (file.path.as_str(), file))
                .collect(),
            None => HashMap::new(),
        };
        let current: Vec<Option<&graph::FileRecord>> = paths
            .iter()
            .map(|path| {
                if discovered {
                    discovered_index.get(path.as_str()).copied()
                } else {
                    observed.get(path)
                }
            })
            .collect();
        let sealed = view.sealed_identity(&stored.source_hash, &paths, &current)?;
        let stored_base = if sealed.aggregate.is_none() && !changed_paths.is_empty() {
            Some(stored_source_aggregate(&view, root, &paths, &current)?)
        } else {
            None
        };
        (sealed, stored_base)
    };
    let config_digest = sealed.config_digest;
    let (source_hash, source_aggregate) = match sealed.aggregate.or(stored_base) {
        Some(aggregate) => (aggregate.hash(), Some(aggregate)),
        None => (stored.source_hash.clone(), None),
    };
    // An explicit event whose every path vanished changes and persists nothing, so its live Git
    // observation is only reported: the caller reads it after releasing the refresh guard.
    let defer_observation = !discovered
        && changed_paths.is_empty()
        && noop_paths.is_empty()
        && matches!(mode, RefreshMode::Whole);
    let observation = if defer_observation {
        None
    } else {
        crate::git_source_observation::git_source_observation(&root.to_string_lossy())
    };
    let source_clock = request_source_clock(request);
    if changed_paths.is_empty() {
        let (stored_nodes, stored_edges, stored_files) = view.counts()?;
        drop(view);
        let mut deltas = Vec::new();
        for path in &noop_paths {
            deltas.push(file_delta_from_graph(
                path,
                event_kind,
                None,
                observed.get(path),
                Vec::new(),
                DeltaStamp {
                    source_clock,
                    source_hash: &source_hash,
                    config_digest: config_digest.clone(),
                    observation: observation.clone(),
                },
                request,
            )?);
        }
        if !deltas.is_empty() {
            let mut connection = open_store(db_path)?;
            delta_store::apply_file_deltas(
                &mut connection,
                &deltas,
                ApplyOptions {
                    cancellation: Some(context.cancellation.clone()),
                    ..ApplyOptions::default()
                },
            )
            .map_err(|error| delta_error(context, error))?;
        }
        let mut response = json!({
            "schemaVersion": 1, "operation": request.method.as_str(), "state": "fresh", "refreshMode": "incremental_noop",
            "generationId": stored.generation_id, "repoRoot": root.to_string_lossy(), "storePath": db_path.to_string_lossy(),
            "sourceHash": stored.source_hash, "complete": stored.complete, "truncationReasons": stored.truncation_reasons,
            "counts": {"nodes": stored_nodes, "edges": stored_edges, "files": stored_files},
            "invalidatedPaths": [], "reusedFiles": stored_files,
            "sourceObservation": {"sourceClock": request.input.get("sourceClock"), "eventKind": request.input.get("eventKind"),
                "paths": request.input.get("paths"), "head": observation.as_ref().map(|value| value.head.clone()),
                "dirty": observation.as_ref().map(|value| value.dirty), "statusDigest": observation.as_ref().map(|value| value.status_digest.clone()),
                "sealedAtUnixMs": now_unix_ms()}
        });
        if defer_observation {
            // The caller reads the Git fields once it has released the refresh guard.
            response[DEFERRED_OBSERVATION] = json!(true);
            return Ok(response);
        }
        return bounded_generation_response(request, response);
    }

    log.mark("detect", changed_paths.len() as u64);
    // A rewrite needs the path set the resolvers read; it is built here, from the path column
    // alone, and never for an event that changes nothing.
    let discovered_files: Vec<graph::FileRecord> = discovered_identity
        .map(|(_, files)| files)
        .unwrap_or_default();
    let provider_file_map: std::collections::BTreeMap<String, &graph::FileRecord> =
        discovered_files
            .iter()
            .map(|file| (file.path.clone(), file))
            .collect();
    let (event_added, event_removed) = event_file_changes(event_kind, &paths, rename_to.as_deref());
    let before_files = crate::refresh_view::StoredFiles::new(&view, root, Vec::new(), Vec::new());
    let after_files = crate::refresh_view::StoredFiles::new(
        &view,
        root,
        event_added.clone(),
        event_removed.clone(),
    );
    let before_paths: &dyn graph::FileLookup = &before_files;
    let after_paths: &dyn graph::FileLookup = if discovered {
        &provider_file_map
    } else {
        &after_files
    };
    // Rebuild set: the changed files plus the files whose edges point at their nodes. A caller
    // whose edge targets a symbol that moved or vanished is the only file a change can leave
    // inconsistent; files that merely sit near it in the graph are untouched.
    let (stored_nodes, stored_edges, stored_files) = view.counts()?;
    let stored_rows = stored_nodes.saturating_add(stored_edges);
    let after_total: u64 = if discovered {
        provider_file_map.len() as u64
    } else {
        let created = event_added
            .iter()
            .filter(|path| !before_paths.contains(path))
            .count() as u64;
        let deleted = event_removed
            .iter()
            .filter(|path| before_paths.contains(path) && !event_added.contains(path))
            .count() as u64;
        stored_files.saturating_add(created).saturating_sub(deleted)
    };
    let mut ordered = changed_paths
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    // Kept per changed path, so a changed file whose surface turns out unchanged (02.1) can drop
    // the referrers only it brought in.
    let mut referrers_of: HashMap<String, std::collections::BTreeSet<String>> = HashMap::new();
    for path in &changed_paths {
        let referrers = view.referencing_paths(std::slice::from_ref(path))?;
        for referrer in &referrers {
            if before_paths.contains(referrer) && after_paths.contains(referrer) {
                ordered.insert(referrer.clone());
            }
        }
        referrers_of.insert(path.clone(), referrers);
    }
    // Rust edges follow `Cargo.toml`, crate roots and which files exist, and file-input edges
    // follow which named files exist: a refresh derives again every unchanged file such a change
    // can re-resolve, so its graph equals a full build's. They are rebuilt as repairs, not as the
    // event kind.
    let rust_crates: std::sync::OnceLock<std::sync::Arc<graph::rust_crates::RustCrates>> =
        std::sync::OnceLock::new();
    // The scope is computed once, over the whole change set, by the call that starts a refresh. A
    // batch of a staged refresh never computes it again: its members are the paths it was given,
    // and the ones the scope chose arrive in `forced_repair`.
    let rederived: HashSet<String> = if batched {
        HashSet::new()
    } else {
        rederive_scope_for(
            &view,
            root,
            after_paths,
            &rust_crates,
            &changed_paths,
            before_paths,
            after_paths,
        )?
    };
    // An unchanged path of the event that the scope re-derives is derived again, not skipped.
    noop_paths.retain(|path| !rederived.contains(path));
    for path in &rederived {
        ordered.insert(path.clone());
    }
    changed_paths.extend(rederived.iter().cloned());
    // The set every refresh path carries on to the store as repairs: this event's re-derive set
    // and what an earlier call of a batched refresh was already told to re-derive.
    let repair_set: HashSet<String> = rederived.union(&forced_repair).cloned().collect();
    let mut ordered = ordered.into_iter().collect::<Vec<_>>();
    let mut affected_rows = 0u64;
    for path in &ordered {
        affected_rows = affected_rows.saturating_add(view.rows_for_path(path)?);
    }
    log.mark("closure", ordered.len() as u64);
    context.check()?;
    // The percentage rule only matters for repositories large enough that a partial rewrite of a
    // quarter of the files costs more than one build.
    let share_exceeded = ordered.len() >= crate::memory::PARTIAL_REFRESH_PERCENT_MIN_FILES
        && (ordered.len() as u64).saturating_mul(100)
            > after_total.saturating_mul(crate::memory::PARTIAL_REFRESH_MAX_FILE_PERCENT);
    let mut over_budget = if batched {
        // A batch has no share rule; only its own row budget bounds it.
        !refresh_fits(affected_rows)
    } else {
        share_exceeded || !refresh_fits(affected_rows)
    };
    // Dependents left for the durable repair batches (#2014): referrers here, late dependents below.
    let mut deferred_dependents: Vec<String> = Vec::new();
    if over_budget {
        // A referrer is a repair, not a rebuild. Over a graph too large for a full build, rebuild
        // the changed files alone when they fit and send their referrers to the pending set,
        // rather than deferring the whole refresh forever (#2014).
        let changed_only: HashSet<&str> = changed_paths.iter().map(String::as_str).collect();
        let mut changed_rows = 0u64;
        for path in &changed_paths {
            changed_rows = changed_rows.saturating_add(view.rows_for_path(path)?);
        }
        if refresh_fits(changed_rows) {
            deferred_dependents = ordered
                .iter()
                .filter(|path| !changed_only.contains(path.as_str()))
                .cloned()
                .collect();
            ordered.retain(|path| changed_only.contains(path.as_str()));
            affected_rows = changed_rows;
            over_budget = false;
        }
    }
    if over_budget && !batched {
        // No full-build fallback for a valid graph (02.3, ruled 4 Dec): a delta too large for one
        // partial refresh is applied in bounded batches staged in one transaction and published
        // once (#635).
        // A record with no hash is given its stored one when a batch rewrites its file, so the
        // batches compare and seal every file with its real hash.
        let source_files = if discovered {
            discovered_files
        } else {
            explicit_identity(
                &view,
                root,
                event_kind,
                &paths,
                rename_to.as_deref(),
                &observed,
            )?
            .2
        };
        drop(view);
        return incremental_batches(
            request,
            context,
            root,
            db_path,
            source_files,
            changed_paths,
            repair_set,
        );
    }
    if over_budget {
        drop(view);
        let mut error = BlueprintError::new(
            "blueprint_incremental_deferred_memory_budget",
            "one refresh batch is above the partial-refresh budget; refresh deferred, stored generation preserved",
        );
        error.details = Some(Box::new(json!({
            "preservedGeneration": true, "trigger": "delta too large for a partial refresh",
            "detail": {"affectedFiles": ordered.len(), "affectedRows": affected_rows, "totalFiles": after_total},
            "generationId": stored.generation_id, "complete": stored.complete, "storedRows": stored_rows,
        })));
        return Err(error);
    }

    // A target the refresh rewrites without observing it (a referrer or a re-derived file) is an
    // identity record with no hash; its delta carries its stored one, read for these paths only.
    // A discovered record that already carries a hash is the scan's and is left as it is.
    let mut hashed_targets: HashMap<String, graph::FileRecord> = HashMap::new();
    for target in &ordered {
        if observed.contains_key(target) || !after_paths.contains(target) {
            continue;
        }
        if provider_file_map
            .get(target.as_str())
            .is_some_and(|file| !file.content_hash.is_empty())
        {
            continue;
        }
        if let Some(hash) = view.file_hash(target)? {
            hashed_targets.insert(target.clone(), identity_file_record(root, target, &hash));
        }
    }
    let file_record_of = |target: &String| -> Option<&graph::FileRecord> {
        hashed_targets
            .get(target)
            .or_else(|| observed.get(target))
            .or_else(|| provider_file_map.get(target.as_str()).copied())
    };
    let changed_set: HashSet<&str> = changed_paths.iter().map(String::as_str).collect();
    let mut target_events = HashMap::new();
    for target in &ordered {
        context.check()?;
        let target_file = file_record_of(target);
        let is_old_rename = event_kind == EventKind::Rename && target == &paths[0];
        let target_event = if is_old_rename || !after_paths.contains(target) {
            EventKind::Delete
        } else if !before_paths.contains(target) {
            EventKind::Create
        } else if changed_set.contains(target.as_str())
            && !rederived.contains(target)
            && !forced_repair.contains(target)
        {
            event_kind
        } else {
            EventKind::Repair
        };
        if target_event != EventKind::Delete && target_file.is_none() {
            return Err(unsupported(&format!(
                "source facts unavailable for {target}"
            )));
        }
        target_events.insert(target.clone(), target_event);
    }
    log.mark("targets", ordered.len() as u64);

    let build_facts = |target: &String| -> Result<graph::FileFacts, BlueprintError> {
        if changed_set.contains(target.as_str()) {
            // Cross-file calls are resolved once below against the post-change symbol set.
            // The crate roots are read once per refresh, and only for a Rust file.
            let crates = target
                .ends_with(".rs")
                .then(|| graph::rust_crates::RustCrates::shared(&rust_crates, after_paths));
            graph::build_file_facts_over(
                root,
                target,
                observed
                    .get(target)
                    .or_else(|| provider_file_map.get(target.as_str()).copied()),
                after_paths,
                &[],
                &context.cancellation,
                crates,
            )
            .map_err(|error| match error {
                graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
                    BlueprintError::deadline()
                }
                graph::GraphError::Cancelled => BlueprintError::cancelled(),
                error => BlueprintError::new("blueprint_incremental_failed", error.to_string()),
            })?
            .ok_or_else(|| unsupported(&format!("source facts unavailable for {target}")))
        } else {
            view.facts(target)?.ok_or_else(|| {
                unsupported(&format!("stored source facts unavailable for {target}"))
            })
        }
    };
    let mut facts_by_path: HashMap<String, graph::FileFacts> = HashMap::new();
    // The changed files first: their surface decides which referrers still need a rewrite.
    for target in ordered
        .iter()
        .filter(|target| changed_set.contains(target.as_str()))
    {
        context.check()?;
        if target_events[target] == EventKind::Delete {
            continue;
        }
        facts_by_path.insert(target.clone(), build_facts(target)?);
    }

    // Surface hash (02.1): a changed file whose definitions' names, kinds, visibility and
    // signatures are as stored leaves every dependent as it was, so its referrers are not
    // re-resolved and its names do not enter the name-transition check below. Source text is read
    // only for code files; anything else, and any file with no stored hash, counts as changed.
    let mut hydrated: HashMap<String, graph::FileRecord> = HashMap::new();
    let mut surface_snapshots: HashMap<String, crate::surface_hash::SurfaceSnapshot> =
        HashMap::new();
    let mut surface_unchanged: HashSet<String> = HashSet::new();
    let mut surface_names: HashSet<String> = HashSet::new();
    for path in &changed_paths {
        let Some(facts) = facts_by_path.get(path) else {
            continue;
        };
        if !graph::is_code_path(path) {
            continue;
        }
        if !observed.contains_key(path) && !hydrated.contains_key(path) {
            if let Some(file) = stable_explicit_file(root, path)? {
                hydrated.insert(path.clone(), file);
            }
        }
        let text = observed
            .get(path)
            .or_else(|| hydrated.get(path))
            .and_then(|file| file.text.as_deref());
        let snapshot = crate::surface_hash::compute(path, &facts.nodes, text);
        if before_paths.contains(path) {
            let stored_names = view.symbol_names(path)?;
            let diff = crate::surface_hash::diff(
                view.surface_hash(path)?.as_deref(),
                view.surface_symbols(path)?.as_ref(),
                &stored_names,
                &snapshot,
            );
            let kept: HashSet<&str> = std::iter::once(facts.file.id.as_str())
                .chain(facts.nodes.iter().map(|node| node.id.as_str()))
                .collect();
            let ids_stable = view
                .node_ids(path)?
                .iter()
                .all(|id| kept.contains(id.as_str()));
            let symbols = facts
                .nodes
                .iter()
                .filter(|node| node.kind == "symbol")
                .count();
            if diff.unchanged && ids_stable && symbols == stored_names.len() {
                surface_unchanged.insert(path.clone());
            } else {
                surface_names.extend(diff.names);
            }
        }
        surface_snapshots.insert(path.clone(), snapshot);
    }
    if !surface_unchanged.is_empty() {
        let needed: HashSet<&str> = changed_paths
            .iter()
            .filter(|path| !surface_unchanged.contains(*path))
            .filter_map(|path| referrers_of.get(path))
            .flatten()
            .map(String::as_str)
            .collect();
        ordered
            .retain(|path| changed_set.contains(path.as_str()) || needed.contains(path.as_str()));
        let kept_paths: HashSet<&str> = ordered.iter().map(String::as_str).collect();
        target_events.retain(|path, _| kept_paths.contains(path.as_str()));
    }
    log.mark("surface", surface_unchanged.len() as u64);

    for target in &ordered {
        context.check()?;
        if facts_by_path.contains_key(target) || target_events[target] == EventKind::Delete {
            continue;
        }
        facts_by_path.insert(target.clone(), build_facts(target)?);
    }
    log.mark("facts", facts_by_path.len() as u64);

    // A call resolves only when exactly one symbol carries its name, so a change matters to other
    // files only where it moved a name across that boundary (none to one, one to two, two to one,
    // one to none). Count each changed name before and after, over the symbols the change did not
    // touch, and find the files whose stored edges name those transitions.
    let mut in_changed_before: HashMap<String, usize> = HashMap::new();
    for path in changed_paths
        .iter()
        .filter(|path| !surface_unchanged.contains(*path))
    {
        for name in view.symbol_names(path)? {
            *in_changed_before.entry(name).or_default() += 1;
        }
    }
    let mut in_changed_after: HashMap<String, usize> = HashMap::new();
    for (path, facts) in &facts_by_path {
        if !changed_set.contains(path.as_str()) || surface_unchanged.contains(path) {
            continue;
        }
        for node in &facts.nodes {
            if let (true, Some(name)) = (node.kind == "symbol", node.name.as_ref()) {
                *in_changed_after.entry(name.clone()).or_default() += 1;
            }
        }
    }
    let moved_names: HashSet<String> = in_changed_before
        .keys()
        .chain(in_changed_after.keys())
        .filter(|name| in_changed_before.get(*name) != in_changed_after.get(*name))
        .cloned()
        .collect();
    // The names of a changed surface re-resolve their referrers whether or not a count moved
    // (`surface_hash::plan_resolve_set`'s rule): the resolver order (02.6) binds through a file's
    // imports and definitions, which a count of candidates does not capture.
    let mut transition_names: HashSet<String> = surface_names;
    if !moved_names.is_empty() {
        let others = view.symbols_named(&moved_names)?;
        for name in &moved_names {
            let untouched = others.get(name).map_or(0, |entries| {
                entries
                    .iter()
                    .filter(|(_, path, _)| {
                        !changed_set.contains(path.as_str()) || surface_unchanged.contains(path)
                    })
                    .count()
            });
            let before = untouched + in_changed_before.get(name).copied().unwrap_or(0);
            let after = untouched + in_changed_after.get(name).copied().unwrap_or(0);
            if before != after && !(before >= 2 && after >= 2) {
                transition_names.insert(name.clone());
            }
        }
    }
    let created: HashSet<String> = target_events
        .iter()
        .filter(|(path, event)| **event == EventKind::Create && facts_by_path.contains_key(*path))
        .map(|(path, _)| path.clone())
        .collect();
    let mut late_dependents = Vec::new();
    let module_index = crate::module_resolution::JsPathIndex::new(root, after_paths);
    let already_deferred: HashSet<String> = deferred_dependents.iter().cloned().collect();
    for dependent in view.reference_dependents(
        &transition_names,
        &created,
        after_paths,
        Some(&module_index),
    )? {
        if target_events.contains_key(&dependent)
            || already_deferred.contains(&dependent)
            || !before_paths.contains(&dependent)
            || !after_paths.contains(&dependent)
        {
            continue;
        }
        affected_rows = affected_rows.saturating_add(view.rows_for_path(&dependent)?);
        late_dependents.push(dependent);
    }
    if !refresh_fits(affected_rows) {
        // No full-build fallback for a valid graph (02.3, #2014).
        // Apply the changed files and their referrers now, and record the late dependents in the
        // same transaction; bounded repair batches clear them after the commit.
        deferred_dependents.append(&mut late_dependents);
    }
    deferred_dependents.sort();
    deferred_dependents.dedup();
    for dependent in late_dependents {
        context.check()?;
        target_events.insert(dependent.clone(), EventKind::Repair);
        let facts = view.facts(&dependent)?.ok_or_else(|| {
            unsupported(&format!("stored source facts unavailable for {dependent}"))
        })?;
        facts_by_path.insert(dependent.clone(), facts);
        // A dependent is rewritten without being observed: its delta carries its stored hash.
        if !observed.contains_key(&dependent)
            && provider_file_map
                .get(dependent.as_str())
                .is_none_or(|file| file.content_hash.is_empty())
        {
            if let Some(hash) = view.file_hash(&dependent)? {
                hashed_targets.insert(
                    dependent.clone(),
                    identity_file_record(root, &dependent, &hash),
                );
            }
        }
        ordered.push(dependent);
    }
    ordered.sort();
    log.mark("dependents", ordered.len() as u64);

    // Resolution index: only the symbols the rebuilt files call by name, the rebuilt files' own
    // symbols, and file identity. Stand-ins carry id, kind, name and path; nothing else reads them.
    let mut call_names = HashSet::new();
    for facts in facts_by_path.values() {
        for edge in &facts.edges {
            if edge.kind != "CALLS" {
                continue;
            }
            if let Some(name) = edge
                .evidence
                .first()
                .and_then(|evidence| evidence.get("callName"))
                .and_then(Value::as_str)
            {
                call_names.insert(name.to_owned());
            }
        }
    }
    let mut stand_ins: Vec<crate::model::GraphNode> = Vec::new();
    for (name, entries) in view.symbols_named(&call_names)? {
        for (id, path, labels) in entries {
            if !target_events.contains_key(&path) {
                stand_ins.push(identity_symbol_stub(id, name.clone(), path, labels));
            }
        }
    }
    for facts in facts_by_path.values() {
        for node in &facts.nodes {
            if let (true, Some(name), Some(path)) = (
                node.kind == "symbol",
                node.name.as_ref(),
                node.path.as_ref(),
            ) {
                stand_ins.push(identity_symbol_stub(
                    node.id.clone(),
                    name.clone(),
                    path.clone(),
                    graph::node_labels(node),
                ));
            }
        }
    }
    // Stored facts of an unchanged referrer still name nodes the delta deletes, renames or
    // replaces away. A source rebuild would leave those edges unresolved, so reset them here;
    // otherwise the rewrite re-inserts a resolved edge to a missing node, whatever the write order.
    let mut vanished: HashSet<String> = HashSet::new();
    for path in &changed_paths {
        let kept: HashSet<&str> = facts_by_path
            .get(path)
            .map(|facts| {
                std::iter::once(facts.file.id.as_str())
                    .chain(facts.nodes.iter().map(|node| node.id.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        for id in view.node_ids(path)? {
            if !kept.contains(id.as_str()) {
                vanished.insert(id);
            }
        }
    }
    if !vanished.is_empty() {
        for (path, facts) in facts_by_path.iter_mut() {
            if changed_set.contains(path.as_str()) {
                continue;
            }
            facts.edges.retain(|edge| {
                !(crate::framework_refresh::is_framework_edge(edge)
                    && edge
                        .target
                        .as_deref()
                        .is_some_and(|target| vanished.contains(target)))
            });
            for edge in facts.edges.iter_mut() {
                if edge.kind != "CALLS"
                    && edge
                        .target
                        .as_deref()
                        .is_some_and(|target| vanished.contains(target))
                {
                    graph::unresolve_edge(edge);
                }
            }
        }
    }
    let dependent_repairs = (!deferred_dependents.is_empty()).then(|| {
        let mut vanished = vanished.iter().cloned().collect::<Vec<_>>();
        vanished.sort();
        crate::store_delta::DependentRepairsUpdate {
            add: crate::store_delta::DependentRepairs {
                paths: deferred_dependents.clone(),
                vanished,
            },
            done: Vec::new(),
        }
    });
    let resolution_index = graph::symbol_index(stand_ins.iter());
    for facts in facts_by_path.values_mut() {
        graph::resolve_file_facts_edges_in(
            facts,
            &resolution_index,
            Some(&module_index),
            after_paths,
        );
    }
    log.mark("resolve", facts_by_path.len() as u64);
    // Hierarchy, overrides and tests edges are owned by the file that declares them and are
    // maintained by the same delta (02.2); they no longer wait for a full build.
    let mut structural: HashMap<String, FactBatch> = HashMap::new();
    let mut enriched: HashMap<String, Vec<crate::model::GraphNode>> = HashMap::new();
    {
        let connection = view.connection();
        for (path, facts) in &facts_by_path {
            if !changed_set.contains(path.as_str()) {
                continue;
            }
            // A discovered change set carries digest-only records; the structural pass reads the
            // file's own text.
            let Some(file) = observed.get(path).or_else(|| hydrated.get(path)) else {
                continue;
            };
            let (edges, nodes) = crate::file_structure::structural_edges_for_file(
                connection,
                file,
                &facts.nodes,
                &facts.edges,
            )?;
            if !nodes.is_empty() {
                enriched.insert(path.clone(), nodes);
            }
            if !edges.is_empty() {
                structural.insert(path.clone(), crate::file_structure::structural_batch(edges));
            }
        }
    }
    // The pass's enrichment of the file's own symbols replaces the rebuilt rows' evidence, so a
    // refreshed row equals a full build's (rightkit#2298).
    for (path, nodes) in enriched {
        if let Some(facts) = facts_by_path.get_mut(&path) {
            let by_id: HashMap<&str, &crate::model::GraphNode> =
                nodes.iter().map(|node| (node.id.as_str(), node)).collect();
            for node in facts.nodes.iter_mut() {
                if let Some(replacement) = by_id.get(node.id.as_str()) {
                    node.evidence = replacement.evidence.clone();
                }
            }
        }
    }
    let mut framework: HashMap<String, FactBatch> = HashMap::new();
    {
        let scope: Vec<String> = facts_by_path
            .keys()
            .filter(|path| changed_set.contains(path.as_str()))
            .cloned()
            .collect();
        if !scope.is_empty() {
            let mut files = Vec::with_capacity(scope.len());
            for path in &scope {
                match observed.get(path).or_else(|| hydrated.get(path)) {
                    Some(file) => files.push(file.clone()),
                    None => {
                        if let Some(file) = stable_explicit_file(root, path)? {
                            files.push(file);
                        }
                    }
                }
            }
            let read = |path: &str| -> Option<graph::FileRecord> {
                observed
                    .get(path)
                    .or_else(|| hydrated.get(path))
                    .cloned()
                    .or_else(|| stable_explicit_file(root, path).ok().flatten())
            };
            framework = crate::framework_refresh::batches(
                view.connection(),
                &mut facts_by_path,
                &scope,
                &files,
                &read,
            )?;
        }
    }
    log.mark("framework", framework.len() as u64);
    // The providers ask the file set while the view is open; their batches are made here.
    let mut provider_by_target: HashMap<String, Vec<FactBatch>> = HashMap::new();
    for target in &ordered {
        context.check()?;
        if target_events[target] == EventKind::Delete || !changed_set.contains(target.as_str()) {
            continue;
        }
        // Providers read the file itself; a digest-only scan record carries no bytes.
        let reread;
        let provider_file: &graph::FileRecord =
            match observed.get(target).or_else(|| hydrated.get(target)) {
                Some(file) => file,
                None => {
                    reread = stable_explicit_file(root, target)?.ok_or_else(|| {
                        unsupported(&format!("source facts unavailable for {target}"))
                    })?;
                    &reread
                }
            };
        provider_by_target.insert(
            target.clone(),
            provider_batches_for_path(root, provider_file, after_paths)?,
        );
    }
    before_files.check()?;
    after_files.check()?;
    drop(view);

    let file_record_of = |target: &String| -> Option<&graph::FileRecord> {
        hashed_targets
            .get(target)
            .or_else(|| observed.get(target))
            .or_else(|| provider_file_map.get(target.as_str()).copied())
    };
    let mut deltas = Vec::with_capacity(ordered.len() + noop_paths.len());
    for target in &ordered {
        context.check()?;
        let target_file = file_record_of(target);
        let mut provider_batches = provider_by_target.remove(target).unwrap_or_default();
        if let Some(batch) = structural.remove(target) {
            provider_batches.push(batch);
        }
        if let Some(batch) = framework.remove(target) {
            provider_batches.push(batch);
        }
        // Raw reference rows (02.6) follow the file's own facts: the delta replaces the file's old
        // rows, and the calls the resolver bound are marked resolved.
        let refs = (target_events[target] != EventKind::Delete
            && changed_set.contains(target.as_str()))
        .then(|| {
            let text = observed
                .get(target)
                .or_else(|| hydrated.get(target))
                .and_then(|file| file.text.as_deref());
            let resolved_names = facts_by_path
                .get(target)
                .map(|facts| {
                    facts
                        .edges
                        .iter()
                        .filter(|edge| edge.kind == "CALLS" && edge.target.is_some())
                        .filter_map(|edge| {
                            edge.evidence
                                .first()
                                .and_then(|evidence| evidence.get("callName"))
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .collect()
                })
                .unwrap_or_default();
            crate::ref_rows::RefUpdate {
                rows: text
                    .map_or_else(Vec::new, |text| crate::ref_rows::extract_refs(target, text)),
                resolved_names,
            }
        });
        let mut delta = file_delta_from_graph(
            target,
            target_events[target],
            facts_by_path.remove(target),
            target_file,
            provider_batches,
            DeltaStamp {
                source_clock,
                source_hash: &source_hash,
                config_digest: config_digest.clone(),
                observation: observation.clone(),
            },
            request,
        )?;
        delta.surface_hash = surface_snapshots
            .get(target)
            .map(|snapshot| snapshot.hash.clone());
        delta.surface_symbols = surface_snapshots
            .get(target)
            .and_then(|snapshot| snapshot.stored_symbols());
        delta.refs = refs;
        deltas.push(delta);
    }
    for path in &noop_paths {
        deltas.push(file_delta_from_graph(
            path,
            event_kind,
            None,
            observed.get(path),
            Vec::new(),
            DeltaStamp {
                source_clock,
                source_hash: &source_hash,
                config_digest: config_digest.clone(),
                observation: observation.clone(),
            },
            request,
        )?);
    }
    // Deletes first, then upserts, so the outcome does not depend on path order.
    deltas.sort_by_key(|delta| !matches!(delta.event_kind, EventKind::Delete));
    log.mark("deltas", deltas.len() as u64);
    context.check()?;
    let apply_options = ApplyOptions {
        cancellation: Some(context.cancellation.clone()),
        dependent_repairs,
        ..ApplyOptions::default()
    };
    match mode {
        RefreshMode::Whole => {
            let mut connection = open_store(db_path)?;
            connection.set_prepared_statement_cache_capacity(128);
            let transaction = connection
                .transaction()
                .map_err(|error| store_error(StoreError::Sqlite(error)))?;
            delta_store::apply_file_deltas_on(&transaction, &deltas, &apply_options)
                .map_err(|error| delta_error(context, error))?;
            if let (Some(aggregate), false) = (&source_aggregate, deltas.is_empty()) {
                crate::refresh_view::write_source_aggregate(&transaction, aggregate)?;
            }
            transaction
                .commit()
                .map_err(|error| store_error(StoreError::Sqlite(error)))?;
        }
        RefreshMode::Staged(stage) => {
            delta_store::apply_file_deltas_on(&stage.conn, &deltas, &apply_options)
                .map_err(|error| delta_error(context, error))?;
            if let (Some(aggregate), false) = (&source_aggregate, deltas.is_empty()) {
                crate::refresh_view::write_source_aggregate(&stage.conn, aggregate)?;
            }
            if stage.capture.get() {
                let source_aggregate = source_aggregate
                    .as_ref()
                    .filter(|_| !deltas.is_empty())
                    .map(crate::refresh_view::SourceAggregate::to_value);
                *stage.captured.borrow_mut() = Some(crate::refresh_progress::BatchOutput {
                    deltas,
                    dependent_repairs: apply_options.dependent_repairs.clone(),
                    source_aggregate,
                    deferred: deferred_dependents.len(),
                    invalidated: ordered.clone(),
                });
            }
        }
    }
    log.mark("apply", 0);
    let published = Published {
        deferred: deferred_dependents.len(),
        reused: (after_total as usize).saturating_sub(ordered.len()),
        invalidated: ordered,
    };
    if let RefreshMode::Staged(stage) = mode {
        // The stage's single commit publishes this batch with the others; repairs and the
        // response follow it.
        stage
            .deferred
            .set(stage.deferred.get() + published.deferred);
        stage.invalidated.borrow_mut().extend(published.invalidated);
        return Ok(Value::Null);
    }
    finish_incremental(request, context, root, db_path, &log, published)
}

pub(super) fn normalize_digest(value: &str) -> String {
    if value.starts_with("xxh128:") {
        value.to_owned()
    } else {
        format!("xxh128:{value}")
    }
}

/// True when a path the event says is there is one the scan leaves out (gone again, unreadable, over
/// the size limit) while the store still holds it, or is the new name of a rename. The path-scoped
/// refresh has no answer for these, and an event it refuses is replayed for ever.
pub(super) fn names_left_out_source(
    request: &BlueprintRequest,
    root: &Path,
    view: &RefreshView,
    pending: &[Value],
) -> Result<bool, BlueprintError> {
    let kind = parse_event_kind(request);
    if kind == Some(EventKind::Delete) {
        return Ok(false);
    }
    let mut named = pending
        .iter()
        .filter_map(Value::as_str)
        .map(graph::normalize_path);
    if kind == Some(EventKind::Rename) {
        let target = request
            .input
            .get("renameTo")
            .and_then(Value::as_str)
            .map(graph::normalize_path)
            .or_else(|| named.next_back());
        return match target {
            Some(path) => Ok(stable_explicit_file(root, &path)?.is_none()),
            None => Ok(false),
        };
    }
    for path in named {
        // A new file that may not be read is not gone either: discovery names it unread.
        if read_denied(&root.join(&path))
            || view.file_hash(&path)?.is_some() && stable_explicit_file(root, &path)?.is_none()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The file's record, or `None` for a path the full scan has no file for: gone, a folder now,
/// unreadable, over the size limit, or code that is not text.
pub(super) fn stable_explicit_file(
    root: &Path,
    path: &str,
) -> Result<Option<graph::FileRecord>, BlueprintError> {
    let absolute = root.join(path);
    // Waits out a refusal that passes; the read below answers for the file.
    let _ = crate::watch::DeniedRetry::new().read(|| fs::File::open(&absolute));
    let read = match stable_read_with_limit(&absolute, MAX_SOURCE_FILE_BYTES) {
        Ok(read) => read,
        Err(StableReadError::TooLarge { .. }) => return Ok(None),
        Err(StableReadError::Io(error))
            if crate::watch::unreadable(&error) || absolute.is_dir() =>
        {
            return Ok(None)
        }
        Err(error) => {
            return Err(BlueprintError::new(
                "blueprint_incremental_read_failed",
                format!("{path}: {error}"),
            ))
        }
    };
    if read.unstable {
        return Err(BlueprintError::new(
            "blueprint_incremental_unstable",
            format!("source changed during stable read: {path}"),
        ));
    }
    if graph::is_code_path(path) && read.bytes.contains(&0) {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&read.bytes).into_owned();
    Ok(Some(graph::FileRecord {
        path: path.to_owned(),
        absolute_path: absolute,
        size: read.bytes.len() as u64,
        bytes: read.bytes,
        content_hash: read.content_digest.clone(),
        semantic_content_hash: read.content_digest,
        text: Some(text),
    }))
}

pub(super) fn provider_batches_for_path(
    root: &Path,
    file: &graph::FileRecord,
    file_map: &dyn graph::FileLookup,
) -> Result<Vec<FactBatch>, BlueprintError> {
    let path = file.path.as_str();
    let one_file = [file.clone()];
    let context = crate::providers::ProviderContext {
        repo_root: root,
        files: &one_file,
        file_map,
    };
    let mut batches = Vec::new();
    for descriptor in crate::providers::registry() {
        let output = (descriptor.run)(&context);
        let nodes = output
            .nodes
            .into_iter()
            .filter(|node| node.path.as_deref() == Some(path))
            .collect::<Vec<_>>();
        let edges = output
            .edges
            .into_iter()
            .filter(|edge| {
                edge.evidence
                    .iter()
                    .any(|evidence| evidence.get("path").and_then(Value::as_str) == Some(path))
            })
            .collect::<Vec<_>>();
        if nodes.is_empty() && edges.is_empty() {
            continue;
        }
        let provider_version = nodes
            .iter()
            .flat_map(|node| node.evidence.iter())
            .chain(edges.iter().flat_map(|edge| edge.evidence.iter()))
            .find_map(|evidence| evidence.get("providerVersion").and_then(Value::as_str))
            .unwrap_or(graph::PROVIDER_VERSION);
        batches.push(FactBatch {
            provider_id: descriptor.id.to_owned(),
            provider_version: provider_version.to_owned(),
            nodes: nodes
                .into_iter()
                .map(|node| graph::node_store_value(&node))
                .collect(),
            edges: edges
                .into_iter()
                .filter_map(|edge| serde_json::to_value(edge).ok())
                .collect(),
            dependencies: Vec::new(),
        });
    }
    Ok(batches)
}

/// The source observation a delta seals with its rows.
pub(super) fn delta_source_observation(
    request: &BlueprintRequest,
    observation: Option<&crate::git_source_observation::GitSourceObservation>,
) -> Value {
    json!({"sourceClock": request.input.get("sourceClock"), "eventKind": request.input.get("eventKind"), "paths": request.input.get("paths"), "head": observation.map(|value| value.head.clone()), "dirty": observation.map(|value| value.dirty), "statusDigest": observation.map(|value| value.status_digest.clone()), "sealedAtUnixMs": now_unix_ms()})
}

/// What every delta of one batch is stamped with.
pub(super) struct DeltaStamp<'a> {
    pub(super) source_clock: i64,
    pub(super) source_hash: &'a str,
    pub(super) config_digest: Option<String>,
    pub(super) observation: Option<crate::git_source_observation::GitSourceObservation>,
}

pub(super) fn file_delta_from_graph(
    path: &str,
    event_kind: EventKind,
    facts: Option<graph::FileFacts>,
    file: Option<&graph::FileRecord>,
    provider_batches: Vec<FactBatch>,
    stamp: DeltaStamp<'_>,
    request: &BlueprintRequest,
) -> Result<FileDelta, BlueprintError> {
    let DeltaStamp {
        source_clock,
        source_hash,
        config_digest,
        observation,
    } = stamp;
    let mut delta = FileDelta {
        path: path.to_owned(),
        event_kind,
        source_clock: Some(source_clock),
        content_digest: file.map(|file| file.content_hash.clone()),
        size: file.map(|file| file.size as i64),
        source_hash: Some(source_hash.to_owned()),
        config_digest,
        source_observation: Some(delta_source_observation(request, observation.as_ref())),
        mtime_ms: file.and_then(|file| crate::inventory_check::mtime_ms(&file.absolute_path)),
        ..FileDelta::default()
    };
    if let Some(facts) = facts {
        let mut nodes = Vec::with_capacity(facts.nodes.len() + 1);
        nodes.push(graph::node_store_value(&facts.file));
        nodes.extend(facts.nodes.iter().map(graph::node_store_value));
        let dependencies = facts
            .edges
            .iter()
            .filter_map(|edge| {
                let target = edge.target.as_deref()?.strip_prefix("file:")?;
                let reason = match edge.kind.as_str() {
                    "IMPORTS" | "IMPORT" => "import",
                    "CALLS" | "CALL" => "call",
                    "ROUTES" | "ROUTE" => "route",
                    "SCHEMA" | "SCHEMAS" => "schema",
                    "CONFIG" | "CONFIGURES" => "config",
                    "MANIFEST" | "MANIFESTS" => "manifest",
                    _ => "schema",
                };
                Some((target.to_owned(), path.to_owned(), reason.to_owned()))
            })
            .collect();
        delta.content_digest = Some(facts.content_digest);
        delta.file_report =
            Some(serde_json::to_value(facts.report).map_err(|error| {
                BlueprintError::new("blueprint_delta_failed", error.to_string())
            })?);
        // This batch is the merged replacement for one source path. An empty
        // provider id deliberately selects all prior owners, including
        // lexical/tree-sitter rows created by complete construction, so a
        // repair cannot leave stale facts from another provider behind.
        delta.fact_batches.push(FactBatch {
            provider_id: String::new(),
            provider_version: graph::PROVIDER_VERSION.into(),
            nodes,
            edges: facts
                .edges
                .into_iter()
                .filter_map(|edge| serde_json::to_value(edge).ok())
                .collect(),
            dependencies,
        });
        delta.fact_batches.extend(provider_batches);
    }
    Ok(delta)
}

/// A Build/Refresh with no explicit change set whose sealed source observation
/// equals the live HEAD and worktree fingerprint has nothing to apply: answer
/// from the envelope and row counts without materialising the graph (#635).
pub(super) fn unchanged_generation_response(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
) -> Result<Option<Value>, BlueprintError> {
    let explicit_paths = request
        .input
        .get("paths")
        .and_then(Value::as_array)
        .is_some_and(|paths| paths.iter().any(|path| path.as_str() != Some(".git/HEAD")));
    if explicit_paths {
        return Ok(None);
    }
    let Some(live) = crate::git_source_observation::git_source_observation(&root.to_string_lossy())
    else {
        return Ok(None);
    };
    let status = post_apply_status(db_path)?;
    let sealed_matches = status.complete
        && status
            .source_observation
            .get("head")
            .and_then(Value::as_str)
            == Some(live.head.as_str())
        && status
            .source_observation
            .get("dirty")
            .and_then(Value::as_bool)
            == Some(live.dirty)
        && status
            .source_observation
            .get("statusDigest")
            .and_then(Value::as_str)
            == Some(live.status_digest.as_str());
    if !sealed_matches {
        return Ok(None);
    }
    let connection = store::open_store_read_only(db_path).map_err(store_error)?;
    let (nodes, edges) = store::stored_graph_rows(&connection).map_err(store_error)?;
    drop(connection);
    bounded_generation_response(
        request,
        json!({
            "schemaVersion":1,"operation":request.method.as_str(),"state":"fresh","refreshMode":"incremental_noop",
            "generationId":status.generation_id,"repoRoot":root.to_string_lossy(),"storePath":db_path.to_string_lossy(),
            "sourceHash":status.source_hash,"complete":status.complete,"truncationReasons":status.truncation_reasons,
            "counts":{"nodes":nodes,"edges":edges,"files":status.files},
            "sourceObservation":status.source_observation
        }),
    )
    .map(Some)
}

/// Node and edge rows of the store at `db_path`, when it opens and can be counted. A missing or
/// unreadable store has no count.
pub(super) fn countable_rows(db_path: &Path) -> Option<u64> {
    if !db_path.is_file() {
        return None;
    }
    let connection = store::open_store_read_only(db_path).ok()?;
    let (nodes, edges) = store::stored_graph_rows(&connection).ok()?;
    Some(nodes.saturating_add(edges))
}
