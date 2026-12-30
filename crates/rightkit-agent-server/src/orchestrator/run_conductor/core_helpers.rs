use super::*;

/// The permission mode pre-gate commands run under, or why they must not run.
/// Never `Bypass`; never in a workspace the user has not trusted (orchestration
/// rule 38, D32).
pub(super) fn pre_gate_permission_mode(
    trust: rightkit_agent_policy::WorkspaceTrust,
) -> Result<rightkit_agent_policy::PermissionMode, &'static str> {
    match trust {
        rightkit_agent_policy::WorkspaceTrust::Trusted => {
            Ok(rightkit_agent_policy::PermissionMode::AutoSafe)
        }
        _ => Err("the workspace is not trusted, so its configured pre-gate commands do not run"),
    }
}

/// What a conductor run plans and executes against: the agent roster and its router, the
/// budget limits, and the matched team preset, if any.
pub(super) struct ConductorPlan<'a> {
    pub(super) registry: &'a AgentRegistry,
    pub(super) router: &'a AgentRouter,
    pub(super) budget_cfg: &'a rightkit_agent_config::BudgetConfig,
    pub(super) team_preset: Option<&'a TeamExecutionPreset>,
}

/// The goal a conductor run executes, with the remembered context that is appended to it.
pub(super) struct ConductorGoal<'a> {
    pub(super) goal: &'a str,
    pub(super) memory_ctx: Option<&'a str>,
}

impl DaemonState {
    pub(super) fn publish_conductor_dry_run(
        &self,
        session_id: &str,
        conduit: &rightkit_agent_engine_core::Conduit,
        graph: &TaskGraph,
        plan: &ConductorPlan<'_>,
        projected: f64,
    ) -> RunOutcome {
        let ConductorPlan {
            registry,
            router,
            team_preset,
            ..
        } = *plan;
        let mut lines = vec![format!(
            "Dry run — would execute {} task(s) (projected ${projected:.4}):",
            graph.len()
        )];
        if let Some(preset) = team_preset {
            lines.push(format!(
                "Team preset: {}{}",
                preset.team_name,
                preset.describe_constraints()
            ));
        }
        for t in graph.tasks() {
            let agent = router
                .route(registry, t)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| format!("UNROUTABLE role '{}'", t.assigned_role));
            let deps = if t.deps.is_empty() {
                String::new()
            } else {
                format!(" (after {})", t.deps.join(", "))
            };
            lines.push(format!("• {} → {}{}", t.title, agent, deps));
        }
        let seq = conduit.next_seq();
        conduit.publish(ProtocolEvent::AssistantMessageCompleted {
            session_id: session_id.to_string(),
            seq,
            created_at: now_iso(),
            message: TranscriptMessage::Assistant {
                id: format!("assistant-{}", now_millis()),
                created_at: now_iso(),
                content: lines.join("\n"),
                reasoning_content: None,
                tool_calls: Vec::new(),
                pinned: false,
                origin: None,
            },
            phase: rightkit_agent_engine_protocol::AssistantMessagePhase::Final,
        });
        RunOutcome {
            completed: false,
            results: vec![],
            failed: vec![],
            stall_nudge: None,
        }
    }

    pub(super) fn publish_budget_exceeded(
        &self,
        session_id: &str,
        conduit: &rightkit_agent_engine_core::Conduit,
        projected: f64,
        per_goal_ceiling: f64,
    ) -> String {
        let seq = conduit.next_seq();
        conduit.publish(ProtocolEvent::BudgetExceeded {
            session_id: session_id.to_string(),
            seq,
            created_at: now_iso(),
            scope: "goal".into(),
            current_usd: projected,
            ceiling_usd: per_goal_ceiling,
            hint: "Raise the per-goal budget or narrow the goal.".into(),
        });
        format!("projected cost ${projected:.4} exceeds per-goal ceiling ${per_goal_ceiling:.4}")
    }

    pub(super) async fn run_pre_gate_or_report(
        &self,
        session_id: &str,
        session: &LiveSession,
        conduit: &rightkit_agent_engine_core::Conduit,
        workspace_config: &rightkit_agent_config::HostConfig,
    ) -> Option<RunOutcome> {
        let pre_gate_specs =
            crate::pre_gate::specs_from_config(&workspace_config.orchestration.pre_gate_checks);
        if pre_gate_specs.is_empty() {
            return None;
        }
        // Orchestration rule 38: a pre-gate command (from workspace config)
        // never runs in an untrusted workspace and never in Bypass mode.
        let pre_gate_mode = match pre_gate_permission_mode(session.workspace_trust) {
            Ok(mode) => mode,
            Err(reason) => {
                let seq = conduit.next_seq();
                conduit.publish(ProtocolEvent::AssistantMessageCompleted {
                    session_id: session_id.to_string(),
                    seq,
                    created_at: now_iso(),
                    message: TranscriptMessage::Assistant {
                        id: format!("assistant-{}", now_millis()),
                        created_at: now_iso(),
                        content: format!("Pre-gate checks skipped: {reason}."),
                        reasoning_content: None,
                        tool_calls: Vec::new(),
                        pinned: false,
                        origin: None,
                    },
                    phase: rightkit_agent_engine_protocol::AssistantMessagePhase::Interim,
                });
                return None;
            }
        };
        let ctx = rightkit_agent_coding_tools::ToolContext::new(
            session_id,
            session.workspace_root.trim(),
            pre_gate_mode,
            session.workspace_trust,
        );
        if let rightkit_agent_coding_tools::check_runner::PreGateDecision::SkipJuryFailed(reasons) =
            crate::pre_gate::run_pre_gate(conduit, session_id, &ctx, &pre_gate_specs).await
        {
            let seq = conduit.next_seq();
            conduit.publish(ProtocolEvent::AssistantMessageCompleted {
                session_id: session_id.to_string(),
                seq,
                created_at: now_iso(),
                message: TranscriptMessage::Assistant {
                    id: format!("assistant-{}", now_millis()),
                    created_at: now_iso(),
                    content: format!(
                        "Pre-gate checks failed; skipping the jury and stopping the run:\n- {}",
                        reasons.join("\n- ")
                    ),
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    pinned: false,
                    origin: None,
                },
                phase: rightkit_agent_engine_protocol::AssistantMessagePhase::Final,
            });
            return Some(RunOutcome {
                completed: false,
                results: vec![],
                failed: reasons,
                stall_nudge: None,
            });
        }
        None
    }

    pub(super) async fn execute_conductor_graph(
        &self,
        session_id: &str,
        workspace_root: &str,
        goal: ConductorGoal<'_>,
        graph: &mut TaskGraph,
        plan: &ConductorPlan<'_>,
        conduit: &Arc<rightkit_agent_engine_core::Conduit>,
    ) -> Result<RunOutcome, String> {
        let ConductorGoal { goal, memory_ctx } = goal;
        let ConductorPlan {
            registry,
            router,
            budget_cfg,
            team_preset,
        } = *plan;
        let root_mechanism = resolve_conductor_mechanism(session_id, goal).await;
        let root_session = self
            .get_session(session_id)
            .ok_or_else(|| format!("session not found: {session_id}"))?;
        publish_conductor_mechanism_receipt(&root_session, session_id, None, &root_mechanism)?;
        if !root_mechanism.needs_model() {
            return Err(format!(
                "conductor root mechanism resolution ended terminally: {}",
                root_mechanism.reason
            ));
        }
        let spawner = Arc::new(SpawnWorker {
            state: self.clone(),
            parent_session_id: session_id.to_string(),
        });
        let mechanism_worker = Arc::new(ConductorMechanismWorker {
            inner: spawner,
            state: self.clone(),
            session_id: session_id.to_string(),
            root_decision: root_mechanism,
        });
        let max_attempts = budget_cfg.max_retries_per_role + 1;
        // The limit covers a whole attempt, working or not, so it is the configured one (rule 43).
        let stall_timeout = crate::daemon_state::subagent_wall_clock_ceiling(self);
        let recovery_conduit = conduit.clone();
        let recovery_sid = session_id.to_string();
        let worker = Arc::new(
            rightkit_agent_orchestration::coding::RecoveringWorker::new(
                mechanism_worker,
                max_attempts,
                stall_timeout,
            )
            .with_hook(Arc::new(move |note| {
                publish_recovery(&recovery_conduit, &recovery_sid, &note);
            })),
        );
        let sid = session_id.to_string();
        let conduit_for_updates = conduit.clone();
        let live_goal_session = self.get_session(session_id);
        let projection_error = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
        let projection_error_for_updates = projection_error.clone();
        let exec_goal = match memory_ctx {
            Some(m) => format!("{goal}\n\n[Relevant past experience]\n{m}"),
            None => goal.to_string(),
        };
        let max_concurrent = effective_max_workers(budget_cfg.max_workers as usize, team_preset);
        let wall_clock_minutes = budget_cfg.max_wall_clock_minutes;
        let wall_clock_limit = Duration::from_secs((wall_clock_minutes as u64).max(1) * 60);
        // Key the checkpoint on the user's goal, not `exec_goal`: the Membrane
        // context appended to `exec_goal` changes after every run, which made
        // the key miss and stranded checkpoints of crashed runs forever.
        let checkpoint_run_id = conductor_checkpoint_run_id(session_id, goal);
        let checkpoint_store =
            GraphCheckpointStore::open(&self.database_path).map_err(|error| error.to_string())?;
        match tokio::time::timeout(
            wall_clock_limit,
            // Cross-worker prefix-cache sharing (R5): siblings under this one
            // conductor run inherit a shared stable-prefix cache key derived
            // from (session_id, today) so identical preludes hit cache-read
            // instead of each worker recomputing its own key.
            run_graph_resumable_with_conductor_and_handoff_archive(
                &checkpoint_run_id,
                &exec_goal,
                graph,
                registry,
                router,
                worker,
                max_concurrent,
                &checkpoint_store,
                |g| {
                    if let Err(error) = publish_taskgraph(
                        &conduit_for_updates,
                        &sid,
                        g,
                        "Progress",
                        live_goal_session.as_ref(),
                    ) {
                        *projection_error_for_updates
                            .lock()
                            .expect("projection error mutex") = Some(error);
                    }
                },
                Some(sid.clone()),
                Some(conductor_day_from_iso(&now_iso()).to_string()),
                Some(HandoffArchiveConfig::for_workspace(std::path::Path::new(
                    workspace_root,
                ))),
            ),
        )
        .await
        {
            Ok(Ok(outcome)) => {
                if let Some(error) = projection_error
                    .lock()
                    .expect("projection error mutex")
                    .take()
                {
                    return Err(error);
                }
                if outcome.completed {
                    checkpoint_store
                        .delete(&checkpoint_run_id)
                        .map_err(|error| error.to_string())?;
                }
                Ok(outcome)
            }
            Ok(Err(error)) => Err(format!("conductor checkpoint failed: {error}")),
            Err(_elapsed) => {
                let seq = conduit.next_seq();
                conduit.publish(ProtocolEvent::AssistantMessageCompleted {
                    session_id: session_id.to_string(),
                    seq,
                    created_at: now_iso(),
                    message: TranscriptMessage::Assistant {
                        id: format!("assistant-{}", now_millis()),
                        created_at: now_iso(),
                        content: format!(
                            "Conductor run exceeded the {wall_clock_minutes}-minute \
                             wall-clock limit and was stopped."
                        ),
                        reasoning_content: None,
                        tool_calls: Vec::new(),
                        pinned: false,
                        origin: None,
                    },
                    phase: rightkit_agent_engine_protocol::AssistantMessagePhase::Final,
                });
                Err(format!(
                    "conductor run exceeded wall-clock limit of {wall_clock_minutes} minutes"
                ))
            }
        }
    }

    pub(super) fn record_evolution_and_worker_artifacts(
        &self,
        session_id: &str,
        run_start: std::time::Instant,
        evolution_harness: &mut EvolutionHarness,
        outcome: &RunOutcome,
    ) {
        let total_ms = run_start.elapsed().as_millis() as u64;
        let per_task_ms = if outcome.results.is_empty() {
            total_ms
        } else {
            total_ms / outcome.results.len() as u64
        };
        for r in &outcome.results {
            evolution_harness.record_result(r, per_task_ms);
        }
        if evolution_harness.should_ratchet() {
            eprintln!(
                "[evolution] session {session_id}: ratchet threshold reached \
                 ({} failures) — proposer pipeline should be triggered",
                outcome.results.iter().filter(|r| !r.success).count()
            );
            evolution_harness.reset_ratchet();
        }
        evolution_harness.finalize();

        if let Some(session) = self.get_session(session_id) {
            for r in outcome.results.iter().filter(|r| r.success) {
                push_artifact(
                    &session,
                    ProtocolArtifact {
                        id: crate::daemon_state::next_artifact_id(),
                        path: String::new(),
                        kind: "worker_result".into(),
                        content_hash: content_hash(&r.output),
                        shippable: false,
                        trust_label: "unreviewed".to_string(),
                        producer: r.agent.clone(),
                        provenance: r.task_id.clone(),
                        verdict: None,
                        approvals: vec![],
                        meta: String::new(),
                        created_at: now_iso(),
                    },
                );
            }
        }
    }
}

pub(super) fn conductor_checkpoint_run_id(session_id: &str, goal: &str) -> String {
    let digest = rightkit_crypto::sha256(format!("{session_id}\0{goal}").as_bytes());
    format!("conductor-{}", rightkit_crypto::hex_encode(&digest))
}

#[cfg(test)]
mod checkpoint_key_tests {
    use super::conductor_checkpoint_run_id;

    #[test]
    fn checkpoint_key_is_stable_per_session_and_goal() {
        let a = conductor_checkpoint_run_id("s1", "fix the bug");
        assert_eq!(a, conductor_checkpoint_run_id("s1", "fix the bug"));
        assert_ne!(a, conductor_checkpoint_run_id("s2", "fix the bug"));
        assert_ne!(a, conductor_checkpoint_run_id("s1", "fix another bug"));
        assert!(a.starts_with("conductor-"));
    }
}
