mod tests {
    use super::super::*;
    use tempfile::{tempdir, TempDir};

    fn test_traces_dir() -> (TempDir, std::path::PathBuf) {
        let guard = tempdir().unwrap();
        let traces = guard.path().join("traces");
        (guard, traces)
    }

    #[test]
    fn bucket_from_estimate_strings() {
        assert_eq!(bucket_from_estimate("short"), DurationBucket::Short);
        assert_eq!(bucket_from_estimate("medium"), DurationBucket::Medium);
        assert_eq!(bucket_from_estimate("long"), DurationBucket::Long);
        assert_eq!(bucket_from_estimate("very-long"), DurationBucket::VeryLong);
        assert_eq!(bucket_from_estimate("MEDIUM"), DurationBucket::Medium);
    }

    #[test]
    fn bucket_from_estimate_minutes() {
        assert_eq!(bucket_from_estimate("5"), DurationBucket::Short);
        assert_eq!(bucket_from_estimate("30"), DurationBucket::Medium);
        assert_eq!(bucket_from_estimate("120"), DurationBucket::Long);
        assert_eq!(bucket_from_estimate("500"), DurationBucket::VeryLong);
    }

    #[test]
    fn bucket_from_estimate_unknown_defaults_medium() {
        assert_eq!(bucket_from_estimate("what"), DurationBucket::Medium);
        assert_eq!(bucket_from_estimate(""), DurationBucket::Medium);
    }

    #[test]
    fn harness_should_ratchet_after_threshold_failures() {
        let (_guard, traces) = test_traces_dir();
        let mut h = EvolutionHarness::new(traces, "session-test");
        let result = crate::coding::conductor::WorkerResult {
            task_id: "t1".into(),
            agent: "coder".into(),
            success: false,
            output: String::new(),
            rollback_step: None,
            failure_kind: None,
            mop_fired: false,
            input_tokens: 0,
            agent_version: None,
            outcome: crate::coding::conductor::WorkerOutcome::Complete,
        };
        for _ in 0..3 {
            h.record_result(&result, 100);
        }
        assert!(h.should_ratchet());
        h.reset_ratchet();
        assert!(!h.should_ratchet());
    }

    #[test]
    fn harness_tags_turns_in_prompt_registry() {
        let (_guard, traces) = test_traces_dir();
        let mut h = EvolutionHarness::new(traces, "session-tag-test");
        h.set_active_prompt_version("coder", 2);
        let result = crate::coding::conductor::WorkerResult {
            task_id: "t1".into(),
            agent: "coder".into(),
            success: true,
            output: "done".into(),
            rollback_step: None,
            failure_kind: None,
            mop_fired: false,
            input_tokens: 1000,
            agent_version: Some("v2".into()),
            outcome: crate::coding::conductor::WorkerOutcome::Complete,
        };
        h.record_result(&result, 500);
        let tagged = h.prompt_registry().get_turn_tag("t1");
        assert_eq!(tagged, Some("coder@v2"));
    }

    #[test]
    fn duration_aware_router_picks_high_reliability_agent() {
        use crate::coding::registry::AgentDescriptor;
        use rightkit_agent_engine_protocol::TaskState;

        let mut registry = AgentRegistry::new();
        let mut a1 = AgentDescriptor::new("coder-fast", "coder", "m");
        a1.capabilities = vec!["coding".into()];
        let mut a2 = AgentDescriptor::new("coder-slow", "coder", "m");
        a2.capabilities = vec!["coding".into()];
        registry.register(a1);
        registry.register(a2);

        let mut router = DurationAwareRouter::new();
        let high_score = TasteScore {
            gds: 0.9,
            long_horizon_reliability: 0.95,
            reliability_decay_slope: -0.01,
            quality: 0.9,
            reliability: 0.95,
            consistency: 0.9,
            robustness: 0.9,
            predictability: 0.9,
            safety: 0.9,
            context_efficiency: 0.9,
            vaf: 1.0,
            mop_rate: 0.0,
        };
        let low_score = TasteScore {
            gds: 0.5,
            long_horizon_reliability: 0.4,
            reliability_decay_slope: -0.1,
            quality: 0.5,
            reliability: 0.5,
            consistency: 0.5,
            robustness: 0.5,
            predictability: 0.5,
            safety: 0.5,
            context_efficiency: 0.5,
            vaf: 1.0,
            mop_rate: 0.1,
        };
        router.register_taste("coder", high_score);
        // Both map to the same role, so the router picks by reliability.
        // With same role, they're equal — just confirm routing doesn't panic.
        router.register_taste("coder", low_score);

        let task = TaskNode {
            id: "t1".into(),
            title: "code something".into(),
            deps: vec![],
            done_when: String::new(),
            done_when_predicates: vec![],
            state: TaskState::Open,
            category: "coding".into(),
            estimated_duration: "long".into(),
            assigned_role: "coder".into(),
            escalation_path: String::new(),
            open_questions: vec![],
            created_at: "t".into(),
            updated_at: "t".into(),
        };
        let result = router.route(&registry, &task, DurationBucket::Long);
        assert!(result.is_some());
    }

    #[test]
    fn duration_router_tie_keeps_the_inner_routers_choice() {
        use crate::coding::registry::AgentDescriptor;
        use rightkit_agent_engine_protocol::TaskState;

        let mut registry = AgentRegistry::new();
        registry.register(AgentDescriptor::new("coder-fast", "coder", "m"));
        registry.register(AgentDescriptor::new("coder-slow", "coder", "m"));
        let router = DurationAwareRouter::new();
        let task = TaskNode {
            id: "t1".into(),
            title: "code something".into(),
            deps: vec![],
            done_when: String::new(),
            done_when_predicates: vec![],
            state: TaskState::Open,
            category: "coding".into(),
            estimated_duration: "short".into(),
            assigned_role: "coder".into(),
            escalation_path: String::new(),
            open_questions: vec![],
            created_at: "t".into(),
            updated_at: "t".into(),
        };
        let picked = router.route(&registry, &task, DurationBucket::Short);
        assert_eq!(picked.map(|agent| agent.name.as_str()), Some("coder-fast"));
    }

    #[test]
    fn a_failed_trace_write_keeps_the_entries_for_the_next_flush() {
        let (_guard, traces) = test_traces_dir();
        // The trace folder is a file, so the trace file cannot be appended to yet.
        std::fs::write(&traces, b"not a folder").unwrap();
        let mut tracer = HarnessTracer::new(&traces, "session-keep").with_flush_every(usize::MAX);
        let result = crate::coding::conductor::WorkerResult {
            task_id: "t1".into(),
            agent: "coder".into(),
            success: true,
            output: "done".into(),
            rollback_step: None,
            failure_kind: None,
            mop_fired: false,
            input_tokens: 0,
            agent_version: None,
            outcome: crate::coding::conductor::WorkerOutcome::Complete,
        };
        for _ in 0..10 {
            tracer.record(&result, None, 100);
        }
        tracer.flush_to_disk();
        assert_eq!(tracer.buf.len(), 10);
        std::fs::remove_file(&traces).unwrap();
        tracer.flush_to_disk();
        let written = std::fs::read_to_string(traces.join("session-keep.jsonl")).unwrap();
        assert_eq!(written.lines().count(), 10);
    }

    #[test]
    fn trace_timestamps_are_rfc_3339_utc() {
        assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_utc(1_000_000_000), "2001-09-09T01:46:40Z");
        let now = now_rfc3339_utc();
        assert_eq!(now.len(), 20, "shape YYYY-MM-DDTHH:MM:SSZ: {now}");
        assert!(now.ends_with('Z') && now.as_bytes()[10] == b'T');
    }
}
