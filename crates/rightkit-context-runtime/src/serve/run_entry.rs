use super::*;

/// Open the stores and serve until asked to stop. Called once by `run_resident` after the
/// owner lock, identity, manifest and Blueprint supervisor are up.
///
/// The Cortex store is the only database the resident opens here; `RIGHTKIT_CONTEXT_CATALOG` still
/// names the catalog the in-process pull path opens on demand.
pub(crate) fn run(engine: &crate::service::ResidentEngine) -> Result<(), String> {
    let startup_started = engine.started;
    let identity = &engine.identity;
    let claim = &engine.claim;
    let emit_startup_stage = |stage: &str, stage_started: Instant| {
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "membrane_startup_stage",
            "stage": stage,
            "durationMs": stage_started.elapsed().as_millis() as u64,
            "elapsedMs": startup_started.elapsed().as_millis() as u64,
        }));
    };
    let stage_started = Instant::now();
    let db_path = engine.db.as_path();
    if !db_path.is_absolute() {
        return Err(format!(
            "the Cortex database path must be absolute: {}",
            db_path.display()
        ));
    }
    let catalog_path = crate::catalog::resolve_catalog_path_from(
        crate::qa_env::catalog(),
        crate::qa_env::context_home(),
        Some(db_path.as_os_str().to_os_string()),
        crate::qa_env::workspace_root(),
    )
    .map_err(|error| error.to_string())?;
    let workspace_root =
        crate::runtime_receipt::resolve_workspace_root(crate::qa_env::workspace_root(), db_path)
            .map_err(|error| error.to_string())?;
    let configured_event_db =
        crate::runtime_receipt::validate_telemetry_event_binding(crate::qa_env::event_db())
            .map_err(|error| error.to_string())?;
    RESIDENT_CATALOG_PATH.get_or_init(|| catalog_path.clone());
    emit_startup_stage("serve_configuration", stage_started);
    let cortex_started = Instant::now();
    let store = MemoryStore::try_open(MemDb::open(db_path).map_err(|e| e.to_string())?)?;
    emit_startup_stage("cortex_store", cortex_started);
    let stage_started = Instant::now();
    crate::service::install_resident_store(store.clone())?;
    let telemetry_event_db = store.db().event_db_path().ok_or_else(|| {
        "resident Cortex store has no physical telemetry event database".to_string()
    })?;
    if configured_event_db
        .as_deref()
        .is_some_and(|configured| configured != telemetry_event_db)
    {
        return Err("resident Cortex telemetry event binding changed during startup".to_string());
    }
    let runtime_receipt = crate::runtime_receipt::RuntimeReceiptV2::new(
        &workspace_root,
        db_path,
        &catalog_path,
        telemetry_event_db,
        identity,
        claim,
    )
    .map_err(|error| error.to_string())?;
    emit_startup_stage("runtime_receipt_prepare", stage_started);
    let stage_started = Instant::now();
    let context_ingest_lease =
        crate::context_telemetry::ContextIngestLease::from_startup(identity, claim)
            .map_err(|error| format!("prepare telemetry ingest lease: {error}"))?;
    let prompt_telemetry_db = store.db().clone();
    let prompt_telemetry_lease = context_ingest_lease.clone();
    let prompt_telemetry_ingress =
        crate::context_telemetry::default_prompt_telemetry_ingress(db_path);
    // The drain blocks on this wake: a journal event signals it, stop closes it, and the
    // backstop covers a missed event. Without a working directory watch it polls at 1 s.
    let prompt_telemetry_running = crate::wake::Wake::new();
    let prompt_telemetry_thread_running = prompt_telemetry_running.clone();
    let prompt_telemetry_target = prompt_telemetry_ingress
        .parent()
        .zip(
            prompt_telemetry_ingress
                .file_name()
                .and_then(|name| name.to_str()),
        )
        .map(|(dir, name)| (dir.to_path_buf(), name.to_owned()));
    let prompt_telemetry_watch_wake = prompt_telemetry_running.clone();
    // Starts (or restarts) the journal watch; None while it cannot run.
    let start_prompt_telemetry_watch = move || {
        let (dir, name) = prompt_telemetry_target.as_ref()?;
        let name = name.clone();
        crate::wake::watch_dir_into(
            dir,
            // Producers append to the active journal; the drain's own cursor and
            // rejection sidecars must not wake it again.
            move |file| file == name,
            &prompt_telemetry_watch_wake,
        )
    };
    let mut prompt_telemetry_watch = start_prompt_telemetry_watch();
    let prompt_telemetry_thread = std::thread::Builder::new()
        .name("cortex-prompt-telemetry".to_string())
        .spawn(move || {
            let mut failed = false;
            while !prompt_telemetry_thread_running.is_closed() {
                if !prompt_telemetry_watch
                    .as_ref()
                    .is_some_and(|watch| watch.is_live())
                {
                    prompt_telemetry_watch = start_prompt_telemetry_watch();
                }
                let mut had_records = false;
                match crate::context_telemetry::drain_prompt_telemetry_ingress(
                    &prompt_telemetry_db,
                    &prompt_telemetry_lease,
                    &prompt_telemetry_ingress,
                ) {
                    Ok(drained) => {
                        had_records = drained.records > 0;
                        if failed {
                            stderr_line!("cortex prompt telemetry drain recovered");
                        }
                        failed = false;
                    }
                    Err(_) => {
                        if !failed {
                            stderr_line!("cortex prompt telemetry drain unavailable");
                        }
                        failed = true;
                    }
                }
                // Records still flowing: drain again at once (an event raised during the drain
                // is still pending on the wake). Otherwise block until the journal changes or
                // stop closes the wake; a failed drain retries at 1 s, an unwatched journal
                // polls at 1 s, a healthy idle drain waits out the 30 s backstop.
                if had_records {
                    continue;
                }
                let watched = prompt_telemetry_watch
                    .as_ref()
                    .is_some_and(|watch| watch.is_live());
                let wait_for = if failed || !watched {
                    crate::wake::DEGRADED_POLL
                } else {
                    crate::wake::BACKSTOP
                };
                prompt_telemetry_thread_running.wait(wait_for);
            }
        })
        .map_err(|error| format!("start prompt telemetry drain: {error}"))?;
    let prompt_telemetry_worker = PromptTelemetryWorker {
        running: prompt_telemetry_running,
        thread: Some(prompt_telemetry_thread),
    };
    emit_startup_stage("telemetry_worker", stage_started);
    let stage_started = Instant::now();
    let runtime_receipt_path = runtime_receipt
        .persist()
        .map_err(|error| error.to_string())?;
    std::env::set_var("RIGHTKIT_CONTEXT_RUNTIME_RECEIPT", &runtime_receipt_path);
    crate::runtime_receipt::publish_current(runtime_receipt);
    emit_startup_stage("runtime_receipt_persist", stage_started);
    stderr_line!(
        "membrane resident db={} catalog={}",
        db_path.display(),
        catalog_path.display()
    );

    let stage_started = Instant::now();
    let _cortex_recovery = crate::cortex_lifecycle::AdmissionRecoveryWorker::start()?;
    emit_startup_stage("cortex_recovery_dispatch", stage_started);

    // Watchers, Blueprint refresh and indexers run for as long as this process does: background
    // authority was granted with the engine and closes only on drain.
    // Background memory review does NOT arm itself (Adrian 2026-10-29, C-M3: "we run it on demand
    // and then we figure out a pattern for it"): no BackgroundReviewRunner is started, so the
    // daily Cortex dream/consolidation, AdaptBehavioralReview and the corpus-health tick never
    // run on a schedule. On-demand review is the explicit `membrane memory curate` / POST /curate.
    let lifecycle = engine.lifecycle();
    stderr_line!("membrane background memory review: on demand only (not scheduled)");
    let stage_started = Instant::now();
    crate::resident_model::start(lifecycle.new_wake())?;
    let endpoint = Arc::new(crate::service::start_endpoint(&engine.state_root)?);
    let _resident_file = ResidentFile::publish(&endpoint.endpoint(), claim.startup_generation)?;
    emit_startup_stage("endpoint", stage_started);

    // Serve until any drain: parent exit, stop signal, or a failure elsewhere in the service.
    // Block until the endpoint releases. A drain closes `drain_wake`, and this helper then shuts
    // the endpoint, which releases the wait below; the 30 s timeout is only a backstop.
    let drain_wake = lifecycle.new_wake();
    let drain_endpoint = Arc::clone(&endpoint);
    if let Err(error) = std::thread::Builder::new()
        .name("membrane-endpoint-drain".into())
        .spawn(move || {
            while !drain_wake.is_closed() {
                drain_wake.wait(crate::wake::BACKSTOP);
            }
            drain_endpoint.shutdown();
        })
    {
        stderr_line!("membrane endpoint drain thread did not start: {error}");
    }
    while !lifecycle.shutdown_requested() && !endpoint.wait_released(crate::wake::BACKSTOP) {}
    lifecycle.request_drain(Some("endpoint_stopped"));
    endpoint.shutdown();
    prompt_telemetry_worker.stop()
}
