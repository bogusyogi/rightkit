//! Pill visibility & hover scheduling, and the provider key frame.

mod pill {
    use crate::pill::{pill_hover_hitbox_contains, pill_should_be_visible};

    #[test]
    fn fullscreen_suppresses_only_the_resting_pill() {
        assert!(pill_should_be_visible(true, false, false));
        assert!(pill_should_be_visible(false, true, false));
        assert!(pill_should_be_visible(true, true, true));
        assert!(pill_should_be_visible(true, false, true));
        assert!(!pill_should_be_visible(false, true, true));
        assert!(!pill_should_be_visible(false, false, false));
    }

    #[test]
    fn pill_hover_hitbox_rejects_popup_area_above_capsule() {
        // Prompt window: tall WebView, with the actual pill capsule down near
        // the bottom. A cursor over the prompt must not expand the pill.
        assert!(!pill_hover_hitbox_contains(
            118.0, 92.0, 52.0, 10.0, 140.0, 30.0
        ));
        assert!(pill_hover_hitbox_contains(
            118.0, 92.0, 52.0, 10.0, 140.0, 96.0
        ));
    }

    #[test]
    fn pill_hover_hitbox_uses_exact_rendered_bounds() {
        assert!(pill_hover_hitbox_contains(
            20.0, 40.0, 52.0, 10.0, 20.0, 40.0
        ));
        assert!(!pill_hover_hitbox_contains(
            20.0, 40.0, 52.0, 10.0, 19.99, 40.0
        ));
        assert!(!pill_hover_hitbox_contains(
            20.0, 40.0, 52.0, 10.0, 72.01, 50.0
        ));
    }
}

mod pill_hover {
    use crate::pill::{HoverEdgeTracker, HoverMsg, HoverPacer, HoverSignal};

    #[test]
    fn idle_cursor_outside_the_pill_produces_no_signal() {
        let mut tracker = HoverEdgeTracker::default();
        for _ in 0..1000 {
            assert_eq!(tracker.observe(false, false, false), HoverSignal::Ignore);
        }
        // Even while the pill is expanded, a cursor outside the window is silent.
        for _ in 0..10 {
            assert_eq!(tracker.observe(false, false, true), HoverSignal::Ignore);
        }
    }

    #[test]
    fn entering_and_leaving_the_hitbox_are_transitions() {
        let mut tracker = HoverEdgeTracker::default();
        assert_eq!(tracker.observe(true, false, false), HoverSignal::Transition);
        assert_eq!(tracker.observe(true, true, false), HoverSignal::Transition);
        assert_eq!(tracker.observe(true, true, true), HoverSignal::Move);
        assert_eq!(tracker.observe(true, true, true), HoverSignal::Move);
        assert_eq!(tracker.observe(true, false, true), HoverSignal::Transition);
        assert_eq!(tracker.observe(false, false, true), HoverSignal::Transition);
        assert_eq!(tracker.observe(false, false, true), HoverSignal::Ignore);
    }

    #[test]
    fn window_headroom_is_silent_unless_the_pill_is_expanded() {
        let mut tracker = HoverEdgeTracker::default();
        assert_eq!(tracker.observe(true, false, false), HoverSignal::Transition);
        // Transparent headroom around a collapsed pill: no per-move work.
        assert_eq!(tracker.observe(true, false, false), HoverSignal::Ignore);
        // Once expanded, the renderer wants positions across the window.
        assert_eq!(tracker.observe(true, false, true), HoverSignal::Move);
    }

    #[test]
    fn reset_forgets_previous_regions() {
        let mut tracker = HoverEdgeTracker::default();
        tracker.observe(true, true, true);
        tracker.reset();
        assert_eq!(tracker.observe(true, true, true), HoverSignal::Transition);
    }

    #[test]
    fn transition_runs_immediately_even_inside_the_gap() {
        let mut pacer = HoverPacer::new(40);
        assert!(pacer.on_msg(HoverMsg::Transition, 100));
        assert!(pacer.on_msg(HoverMsg::Transition, 101));
        assert_eq!(pacer.next_deadline_ms(), None);
    }

    #[test]
    fn first_move_runs_and_moves_inside_the_gap_collapse_to_one_trailing_pass() {
        let mut pacer = HoverPacer::new(40);
        assert!(pacer.on_msg(HoverMsg::Move, 1000));
        // A burst of 1 kHz mouse samples inside the gap.
        for t in 1001..1030 {
            assert!(!pacer.on_msg(HoverMsg::Move, t));
        }
        // One trailing pass at last + gap, never earlier, never rescheduled later.
        assert_eq!(pacer.next_deadline_ms(), Some(1040));
        assert!(!pacer.on_timer(1039));
        assert!(pacer.on_timer(1040));
        assert_eq!(pacer.next_deadline_ms(), None);
        // After the trailing pass the pacer is idle again: the owner blocks.
        assert!(!pacer.on_timer(5000));
    }

    #[test]
    fn move_after_the_gap_runs_immediately() {
        let mut pacer = HoverPacer::new(40);
        assert!(pacer.on_msg(HoverMsg::Move, 0));
        assert!(pacer.on_msg(HoverMsg::Move, 40));
        assert_eq!(pacer.next_deadline_ms(), None);
    }

    #[test]
    fn settle_schedules_exactly_one_follow_up_and_keeps_the_earliest_deadline() {
        let mut pacer = HoverPacer::new(40);
        assert!(!pacer.on_msg(HoverMsg::Settle, 500));
        assert_eq!(pacer.next_deadline_ms(), Some(540));
        // A later settle never pushes an earlier deadline back.
        assert!(!pacer.on_msg(HoverMsg::Settle, 520));
        assert_eq!(pacer.next_deadline_ms(), Some(540));
        assert!(pacer.on_timer(540));
        assert_eq!(pacer.next_deadline_ms(), None);
    }

    #[test]
    fn leave_debounce_chain_ends_after_it_settles() {
        // Mirrors the main-thread pass: it asks for a Settle while HoverGate is
        // still hovering with the cursor outside, and stops asking once it leaves.
        let mut pacer = HoverPacer::new(40);
        let mut now = 0;
        assert!(pacer.on_msg(HoverMsg::Transition, now)); // pass 1
        let mut passes = 1;
        for _ in 0..2 {
            // HOVER_LEAVE_TICKS(3) - 1 further unsettled passes.
            pacer.on_msg(HoverMsg::Settle, now);
            now = pacer.next_deadline_ms().expect("settle armed");
            assert!(pacer.on_timer(now));
            passes += 1;
        }
        assert_eq!(passes, 3);
        assert_eq!(pacer.next_deadline_ms(), None, "chain must end, not recur");
    }

    #[test]
    fn a_transition_cancels_a_pending_trailing_pass() {
        let mut pacer = HoverPacer::new(40);
        assert!(pacer.on_msg(HoverMsg::Move, 0));
        assert!(!pacer.on_msg(HoverMsg::Move, 10));
        assert_eq!(pacer.next_deadline_ms(), Some(40));
        assert!(pacer.on_msg(HoverMsg::Transition, 20));
        assert_eq!(pacer.next_deadline_ms(), None);
    }
}

mod provider_keys {
    use crate::engine::provider_handoff::{
        decode_snapshot_frame, encode_snapshot_frame, GROQ, NVIDIA, OPENROUTER,
    };
    use crate::engine::{
        validate_engine_frame, wipe_string, EngineFrame, EnginePayload, EngineSchemaName,
        SecretString,
    };
    use rightkit_credentials::handoff::Snapshot;
    use rightkit_credentials::Secret;

    const GROQ_KEY: &str = "test-groq-key";
    const NVIDIA_KEY: &str = "test-nvidia-key";
    const OPENROUTER_KEY: &str = "test-openrouter-key";

    fn keys_frame() -> EngineFrame {
        let mut snapshot = Snapshot::new();
        snapshot
            .insert_present(GROQ, Secret::from_string(GROQ_KEY))
            .unwrap();
        snapshot
            .insert_present(NVIDIA, Secret::from_string(NVIDIA_KEY))
            .unwrap();
        snapshot
            .insert_present(OPENROUTER, Secret::from_string(OPENROUTER_KEY))
            .unwrap();
        EngineFrame::base(
            EngineSchemaName::SetProviderKeys,
            "set_provider_keys:1",
            None,
            "trace",
            Some(EnginePayload::SetProviderKeys {
                frame: encode_snapshot_frame(1, snapshot).unwrap(),
            }),
            None,
        )
    }

    #[test]
    fn secret_string_debug_never_contains_the_key() {
        let secret = SecretString::new(GROQ_KEY.into());
        assert_eq!(format!("{secret:?}"), "<redacted>");
        assert_eq!(format!("{secret:#?}"), "<redacted>");
    }

    #[test]
    fn frame_and_payload_debug_never_contain_any_key() {
        let frame = keys_frame();
        for rendered in [
            format!("{frame:?}"),
            format!("{frame:#?}"),
            format!("{:?}", frame.payload),
        ] {
            for key in [GROQ_KEY, NVIDIA_KEY, OPENROUTER_KEY] {
                assert!(!rendered.contains(key), "Debug leaked {key}");
            }
            assert!(rendered.contains("<redacted>"));
        }
    }

    #[test]
    fn wire_round_trip_carries_the_owner_frame_and_validates() {
        let wire = serde_json::to_value(keys_frame()).unwrap();
        assert_eq!(wire["schema_name"], "set_provider_keys");
        // The keys travel only inside the owner's frame: no key name is a payload field.
        assert!(wire["payload"].get("groq").is_none());
        let parsed = validate_engine_frame(&wire).expect("valid frame");
        match parsed.payload {
            Some(EnginePayload::SetProviderKeys { frame }) => {
                let delivery = decode_snapshot_frame(&frame).expect("owner frame decodes");
                assert_eq!(delivery.id, 1);
                let mut current = rightkit_credentials::handoff::SecretBundle::new();
                assert!(delivery.snapshot.replace_into(&mut current).is_empty());
                assert_eq!(current.get(GROQ).unwrap().expose_str().unwrap(), GROQ_KEY);
                assert_eq!(
                    current.get(NVIDIA).unwrap().expose_str().unwrap(),
                    NVIDIA_KEY
                );
                assert_eq!(
                    current.get(OPENROUTER).unwrap().expose_str().unwrap(),
                    OPENROUTER_KEY
                );
            }
            other => panic!("unexpected payload {other:?}"),
        }
    }

    #[test]
    fn a_payload_without_the_owner_frame_is_rejected() {
        let mut wire = serde_json::to_value(keys_frame()).unwrap();
        wire["payload"] = serde_json::json!({"kind": "set_provider_keys"});
        assert!(validate_engine_frame(&wire).is_err());
    }

    #[test]
    fn validation_errors_for_this_frame_do_not_echo_the_body() {
        // Wrong schema_name for the payload: rejected with a static message.
        let mut wire = serde_json::to_value(keys_frame()).unwrap();
        wire["schema_name"] = serde_json::json!("replace_vocabulary");
        let err = validate_engine_frame(&wire).expect_err("mismatch must be rejected");
        // A type error inside the frame field is also discarded to a static error.
        let carrier = wire_carrier();
        let mut bad = serde_json::to_value(keys_frame()).unwrap();
        bad["payload"]["frame"] = serde_json::json!([carrier.clone()]);
        let err2 = validate_engine_frame(&bad).expect_err("bad type must be rejected");
        for rendered in [
            err.to_string(),
            format!("{err:?}"),
            err2.to_string(),
            format!("{err2:?}"),
        ] {
            assert!(!rendered.contains(&carrier), "error leaked the frame");
            for key in [GROQ_KEY, NVIDIA_KEY, OPENROUTER_KEY] {
                assert!(!rendered.contains(key), "error leaked {key}");
            }
        }
    }

    fn wire_carrier() -> String {
        let wire = serde_json::to_value(keys_frame()).unwrap();
        wire["payload"]["frame"].as_str().unwrap().to_owned()
    }

    #[test]
    fn wipe_string_zeroes_the_backing_bytes() {
        let mut value = String::from("test-groq-key");
        let (ptr, len) = (value.as_ptr(), value.len());
        wipe_string(&mut value);
        assert!(value.is_empty());
        // `clear` keeps the capacity, so the allocation is still live here.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        assert!(bytes.iter().all(|byte| *byte == 0));
    }
}
