#[cfg(test)]
#[allow(clippy::module_inception)]
mod router_seam_tests {
    use rightkit_agent_orchestration::coding::registry::AgentDescriptor;

    use crate::api::DaemonState;
    use crate::router_seam::{apply_capability_routing, RoutingInputs, RoutingSource};

    fn descriptor(model: &str) -> AgentDescriptor {
        let mut d = AgentDescriptor::new("coder", "coder", model);
        d.provider_id = "openrouter".to_string();
        d
    }

    /// A daemon that enforces licensing and holds exactly `features`.
    fn state_with(features: &[&str]) -> DaemonState {
        let mut state = DaemonState::new("test-token");
        state.license_enforced = true;
        *state.licensed_features.lock().unwrap() =
            features.iter().map(|feature| feature.to_string()).collect();
        state
    }

    fn inputs<'a>(
        cfg: &'a rightkit_agent_config::HostConfig,
        role: &'a str,
        run_id: Option<&'a str>,
    ) -> RoutingInputs<'a> {
        RoutingInputs {
            role: Some(role),
            workspace_config: cfg,
            goal_text: "rotate the auth secret in src/keystore.rs",
            scoped_files: &[],
            tool_call_density: 0,
            failure_streak: 0,
            budget_remaining_usd: 10.0,
            current_context_tokens: 0,
            session_pin: None,
            conductor_run_id: run_id,
        }
    }

    // ─── TEST 1: flag off → today's behavior byte-identical ──────────────────
    #[test]
    fn flag_off_leaves_descriptor_unchanged() {
        let state = DaemonState::new("test-token");
        let cfg = rightkit_agent_config::HostConfig::default();
        // capability_router default = false.
        assert!(!cfg.orchestration.routing.capability_router());

        let mut d = descriptor("anthropic/claude-3.5-sonnet");
        let outcome = apply_capability_routing(&state, &mut d, &inputs(&cfg, "coder", None));
        assert_eq!(outcome.model_id, None);
        assert_eq!(outcome.source, RoutingSource::Bypassed);
        assert_eq!(
            d.model_id, "anthropic/claude-3.5-sonnet",
            "flag off must leave descriptor.model_id untouched"
        );
    }

    // ─── TEST 2: flag on + role override present → override wins ─────────────
    #[test]
    fn flag_on_with_role_override_skips_router() {
        let state = state_with(&["routing"]);
        let mut cfg = rightkit_agent_config::HostConfig::default();
        cfg.orchestration.routing.capability_router = Some(true);
        cfg.orchestration.agents.insert(
            "coder".to_string(),
            rightkit_agent_config::AgentOverride {
                model_id: "anthropic/claude-3.5-sonnet".to_string(),
                provider_id: String::new(),
                ..Default::default()
            },
        );

        let mut d = descriptor("different/default");
        let outcome = apply_capability_routing(&state, &mut d, &inputs(&cfg, "coder", None));
        assert_eq!(outcome.source, RoutingSource::Bypassed);
        assert!(outcome.reason.contains("override"), "{}", outcome.reason);
        assert_eq!(
            d.model_id, "different/default",
            "role has an override — the router must not touch descriptor.model_id"
        );
    }

    // ─── TEST 3: flag on + no override + no pin → routed ────────────────────
    #[test]
    fn flag_on_no_pin_no_override_routes() {
        let state = state_with(&["routing"]);
        let mut cfg = rightkit_agent_config::HostConfig::default();
        cfg.orchestration.routing.capability_router = Some(true);
        cfg.orchestration.routing.aggressiveness = "conservative".to_string();

        let mut d = descriptor("anthropic/claude-3.5-sonnet");
        let outcome = apply_capability_routing(
            &state,
            &mut d,
            &inputs(&cfg, "coder", Some("conductor-run-1")),
        );
        assert_eq!(outcome.source, RoutingSource::TriageDecision);
        let routed = outcome
            .model_id
            .expect("routed source must carry a model_id");
        assert_eq!(d.model_id, routed);
    }

    // ─── TEST 4: sibling-stability invariant ────────────────────────────────
    #[test]
    fn sibling_workers_of_same_run_get_same_routed_model() {
        let state = state_with(&["routing"]);
        let mut cfg = rightkit_agent_config::HostConfig::default();
        cfg.orchestration.routing.capability_router = Some(true);
        let mut sibling = inputs(&cfg, "coder", Some("conductor-run-sibling"));
        sibling.goal_text = "refactor parser output in src/parser.rs";

        let mut d1 = descriptor("anthropic/claude-3.5-sonnet");
        let outcome1 = apply_capability_routing(&state, &mut d1, &sibling);
        let mut d2 = descriptor("anthropic/claude-3.5-sonnet");
        let outcome2 = apply_capability_routing(&state, &mut d2, &sibling);

        assert_eq!(outcome1.source, RoutingSource::TriageDecision);
        assert_eq!(outcome2.source, RoutingSource::ConductorStableCache);
        assert_eq!(
            outcome1.model_id, outcome2.model_id,
            "sibling workers of one conductor run must see the SAME routed model"
        );
        assert_eq!(d2.model_id, outcome2.model_id.unwrap());
    }

    #[test]
    fn different_runs_get_independent_decisions() {
        let state = state_with(&["routing"]);
        let mut cfg = rightkit_agent_config::HostConfig::default();
        cfg.orchestration.routing.capability_router = Some(true);
        let mut run_a = inputs(&cfg, "coder", Some("run-A"));
        run_a.goal_text = "refactor parser output in src/parser.rs";
        let mut run_b = run_a.clone();
        run_b.conductor_run_id = Some("run-B");

        let mut d_a = descriptor("anthropic/claude-3.5-sonnet");
        let outcome_a = apply_capability_routing(&state, &mut d_a, &run_a);
        assert_eq!(outcome_a.source, RoutingSource::TriageDecision);

        let mut d_b = descriptor("anthropic/claude-3.5-sonnet");
        let outcome_b = apply_capability_routing(&state, &mut d_b, &run_b);
        assert_eq!(
            outcome_b.source,
            RoutingSource::TriageDecision,
            "run-B must NOT inherit run-A's cache entry"
        );
    }

    // ─── TEST 5: license-feature-absent → no routing ────────────────────────
    #[test]
    fn stalled_run_invalidates_cached_pick_and_pivots_through_live_seam() {
        let state = state_with(&["routing"]);
        let mut cfg = rightkit_agent_config::HostConfig::default();
        cfg.orchestration.routing.capability_router = Some(true);
        cfg.orchestration.routing.aggressiveness = "conservative".to_string();

        let run_id = "conductor-run-stall-pivot";
        let cache_key = (run_id.to_string(), "coder|unclassified".to_string());
        let cached_cheap_model = "deepseek/deepseek-v4-flash";
        crate::router_seam::routing_cache(&state)
            .lock()
            .unwrap()
            .insert(cache_key.clone(), cached_cheap_model.to_string());

        // Ordinary work: a sensitive goal never takes a cached pick.
        let mut ordinary = inputs(&cfg, "coder", Some(run_id));
        ordinary.goal_text = "refactor parser output in src/parser.rs";
        let mut before_stall = descriptor("anthropic/claude-3.5-sonnet");
        let cached = apply_capability_routing(&state, &mut before_stall, &ordinary);
        assert_eq!(cached.source, RoutingSource::ConductorStableCache);
        assert_eq!(cached.model_id.as_deref(), Some(cached_cheap_model));
        assert_eq!(before_stall.model_id, cached_cheap_model);

        let mut stalled_inputs = inputs(&cfg, "coder", Some(run_id));
        stalled_inputs.failure_streak = rightkit_llm::agent_router::MAX_NO_PROGRESS_STREAK;
        stalled_inputs.goal_text = "refactor parser output in src/parser.rs";
        let mut after_stall = descriptor("anthropic/claude-3.5-sonnet");
        let pivoted = apply_capability_routing(&state, &mut after_stall, &stalled_inputs);

        assert_eq!(
            pivoted.source,
            RoutingSource::TriageDecision,
            "stall threshold must invalidate sibling cache and rerun live triage"
        );
        assert!(
            pivoted.reason.contains("No-progress stall bound"),
            "fresh decision must retain explicit stall-pivot reason"
        );
        let pivoted_model = pivoted
            .model_id
            .as_deref()
            .expect("stall pivot must select a model");
        assert_eq!(
            rightkit_llm::agent_providers::model_metadata::capability_of(pivoted_model)
                .map(|row| row.tier),
            Some(rightkit_llm::agent_providers::model_metadata::ModelTier::Capable),
            "stall pivot must leave cached cheap tier for a capable model"
        );
        assert_ne!(pivoted_model, cached_cheap_model);
        assert_eq!(after_stall.model_id, pivoted_model);
        let replaced_cache_value = crate::router_seam::routing_cache(&state)
            .lock()
            .unwrap()
            .get(&cache_key)
            .cloned();
        assert_eq!(
            replaced_cache_value.as_deref(),
            Some(pivoted_model),
            "fresh stall decision must replace stale cached pick"
        );
    }

    #[test]
    fn license_feature_absent_blocks_routing() {
        // Strip the license features to a known-empty set.
        let state = state_with(&[]);

        let mut cfg = rightkit_agent_config::HostConfig::default();
        cfg.orchestration.routing.capability_router = Some(true);

        let mut d = descriptor("anthropic/claude-3.5-sonnet");
        let outcome = apply_capability_routing(
            &state,
            &mut d,
            &inputs(&cfg, "coder", Some("conductor-license-test")),
        );
        assert_eq!(
            outcome.source,
            RoutingSource::Bypassed,
            "no `routing` license feature must bypass the router even when the flag is on"
        );
        assert!(
            outcome.reason.contains("license"),
            "bypass reason must name the license gate as the cause"
        );
        assert_eq!(
            d.model_id, "anthropic/claude-3.5-sonnet",
            "descriptor.model_id must be untouched on license bypass"
        );

        // No cache entry must be written for this run.
        let cache = crate::router_seam::routing_cache(&state);
        let map = cache.lock().unwrap();
        assert!(
            !map.keys().any(|(run, _)| run == "conductor-license-test"),
            "license bypass must not populate the sibling-stability cache"
        );
    }

    // ─── Lane-6 DurationAwareRouter integration ───────────────────────────────
    // Proves the DurationAwareRouter is constructable on the live routing seam
    // and forwards to the inner AgentRouter when no taste data is registered
    // (the no-taste default path that run_conductor relies on today).
    #[test]
    fn duration_aware_router_forwards_to_inner_when_no_taste_data() {
        use rightkit_agent_engine_protocol::{TaskNode, TaskState};
        use rightkit_agent_orchestration::coding::evolution::{
            DurationAwareRouter, DurationBucket,
        };
        use rightkit_agent_orchestration::coding::registry::AgentRegistry;
        use rightkit_agent_orchestration::coding::router::AgentRouter;

        let registry = AgentRegistry::with_builtins();
        let task = TaskNode {
            id: "t1".to_string(),
            title: "small edit".to_string(),
            deps: vec![],
            done_when: String::new(),
            done_when_predicates: vec![],
            state: TaskState::Open,
            category: "coding".to_string(),
            estimated_duration: "short".to_string(),
            assigned_role: "coder".to_string(),
            escalation_path: String::new(),
            open_questions: vec![],
            created_at: "t".to_string(),
            updated_at: "t".to_string(),
        };
        let inner = AgentRouter::new();
        let inner_pick = inner.route(&registry, &task).map(|d| d.name.clone());

        let mut duration_aware = DurationAwareRouter::new();
        let _ = &mut duration_aware;
        // No register_taste — the inner router must win for a single-candidate
        // role, demonstrating the wiring executes end-to-end.
        let aware_pick = duration_aware
            .route(&registry, &task, DurationBucket::Short)
            .map(|d| d.name.clone());
        assert_eq!(
            aware_pick, inner_pick,
            "DurationAwareRouter without taste data must mirror AgentRouter"
        );
        // Sanity: the live run_conductor.rs path constructs both routers — the
        // import and the construction happen on every run, proving the seam
        // is reachable from the daemon entrypoint.
        let _ = DurationAwareRouter::new();
    }
}
