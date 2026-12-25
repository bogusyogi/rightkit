//! Opt-in quit drain.
//!
//! By default the shell quits at once: Quit marks the app exiting, saves window state, stops the
//! engine and exits. A host that has work to flush first (a mail outbox, an unsaved draft) opts in
//! with [`crate::ShellBuilder::quit_drain`]. A quit request then does not exit; it emits
//! `rightkit-shell://quit-requested` to the renderer, prevents the exit, and waits for the renderer
//! to call `rk_shell_finish_quit`. The host never trusts the renderer to answer: after a bound
//! ([`DEFAULT_QUIT_DRAIN_BOUND`] unless the host sets one, never above [`MAX_QUIT_DRAIN_BOUND`]) the
//! app exits anyway.
//!
//! `@rightkit/tauri-shell` drains its handlers for 10 s by default, so the 15 s default host bound leaves
//! room for the renderer's own timeout to fire first and report.
//!
//! [`QuitGate`] is the whole decision and has no Tauri dependency, so the order of events is tested
//! without an event loop; `lifecycle` only maps `RunEvent::ExitRequested` and the tray Quit item
//! onto it.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The host-side bound after which the app exits even if the renderer never calls finish.
pub const DEFAULT_QUIT_DRAIN_BOUND: Duration = Duration::from_secs(15);

/// The longest bound a host may configure; larger values are clamped. An unbounded drain would let
/// a hung renderer keep a quit-requested app alive forever.
pub const MAX_QUIT_DRAIN_BOUND: Duration = Duration::from_secs(120);

/// How long after the drain bound a deferred relaunch still counts. A quit that the app cancelled
/// must not turn a much later, unrelated quit into a relaunch.
const RELAUNCH_GRACE: Duration = Duration::from_secs(30);

/// The relaunch waiting for the app to really leave.
#[derive(Default)]
struct Deferred(Mutex<Option<Relaunch>>);

struct Relaunch {
    deadline: Instant,
    /// The exit it waits for was let through. Still waiting after that, it belongs to an exit the
    /// app cancelled.
    let_through: bool,
    run: Box<dyn FnOnce() + Send>,
}

impl std::fmt::Debug for Deferred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Deferred")
    }
}

/// What a quit request should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitStep {
    /// Proceed with the exit now (drain not enabled, already exiting, or no renderer to drain).
    ExitNow,
    /// Emit `quit-requested`, prevent the exit and arm the bound.
    Drain,
    /// A drain is already running: prevent the exit, emit nothing.
    AlreadyDraining,
}

/// What a quit that is going ahead does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuitAction {
    /// Restart the app.
    Restart,
    /// Exit the app.
    Exit,
    /// A restart has begun and its own exit request is on the way: do nothing.
    Nothing,
}

/// What the event loop does with an `ExitRequested`, once any drain has been tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExitStep {
    /// The drain started: prevent the exit and keep running for it.
    KeepForDrain,
    /// A drain is already running: prevent the exit.
    AlreadyDraining,
    /// A restart is due and this exit is not it: prevent the exit and restart.
    HoldAndRestart,
    /// Let the exit proceed.
    Proceed,
}

/// The quit decision. One per app, in `ShellState`.
#[derive(Debug)]
pub struct QuitGate {
    bound: Option<Duration>,
    draining: AtomicBool,
    /// Bumped by every armed bound and by `finish`, so a stale timer never fires.
    epoch: AtomicU64,
    /// 0: an ordinary quit. 1: the quit that is wanted next is a restart. 2: that restart has begun.
    restart: AtomicU8,
    relaunch: Deferred,
}

impl QuitGate {
    /// `None`: drain off (today's immediate quit). `Some(bound)`: drain on, clamped to
    /// [`MAX_QUIT_DRAIN_BOUND`].
    pub fn new(bound: Option<Duration>) -> Self {
        Self {
            bound: bound.map(|b| b.min(MAX_QUIT_DRAIN_BOUND)),
            draining: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            restart: AtomicU8::new(0),
            relaunch: Deferred::default(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.bound.is_some()
    }

    pub fn bound(&self) -> Option<Duration> {
        self.bound
    }

    /// True while a drain is in progress.
    pub fn draining(&self) -> bool {
        self.draining.load(Ordering::SeqCst)
    }

    /// Decide a quit request. `exiting` is the shell's exiting flag: once set (by
    /// `rk_shell_finish_quit`, `rk_shell_quit` or the bound) the exit path never prompts again.
    /// `renderer_alive` is false when no webview window remains, so nothing can answer.
    pub fn request(&self, exiting: &AtomicBool, renderer_alive: bool) -> QuitStep {
        if exiting.load(Ordering::SeqCst) || !self.enabled() || !renderer_alive {
            return QuitStep::ExitNow;
        }
        if self.draining.swap(true, Ordering::SeqCst) {
            QuitStep::AlreadyDraining
        } else {
            QuitStep::Drain
        }
    }

    /// Decide an `ExitRequested`. `restart` is true for Tauri's restart exit code: Tauri ignores
    /// `prevent_exit` for it, so no drain can be started there. A restart that must drain first goes
    /// through `lifecycle::request_restart`.
    pub(crate) fn request_exit(
        &self,
        restart: bool,
        exiting: &AtomicBool,
        renderer_alive: bool,
    ) -> QuitStep {
        if restart {
            QuitStep::ExitNow
        } else {
            self.request(exiting, renderer_alive)
        }
    }

    fn deferred(&self) -> MutexGuard<'_, Option<Relaunch>> {
        self.relaunch.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hold `run` until the app really leaves ([`QuitGate::take_relaunch`]). A second call
    /// replaces the first, so one quit never runs two. Answers after how long
    /// [`QuitGate::expire_relaunch`] is due. A `run` that is dropped unused may stop a process, so
    /// none is dropped under the lock.
    pub(crate) fn defer_relaunch(&self, run: impl FnOnce() + Send + 'static) -> Duration {
        let limit = self.bound.unwrap_or_default() + RELAUNCH_GRACE;
        let replaced = self.deferred().replace(Relaunch {
            deadline: Instant::now() + limit,
            let_through: false,
            run: Box::new(run),
        });
        drop(replaced);
        limit + Duration::from_secs(1)
    }

    /// Drop a waiting relaunch that is out of date at `now`.
    pub(crate) fn expire_relaunch(&self, now: Instant) {
        let expired = self.deferred().take_if(|waiting| waiting.deadline < now);
        drop(expired);
    }

    /// The user asked to quit: drop a relaunch whose exit the app cancelled. One whose exit is still
    /// on its way stays, before, during and after the drain.
    pub(crate) fn user_quit(&self) {
        let cancelled = self.deferred().take_if(|waiting| waiting.let_through);
        drop(cancelled);
    }

    /// Whether a relaunch is waiting whose exit is still on its way at `now`. A stale one is dropped.
    pub(crate) fn relaunch_waiting(&self, now: Instant) -> bool {
        self.expire_relaunch(now);
        self.user_quit();
        self.deferred().is_some()
    }

    /// Drop the waiting relaunch.
    pub(crate) fn cancel_relaunch(&self) {
        let cancelled = self.deferred().take();
        drop(cancelled);
    }

    /// The app is leaving at `now`: the relaunch to run, if one is waiting and not out of date.
    pub(crate) fn take_relaunch(&self, now: Instant) -> Option<Box<dyn FnOnce() + Send>> {
        let waiting = self.deferred().take()?;
        (now <= waiting.deadline).then_some(waiting.run)
    }

    /// Make the next quit a restart.
    #[cfg(any(feature = "update", test))]
    pub(crate) fn restart_on_quit(&self) {
        let _ = self
            .restart
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// Whether the quit running now is a restart. Answers `true` once.
    fn take_restart(&self) -> bool {
        self.restart
            .compare_exchange(1, 2, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// The restart has begun, so its own exit request is on the way.
    fn restart_begun(&self) -> bool {
        self.restart.load(Ordering::SeqCst) == 2
    }

    /// Decide a quit that is going ahead. A wanted restart is taken once; a second quit arriving
    /// after it (the renderer's finish racing the bound) must not put an ordinary exit ahead of it.
    pub(crate) fn quit_action(&self) -> QuitAction {
        if self.take_restart() {
            QuitAction::Restart
        } else if self.restart_begun() {
            QuitAction::Nothing
        } else {
            QuitAction::Exit
        }
    }

    /// The second half of an `ExitRequested` decision. `step` is what [`QuitGate::request_exit`]
    /// answered and `drain_started` whether a [`QuitStep::Drain`] could then be started. Sets
    /// `exiting` when the app is leaving or restarting.
    ///
    /// A restart that was waiting on the drain when a plain exit arrived (the last window closed
    /// first, or the renderer could not be asked), or one that has begun on another thread and is
    /// not queued here yet, holds that exit and restarts instead of leaving without relaunching.
    pub(crate) fn exit_step(
        &self,
        step: QuitStep,
        drain_started: bool,
        restart_exit: bool,
        exiting: &AtomicBool,
    ) -> ExitStep {
        match step {
            QuitStep::AlreadyDraining => return ExitStep::AlreadyDraining,
            QuitStep::Drain if drain_started => return ExitStep::KeepForDrain,
            QuitStep::Drain => self.finish(),
            QuitStep::ExitNow => {}
        }
        let hold = !restart_exit && (self.take_restart() || self.restart_begun());
        if hold {
            self.finish();
        }
        exiting.store(true, Ordering::SeqCst);
        if hold {
            ExitStep::HoldAndRestart
        } else {
            if let Some(waiting) = self.deferred().as_mut() {
                waiting.let_through = true;
            }
            ExitStep::Proceed
        }
    }

    /// The renderer finished (or the host is exiting): cancel the bound.
    pub fn finish(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.draining.store(false, Ordering::SeqCst);
    }

    /// Start the bound: after it elapses, `on_expiry` runs once unless [`QuitGate::finish`] ran
    /// first. The thread is short-lived and holds no `AppHandle` beyond what `on_expiry` captures.
    pub fn arm_bound(self: &Arc<Self>, on_expiry: impl FnOnce() + Send + 'static) {
        let Some(bound) = self.bound else {
            return;
        };
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let gate = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("rk-shell-quit-bound".into())
            .spawn(move || {
                std::thread::sleep(bound);
                if gate.epoch.load(Ordering::SeqCst) == epoch && gate.draining() {
                    gate.draining.store(false, Ordering::SeqCst);
                    on_expiry();
                }
            });
        if spawned.is_err() {
            // No thread, no bound: do not leave the app waiting on a renderer. The caller's
            // closure was moved into the failed spawn, so clear the drain and let a retry exit.
            self.draining.store(false, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    #[test]
    fn a_gate_without_a_bound_quits_at_once_as_before() {
        let gate = QuitGate::new(None);
        let exiting = AtomicBool::new(false);
        assert!(!gate.enabled());
        assert_eq!(gate.request(&exiting, true), QuitStep::ExitNow);
        // Never latches into a draining state it was not asked for.
        assert_eq!(gate.request(&exiting, true), QuitStep::ExitNow);
    }

    #[test]
    fn an_enabled_gate_drains_once_and_coalesces_repeat_requests() {
        let gate = QuitGate::new(Some(Duration::from_secs(3)));
        let exiting = AtomicBool::new(false);
        assert_eq!(gate.request(&exiting, true), QuitStep::Drain);
        // Tray Quit, Cmd+Q and a window close arriving while the renderer drains.
        assert_eq!(gate.request(&exiting, true), QuitStep::AlreadyDraining);
        assert_eq!(gate.request(&exiting, true), QuitStep::AlreadyDraining);
    }

    /// `ExitRequested` as `lifecycle::run_event` decides it. `page_answers` stands in for
    /// `start_drain` reaching the page.
    fn exit_requested(
        gate: &QuitGate,
        exiting: &AtomicBool,
        restart_exit: bool,
        renderer_alive: bool,
        page_answers: bool,
    ) -> ExitStep {
        let step = gate.request_exit(restart_exit, exiting, renderer_alive);
        let started = step == QuitStep::Drain && page_answers;
        gate.exit_step(step, started, restart_exit, exiting)
    }

    /// An update restart asked for with the drain on, up to the running drain.
    fn draining_for_restart() -> (QuitGate, AtomicBool) {
        let gate = QuitGate::new(Some(Duration::from_secs(3)));
        let exiting = AtomicBool::new(false);
        gate.restart_on_quit();
        assert_eq!(gate.request(&exiting, true), QuitStep::Drain);
        (gate, exiting)
    }

    /// `lifecycle::finish_quit` up to the quit decision.
    fn renderer_finishes(gate: &QuitGate, exiting: &AtomicBool) -> QuitAction {
        exiting.store(true, Ordering::SeqCst);
        gate.finish();
        gate.quit_action()
    }

    #[test]
    fn a_wanted_restart_happens_once_when_the_renderer_finishes() {
        let (gate, exiting) = draining_for_restart();
        assert_eq!(renderer_finishes(&gate, &exiting), QuitAction::Restart);
        assert_ne!(gate.quit_action(), QuitAction::Restart);
    }

    #[test]
    fn the_last_window_closing_during_the_drain_still_restarts() {
        let (gate, exiting) = draining_for_restart();
        assert_eq!(
            exit_requested(&gate, &exiting, false, false, false),
            ExitStep::HoldAndRestart
        );
        assert!(exiting.load(Ordering::SeqCst));
        assert!(!gate.draining());
        // The restart is taken: the bound firing late neither restarts again nor exits.
        assert_eq!(gate.quit_action(), QuitAction::Nothing);
    }

    #[test]
    fn a_wanted_restart_is_not_lost_when_the_page_cannot_be_asked() {
        let gate = QuitGate::new(Some(Duration::from_secs(3)));
        let exiting = AtomicBool::new(false);
        gate.restart_on_quit();
        assert_eq!(
            exit_requested(&gate, &exiting, false, true, false),
            ExitStep::HoldAndRestart
        );
    }

    #[test]
    fn a_second_quit_after_the_restart_began_does_not_exit() {
        let (gate, exiting) = draining_for_restart();
        assert_eq!(renderer_finishes(&gate, &exiting), QuitAction::Restart);
        assert_eq!(gate.quit_action(), QuitAction::Nothing);
    }

    #[test]
    fn a_plain_exit_before_the_begun_restart_is_queued_is_held() {
        let (gate, exiting) = draining_for_restart();
        assert_eq!(renderer_finishes(&gate, &exiting), QuitAction::Restart);
        assert_eq!(
            exit_requested(&gate, &exiting, false, true, true),
            ExitStep::HoldAndRestart
        );
    }

    #[test]
    fn the_restart_exit_always_proceeds() {
        let (gate, exiting) = draining_for_restart();
        assert_eq!(renderer_finishes(&gate, &exiting), QuitAction::Restart);
        assert_eq!(
            exit_requested(&gate, &exiting, true, true, true),
            ExitStep::Proceed
        );
        // Tauri cannot hold a restart exit: no drain starts for one, even before `exiting` is set.
        let fresh = QuitGate::new(Some(Duration::from_secs(3)));
        let not_exiting = AtomicBool::new(false);
        fresh.restart_on_quit();
        assert_eq!(
            exit_requested(&fresh, &not_exiting, true, true, true),
            ExitStep::Proceed
        );
        assert!(!fresh.draining());
        assert!(not_exiting.load(Ordering::SeqCst));
    }

    #[test]
    fn with_no_restart_wanted_the_exit_decisions_are_unchanged() {
        let gate = QuitGate::new(Some(Duration::from_secs(3)));
        let exiting = AtomicBool::new(false);
        assert_eq!(
            exit_requested(&gate, &exiting, false, true, true),
            ExitStep::KeepForDrain
        );
        assert_eq!(
            exit_requested(&gate, &exiting, false, true, true),
            ExitStep::AlreadyDraining
        );
        assert!(!exiting.load(Ordering::SeqCst));
        assert_eq!(renderer_finishes(&gate, &exiting), QuitAction::Exit);
        assert_eq!(
            exit_requested(&gate, &exiting, false, true, true),
            ExitStep::Proceed
        );

        // Drain off, already exiting, no renderer, and a page that cannot be asked.
        for (bound, is_exiting, alive, answers) in [
            (None, false, true, true),
            (Some(Duration::from_secs(3)), true, true, true),
            (Some(Duration::from_secs(3)), false, false, true),
            (Some(Duration::from_secs(3)), false, true, false),
        ] {
            let gate = QuitGate::new(bound);
            let exiting = AtomicBool::new(is_exiting);
            assert_eq!(
                exit_requested(&gate, &exiting, false, alive, answers),
                ExitStep::Proceed
            );
            assert!(exiting.load(Ordering::SeqCst));
            assert!(!gate.draining());
        }
    }

    #[test]
    fn once_exiting_is_set_the_exit_path_never_prompts_again() {
        let gate = QuitGate::new(Some(Duration::from_secs(3)));
        let exiting = AtomicBool::new(false);
        assert_eq!(gate.request(&exiting, true), QuitStep::Drain);
        // rk_shell_finish_quit sets exiting, then app.exit(0) raises ExitRequested again.
        exiting.store(true, Ordering::SeqCst);
        assert_eq!(gate.request(&exiting, true), QuitStep::ExitNow);
        // Also when no drain was ever in progress.
        let fresh = QuitGate::new(Some(Duration::from_secs(3)));
        assert_eq!(fresh.request(&exiting, true), QuitStep::ExitNow);
    }

    #[test]
    fn a_user_quit_drops_only_a_relaunch_whose_exit_the_app_cancelled() {
        let gate = QuitGate::new(Some(Duration::from_secs(3)));
        let exiting = AtomicBool::new(false);
        let waiting = || gate.relaunch.0.lock().unwrap().is_some();
        gate.defer_relaunch(|| {});
        gate.user_quit();
        assert!(waiting(), "before the drain");
        assert_eq!(gate.request(&exiting, true), QuitStep::Drain);
        gate.user_quit();
        assert!(waiting(), "during the drain");
        exiting.store(true, Ordering::SeqCst);
        gate.finish();
        gate.user_quit();
        assert!(waiting(), "after the drain, before the exit");

        // The shell lets the exit through and the app holds it: the next Quit is only a quit.
        let step = gate.request_exit(false, &exiting, true);
        assert_eq!(
            gate.exit_step(step, false, false, &exiting),
            ExitStep::Proceed
        );
        gate.user_quit();
        assert!(!waiting(), "after a cancelled exit");
    }

    #[test]
    fn an_exit_long_after_the_relaunch_was_asked_for_does_not_relaunch() {
        let gate = QuitGate::new(Some(Duration::from_secs(3)));
        gate.defer_relaunch(|| {});
        let later = Instant::now() + Duration::from_secs(3) + RELAUNCH_GRACE * 2;
        assert!(gate.take_relaunch(later).is_none());
    }

    #[test]
    fn with_no_renderer_left_there_is_nobody_to_drain() {
        let gate = QuitGate::new(Some(Duration::from_secs(3)));
        let exiting = AtomicBool::new(false);
        assert_eq!(gate.request(&exiting, false), QuitStep::ExitNow);
    }

    #[test]
    fn the_bound_is_kept_up_to_a_ceiling_and_none_means_no_bound() {
        assert_eq!(
            QuitGate::new(Some(Duration::from_secs(7))).bound(),
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            QuitGate::new(Some(Duration::from_secs(86_400))).bound(),
            Some(MAX_QUIT_DRAIN_BOUND)
        );
        assert_eq!(QuitGate::new(None).bound(), None);
    }

    #[test]
    fn the_bound_exits_the_app_when_the_renderer_never_finishes() {
        let gate = Arc::new(QuitGate::new(Some(Duration::from_millis(40))));
        let exiting = AtomicBool::new(false);
        assert_eq!(gate.request(&exiting, true), QuitStep::Drain);
        let (tx, rx) = mpsc::channel();
        gate.arm_bound(move || tx.send(()).unwrap());
        rx.recv_timeout(Duration::from_secs(5))
            .expect("the host must exit after its own bound");
        // One expiry per drain.
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
    }

    #[test]
    fn finishing_before_the_bound_cancels_the_forced_exit() {
        let gate = Arc::new(QuitGate::new(Some(Duration::from_millis(120))));
        let exiting = AtomicBool::new(false);
        assert_eq!(gate.request(&exiting, true), QuitStep::Drain);
        let (tx, rx) = mpsc::channel();
        gate.arm_bound(move || tx.send(()).unwrap());
        gate.finish();
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
    }
}
