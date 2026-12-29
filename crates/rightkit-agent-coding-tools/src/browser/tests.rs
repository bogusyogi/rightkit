    use super::*;
    use rightkit_agent_engine_runtime_resources::{
        ResourceGovernor, ResourceKind, ResourceLimits, ServiceScope,
    };
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use tempfile::tempdir;

    fn ctx_with_store() -> (ToolContext, BrowserStore) {
        let dir = tempdir().unwrap();
        let store: BrowserStore = Arc::new(Mutex::new(HashMap::new()));
        let ctx = ToolContext::new(
            "s1",
            dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_browser_sessions(Arc::clone(&store));
        (ctx, store)
    }

    #[test]
    fn a_page_gets_no_file_that_the_agent_may_not_read() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("dist")).unwrap();
        std::fs::write(root.join("dist/logo.png"), b"png").unwrap();
        std::fs::write(root.join(".env"), b"TOKEN=x").unwrap();
        std::fs::write(root.join("key.vault"), b"x").unwrap();
        std::fs::write(outside.path().join("notes.txt"), b"x").unwrap();
        let deny = rightkit_agent_policy::DenyGlobSet::with_additional_patterns(
            ["**/*.vault".to_string()],
            [],
        )
        .unwrap();
        let ctx = ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted)
            .with_path_deny(Some(Arc::new(deny)));

        let absolute = |name: &str| root.join(name).to_string_lossy().into_owned();
        let logo = root.join("dist/logo.png").canonicalize().unwrap();
        assert_eq!(file_for_page(&ctx, "dist/logo.png").unwrap(), logo);
        assert_eq!(
            file_for_page(&ctx, &absolute("dist/logo.png")).unwrap(),
            logo
        );

        for denied in [
            ".env".to_string(),
            "dist/../.env".to_string(),
            absolute(".env"),
            absolute("key.vault"),
        ] {
            let error = file_for_page(&ctx, &denied).unwrap_err();
            assert!(error.contains("deny-glob:read"), "{denied}: {error}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join(".env"), root.join("photo.png")).unwrap();
            let error = file_for_page(&ctx, "photo.png").unwrap_err();
            assert!(error.contains("deny-glob:read"), "{error}");
        }

        assert!(file_for_page(&ctx, "dist").is_err());
        let foreign = outside.path().join("notes.txt");
        assert!(file_for_page(&ctx, &foreign.to_string_lossy()).is_err());
    }

    #[test]
    fn browser_context_saturation_denies_before_launch_effect() {
        let limits = ResourceLimits {
            browser_processes: 2,
            browser_contexts: 1,
            ..ResourceLimits::default()
        };
        let governor = ResourceGovernor::new(limits);
        let scope = ServiceScope::Session("browser-test".to_string());
        let process = crate::process_resource_authority::reserve_with_governor(
            &governor,
            ResourceKind::BrowserProcess,
            scope.clone(),
            true,
        )
        .unwrap();
        let context = governor
            .acquire(ResourceKind::BrowserContext, scope.clone(), 1, true)
            .unwrap();
        assert_eq!(governor.usage(ResourceKind::BrowserContext, &scope), 1);

        // The second process reservation succeeds, but its context reservation
        // fails before any browser launch/effect can occur.
        let second_process = crate::process_resource_authority::reserve_with_governor(
            &governor,
            ResourceKind::BrowserProcess,
            scope.clone(),
            true,
        )
        .unwrap();
        assert!(governor
            .acquire(ResourceKind::BrowserContext, scope.clone(), 1, true)
            .is_err());
        drop(second_process);
        drop(context);
        drop(process);
        assert_eq!(governor.usage(ResourceKind::BrowserProcess, &scope), 0);
        assert_eq!(governor.usage(ResourceKind::BrowserContext, &scope), 0);
        assert_eq!(governor.usage(ResourceKind::ExternalExecution, &scope), 0);
    }

    #[test]
    fn browser_admission_charges_aggregate_once_and_releases_for_next_session() {
        let governor = ResourceGovernor::new(ResourceLimits::default());
        let scope = ServiceScope::Session("browser-test".to_string());
        {
            let process = crate::process_resource_authority::reserve_with_governor(
                &governor,
                ResourceKind::BrowserProcess,
                scope.clone(),
                true,
            )
            .unwrap();
            let context = governor
                .acquire(ResourceKind::BrowserContext, scope.clone(), 1, true)
                .unwrap();
            assert_eq!(governor.usage(ResourceKind::ExternalExecution, &scope), 1);
            assert_eq!(governor.usage(ResourceKind::BrowserProcess, &scope), 1);
            assert_eq!(governor.usage(ResourceKind::BrowserContext, &scope), 1);

            // Browser pages/actions do not acquire another context.
            let control = BrowserControlState::new("browser-test".to_string());
            assert!(control.record_action("click:#save".to_string()).is_ok());
            assert_eq!(governor.usage(ResourceKind::BrowserContext, &scope), 1);
            drop(context);
            drop(process);
        }
        assert_eq!(governor.usage(ResourceKind::ExternalExecution, &scope), 0);
        assert_eq!(governor.usage(ResourceKind::BrowserProcess, &scope), 0);
        assert_eq!(governor.usage(ResourceKind::BrowserContext, &scope), 0);

        let next_process = crate::process_resource_authority::reserve_with_governor(
            &governor,
            ResourceKind::BrowserProcess,
            scope.clone(),
            true,
        )
        .unwrap();
        let next_context = governor
            .acquire(ResourceKind::BrowserContext, scope.clone(), 1, true)
            .unwrap();
        assert_eq!(governor.usage(ResourceKind::ExternalExecution, &scope), 1);
        drop(next_context);
        drop(next_process);
    }

    #[tokio::test]
    async fn browser_tools_gate_reads_and_cleanup_before_touching_session_state() {
        let dir = tempdir().unwrap();
        let ctx = ToolContext::new(
            "s1",
            dir.path(),
            PermissionMode::AutoSafe,
            WorkspaceTrust::Trusted,
        );
        for result in [
            BrowserReadTool
                .execute(json!({"session": "missing"}), &ctx)
                .await,
            BrowserScreenshotTool
                .execute(json!({"session": "missing"}), &ctx)
                .await,
            BrowserConsoleTool
                .execute(json!({"session": "missing"}), &ctx)
                .await,
            BrowserCloseTool
                .execute(json!({"session": "missing"}), &ctx)
                .await,
        ] {
            assert!(result.is_error);
            assert!(
                result.content.contains("requires approval"),
                "browser capability must gate every browser surface: {}",
                result.content
            );
        }
    }

    #[tokio::test]
    async fn unknown_session_is_an_error_not_a_panic() {
        let (ctx, _store) = ctx_with_store();
        let result = BrowserReadTool
            .execute(json!({ "session": "bs-nope" }), &ctx)
            .await;
        assert!(result.is_error);
        assert!(result.content.contains("No open browser session"));
    }

    #[tokio::test]
    async fn a_paused_workspace_opens_no_browser() {
        let (ctx, store) = ctx_with_store();
        set_store_paused(&store, true);
        let result = BrowserOpenTool
            .execute(json!({ "url": "http://127.0.0.1:9/" }), &ctx)
            .await;
        assert!(result.is_error);
        assert!(result.content.contains("paused by the operator"));
        assert!(store.lock().await.is_empty());
        set_store_paused(&store, false);
        assert!(!store_paused(&store));
    }

    #[tokio::test]
    async fn open_refuses_cloud_metadata_endpoints() {
        let (ctx, _store) = ctx_with_store();
        let result = BrowserOpenTool
            .execute(
                json!({ "url": "http://169.254.169.254/latest/meta-data/" }),
                &ctx,
            )
            .await;
        assert!(result.is_error);
        assert!(result.content.contains("Refusing to open"));
    }

    #[test]
    fn long_text_is_truncated_with_a_marker() {
        let out = truncate("x".repeat(MAX_TEXT_BYTES + 100), MAX_TEXT_BYTES);
        assert!(out.ends_with("… [truncated]"));
    }

    #[test]
    fn browser_origins_normalize_default_ports_and_reject_non_network_urls() {
        assert_eq!(
            http_origin("https://example.com:443/path").unwrap(),
            "https://example.com"
        );
        assert_eq!(
            http_origin("http://127.0.0.1:5173/a").unwrap(),
            "http://127.0.0.1:5173"
        );
        assert!(http_origin("file:///etc/passwd").is_err());
        assert!(http_origin("data:text/plain,hello").is_err());
    }

    #[test]
    fn request_guard_covers_subresources_and_preserves_inline_schemes() {
        assert_eq!(
            browser_request_guard_url("https://cdn.example/app.js", false).unwrap(),
            Some("https://cdn.example/app.js".to_string())
        );
        assert_eq!(
            browser_request_guard_url("ws://127.0.0.1/socket", false).unwrap(),
            Some("http://127.0.0.1/socket".to_string())
        );
        assert_eq!(
            browser_request_guard_url("data:text/plain,hello", false).unwrap(),
            None
        );
        assert!(browser_request_guard_url("data:text/plain,hello", true).is_err());
        assert!(browser_request_guard_url("file:///etc/passwd", false).is_err());
    }

    #[test]
    fn document_and_subresource_urls_are_normalized_for_guard() {
        assert!(browser_request_guard_url("https://other.example/frame", true).is_ok());
        assert!(browser_request_guard_url("https://other.example/image.png", false).is_ok());
        assert_eq!(
            browser_request_guard_url("about:blank", false).unwrap(),
            None
        );
    }

    #[test]
    fn human_lease_is_exclusive_and_invalidates_queued_action_ticket() {
        let control = BrowserControlState::new("session-1".to_string());
        let queued_ticket = control.action_ticket();
        let lease = control.take_control("user-1".to_string()).unwrap();
        assert_eq!(lease.owner.as_deref(), Some("user-1"));
        assert!(lease.generation > queued_ticket);
        let reconnected = control.take_control("user-1".to_string()).unwrap();
        assert_eq!(reconnected.generation, lease.generation);
        assert!(control.ensure_agent_control(queued_ticket).is_err());
        assert!(control.ensure_agent_control(lease.generation).is_err());
        assert!(control.take_control("other-user".to_string()).is_err());
        assert!(control.release_control("other-user").is_err());
        let released = control.release_control("user-1").unwrap();
        assert_eq!(released.owner, None);
        assert!(control.ensure_agent_control(released.generation).is_ok());
    }

    #[test]
    fn operator_pause_blocks_agent_actions_without_touching_the_lease() {
        let control = BrowserControlState::new("session-1".to_string());
        let ticket = control.action_ticket();
        control.set_operator_paused(true);
        assert!(control.operator_paused());
        let error = control.ensure_agent_control(ticket).unwrap_err();
        assert!(error.contains("paused by the operator"));
        // Pausing must never remove the human escape hatch.
        assert!(control.take_control("workspace-user".to_string()).is_ok());
        assert!(control.release_control("workspace-user").is_ok());
        control.set_operator_paused(false);
        assert!(control
            .ensure_agent_control(control.action_ticket())
            .is_ok());
    }

    #[test]
    fn watchdog_normalizes_only_epoch_ref_components() {
        assert_eq!(
            normalize_browser_ref("br:bs-1:tab:main:e12:s3"),
            "br:bs-1:tab:main:s3"
        );
        assert_eq!(
            normalize_browser_ref("br:east:tab:main:e12:s3"),
            "br:east:tab:main:s3"
        );
        assert_eq!(
            action_signature(&json!({
                "action": "click",
                "ref": "br:bs-1:tab:main:e12:s3"
            })),
            action_signature(&json!({
                "action": "click",
                "ref": "br:bs-1:tab:main:e13:s3"
            }))
        );
        assert_ne!(
            action_signature(&json!({
                "action": "click",
                "ref": "br:bs-1:tab:main:e12:s3"
            })),
            action_signature(&json!({
                "action": "click",
                "ref": "br:bs-1:tab:main:e13:s4"
            }))
        );
    }

    #[test]
    fn watchdog_detects_sliding_cycles_without_prefix_false_positive() {
        let cycle = VecDeque::from([
            "a".to_string(),
            "b".to_string(),
            "a".to_string(),
            "b".to_string(),
        ]);
        assert_eq!(repeated_action_cycle_depth(&cycle), 4);

        let prefixed = VecDeque::from([
            "other".to_string(),
            "a".to_string(),
            "b".to_string(),
            "a".to_string(),
            "b".to_string(),
            "a".to_string(),
        ]);
        assert_eq!(repeated_action_cycle_depth(&prefixed), 5);

        let broken = VecDeque::from([
            "a".to_string(),
            "b".to_string(),
            "a".to_string(),
            "c".to_string(),
        ]);
        assert_eq!(repeated_action_cycle_depth(&broken), 0);

        let bounded = VecDeque::from(vec!["a".to_string(); ACTION_LOOP_WINDOW]);
        assert_eq!(repeated_action_cycle_depth(&bounded), ACTION_LOOP_WINDOW);

        let control = BrowserControlState::new("session-1".to_string());
        for index in 0..(ACTION_LOOP_WINDOW + 3) {
            control.record_action(format!("unique-{index}")).unwrap();
        }
        let state = control
            .action_loop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(state.recent.len(), ACTION_LOOP_WINDOW);
        assert_eq!(state.recent.front().map(String::as_str), Some("unique-3"));
    }

    #[test]
    fn watchdog_escalates_at_five_eight_and_twelve_actions() {
        let control = BrowserControlState::new("session-1".to_string());
        for _ in 0..4 {
            assert!(control
                .record_action("same-action".to_string())
                .unwrap()
                .is_none());
        }
        assert!(control
            .record_action("same-action".to_string())
            .unwrap()
            .is_some_and(|notice| notice.contains("tier 5")));
        for _ in 0..2 {
            assert!(control
                .record_action("same-action".to_string())
                .unwrap()
                .is_some());
        }
        assert!(control
            .record_action("same-action".to_string())
            .unwrap()
            .is_some_and(|notice| notice.contains("tier 8")));
        for _ in 0..3 {
            assert!(control
                .record_action("same-action".to_string())
                .unwrap()
                .is_some());
        }
        assert!(control.record_action("same-action".to_string()).is_err());
    }

    #[test]
    fn repeated_identical_actions_trip_loop_watchdog_and_handoff_resets_it() {
        let control = BrowserControlState::new("session-1".to_string());
        for _ in 0..11 {
            control.record_action("same-action".to_string()).unwrap();
        }
        assert!(control.record_action("same-action".to_string()).is_err());
        control.take_control("user-1".to_string()).unwrap();
        control.release_control("user-1").unwrap();
        assert!(control.record_action("same-action".to_string()).is_ok());
    }

    #[test]
    fn alternating_actions_trip_rolling_watchdog_at_hard_stop() {
        let control = BrowserControlState::new("session-1".to_string());
        for index in 0..4 {
            let action = if index % 2 == 0 { "click:a" } else { "click:b" };
            assert!(control.record_action(action.to_string()).unwrap().is_none());
        }
        assert!(control
            .record_action("click:a".to_string())
            .unwrap()
            .is_some_and(|notice| notice.contains("tier 5")));
        for action in ["click:b", "click:a"] {
            assert!(control.record_action(action.to_string()).unwrap().is_some());
        }
        assert!(control
            .record_action("click:b".to_string())
            .unwrap()
            .is_some_and(|notice| notice.contains("tier 8")));
        for action in ["click:a", "click:b", "click:a"] {
            assert!(control.record_action(action.to_string()).unwrap().is_some());
        }
        assert!(control.record_action("click:b".to_string()).is_err());
    }

    #[test]
    fn stagnant_observation_fingerprints_escalate_through_same_tiers() {
        let control = BrowserControlState::new("session-1".to_string());
        for _ in 0..5 {
            control.record_observation_fingerprint("stable".to_string());
        }
        assert!(control
            .record_action("first".to_string())
            .unwrap()
            .is_none());

        control.record_observation_fingerprint("stable".to_string());
        assert!(control
            .record_action("second".to_string())
            .unwrap()
            .is_some_and(|notice| notice.contains("tier 5")));
        for _ in 0..3 {
            control.record_observation_fingerprint("stable".to_string());
        }
        assert!(control
            .record_action("third".to_string())
            .unwrap()
            .is_some_and(|notice| notice.contains("tier 8")));
        for _ in 0..4 {
            control.record_observation_fingerprint("stable".to_string());
        }
        assert!(control.record_action("fourth".to_string()).is_err());
    }

    #[tokio::test]
    async fn navigation_guard_rejects_overlong_urls_before_parse_or_dns() {
        let url = format!(
            "https://example.test/{}",
            "x".repeat(MAX_NAVIGATION_URL_BYTES)
        );
        assert!(browser_navigation_reject_reason(
            "open",
            &url,
            &BrowserNavigationTrustV1::default(),
        )
        .await
        .is_some());
    }

    /// The guard `navigate_locked` runs ahead of `goto`. Literal targets take
    /// net_guard's no-DNS fast path, so this proves the refusal happens before
    /// any Chrome request exists without needing a socket or a live process.
    #[tokio::test]
    async fn navigation_guard_refuses_private_literals_before_any_request() {
        let trust = BrowserNavigationTrustV1::default();
        for url in [
            "http://192.168.1.10/",
            "http://10.0.0.5/app",
            "http://172.16.0.9:8080/",
            "http://100.64.0.1/",
            "http://[fd00::5]/",
        ] {
            let reason = browser_navigation_reject_reason("navigate to", url, &trust)
                .await
                .unwrap_or_else(|| panic!("{url} must be refused before navigation"));
            assert!(
                reason.contains("Refusing to navigate to") && reason.contains(url),
                "a refused navigation must name its target: {reason}"
            );
            assert!(
                reason.contains("private/reserved"),
                "reason must state the range, not fail generically: {reason}"
            );
        }
    }

    /// The capability exists so the agent can look at its own dev server, so
    /// loopback has to survive the same guard that refuses the private LAN.
    #[tokio::test]
    async fn navigation_guard_still_allows_loopback_dev_servers() {
        let trust = BrowserNavigationTrustV1::default();
        for url in ["http://127.0.0.1:5173/", "http://[::1]:5173/"] {
            let verdict = browser_navigation_reject_reason("open", url, &trust).await;
            assert!(verdict.is_none(), "{url} must stay reachable: {verdict:?}");
        }
    }

    /// An operator-approved CIDR is scoped to itself: a neighbouring private
    /// address stays blocked, so one exception cannot widen into the whole LAN.
    #[tokio::test]
    async fn navigation_guard_honours_only_the_approved_trusted_cidr() {
        let trust = BrowserNavigationTrustV1 {
            trusted_domains: Vec::new(),
            trusted_cidrs: vec!["192.168.50.0/24".to_string()],
        };
        // Inside the approved /24 the target may pass; one address over, the
        // exception buys nothing.
        let url = "http://192.168.50.7/";
        let approved = browser_navigation_reject_reason("open", url, &trust).await;
        assert!(approved.is_none(), "approved CIDR refused: {approved:?}");
        let url = "http://192.168.51.7/";
        let neighbour = browser_navigation_reject_reason("open", url, &trust).await;
        assert!(
            neighbour.is_some(),
            "a private address just outside the approved CIDR must stay refused"
        );
    }

    /// Scheme filtering precedes any resolution, refusing non-network URLs
    /// without a DNS attempt.
    #[tokio::test]
    async fn navigation_guard_refuses_non_http_urls_before_resolution() {
        let trust = BrowserNavigationTrustV1::default();
        for url in ["file:///etc/passwd", "ftp://internal.example/"] {
            let verdict = browser_navigation_reject_reason("open", url, &trust).await;
            assert!(verdict.is_some(), "{url} must be refused: {verdict:?}");
        }
    }

    /// Typed text may be a password: the loop watchdog tells two texts apart without keeping either.
    #[test]
    fn action_signatures_tell_typed_texts_apart_without_exposing_them() {
        let typed = |text: &str| {
            action_signature(&json!({
                "action": "type",
                "ref": "br:session:tab:frame:1:e0",
                "text": text
            }))
        };
        assert!(!typed("login-password").contains("login-password"));
        assert_ne!(typed("login-password"), typed("other-password"));
    }

    #[test]
    fn scoped_ref_fails_closed_after_epoch_invalidation() {
        let control = BrowserControlState::new("session-1".to_string());
        control
            .observation
            .lock()
            .unwrap()
            .selectors
            .insert("br:bs-1:tab:main:1:e0".into(), "#submit".into());
        assert_eq!(
            control.resolve_ref("br:bs-1:tab:main:1:e0").unwrap(),
            "#submit"
        );
        let prior_epoch = control.observation.lock().unwrap().epoch;
        control.invalidate_actions();
        assert!(control.resolve_ref("br:bs-1:tab:main:1:e0").is_err());
        assert_eq!(
            control.observation.lock().unwrap().epoch,
            prior_epoch.saturating_add(1)
        );
    }

    #[test]
    fn snapshot_refs_filter_sparse_nodes_and_preserve_static_identity() {
        let visible = RawSemanticNode {
            role: "button".into(),
            name: "Save".into(),
            tag: "button".into(),
            selector: "#save".into(),
            frame_id: "main".into(),
            visible: true,
            disabled: false,
            sensitive: false,
            bounds: SemanticBoundsV1 {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
        };
        let hidden = RawSemanticNode {
            visible: false,
            ..visible.clone()
        };
        let sparse = RawSemanticNode {
            selector: String::new(),
            ..visible.clone()
        };
        assert!(snapshot_node_is_refable(&visible));
        assert!(snapshot_node_is_diffable(&visible));
        assert!(!snapshot_node_is_refable(&hidden));
        assert!(snapshot_node_is_diffable(&hidden));
        assert!(!snapshot_node_is_refable(&sparse));
        assert!(!snapshot_node_is_diffable(&sparse));

        let mut state = ObservationState::default();
        let first = stable_snapshot_ref(&mut state, "main", "#save");
        assert_eq!(stable_snapshot_ref(&mut state, "main", "#save"), first);
        assert_ne!(stable_snapshot_ref(&mut state, "frame-1", "#save"), first);
        assert_eq!(state.static_refs.len(), 2);

        // A filtered/scoped reread keeps node identity keyed by frame+selector;
        // it must not receive a fresh dense ref merely because another node was
        // omitted from this view.
        let filtered = stable_snapshot_ref(&mut state, "frame-1", "#save");
        assert_eq!(filtered, first + 1);
    }

    #[test]
    fn snapshot_fingerprint_rotates_for_ax_only_changes() {
        let before = [AxNodeSummaryV1 {
            role: "button".into(),
            name: "Save".into(),
            frame_id: "ax-main".into(),
        }];
        let after = [AxNodeSummaryV1 {
            role: "button".into(),
            name: "Save as".into(),
            frame_id: "ax-main".into(),
        }];
        assert_ne!(
            snapshot_fingerprint(&[], &before),
            snapshot_fingerprint(&[], &after)
        );
    }

    #[test]
    fn sensitive_snapshot_names_use_fixed_width_mask_before_fingerprint() {
        assert_eq!(
            sanitized_snapshot_name("supersecret", true),
            SENSITIVE_FIELD_MASK
        );
        assert_eq!(
            sanitized_snapshot_name("Authorization: Bearer abcdefghijklmnop", false),
            "Authorization: Bearer [REDACTED]"
        );

        let fingerprint = snapshot_fingerprint(
            &[RawSemanticNode {
                role: "textbox".into(),
                name: sanitized_snapshot_name("supersecret", true),
                tag: "input".into(),
                selector: "#password".into(),
                frame_id: "dom-main".into(),
                visible: true,
                disabled: false,
                sensitive: true,
                bounds: SemanticBoundsV1 {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                },
            }],
            &[],
        );
        assert!(!fingerprint.contains("supersecret"));
    }

    #[test]
    fn fresh_snapshot_epoch_supersedes_old_ref_but_keeps_static_component() {
        let mut state = ObservationState::default();
        let first_epoch = advance_snapshot_epoch(&mut state, "document-one".into());
        let first = snapshot_node_ref("bs-1", "tab-1", "dom-main", first_epoch, 4);
        let second_epoch = advance_snapshot_epoch(&mut state, "document-two".into());
        let second = snapshot_node_ref("bs-1", "tab-1", "dom-main", second_epoch, 4);

        assert_eq!(first_epoch, 1);
        assert_eq!(second_epoch, 2);
        assert_ne!(first, second);
        assert!(first.ends_with(":e1:s4"));
        assert!(second.ends_with(":e2:s4"));
    }

    #[test]
    fn escalation_seam_reuses_stable_ref_component_across_epoch_transition() {
        let mut state = ObservationState::default();
        let static_ref = stable_snapshot_ref(&mut state, "dom-main", "#save");
        let first_epoch = advance_snapshot_epoch(&mut state, "static-observation".into());
        let second_epoch = advance_snapshot_epoch(&mut state, "chrome-observation".into());

        let first = snapshot_node_ref("bs-1", "tab-1", "dom-main", first_epoch, static_ref);
        let second = snapshot_node_ref("bs-1", "tab-1", "dom-main", second_epoch, static_ref);
        assert_ne!(first, second, "epoch transition must supersede old refs");
        assert!(first.ends_with(&format!(":s{static_ref}")));
        assert!(second.ends_with(&format!(":s{static_ref}")));
    }

    #[test]
    fn snapshot_fingerprint_length_prefixes_attacker_controlled_text() {
        let first = RawSemanticNode {
            role: "button".into(),
            name: "left\u{1e}right".into(),
            tag: "button".into(),
            selector: "#save".into(),
            frame_id: "dom-main".into(),
            visible: true,
            disabled: false,
            sensitive: false,
            bounds: SemanticBoundsV1 {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
        };
        let second = RawSemanticNode {
            name: "left".into(),
            selector: "#save\u{1e}right".into(),
            ..first.clone()
        };
        assert_ne!(
            snapshot_fingerprint(&[first], &[]),
            snapshot_fingerprint(&[second], &[])
        );
    }

    #[test]
    fn static_refs_are_bounded_with_lru_pruning() {
        let mut state = ObservationState::default();
        for index in 0..(MAX_STATIC_REFS + 1) {
            stable_snapshot_ref(&mut state, "dom-main", &format!("#node-{index}"));
        }
        assert_eq!(state.static_refs.len(), MAX_STATIC_REFS);
        assert!(!state.static_refs.contains_key("dom-main:#node-0"));
        let newest_selector = format!("#node-{}", MAX_STATIC_REFS);
        let newest = stable_snapshot_ref(&mut state, "dom-main", &newest_selector);
        assert_eq!(
            stable_snapshot_ref(&mut state, "dom-main", &newest_selector),
            newest
        );
    }

    #[test]
    fn snapshot_text_masks_secrets_before_fingerprint_or_output() {
        let leaked = "Authorization: Bearer abcdefghijklmnop.qrstuvwxyz0123";
        let masked = mask_snapshot_text(leaked);
        assert!(masked.contains(crate::output_compaction::SECRET_MASK));
        assert!(!masked.contains("abcdefghijklmnop"));
        assert_eq!(mask_snapshot_text("Save document"), "Save document");
    }

    #[test]
    fn semantic_diff_reports_added_removed_and_changed_nodes() {
        let previous = BTreeMap::from([
            (
                "#old".into(),
                ("button".into(), "Old".into(), "main".into(), true, false),
            ),
            (
                "#same".into(),
                ("link".into(), "Before".into(), "main".into(), true, false),
            ),
        ]);
        let current = BTreeMap::from([
            (
                "#new".into(),
                ("button".into(), "New".into(), "main".into(), true, false),
            ),
            (
                "#same".into(),
                ("link".into(), "After".into(), "main".into(), true, false),
            ),
        ]);
        let diff = observation_diff(&previous, &current);
        assert_eq!(diff.added, ["#new"]);
        assert_eq!(diff.removed, ["#old"]);
        assert_eq!(diff.changed, ["#same"]);
    }

    #[test]
    fn semantic_diff_merges_frames_and_propagates_hidden_changes() {
        let previous = BTreeMap::from([
            (
                snapshot_dom_key("main", "#save"),
                ("button".into(), "Save".into(), "main".into(), true, false),
            ),
            (
                snapshot_dom_key("frame-1", "#save"),
                (
                    "button".into(),
                    "Save".into(),
                    "frame-1".into(),
                    true,
                    false,
                ),
            ),
        ]);
        let current = BTreeMap::from([
            (
                snapshot_dom_key("main", "#save"),
                ("button".into(), "Save".into(), "main".into(), false, false),
            ),
            (
                snapshot_dom_key("frame-1", "#save"),
                (
                    "button".into(),
                    "Save".into(),
                    "frame-1".into(),
                    true,
                    false,
                ),
            ),
        ]);
        let diff = observation_diff(&previous, &current);
        assert!(diff.added.is_empty());
        assert!(diff.removed.is_empty());
        assert_eq!(diff.changed, [snapshot_dom_key("main", "#save")]);
    }

    #[test]
    fn frame_merge_keeps_same_selector_distinct_and_hidden_state_diffable() {
        let previous = BTreeMap::from([
            (
                snapshot_dom_key("main", "#save"),
                ("button".into(), "Save".into(), "main".into(), true, false),
            ),
            (
                snapshot_dom_key("frame-1", "#save"),
                (
                    "button".into(),
                    "Save".into(),
                    "frame-1".into(),
                    true,
                    false,
                ),
            ),
        ]);
        let current = BTreeMap::from([
            (
                snapshot_dom_key("main", "#save"),
                ("button".into(), "Save".into(), "main".into(), true, false),
            ),
            (
                snapshot_dom_key("frame-1", "#save"),
                (
                    "button".into(),
                    "Save".into(),
                    "frame-1".into(),
                    false,
                    false,
                ),
            ),
        ]);

        let diff = observation_diff(&previous, &current);
        assert_eq!(diff.changed, [snapshot_dom_key("frame-1", "#save")]);
        assert!(diff.added.is_empty());
        assert!(diff.removed.is_empty());
    }

    #[test]
    fn download_names_are_single_component_non_hidden_and_collision_neutral() {
        assert_eq!(
            sanitize_download_name("report (final).pdf").unwrap(),
            "report__final_.pdf"
        );
        for bad in ["../secret", "dir/file", ".cookies", ""] {
            assert!(sanitize_download_name(bad).is_err(), "{bad:?} must fail");
        }
    }
