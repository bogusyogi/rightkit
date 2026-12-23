//! The capsule model under a neutral test look: sizes, holds and curves chosen for the tests.

use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use rightkit_dictation_core::pill::PillEvent;

use super::{Effect, PillModel};
use crate::anim::{Mode, SpringParams};
use crate::bars::{BarState, BarTunings};
use crate::config::{
    self, ActionOutcome, Callbacks, CardOrder, Config, HostInputs, IntroSound, Limits,
    PayloadPolicy, PayloadSide, PlacementPolicy, StatusLabels, Timings,
};
use crate::look::{
    AuxFrame, ClipView, HintView, Metrics, Motion, Painters, Pass, PillFrame, PillScene,
};
use crate::regions::RegionId;
use crate::text::{FaceSpec, Fonts};

struct TestLook;

const FACE: FaceSpec = FaceSpec {
    bytes: &[],
    gdi_family: "Test Sans",
    gdi_weight: 400,
    typographic_family: "Test Sans",
    typographic_weight: 400,
    ascent_em: 1.0,
    descent_em: 0.25,
    gap_em: 0.0,
};

const SPRING: SpringParams = SpringParams {
    response: 0.25,
    damping: 1.0,
};

fn linear(t: f32) -> f32 {
    t.clamp(0.0, 1.0)
}

fn reveal_curve(t_sec: f32) -> f32 {
    (t_sec / 0.4).clamp(0.0, 1.0)
}

/// A bloom that peaks 45 % of the way through.
fn intro_curve(progress: f32) -> f32 {
    if progress <= 0.45 {
        progress / 0.45
    } else {
        (1.0 - progress) / 0.55
    }
}

impl Painters for TestLook {
    fn fonts(&self) -> Fonts {
        Fonts { faces: [FACE; 5] }
    }

    fn metrics(&self) -> Metrics {
        Metrics {
            pill_window_w: 400.0,
            pill_window_h: 200.0,
            pill_window_bottom_pad: 0.0,
            bottom_margin: 0.0,
            aux_spacing: 0.0,
            extent_slack: 0.0,
        }
    }

    fn motion(&self) -> Motion {
        Motion {
            capsule_spring: SPRING,
            capsule_spring_eps: 0.5,
            reduced_spring: SPRING,
            card_spring: SPRING,
            card_spring_eps: 0.5,
            card_scale_base: 1.0,
            card_scale_gain: 0.0,
            card_rows_window_ms: 200.0,
            crossfade_ms: 100.0,
            crossfade_reduced_ms: 100.0,
            fade_curve: linear,
            crossfade_curve: linear,
            controls_scale_base: 1.0,
            controls_scale_gain: 0.0,
            processing_delay_ms: 0.0,
            hover_exit_delay_ms: 100,
            hide_fade_ms: 220.0,
            hide_order_out_ms: 240,
            button_hot_ms: 150.0,
            aux_hot_ms: 150.0,
            reveal_offset: 12.0,
            reveal_ms: 400.0,
            reveal_curve,
            intro_seconds: 2.6,
            intro_curve,
            copy_check_ms: 900.0,
            copy_empty_ms: 900.0,
            copy_check_fade_in_ms: 100.0,
            copy_empty_fade_in_ms: 100.0,
            copy_fade_out_ms: 100.0,
            close_after_copy_ms: 500,
            copied_reset_ms: 500,
        }
    }

    /// Short status labels keep the resting size, so their hold is the only deadline.
    fn capsule_size(
        &self,
        mode: Mode,
        hovered: bool,
        clipboard_visible: bool,
        label: &str,
    ) -> (f32, f32) {
        match mode {
            Mode::Idle if hovered || clipboard_visible => (124.0, 44.0),
            Mode::Idle | Mode::Error => (64.0, 10.0),
            Mode::Recording => (106.0, 36.0),
            Mode::Processing => (72.0, 32.0),
            Mode::Status if label.len() > 8 => (64.0 + label.len() as f32, 10.0),
            Mode::Status => (64.0, 10.0),
        }
    }

    fn pill(&self, _: &PillScene, _: f32, _: f32, _: f32, _: Pass) -> PillFrame {
        unreachable!("the model tests draw nothing")
    }

    fn hint(&self, _: &HintView<'_>) -> AuxFrame {
        unreachable!("the model tests draw nothing")
    }

    fn clip(&self, _: &ClipView<'_>) -> AuxFrame {
        unreachable!("the model tests draw nothing")
    }
}

fn install_look() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let host = HostInputs {
            status: StatusLabels {
                done: "Done",
                saved: "Saved",
                cancelled: "Cancelled",
                error: "Error",
                cancelled_aliases: &["canceled", "cancelled"],
            },
            timings: Timings {
                status_hold_ms: 1_400,
                error_hold_ms: 5_000,
                single_clip_autodismiss_ms: 5_000,
                copy_deadline_ms: 1_000,
                host_action_deadline_ms: 1_000,
                copy_failed_hold_ms: 1_000,
                startup_timeout_ms: 1_000,
                shutdown_timeout_ms: 5_000,
                click_watch_first_ms: 100,
                pointer_poll_ms: 50,
                region_refresh_ms: 100,
            },
            placement: PlacementPolicy {
                fallback_center_x: 0.0,
                fallback_capsule_bottom: 0.0,
                card_order: CardOrder::ClipNearest,
                clip_replaces_hint: false,
            },
            limits: Limits {
                max_label_bytes: 64,
                max_hint_text_bytes: 256,
                max_clip_items: 4,
                max_clip_payload_bytes: 1_024,
                max_clip_total_bytes: 4_096,
                max_worker_threads: 2,
            },
            names: ["test pill", "test hint", "test clip"],
            thread_name: "test-pill",
            event_prefix: "test_pill",
            payloads: PayloadPolicy {
                initial: PayloadSide::Primary,
                distinct: PayloadPolicy::trimmed_differ,
            },
            intro_sound: IntroSound::Off,
            exclude_from_capture: false,
            starting_mode: Mode::Recording,
            event_sink: |_, _| {},
        };
        let callbacks = Callbacks {
            activate: |_| ActionOutcome::Done,
            activate_secondary: |_| {},
            copy_text: |_| false,
            clip_dismissed: |_| {},
            reveal_pill: || {},
            recover_error: |_| false,
            error_generation: || None,
            publish_capsule_hitbox: |_, _, _, _| {},
            publish_window_frame: |_, _, _| {},
        };
        config::install(Config::new(Arc::new(TestLook), host, callbacks))
            .expect("install the test look");
    });
}

fn model() -> (PillModel, Instant) {
    install_look();
    let t0 = Instant::now();
    (PillModel::new(t0), t0)
}

fn secs(value: f64) -> Duration {
    Duration::from_secs_f64(value)
}

fn status(label: &str) -> PillEvent {
    PillEvent::Status {
        label: label.to_string(),
    }
}

fn error(label: &str) -> PillEvent {
    PillEvent::Error {
        label: label.to_string(),
    }
}

#[test]
fn the_visual_extent_covers_a_shrinking_morph_and_tightens_when_it_settles() {
    let (mut m, t0) = model();
    m.set_visible(true, t0);
    m.apply_event(&PillEvent::Recording, t0, None);
    let settled = t0 + secs(2.0);
    m.on_timers(settled);
    assert_eq!(m.visual_extent(settled), (106.0, 36.0, 0.0));
    assert_eq!(
        m.next_deadline(),
        None,
        "nothing is scheduled once the grow has settled"
    );

    m.apply_event(&PillEvent::Idle, settled, None);
    // The target is the resting capsule, but the window shape must still cover the
    // recording-sized capsule that is shrinking.
    assert_eq!(m.target_size(), (64.0, 10.0));
    assert_eq!(m.visual_extent(settled + secs(0.01)), (106.0, 36.0, 0.0));
    assert!(
        m.next_deadline().is_some(),
        "a settle wake is armed to tighten the regions"
    );

    let later = settled + secs(2.0);
    m.on_timers(later);
    assert_eq!(m.visual_extent(later), (64.0, 10.0, 0.0));
    assert_eq!(m.next_deadline(), None);
}

#[test]
fn the_reveal_entrance_extends_the_extent_below_the_capsule_until_it_settles() {
    let (mut m, t0) = model();
    m.reveal(t0, false);
    let (_, _, extra) = m.visual_extent(t0 + secs(0.05));
    assert_eq!(extra, 12.0);
    let later = t0 + secs(1.0);
    m.on_timers(later);
    assert_eq!(m.visual_extent(later).2, 0.0);
    assert_eq!(m.next_deadline(), None);
}

#[test]
fn starting_renders_as_recording() {
    let (mut m, t0) = model();
    m.apply_event(&PillEvent::Starting, t0, None);
    assert_eq!(m.mode, Mode::Recording);
    assert!(m.rec_start.is_some());
    // A duplicate acknowledgement must not restart the timer.
    let first = m.rec_start;
    m.apply_event(&PillEvent::Recording, t0 + secs(1.0), None);
    assert_eq!(m.rec_start, first);
}

#[test]
fn hover_enter_is_immediate_and_leave_waits_100ms_then_collapses() {
    let (mut m, t0) = model();
    m.set_visible(true, t0);
    m.set_pointer(true, t0);
    assert!(m.hovered);
    assert_eq!(m.target_size(), (124.0, 44.0));
    assert_eq!(m.size_at(t0 + secs(2.0)), (124.0, 44.0));
    // Clear the grow's settle wake, as the driver would.
    m.on_timers(t0 + secs(0.9));

    let leave = t0 + secs(1.0);
    m.set_pointer(false, leave);
    assert!(m.hovered, "grace period keeps the dock open");
    assert_eq!(m.next_deadline(), Some(leave + Duration::from_millis(100)));
    assert!(m.on_timers(leave + secs(0.05)).is_empty());
    assert!(m.hovered);
    m.on_timers(leave + secs(0.11));
    assert!(!m.hovered);
    assert_eq!(m.target_size(), (64.0, 10.0));
    let mid = m.size_at(leave + secs(0.11) + secs(0.13));
    assert!(
        mid.0 < 124.0 && mid.0 > 64.0,
        "collapse is animating: {mid:?}"
    );
    assert_eq!(m.size_at(leave + secs(2.0)), (64.0, 10.0));
}

#[test]
fn re_entering_during_the_grace_cancels_the_collapse() {
    let (mut m, t0) = model();
    m.set_pointer(true, t0);
    m.on_timers(t0 + secs(0.9));
    m.set_pointer(false, t0 + secs(1.0));
    m.set_pointer(true, t0 + secs(1.05));
    assert_eq!(m.next_deadline(), None);
    assert!(m.on_timers(t0 + secs(2.0)).is_empty());
    assert!(m.hovered);
}

#[test]
fn status_expires_through_reveal_pill_after_its_hold() {
    let (mut m, t0) = model();
    m.apply_event(&status("Pasted"), t0, None);
    assert_eq!(m.mode, Mode::Status);
    assert_eq!(m.label, "Pasted");
    assert_eq!(m.next_deadline(), Some(t0 + Duration::from_millis(1400)));
    assert!(m.on_timers(t0 + secs(1.0)).is_empty());
    let effects = m.on_timers(t0 + secs(1.41));
    assert_eq!(effects, vec![Effect::RevealPill]);
    assert_eq!(m.mode, Mode::Idle);
    assert_eq!(m.next_deadline(), None);
}

#[test]
fn error_expiry_is_terminal_recovery_bound_to_its_generation() {
    let (mut m, t0) = model();
    m.apply_event(&error("Mic unavailable"), t0, Some(7));
    assert_eq!(m.mode, Mode::Error);
    assert_eq!(m.next_deadline(), Some(t0 + Duration::from_millis(5000)));
    let effects = m.on_timers(t0 + secs(5.01));
    assert_eq!(effects, vec![Effect::RecoverTerminalError(Some(7))]);
    assert_eq!(m.mode, Mode::Idle);
}

#[test]
fn a_hovered_error_is_held_open_until_the_pointer_leaves() {
    let (mut m, t0) = model();
    m.apply_event(&error("No mic"), t0, Some(3));
    m.set_pointer(true, t0 + secs(4.0));
    assert!(
        m.on_timers(t0 + secs(5.1)).is_empty(),
        "dropped while hovered"
    );
    assert_eq!(m.mode, Mode::Error);
    m.set_pointer(false, t0 + secs(6.0));
    m.on_timers(t0 + secs(6.2));
    // Re-armed from the hover exit.
    assert_eq!(
        m.next_deadline(),
        Some(t0 + secs(6.2) + Duration::from_millis(5000))
    );
    let effects = m.on_timers(t0 + secs(11.3));
    assert_eq!(effects, vec![Effect::RecoverTerminalError(Some(3))]);
}

#[test]
fn cancel_labels_normalise_and_empty_labels_default() {
    let (mut m, t0) = model();
    m.apply_event(&status("Cancelled"), t0, None);
    assert_eq!(m.label, "Cancelled");
    m.apply_event(&status("  "), t0, None);
    assert_eq!(m.label, "Saved");
    m.apply_event(&PillEvent::Success, t0, None);
    assert_eq!(m.label, "Done");
    m.apply_event(&error(""), t0, None);
    assert_eq!(m.label, "Error");
}

#[test]
fn status_capsule_resizes_to_its_label_every_time() {
    let (mut m, t0) = model();
    m.apply_event(&status("Saved"), t0, None);
    let first = m.target_size();
    m.apply_event(&status("Pasted (unverified)"), t0 + secs(0.1), None);
    assert!(m.target_size().0 > first.0);
}

#[test]
fn open_clip_pins_the_expanded_idle_shell_and_refuses_mode_resizes() {
    let (mut m, t0) = model();
    m.set_clip_visible(true, t0);
    assert_eq!(m.size_at(t0), (124.0, 44.0));
    m.apply_event(&PillEvent::Processing { cancellable: false }, t0, None);
    assert_eq!(
        m.size_at(t0 + secs(0.5)),
        (124.0, 44.0),
        "refused while the clip is open"
    );
    m.set_clip_visible(false, t0 + secs(1.0));
    assert_eq!(
        m.size_at(t0 + secs(1.0)),
        (72.0, 32.0),
        "restored instantly to the mode size"
    );
}

#[test]
fn hint_pins_the_capsule_and_clears_idle_hover() {
    let (mut m, t0) = model();
    m.set_pointer(true, t0);
    assert!(m.hovered);
    m.set_hint_visible(true, t0 + secs(1.0));
    assert!(!m.hovered, "a hint clears idle hover");
    assert_eq!(m.size_at(t0 + secs(1.0)), (64.0, 10.0));
    m.set_hint_visible(false, t0 + secs(2.0));
    assert_eq!(m.size_at(t0 + secs(2.0)), (64.0, 10.0));
}

#[test]
fn hiding_fades_then_orders_out() {
    let (mut m, t0) = model();
    m.set_visible(true, t0);
    m.set_visible(false, t0 + secs(1.0));
    assert!(m.needs_frames(t0 + secs(1.1)) || matches!(m.mode, Mode::Idle));
    let scene = m.scene(t0 + secs(1.0) + secs(0.3), 0.0);
    assert!(scene.opacity < 0.001);
    assert!(m.on_timers(t0 + secs(1.1)).is_empty());
    assert_eq!(m.on_timers(t0 + secs(1.25)), vec![Effect::HideWindow]);
    assert!(!m.needs_frames(t0 + secs(1.3)), "no frames once hidden");
}

#[test]
fn idle_window_needs_no_frames() {
    let (mut m, t0) = model();
    m.set_visible(true, t0);
    assert!(
        !m.needs_frames(t0 + secs(5.0)),
        "a resting pill runs no animation"
    );
}

#[test]
fn reveal_runs_the_bloom_exactly_once() {
    let (mut m, t0) = model();
    let first = m.reveal(t0, true);
    assert_eq!(first, vec![Effect::PlayIntroSound]);
    assert!(m.needs_frames(t0 + secs(1.0)));
    assert!(
        m.intro_value(t0 + secs(1.17)) > 0.9,
        "peak near 45 % of 2.6 s"
    );
    assert!(m.intro_value(t0 + secs(2.7)) == 0.0);
    let second = m.reveal(t0 + secs(10.0), true);
    assert!(second.is_empty());
    assert!(!m.needs_frames(t0 + secs(20.0)));
}

#[test]
fn button_hot_fades_in_150ms() {
    let (mut m, t0) = model();
    let button = RegionId(1);
    m.set_visible(true, t0);
    m.set_hot(button, true, t0);
    let half = m.scene(t0 + secs(0.075), 0.0).hot.get(button);
    assert!(half > 0.4 && half < 1.0);
    let full = m.scene(t0 + secs(0.3), 0.0).hot.get(button);
    assert!((full - 1.0).abs() < 1e-3);
    assert!(!m.needs_frames(t0 + secs(0.3)));
}

#[test]
fn settled_scene_uses_the_target_size() {
    let (mut m, t0) = model();
    m.set_pointer(true, t0);
    let scene = m.settled_scene(0);
    assert_eq!((scene.cap_w, scene.cap_h), (124.0, 44.0));
    assert!(scene.idle_controls_visible());
}

#[test]
fn bars_reset_when_the_mode_changes() {
    let tunings = BarTunings {
        recording_first: 0,
        recording_count: 8,
        breath_period_base: 1.0,
        breath_period_step: 0.0,
        breath_period_mul: 1,
        breath_period_mod: 1,
        breath_phase_step: 0.0,
        breath_edge_weight: 0.0,
        breath_floor: 0.1,
        breath_gain: 0.1,
        level_floor: 0.0,
        level_range: 1.0,
        level_exponent: 1.0,
        envelope_base: 1.0,
        envelope_gain: 0.0,
        envelope_exponent: 1.0,
        flutter_rate_base: 1.0,
        flutter_rate_step: 0.0,
        flutter_rate_mod: 1,
        flutter_phase_step: 0.0,
        flutter_depth: 0.0,
        slot_floor: 0.05,
        rise_k: 0.5,
        fall_k: 0.5,
        reference_tick_ms: 16.0,
        min_steps: 0.5,
        max_steps: 4.0,
        max_dt_ms: 100.0,
        sweep_rate: 4.0,
        sweep_phase_step: 0.5,
        sweep_floor: 0.18,
        sweep_gain: 0.5,
        sweep_exponent: 1.0,
    };
    let mut bars = BarState::<8>::new();
    bars.step(&tunings, Mode::Recording, 1.0, 0.0, 1.0, true);
    assert!(bars.buf.iter().any(|v| *v > 0.1));
    bars.step(&tunings, Mode::Idle, 0.0, 16.0, 1.016, true);
    assert!(bars.buf.iter().all(|v| *v == 0.0));
    bars.step(&tunings, Mode::Processing, 0.0, 33.0, 1.033, true);
    assert!(bars.buf.iter().all(|v| *v >= 0.18));
}
