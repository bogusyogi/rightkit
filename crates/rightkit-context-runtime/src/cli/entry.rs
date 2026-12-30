use super::*;
use crate::checkpoint::CheckpointStore;

pub(super) fn run_main_with_argv(argv: Vec<String>) -> Result<(), String> {
    let cli = match Cli::try_parse_from(&argv) {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            let rendered = error.to_string();
            if code == 0 {
                println!("{rendered}");
            } else {
                eprintln!("{rendered}");
            }
            return if code == 0 {
                Ok(())
            } else {
                Err(format!("CLI exited with status {code}"))
            };
        }
    };
    if let Cmd::Installation { command } = &cli.cmd {
        return run_installation(command, cli.db);
    }
    if let Cmd::SkillRead {
        name,
        root,
        library,
        max_chars,
        privacy_values,
    } = &cli.cmd
    {
        return run_skill_read(
            name.clone(),
            root.clone(),
            library.clone(),
            *max_chars,
            privacy_values.clone(),
        );
    }
    if let Cmd::ReviewList { .. } | Cmd::ReviewDecide { .. } | Cmd::ReviewPrepare { .. } = &cli.cmd
    {
        return run_memory_review(&cli.cmd);
    }
    if let Cmd::ImportNeutral {
        confirm_a1: false, ..
    } = &cli.cmd
    {
        return Err(
            "import-neutral does not run without --confirm-a1: C-M2 amendment A1 \
             (bringing earlier memories back) is unsigned. Nothing was read or written."
                .into(),
        );
    }
    let db = resolve_db(cli.db);
    let _owner = if command_takes_owner_lock(&cli.cmd) {
        Some(acquire_owner_lock()?)
    } else {
        None
    };
    match cli.cmd {
        Cmd::Installation { .. } => unreachable!("handled before database resolution"),

        Cmd::Checkpoint { command } => {
            let store =
                MemoryStore::try_open(MemDb::open(&db).map_err(|error| error.to_string())?)?;
            let now_ms = || crate::time::now_millis() as i64;
            match command {
                CheckpointCmd::Save { input } => {
                    let body = match input {
                        Some(input) => std::fs::read_to_string(&input).map_err(|error| {
                            format!("read checkpoint {}: {error}", input.display())
                        })?,
                        None => {
                            let body = String::from_utf8(read_request_stdin()?)
                                .map_err(|error| format!("read checkpoint stdin: {error}"))?;
                            body
                        }
                    };
                    let checkpoint: CheckpointV1 = serde_json::from_str(&body)
                        .map_err(|error| format!("parse checkpoint: {error}"))?;
                    store
                        .save_checkpoint(&checkpoint)
                        .map_err(|error| error.to_string())?;
                    println!(
                        "{}",
                        serde_json::json!({"checkpoint_id": checkpoint.checkpoint_id, "saved": true})
                    );
                }
                CheckpointCmd::Load { id, as_of_ms } => {
                    let checkpoint = store
                        .load_checkpoint(&id, as_of_ms.unwrap_or_else(now_ms))
                        .map_err(|error| error.to_string())?;
                    let root = crate::qa_env::workspace_root()
                        .map(PathBuf::from)
                        .or_else(|| std::env::current_dir().ok())
                        .unwrap_or_else(|| PathBuf::from("."));
                    println!(
                        "{}",
                        serde_json::json!({
                            "checkpoint": checkpoint,
                            "source_resolutions": crate::checkpoint::resolve_source_refs(&checkpoint, &root),
                        })
                    );
                }
                CheckpointCmd::List { scope, as_of_ms } => {
                    let checkpoints = store
                        .list_checkpoints(&scope, as_of_ms.unwrap_or_else(now_ms))
                        .map_err(|error| error.to_string())?;
                    println!(
                        "{}",
                        serde_json::to_string(&checkpoints).map_err(|error| error.to_string())?
                    );
                }
                CheckpointCmd::Done { id } => {
                    store
                        .close_checkpoint(&id)
                        .map_err(|error| error.to_string())?;
                    println!(
                        "{}",
                        serde_json::json!({"checkpoint_id": id, "closed": true})
                    );
                }
                CheckpointCmd::Promote { id, as_of_ms } => {
                    let checkpoint = store
                        .load_checkpoint(&id, as_of_ms.unwrap_or_else(now_ms))
                        .map_err(|error| error.to_string())?;
                    let receipt = crate::cortex_lifecycle::promote_checkpoint(
                        &store,
                        &checkpoint.repository_id,
                        &checkpoint.scope_id,
                        &id,
                    )
                    .map_err(|error| error.to_string())?;
                    println!("{receipt}");
                }
            }
        }
        Cmd::Hygiene { command } => match command {
            HygieneCmd::Storage => println!("{}", storage_hygiene_report(&db)?),
            HygieneCmd::Audit => println!("{}", hygiene_report(&db)?),
            HygieneCmd::Clean { plan } => {
                let report = hygiene_report(&db)?;
                if !plan {
                    return Err(
                        "hygiene clean requires --plan; no implicit mutation is allowed".into(),
                    );
                }
                let actions = report["findings"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|finding| finding["count"].as_u64().unwrap_or(0) > 0)
                        .map(|finding| serde_json::json!({
                            "code": finding["code"],
                            "targets": finding.get("targets").cloned().unwrap_or_else(|| serde_json::json!([])),
                            "action": "review_then_apply_separately"
                        }))
                        .collect::<Vec<_>>();
                println!(
                    "{}",
                    serde_json::json!({
                        "schema":"membrane.hygiene-clean-plan.v1",
                        "applied":false,
                        "reversible":true,
                        "audit":report,
                        "actions":actions
                    })
                );
            }
        },
        Cmd::Explain { id } => println!("{}", explain_memory(&db, &id)?),
        Cmd::Recall {
            query,
            k,
            scope,
            as_of_ms,
            include_expired,
            arm,
        } => {
            let store = open(&db)?;
            let caller = session_caller()?;
            let norm = scope.as_deref().map(normalize_scope);
            let chain = norm
                .as_deref()
                .map(|s| crate::scope_chain(s, &store.scopes()))
                .unwrap_or_default();
            let arm_name = match arm {
                RetrievalArmArg::LexicalOnly => "lexical-only",
                RetrievalArmArg::VectorOnly => "vector-only",
                RetrievalArmArg::Hybrid => "hybrid",
            };
            let hits = if matches!(arm, RetrievalArmArg::Hybrid) {
                store.recall_scored_at(
                    &query,
                    k,
                    &chain,
                    as_of_ms.unwrap_or_else(|| crate::time::now_millis() as i64),
                    include_expired,
                )
            } else {
                store.recall_scored_with_arm_at(
                    &query,
                    k,
                    &chain,
                    arm.into(),
                    as_of_ms.unwrap_or_else(|| crate::time::now_millis() as i64),
                    include_expired,
                )
            };
            let hits = visible_hits(&store, caller.as_ref(), hits)?;
            println!("{{\"retrieval_arm\":\"{}\"}}", arm_name);
            if hits.is_empty()
                && store.last_recall_status().as_deref() == Some("insufficient_confidence")
            {
                let health = store.health();
                println!(
                    "{}",
                    serde_json::json!({
                        "status": "insufficient_confidence",
                        "hits": [],
                        "embedderModel": health.embedder_model,
                        "embedderIssue": health.embedder_issue
                    })
                );
            }
            let (mut full, mut injected) = (0usize, 0usize);
            for (e, cos) in &hits {
                full += e.content.chars().count();
                injected += e
                    .content
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(200)
                    .count();
                println!("{:.3}  {}  {}", cos, e.scope_id, e.id);
            }
            store
                .log_recall_to(
                    crate::memdb::RecallLogSink::Production,
                    &crate::memdb::RecallLog {
                        ts: &crate::time::now_iso(),
                        scope: norm.as_deref(),
                        query_chars: query.chars().count(),
                        hit_count: hits.len(),
                        full_chars: full,
                        injected_chars: injected,
                        source: "cli",
                        query_preview: Some(&query.chars().take(120).collect::<String>()),
                        client: Some("cli"),
                        session_id: None,
                        cwd_scope: norm.as_deref(),
                        hook_event: Some("cli-recall"),
                        trace_id: None,
                        client_visibility: Some("all"),
                        ..Default::default()
                    },
                )
                .unwrap_or_default();
        }
        Cmd::Replay { input, k } => {
            let store = open(&db)?;
            let rows = if let Some(path) = input {
                let file = std::fs::File::open(&path)
                    .map_err(|error| format!("open replay input {}: {error}", path.display()))?;
                replay_queries(&store, file, k)?
            } else {
                replay_queries(&store, std::io::Cursor::new(read_request_stdin()?), k)?
            };
            for row in rows {
                println!(
                    "{}",
                    serde_json::to_string(&row)
                        .map_err(|error| format!("serialize replay result: {error}"))?
                );
            }
        }
        Cmd::Curate { today, acknowledge } => {
            let today = today.unwrap_or_else(|| crate::time::now_iso().chars().take(10).collect());
            let store = open(&db)?;
            let (protected, _) = crate::background_review::protected_memory_ids(store.db())?;
            let guard =
                crate::background_review::CurateGuard::for_database(Path::new(&db), protected);
            if acknowledge {
                let cleared = guard
                    .ledger
                    .acknowledge(crate::background_review::CURATE_ROUTE)?;
                println!(
                    "{}",
                    serde_json::json!({
                        "route": crate::background_review::CURATE_ROUTE,
                        "acknowledged": cleared,
                    })
                );
                return Ok(());
            }
            let (status, refusals) = store.dream_now_guarded(&today, &guard)?;
            let dry_run = refusals.iter().any(|refusal| {
                matches!(
                    refusal,
                    crate::background_review::ReviewGuardRefusal::DryRunOnly { .. }
                )
            });
            let review_proposals = if dry_run {
                Vec::new()
            } else {
                propose_protected_changes(&store, &refusals)?
            };
            println!(
                "{}",
                serde_json::json!({
                    "agent_id": status.agent_id,
                    "status": status.status,
                    "model": status.model,
                    "shell_allowed": status.shell_allowed,
                    "read_count": status.read_count,
                    "consolidated_count": status.consolidated_count,
                    "pruned_count": status.pruned_count,
                    "quarantined_count": status.quarantined_count,
                    "duplicate_quarantined_count": status.duplicate_quarantined_count,
                    "guards": refusals
                        .iter()
                        .map(|refusal| refusal.code())
                        .collect::<Vec<_>>(),
                    "protected_withheld": refusals
                        .iter()
                        .filter_map(|refusal| match refusal {
                            crate::background_review::ReviewGuardRefusal::ProtectedTarget {
                                memory_id, ..
                            } => Some(memory_id.clone()),
                            _ => None,
                        })
                        .collect::<Vec<_>>(),
                    "review_proposals": review_proposals,
                })
            );
        }
        Cmd::QuarantineList => {
            let store = open(&db)?;
            println!("{}", serde_json::json!({ "ids": store.quarantined_ids() }));
        }
        Cmd::QuarantineRestore { id } => {
            let store = open(&db)?;
            let restored = store.restore_quarantined(&id)?;
            println!("{}", serde_json::json!({ "id": id, "restored": restored }));
        }
        Cmd::Get { id } => {
            let store = open(&db)?;
            if let Some(caller) = session_caller()? {
                let hidden = {
                    let conn = store.db().lock();
                    visible_ids(&conn, Some(&caller), vec![id.clone()])?.is_empty()
                };
                if hidden {
                    return Err(format!("memory {id} was not found"));
                }
            }
            let context = cli_event_context();
            match store.get_full_observed(&id, &context) {
                Ok((content, access_count)) => {
                    eprintln!("[use recorded] access_count={access_count}");
                    print!("{content}");
                }
                Err(error) => {
                    let (status, reason, quantity) = get_failure_shape(&error);
                    record_cli_external(
                        &store,
                        &context,
                        "read",
                        ExternalOutcome {
                            stage: crate::store::ExternalLifecycleStage::Provider,
                            status,
                            reason_code: reason,
                        },
                        ExternalRecord {
                            memory_id: Some(&id),
                            scope_id: None,
                            artifact_family: "memory",
                            producer: "cli",
                        },
                        quantity,
                    )?;
                    return Err(error);
                }
            }
        }
        Cmd::Feedback {
            trace,
            candidate,
            sha,
            outcome,
            source,
            verdict_ref,
            scope,
        } => {
            let store = open(&db)?;
            let rec = crate::feedback::FeedbackRecord {
                trace_id: trace,
                candidate_id: candidate,
                content_sha256: sha,
                outcome: crate::feedback::parse_outcome(&outcome)?,
                source: crate::feedback::parse_source(&source),
                verdict_ref,
                scope_id: scope,
            };
            store.record_feedback(&rec)?;
            println!("{{\"ok\":true,\"verified\":{}}}", rec.verified());
        }
        Cmd::CloseUnknown {
            observed_since,
            observed_through,
            max_deliveries,
        } => {
            let store = open(&db)?;
            let closed = store.close_unresolved_deliveries(
                &observed_since,
                &observed_through,
                max_deliveries,
            )?;
            println!("{{\"ok\":true,\"closed\":{closed}}}");
        }
        Cmd::LearningRegister { input } => {
            let request: crate::store::LearningExperimentV1 =
                serde_json::from_slice(&std::fs::read(input).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            let store = open(&db)?;
            let request_sha256 = store.register_learning_experiment(&request)?;
            println!(
                "{}",
                serde_json::json!({"schemaVersion":1,"experimentId":request.experiment_id,"requestSha256":request_sha256,"status":"registered"})
            );
        }
        Cmd::LearningQualify { experiment } => {
            let store = open(&db)?;
            println!(
                "{}",
                serde_json::to_string(&store.qualify_learning_experiment(&experiment)?)
                    .map_err(|e| e.to_string())?
            );
        }
        Cmd::LearningReceipt { experiment } => {
            let store = open(&db)?;
            println!(
                "{}",
                serde_json::to_string(&store.learning_promotion_receipt(&experiment)?)
                    .map_err(|e| e.to_string())?
            );
        }
        Cmd::SkillRead { .. } => unreachable!("handled before database resolution"),
        Cmd::ReviewList { .. } | Cmd::ReviewDecide { .. } | Cmd::ReviewPrepare { .. } => {
            unreachable!("handled before database resolution")
        }
        Cmd::IngestSkills { root, library } => {
            let store = open(&db)?;
            let root_given = root.as_deref().is_some_and(|r| !r.trim().is_empty());
            if let Some(library_root) = skill_library_source(root_given, library) {
                let report = store.ingest_skill_library(&library_root)?;
                println!(
                    "{}",
                    serde_json::json!({
                        "source": "library",
                        "library_version": report.library_version,
                        "manifest_sha256": report.manifest_sha256,
                        "skills_ingested": report.ingested,
                        "skills_skipped": report.refused.len(),
                        "skills_pruned": report.pruned,
                        "skills_refused": report.refused,
                    })
                );
            } else {
                let ws = skill_workspace_root(root);
                let (ingested, skipped, pruned) = store.ingest_skills(&ws);
                println!(
                    "{{\"skills_ingested\":{ingested},\"skills_skipped\":{skipped},\"skills_pruned\":{pruned}}}"
                );
            }
        }
        Cmd::Put(args) => {
            let PutArgs {
                name,
                scope,
                tier,
                file,
                artifact_family,
                producer,
                record_type,
                authority,
                influence_class,
                session,
                trace,
                effective_from_ms,
                effective_until_ms,
                expires_at_ms,
                review_after_ms,
                priority_class,
                confidence,
                confidence_basis,
                supersedes,
            } = *args;
            let context = put_event_context(session.as_deref(), trace.as_deref());
            let memory_id = format!("{}/{}", crate::scope::normalize_scope(&scope), name);
            let content = match file {
                Some(p) => match std::fs::read_to_string(&p) {
                    Ok(content) => content,
                    Err(error) => {
                        let store = open(&db)?;
                        record_cli_external(
                            &store,
                            &context,
                            "write",
                            ExternalOutcome {
                                stage: crate::store::ExternalLifecycleStage::Validation,
                                status: "unavailable",
                                reason_code: "input_unavailable",
                            },
                            ExternalRecord {
                                memory_id: Some(&memory_id),
                                scope_id: Some(&scope),
                                artifact_family: "memory",
                                producer: "cli",
                            },
                            1,
                        )?;
                        return Err(error.to_string());
                    }
                },
                None => {
                    let mut s = String::new();
                    if let Err(error) =
                        String::from_utf8(read_request_stdin()?).map(|value| s = value)
                    {
                        let store = open(&db)?;
                        record_cli_external(
                            &store,
                            &context,
                            "write",
                            ExternalOutcome {
                                stage: crate::store::ExternalLifecycleStage::Validation,
                                status: "unavailable",
                                reason_code: "input_unavailable",
                            },
                            ExternalRecord {
                                memory_id: Some(&memory_id),
                                scope_id: Some(&scope),
                                artifact_family: "memory",
                                producer: "cli",
                            },
                            1,
                        )?;
                        return Err(error.to_string());
                    }
                    s
                }
            };
            if content.trim().is_empty() {
                let store = open(&db)?;
                record_cli_external(
                    &store,
                    &context,
                    "write",
                    ExternalOutcome {
                        stage: crate::store::ExternalLifecycleStage::Validation,
                        status: "failed",
                        reason_code: "empty_content",
                    },
                    ExternalRecord {
                        memory_id: Some(&memory_id),
                        scope_id: Some(&scope),
                        artifact_family: "memory",
                        producer: "cli",
                    },
                    1,
                )?;
                return Err("refusing to put empty content".into());
            }
            if let Some(influence_class) = trust_scan_content(&content) {
                quarantine_untrusted_put(&db, &memory_id, &scope, &content, influence_class);
                let store = open(&db)?;
                record_cli_external(
                    &store,
                    &context,
                    "write",
                    ExternalOutcome {
                        stage: crate::store::ExternalLifecycleStage::Validation,
                        status: "failed",
                        reason_code: influence_class,
                    },
                    ExternalRecord {
                        memory_id: Some(&memory_id),
                        scope_id: Some(&scope),
                        artifact_family: &artifact_family,
                        producer: &producer,
                    },
                    1,
                )?;
                return Err(format!("memory content quarantined: {influence_class}"));
            }
            crate::scope::validate_write_scope(&scope)?;
            if !matches!(authority.as_str(), "A0" | "A1" | "A2" | "A3" | "A4" | "A5") {
                return Err("authority must be A0..=A5".into());
            }
            if influence_class.trim().is_empty() {
                return Err("influence_class must be non-empty".into());
            }
            let tier = match tier.as_str() {
                "working" => rightkit_memory_core::MemoryTier::Working,
                "episodic" => rightkit_memory_core::MemoryTier::Episodic,
                _ => rightkit_memory_core::MemoryTier::Semantic,
            };
            let store = open(&db)?;
            let lifecycle = crate::store::MemoryLifecycleInputV1 {
                effective_from_ms,
                effective_until_ms,
                expires_at_ms,
                review_after_ms,
                priority_class,
                confidence,
                confidence_basis,
                supersedes,
                authority: Some(authority),
                influence_class: Some(influence_class),
            };
            let id = match store.try_put_attributed_lifecycle_observed(
                crate::store::PutRecord {
                    name: &name,
                    content: content.trim(),
                    scope: &scope,
                    tier,
                },
                &artifact_family,
                &producer,
                &record_type,
                &context,
                &lifecycle,
            ) {
                Ok(id) => id,
                Err(error) => {
                    let (stage, status, reason) = store_failure_stage(&error);
                    record_cli_external(
                        &store,
                        &context,
                        "write",
                        ExternalOutcome {
                            stage,
                            status,
                            reason_code: reason,
                        },
                        ExternalRecord {
                            memory_id: Some(&memory_id),
                            scope_id: Some(&scope),
                            artifact_family: if reason == "invalid_attribution" {
                                "memory"
                            } else {
                                &artifact_family
                            },
                            producer: if reason == "invalid_attribution"
                                || producer.trim().is_empty()
                            {
                                "cli"
                            } else {
                                &producer
                            },
                        },
                        1,
                    )?;
                    return Err(error);
                }
            };
            if id == memory_id {
                println!("{}", serde_json::json!({ "put": id }));
            } else {
                println!("{}", crate::store::joined_answer(&id));
            }
        }
        Cmd::ProfileGrant { specialist, areas } => {
            let answer = grant_profile_areas(&open(&db)?, &specialist, areas)?;
            println!("{answer}");
        }
        Cmd::ProfileRevoke { specialist } => {
            let answer = revoke_profile_areas(&open(&db)?, &specialist)?;
            println!("{answer}");
        }
        Cmd::ProfileAccess { specialist } => {
            let answer = profile_access(&open(&db)?, &specialist)?;
            println!("{answer}");
        }
        Cmd::Delete { id } => {
            let context = cli_event_context();
            let store = open(&db)?;
            let removed = match store.try_delete_observed(&id, &context) {
                Ok(true) => true,
                Ok(false) => {
                    record_cli_external(
                        &store,
                        &context,
                        "delete",
                        ExternalOutcome {
                            stage: crate::store::ExternalLifecycleStage::Commit,
                            status: "empty",
                            reason_code: "target_not_found",
                        },
                        ExternalRecord {
                            memory_id: Some(&id),
                            scope_id: None,
                            artifact_family: "memory",
                            producer: "cli",
                        },
                        0,
                    )?;
                    false
                }
                Err(error) => {
                    record_cli_external(
                        &store,
                        &context,
                        "delete",
                        ExternalOutcome {
                            stage: crate::store::ExternalLifecycleStage::Commit,
                            status: "failed",
                            reason_code: "commit_failed",
                        },
                        ExternalRecord {
                            memory_id: Some(&id),
                            scope_id: None,
                            artifact_family: "memory",
                            producer: "cli",
                        },
                        1,
                    )?;
                    return Err(error);
                }
            };
            println!("{{\"deleted\":{removed}}}");
        }
        Cmd::List { scope, limit } => {
            let store = open(&db)?;
            let context = cli_event_context();
            let caller = session_caller()?;
            let stored = scope
                .as_deref()
                .map(|scope| caller_scope(caller.as_ref(), scope));
            let page = match store.try_list_bounded(stored.as_deref(), caller.as_ref(), limit) {
                Ok(page) => page,
                Err(error) => {
                    record_cli_external(
                        &store,
                        &context,
                        "read",
                        ExternalOutcome {
                            stage: crate::store::ExternalLifecycleStage::Provider,
                            status: "failed",
                            reason_code: "provider_failed",
                        },
                        ExternalRecord {
                            memory_id: None,
                            scope_id: scope.as_deref(),
                            artifact_family: "memory",
                            producer: "cli",
                        },
                        1,
                    )?;
                    return Err(error);
                }
            };
            let rows = page.items;
            record_cli_external(
                &store,
                &context,
                "read",
                ExternalOutcome {
                    stage: crate::store::ExternalLifecycleStage::Provider,
                    status: if rows.is_empty() { "empty" } else { "success" },
                    reason_code: if rows.is_empty() {
                        "no_results"
                    } else {
                        "results_returned"
                    },
                },
                ExternalRecord {
                    memory_id: None,
                    scope_id: scope.as_deref(),
                    artifact_family: "memory",
                    producer: "cli",
                },
                rows.len(),
            )?;
            for (id, tier, chars, access, inject) in rows {
                println!("{access:>4} {inject:>4} {chars:>7} {tier:<9} {id}");
            }
            eprintln!(
                "{}",
                serde_json::to_string(&page.completeness).map_err(|error| error.to_string())?
            );
        }
        Cmd::ReviewDue { scope, limit } => {
            let store = open(&db)?;
            let page = store.lifecycle_reviews_due(
                scope.as_deref(),
                crate::time::now_millis() as i64,
                limit,
            )?;
            println!(
                "{}",
                serde_json::to_string(&page.items).map_err(|error| error.to_string())?
            );
            eprintln!(
                "{}",
                serde_json::to_string(&page.completeness).map_err(|error| error.to_string())?
            );
        }
        Cmd::DrainBackgroundProposals {
            repository,
            path,
            limit,
        } => {
            let store = open(&db)?;
            let receipt = crate::cortex_lifecycle::drain_background_proposals(
                &store,
                &repository,
                &path,
                limit,
            )
            .map_err(|error| error.to_string())?;
            println!("{receipt}");
        }
        Cmd::Graph {
            anonymous,
            neighbors,
            min_cosine,
        } => {
            let store = open(&db)?;
            println!(
                "{}",
                store.relationship_graph_json(neighbors, min_cosine, anonymous)
            );
        }
        Cmd::Reindex => {
            let store = open(&db)?;
            if store.health().embedder_model.starts_with("hash-") {
                return Err(format!(
                    "reindex needs a semantic model; {}",
                    crate::resident_model::status().readiness.line()
                ));
            }
            let (n, skipped) = store.reindex()?;
            let (edges, resolvable) = store.backfill_links();
            let (skills_in, skills_skip, skills_pruned) = match skill_library_source(false, None) {
                Some(library_root) => {
                    let report = store.ingest_skill_library(&library_root)?;
                    (report.ingested, report.refused.len(), report.pruned)
                }
                None => store.ingest_skills(&skill_workspace_root(None)),
            };
            println!(
                "{{\"reindexed\":{n},\"skipped\":{skipped},\"link_edges\":{edges},\"resolvable_links\":{resolvable},\"skills_ingested\":{skills_in},\"skills_skipped\":{skills_skip},\"skills_pruned\":{skills_pruned}}}"
            );
        }
        Cmd::Erase { id } => {
            let store = open(&db)?;
            let erased = store.hard_erase(&id)?;
            println!("{}", serde_json::json!({"erased": erased, "id": id}));
        }
        Cmd::Backup { output } => {
            let store = open(&db)?;
            let backup = store.backup_cortex()?;
            let bytes = serde_json::to_vec_pretty(&backup).map_err(|error| error.to_string())?;
            std::fs::write(&output, bytes).map_err(|error| error.to_string())?;
            println!(
                "{}",
                serde_json::json!({"backed_up": backup.memories.len() + backup.quarantined.len(), "output": output})
            );
        }
        Cmd::Restore { input } => {
            let store = open(&db)?;
            let raw = std::fs::read_to_string(&input).map_err(|error| error.to_string())?;
            let backup: crate::store::CortexBackupV1 =
                serde_json::from_str(&raw).map_err(|error| error.to_string())?;
            let restored = store.restore_cortex(&backup)?;
            println!(
                "{}",
                serde_json::json!({"restored": restored, "input": input})
            );
        }
        Cmd::ExportMd { dir } => {
            let store = open(&db)?;
            let n = store.export_md(std::path::Path::new(&dir));
            println!("{{\"exported\":{n},\"dir\":{dir:?}}}");
        }
        Cmd::Export { dir } => {
            let store = open(&db)?;
            let n = store.export_md(&dir);
            println!("{}", serde_json::json!({"exported":n,"dir":dir}));
        }
        Cmd::VaultExport {
            output,
            format,
            include_content,
        } => {
            let store = open(&db)?;
            let n = store.export_vault_review(&output, &format, include_content)?;
            println!(
                "{}",
                serde_json::json!({"schemaVersion":1,"exported":n,"output":output,"format":format,"contentIncluded":include_content})
            );
        }
        Cmd::Import { dir } => {
            let store = open(&db)?;
            let n = import_markdown_tree(&store, &dir)?;
            println!(
                "{}",
                serde_json::json!({"imported":n.stored,"joined":n.joined,"inQuarantine":n.in_quarantine,"dir":dir})
            );
        }
        Cmd::ExportNeutral { scope, output } => {
            use rightkit_memory_store::neutral::{export_neutral, NeutralSource, NEUTRAL_FORMAT};
            let db_path = Path::new(&db);
            if !db_path.exists() {
                return Err(format!("export-neutral: no store at {}", db_path.display()));
            }
            let source = NeutralSource {
                file: Some(db.clone()),
                ..NeutralSource::default()
            };
            let conn = rightkit_memory_store::db::open_store_read_only(
                db_path,
                std::time::Duration::from_millis(250),
            )
            .map_err(|error| format!("export-neutral: open {}: {error}", db_path.display()))?;
            let mut buffer = Vec::new();
            let all = export_neutral(&conn, &mut buffer, &source)
                .map_err(|error| format!("export-neutral: {error}"))?;
            drop(conn);
            let scope = scope.as_deref().map(|raw| scope_slug(raw.trim()));
            let (bytes, count) = match &scope {
                Some(scope) => neutral_lines_in_scope(&buffer, scope),
                None => (buffer, all),
            };
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)
                .map_err(|error| format!("export-neutral: create {}: {error}", output.display()))?;
            file.write_all(&bytes)
                .and_then(|()| file.flush())
                .map_err(|error| {
                    format!(
                        "export-neutral: write {}: {error} (a partial file may remain; it is not removed)",
                        output.display()
                    )
                })?;
            println!(
                "{}",
                serde_json::json!({"exported": count, "output": output, "format": NEUTRAL_FORMAT, "scope": scope})
            );
        }
        Cmd::ImportNeutral { input, dry_run, .. } => {
            use rightkit_memory_store::neutral::{import_neutral, NeutralOutcome};
            let db_path = Path::new(&db);
            let probe = rightkit_memory_store::db::open_store_read_only(
                db_path,
                std::time::Duration::from_millis(250),
            )
            .map_err(|error| {
                format!(
                    "import-neutral: open {} read-only: {error}",
                    db_path.display()
                )
            })?;
            let version: i64 = probe
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .map_err(|error| format!("import-neutral: read schema version: {error}"))?;
            drop(probe);
            if version > rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION {
                return Err(format!(
                    "import-neutral: {}. Nothing was changed.",
                    rightkit_memory_store::StoreNewerError {
                        found: version,
                        supported: rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION,
                    }
                ));
            }
            let bytes = std::fs::read(&input)
                .map_err(|error| format!("import-neutral: read {}: {error}", input.display()))?;
            let secret = lines_with_secret_material(&bytes);
            if !secret.is_empty() {
                let secret: Vec<String> = secret.iter().map(usize::to_string).collect();
                return Err(format!(
                    "memory_secret_refused: import-neutral line(s) {} carry secret material in their \
                     content, name or keywords. Remove them and run again. Nothing was changed.",
                    secret.join(", ")
                ));
            }
            let refused = lines_with_reserved_producer(&bytes);
            if !refused.is_empty() {
                let refused: Vec<String> = refused.iter().map(usize::to_string).collect();
                return Err(format!(
                    "import-neutral: line(s) {} name a producer in the reserved `push:` namespace; \
                     an import can carry only `push:outside`, never `push:owner`. Remove them and \
                     run again. Nothing was changed.",
                    refused.join(", ")
                ));
            }
            let mut reader = std::io::Cursor::new(bytes);
            let outcomes = if dry_run {
                let copy = dry_run_copy(db_path)?;
                let memdb = MemDb::open(copy.path().join(db_path.file_name().unwrap_or_default()))
                    .map_err(|error| format!("import-neutral --dry-run: open the copy: {error}"))?;
                let mut conn = memdb.lock();
                import_neutral(&mut conn, &mut reader).map_err(|error| error.to_string())?
            } else {
                let memdb = MemDb::open(&db).map_err(|error| error.to_string())?;
                let mut conn = memdb.lock();
                let outcomes =
                    import_neutral(&mut conn, &mut reader).map_err(|error| error.to_string())?;
                rightkit_memory_store::memdb::stamp_named_scopes_on(&conn)
                    .map_err(|error| format!("import-neutral: stamp scopes: {error}"))?;
                outcomes
            };
            let (mut inserted, mut present, mut rejected) = (0usize, 0usize, 0usize);
            for line in &outcomes {
                let (state, code, detail) = match &line.outcome {
                    NeutralOutcome::Inserted => {
                        inserted += 1;
                        ("inserted", None, None)
                    }
                    NeutralOutcome::AlreadyPresent => {
                        present += 1;
                        ("already_present", None, None)
                    }
                    NeutralOutcome::Rejected(rejection) => {
                        rejected += 1;
                        (
                            "rejected",
                            Some(rejection.code),
                            Some(rejection.detail.as_str()),
                        )
                    }
                };
                println!(
                    "{}",
                    serde_json::json!({
                        "line": line.line,
                        "id": line.id,
                        "outcome": state,
                        "code": code,
                        "detail": detail,
                        "notes": line.notes,
                        "dry_run": dry_run,
                    })
                );
            }
            let next = if inserted > 0 && !dry_run {
                "run reindex to embed the imported rows"
            } else {
                ""
            };
            println!(
                "{}",
                serde_json::json!({
                    "summary": {"inserted": inserted, "already_present": present, "rejected": rejected},
                    "input": input,
                    "dry_run": dry_run,
                    "next": next,
                })
            );
        }
    }
    Ok(())
}

pub(super) fn command_takes_owner_lock(command: &Cmd) -> bool {
    !matches!(
        command,
        Cmd::List { .. }
            | Cmd::Explain { .. }
            | Cmd::Recall { .. }
            | Cmd::Replay { .. }
            | Cmd::Graph { .. }
            | Cmd::ReviewDue { .. }
            | Cmd::QuarantineList
            | Cmd::Hygiene { .. }
            | Cmd::LearningReceipt { .. }
            | Cmd::Export { .. }
            | Cmd::ExportMd { .. }
            | Cmd::ExportNeutral { .. }
            | Cmd::VaultExport { .. }
            | Cmd::Backup { .. }
            | Cmd::ProfileGrant { .. }
            | Cmd::ProfileRevoke { .. }
            | Cmd::ProfileAccess { .. }
    )
}

pub fn run_cli() {
    let result = std::thread::Builder::new()
        .name("membrane-cli".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(run_main)
        .map_err(|error| format!("start Membrane CLI: {error}"))
        .and_then(|thread| {
            thread
                .join()
                .map_err(|_| "Membrane CLI panicked".to_string())
        })
        .and_then(|result| result);
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

/// MBR-102 entrypoint: run the CLI with an explicit argv. The Membrane binary forwards the
/// canonical `cli` subcommand tail here.
pub fn run_cli_from(argv: &[&str]) -> Result<(), String> {
    let argv: Vec<String> = argv.iter().map(|arg| arg.to_string()).collect();
    std::thread::Builder::new()
        .name("membrane-cli".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || run_main_with_argv(argv))
        .map_err(|error| format!("start membrane CLI: {error}"))?
        .join()
        .map_err(|_| "membrane CLI panicked".to_string())
        .and_then(|result| result)
}

/// Run Cortex's durable-memory CLI projection after rejecting every other
/// Membrane axis at its entry boundary.
pub fn run_cortex_durable_cli_from(argv: &[&str]) -> Result<(), String> {
    let mut index = 1;
    let command = loop {
        let Some(argument) = argv.get(index).copied() else {
            break None;
        };
        if argument == "--db" {
            index += 2;
            continue;
        }
        if argument.starts_with("--db=") {
            index += 1;
            continue;
        }
        break Some(argument);
    };
    let Some(command) = command else {
        return Err("durable-memory command required".into());
    };
    if !CORTEX_DURABLE_COMMANDS.contains(&command) {
        return Err(format!(
            "unsupported command `{command}`; use membrane for Pull, Push, Ledger, Blueprint, Adapt, & service orchestration"
        ));
    }
    run_cli_from(argv)
}

pub(super) fn secret_value_looks_credible(value: &str) -> bool {
    let value = value.trim().trim_matches(['`', '\'', '"', ',', ';']);
    if value.is_empty()
        || value.starts_with(['<', '[', '{'])
        || [
            "option<",
            "vec<",
            "result<",
            "hashmap<",
            "btreemap<",
            "hashset<",
            "arc<",
            "box<",
            "cow<",
        ]
        .iter()
        .any(|type_prefix| value.starts_with(type_prefix))
        || [
            "placeholder",
            "redacted",
            "example",
            "your_api_key",
            "string",
            "secret",
            "token",
            "value",
        ]
        .contains(&value)
    {
        return false;
    }
    let compact = value
        .chars()
        .take_while(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
        .collect::<String>();
    compact.len() >= 6
        && compact
            .chars()
            .any(|character| character.is_ascii_alphabetic())
        && (compact.chars().any(|character| character.is_ascii_digit())
            || compact.starts_with("sk-")
            || compact.starts_with("ghp_"))
}
