use crate::api::lock_recover;

/// Set owner-only permissions across a data directory and the files in it.
///
/// The daemon's state directories accumulate sensitive files that each write
/// path was expected to protect on its own: the session database and its WAL
/// sidecars, the memory store, `config.toml` (provider routes), workspace-trust
/// decisions, permission denials, and a middleware span log holding paths and
/// tool metadata. Hand-rolled per-writer chmods left gaps — a live install had
/// ten group/world-readable files in these directories after the database
/// itself had been "fixed".
///
/// Now a thin wrapper over [`rightkit_fs::sweep_owner_only`] so
/// the daemon has exactly one directory-sweep implementation. The sweep runs
/// on every start rather than only at creation: a creation-time fix does
/// nothing for the installs already on disk with loose modes, which is
/// every install that predates it. Best-effort throughout — a directory on
/// a filesystem without POSIX modes must not stop the daemon booting.
pub(crate) fn harden_data_dir(dir: &std::path::Path) {
    // Host-owned entries directly inside the data directory. Foreign
    // siblings are deliberately left untouched.
    let db = crate::host_identity::app();
    let db_file = format!("{db}.db");
    let db_wal = format!("{db}.db-wal");
    let db_shm = format!("{db}.db-shm");
    let owned_state_names: &[&str] = &[
        &db_file,
        &db_wal,
        &db_shm,
        "daemon.port",
        "config.toml",
        "triggers.json",
        "runtime-middleware.json",
        "workspace-trust.json",
        "permission-denials.json",
        "memory.db",
    ];
    if dir.is_dir() {
        let _ = rightkit_fs::sweep_owner_only(dir, owned_state_names);
    }
}

async fn serve(
    port: u16,
    db: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    resident: bool,
) {
    // Windows: every descendant (membrane worker, PTY hosts, shells) dies with
    // this process, so `stop`/crash can never orphan a child.
    crate::daemon::kill_tree::contain_descendants_in_job();

    if crate::host_options::embedder_runtime_setup() {
        rightkit_onnx::agent_ort::configure_ort_dylib();
        rightkit_onnx::agent_ort::configure_embed_model_dir();
        if cfg!(feature = "fastembed") {
            if let Err(diagnostic) = crate::startup::validate_ort_dylib_path() {
                eprintln!("fatal: {diagnostic}");
                std::process::exit(1);
            }
        }
    }

    crate::api_runtime::mark_daemon_started();
    let token = generate_token();
    // SC-2: no state root means no daemon; refuse before storage opens or anything is written.
    let _ = rightkit_agent_config::state_root_required();
    let db_path = db.unwrap_or_else(default_db_path_required);
    // A daemon on the default per-user DB is the machine's primary daemon and
    // owns the shared `~/.{app}` surfaces (daemon.port, worker journal). A
    // daemon started with an explicit `--db` elsewhere (QA, dev snapshots) is
    // auxiliary: it must not clobber the primary's port file — the installed
    // app's CLI/attach discovery breaks mid-session — and must not sweep the
    // primary's worker journal, or its startup recovery would replay the
    // primary's interrupted sessions against the wrong database.
    let primary_daemon = crate::daemon::ownership::same_db_path(
        std::path::Path::new(&db_path),
        std::path::Path::new(&default_db_path_required()),
    );

    // CG-C01 install-layout recovery: an interrupted staged activation is a rightkit-fs
    // transaction in the installer target's directory. It is resolved here, before any
    // activation or reload state is read and before storage/transport make this daemon
    // observable: uncommitted work rolls back, committed work finishes its cleanup. DL-014 still
    // owns process reload; this call only repairs the durable install-layout leg.
    if primary_daemon {
        if let Ok(target) = std::env::current_exe() {
            match crate::daemon::migrate::recover_activation(&target) {
                Ok(report) => {
                    for recovered in &report.transactions {
                        eprintln!(
                            "[serve] install activation transaction {}: {:?}",
                            recovered.id, recovered.outcome
                        );
                    }
                }
                Err(error) => eprintln!("[serve] install activation recovery refused: {error}"),
            }
        }
    }

    // DL-001: claim the primary daemon instance before any discovery,
    // transport, or storage startup can make this process observable. The
    // guard is held by this scope for the full server lifetime; dropping it
    // on return releases the OS lock. Auxiliary --db instances intentionally
    // remain independent so QA/dev snapshots do not contend with the
    // installed daemon's singleton.
    //
    // A second `serve` never skips the live-daemon health guard, the stale-owner takeover or the
    // exclusive lock: there is no force switch.
    let ownership_lock = if primary_daemon {
        let lock_path = crate::daemon::ownership::default_lockfile_path()
            .unwrap_or_else(|| std::path::PathBuf::from("daemon.lock"));
        let acquisition = match crate::daemon::ownership::OwnershipLock::acquire(&lock_path) {
            Ok(Some(lock)) => Ok(Some(lock)),
            Ok(None)
                if crate::daemon::ownership::default_discovery_path()
                    .is_some_and(|path| path.is_file()) =>
            {
                // R1/D25: a healthy incumbent on this database is never signalled or killed by a
                // second `serve`. The takeover below is for a stale owner only, so the health
                // guard runs first and refuses without touching the first daemon.
                if let Err(message) = run_startup_guard(&db_path).await {
                    eprintln!("[serve] {message}");
                    crate::cli_log::exit_after_tee(1);
                }
                crate::daemon::takeover::acquire_or_take_over(
                    &lock_path,
                    crate::daemon::takeover::TAKEOVER_GRACE,
                )
            }
            Ok(None) => Ok(None),
            Err(error) => Err(error),
        };
        match acquisition {
            Ok(Some(lock)) => {
                rightkit_agent_policy::register_daemon_lock_path(lock_path.clone());
                Some(lock)
            }
            Ok(None) => {
                eprintln!(
                    "[serve] another {} daemon owns {}; refusing second instance",
                    rightkit_agent_config::app_name(),
                    lock_path.display()
                );
                crate::cli_log::exit_after_tee(1);
            }
            Err(error) => {
                eprintln!(
                    "[serve] cannot acquire daemon ownership lock {}: {error}",
                    lock_path.display()
                );
                crate::cli_log::exit_after_tee(1);
            }
        }
    } else {
        None
    };
    let ownership_lock = std::sync::Arc::new(std::sync::Mutex::new(ownership_lock));

    // Single-daemon-per-DB guard (U-F): refuse to start a second daemon on the
    // same database unless explicitly overridden. A different db path (tests
    // use distinct temp DBs) always proceeds.
    if let Err(message) = run_startup_guard(&db_path).await {
        eprintln!("{message}");
        crate::cli_log::exit_after_tee(1);
    }

    // Keep an exclusive DB-lifetime claim until the server future returns.
    // This closes the race between two clients that both pass port-file
    // liveness checks before either writes discovery.
    let db_lock_result = {
        let database = std::path::Path::new(&db_path);
        let canonical = crate::daemon::ownership::canonical_db_path(database);
        rightkit_fs::FileLock::try_acquire(&canonical.with_extension("daemon.lock"))
    };
    let _db_lifetime_lock = match db_lock_result {
        Ok(lock) => lock,
        Err(error) => {
            eprintln!("[serve] database daemon lock unavailable: {error}");
            crate::cli_log::exit_after_tee(1);
        }
    };

    // DL-013 — orphan recovery sweep, once per daemon start.
    //
    // Runs after the DB-lifetime claim is held and before any new work is
    // accepted. `recover_orphans` is deliberately conservative: it re-checks
    // each journaled worker's exact process identity and *adopts* the ones
    // that still match, terminating only those whose pid has since been
    // reused by an unrelated process — rather than either blindly trusting or
    // blindly killing every recorded pid.
    //
    // Only the primary daemon sweeps. An auxiliary daemon started against an
    // explicit `--db` elsewhere must not replay the primary's interrupted
    // sessions against the wrong database (see `primary_daemon` above).
    if primary_daemon {
        if let Some(journal) = crate::daemon::recovery::default_journal_path() {
            let adopted = crate::daemon::recovery::recover_orphans(&journal);
            if !adopted.is_empty() {
                eprintln!(
                    "[serve] recovered {} orphaned worker(s) from a previous run",
                    adopted.len()
                );
            }
        }
    }

    // Try to open storage — non-fatal: we log and continue without persistence.
    //
    // CG-C01 — routed through `daemon::migrate::open_with_migration_report`
    // rather than `Storage::open` directly, so the pending-migration journal
    // and the applied-migrations flag are observable at runtime instead of
    // being a silent side effect of opening the database. Both are reported
    // below; the journal write/clear itself happens inside
    // `rightkit_agent_engine_storage::migrations::migrate`, which `Storage::open` already
    // calls, so this wrapper adds reporting, not a second migration path.
    let mut storage_open_failure: Option<String> = None;
    let storage: Option<SharedStorage> =
        match crate::daemon::migrate::open_with_migration_report(&db_path) {
            Ok((mut s, migration_report)) => {
                // Exclusive DB-lifetime ownership is held before storage opens.
                // An unresolved prior-process fence is an unknown outcome,
                // never permission to dispatch the accepted input again.
                match s.reconcile_orphaned_message_dispatches(
                    &rightkit_agent_engine_protocol::now_iso(),
                ) {
                    Ok(count) if count > 0 => eprintln!(
                        "{}",
                        serde_json::json!({
                            "event": "orphaned_message_dispatches_reconciled",
                            "count": count,
                            "effectState": "unknown"
                        })
                    ),
                    Ok(_) => {}
                    Err(error) => {
                        eprintln!("[serve] cannot reconcile orphaned dispatch fences: {error}");
                        crate::cli_log::exit_after_tee(1);
                    }
                }
                if let Some(journal) = &migration_report.resumed_from_crash {
                    eprintln!(
                        "[serve] recovered from an interrupted migration: a previous run \
                         left a pending journal (v{} -> v{}, {} pending, pid {}); \
                         schema resumed cleanly via PRAGMA user_version",
                        journal.from_version,
                        journal.to_version,
                        journal.pending_versions.len(),
                        journal.pid
                    );
                }
                if migration_report.applied_migrations {
                    eprintln!("[serve] database migrations applied on startup");
                }
                // Here the database is this process's alone and nothing serves or runs yet, so a
                // tool call still unfinished belongs to a process that is gone.
                crate::session_startup_recovery::settle_unfinished_tool_calls(
                    &mut s,
                    &rightkit_agent_engine_protocol::now_iso(),
                );
                Some(SharedStorage::new(s))
            }
            Err(e) => {
                // Rule 7: the failure is user-visible. The daemon stays up so the app can show
                // "History is not being saved" and `/health` reports `storageAvailable: false`,
                // but it refuses to start a turn rather than run without persistence.
                eprintln!("[serve] storage unavailable ({e}); turns are refused until it opens");
                storage_open_failure = Some(e.to_string());
                None
            }
        };

    // Install the daemon-lifetime Adapt host before routes are composed so
    // proposal intake uses the same durable guidance store across requests
    // and restarts. Policy remains fail-closed until startup supplies its
    // authenticated authority adapter.
    if let Some(ref durable_storage) = storage {
        // Receipts persist to the same durable storage as guidance so replay
        // dedup and the stale-base CAS race guard survive a daemon restart;
        // an in-memory log would otherwise reopen every prior receipt_id to
        // re-application after every restart.
        let host = crate::api_adapt::AdaptApplicationHost::from_storage(
            durable_storage.clone(),
            std::sync::Arc::new(rightkit_agent_engine_core::adapt_consumer::DenyAllAuthority),
            rightkit_agent_engine_core::adapt_consumer::ProjectionRegistry::new(),
            std::sync::Arc::new(
                crate::api_adapt::adapt_application_host::StorageApplicationReceiptLog::new(
                    durable_storage.clone(),
                ),
            ),
        );
        let _ = crate::api_adapt::install_adapt_application_host(host);
    }

    // Bind first so we know the actual port (when port == 0). The owner listener is RightKit's
    // loopback host (127.0.0.1 only: Host check, Origin and CORS, bearer check, per-class rate
    // limit, connection cap); the router joins it through the adapter once it is built. A
    // network listener exists only under `serve --lan` on a host that offers one.
    let router_slot = std::sync::Arc::new(crate::loopback_adapter::RouterSlot::new(
        tokio::runtime::Handle::current(),
        token.clone(),
    ));
    let host =
        crate::loopback_adapter::start(port, &token, router_slot.clone()).unwrap_or_else(|error| {
            #[cfg(unix)]
            let detail = file_descriptor_error(&error, &raise_nofile_soft_limit());
            #[cfg(not(unix))]
            let detail = file_descriptor_error(&error);
            panic!("failed to bind serve port: {detail}")
        });
    let actual_port = host.port();

    // The startup contract line is written below, immediately before the listener serves (R3): a
    // launcher that has read it can call `/health` on its first try.
    let info = LoopbackRecord::for_this_process(
        actual_port,
        &token,
        &RecordLabels {
            database_path: db_path.to_string(),
            protocol_version: rightkit_agent_engine_api_platform::health::PROTOCOL_VERSION,
            schema_id: crate::host_identity::schema("daemon.v1"),
            runtime: "rust".to_string(),
            generation: 1,
        },
    );
    init_daemon_telemetry();

    let config = load_current_merged_config();

    // Resolve provider / model (configured routes first, then the OpenRouter hosted default).
    let engine_cfg = if let Some(cfg) =
        resolve_engine_config(&config, model.as_deref(), provider.as_deref())
    {
        eprintln!(
            "[serve] provider route model={} baseUrl={}",
            cfg.model_id, cfg.base_url
        );
        Some(cfg)
    } else {
        // State what was actually inspected. "No API key" is only one of
        // the reasons resolution fails; a configured route that names an
        // unknown model, or a workspace-only route the boot-time merged
        // config never sees, lands here too.
        let route_count = config.provider_routes.len();
        let reason = if route_count == 0 {
            format!("no provider API key and no local provider route are configured (checked ~/{home}/config.toml). Add a key in Settings, or register a local OpenAI-compatible route, then restart {app}.", home = rightkit_agent_config::state_dir_name(), app = rightkit_agent_config::app_name())
        } else {
            let names = config
                .provider_routes
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "{route_count} provider route(s) are configured ({names}) but none resolved for the requested model{}. Check that the route's model matches the session model and that its baseUrl is reachable, then restart {app}.",
                model
                    .as_deref()
                    .map(|m| format!(" '{m}'"))
                    .unwrap_or_default(),
                app = rightkit_agent_config::app_name()
            )
        };
        eprintln!("[serve] engine unavailable — {reason}");
        crate::api::record_engine_unavailable_reason(reason);
        None
    };
    let engine_route_provider = engine_cfg.as_ref().and_then(|cfg| {
        engine_route_provider(
            &config,
            model.as_deref(),
            provider.as_deref(),
            &cfg.model_id,
        )
    });

    // Load agent overrides from config files and apply them on top of builtins.
    let remote_cfg = config.remote.clone();
    let agent_overrides: std::collections::HashMap<String, (String, String)> = config
        .orchestration
        .agents
        .into_iter()
        .map(|(name, ov)| {
            let provider_id = normalized_agent_override_provider_id(ov.provider_id);
            (name, (ov.model_id, provider_id))
        })
        .collect();
    let boss_model = config.orchestration.boss_model;
    let mut effective_registry = AgentRegistry::with_builtins();
    if !agent_overrides.is_empty() {
        effective_registry.apply_config_overrides(&agent_overrides);
    }
    let resolved_boss_model = resolve_configured_model_alias(&boss_model, &effective_registry);
    let budget_cfg = config.orchestration.budget.clone();

    // Persist learning under the state root so self-improvement accumulates across
    // restarts; fall back to in-memory if there is no state directory.
    let evo_path = rightkit_agent_config::state_root().map(|root| root.join("evolution.db"));
    if let Some(p) = evo_path.as_ref() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    let evo_db = evo_path
        .as_ref()
        .and_then(|p| evo_db::EvolutionDb::open(p).ok());
    // Membrane is Pulse's CLI only (Orthic-Labs/pulse#26). Memory routes through
    // the adapter-backed backend; Pulse absent yields a typed unavailable backend
    // with context off (OFF_REASON). No resident holder, no loopback transport.
    let mut serve_context_degraded: Option<String> = None;
    let memory_backend = match rightkit_memory_client::backend::native::connect_from_environment() {
        Ok(backend) => {
            // Pulse absent connects to the typed unavailable backend; the
            // context is still off and must be reported degraded.
            if rightkit_memory_client::backend::native::context_is_off() {
                use std::io::Write as _;
                let _ = writeln!(
                    std::io::stderr(),
                    "[serve] Membrane context unavailable (context off): {}",
                    rightkit_memory_client::membrane::OFF_REASON
                );
                serve_context_degraded =
                    Some(rightkit_memory_client::membrane::OFF_REASON.to_string());
            }
            backend
        }
        Err(error) => {
            // Keep diagnostics off startup-contract stdout, regardless of
            // tracing subscriber configuration.
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "[serve] Membrane context unavailable (context off): {error}"
            );
            // D18: context failure never prevents local execution. Keep the
            // daemon alive with typed-unavailable memory and a visible reason;
            // no local context store is created as a fallback.
            serve_context_degraded = Some(rightkit_memory_client::membrane::OFF_REASON.to_string());
            std::sync::Arc::new(
                rightkit_memory_client::backend::unavailable::UnavailableMemoryBackend::new(
                    error.code(),
                    error.message(),
                ),
            ) as std::sync::Arc<dyn rightkit_memory_client::backend::MemoryBackend>
        }
    };
    let (learning, audit, observations, trajectories) = match evo_db {
        Some(db) => (
            learning::LearningHarness::open(db.clone()),
            audit::AuditLog::open(db.clone()),
            observation::ObservationStore::open(db.clone()),
            trajectory::TrajectoryStore::open(db),
        ),
        None => (
            learning::LearningHarness::new(),
            audit::AuditLog::new(),
            observation::ObservationStore::new(),
            trajectory::TrajectoryStore::new(),
        ),
    };

    let token_for_telegram = token.clone();
    let mut state = DaemonState::new(token);
    if let Some(reason) = serve_context_degraded {
        state = state.with_context_degraded(reason);
    }
    let mut state = state
        .with_runtime_info(actual_port, db_path.clone())
        .with_runtime_middleware_store_path(runtime_middleware_store_path(&db_path))
        .with_recipe_store_path(recipe_store_path(&db_path))
        .with_skillopt_store_path(skillopt_store_path(&db_path))
        .with_spec_store_path(spec_store_path(&db_path))
        .with_learning(learning)
        .with_memory_backend(memory_backend)
        .with_membrane(crate::native_transcript_exporter::membrane_backend())
        .with_transcript_exporter(Some(std::sync::Arc::new(
            crate::native_transcript_exporter::NativeTranscriptExporter::new(),
        )))
        .with_audit(audit)
        .with_observations(observations)
        .with_trajectories(trajectories)
        .with_telegram_remote_config(remote_cfg.clone());

    // PL-004: provider extensions are admitted through daemon-owned registry
    // state. Discovery contributes no trust; malformed/colliding documents
    // remain visible as startup diagnostics instead of partial routes.
    if let Err(error) = state.register_provider_extensions() {
        eprintln!("[serve] provider extension registration unavailable: {error}");
    }

    // FM-145: the daemon decides Pro itself from the entitlement snapshot the licence owner (the
    // desktop shell) delivers over the daemon's current-user-only local transport, service
    // `engine-license-<port>`, method `license.snapshot`; the peer is verified by executable and
    // code signature before a byte of the frame is read. Until the first accepted delivery, and
    // whenever the snapshot is absent, forged, expired or unreadable, the gate is Free (fail
    // closed). The gate is attached for every daemon; a daemon started without the licence owner's
    // executable and a signing identity (a CLI or standalone `serve`) hosts no service and stays
    // Free. The service stays published while this function runs and is released when it returns.
    let license_gate = std::sync::Arc::new(crate::license::LicenseGate::new());
    state = state.with_license_gate(license_gate.clone());
    let _license_service =
        match crate::license_ipc::host_launch_license_service(license_gate, actual_port) {
            Ok(service) => service,
            Err(error) => {
                eprintln!("[license] licence service unavailable, running as Free: {error}");
                None
            }
        };

    // FM-100: eagerly initialize the global single-flight MCP pool at daemon
    // startup so concurrent session loads dedupe to one in-flight build (the
    // same contract jcode's `init_shared_pool` guarantees at daemon boot).
    let _mcp_pool = rightkit_mcp::agent_mcp::init_shared_pool().await;
    // FM-100 reaper: periodically evict idle (zero-lease) transports from the
    // lower leasing layer, then drop the matching shared single-flight cache
    // entries so a dead transport is never served. Both pools are daemon-wide
    // singletons, so this task is spawned exactly once at boot.
    {
        let shared = _mcp_pool.clone();
        let lower = state.mcp_pool.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                ticker.tick().await;
                let evicted = lower.evict_idle(std::time::Duration::from_secs(300));
                for key in evicted {
                    shared.invalidate_service(&key).await;
                }
            }
        });
    }
    if let Some(store) = &storage {
        state = state.with_storage(store.clone());
    }
    if let Some(reason) = storage_open_failure {
        state = state.with_storage_open_failure(reason);
    }

    // Resolve the workflow feature gate from the merged config and attach a
    // per-router [`WorkflowApiState`] when the gate is on and storage is
    // available. The router mount in [`api_router::build_router`] honours
    // the gate (mounts when on, hides when off); the per-handler 423 in
    // `api_workflows::routes` is the defence-in-depth fallback for the
    // (currently impossible) case where the gate is on but state is None.
    let workflows_feature = rightkit_workflow::control_plane::prelude::FeatureGate::from_config(
        config.features.workflows_enabled,
    );
    state = state.with_workflows_feature(workflows_feature);
    if workflows_feature.is_enabled() {
        if let Some(store) = storage.clone() {
            let import_verifier = std::sync::Arc::new(
                crate::api_workflows::state::Ed25519PackageVerifier::from_config(
                    &config.features.workflow_import_trusted_public_keys,
                ),
            );
            let workflow_api_state =
                crate::api_workflows::WorkflowApiState::new_with_import_verifier(
                    store,
                    workflows_feature,
                    import_verifier,
                );
            tracing::info!(
                workflow_gate = workflows_feature.is_enabled(),
                "autonomous workflow control plane mounted (WP-09 / ADR-0021)"
            );
            state = state.with_workflow_api_state(workflow_api_state);
        } else {
            tracing::warn!(
                "workflows_enabled=true but storage is unavailable; \
                 workflow REST surface is not mounted"
            );
        }
    }

    // Seed the in-memory settings store from persisted config so budgets and
    // iteration limits saved in a previous session take effect on startup.
    {
        let mut s = lock_recover(&state.settings, "state.settings");
        s.per_task_max_usd = budget_cfg.per_task_max_usd;
        s.per_goal_max_usd = budget_cfg.per_goal_max_usd;
        s.per_session_max_usd = budget_cfg.per_session_max_usd;
        s.per_agent_call_max_usd = budget_cfg.per_agent_call_max_usd;
        s.max_retries_per_role = budget_cfg.max_retries_per_role;
        s.max_wall_clock_minutes = budget_cfg.max_wall_clock_minutes;
        s.turn_max_wall_clock_minutes = config.turn.max_wall_clock_minutes.unwrap_or(0);
        s.max_iterations = budget_cfg.max_iterations;
        s.max_workers = budget_cfg.max_workers;
        // `serve --resident` is how installed-service launches (SCM, launchd,
        // systemd --user, the per-user task lane) declare they must survive
        // the no-client linger window. It only ever turns the toggle on and
        // is intentionally not persisted, so uninstalling the service cleanly
        // reverts residency; the saved setting (`[daemon] keep-resident`) is
        // written by the settings save alone.
        s.keep_daemon_resident =
            s.keep_daemon_resident || resident || config.daemon.keep_resident.unwrap_or(false);
    }
    if let Some(mut cfg) = engine_cfg {
        cfg.fallback_models = config.model.fallback_models.clone();
        // Boss model from config overrides the CLI --model flag. The setting
        // accepts either a raw model slug or an agent alias such as
        // "conductor"; resolve aliases before building the provider route.
        let route_provider =
            if resolved_boss_model.is_empty() || resolved_boss_model == cfg.model_id {
                engine_route_provider
            } else {
                None
            };
        if !resolved_boss_model.is_empty() {
            cfg.model_id = resolved_boss_model;
        }
        state = state
            .with_engine(cfg)
            .with_engine_route_provider(route_provider);
    }
    if !agent_overrides.is_empty() {
        state.agent_registry = Arc::new(effective_registry);
    }

    // Startup housekeeping (marking interrupted sessions) runs in the BACKGROUND so it
    // never delays the HTTP listener bind: with accumulated sessions
    // and a loaded machine the serial version pushed readiness past 30s
    // (e2e readiness deadline, and a bad first-run feel). Nothing below is
    // required to serve requests.
    let recovery_live_generations = state.cli_recovery_live_generations.clone();
    let recovery_live_epoch_state = state.cli_recovery_live_epoch.clone();
    {
        let storage = storage.clone();
        tokio::spawn(async move {
            // PR 13: walk every active binding through the recovery
            // walker before any resume attempts to reach the bridge.
            // The walker projects each persisted row to a snapshot,
            // re-validates the executable digest, and compares stored
            // generation / epoch against the live runtime state. Each
            // outcome is logged so the UI can surface refusals with
            // their stable code and hint; outcomes marked `Resume`
            // become the set the supervisor resumes natively.
            if let Some(store) = &storage {
                let live_epoch = recovery_live_epoch_state.current();
                let outcomes = crate::cli_recovery_runtime::walk_active_bindings_at_startup(
                    store,
                    &recovery_live_generations,
                    &live_epoch,
                )
                .await;
                for outcome in outcomes {
                    match outcome.decision {
                        rightkit_agents::driver_host::cli_runtime::ResumeDecision::Resume {
                            ..
                        } => {
                            // Native resume will be re-attempted when the
                            // executor's resume() path is invoked with
                            // the daemon-bound guard attached.
                        }
                        rightkit_agents::driver_host::cli_runtime::ResumeDecision::Refuse(
                            ref error,
                        ) => {
                            eprintln!(
                                "[serve] refusing to resume binding {}: {} ({})",
                                outcome.binding_id,
                                error,
                                error.code()
                            );
                        }
                    }
                }
            }
            if let Some(store) = &storage {
                let s = store.lock().await;
                // Recorded before the rows are read, so it is a lower bound on
                // every write that can race this scan (see the conditional write in
                // `session_startup_recovery`).
                let scan_started = now_iso();
                crate::session_startup_recovery::mark_unsettled_sessions_interrupted(
                    &s,
                    &scan_started,
                    &now_iso(),
                );
            }
        });
    }

    // Seed supervisor residency before any client attaches. Workflow-enabled
    // daemons remain eligible for schedule evaluation from birth; workers
    // recovered above are already adopted by the workflow recovery path.
    crate::api_clients::supervisor_seed_startup_residency(usize::from(
        workflows_feature.is_enabled(),
    ));

    // Seed a default session so a fresh daemon is immediately usable. Event
    // persistence (and the session row) are now wired inside `create_session`
    // for every session, so no special-casing here.
    // Titled "New session" so the auto-title path (`should_auto_title`) renames
    // it from the first real message, like every user-created session.
    // It starts on the configured default model, as a session created over HTTP does
    // (`api_sessions/lifecycle.rs`): that is what resolves its provider id from a
    // `[provider-routes]` entry. Seeded without a model it reported the default model with no
    // provider id, and a client that needs one for a config route could not use it.
    let default_model = config.model.default_model.trim();
    let _default_session = state.create_session_with_options(
        "default",
        None,
        "",
        "New session",
        None,
        crate::api::SessionRuntimeOptions {
            model: (!default_model.is_empty()).then(|| default_model.to_string()),
            fallback_models: config.model.fallback_models.clone(),
            ..Default::default()
        },
    );

    scheduler::spawn_schedule_runner(state.clone());
    // Keep idle minimization resident from daemon birth, including the
    // zero-client case. The loop is scope-owned so shutdown aborts its timer
    // instead of leaving a background wakeup behind.
    // R26: only this path, the daemon's, can host Membrane's resident.
    crate::membrane_binding::resident_host::bind_presence(state.presence.clone());
    let idle_state = state.clone();
    // RA-003: the sweep itself now runs for real (see
    // `api_clients::run_daemon_idle_eviction_sweep`) instead of only reaping
    // expired client leases. Off by default: `<PREFIX>_IDLE_EVICTION_MINUTES`
    // opts in. Idle = no turn, no SSE subscriber, no attached client.
    // Not on by default until an evicted session resumes on its next turn
    // (issue 476; the 2026-11-07 session audit found the 30-minute default
    // broke resume for every `serve`).
    let idle_eviction_policy = crate::api_clients::idle_eviction_policy_from_env();
    let _idle_eviction_loop = crate::daemon::idle_eviction::IdleEvictionLoop::start(
        std::time::Duration::from_secs(60),
        move || {
            rightkit_agent_telemetry::record_wakeup();
            let _ = crate::api_clients::reap_expired_clients(&idle_state);
            if !matches!(
                idle_eviction_policy,
                crate::daemon::residency::IdleEvictionMinutes::Off
            ) {
                crate::daemon::idle_eviction::claim_idle_root_sessions(&idle_state);
            }
            let report = crate::api_clients::run_daemon_idle_eviction_sweep(
                &idle_state,
                idle_eviction_policy,
            );
            if report.evicted_workers > 0
                || report.eviction_failures > 0
                || report.passivation_failures > 0
                || report.drain_timed_out
            {
                tracing::info!(
                    refreshed = report.refreshed_workers,
                    refresh_failures = report.refresh_failures,
                    passivated = report.passivated_workers,
                    passivation_failures = report.passivation_failures,
                    evicted = report.evicted_workers,
                    eviction_failures = report.eviction_failures,
                    drain_timed_out = report.drain_timed_out,
                    "idle eviction sweep"
                );
            }
        },
    );
    crate::learning::spawn_daily_analyzer(std::sync::Arc::new(state.clone()));

    // Workflow processing uses same writer as HTTP handlers. Startup replay
    // happens before polling; shutdown drops this task through daemon watch.
    if workflows_feature.is_enabled() {
        if let Some(workflow_storage) = storage.clone() {
            let supervisor = crate::workflow::maybe_build_supervisor(
                workflow_storage.clone(),
                workflows_feature,
                std::sync::Arc::new(rightkit_workflow::control_plane::prelude::SystemClock::new()),
            );
            if let Some(supervisor) = supervisor {
                let recovery = crate::workflow::RecoveryWorker::new(
                    workflow_storage.clone(),
                    std::sync::Arc::new(
                        rightkit_workflow::control_plane::prelude::SystemClock::new(),
                    ),
                );
                let workflow_state = std::sync::Arc::new(state.clone());
                let mut workflow_shutdown = state.shutdown_tx.subscribe();
                tokio::spawn(async move {
                    if let Err(error) = recovery.rehydrate().await {
                        tracing::error!(%error, "workflow recovery failed");
                    }
                    let mut tick = tokio::time::interval(tokio::time::Duration::from_secs(1));
                    // FM-102 / S:G11: when a trusted remote A2A executor is
                    // configured, daemon startup now injects a real, fail-closed
                    // adapter (trusted transport + ed25519 trust-root verifier)
                    // through `new_with_a2a_adapter`. When unconfigured, A2A
                    // stays closed (`None`), preserving the fail-closed default. Without
                    // feature `workflow-a2a-env` the environment is not read and A2A is
                    // always closed.
                    #[cfg(feature = "workflow-a2a-env")]
                    let a2a_adapter =
                        crate::workflow::executors::try_build_daemon_a2a_adapter(workflows_feature);
                    #[cfg(not(feature = "workflow-a2a-env"))]
                    let a2a_adapter: Option<
                        std::sync::Arc<crate::workflow::executors::A2aAdapter>,
                    > = None;
                    let dispatcher = std::sync::Arc::new(
                        crate::workflow::dispatcher::RuntimeNodeDispatcher::new_with_a2a_adapter(
                            workflow_state,
                            a2a_adapter,
                        ),
                    );
                    let executor = crate::workflow::NodeExecutor::new(
                        workflow_storage.clone(),
                        supervisor.clone(),
                        dispatcher,
                        std::sync::Arc::new(
                            rightkit_workflow::control_plane::prelude::SystemClock::new(),
                        ),
                        crate::workflow::ResourceLimiters {
                            max_concurrent_per_run: 1,
                            max_total_concurrent: 4,
                            max_input_bytes: 1_048_576,
                        },
                    );
                    let continuations =
                        crate::workflow::ContinuationWorker::new(workflow_storage.clone());
                    let cron = crate::workflow::CronWorker::new(workflow_storage.clone());
                    let monitor_queue =
                        std::sync::Arc::new(crate::workflow::MonitorEventQueue::new());
                    let monitor = crate::workflow::MonitorWorker::new(
                        workflow_storage.clone(),
                        monitor_queue,
                    );
                    loop {
                        tokio::select! {
                            _ = workflow_shutdown.changed() => break,
                            tick_instant = tick.tick() => {
                                // R12/CR-38: one daemon wakeup. The workflow
                                // tick runs on its interval regardless of
                                // whether any continuation or cron job is
                                // actually due, so it counts toward idle cost
                                // the same way the presence reaper does.
                                rightkit_agent_telemetry::record_wakeup();
                                // OPS-003 event-loop stall probe: the interval
                                // resolves to its scheduled deadline; the gap
                                // between that deadline and now is scheduler
                                // delay, the honest stall measure.
                                rightkit_agent_telemetry::record_event_loop_delay(
                                    std::time::Instant::now()
                                        .saturating_duration_since(tick_instant.into()),
                                );
                                continuations.tick().await;
                                cron.tick().await;
                                monitor.tick().await;
                                match supervisor.claim_ready(crate::workflow::SupervisorLeaseTtl { initial_secs: 30, renewal_secs: 10 }).await {
                                Ok(claims) => for initial_claim in claims {
                                    let holder = format!("pid_{}", std::process::id());
                                    let mut claim = initial_claim;
                                    crate::api_clients::supervisor_claim_worker(
                                        &claim.run_id,
                                        &claim.run_id,
                                    );
                                    // A bounded drive owns one lease generation at a time. Each
                                    // renewed claim re-reads projections, so node selection never
                                    // runs on a stale snapshot after a sibling completion.
                                    for _ in 0..128 {
                                        let run_id = claim.run_id.clone();
                                        match executor.run_pass(claim).await {
                                            Ok(crate::workflow::PassOutcome::Advanced { .. }) => {
                                                match supervisor.claim_run(&run_id, &holder, 30).await {
                                                    Ok(next) => claim = next,
                                                    Err(error) => { tracing::warn!(%error, %run_id, "workflow lease heartbeat/renewal failed"); break; }
                                                }
                                            }
                                            Ok(crate::workflow::PassOutcome::Failed { failure, .. }) => {
                                                if let Err(error) = supervisor.release_run(&run_id, &holder, Some(failure)).await {
                                                    tracing::warn!(%error, %run_id, "workflow failed-run release failed");
                                                }
                                                crate::api_clients::supervisor_release_worker(&run_id);
                                                break;
                                            }
                                            Ok(crate::workflow::PassOutcome::Completed { .. }) => {
                                                if let Err(error) = supervisor.release_run(&run_id, &holder, None).await {
                                                    tracing::warn!(%error, %run_id, "workflow completed-run release failed");
                                                } else {
                                                    monitor.publish_workflow_completion(&run_id).await;
                                                }
                                                crate::api_clients::supervisor_release_worker(&run_id);
                                                break;
                                            }
                                            Ok(crate::workflow::PassOutcome::Busy | crate::workflow::PassOutcome::Waiting { .. } | crate::workflow::PassOutcome::Empty) => break,
                                            Err(error) => { tracing::warn!(%error, %run_id, "workflow executor pass failed"); break; }
                                        }
                                    }
                                },
                                Err(error) => tracing::warn!(%error, "workflow supervisor tick failed"),
                            }
                            },
                        }
                    }
                });
            }
        }
    }

    // Client-presence reaper (U-F): sweeps expired client leases and decides
    // whether the daemon should self-exit once the refcount has been at zero
    // (with nothing in flight) for the linger window. Never fires for a bare
    // dev/test daemon that no client has ever attached to.
    spawn_client_presence_reaper(state.clone());

    let telegram_runtime_status = state.telegram_status.runtime.clone();
    let shutdown_rx = state.shutdown_tx.subscribe();
    let live_sessions = state.sessions.clone();
    let shutdown_storage = state.storage.clone();
    let shutdown_runtime_middleware = state.runtime_middleware.clone();
    spawn_runtime_middleware_flusher(&state.runtime_middleware);

    // OPS-003: periodic resource sampler feeding /runtime/resource-metrics.
    crate::api_runtime::spawn_resource_sampler(state.clone());
    let app = build_router(state);

    // Hourly retention job.
    //
    // CR-16: canonical-history invariant. The append-only `events` table is
    // the canonical event ledger; a `SessionCompacted` event is an
    // IMMUTABLE PROJECTION RECORD referencing the source seq range it
    // summarizes (see `rightkit_agent_engine_core::compaction_archive::
    // CompactionProjectionRecord`), never a rewrite of the events that
    // produced it. Deleting the pre-compaction rows this job used to run
    // unconditionally destroyed exactly the range a projection is supposed
    // to remain verifiable against -- replay, audit, export, and recovery
    // could no longer check a projection against its canonical source once
    // that source was gone. That made retention an IMPLICIT CONSEQUENCE of
    // compaction rather than a policy an operator opted into.
    //
    // Destructive retention remains fail-closed until the product has an
    // authenticated restoration path into the canonical ledger. The env var
    // is intentionally ignored: an operator toggle must not authorize
    // irreversible deletion of the only canonical event rows.
    let event_retention_enabled = false;
    if let Some(storage_arc) = storage.clone() {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(3600));
            let mut pending_projections: PendingProjections = std::collections::HashMap::new();
            loop {
                interval.tick().await;
                let store = storage_arc.lock().await;
                run_event_retention_pass(&store, event_retention_enabled, &mut pending_projections);
            }
        });
    }

    // Spawn the Telegram long-poll task if a bot token is configured.
    if let Some(bot_token) = remote_cfg.telegram_token {
        let spawn_port = actual_port;
        let spawn_token = token_for_telegram;
        let allowed = remote_cfg.telegram_allowed_users.clone();
        tokio::spawn(async move {
            telegram_task::run_telegram_bot(
                bot_token,
                allowed,
                spawn_port,
                spawn_token,
                telegram_runtime_status,
            )
            .await;
        });
    }

    // Publish discovery only after every blocking startup stage has completed.
    // A bound listener is not a ready daemon: publishing earlier makes clients
    // attach to a process that cannot answer while memory/model initialization
    // is still running or stuck.
    if primary_daemon {
        write_daemon_port_file(&info);
    } else {
        write_auxiliary_port_file(&info, std::path::Path::new(&db_path));
        eprintln!(
            "[serve] auxiliary daemon (--db): discovery record at {}, not ~/{home}/daemon.port",
            auxiliary_discovery_path(std::path::Path::new(&db_path)).display(),
            home = rightkit_agent_config::state_dir_name()
        );
    }

    // Same readiness point, reported back to a reload coordinator. If this
    // process was spawned as a reload replacement it now satisfies the same
    // definition of ready that discovery uses, so publish `SocketReady` for
    // that request; the coordinator's `wait_ready` is blocked on exactly this
    // and would otherwise hit its deadline and roll us back. No-op for an
    // ordinary start (the identity env vars are absent).
    if crate::daemon::reload::publish_socket_ready_if_replacement(&format!(
        "127.0.0.1:{actual_port}"
    )) {
        eprintln!("[serve] published reload socket-ready for replacement");
    }

    // The drain is bounded. `with_graceful_shutdown` waits for in-flight
    // requests to finish, and an SSE stream never finishes — a subscribed UI
    // holds one open indefinitely. So an otherwise clean shutdown parked here
    // forever: the listener was already closed, the process stayed alive, and
    // the code below (which clears the port file) was never reached. What the
    // user saw was an app whose every request was refused while
    // `daemon.port` still advertised the dead port, with no way back short of
    // quitting the app.
    // The startup contract line is the first stdout output and comes last among the startup steps
    // (daemon-lifecycle R3): the listener is bound, the router is built and every blocking stage
    // has finished, so the launcher's first `/health` call is answered, not refused or left waiting.
    // `serve --lan`: a guest-only listener on the network address (lan_listener.rs).
    if let Some(options) = crate::lan_listener::OPTIONS.get().copied() {
        match crate::lan_listener::start(app.clone(), options).await {
            Ok(address) => eprintln!(
                "[serve] LAN listener on http://{address} (guest links only; the owner token stays on loopback)"
            ),
            Err(error) => eprintln!("[serve] LAN listener not started: {error}"),
        }
    }
    router_slot.bind(app.clone());
    rightkit_sidecar::write_json_line_flush(&mut std::io::stdout().lock(), &info, 64 * 1024)
        .unwrap_or_else(|error| panic!("startup contract line not written: {error}"));
    shutdown_signal(
        shutdown_rx,
        primary_daemon,
        ownership_lock.clone(),
        live_sessions,
        shutdown_storage,
        shutdown_runtime_middleware,
    )
    .await;
    // R26: a hosted Membrane resident never outlives the daemon: close its pipe, wait up to
    // 2 s, then kill it.
    let _ = tokio::task::spawn_blocking(crate::membrane_binding::resident_host::shutdown).await;
    match tokio::time::timeout(
        SHUTDOWN_DRAIN_TIMEOUT,
        tokio::task::spawn_blocking(move || host.shutdown()),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => eprintln!("[serve] the loopback host shutdown task failed: {error}"),
        Err(_) => eprintln!(
            "[serve] the loopback host did not finish draining within {}s",
            SHUTDOWN_DRAIN_TIMEOUT.as_secs()
        ),
    }

    // Graceful exit (Ctrl-C/SIGTERM or client-presence auto-exit): remove the
    // port file so CLI subcommands and the startup guard don't find a stale
    // (now-dead) daemon. An auxiliary daemon removes only its own record beside
    // its database, never the primary daemon's file.
    remove_daemon_port_file();
    // #296: revoke the interpreter read-root ACL leases pinned for the life of
    // this process so no grant for a dead AppContainer SID stays on the user's
    // Python install.
    #[cfg(windows)]
    rightkit_agent_coding_tools::sandbox::release_pinned_read_roots();
}

/// Cap on the post-shutdown drain. Long enough for a real request to finish,
/// short enough that a never-ending stream cannot strand the process.
pub(crate) const SHUTDOWN_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The longest a daemon that accepted a stop may take to exit by itself: its ordered shutdown
/// steps (forced at `DEFAULT_SHUTDOWN_EXIT_GRACE`), then the drain (forced at
/// `SHUTDOWN_DRAIN_TIMEOUT`), plus slack. A caller that escalates to signals sooner cuts short a
/// shutdown that is still inside its own contract (issue 504).
pub(crate) fn shutdown_exit_bound() -> std::time::Duration {
    crate::daemon::shutdown::DEFAULT_SHUTDOWN_EXIT_GRACE
        + SHUTDOWN_DRAIN_TIMEOUT
        + std::time::Duration::from_secs(2)
}

/// DL-011 ordered shutdown phases: runtime, then (primary daemon only) API and persistence, then
/// (Windows) the sandbox ACL leases. Each phase has `SHUTDOWN_PHASE_DEADLINE`; the whole shutdown
/// is forced at `DEFAULT_SHUTDOWN_EXIT_GRACE`.
fn shutdown_phases(primary_daemon: bool) -> rightkit_daemon::OrderedShutdown {
    use crate::daemon::shutdown::{DEFAULT_SHUTDOWN_EXIT_GRACE, SHUTDOWN_PHASE_DEADLINE};
    // Phase 1 — runtime. Nothing to tear down here: the loopback host closes the listener
    // and drains in-flight requests once the shutdown future returns. The phase
    // exists so the ordering is explicit and observable in the log.
    let mut shutdown =
        rightkit_daemon::OrderedShutdown::new().phase("runtime", SHUTDOWN_PHASE_DEADLINE, || {
            eprintln!("[serve] shutdown step 'runtime': drain requested, listener closing");
            Ok(())
        });
    if primary_daemon {
        let journal_path = crate::daemon::recovery::default_journal_path();
        // Phase 2 — API: stop advertising the port now rather than after the drain. A client
        // that discovered this daemon during the drain would be routed to a socket that is
        // already refusing connections.
        shutdown = shutdown
            .phase("api", SHUTDOWN_PHASE_DEADLINE, || {
                remove_daemon_port_file();
                Ok(())
            })
            // Phase 3 — persistence: a clean exit leaves no stale worker records for the next
            // start's DL-013 recovery sweep to consider.
            .phase("persistence", SHUTDOWN_PHASE_DEADLINE, move || {
                if let Some(path) = journal_path {
                    crate::daemon::recovery::clear_journal(&path);
                }
                Ok(())
            });
        // Owner lock remains held through server drain & DB-lock release: `_ownership_lock`
        // keeps its guard alive until the shutdown future returns.
    }
    // #296: revoke the pinned interpreter read-root ACL leases at shutdown request, not only
    // after the drain: the drain watchdog's forced exit skips the post-drain call. Grants still
    // used by a running command are revoked when its last launch ends.
    #[cfg(windows)]
    {
        shutdown = shutdown.phase("sandbox", SHUTDOWN_PHASE_DEADLINE, || {
            rightkit_agent_coding_tools::sandbox::release_pinned_read_roots();
            Ok(())
        });
    }
    shutdown
        .watchdog(DEFAULT_SHUTDOWN_EXIT_GRACE, 1)
        .on_watchdog(|code| {
            // Hard deadline is the forced-kill backstop. Keep the owner lease held until process
            // termination so a wedged daemon cannot leave descendants behind a released lock.
            eprintln!(
                "[serve] shutdown steps exceeded {}s; forcing process termination (owner lease held)",
                DEFAULT_SHUTDOWN_EXIT_GRACE.as_secs()
            );
            crate::cli_log::exit_after_tee(code);
        })
}

/// Per-session cache of the last observed pre-compaction canonical range,
/// keyed by `(session_id, compaction_seq)`. Owned by the hourly retention
/// task's loop; not persisted across a daemon restart.
type PendingProjections = std::collections::HashMap<
    (String, u32),
    rightkit_agent_engine_core::compaction_archive::CompactionProjectionRecord,
>;

/// CR-16: the real hourly retention job entry point. Both the production
/// scheduler loop above and the tests below call this same function. It is
/// deliberately fail-closed: projection verification without authenticated
/// restoration cannot authorize deletion from the canonical ledger.
///
/// The live compaction write path now builds a projection record at archive
/// time over the exact pre-compaction surface and hands it to the archive
/// sink (`CompactionArchiveInput::projection`); when such a record has been
/// persisted durably (event kind `compactionProjection`, see
/// `rightkit_agent_engine_core::compaction_archive::PROJECTION_EVENT_KIND`) this job
/// consumes it in preference to deriving a projection operationally. The
/// record remains useful for audit/recovery, but it never authorizes deletion
/// until an authenticated restoration path is implemented.
fn run_event_retention_pass(
    store: &rightkit_agent_engine_storage::Storage,
    _event_retention_enabled: bool,
    pending: &mut PendingProjections,
) {
    let _ = store;
    // Hash/range verification proves what existed, but does not restore it.
    // Until restoration is authenticated & durably appended to canonical
    // storage, every retention mode keeps all event rows.
    pending.clear();
}

include!("main_runtime_server_client_presence.rs");

fn init_daemon_telemetry() {
    rightkit_agent_telemetry::init();
}

fn resolve_configured_model_alias(
    configured: &str,
    registry: &rightkit_agent_orchestration::coding::registry::AgentRegistry,
) -> String {
    let trimmed = configured.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        registry
            .get(trimmed)
            .map(|agent| agent.model_id.clone())
            .unwrap_or_else(|| trimmed.to_string())
    }
}

fn normalized_agent_override_provider_id(provider_id: String) -> String {
    if provider_id.trim().is_empty() {
        "openrouter".to_string()
    } else {
        provider_id
    }
}

/// Write the daemon startup info to `~/.{app}/daemon.port` so CLI
/// subcommands can locate the running daemon without an env var.
///
/// The file carries the daemon bearer token; the default umask would
/// leave it world-readable on Unix, letting any local process read the
/// token and make authenticated API calls. The write goes through
/// [`rightkit_fs::write_private_file`] — atomic temp file,
/// fsync, rename, owner-only chmod / Windows DACL — so a crash mid-
/// write never leaves a half-written `daemon.port` and the previously
/// valid one is preserved intact.
fn write_daemon_port_file(info: &LoopbackRecord) {
    let Some(dir) = rightkit_agent_config::state_root() else {
        eprintln!("[daemon.port] cannot resolve private daemon home");
        crate::cli_log::exit_after_tee(1);
    };
    // ensure_secure_dir creates + hardens. Sweep afterward so the
    // existing siblings (config.toml, workspace-trust.json,
    // permission-denials.json, the memory store) are tightened by the
    // same single source of truth that tightens the database and
    // its WAL sidecars. Fail-closed: if the private dir cannot be
    // created/hardened, the daemon must not start with a world-readable
    // directory — propagate and exit non-zero.
    if let Err(e) = rightkit_fs::ensure_private_dir(&dir) {
        eprintln!(
            "[daemon.port] failed to ensure secure dir {}: {e}",
            dir.display()
        );
        crate::cli_log::exit_after_tee(1);
    }
    harden_data_dir(&dir);
    let path = dir.join("daemon.port");
    // The owner writes the record atomically and owner-only (temp file, fsync, rename).
    if let Err(e) = info.publish(&path) {
        eprintln!("[daemon.port] failed to write private port file: {e}");
        crate::cli_log::exit_after_tee(1);
    }
    let _ = DAEMON_RECORD.set(info.clone());
}

/// The record this process published, so shutdown removes only a `daemon.port` that still holds it.
static DAEMON_RECORD: std::sync::OnceLock<LoopbackRecord> = std::sync::OnceLock::new();

/// Issue 448: kill every running background shell, then wait up to 3 s for them
/// to leave `Running`. Locks are released before killing and before awaiting.
async fn stop_background_shells(
    sessions: &std::sync::Mutex<
        std::collections::HashMap<String, std::sync::Arc<crate::api::LiveSession>>,
    >,
) {
    use rightkit_agent_coding_tools::background_shell::BgStatus;
    let mut running = Vec::new();
    {
        let sessions = lock_recover(sessions, "state.sessions");
        for live in sessions.values() {
            let shells = lock_recover(&live.background_shells, "live.background_shells");
            running.extend(
                shells
                    .values()
                    .filter(|shell| matches!(shell.status(), BgStatus::Running))
                    .cloned(),
            );
        }
    }
    if running.is_empty() {
        return;
    }
    eprintln!(
        "[serve] stopping {} running background shell(s)",
        running.len()
    );
    for shell in &running {
        shell.kill();
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline
        && running
            .iter()
            .any(|shell| matches!(shell.status(), BgStatus::Running))
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// Shutdown: interrupt every turn still running, wait for the event persister queues to catch up
/// with what the turns published (so the partial reply is stored), then stamp what was running
/// `interrupted`, exactly as the next start would. Each wait is bounded.
async fn settle_live_turns(
    sessions: &std::sync::Mutex<
        std::collections::HashMap<String, std::sync::Arc<crate::api::LiveSession>>,
    >,
    storage: Option<&SharedStorage>,
) {
    let live: Vec<std::sync::Arc<crate::api::LiveSession>> =
        lock_recover(sessions, "state.sessions")
            .values()
            .cloned()
            .collect();
    let running: Vec<_> = live
        .iter()
        .filter(|session| session.live_turn_handle.is_active())
        .collect();
    if running.is_empty() {
        return;
    }
    eprintln!("[serve] interrupting {} running turn(s)", running.len());
    crate::api::SHUTDOWN_SETTLING.store(true, std::sync::atomic::Ordering::SeqCst);
    for session in &running {
        if let Some(tx) = &session.interrupt_tx {
            let _ = tx.send(true);
        }
        // Waits on the operator unwind only when their senders are dropped (as the interrupt
        // route does).
        lock_recover(&session.pending_questions, "session.pending_questions").clear();
        lock_recover(
            &session.pending_elicitations,
            "session.pending_elicitations",
        )
        .clear();
        lock_recover(&session.pending_plans, "session.pending_plans").clear();
        lock_recover(&session.pending_approvals, "session.pending_approvals").clear();
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(2500);
    while tokio::time::Instant::now() < deadline
        && running
            .iter()
            .any(|session| session.live_turn_handle.is_active())
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(2500);
    while tokio::time::Instant::now() < deadline
        && live.iter().any(|session| {
            let snapshot = session.persistence_state.snapshot();
            snapshot.last_error.is_none()
                && snapshot.last_persisted_seq < snapshot.last_published_seq
        })
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    if let Some(store) = storage {
        // The turn was cut off by this shutdown, so say so even if the engine's own unwind
        // already wrote a settled status; the daemon is going away and nothing races this write.
        let mut store = store.lock().await;
        for session in &running {
            // The reply that was streaming is kept as an interrupted reply (the next start would
            // drop it, as the interrupt itself wrote settled facts after it).
            if let Err(error) =
                crate::api::append_partial_reply_at_shutdown(&mut store, &session.id)
            {
                eprintln!(
                    "[serve] could not store the partial reply of {}: {error}",
                    session.id
                );
            }
            let _ = store.update_session_status(&session.id, "interrupted", &now_iso());
        }
    }
}

/// Writes span and observation records the once-per-second limit held back. The registry
/// writes a record only when the next one arrives a second later, so without this a span
/// recorded within a second of the last write stayed in memory until another record or the
/// daemon's shutdown (bogusyogi/coderight#539). The thread holds the registry weakly and ends
/// with it.
fn spawn_runtime_middleware_flusher(
    registry: &std::sync::Arc<
        std::sync::Mutex<rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry>,
    >,
) {
    let registry = std::sync::Arc::downgrade(registry);
    let _ = std::thread::Builder::new()
        .name("middleware-flush".to_string())
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let Some(registry) = registry.upgrade() else {
                return;
            };
            lock_recover(&registry, "state.runtime_middleware").flush();
        });
}

/// Resolve when the process is asked to stop — Ctrl-C, SIGTERM on Unix, or the
/// client-presence reaper deciding the last client has detached — so the
/// server can drain in-flight requests instead of dropping connections.
async fn shutdown_signal(
    mut client_presence_shutdown: tokio::sync::watch::Receiver<bool>,
    primary_daemon: bool,
    _ownership_lock: std::sync::Arc<
        std::sync::Mutex<Option<crate::daemon::ownership::OwnershipLock>>,
    >,
    live_sessions: std::sync::Arc<
        std::sync::Mutex<
            std::collections::HashMap<String, std::sync::Arc<crate::api::LiveSession>>,
        >,
    >,
    storage: Option<SharedStorage>,
    runtime_middleware: std::sync::Arc<
        std::sync::Mutex<rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry>,
    >,
) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    // Windows has no SIGTERM; its stop requests are console events. Without these the
    // graceful cleanup (port file, #296 read-root ACL release) never ran on console
    // close, logoff, system shutdown or Ctrl-Break.
    #[cfg(windows)]
    let terminate = async {
        use tokio::signal::windows;
        let (mut close, mut shutdown, mut logoff, mut ctrl_break) = (
            windows::ctrl_close().ok(),
            windows::ctrl_shutdown().ok(),
            windows::ctrl_logoff().ok(),
            windows::ctrl_break().ok(),
        );
        tokio::select! {
            Some(_) = async { close.as_mut()?.recv().await } => {}
            Some(_) = async { shutdown.as_mut()?.recv().await } => {}
            Some(_) = async { logoff.as_mut()?.recv().await } => {}
            Some(_) = async { ctrl_break.as_mut()?.recv().await } => {}
            else => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(any(unix, windows)))]
    let terminate = std::future::pending::<()>();

    let client_presence = async {
        if *client_presence_shutdown.borrow() {
            return;
        }
        // `changed()` only resolves on a `true` value in this daemon (the
        // reaper never sends `false`), so waiting for any change is enough.
        let _ = client_presence_shutdown.changed().await;
    };

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
        _ = client_presence => {}
    }
    eprintln!("[serve] shutdown signal received, draining in-flight requests");

    // A throttled (held-back) runtime-middleware record is lost if the daemon exits first.
    lock_recover(&runtime_middleware, "state.runtime_middleware").flush();

    // DL-011 — ordered, single-flight shutdown.
    //
    // Runs HERE, at the moment shutdown is requested, not after the drain
    // completes: the drain watchdog armed below may force-exit the process,
    // and steps queued after the drain would then never run at all.
    //
    // The coordinator (RightKit's `OrderedShutdown`) is a process-lifetime static so its
    // single-flight guarantee actually holds: a second signal racing an in-flight shutdown waits
    // for the first run and gets its report instead of re-running the phases. Each phase runs on
    // its own thread under its own deadline, so a hung phase is given up on and later phases
    // (the journal clear, the ACL release) still run; the watchdog ends the process at the grace.
    static COORDINATOR: std::sync::OnceLock<rightkit_daemon::OrderedShutdown> =
        std::sync::OnceLock::new();

    // Issue 448: user background work dies with the daemon. Shutdown phases are
    // synchronous, so this async wait runs just before them (bounded by its own
    // 3 s deadline, ahead of the coordinator's watchdog).
    stop_background_shells(&live_sessions).await;
    settle_live_turns(&live_sessions, storage.as_ref()).await;

    let report = COORDINATOR
        .get_or_init(|| shutdown_phases(primary_daemon))
        .run();
    for phase in &report.phases {
        // Name a slow phase in the daemon log, so a shutdown that outlives its caller's wait
        // says where the time went (issue 504: an idle daemon took over 12 s once).
        if phase.elapsed >= crate::daemon::shutdown::SLOW_SHUTDOWN_STEP {
            eprintln!(
                "[serve] shutdown step '{}' took {} ms",
                phase.name,
                phase.elapsed.as_millis()
            );
        }
        match &phase.outcome {
            rightkit_daemon::PhaseOutcome::Completed => {}
            rightkit_daemon::PhaseOutcome::Failed(error) => {
                eprintln!("[serve] shutdown step '{}' failed: {error}", phase.name)
            }
            rightkit_daemon::PhaseOutcome::TimedOut => eprintln!(
                "[serve] shutdown step '{}' timed out after {} ms",
                phase.name,
                phase.elapsed.as_millis()
            ),
            rightkit_daemon::PhaseOutcome::Panicked => {
                eprintln!("[serve] shutdown step '{}' panicked", phase.name)
            }
        }
    }

    // Arm the drain watchdog HERE — once shutdown is actually requested.
    //
    // `with_graceful_shutdown` waits for in-flight requests to finish, and an
    // SSE stream never finishes: a subscribed UI holds one open for as long as
    // its window is open. Without a bound the process parks forever with its
    // listener already closed — alive, unreachable, and still advertising its
    // port. Every request the app makes is refused, with no recovery.
    //
    // Bounding the SERVER future instead of the drain is the obvious-looking
    // mistake and a much worse bug: `timeout(D, serve.with_graceful_shutdown())`
    // starts counting at startup, so the daemon exits D seconds after booting,
    // every time, whether or not anyone asked it to stop. That shipped for one
    // build and killed the engine ten seconds into every launch.
    tokio::spawn(async move {
        // Say so early when the drain is not immediate: an idle daemon drains in well under a
        // second, so a drain still running after 3 s is waiting on an open connection (issue 504).
        let early = std::time::Duration::from_secs(3);
        tokio::time::sleep(early).await;
        eprintln!(
            "[serve] still draining {}s after shutdown was requested (waiting for open connections to close)",
            early.as_secs()
        );
        tokio::time::sleep(SHUTDOWN_DRAIN_TIMEOUT - early).await;
        eprintln!(
            "[serve] drain exceeded {}s (long-lived streams still open); forcing process termination (owner lease held)",
            SHUTDOWN_DRAIN_TIMEOUT.as_secs()
        );
        // Same ownership rule as the normal exit path: an auxiliary daemon
        // removes only its own record.
        remove_daemon_port_file();
        crate::cli_log::exit_after_tee(1);
    });
}

#[cfg(test)]
mod event_retention_projection_tests {
    use super::*;

    fn session_with_compaction(
        store: &mut rightkit_agent_engine_storage::Storage,
        session_id: &str,
    ) {
        // Two pre-compaction user turns, then a SessionCompacted marker.
        store
            .append_event(
                session_id,
                "userMessageSubmitted",
                &format!(
                    r#"{{"sessionId":"{session_id}","seq":0,"createdAt":"t","text":"hello","attachments":[]}}"#
                ),
            )
            .unwrap();
        store
            .append_event(
                session_id,
                "userMessageSubmitted",
                &format!(
                    r#"{{"sessionId":"{session_id}","seq":0,"createdAt":"t","text":"world","attachments":[]}}"#
                ),
            )
            .unwrap();
        store
            .append_event(
                session_id,
                "sessionCompacted",
                &format!(
                    r#"{{"sessionId":"{session_id}","seq":0,"createdAt":"t","summary":"summarized","droppedCount":2}}"#
                ),
            )
            .unwrap();
    }

    #[test]
    fn default_disabled_is_a_true_no_op_and_clears_pending_state() {
        let mut store = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        session_with_compaction(&mut store, "sess-1");
        let mut pending: PendingProjections = std::collections::HashMap::new();
        pending.insert(
            ("stale".into(), 1),
            rightkit_agent_engine_core::compaction_archive::CompactionProjectionRecord::build(
                "stale",
                0,
                0,
                &[],
                "x",
            ),
        );

        run_event_retention_pass(&store, false, &mut pending);

        assert!(
            pending.is_empty(),
            "disabled retention must clear any half-confirmed state"
        );
        let remaining = store.events_in_range("sess-1", 0, 100, usize::MAX).unwrap();
        assert_eq!(
            remaining.len(),
            3,
            "disabled retention must delete nothing at all"
        );
    }

    #[test]
    fn first_tick_never_deletes_even_when_enabled() {
        let mut store = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        session_with_compaction(&mut store, "sess-1");
        let mut pending: PendingProjections = std::collections::HashMap::new();

        run_event_retention_pass(&store, true, &mut pending);

        let remaining = store.events_in_range("sess-1", 0, 100, usize::MAX).unwrap();
        assert_eq!(
            remaining.len(),
            3,
            "the first tick must only observe and cache -- never delete -- because no \
             prior-tick projection yet confirms the range is stable"
        );
        assert!(
            pending.is_empty(),
            "fail-closed retention must not cache a deletion candidate"
        );
    }

    #[test]
    fn stable_range_never_deletes_on_the_second_tick() {
        let mut store = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        session_with_compaction(&mut store, "sess-1");
        let mut pending: PendingProjections = std::collections::HashMap::new();

        run_event_retention_pass(&store, true, &mut pending); // tick 1: observe only
        run_event_retention_pass(&store, true, &mut pending); // tick 2: still fail-closed

        let remaining = store.events_in_range("sess-1", 0, 100, usize::MAX).unwrap();
        assert_eq!(
            remaining.len(),
            3,
            "canonical rows must remain until restoration exists"
        );
        assert!(
            pending.is_empty(),
            "a completed deletion must clear the pending entry"
        );
    }

    #[test]
    fn diverged_range_refuses_deletion_and_the_rows_survive() {
        let mut store = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        session_with_compaction(&mut store, "sess-1");
        let mut pending: PendingProjections = std::collections::HashMap::new();

        run_event_retention_pass(&store, true, &mut pending); // tick 1: cache projection

        // Simulate canonical drift between ticks: a row already inside the
        // cached projection's range is mutated in place (the same failure
        // mode the check exists to catch -- a bypass that alters canonical rows
        // a projection depends on).
        store
            .conn()
            .execute(
                "UPDATE events SET payload_json = ?1 WHERE session_id = 'sess-1' AND seq = 1",
                [r#"{"sessionId":"sess-1","seq":0,"createdAt":"t","text":"a diverged message","attachments":[]}"#],
            )
            .unwrap();

        run_event_retention_pass(&store, true, &mut pending); // tick 2: fail-closed

        let remaining = store.events_in_range("sess-1", 0, 100, usize::MAX).unwrap();
        assert_eq!(
            remaining.len(),
            3,
            "a projection that fails to verify must refuse the deletion outright -- \
             every pre-compaction row, including the diverged one, must survive"
        );
    }

    /// Persist a projection record the way a projection-aware archive sink
    /// would: an append-only event row strictly after the compaction marker.
    fn persist_projection_record(
        store: &mut rightkit_agent_engine_storage::Storage,
        session_id: &str,
        record: &rightkit_agent_engine_core::compaction_archive::CompactionProjectionRecord,
    ) {
        store
            .append_event(
                session_id,
                rightkit_agent_engine_core::compaction_archive::PROJECTION_EVENT_KIND,
                &serde_json::to_string(record).unwrap(),
            )
            .unwrap();
    }

    #[test]
    fn a_persisted_projection_record_is_consumed_instead_of_an_operational_one() {
        let mut store = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        session_with_compaction(&mut store, "sess-1");
        let range_rows = store.events_in_range("sess-1", 0, 2, usize::MAX).unwrap();
        let canonical_range = crate::rehydrate::rehydrate_transcript(&range_rows);
        // Built at live-compaction time over the canonical range, with a
        // non-empty summary -- distinguishable from the operational build,
        // which always uses an empty summary.
        let persisted =
            rightkit_agent_engine_core::compaction_archive::CompactionProjectionRecord::build(
                "sess-1",
                0,
                2,
                &canonical_range,
                "live summary",
            );
        persist_projection_record(&mut store, "sess-1", &persisted);
        let mut pending: PendingProjections = std::collections::HashMap::new();

        run_event_retention_pass(&store, true, &mut pending); // fail-closed

        assert!(pending.is_empty());
        // Nothing deleted on the first tick, as always (2 pre-compaction
        // turns + the compaction marker + the persisted projection row).
        assert_eq!(
            store
                .events_in_range("sess-1", 0, 100, usize::MAX)
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn a_persisted_projection_record_still_requires_two_tick_verification_before_deletion() {
        let mut store = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        session_with_compaction(&mut store, "sess-1");
        let range_rows = store.events_in_range("sess-1", 0, 2, usize::MAX).unwrap();
        let canonical_range = crate::rehydrate::rehydrate_transcript(&range_rows);
        let persisted =
            rightkit_agent_engine_core::compaction_archive::CompactionProjectionRecord::build(
                "sess-1",
                0,
                2,
                &canonical_range,
                "live summary",
            );
        persist_projection_record(&mut store, "sess-1", &persisted);
        let mut pending: PendingProjections = std::collections::HashMap::new();

        run_event_retention_pass(&store, true, &mut pending); // fail-closed
        run_event_retention_pass(&store, true, &mut pending); // still fail-closed

        let remaining = store.events_in_range("sess-1", 0, 100, usize::MAX).unwrap();
        assert_eq!(
            remaining.len(),
            4,
            "a projection cannot authorize deletion without restore"
        );
        assert!(pending.is_empty());
    }

    #[test]
    fn a_corrupt_persisted_projection_row_falls_back_to_the_operational_build() {
        let mut store = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        session_with_compaction(&mut store, "sess-1");
        store
            .append_event(
                "sess-1",
                rightkit_agent_engine_core::compaction_archive::PROJECTION_EVENT_KIND,
                "not a projection record",
            )
            .unwrap();
        let mut pending: PendingProjections = std::collections::HashMap::new();

        run_event_retention_pass(&store, true, &mut pending); // fail-closed

        assert!(
            pending.is_empty(),
            "corrupt projection must not create a delete candidate"
        );
    }

    #[test]
    fn empty_pre_compaction_range_is_left_alone() {
        let mut store = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        // A session whose SessionCompacted marker is the very first event:
        // there is no pre-compaction range to protect or delete.
        store
            .append_event(
                "sess-1",
                "sessionCompacted",
                r#"{"sessionId":"s","seq":0,"createdAt":"t","summary":"summarized","droppedCount":0}"#,
            )
            .unwrap();
        let mut pending: PendingProjections = std::collections::HashMap::new();

        run_event_retention_pass(&store, true, &mut pending);
        run_event_retention_pass(&store, true, &mut pending);

        assert!(pending.is_empty());
        let remaining = store.events_in_range("sess-1", 0, 100, usize::MAX).unwrap();
        assert_eq!(remaining.len(), 1);
    }
}

#[cfg(all(test, unix))]
mod harden_data_dir_tests {
    use super::harden_data_dir;
    use std::os::unix::fs::PermissionsExt;

    /// The daemon's data directory accumulates sibling files (config.toml,
    /// permission-denials.json, etc.) that each wrote themselves with the
    /// default umask. The structural fix is the directory sweep — every
    /// file in `the data directory` is owner-only after boot, regardless of
    /// which writer created it.
    #[test]
    fn harden_data_dir_tightens_preexisting_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("data");
        std::fs::create_dir(&inner).unwrap();
        std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o755)).unwrap();
        for name in [
            "config.toml",
            "permission-denials.json",
            "workspace-trust.json",
        ] {
            let p = inner.join(name);
            std::fs::write(&p, "{}").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        harden_data_dir(&inner);
        assert_eq!(
            std::fs::metadata(&inner).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for name in [
            "config.toml",
            "permission-denials.json",
            "workspace-trust.json",
        ] {
            let mode = std::fs::metadata(inner.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "{name} must be owner-only");
        }
    }

    #[test]
    fn harden_data_dir_is_a_noop_on_a_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        // Must not panic; the daemon boot path tolerates a missing
        // data dir (it is created by the port-file / storage open
        // steps that follow).
        harden_data_dir(&missing);
    }
}
