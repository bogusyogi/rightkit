//! The refresh tick of the docked windows ([`crate::dock`]): the timer, what one tick does in
//! order, and the survey thread that reads the machine and looks for windows covering a panel.

use crate::dock::{self, DockHost};
use crate::monitors::{self, DpiMode};
use crate::panels::Bounds;
use crate::survey;
use rightkit_win_ui::event::post_message_or_report;
use rightkit_win_ui::raii::{hwnd_from_key, hwnd_key};
use rightkit_win_ui::timer;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use windows::Win32::Foundation::HWND;

/// What the tick needs from the host.
pub trait TickHost: DockHost + 'static {
    /// One reading of the machine.
    type Sample: Send + 'static;
    /// Takes a reading, on the survey thread.
    fn sample(&self) -> Self::Sample;
    /// Keeps a reading for the next drawing.
    fn keep(&self, sample: Self::Sample);
    /// Runs one look for a covering window, so the host can time it. Survey thread.
    fn scanned(&self, scan: impl FnOnce() -> bool) -> bool;
    /// Whether a window of another program covers the whole monitor. Survey thread.
    fn covered(&self, bounds: Bounds, own: &[isize]) -> bool;
    /// What covers a shown panel. Survey thread.
    fn covering(&self, key: isize, own: &[isize]) -> Option<String>;
    /// Checks that the host's input hooks are still installed.
    fn check_input(&self);
    /// A tick is over.
    fn ticked(&self);
}

struct Worker<H> {
    controller: AtomicIsize,
    message: u32,
    /// Whether window coordinates of every monitor can be compared.
    comparable: AtomicBool,
    host: PhantomData<fn() -> H>,
}

impl<H: TickHost> survey::Host for Worker<H> {
    type Sample = H::Sample;

    fn sample(&self) -> H::Sample {
        H::HOST.sample()
    }

    fn fullscreen(&self, bounds: Bounds, own: &[isize]) -> bool {
        H::HOST.scanned(|| self.comparable.load(Ordering::Relaxed) && H::HOST.covered(bounds, own))
    }

    fn cover(&self, key: isize, own: &[isize]) -> Option<String> {
        H::HOST.covering(key, own)
    }

    fn surveyed(&self) {
        post_message_or_report(
            self.controller.load(Ordering::Relaxed),
            self.message,
            "panel_survey",
        );
    }
}

/// The host's one tick, kept in a `static`.
pub struct Tick<H: TickHost> {
    survey: survey::Survey<Worker<H>>,
    interval: timer::Interval,
}

impl<H: TickHost> Tick<H> {
    /// `surveyed` is the message posted to the controller window when a survey is ready, for
    /// which the host calls [`Tick::surveyed`].
    pub const fn new(surveyed: u32) -> Self {
        Self {
            survey: survey::Survey::new(Worker {
                controller: AtomicIsize::new(0),
                message: surveyed,
                comparable: AtomicBool::new(false),
                host: PhantomData,
            }),
            interval: timer::Interval::new(),
        }
    }

    /// Declares the process aware of per-monitor DPI, and remembers whether a full-screen check
    /// can be trusted.
    pub fn configure_dpi(&self) {
        let mode = monitors::configure_dpi_awareness(H::LAST_ERROR);
        if mode == DpiMode::PerMonitorV2 {
            self.survey.host.comparable.store(true, Ordering::Relaxed);
        }
        (H::LOG)("info", "dpi_mode", &[("mode", mode.as_str())]);
    }

    /// Sets the refresh timer of the controller window to `ms`; true while shutting down.
    pub fn arm(&self, controller: HWND, ms: u32) -> bool {
        let shutting_down = H::HOST.state(|dock, _| dock.shutting_down);
        shutting_down
            || self
                .interval
                .arm(controller, H::REFRESH_TIMER, ms, "arm_timer")
    }

    /// Starts the survey thread.
    pub fn start(&'static self, controller: HWND) {
        self.survey
            .host
            .controller
            .store(hwnd_key(controller), Ordering::Relaxed);
        if let Err(error) = self.survey.start() {
            (H::LOG)(
                "info",
                "panel_survey_thread_failed",
                &[("reason", error.to_string().as_str())],
            );
        }
    }

    /// Redraws the panels, with `sample` when there is a new one; answers the next interval.
    pub fn refresh(&self, sample: Option<H::Sample>) -> u32 {
        if let Some(sample) = sample {
            H::HOST.keep(sample);
        }
        dock::refresh(&H::HOST)
    }

    /// [`Tick::refresh`] and the timer set to what it answers.
    pub fn refresh_and_arm(&self, controller: HWND, sample: Option<H::Sample>) {
        let interval = self.refresh(sample);
        self.arm(controller, interval);
    }

    /// The refresh timer fired: retry a failed reconcile, follow the foreground window, check
    /// the input hooks, then ask for a survey, or redraw now without a survey thread.
    pub fn timer(&self, controller: HWND) {
        let (down, retry) = H::HOST.state(|dock, _| (dock.shutting_down, dock.retry));
        if down {
            return;
        }
        let host = H::HOST;
        if retry {
            dock::reconcile(&host);
        }
        dock::follow_foreground(&host);
        host.check_input();
        let request = H::HOST
            .state(|dock, _| survey::Request::new(dock.surroundings(), dock.card.window_key()));
        if !self.survey.ask(request) {
            self.refresh_and_arm(controller, None);
        }
        H::HOST.ticked();
    }

    /// The survey's message arrived.
    pub fn surveyed(&self) {
        if H::HOST.state(|dock, _| dock.shutting_down) {
            return;
        }
        let controller = hwnd_from_key(self.survey.host.controller.load(Ordering::Relaxed));
        self.refresh_and_arm(controller, self.survey.take_sample());
    }

    /// What the last survey found around a panel, for [`DockHost::survey`].
    pub fn found(&self, key: isize, bounds: Bounds, own: &[isize]) -> survey::Found {
        self.survey.found(key, bounds, own)
    }
}
