//! Tests that need only what the crate exports: build identity, events, health and services.

mod build_info {
    //! The channel decides whether a build may upgrade data, so its rules are pinned here.

    use rightkit_mail_engine::build_info::{
        decide_channel, from_raw, BuildInfo, Channel, RawBuild,
    };

    fn raw(requested: &str, overrides: &str, dirty: &str) -> BuildInfo {
        from_raw(RawBuild {
            version: "0.1.0",
            requested,
            overrides,
            commit: "0123456789abcdef0123456789abcdef01234567",
            short: "0123456",
            dirty,
            time: "2026-10-12T08:30:00Z",
            profile: "dev",
        })
    }

    #[test]
    fn channel_is_release_only_when_requested_and_without_overrides() {
        assert_eq!(decide_channel("release", false), Channel::Release);
        assert_eq!(decide_channel("release", true), Channel::Dev);
        assert_eq!(decide_channel("dev", false), Channel::Dev);
        assert_eq!(decide_channel("", false), Channel::Dev);
        assert_eq!(decide_channel("Release!", false), Channel::Dev);
    }

    #[test]
    fn fields_parse_and_render() {
        let info = raw("release", "0", "0");
        assert_eq!(info.channel, Channel::Release);
        assert_eq!(info.dirty, Some(false));
        assert!(!info.overrides);
        let line = info.log_line();
        assert!(line.starts_with("build version=0.1.0 channel=release commit=0123456789abcdef"));
        assert!(line.contains("profile=dev"));

        let dirty = raw("release", "1", "1");
        assert_eq!(dirty.channel, Channel::Dev);
        assert_eq!(dirty.dirty, Some(true));
        assert!(dirty.log_line().contains("dirty=yes"));
        assert_eq!(raw("dev", "0", "unknown").dirty, None);
    }

    #[test]
    fn serializes_for_the_ui() {
        let json = serde_json::to_value(raw("release", "0", "0")).unwrap();
        assert_eq!(json["channel"], "release");
        assert_eq!(json["commit_short"], "0123456");
        assert_eq!(json["version"], "0.1.0");
        for key in ["commit", "dirty", "build_time", "profile", "overrides"] {
            assert!(json.get(key).is_some(), "{key}");
        }
    }
}

mod events {
    use rightkit_daemon::subscription::Received;
    use rightkit_mail_engine::events::{event_hub, EventSink, RuntimeEvent};

    #[test]
    fn a_subscriber_gets_a_snapshot_then_events_in_order() {
        let hub = event_hub();
        let rx = hub.subscribe();
        let sent = [
            RuntimeEvent::ApprovalCreated {
                approval_id: "x".into(),
            },
            RuntimeEvent::LockChanged { locked: true },
        ];
        for event in sent.clone() {
            hub.emit(event);
        }
        let mut got = Vec::new();
        while let Ok(Received::Event(event)) = rx.try_recv() {
            got.push(event);
        }
        let mut expected = vec![RuntimeEvent::ThreadsInvalidated];
        expected.extend(sent);
        assert_eq!(got, expected);
    }

    #[test]
    fn a_runtime_event_serializes_with_its_kind_tag_and_fields() {
        let e = RuntimeEvent::ServiceDegraded {
            service: "sync",
            error: "rate limited".into(),
        };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"kind\":\"service_degraded\""), "{s}");
        assert!(s.contains("\"service\":\"sync\""), "{s}");
        assert!(s.contains("\"error\":\"rate limited\""), "{s}");
    }
}

mod health {
    use rightkit_mail_engine::health::{SubsystemStatus, TimingStat};

    #[test]
    fn timing_stat_records_count_and_max() {
        let mut t = TimingStat::default();
        t.record(10);
        t.record(40);
        t.record(20);
        assert_eq!(t.count, 3);
        assert_eq!(t.max_ms, 40);
        assert_eq!(t.last_ms, 20);
    }

    #[test]
    fn subsystem_status_strings_are_stable_for_frontend() {
        for (status, text) in [
            (SubsystemStatus::Running, "running"),
            (SubsystemStatus::Idle, "idle"),
            (SubsystemStatus::Unwired, "unwired"),
        ] {
            assert_eq!(serde_json::to_value(status).unwrap(), text);
        }
    }
}

mod service {
    use rightkit_mail_engine::health::ServicePhase;

    #[test]
    fn service_phase_strings_are_stable_for_frontend() {
        // The frontend parses these strings. Renaming is a breaking change.
        assert_eq!(ServicePhase::Idle.as_str(), "idle");
        assert_eq!(ServicePhase::Running.as_str(), "running");
        assert_eq!(ServicePhase::Degraded.as_str(), "degraded");
        assert_eq!(ServicePhase::Unwired.as_str(), "unwired");
    }
}

mod registry {
    use std::sync::Arc;

    use rightkit_mail_engine::health::{
        OutboxHealth, RuntimeHost, RuntimeService, ServiceHealth, SubsystemStatus, WebviewHealth,
    };

    struct Named(&'static str);

    impl RuntimeService for Named {
        fn name(&self) -> &'static str {
            self.0
        }
        fn health_snapshot(&self) -> ServiceHealth {
            ServiceHealth::stub(self.0)
        }
    }

    #[test]
    fn register_service_rejects_duplicate_and_unknown_names() {
        let mut host = RuntimeHost::new();
        host.register_service(Arc::new(Named("sync"))).unwrap();
        assert!(host.register_service(Arc::new(Named("sync"))).is_err());
        assert!(host.register_service(Arc::new(Named("made_up"))).is_err());
    }

    #[test]
    fn health_snapshot_lists_every_service_slot_as_unwired() {
        let snap = RuntimeHost::new().health_snapshot(
            RuntimeHost::db_health_unwired("n/a".into()),
            RuntimeHost::sync_health_unwired(),
            OutboxHealth {
                status: SubsystemStatus::Idle,
                reason: None,
                pending: 0,
                queued: 0,
                retryable_failed: 0,
                stuck: 0,
            },
            WebviewHealth {
                status: SubsystemStatus::Idle,
                reason: None,
                hidden: false,
                suspended: false,
                hide_show_cycles: 0,
            },
            RuntimeHost::oauth_health_unwired(),
        );
        let names: Vec<&str> = snap.services.iter().map(|s| s.name).collect();
        assert_eq!(names, ["sync", "outbox", "app_lock"]);
        assert!(snap.services.iter().all(|s| s.phase == "unwired"));
    }
}
