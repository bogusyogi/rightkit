use super::*;

pub(super) fn set_supervisor_stage(stage: &Arc<Mutex<String>>, value: &str) {
    if let Ok(mut current) = stage.lock() {
        *current = value.to_owned();
    }
}

pub(super) fn supervisor_stage(stage: &Arc<Mutex<String>>) -> String {
    stage
        .lock()
        .map(|current| current.clone())
        .unwrap_or_else(|_| "unknown".to_owned())
}

pub(super) fn retry_cooldown(attempts: u32) -> Duration {
    let policy = rightkit_sync::BackoffPolicy {
        base_secs: 900.0,
        max_secs: 3_600.0,
        pending_floor_secs: 0.0,
    };
    Duration::from_secs_f64(policy.delay_secs(attempts, None))
}

pub(super) fn retry_due(
    failures: &std::collections::HashMap<String, (u32, Instant)>,
    key: &str,
    now: Instant,
) -> bool {
    match failures.get(key) {
        Some((attempts, last)) => now.saturating_duration_since(*last) >= retry_cooldown(*attempts),
        None => true,
    }
}

pub(super) fn blueprint_retry_path() -> PathBuf {
    crate::paths::state_root()
        .join("runtime")
        .join("blueprint-retry.json")
}

pub(super) fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn short_failure_reason(error: &str) -> String {
    error.chars().take(300).collect()
}

pub(super) fn load_blueprint_retry() -> RetryMaps {
    let path = blueprint_retry_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => return Default::default(),
    };
    let record = match serde_json::from_str::<BlueprintRetryRecord>(&text) {
        Ok(record) => record,
        Err(error) => {
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "resident_blueprint_retry_state",
                "stage": "unreadable",
                "error": error.to_string()
            }));
            return Default::default();
        }
    };
    let now_ms = unix_ms_now();
    let now = Instant::now();
    let mut reasons = std::collections::HashMap::new();
    let failures = record
        .build_failures
        .into_iter()
        .map(|(root, failure)| {
            let age = Duration::from_millis(now_ms.saturating_sub(failure.last_failure_unix_ms));
            let last = now.checked_sub(age).unwrap_or(now);
            let reason = if failure.reason.trim().is_empty() {
                "Previous failure reason unavailable after restart".to_owned()
            } else {
                short_failure_reason(&failure.reason)
            };
            reasons.insert(root.clone(), reason);
            (root, (failure.attempts, last))
        })
        .collect();
    let oversized = record
        .oversized
        .into_iter()
        .map(|(root, entry)| (root, (entry.limit, entry.reason)))
        .collect();
    (failures, reasons, oversized)
}

pub(super) fn save_blueprint_retry(state: &ResidentBlueprintState) {
    let now_ms = unix_ms_now();
    let now = Instant::now();
    let record = BlueprintRetryRecord {
        build_failures: state
            .build_failures
            .iter()
            .map(|(root, (attempts, last))| {
                let age_ms = now.saturating_duration_since(*last).as_millis() as u64;
                (
                    root.clone(),
                    RetryFailureRecord {
                        attempts: *attempts,
                        last_failure_unix_ms: now_ms.saturating_sub(age_ms),
                        reason: state
                            .build_failure_reasons
                            .get(root)
                            .cloned()
                            .unwrap_or_default(),
                    },
                )
            })
            .collect(),
        oversized: state
            .oversized
            .iter()
            .map(|(root, (limit, reason))| {
                (
                    root.clone(),
                    OversizedRecord {
                        limit: *limit,
                        reason: reason.clone(),
                    },
                )
            })
            .collect(),
    };
    let path = blueprint_retry_path();
    let Ok(bytes) = serde_json::to_vec_pretty(&record) else {
        return;
    };
    let options = rightkit_fs::AtomicOptions {
        create_parents: true,
        ..Default::default()
    };
    let written = rightkit_fs::atomic_write_with(&path, options, |file| file.write_all(&bytes));
    if let Err(error) = written {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "resident_blueprint_retry_state",
            "stage": "save_failed",
            "error": error.to_string()
        }));
    }
}

pub fn start_resident_blueprint() -> Result<(), String> {
    crate::paths::install_blueprint_state_root();
    let slot = RESIDENT_BLUEPRINT.get_or_init(|| Mutex::new(None));
    let mut current = slot
        .lock()
        .map_err(|_| "resident Blueprint state unavailable".to_string())?;
    if let Some(existing) = current.as_mut() {
        let running = existing
            .state
            .lock()
            .map(|state| {
                (state.enrolled_repo_count == 0
                    || state.repos.len() == state.enrolled_repo_count as usize)
                    && state
                        .repos
                        .iter()
                        .all(|repo| repo.service.status() == ServiceStatus::Running)
            })
            .unwrap_or(false);
        if running {
            return Ok(());
        }
        existing.stop_bounded(RESIDENT_SUPERVISOR_STOP_TIMEOUT)?;
    }
    current.take();
    crate::sensor_hub::start(crate::sensor_hub::SensorHost {
        build: crate::paths::HOST_BUILD,
        complete_file: crate::blueprint_wire::complete_file,
        routed_label: crate::paths::ROUTED_CHECK_LABEL,
    });
    let registry =
        crate::authorization::load_installation_registry().map_err(|error| error.to_string())?;
    let (roots, skipped_roots) = enrolled_roots(&registry)?;
    emit_skipped_root_events(&skipped_roots);
    let cancellation = CancellationToken::new();
    let supervisor_stage = Arc::new(Mutex::new(String::from("startup")));
    let enrolled_repo_count = roots.len() as u64;
    let (build_failures, build_failure_reasons, oversized) = load_blueprint_retry();
    let state = Arc::new(Mutex::new(ResidentBlueprintState {
        enrolled_repo_count,
        repos: Vec::new(),
        registry_error: None,
        cancellation,
        build_failures,
        build_failure_reasons,
        oversized,
        skipped_roots,
        initialization_completed: false,
        supervisor_stage: Arc::clone(&supervisor_stage),
        watcher_panics: 0,
        last_watcher_panic: None,
    }));
    let lifecycle = lifecycle_control();
    let supervised = Arc::clone(&state);
    let supervisor_lifecycle = lifecycle.clone();
    let supervisor = std::thread::Builder::new()
        .name("membrane-blueprint-resident-watcher".into())
        .spawn(move || {
            crate::lifecycle_log::emit(serde_json::json!({"event":"resident_blueprint_initialization", "stage":"started", "enrolledRepoCount": enrolled_repo_count}));
            let wake = supervisor_lifecycle.new_wake();
            let mut panics_in_a_row: u32 = 0;
            loop {
                let started = Instant::now();
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut idle_wait = RESIDENT_SUPERVISE_MIN;
                    let mut last_fingerprint = String::new();
                    let mut last_registry_stat: Option<(std::time::SystemTime, u64)> = None;
                    let mut last_reconcile_at: Option<Instant> = None;
                    let mut authority_was_open = false;
                    let registry_path = crate::authorization::default_registry_path();
                    let start_registry_watch = || {
                        let path = registry_path.as_ref()?;
                        let dir = path.parent()?.to_path_buf();
                        let name = path.file_name()?.to_str()?.to_owned();
                        crate::wake::watch_dir_into(&dir, move |file| file.starts_with(&name), &wake)
                    };
                    let mut registry_watch = start_registry_watch();
                    while !supervisor_lifecycle.shutdown_requested() {
                        if !registry_watch.as_ref().is_some_and(|watch| watch.is_live()) {
                            registry_watch = start_registry_watch();
                        }
                        if supervisor_lifecycle.background_authority_open() {
                            set_supervisor_stage(&supervisor_stage, "supervise");
                            if !supervise_resident_repositories(
                                &supervised,
                                supervisor_lifecycle.background_blueprint_cancellation_token(),
                            ) {
                                break;
                            }
                            crate::sensor_hub::tick();
                            let stat = registry_file_stat();
                            let settled = resident_is_settled(&supervised);
                            let skip = settled
                                && authority_was_open
                                && stat.is_some()
                                && stat == last_registry_stat
                                && last_reconcile_at.is_some_and(|at| at.elapsed() < RESIDENT_RECONCILE_MAX);
                            if !skip {
                                set_supervisor_stage(&supervisor_stage, "reconcile");
                                reconcile_resident_repositories(
                                    &supervised,
                                    &supervisor_stage,
                                    supervisor_lifecycle.background_blueprint_cancellation_token(),
                                );
                                last_registry_stat = stat;
                                last_reconcile_at = Some(Instant::now());
                            }
                            authority_was_open = true;
                        } else {
                            authority_was_open = false;
                            set_supervisor_stage(&supervisor_stage, "holder_drain");
                            drain_resident_repositories(&supervised);
                        }
                        set_supervisor_stage(&supervisor_stage, "idle");
                        let fingerprint = resident_state_fingerprint(&supervised);
                        if fingerprint == last_fingerprint {
                            idle_wait = (idle_wait * 2).min(RESIDENT_SUPERVISE_MAX);
                        } else {
                            idle_wait = RESIDENT_SUPERVISE_MIN;
                            last_fingerprint = fingerprint;
                        }
                        let registry_watched = registry_watch.as_ref().is_some_and(|watch| watch.is_live());
                        let wait_for = if registry_watched
                            && (!supervisor_lifecycle.background_authority_open()
                                || resident_is_settled(&supervised)
                                || resident_is_waiting(&supervised))
                        {
                            crate::wake::BACKSTOP
                        } else {
                            idle_wait
                        };
                        sleep_until_or_shutdown(&wake, wait_for);
                    }
                }));
                let Err(payload) = outcome else {
                    break;
                };
                if started.elapsed() >= RESIDENT_PANIC_STREAK_RESET {
                    panics_in_a_row = 0;
                }
                panics_in_a_row = panics_in_a_row.saturating_add(1);
                let backoff = resident_panic_backoff(panics_in_a_row);
                record_resident_watcher_panic(&supervised, &supervisor_stage, payload.as_ref(), backoff);
                sleep_until_or_shutdown(&wake, backoff);
                if supervisor_lifecycle.shutdown_requested() {
                    break;
                }
            }
            crate::lifecycle_log::emit(serde_json::json!({"event":"resident_blueprint_initialization", "stage":"stopped"}));
            crate::sensor_hub::shutdown();
            drain_resident_repositories(&supervised);
        })
        .map_err(|error| {
            drain_resident_repositories(&state);
            format!("resident Blueprint supervisor unavailable: {error}")
        })?;
    let ledger_supervised = Arc::clone(&state);
    let ledger_lifecycle = lifecycle.clone();
    let ledger_supervisor = std::thread::Builder::new()
        .name("membrane-ledger-maintenance".into())
        .spawn(move || {
            let wake = ledger_lifecycle.new_wake();
            let mut next_at = Instant::now();
            let mut owner_retry_at = Instant::now();
            while !ledger_lifecycle.shutdown_requested() {
                if ledger_lifecycle.background_authority_open() {
                    if crate::ledger::service::owner_status().0 != "open"
                        && Instant::now() >= owner_retry_at
                    {
                        owner_retry_at = Instant::now() + LEDGER_OWNER_RETRY_INTERVAL;
                        match crate::ledger::service::install_owner_attempt() {
                            Ok(()) => {
                                next_at = Instant::now();
                                crate::lifecycle_log::emit(serde_json::json!({
                                    "event": "resident_ledger_owner",
                                    "stage": "open",
                                }));
                            }
                            Err(error) => crate::lifecycle_log::emit(serde_json::json!({
                                "event": "resident_ledger_owner",
                                "stage": "retrying",
                                "error": error,
                            })),
                        }
                    }
                    if Instant::now() >= next_at {
                        reconcile_resident_ledger(&ledger_supervised, &ledger_lifecycle);
                        reconcile_resident_transcripts(&ledger_lifecycle);
                        next_at = Instant::now() + LEDGER_MAINTENANCE_INTERVAL;
                    }
                }
                let wait_for = if ledger_lifecycle.background_authority_open() {
                    next_at
                        .saturating_duration_since(Instant::now())
                        .clamp(Duration::from_millis(1), crate::wake::BACKSTOP)
                } else {
                    crate::wake::BACKSTOP
                };
                sleep_until_or_shutdown(&wake, wait_for);
            }
        });
    let ledger_supervisor = match ledger_supervisor {
        Ok(thread) => thread,
        Err(error) => {
            if let Ok(state) = state.lock() {
                state.cancellation.cancel();
            }
            lifecycle.request_drain(Some("ledger_supervisor_spawn_failed"));
            if supervisor.join().is_err() {
                stderr_line!("resident Ledger supervisor panicked");
            }
            drain_resident_repositories(&state);
            return Err(format!("resident Ledger maintenance unavailable: {error}"));
        }
    };
    *current = Some(ResidentBlueprint {
        state,
        lifecycle,
        supervisor: Some(supervisor),
        ledger_supervisor: Some(ledger_supervisor),
    });
    Ok(())
}

pub(super) fn enrolled_roots(
    registry: &crate::authorization::InstallationRegistryV1,
) -> Result<(Vec<PathBuf>, std::collections::BTreeMap<String, String>), String> {
    let mut roots = Vec::new();
    let mut skipped = std::collections::BTreeMap::new();
    for binding in registry.bindings() {
        match PathBuf::from(&binding.root).canonicalize() {
            Ok(root) if root.is_dir() => roots.push(root),
            Ok(root) => {
                skipped.insert(
                    root.to_string_lossy().into_owned(),
                    "not_a_directory".into(),
                );
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                skipped.insert(binding.root.clone(), "missing".into());
            }
            Err(error) => {
                skipped.insert(binding.root.clone(), format!("unavailable: {error}"));
            }
        }
    }
    roots.sort_by(|left, right| left.to_string_lossy().cmp(&right.to_string_lossy()));
    roots.dedup();
    Ok((roots, skipped))
}

pub(super) fn emit_skipped_root_events(skipped: &std::collections::BTreeMap<String, String>) {
    for (root, reason) in skipped {
        emit_skipped_root_event(root, reason);
    }
}

pub(super) fn emit_skipped_root_event(root: &str, detail: &str) {
    let (reason, error) = detail
        .strip_prefix("unavailable: ")
        .map_or((detail, None), |error| ("unavailable", Some(error)));
    let mut event = serde_json::json!({
        "event": "resident_blueprint_enrollment_skipped",
        "reason": reason,
        "root": root
    });
    if let Some(error) = error {
        event["error"] = serde_json::Value::String(error.to_string());
    }
    crate::lifecycle_log::emit(event);
}

pub(super) fn record_skipped_root_transitions(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    skipped: &std::collections::BTreeMap<String, String>,
    available_roots: &[PathBuf],
) {
    let Ok(mut state) = state.lock() else { return };
    let (new_or_changed, recovered) = skipped_root_transitions(&state.skipped_roots, skipped);
    let new_or_changed = new_or_changed
        .into_iter()
        .map(|(root, reason)| (root.clone(), reason.clone()))
        .collect::<Vec<_>>();
    let recovered = recovered
        .into_iter()
        .filter(|root| {
            available_roots
                .iter()
                .any(|candidate| candidate.to_string_lossy() == root.as_str())
        })
        .cloned()
        .collect::<Vec<_>>();
    state.skipped_roots = skipped.clone();
    drop(state);
    for (root, reason) in new_or_changed {
        emit_skipped_root_event(&root, &reason);
    }
    for root in recovered {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "resident_blueprint_enrollment_recovered",
            "root": root
        }));
    }
}

pub(super) fn skipped_root_transitions<'a>(
    previous: &'a std::collections::BTreeMap<String, String>,
    current: &'a std::collections::BTreeMap<String, String>,
) -> (Vec<(&'a String, &'a String)>, Vec<&'a String>) {
    let changed = current
        .iter()
        .filter(|(root, reason)| previous.get(*root) != Some(*reason))
        .collect();
    let recovered = previous
        .keys()
        .filter(|root| !current.contains_key(*root))
        .collect();
    (changed, recovered)
}

pub(super) fn move_foreign_owned_graph_sidecars_aside(root: &Path) {
    let db = rightkit_repo_graph::graph_dir::graph_db_path(root);
    let Some(db_name) = db.file_name().map(std::ffi::OsString::from) else {
        return;
    };
    let stamp = unix_ms_now() / 1000;
    for suffix in ["-wal", "-shm"] {
        let mut name = db_name.clone();
        name.push(suffix);
        let sidecar = db.with_file_name(&name);
        if !matches!(
            rightkit_fs::restrict_owner_only(&sidecar),
            Err(rightkit_fs::FsError::NotOwned(_))
        ) {
            continue;
        }
        let mut aside_name = name;
        aside_name.push(format!(".admin-owned-{stamp}"));
        let aside = db.with_file_name(aside_name);
        let outcome = rightkit_fs::publish_file_with(
            &sidecar,
            &aside,
            rightkit_fs::AtomicWriteOptions {
                durable: false,
                ..rightkit_fs::AtomicWriteOptions::default()
            },
        );
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "resident_blueprint_graph_sidecar_repair",
            "stage": if outcome.is_ok() { "completed" } else { "failed" },
            "root": root,
            "path": sidecar,
            "movedTo": aside,
            "error": outcome.err().map(|error| error.to_string()),
        }));
    }
}

pub(super) fn dispatch_resident_build(
    service: &NativeService,
    build: BlueprintRequest,
    parent: &CancellationToken,
) -> Result<rightkit_repo_graph::BlueprintResponse, String> {
    use rightkit_repo_graph::memory::MEMBRANE_FOOTPRINT_CAP_BYTES;
    use std::sync::mpsc::{self, RecvTimeoutError};

    let pid =
        std::num::NonZeroU32::new(std::process::id()).ok_or("resident process id unavailable")?;
    let check = || -> Result<(), String> {
        if parent.is_cancelled() {
            return Err("resident Blueprint startup cancelled".into());
        }
        let bytes = rightkit_child_process::process_usage_of(pid)
            .map_err(|error| format!("resident Blueprint footprint unavailable: {error}"))?
            .usage
            .footprint_bytes;
        if bytes > MEMBRANE_FOOTPRINT_CAP_BYTES {
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "resident_blueprint_build_pressure",
                "footprintBytes": bytes,
                "limitBytes": MEMBRANE_FOOTPRINT_CAP_BYTES,
            }));
            return Err(format!(
                "resident Blueprint build stopped at {bytes} bytes (limit {MEMBRANE_FOOTPRINT_CAP_BYTES})"
            ));
        }
        Ok(())
    };

    check()?;
    std::thread::scope(|scope| {
        let local = CancellationToken::new();
        let token = local.clone();
        let (finished, signal) = mpsc::channel::<()>();
        let monitor = std::thread::Builder::new()
            .name("membrane-build-guard".into())
            .spawn_scoped(scope, move || {
                while let Err(RecvTimeoutError::Timeout) =
                    signal.recv_timeout(Duration::from_millis(100))
                {
                    if let Err(error) = check() {
                        token.cancel();
                        return Err(error);
                    }
                }
                Ok(())
            })
            .map_err(|error| format!("could not monitor resident build: {error}"))?;
        let result = service
            .start_with_cancellation(local.clone())
            .map_err(|error| format!("resident Blueprint startup service start: {error}"))
            .map(|_| service.dispatch(build, local));
        drop(finished);
        monitor
            .join()
            .map_err(|_| "resident build guard failed")??;
        check()?;
        result
    })
}

pub(super) fn resident_build_request(root: &str) -> BlueprintRequest {
    let mut build = BlueprintRequest::new(
        format!("resident-build-{}", std::process::id()),
        Operation::Build,
        root,
    );
    build.deadline_ms = rightkit_repo_graph::model::MAX_BUILD_DEADLINE_MS;
    build
}

pub(super) fn preserved_deferral(
    error: &rightkit_repo_graph::BlueprintError,
) -> Option<&serde_json::Value> {
    error.details.as_ref().filter(|details| {
        error.code == RESIDENT_REFRESH_DEFERRED
            && details
                .get("preservedGeneration")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
    })
}

pub(super) fn build_resident_repo(
    root: &Path,
    cancellation: &CancellationToken,
) -> Result<ResidentRepo, String> {
    let started = std::time::Instant::now();
    crate::lifecycle_log::emit(
        serde_json::json!({"event":"resident_blueprint_repository_build", "stage":"started", "root":root}),
    );
    move_foreign_owned_graph_sidecars_aside(root);
    let mut watcher = rightkit_repo_graph::watch::SnapshotConfig::new(root.to_path_buf())
        .snapshot_interval_ms(RESIDENT_SNAPSHOT_INTERVAL_MS)
        .healthy_snapshot_interval_ms(RESIDENT_HEALTHY_SNAPSHOT_INTERVAL_MS);
    watcher.max_bytes = RESIDENT_SNAPSHOT_MAX_BYTES;
    let service = Arc::new(NativeService::from_operation(
        rightkit_repo_graph::NativeBlueprintOperation,
        ServiceConfig::new(root.to_path_buf()).with_watcher(watcher),
    ));
    let build = resident_build_request(&root.to_string_lossy());
    let result = dispatch_resident_build(&service, build, cancellation);
    crate::lifecycle_log::emit(serde_json::json!({
        "event": "resident_blueprint_repository_build",
        "stage": if result.as_ref().is_ok_and(|response| response.ok) { "completed" } else { "failed" },
        "root": root,
        "elapsedMs": started.elapsed().as_millis(),
    }));
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            if let Err(drain) = service.drain() {
                stderr_line!("resident Blueprint drain failed: {drain:?}");
            }
            drop(service);
            rightkit_repo_graph::memory::release_unused_memory();
            return Err(error);
        }
    };
    let generation_id = response
        .result
        .as_ref()
        .and_then(|result| result.get("generationId"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let complete = response
        .result
        .as_ref()
        .and_then(|result| result.get("complete"))
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    if !response.ok {
        if let Some(error) = response.error.as_ref() {
            let details = preserved_deferral(error);
            let stored_id = details
                .and_then(|value| value.get("generationId"))
                .and_then(serde_json::Value::as_str);
            if let (Some(details), Some(stored_id)) = (details, stored_id) {
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_blueprint_refresh_deferred", "root":root, "reason":error.code}),
                );
                return Ok(ResidentRepo {
                    root: root.to_string_lossy().into_owned(),
                    service,
                    generation_id: stored_id.to_owned(),
                    generation_complete: details
                        .get("complete")
                        .and_then(serde_json::Value::as_bool)
                        == Some(true),
                    rebuild_due: false,
                });
            }
        }
    }
    if !response.ok || generation_id.is_none() {
        let detail = response
            .error
            .map(|error| {
                format!(
                    "resident Blueprint startup initial build {}: {}",
                    error.code, error.message
                )
            })
            .unwrap_or_else(|| "resident Blueprint startup initial build failed".into());
        if let Err(error) = service.drain() {
            stderr_line!("resident Blueprint drain failed: {error:?}");
        }
        drop(service);
        rightkit_repo_graph::memory::release_unused_memory();
        return Err(detail);
    }
    let Some(generation_id) = generation_id else {
        if let Err(error) = service.drain() {
            stderr_line!("resident Blueprint drain failed: {error:?}");
        }
        return Err("resident Blueprint startup initial build returned no generation".into());
    };
    Ok(ResidentRepo {
        root: root.to_string_lossy().into_owned(),
        service,
        generation_id,
        generation_complete: complete,
        rebuild_due: false,
    })
}

pub(super) fn resident_panic_backoff(panics_in_a_row: u32) -> Duration {
    RESIDENT_PANIC_BACKOFF_MIN
        .saturating_mul(1u32 << panics_in_a_row.saturating_sub(1).min(5))
        .min(RESIDENT_PANIC_BACKOFF_MAX)
}

pub(super) fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic payload".to_owned())
}

/// Records a caught watcher panic in the resident status and the lifecycle log. A panic while
/// holding the state or stage lock poisons it, and every later `lock()` would then fail and end
/// the watcher for good, so the poison is cleared here: the state is plain data and the next
/// reconcile pass rebuilds whatever the interrupted pass left half done.
pub(super) fn record_resident_watcher_panic(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    stage: &Arc<Mutex<String>>,
    payload: &(dyn std::any::Any + Send),
    backoff: Duration,
) {
    let message = panic_payload_message(payload);
    let died_in = stage
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    stage.clear_poison();
    let restarts = {
        let mut guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.watcher_panics = guard.watcher_panics.saturating_add(1);
        guard.last_watcher_panic = Some(format!(
            "resident Blueprint watcher panicked in stage {died_in}: {message} (restart {})",
            guard.watcher_panics
        ));
        guard.watcher_panics
    };
    state.clear_poison();
    set_supervisor_stage(stage, "panic_backoff");
    crate::lifecycle_log::emit(serde_json::json!({
        "event": "resident_blueprint_watcher_panic",
        "stage": "failed",
        "panicStage": died_in,
        "error": message,
        "restartCount": restarts,
        "backoffMs": backoff.as_millis() as u64,
    }));
}

/// (mtime, len) of the installation registry file the reconcile reads.
/// `None` when unresolvable or absent, which always forces a reload.
pub(super) fn registry_file_stat() -> Option<(std::time::SystemTime, u64)> {
    let path = crate::authorization::default_registry_path()?;
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// True when a reconcile has nothing pending: initialized, no registry error,
/// no failed or oversized builds awaiting retry.
pub(super) fn resident_is_settled(state: &Arc<Mutex<ResidentBlueprintState>>) -> bool {
    state.lock().is_ok_and(|state| {
        state.initialization_completed
            && state.registry_error.is_none()
            && state.build_failures.is_empty()
            && state.oversized.is_empty()
    })
}

/// Blocks up to `total`; a drain, an authority change or a file event wakes it at once.
pub(super) fn sleep_until_or_shutdown(wake: &crate::wake::Wake, total: Duration) {
    wake.wait(total);
}

/// Cheap digest of everything a supervisor pass can change; equal digests
/// across passes mean the resident is idle.
pub(super) fn resident_state_fingerprint(state: &Arc<Mutex<ResidentBlueprintState>>) -> String {
    let Ok(state) = state.lock() else {
        return String::new();
    };
    let mut out = format!(
        "{}|{:?}|{}|{}|{}",
        state.enrolled_repo_count,
        state.registry_error,
        state.initialization_completed,
        state.build_failures.len(),
        state.oversized.len()
    );
    for repo in &state.repos {
        out.push_str(&format!(
            "|{}:{}:{}",
            repo.root, repo.generation_id, repo.generation_complete
        ));
    }
    out
}

/// Unsettled, but with nothing to do yet: every enrolled root is either built,
/// over the snapshot limit, or failed and still inside its retry cooldown. An
/// oversized root or a persistently failing build never settles, so without this
/// the supervisor would poll at its short cadence for as long as it runs.
pub(super) fn resident_is_waiting(state: &Arc<Mutex<ResidentBlueprintState>>) -> bool {
    state.lock().is_ok_and(|state| {
        let skipped = |key: &str| {
            state
                .oversized
                .get(key)
                .is_some_and(|(limit, _)| *limit == RESIDENT_SNAPSHOT_MAX_BYTES)
        };
        let now = Instant::now();
        let covered = state
            .repos
            .iter()
            .map(|repo| repo.root.as_str())
            .chain(state.build_failures.keys().map(String::as_str))
            .chain(
                state
                    .oversized
                    .keys()
                    .map(String::as_str)
                    .filter(|key| skipped(key)),
            )
            .collect::<std::collections::BTreeSet<_>>();
        state.enrolled_repo_count > 0
            && covered.len() as u64 >= state.enrolled_repo_count
            && state
                .build_failures
                .keys()
                .all(|key| skipped(key) || !retry_due(&state.build_failures, key, now))
            && state
                .repos
                .iter()
                .all(|repo| !repo.rebuild_due || state.build_failures.contains_key(&repo.root))
    })
}

pub(super) fn supervise_resident_repositories(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    background_cancellation: CancellationToken,
) -> bool {
    let services = {
        let Ok(state) = state.lock() else {
            return false;
        };
        state
            .repos
            .iter()
            .map(|repo| {
                (
                    repo.root.clone(),
                    Arc::clone(&repo.service),
                    repo.rebuild_due,
                )
            })
            .collect::<Vec<_>>()
    };
    let cancellation = state
        .lock()
        .map(|state| state.cancellation.clone())
        .unwrap_or_default();
    let restart_policy = rightkit_sync::BackoffPolicy {
        base_secs: 5.0,
        max_secs: 900.0,
        pending_floor_secs: 0.0,
    };
    let mut failed = Vec::new();
    let mut recovered = Vec::new();
    for (root, service, rebuild_due) in &services {
        let restarting = service.status() != ServiceStatus::Running;
        let status = if restarting {
            let readiness = service.readiness();
            let wait = Duration::from_secs_f64(
                restart_policy.delay_secs(readiness.consecutive_failures, None),
            );
            let waiting = readiness.last_error.as_ref().is_some_and(|last| {
                let waited_ms = unix_ms_now().saturating_sub(last.at_unix_ms);
                Duration::from_millis(waited_ms) < wait
            });
            if waiting {
                continue;
            }
            if let Ok(mut state) = state.lock() {
                for repo in state.repos.iter_mut().filter(|repo| &repo.root == root) {
                    repo.rebuild_due = true;
                }
            }
            let started = service.start_with_cancellation(cancellation.clone());
            if service.readiness().restarts == readiness.restarts {
                continue;
            }
            if let Err(error) = started {
                stderr_line!("resident Blueprint restart failed: {error:?}");
            }
            service.status()
        } else {
            service.supervise_with_cancellation(cancellation.clone())
        };
        if cancellation.is_cancelled() {
            break;
        }
        if restarting
            && status != ServiceStatus::Running
            && service
                .readiness()
                .last_error
                .is_some_and(|last| last.code == RESIDENT_REFRESH_DEFERRED)
        {
            if let Err(error) = service.drain() {
                stderr_line!("resident Blueprint drain failed: {error:?}");
            }
            if let Ok(mut state) = state.lock() {
                state.repos.retain(|repo| &repo.root != root);
            }
            crate::lifecycle_log::emit(
                serde_json::json!({"event":"resident_blueprint_refresh_deferred", "root":root, "reason":RESIDENT_REFRESH_DEFERRED}),
            );
            recovered.push(root.clone());
            continue;
        }
        let detail = if status == ServiceStatus::Running {
            if !restarting {
                let due = *rebuild_due
                    && state.lock().is_ok_and(|state| {
                        !state
                            .build_failures
                            .get(root)
                            .is_some_and(|(attempts, last)| {
                                let wait = restart_policy.delay_secs(*attempts, None);
                                last.elapsed() < Duration::from_secs_f64(wait)
                            })
                    });
                if !due {
                    continue;
                }
            }
            let mut build = resident_build_request(root);
            build.input["rebuildAtMs"] = serde_json::json!(unix_ms_now());
            let built = dispatch_resident_build(service, build, &background_cancellation);
            rightkit_repo_graph::memory::release_unused_memory();
            if background_cancellation.is_cancelled() {
                break;
            }
            let error = match built {
                Ok(response) if response.ok => {
                    recovered.push(root.clone());
                    continue;
                }
                Ok(response)
                    if response
                        .error
                        .as_ref()
                        .and_then(preserved_deferral)
                        .is_some() =>
                {
                    crate::lifecycle_log::emit(
                        serde_json::json!({"event":"resident_blueprint_refresh_deferred", "root":root, "reason":RESIDENT_REFRESH_DEFERRED}),
                    );
                    recovered.push(root.clone());
                    continue;
                }
                Ok(response) => response.error.map_or_else(
                    || "build failed without detail".to_owned(),
                    |error| format!("{}: {}", error.code, error.message),
                ),
                Err(error) => error,
            };
            format!("resident Blueprint rebuild {root}: {error}")
        } else {
            let readiness = service.readiness();
            format!(
                "resident Blueprint watcher {root}: {:?}: {}",
                readiness.status,
                readiness
                    .detail
                    .as_deref()
                    .unwrap_or("watcher unavailable without detail")
            )
        };
        if detail.contains("snapshot limit exceeded") {
            if let Err(error) = service.drain() {
                stderr_line!("resident Blueprint drain failed: {error:?}");
            }
            skip_oversized_repository(state, root, &detail);
            continue;
        }
        crate::lifecycle_log::emit(
            serde_json::json!({"event":"resident_blueprint_supervision", "stage":"failed", "root":root, "error":detail}),
        );
        failed.push((root.clone(), detail));
    }
    if let Ok(mut state) = state.lock() {
        if let Some((_, detail)) = failed.first() {
            state.registry_error = Some(detail.clone());
        }
        for (root, detail) in &failed {
            state
                .build_failure_reasons
                .insert(root.clone(), short_failure_reason(detail));
            let entry = state
                .build_failures
                .entry(root.clone())
                .or_insert((0, Instant::now()));
            entry.0 = entry.0.saturating_add(1);
            entry.1 = Instant::now();
        }
        for root in &recovered {
            state.build_failure_reasons.remove(root);
            state.build_failures.remove(root);
        }
        if !failed.is_empty() || !recovered.is_empty() {
            save_blueprint_retry(&state);
        }
        for repo in &mut state.repos {
            if recovered.contains(&repo.root) {
                repo.rebuild_due = false;
            }
            if let Some((generation_id, complete)) = repo.service.generation_metadata() {
                repo.generation_id = generation_id;
                repo.generation_complete = complete;
            }
        }
    }
    true
}

pub(super) fn skip_oversized_repository(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    key: &str,
    error: &str,
) {
    let reason = format!(
        "over_snapshot_limit: {error} (limit {} bytes); skipped until the limit changes",
        RESIDENT_SNAPSHOT_MAX_BYTES
    );
    if let Ok(mut state) = state.lock() {
        state.repos.retain(|repo| repo.root != key);
        state.build_failures.remove(key);
        state.build_failure_reasons.remove(key);
        state.oversized.insert(
            key.to_owned(),
            (RESIDENT_SNAPSHOT_MAX_BYTES, reason.clone()),
        );
        save_blueprint_retry(&state);
    }
    crate::lifecycle_log::emit(serde_json::json!({
        "event": "resident_blueprint_enrollment_skipped",
        "reason": "over_snapshot_limit",
        "root": key,
        "error": reason
    }));
}

pub(super) fn reconcile_resident_repositories(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    supervisor_stage: &Arc<Mutex<String>>,
    background_cancellation: CancellationToken,
) {
    let registry = match crate::authorization::load_installation_registry() {
        Ok(registry) => registry,
        Err(error) => {
            mark_registry_error(state, error.to_string());
            return;
        }
    };
    let (roots, skipped_roots) = match enrolled_roots(&registry) {
        Ok(roots) => roots,
        Err(error) => {
            mark_registry_error(state, error);
            return;
        }
    };
    record_skipped_root_transitions(state, &skipped_roots, &roots);
    let desired = roots
        .iter()
        .map(|root| root.to_string_lossy().into_owned())
        .collect::<std::collections::BTreeSet<_>>();
    let (existing, cancellation, failures, oversized) = {
        let Ok(mut state) = state.lock() else { return };
        state.enrolled_repo_count = desired.len() as u64;
        let mut removed = Vec::new();
        state.repos.retain(|repo| {
            let keep = desired.contains(&repo.root);
            if !keep {
                removed.push(Arc::clone(&repo.service));
            }
            keep
        });
        drop(removed);
        let tracked_before = state.build_failures.len() + state.oversized.len();
        state
            .build_failures
            .retain(|root, _| desired.contains(root));
        state
            .build_failure_reasons
            .retain(|root, _| desired.contains(root));
        state.oversized.retain(|root, _| desired.contains(root));
        if state.build_failures.len() + state.oversized.len() != tracked_before {
            save_blueprint_retry(&state);
        }
        (
            state
                .repos
                .iter()
                .map(|repo| repo.root.clone())
                .collect::<std::collections::BTreeSet<_>>(),
            background_cancellation.clone(),
            state.build_failures.clone(),
            state.oversized.clone(),
        )
    };
    let mut ordered_roots = roots;
    ordered_roots.sort_by_key(|root| failures.contains_key(&root.to_string_lossy().into_owned()));
    let mut build_errors = Vec::new();
    for root in ordered_roots {
        if cancellation.is_cancelled() {
            break;
        }
        let key = root.to_string_lossy().into_owned();
        if existing.contains(&key) {
            continue;
        }
        if oversized
            .get(&key)
            .is_some_and(|(limit, _)| *limit == RESIDENT_SNAPSHOT_MAX_BYTES)
        {
            continue;
        }
        if !retry_due(&failures, &key, Instant::now()) {
            continue;
        }
        set_supervisor_stage(supervisor_stage, &format!("build:{key}"));
        let built = build_resident_repo(&root, &cancellation);
        rightkit_repo_graph::memory::release_unused_memory();
        match built {
            Ok(repo) => {
                if cancellation.is_cancelled() {
                    if let Err(error) = repo.service.drain() {
                        stderr_line!("resident Blueprint drain failed: {error:?}");
                    }
                } else if let Ok(mut state) = state.lock() {
                    state.build_failure_reasons.remove(&key);
                    let cleared_failure = state.build_failures.remove(&key).is_some();
                    let cleared_oversized = state.oversized.remove(&key).is_some();
                    if cleared_failure || cleared_oversized {
                        save_blueprint_retry(&state);
                    }
                    if desired.contains(&repo.root)
                        && !state.repos.iter().any(|current| current.root == repo.root)
                    {
                        state.repos.push(repo);
                    }
                }
            }
            Err(error) => {
                if cancellation.is_cancelled() {
                    break;
                }
                if error.contains("snapshot limit exceeded") {
                    skip_oversized_repository(state, &key, &error);
                    continue;
                }
                if let Ok(mut state) = state.lock() {
                    state
                        .build_failure_reasons
                        .insert(key.clone(), short_failure_reason(&error));
                    let entry = state
                        .build_failures
                        .entry(key.clone())
                        .or_insert((0, Instant::now()));
                    entry.0 = entry.0.saturating_add(1);
                    entry.1 = Instant::now();
                    save_blueprint_retry(&state);
                }
                build_errors.push(error);
            }
        }
    }
    if let Ok(mut state) = state.lock() {
        if let Some(error) = build_errors.into_iter().next() {
            crate::lifecycle_log::emit(
                serde_json::json!({"event":"resident_blueprint_initialization", "stage":"failed", "error": error}),
            );
            state.registry_error = Some(error);
            state.initialization_completed = false;
        } else if state.repos.iter().filter(|repo| repo.watched()).count()
            + state
                .oversized
                .keys()
                .filter(|root| desired.contains(*root))
                .count()
            == desired.len()
        {
            state.registry_error = None;
            if !state.initialization_completed {
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_blueprint_initialization", "stage":"completed", "repoCount": state.repos.len()}),
                );
                state.initialization_completed = true;
            }
        }
    }
}

pub(super) fn ledger_passes() -> &'static Mutex<LedgerPasses> {
    LEDGER_PASSES.get_or_init(|| Mutex::new(LedgerPasses::default()))
}

pub(super) fn record_ledger_attempt(document: bool) {
    let mut passes = ledger_passes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = if document {
        &mut passes.documents
    } else {
        &mut passes.history
    };
    slot.last_attempt_ms = Some(crate::time::now_millis() as i64);
    slot.last_skip = None;
    slot.last_error = None;
}

pub(super) fn record_ledger_maintained(document: bool) {
    let mut passes = ledger_passes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = if document {
        &mut passes.documents
    } else {
        &mut passes.history
    };
    slot.maintained = slot.maintained.saturating_add(1);
    slot.last_run_ms = Some(crate::time::now_millis() as i64);
}

pub(super) fn record_ledger_failed(document: bool, error: &str) {
    let mut passes = ledger_passes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = if document {
        &mut passes.documents
    } else {
        &mut passes.history
    };
    slot.failed = slot.failed.saturating_add(1);
    slot.last_error = Some(error.to_owned());
}

pub(super) fn record_ledger_skipped(document: bool, reason: &str) {
    let mut passes = ledger_passes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = if document {
        &mut passes.documents
    } else {
        &mut passes.history
    };
    slot.last_skip = Some(reason.to_owned());
}

pub(super) fn ledger_pass_json(slot: &LedgerPassState) -> serde_json::Value {
    serde_json::json!({
        "lastAttemptMs": slot.last_attempt_ms,
        "lastRunMs": slot.last_run_ms,
        "lastError": slot.last_error,
        "lastSkip": slot.last_skip,
        "maintained": slot.maintained,
        "failed": slot.failed,
    })
}

pub(super) fn ledger_status_json() -> serde_json::Value {
    let (owner, last_error) = crate::ledger::service::owner_status();
    let passes = {
        let guard = ledger_passes()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (*guard).clone()
    };
    serde_json::json!({
        "owner": owner,
        "lastError": last_error,
        "passes": {
            "documents": ledger_pass_json(&passes.documents),
            "history": ledger_pass_json(&passes.history),
        },
    })
}

pub(super) fn reconcile_resident_ledger(
    state: &Arc<Mutex<ResidentBlueprintState>>,
    lifecycle: &LifecycleControl,
) {
    let Ok(registry) = crate::authorization::load_installation_registry() else {
        record_ledger_skipped(true, "registry_unavailable");
        return;
    };
    let owner = match crate::ledger::service::active_owner() {
        Ok(owner) => owner,
        Err(error) => {
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "resident_ledger_maintenance",
                "stage": "skipped_no_owner",
                "error": error,
            }));
            record_ledger_skipped(true, &error);
            return;
        }
    };
    record_ledger_attempt(true);
    for binding in registry.bindings() {
        let cancelled = state
            .lock()
            .map(|state| state.cancellation.is_cancelled())
            .unwrap_or(true);
        if cancelled {
            break;
        }
        let root = Path::new(&binding.root);
        let canonical_id = rightkit_context_federation::root::canonical_repository_id(root);
        let caller = match crate::ledger::service::Caller::enrolled(root, &canonical_id) {
            Ok(caller) => caller,
            Err(error) => {
                record_ledger_failed(true, &error);
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_ledger_maintenance", "stage":"skipped", "root":binding.root, "error":error}),
                );
                continue;
            }
        };
        let started = Instant::now();
        let budget = crate::ledger::limits::WorkBudget::new(
            Instant::now() + Duration::from_secs(600),
            lifecycle.background_cancellation_token(),
        );
        match owner.maintain(&caller, &budget) {
            Ok(report) => {
                record_ledger_maintained(true);
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_ledger_maintenance", "stage":"completed", "root":binding.root, "elapsedMs":started.elapsed().as_millis(), "generation":report.index_generation, "registered":report.registered, "manifestOversized":report.manifests_oversized}),
                )
            }
            Err(error) => {
                record_ledger_failed(true, &error);
                crate::lifecycle_log::emit(
                    serde_json::json!({"event":"resident_ledger_maintenance", "stage":"failed", "root":binding.root, "elapsedMs":started.elapsed().as_millis(), "error":error}),
                )
            }
        }
    }
}

pub(super) fn reconcile_resident_transcripts(lifecycle: &LifecycleControl) {
    let owner = match crate::ledger::service::active_owner() {
        Ok(owner) => owner,
        Err(error) => {
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "resident_ledger_transcripts",
                "stage": "skipped_no_owner",
                "error": error,
            }));
            record_ledger_skipped(false, &error);
            return;
        }
    };
    record_ledger_attempt(false);
    let started = Instant::now();
    let budget = crate::ledger::limits::WorkBudget::new(
        Instant::now() + Duration::from_secs(600),
        lifecycle.background_cancellation_token(),
    );
    match owner.maintain_transcripts(&budget) {
        Ok(report) if !report.enabled && report.purged_rows == 0 => record_ledger_maintained(false),
        Ok(report) => {
            record_ledger_maintained(false);
            crate::lifecycle_log::emit(
                serde_json::json!({"event":"resident_ledger_transcripts", "stage":"completed", "elapsedMs":started.elapsed().as_millis(), "report":report}),
            )
        }
        Err(error) => {
            record_ledger_failed(false, &error);
            crate::lifecycle_log::emit(
                serde_json::json!({"event":"resident_ledger_transcripts", "stage":"failed", "elapsedMs":started.elapsed().as_millis(), "error":error}),
            )
        }
    }
}

pub(super) fn mark_registry_error(state: &Arc<Mutex<ResidentBlueprintState>>, error: String) {
    if let Ok(mut state) = state.lock() {
        state.repos.clear();
        state.enrolled_repo_count = 0;
        state.registry_error = Some(error);
    }
}

pub(super) fn drain_resident_repositories(state: &Arc<Mutex<ResidentBlueprintState>>) {
    if let Ok(mut state) = state.lock() {
        for repo in state.repos.drain(..) {
            if let Err(error) = repo.service.drain() {
                stderr_line!("resident Blueprint drain failed: {error:?}");
            }
        }
    }
}

pub(super) fn stop_resident_blueprint() -> Result<(), String> {
    let Some(slot) = RESIDENT_BLUEPRINT.get() else {
        return Ok(());
    };
    let mut current = slot
        .lock()
        .map_err(|_| "resident Blueprint state unavailable".to_string())?;
    if let Some(resident) = current.as_mut() {
        // Keep singleton ownership in the slot until supervisor termination is
        // observed. A timeout is surfaced to the caller; no writable worker is
        // silently detached or allowed to outlive its owner.
        resident.stop_bounded(RESIDENT_SUPERVISOR_STOP_TIMEOUT)?;
    }
    current.take();
    Ok(())
}

pub(super) fn wait_for_thread_exit(
    thread: &std::thread::JoinHandle<()>,
    timeout: Duration,
) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while !thread.is_finished() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        rightkit_wait::named("resident thread exit").settle(Duration::from_millis(5));
    }
    true
}

pub(crate) fn resident_blueprint_service(repo_root: &Path) -> Option<Arc<NativeService>> {
    let slot = RESIDENT_BLUEPRINT.get()?;
    let current = slot.lock().ok()?;
    let resident = current.as_ref()?;
    let state = resident.state.lock().ok()?;
    let wanted = std::fs::canonicalize(repo_root)
        .map(|path| path.to_string_lossy().to_lowercase())
        .unwrap_or_else(|_| repo_root.to_string_lossy().to_lowercase());
    state
        .repos
        .iter()
        .find(|repo| {
            if repo
                .root
                .eq_ignore_ascii_case(repo_root.to_string_lossy().as_ref())
            {
                return true;
            }
            std::fs::canonicalize(&repo.root)
                .map(|path| path.to_string_lossy().to_lowercase() == wanted)
                .unwrap_or(false)
        })
        .filter(|repo| repo.watched())
        .map(|repo| Arc::clone(&repo.service))
}

/// Actual resident watcher state for health and Hub composition.
pub fn resident_blueprint_status() -> serde_json::Value {
    let Some(slot) = RESIDENT_BLUEPRINT.get() else {
        return serde_json::json!({
            "watcherRunning": false,
            "enrolledRepoCount": 0,
            "watcherIdentity": null,
        });
    };
    let Ok(current) = slot.lock() else {
        return serde_json::json!({"watcherRunning": false, "enrolledRepoCount": 0});
    };
    let Some(resident) = current.as_ref() else {
        return serde_json::json!({
            "watcherRunning": false,
            "enrolledRepoCount": 0,
            "watcherIdentity": null,
        });
    };
    let Ok(state) = resident.state.lock() else {
        return serde_json::json!({"watcherRunning": false, "enrolledRepoCount": 0});
    };
    resident_status_json(&state)
}

pub(super) fn resident_status_json(state: &ResidentBlueprintState) -> serde_json::Value {
    let skipped = state.oversized.len();
    let required = (state.enrolled_repo_count as usize).saturating_sub(skipped);
    let watcher_running = required > 0
        && state.repos.len() == required
        && state
            .repos
            .iter()
            .all(|repo| repo.service.status() == ServiceStatus::Running);
    let watcher_ready = watcher_running && state.repos.iter().all(ResidentRepo::watched);
    let running = state.repos.iter().filter(|repo| repo.watched()).count();
    let coverage =
        if watcher_ready && skipped == 0 && state.repos.iter().all(|repo| repo.generation_complete)
        {
            "complete"
        } else {
            "partial"
        };
    let identities = state
        .repos
        .iter()
        .map(|repo| {
            let events = repo.service.events();
            let readiness = repo.service.readiness();
            serde_json::json!({
                "root": repo.root,
                "state": readiness.status.as_str(),
                "ready": repo.watched(),
                "stale": !repo.watched(),
                "detail": readiness.detail,
                "restarts": readiness.restarts,
                "consecutiveFailures": readiness.consecutive_failures,
                "lastError": readiness.last_error,
                "generationId": repo.generation_id,
                "complete": repo.generation_complete,
                "eventSequence": events.last().map(|event| event.sequence).unwrap_or(0),
                "lastEvent": events.last().map(|event| event.kind.clone()),
            })
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "watcherRunning": watcher_running,
        "watcherReady": watcher_ready,
        "watcherState": if watcher_ready { "running" } else if state.enrolled_repo_count == 0 { "not_configured" } else if !state.repos.is_empty() { "degraded" } else { "watcher_unavailable" },
        "watcherCoverage": coverage,
        "stale": state.enrolled_repo_count > 0 && !watcher_ready,
        "watcherRestarts": state.watcher_panics,
        "watcherLastPanic": state.last_watcher_panic,
        "watcherDetail": state.registry_error.clone().or_else(|| state.last_watcher_panic.clone().filter(|_| !watcher_ready)).or_else(|| (skipped > 0 || !state.build_failures.is_empty()).then(|| format!("{} of {} enrolled roots watched; {} over the snapshot limit, {} failing to build or watch", running, state.enrolled_repo_count, skipped, state.build_failures.len()))).or_else(|| (coverage == "partial").then_some("generation_partial_coverage".into())),
        "skippedRepositories": state.oversized.iter().map(|(root, (limit, reason))| serde_json::json!({"root": root, "limit": limit, "reason": reason})).collect::<Vec<_>>(),
        "enrolledRepoCount": state.enrolled_repo_count,
        "missingRoots": state.skipped_roots.iter().filter(|(_, reason)| reason.as_str() == "missing").map(|(root, _)| root.clone()).collect::<Vec<_>>(),
        "watcherIdentity": identities,
        "buildFailures": state.build_failures.iter().map(|(root, (count, last))| serde_json::json!({"root": root, "consecutiveFailures": count, "lastAttemptAgeSecs": last.elapsed().as_secs(), "nextRetryInSecs": retry_cooldown(*count).saturating_sub(last.elapsed()).as_secs(), "lastError": state.build_failure_reasons.get(root)})).collect::<Vec<_>>(),
        "coverageReport": coverage_report_json(state),
    })
}

pub fn install_lifecycle_control(control: LifecycleControl) -> Result<(), String> {
    let slot = LIFECYCLE_CONTROL.get_or_init(|| RwLock::new(LifecycleControl::default()));
    *slot
        .write()
        .map_err(|_| "lifecycle control unavailable".to_string())? = control;
    Ok(())
}

pub fn lifecycle_control() -> LifecycleControl {
    LIFECYCLE_CONTROL
        .get_or_init(|| RwLock::new(LifecycleControl::default()))
        .read()
        .map(|control| control.clone())
        .unwrap_or_default()
}

pub(super) fn coverage_report_json(state: &ResidentBlueprintState) -> serde_json::Value {
    let watched = state.repos.iter().filter(|repo| repo.watched()).count();
    let bound = state.enrolled_repo_count as usize + state.skipped_roots.len();
    let mut unwatched = state
        .skipped_roots
        .iter()
        .map(|(root, reason)| serde_json::json!({"root": root, "reason": reason}))
        .collect::<Vec<_>>();
    for (root, (limit, reason)) in &state.oversized {
        unwatched.push(serde_json::json!({"root": root, "reason": format!("over_snapshot_limit: {reason} (limit {limit} bytes)")}));
    }
    for (root, (count, _)) in &state.build_failures {
        if !state
            .repos
            .iter()
            .any(|repo| &repo.root == root && repo.watched())
        {
            let why = state
                .build_failure_reasons
                .get(root)
                .map(|error| format!(": {error}"))
                .unwrap_or_default();
            unwatched.push(serde_json::json!({"root": root, "reason": format!("build_failed: {count} consecutive failures{why}")}));
        }
    }
    let roots: Vec<serde_json::Value> = state
        .repos
        .iter()
        .map(|repo| {
            crate::blueprint_wire::root_entry(
                &repo.root,
                Some(&serde_json::Value::String(repo.generation_id.clone())),
                Some(repo.generation_complete),
                repo.service.readiness().status.as_str(),
            )
        })
        .collect();
    serde_json::json!({
        "boundRoots": bound,
        "watchedRoots": watched,
        "summary": format!("{watched} of {bound} enrolled roots watched"),
        "unwatched": unwatched,
        "roots": roots,
    })
}

pub(super) fn build_info() -> serde_json::Value {
    serde_json::json!({
        "product_version": crate::paths::HOST_BUILD,
        "membrane_source_commit": crate::release_identity::source_commit().unwrap_or("unknown"),
        "source_tree_sha256": crate::release_identity::source_tree_sha256().unwrap_or("unknown"),
        "release_generation": crate::release_identity::release_generation(),

        "release_identity_source": crate::release_identity::source_kind(),
        "store_replacement": rightkit_memory_store::store_replacement_status(&crate::cli::cortex_db_path()),
        "store_schema": rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION,
        "target": crate::release_identity::target_triple(),
    })
}

pub(crate) fn prepare_runtime_identity(
    runtime: &Runtime,
) -> Result<
    (
        crate::installation_identity::InstallationIdentity,
        crate::installation_identity::StartupClaim,
    ),
    String,
> {
    crate::installation_identity::prepare_service_start(&runtime.workspace_root)
        .map_err(|error| format!("prepare installation identity: {error}"))
}

pub(crate) fn install_resident_store(store: crate::MemoryStore) -> Result<(), String> {
    let mut held = RESIDENT_STORE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if held.is_some() {
        return Err("resident Cortex store already owned".to_owned());
    }
    *held = Some(store);
    Ok(())
}

pub(crate) fn replace_resident_store(store: crate::MemoryStore) {
    *RESIDENT_STORE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(store);
}

pub(crate) fn release_resident_store(
    unloaded: &crate::MemoryStore,
    busy: impl FnOnce() -> bool,
) -> bool {
    let mut held = RESIDENT_STORE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if busy() {
        return false;
    }
    *held = Some(unloaded.clone());
    true
}

pub(crate) fn resident_store() -> Option<crate::MemoryStore> {
    RESIDENT_STORE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

pub(crate) fn resident_store_for_db(path: &Path) -> Option<crate::MemoryStore> {
    let store = resident_store()?;
    let exe = std::env::current_exe().ok()?;
    let runtime = runtime_from_installed_exe(&exe).ok()?;
    let requested = std::fs::canonicalize(path).ok()?;
    let installed = std::fs::canonicalize(runtime.db).ok()?;
    if requested == installed {
        Some(store)
    } else {
        None
    }
}

pub(crate) fn open_installed_store() -> Result<crate::MemoryStore, String> {
    if let Some(store) = resident_store() {
        return Ok(store);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    if let Some(parent) = runtime.db.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    crate::MemoryStore::try_open(
        crate::MemDb::open(&runtime.db).map_err(|error| error.to_string())?,
    )
}

pub(crate) fn emit_lifecycle(event: &str, reason: Option<&str>) {
    let mut value = serde_json::json!({
        "event": event,
        "pid": std::process::id(),
        "observedAtUnixMs": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or_default(),
    });
    if let Some(reason) = reason {
        value["reason"] = serde_json::Value::String(reason.to_owned());
    }
    crate::lifecycle_log::emit(value);
}

/// Foreground hook owner. Opens persisted Cortex rows without loading the
/// optional embedding runtime; callers use its lexical read-only arm.
pub(crate) fn open_installed_lexical_store() -> Result<crate::MemoryStore, String> {
    if let Some(store) = resident_store() {
        return Ok(store);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    // Hook startup is a read-only bounded path.  In particular, do not create
    // an absent store here: missing sealed state must become a typed omission.
    crate::MemoryStore::try_open_lexical(
        crate::MemDb::open_read_only(&runtime.db).map_err(|error| error.to_string())?,
    )
}

pub(crate) fn shared_runtime_root() -> Option<PathBuf> {
    let kind = crate::paths::SHARED_RUNTIME_DIR.filter(|kind| !kind.is_empty())?;
    let state = crate::paths::state_root();
    let vendor = state.parent()?.parent()?;
    Some(vendor.join("shared").join("tools").join(kind))
}

#[cfg(unix)]
pub(super) fn not_writable_by_others(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o022 == 0)
}

#[cfg(not(unix))]
pub(super) fn not_writable_by_others(_path: &Path) -> bool {
    true
}

pub(super) fn shared_runtime_version_dir(exe: &Path) -> Option<PathBuf> {
    let root = std::fs::canonicalize(shared_runtime_root()?).ok()?;
    let real = std::fs::canonicalize(exe).ok()?;
    let version_dir = real.parent()?;
    let named = version_dir.file_name().is_some_and(|name| !name.is_empty());
    if named
        && version_dir.parent() == Some(root.as_path())
        && not_writable_by_others(version_dir)
        && not_writable_by_others(&real)
    {
        Some(version_dir.to_path_buf())
    } else {
        None
    }
}

/// The host app's layout (C1): the binary sits in `Helpers/` (`Contents/Helpers` on the Mac), beside
/// the engine binary in a Linux install, or in a shared runtime copy, and state lives in the shared
/// state root (`paths::state_root`). A binary anywhere else is a development build and resolves only
/// when `RIGHTKIT_CONTEXT_STATE_ROOT` names the state it may touch.
pub(crate) fn runtime_from_installed_exe(exe: &Path) -> Result<Runtime, String> {
    let helpers = exe
        .parent()
        .ok_or_else(|| "executable has no parent".to_string())?;
    let in_helpers = helpers.file_name().is_some_and(|name| name == "Helpers");
    let in_linux_install = cfg!(target_os = "linux")
        && crate::paths::ENGINE_BINARY
            .filter(|name| !name.is_empty())
            .is_some_and(|name| helpers.join(name).is_file());
    let shared = if in_helpers || in_linux_install {
        None
    } else {
        shared_runtime_version_dir(exe)
    };
    let pinned = crate::qa_env::state_root().is_some_and(|value| !value.is_empty());
    if !in_helpers && !in_linux_install && shared.is_none() && !pinned {
        return Err(if cfg!(target_os = "linux") {
            concat!(
                "executable is not in a ",
                env!("RIGHTKIT_CONTEXT_HOST_TITLE"),
                " install: not under Helpers, no engine binary beside it and not a shared runtime copy"
            )
            .into()
        } else {
            concat!(
                "executable is not under ",
                env!("RIGHTKIT_CONTEXT_HOST_TITLE"),
                " Helpers and is not a shared runtime copy"
            )
            .into()
        });
    }
    let helpers = shared.as_deref().unwrap_or(helpers);
    let state = crate::paths::state_root();
    Ok(Runtime {
        db: crate::cli::cortex_db_path(),
        workspace_root: state,
        stable_current: Some(helpers.to_path_buf()),
        version_root: Some(helpers.to_path_buf()),
    })
}

/// Projection used only by explicit native enrollment (`membrane init`, non-dry-run). It derives
/// paths from the installed executable's the host app layout; it never falls back to workspace or
/// process CWD state. The installation identity is loaded through its canonical owner: an absent
/// identity is created once (exclusive, never replacing), an existing one is returned byte for
/// byte, and a malformed one fails. It claims no startup, mints no service instance id and
/// advances no generation.
pub fn installed_binding_projection() -> Result<serde_json::Value, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    let paths =
        crate::installation_identity::InstallationPaths::for_workspace(&runtime.workspace_root);
    let identity = crate::installation_identity::load_or_create_installation(&paths.identity)
        .map_err(|e| format!("load installed identity {}: {e}", paths.identity.display()))?;
    Ok(serde_json::json!({
        "workspaceRoot": runtime.workspace_root,
        "stableCurrent": runtime.stable_current,
        "db": runtime.db,
        "installationId": identity.installation_id,
        "createdAt": identity.created_at,
        "startupGeneration": identity.startup_generation,
        "serviceInstanceId": identity.current_service_instance_id,
    }))
}

pub(crate) fn resident_service_id() -> Option<&'static str> {
    RESIDENT_SERVICE_ID.get().map(String::as_str)
}

/// Start the sole resident engine; `serve` calls this once. The owner lock is the first
/// stateful operation: store opening, identity minting, watchers and the endpoint all come after
/// exclusive ownership. A contender fails with `membrane_engine_already_owned: ...` and must
/// exit 0 ("already serving"). Background work is authorized here for the whole life of the
/// resident; there are no holders to grant or drain it.
pub fn start_resident_engine(lifecycle: LifecycleControl) -> Result<ResidentEngine, String> {
    crate::paths::install_blueprint_state_root();
    let startup_started = Instant::now();
    emit_lifecycle("activation_requested", Some("resident_engine"));
    let claim = ResidentEngineClaim::acquire()?;
    install_lifecycle_control(lifecycle.clone())?;
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let runtime = runtime_from_installed_exe(&exe)?;
    let emit_startup_stage = |stage: &str, stage_started: Instant| {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "membrane_startup_stage",
            "stage": stage,
            "durationMs": stage_started.elapsed().as_millis() as u64,
            "elapsedMs": startup_started.elapsed().as_millis() as u64,
        }));
    };
    let stage_started = Instant::now();
    let owner = EngineOwner::acquire(&runtime)?;
    emit_startup_stage("ownership", stage_started);
    INSTALLED_ENGINE_OWNER
        .set(owner)
        .map_err(|_| "installed engine already initialized".to_owned())?;
    let stage_started = Instant::now();
    // Debug builds publish the resolved bindings through the environment for the debug-only
    // overrides that read them back; a release build reads no such variable, so it sets none.
    crate::paths::set_resident_workspace(runtime.workspace_root.clone());
    crate::catalog::default_catalog_path().map_err(|error| error.to_string())?;
    emit_startup_stage("environment", stage_started);
    // State the retrieval mode once at startup: with no model, recall is lexical and
    // graph-only, and the resident log is where that is visible before any command is run.
    stderr_line!(
        "[startup] {}",
        crate::resident_model::status().readiness.line()
    );
    let stage_started = Instant::now();
    let (identity, startup_claim) = prepare_runtime_identity(&runtime)?;
    emit_startup_stage("identity", stage_started);
    // Publish the handshake manifest before the endpoint admits any peer; a
    // resident that has not published it must refuse every handshake.
    let active_manifest = crate::installation_manifest::build_active_manifest(
        &identity,
        &startup_claim,
        &runtime.workspace_root,
    );
    let stage_started = Instant::now();
    crate::installation_manifest::publish_active_manifest(active_manifest)
        .map_err(|error| format!("publish installation manifest: {error}"))?;
    emit_startup_stage("active_manifest", stage_started);
    std::env::set_var(
        "RIGHTKIT_CONTEXT_INSTALLATION_ID",
        &identity.installation_id,
    );
    std::env::set_var(
        crate::paths::host_env_name("SERVICE_INSTANCE_ID"),
        &startup_claim.service_instance_id,
    );
    RESIDENT_SERVICE_ID
        .set(startup_claim.service_instance_id.clone())
        .map_err(|_| "resident service identity already initialized".to_owned())?;
    // Start only after all pre-serve initialization can still fail, so a
    // startup error leaves no detached watcher behind.
    lifecycle.grant_background("resident_serve");
    let stage_started = Instant::now();
    start_resident_blueprint()?;
    emit_startup_stage("blueprint_supervisor_dispatch", stage_started);
    Ok(ResidentEngine {
        db: runtime.db.clone(),
        state_root: runtime.workspace_root.clone(),
        started: startup_started,
        identity,
        claim: startup_claim,
        lifecycle,
        _claim: claim,
    })
}

pub fn start_endpoint(state_root: &Path) -> Result<Endpoint, String> {
    let suite = rightkit_daemon::Suite::at(state_root)
        .map_err(|error| format!("resident endpoint root: {error}"))?;
    let allowlist = rightkit_daemon::Allowlist::new().allow(
        ENDPOINT_APP,
        rightkit_context_protocol::ResidentOp::ALL
            .map(rightkit_context_protocol::ResidentOp::as_str),
    );
    let config = rightkit_daemon::ServiceConfig::new(
        ENDPOINT_SERVICE,
        "membrane-resident",
        ENDPOINT_RANK,
        crate::paths::HOST_BUILD,
        allowlist,
    );
    let hosted = rightkit_daemon::host(&suite, config, Arc::new(EndpointHandler))
        .map_err(|error| format!("start resident endpoint: {error}"))?;
    emit_lifecycle("ready", Some("endpoint"));
    Ok(Endpoint { hosted })
}
