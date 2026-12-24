//! Applying the visibility policy: what the pill window does when an event arrives, when it is
//! revealed (with or without the launch bloom), when the visibility invariant runs and when a
//! full-screen app starts or stops suppressing the resting pill. The decisions are
//! `visibility_policy`'s; this module applies them to a surface and logs each transition.
//!
//! Two surfaces are supported through function tables the host fills with its own calls: an
//! overlay surface (`Overlay`: the controller's `apply_event`, `set_visibility`, `is_visible`,
//! `reassert_topmost`, `reveal`) and a native-panel surface (`Panel`: the host's bridge to a view
//! another framework draws). Nothing here reads a setting, a window or the OS: every fact is a
//! `Facts` reader the host supplies, and every log goes to the host's sink.
//!
//! Moved from HeardRight `pill/state.rs` (`enforce_visibility_invariant`,
//! `update_fullscreen_suppression`, `set_pill_active`, `dispatch_event`) and `pill/commands.rs`
//! (`webview_show_event`, `reveal_pill`, `reveal_pill_with_intro`, `reveal_pill_preserving_active`
//! on both platforms, `schedule_pill_reveal_after_splash`). Event names and detail text are
//! unchanged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::host_glue::Sink;
use crate::reveal_retry::RevealRetry;
use crate::visibility::Visibility;
use crate::visibility_policy::{
    event_for_visibility, event_name, is_active_event, overlay_invariant, panel_invariant,
    plan_panel_dispatch, plan_show, suppression_plan, Invariant, InvariantInputs, PanelDispatch,
    PanelInvariant, PanelInvariantInputs, ShowReason, SuppressionInputs,
};
use crate::PillEvent;

/// "The pill is showing an active state" and "a full-screen app suppresses the resting pill",
/// kept as the host's `static`.
pub struct SessionFlags {
    active: AtomicBool,
    fullscreen_suppressed: AtomicBool,
    /// Single flight of [`reveal_after_splash_overlay`].
    reveal_pending: AtomicBool,
}

impl Default for SessionFlags {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionFlags {
    pub const fn new() -> SessionFlags {
        SessionFlags {
            active: AtomicBool::new(false),
            fullscreen_suppressed: AtomicBool::new(false),
            reveal_pending: AtomicBool::new(false),
        }
    }

    pub fn active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn fullscreen_suppressed(&self) -> bool {
        self.fullscreen_suppressed.load(Ordering::SeqCst)
    }

    /// Record whether `event` is an active state (`visibility_policy::is_active_event`).
    pub fn set_active_for(&self, event: &PillEvent) {
        self.active.store(is_active_event(event), Ordering::SeqCst);
    }

    /// Store the full-screen verdict and return the previous one.
    pub fn swap_fullscreen(&self, fullscreen: bool) -> bool {
        self.fullscreen_suppressed
            .swap(fullscreen, Ordering::SeqCst)
    }
}

/// What the host reads from its own state, each time it is needed.
#[derive(Clone, Copy)]
pub struct Facts {
    /// The "always show the resting pill" setting.
    pub always_show_resting: fn() -> bool,
    /// Whether onboarding is complete (nothing is repaired before it is).
    pub onboarding_complete: fn() -> bool,
    /// Whether a splash window is in front (`false` while the host has no app handle).
    pub splash_present: fn() -> bool,
    /// Whether the host's app handle exists (an overlay show before it is dropped).
    pub app_ready: fn() -> bool,
}

/// The overlay surface: the controller's own calls, behind the host's wrappers that install the
/// configuration first.
#[derive(Clone, Copy)]
pub struct Overlay {
    pub apply_event: fn(&PillEvent, Visibility),
    pub set_visibility: fn(Visibility),
    pub is_visible: fn() -> bool,
    pub reassert_topmost: fn(),
    pub reveal: fn(bool),
    /// Like `reveal`, but the owner decides at the moment it handles the command: the swell and
    /// bloom play only if the pill is shown then, and nothing is shown by this call.
    pub reveal_if_shown: fn(bool),
}

/// The native-panel surface: the host's bridge to a view another framework draws.
#[derive(Clone, Copy)]
pub struct Panel {
    pub push_event: fn(&PillEvent),
    pub set_visible: fn(bool),
    pub reveal: fn(),
    pub is_visible: fn() -> bool,
    /// Whether the native splash hand-off is still active.
    pub splash_handoff_active: fn() -> bool,
}

/// Everything the application functions need besides the surface.
#[derive(Clone, Copy)]
pub struct Policy {
    pub flags: &'static SessionFlags,
    pub facts: Facts,
    pub log: Sink,
    /// Schedule a reveal once the splash is gone (`reason`, `with_intro`).
    pub schedule_reveal_after_splash: fn(&'static str, bool),
}

impl Policy {
    fn always(&self) -> bool {
        (self.facts.always_show_resting)()
    }

    /// Ask the host for a reveal after the splash; dropped while it has no app handle.
    fn reveal_later(&self, reason: &'static str, with_intro: bool) {
        if (self.facts.app_ready)() {
            (self.schedule_reveal_after_splash)(reason, with_intro);
        }
    }

    /// The event the pill shows for `event` under the resting-pill setting.
    pub fn event_for_visibility(&self, event: PillEvent) -> PillEvent {
        event_for_visibility(event, self.always())
    }
}

/// What [`schedule_reveal_after_splash`] needs besides the policy: the single-flight latch (the
/// host declares it as a `static`), the thread name and poll period, what is hidden while the
/// splash is still in front and the two reveals.
#[derive(Clone, Copy)]
pub struct RevealAfterSplash {
    /// The single-flight latch of the retry thread.
    pub retry: &'static RevealRetry,
    /// Name of the waiting thread.
    pub thread_name: &'static str,
    /// How often the waiting thread looks for the splash.
    pub poll: Duration,
    /// Runs on the waiting thread each time the splash is still in front (keep the pill hidden).
    pub while_splash: fn(),
    /// The reveal that plays the launch bloom (used when the retry was scheduled `with_intro`).
    pub reveal_with_intro: fn(),
    /// The plain reveal that keeps an active pill up.
    pub reveal_preserving_active: fn(),
}

/// Reveal the pill again once the splash is gone: the body of the host's
/// [`Policy::schedule_reveal_after_splash`]. Does nothing while the host has no app handle
/// (`Facts::app_ready`). Otherwise starts the single waiting thread of `RevealAfterSplash::retry`
/// (a second call while one waits does nothing); the thread polls `Facts::splash_present` every
/// `poll`, runs `while_splash` while the splash is up and, once it is gone, logs
/// `pill_reveal_retry` (`reason=<reason>`) and runs the intro or the plain reveal. A refused
/// thread is logged as `pill_reveal_retry_error` (`reason=<reason> error=<io error>`).
pub fn schedule_reveal_after_splash(
    policy: &Policy,
    reveal: &RevealAfterSplash,
    reason: &'static str,
    with_intro: bool,
) {
    if !(policy.facts.app_ready)() {
        return;
    }
    let log = policy.log;
    let RevealAfterSplash {
        retry,
        thread_name,
        poll,
        while_splash,
        reveal_with_intro,
        reveal_preserving_active,
    } = *reveal;
    let spawned = retry.schedule(
        thread_name,
        poll,
        policy.facts.splash_present,
        while_splash,
        move || {
            log("pill_reveal_retry", &format!("reason={reason}"));
            if with_intro {
                reveal_with_intro();
            } else {
                reveal_preserving_active();
            }
        },
    );
    if let Err(error) = spawned {
        log(
            "pill_reveal_retry_error",
            &format!("reason={reason} error={error}"),
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Overlay surface
// ---------------------------------------------------------------------------------------------

/// Translate a state-machine event into the overlay pill. The policy is
/// `visibility_policy::plan_show` (splash defers, full screen suppresses only the resting pill, a
/// Hide collapses to the resting pill when `hide_means_idle`, active events always show, and
/// amplitude updates leave visibility alone); this applies the decision and logs it.
pub fn show_event_overlay(
    policy: &Policy,
    overlay: &Overlay,
    event: &PillEvent,
    hide_means_idle: bool,
) {
    if !(policy.facts.app_ready)() {
        return;
    }
    let log = policy.log;
    let visible_before = (overlay.is_visible)();
    let is_voice = matches!(event, PillEvent::Voice { .. });
    let decision = plan_show(
        event,
        hide_means_idle,
        (policy.facts.splash_present)(),
        policy.flags.fullscreen_suppressed(),
    );
    if decision.reason == ShowReason::SplashActive {
        // The model still learns the event so the pill is current when the splash hands off.
        (overlay.apply_event)(&decision.event, decision.visibility);
        if !is_voice {
            log(
                "pill_reveal_deferred",
                &format!(
                    "reason=splash_active event={} visible_before={visible_before}",
                    event_name(event)
                ),
            );
        }
        policy.reveal_later("webview_show_event", false);
        return;
    }
    if !is_voice {
        log(
            "pill_event",
            &format!(
                "event={} hide_means_idle={} visible_before={} path=native",
                event_name(event),
                hide_means_idle,
                visible_before
            ),
        );
    }
    (overlay.apply_event)(&decision.event, decision.visibility);
    match decision.reason {
        ShowReason::HideToIdle | ShowReason::HideToHidden => log(
            "pill_visibility_transition",
            &format!(
                "requested=hide resolved={} visible_before={visible_before} path=native",
                if hide_means_idle { "idle" } else { "hidden" }
            ),
        ),
        ShowReason::Shown => log(
            "pill_visibility_transition",
            &format!(
                "requested={} resolved=shown visible_before={visible_before} path=native",
                event_name(event)
            ),
        ),
        // Suppressed resting events, amplitude updates and the rest log nothing more.
        _ => {}
    }
}

/// One queued event reaching the overlay pill on the main thread (the part after the host's own
/// main-thread assertion).
pub fn dispatch_overlay(policy: &Policy, overlay: &Overlay, generation: u64, event: PillEvent) {
    let should_log = !matches!(event, PillEvent::Voice { .. });
    if should_log {
        (policy.log)(
            "pill_dispatch_main_begin",
            &format!("generation={generation} event={}", event_name(&event)),
        );
    }
    let event = policy.event_for_visibility(event);
    policy.flags.set_active_for(&event);
    // hide_means_idle follows the setting: "always" collapses a Hide to the resting pill;
    // otherwise a Hide actually hides the window.
    show_event_overlay(policy, overlay, &event, policy.always());
}

/// Reveal the resting pill, respecting the resting-pill setting, and retry once the splash is gone.
pub fn reveal_overlay(policy: &Policy, overlay: &Overlay) {
    let event = policy.event_for_visibility(PillEvent::Idle);
    policy.flags.set_active_for(&event);
    show_event_overlay(policy, overlay, &event, policy.always());
    if (policy.facts.splash_present)() {
        policy.reveal_later("intro_deferred", false);
    }
}

/// Reveal the resting pill, or keep an active (recording, processing, error) pill up.
pub fn reveal_preserving_active_overlay(policy: &Policy, overlay: &Overlay) {
    if (policy.facts.splash_present)() {
        (overlay.set_visibility)(Visibility::Hide);
        (policy.log)(
            "pill_reveal_deferred",
            "reason=splash_active path=preserve_active",
        );
        policy.reveal_later("preserve_active", false);
        return;
    }
    // A late launch re-reveal can happen while dictation is already recording (post-crash or
    // prewarm recovery). Revealing must not emit Idle in that case: doing so makes the pill look
    // stopped while the engine keeps recording. This is separate from `reveal_overlay`: the
    // frontend intentionally reveals after success or error to collapse back to Idle.
    if policy.flags.active() {
        (overlay.set_visibility)(Visibility::Show);
        (policy.log)("pill_reveal_preserved_active", "active=true path=native");
        return;
    }
    reveal_overlay(policy, overlay);
}

/// Reveal after the splash has completed its hand-off, then play the launch bloom and swell once.
/// The bloom is decided on the driver thread, after the show queued by the reveal has been applied
/// (`Overlay::reveal_if_shown`): it plays only if the pill really is up (a hidden resting pill must
/// stay silent). Nothing waits and no thread is started.
pub fn reveal_with_intro_overlay(policy: &'static Policy, overlay: &'static Overlay) {
    if (policy.facts.splash_present)() {
        policy.reveal_later("intro_handoff", true);
        return;
    }
    reveal_preserving_active_overlay(policy, overlay);
    (policy.log)("pill_intro_queued", "path=native");
    (overlay.reveal_if_shown)(true);
}

/// The deferred reveal for a splash that reports its close: hide the pill, wait through
/// `when_closed`, then reveal with the launch bloom (`with_intro`) or keep an active pill up.
/// Single flight: while one wait is pending a second call does nothing.
pub fn reveal_after_splash_overlay(
    policy: &'static Policy,
    overlay: &'static Overlay,
    when_closed: impl FnOnce(Box<dyn FnOnce() + Send>),
    reason: &'static str,
    with_intro: bool,
) {
    let flags: &'static SessionFlags = policy.flags;
    crate::splash_reveal::reveal_when_closed(
        &flags.reveal_pending,
        policy.log,
        reason,
        || (overlay.set_visibility)(Visibility::Hide),
        when_closed,
        move || {
            if with_intro {
                reveal_with_intro_overlay(policy, overlay);
            } else {
                reveal_preserving_active_overlay(policy, overlay);
            }
        },
    );
}

/// Enforce the product invariant at the overlay boundary: once onboarding is complete an active
/// pill is always visible, and the resting pill is visible when the setting says so. `reason` is
/// logged on a deferral or a repair.
pub fn enforce_invariant_overlay(policy: &Policy, overlay: &Overlay, reason: &str) {
    let active = policy.flags.active();
    let fullscreen = policy.flags.fullscreen_suppressed();
    let plan = overlay_invariant(&InvariantInputs {
        onboarding_complete: (policy.facts.onboarding_complete)(),
        active,
        always_show_resting: policy.always(),
        fullscreen,
        splash_present: (policy.facts.splash_present)(),
        shown: (overlay.is_visible)(),
    });
    match plan {
        Invariant::Skip => {}
        Invariant::HideForFullscreen => (overlay.set_visibility)(Visibility::Hide),
        Invariant::DeferForSplash => {
            (overlay.set_visibility)(Visibility::Hide);
            (policy.log)(
                "pill_visibility_invariant_deferred",
                &format!("reason={reason} splash_active=true active={active}"),
            );
        }
        // The pill reports visible but may have lost its topmost z-position and be buried under
        // maximized windows. Re-assert it on every guardian pass: the self-heal for the "pill
        // disappeared" failure.
        Invariant::Reassert => (overlay.reassert_topmost)(),
        Invariant::ShowAndReassert => {
            (overlay.set_visibility)(Visibility::Show);
            (overlay.reassert_topmost)();
            // Show is queued to the owner thread, so the visible state is read back on its next
            // pass.
            (policy.log)(
                "pill_visibility_invariant_repair",
                &format!("reason={reason} active={active} show_ok=queued path=native"),
            );
        }
    }
}

/// Apply a full-screen verdict to the overlay pill. `enforce` runs the invariant (the host's
/// `enforce_invariant_overlay` wrapper) right after leaving full screen.
pub fn update_fullscreen_overlay(
    policy: &Policy,
    overlay: &Overlay,
    fullscreen: bool,
    enforce: impl FnOnce(&str),
) {
    let was_fullscreen = policy.flags.swap_fullscreen(fullscreen);
    let plan = suppression_plan(&SuppressionInputs {
        was_fullscreen,
        fullscreen,
        active: policy.flags.active(),
        // Read only when leaving fullscreen, the one case that uses it.
        onboarding_complete: was_fullscreen && !fullscreen && (policy.facts.onboarding_complete)(),
        always_show_resting: policy.always(),
    });
    // Only the resting pill is hidden; an active pill stays up.
    if plan.hide_resting {
        (overlay.set_visibility)(Visibility::Hide);
    }
    // Leaving fullscreen shows the pill again, but only where the visibility setting would show it
    // (the same decision as the invariant).
    if plan.show_again {
        (overlay.set_visibility)(Visibility::Show);
    }
    if plan.changed {
        (policy.log)(
            "pill_fullscreen_suppression",
            &format!("fullscreen={fullscreen}"),
        );
        // Restore immediately after exiting fullscreen instead of waiting for the next pass.
        if plan.enforce_on_exit {
            enforce("fullscreen_exit");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Native-panel surface
// ---------------------------------------------------------------------------------------------

/// One queued event reaching the native panel on the main thread (the part after the host's own
/// main-thread assertion).
pub fn dispatch_panel(policy: &Policy, panel: &Panel, generation: u64, event: PillEvent) {
    let should_log = !matches!(event, PillEvent::Voice { .. });
    let main_started = Instant::now();
    if should_log {
        (policy.log)(
            "pill_dispatch_main_begin",
            &format!("generation={generation} event={}", event_name(&event)),
        );
    }
    let event = policy.event_for_visibility(event);
    let visible_event_name = event_name(&event);
    policy.flags.set_active_for(&event);
    let fullscreen = policy.flags.fullscreen_suppressed();
    match plan_panel_dispatch(event, policy.always(), fullscreen) {
        PanelDispatch::HidePanelFullscreen => {
            (panel.set_visible)(false);
            if should_log {
                (policy.log)(
                    "pill_dispatch_main_end",
                    &format!(
                        "generation={generation} event={} elapsed_ms={} suppressed=fullscreen",
                        visible_event_name,
                        main_started.elapsed().as_millis()
                    ),
                );
            }
            return;
        }
        PanelDispatch::HidePanel => (panel.set_visible)(false),
        PanelDispatch::IdleAndShow => {
            (panel.push_event)(&PillEvent::Idle);
            (panel.set_visible)(true);
        }
        PanelDispatch::Push { event, show } => {
            (panel.push_event)(&event);
            if show {
                (panel.set_visible)(true);
            }
        }
    }
    if should_log {
        (policy.log)(
            "pill_dispatch_main_end",
            &format!(
                "generation={generation} event={} elapsed_ms={}",
                visible_event_name,
                main_started.elapsed().as_millis()
            ),
        );
    }
}

/// Reveal the resting pill on the native panel.
pub fn reveal_panel(policy: &Policy, panel: &Panel) {
    let event = policy.event_for_visibility(PillEvent::Idle);
    policy.flags.set_active_for(&event);
    (panel.push_event)(&event);
    if policy.always() {
        (panel.set_visible)(true);
        (panel.reveal)();
    }
    (policy.log)("pill_reveal_native", "path=swiftui");
}

/// Reveal the resting pill, or keep an active pill up, on the native panel.
pub fn reveal_preserving_active_panel(policy: &Policy, panel: &Panel) {
    if (panel.splash_handoff_active)() {
        (policy.log)("pill_reveal_deferred", "reason=splash_handoff");
        return;
    }
    if policy.flags.fullscreen_suppressed() && !policy.flags.active() {
        (panel.set_visible)(false);
        return;
    }
    if policy.flags.active() {
        (panel.set_visible)(true);
        (panel.reveal)();
    } else {
        reveal_panel(policy, panel);
    }
}

/// Enforce the product invariant at the native-panel boundary.
pub fn enforce_invariant_panel(policy: &Policy, panel: &Panel, reason: &str) {
    let active = policy.flags.active();
    let fullscreen = policy.flags.fullscreen_suppressed();
    let visible_before = (panel.is_visible)();
    let plan = panel_invariant(&PanelInvariantInputs {
        splash_handoff_active: (panel.splash_handoff_active)(),
        onboarding_complete: (policy.facts.onboarding_complete)(),
        active,
        always_show_resting: policy.always(),
        fullscreen,
        visible_before,
    });
    match plan {
        PanelInvariant::Skip => {}
        PanelInvariant::DeferForSplashHandoff => (policy.log)(
            "pill_visibility_invariant_deferred",
            &format!("reason={reason} splash_handoff=true"),
        ),
        PanelInvariant::Set { visible } => {
            (panel.set_visible)(visible);
            (policy.log)(
                "pill_visibility_invariant_native",
                &format!(
                    "reason={reason} active={active} fullscreen={fullscreen} visible_before={visible_before} visible_after={visible}"
                ),
            );
        }
    }
}

/// Apply a full-screen verdict to the native panel. `enforce` runs the invariant right after
/// leaving full screen.
pub fn update_fullscreen_panel(
    policy: &Policy,
    panel: &Panel,
    fullscreen: bool,
    enforce: impl FnOnce(&str),
) {
    let was_fullscreen = policy.flags.swap_fullscreen(fullscreen);
    let plan = suppression_plan(&SuppressionInputs {
        was_fullscreen,
        fullscreen,
        active: policy.flags.active(),
        onboarding_complete: was_fullscreen && !fullscreen && (policy.facts.onboarding_complete)(),
        always_show_resting: policy.always(),
    });
    // Only the resting pill is hidden; an active pill stays up.
    if plan.hide_resting {
        (panel.set_visible)(false);
    }
    if plan.changed {
        (policy.log)(
            "pill_fullscreen_suppression",
            &format!("fullscreen={fullscreen}"),
        );
        if plan.enforce_on_exit {
            enforce("fullscreen_exit");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Report-only mode
// ---------------------------------------------------------------------------------------------

/// Whether the pill session draws or only reports. `Draw` is what the pill has always done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PillMode {
    #[default]
    Draw,
    ReportOnly,
}

impl PillMode {
    /// True when the session draws a window or panel.
    pub fn draws(self) -> bool {
        self == PillMode::Draw
    }
}

/// The mode the host should run: report-only when a notch host that draws the session is
/// subscribed (`rightkit_speech_client::SessionSubscription::renders`), otherwise `Draw`.
pub fn pill_mode(notch_host_subscribed: bool) -> PillMode {
    if notch_host_subscribed {
        PillMode::ReportOnly
    } else {
        PillMode::Draw
    }
}

/// Where the session's events go: the host's publisher on the speech service. It receives the
/// event as the state machine produced it, before the resting-pill setting maps it, in both
/// modes, and must drop the amplitude updates it does not want to publish.
#[derive(Clone, Copy)]
pub struct Reporter {
    pub report: fn(&PillEvent),
}

/// [`dispatch_overlay`] under a mode. `Draw` reports, then draws exactly as [`dispatch_overlay`].
/// `ReportOnly` reports and draws nothing: no window call, no session flag change.
pub fn dispatch_overlay_in_mode(
    policy: &Policy,
    overlay: &Overlay,
    reporter: &Reporter,
    mode: PillMode,
    generation: u64,
    event: PillEvent,
) {
    (reporter.report)(&event);
    match mode {
        PillMode::Draw => dispatch_overlay(policy, overlay, generation, event),
        PillMode::ReportOnly => log_reported(policy, generation, &event),
    }
}

/// [`dispatch_panel`] under a mode; see [`dispatch_overlay_in_mode`].
pub fn dispatch_panel_in_mode(
    policy: &Policy,
    panel: &Panel,
    reporter: &Reporter,
    mode: PillMode,
    generation: u64,
    event: PillEvent,
) {
    (reporter.report)(&event);
    match mode {
        PillMode::Draw => dispatch_panel(policy, panel, generation, event),
        PillMode::ReportOnly => log_reported(policy, generation, &event),
    }
}

/// [`enforce_invariant_overlay`] under a mode: `ReportOnly` has nothing to keep visible.
pub fn enforce_invariant_overlay_in_mode(
    policy: &Policy,
    overlay: &Overlay,
    mode: PillMode,
    reason: &str,
) {
    if mode.draws() {
        enforce_invariant_overlay(policy, overlay, reason);
    }
}

/// [`enforce_invariant_panel`] under a mode: `ReportOnly` has nothing to keep visible.
pub fn enforce_invariant_panel_in_mode(
    policy: &Policy,
    panel: &Panel,
    mode: PillMode,
    reason: &str,
) {
    if mode.draws() {
        enforce_invariant_panel(policy, panel, reason);
    }
}

fn log_reported(policy: &Policy, generation: u64, event: &PillEvent) {
    if !matches!(event, PillEvent::Voice { .. }) {
        (policy.log)(
            "pill_event_reported",
            &format!("generation={generation} event={}", event_name(event)),
        );
    }
}

#[cfg(test)]
mod splash_close_tests {
    use super::*;
    use std::sync::Mutex;

    static STEPS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    fn step(name: &'static str) {
        STEPS.lock().unwrap().push(name);
    }
    fn no() -> bool {
        false
    }
    fn yes() -> bool {
        true
    }
    fn apply(_: &PillEvent, _: Visibility) {
        step("apply");
    }
    fn visibility(visibility: Visibility) {
        step(match visibility {
            Visibility::Hide => "hide",
            _ => "show",
        });
    }
    fn nothing() {}
    fn reveal(_: bool) {
        step("reveal");
    }
    fn reveal_if_shown(_: bool) {
        step("bloom");
    }
    fn log(_: &str, _: &str) {}
    fn schedule(_: &'static str, _: bool) {
        step("schedule");
    }

    static FLAGS: SessionFlags = SessionFlags::new();
    static POLICY: Policy = Policy {
        flags: &FLAGS,
        facts: Facts {
            always_show_resting: yes,
            onboarding_complete: yes,
            splash_present: no,
            app_ready: yes,
        },
        log,
        schedule_reveal_after_splash: schedule,
    };
    static OVERLAY: Overlay = Overlay {
        apply_event: apply,
        set_visibility: visibility,
        is_visible: no,
        reassert_topmost: nothing,
        reveal,
        reveal_if_shown,
    };

    #[test]
    fn the_pill_hides_until_the_splash_closes_and_blooms_only_with_an_intro() {
        for with_intro in [false, true] {
            STEPS.lock().unwrap().clear();
            let mut held = None;
            reveal_after_splash_overlay(
                &POLICY,
                &OVERLAY,
                |task| held = Some(task),
                "test",
                with_intro,
            );
            assert_eq!(*STEPS.lock().unwrap(), vec!["hide"]);
            held.expect("a task waits for the close")();
            assert_eq!(STEPS.lock().unwrap().contains(&"bloom"), with_intro);
            assert!(STEPS.lock().unwrap().len() > 1);
        }
    }
}

#[cfg(test)]
mod app_ready_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    static SCHEDULED: AtomicUsize = AtomicUsize::new(0);

    fn yes() -> bool {
        true
    }
    fn no() -> bool {
        false
    }
    fn log(_: &str, _: &str) {}
    fn schedule(_: &'static str, _: bool) {
        SCHEDULED.fetch_add(1, Ordering::SeqCst);
    }
    fn visibility(_: Visibility) {}
    fn apply(_: &PillEvent, _: Visibility) {}
    fn nothing() {}
    fn reveal(_: bool) {}

    static FLAGS: SessionFlags = SessionFlags::new();
    static OVERLAY: Overlay = Overlay {
        apply_event: apply,
        set_visibility: visibility,
        is_visible: no,
        reassert_topmost: nothing,
        reveal,
        reveal_if_shown: reveal,
    };

    fn policy(app_ready: fn() -> bool) -> Policy {
        Policy {
            flags: &FLAGS,
            facts: Facts {
                always_show_resting: yes,
                onboarding_complete: yes,
                splash_present: yes,
                app_ready,
            },
            log,
            schedule_reveal_after_splash: schedule,
        }
    }

    #[test]
    fn a_reveal_behind_the_splash_is_scheduled_only_once_the_app_exists() {
        reveal_preserving_active_overlay(&policy(no), &OVERLAY);
        assert_eq!(SCHEDULED.load(Ordering::SeqCst), 0);
        reveal_preserving_active_overlay(&policy(yes), &OVERLAY);
        assert_eq!(SCHEDULED.load(Ordering::SeqCst), 1);
    }
}
