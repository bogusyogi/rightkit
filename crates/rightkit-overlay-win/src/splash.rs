//! A native splash card in a layered window: centred on the primary monitor, drawn by the app, with a
//! stepping loader, hover and click regions, and a shrink into a target rectangle when it retires.
//!
//! The app supplies its state ([`SplashModel`]), its drawing ([`SplashLook`]) and what a poll or a
//! click does ([`SplashActions`]). [`SplashHost`] owns the window, the ticker thread and the order of
//! retirement: shrink, hide, run the closures waiting for the close, join the window's thread.

use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::display_color::DisplayTransform;
use crate::{
    device_size, scale_for_dpi, Animation, Easing, FrameInfo, HitRegion, OverlayConfig,
    OverlayEvent, OverlayHandle, OverlayWindow, PaintCtx, Painter, Rect,
};

const SECOND: Duration = Duration::from_secs(1);

/// The card's size and timing. Sizes are logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct SplashSpec {
    /// The window's name.
    pub name: &'static str,
    pub width: f64,
    pub height: f64,
    /// Room around the card for its shadow.
    pub margin: f64,
    /// Time between loader steps.
    pub step: Duration,
    /// How long each step animates.
    pub step_transition_ms: u32,
    /// Time between [`SplashActions::poll`] calls. The first runs at once.
    pub poll: Duration,
    pub shrink_steps: u32,
    pub shrink_frame: Duration,
    /// Reports what the host did, for the app's log.
    pub on_event: fn(SplashEvent),
}

/// What a [`SplashHost`] reports.
#[derive(Clone, Debug, PartialEq)]
pub enum SplashEvent {
    /// The card is up. `x` and `y` are its physical top left.
    Shown {
        x: f64,
        y: f64,
        scale: f64,
        colour_managed: bool,
    },
    /// The window is hidden and `waiting` closures are about to run.
    Retired { waiting: usize },
    /// `stage` is `open`, `retire` or `close`.
    Failed { stage: &'static str, error: String },
}

impl SplashEvent {
    /// The event's log name and detail line.
    pub fn log_line(&self) -> (&'static str, String) {
        match self {
            SplashEvent::Shown {
                x,
                y,
                scale,
                colour_managed,
            } => (
                "splash_native_shown",
                format!("x={x} y={y} scale={scale} colour_managed={colour_managed}"),
            ),
            SplashEvent::Retired { waiting } => {
                ("splash_native_retired", format!("waiting={waiting}"))
            }
            SplashEvent::Failed { stage, error } => (
                "splash_native_error",
                format!("stage={stage} error={error}"),
            ),
        }
    }
}

/// The card's state. Every call runs under the host's lock, so none may block.
pub trait SplashModel: Send + 'static {
    /// A snapshot for drawing.
    type View;

    fn view(&self) -> Self::View;
    /// The loader moves one step.
    fn step(&mut self);
    /// Called once a second; `true` repaints.
    fn second(&mut self) -> bool;
    /// Changes whenever [`Self::regions`] would answer differently.
    fn layout_key(&self) -> u64;
    /// The clickable regions, relative to the card's top left.
    fn regions(measure: &mut PaintCtx, view: &Self::View) -> Vec<HitRegion>;
    fn hover(&self) -> Option<u32>;
    fn set_hover(&mut self, region: Option<u32>);
}

/// Draws a view with the card's top left at (`x`, `y`), including its shadow in the margin.
pub trait SplashLook<V>: Send + 'static {
    fn draw(&mut self, ctx: &mut PaintCtx, view: &V, x: f32, y: f32);
}

/// The app's side effects, called on the ticker thread with no lock held. A slow action belongs on
/// a thread of its own: the loader waits for these calls.
pub trait SplashActions<M: SplashModel>: Send + 'static {
    /// Called every [`SplashSpec::poll`].
    fn poll(&mut self, splash: &SplashHandle<M>);
    /// Called on every pass of the ticker.
    fn tick(&mut self, _splash: &SplashHandle<M>) {}
    /// A region was clicked.
    fn click(&mut self, region: u32, splash: &SplashHandle<M>);
}

/// Everything [`SplashHost::show`] needs to open one card.
pub struct SplashParts<M: SplashModel> {
    pub spec: SplashSpec,
    pub model: M,
    pub look: Box<dyn SplashLook<M::View>>,
    pub actions: Box<dyn SplashActions<M>>,
    /// The monitor's colour transform, when it needs one.
    pub color: Option<DisplayTransform>,
}

struct Shared<M> {
    model: M,
    shrinking: bool,
    closed: bool,
}

type SharedRef<M> = Arc<(Mutex<Shared<M>>, Condvar)>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Changes the card's state from any thread. Holding one does not keep the card open.
pub struct SplashHandle<M> {
    overlay: OverlayHandle,
    shared: SharedRef<M>,
}

impl<M> Clone for SplashHandle<M> {
    fn clone(&self) -> Self {
        Self {
            overlay: self.overlay.clone(),
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<M> SplashHandle<M> {
    /// Runs `change` on the state under the lock. Call [`Self::invalidate`] when it should show.
    pub fn update<R>(&self, change: impl FnOnce(&mut M) -> R) -> R {
        change(&mut lock(&self.shared.0).model)
    }

    pub fn invalidate(&self) {
        self.overlay.invalidate();
    }

    /// Runs `work` on a thread of its own, then `apply` on the state under the lock, and repaints
    /// when `apply` returns `true`. An `Err` means the thread did not start.
    pub fn spawn_change<T: 'static>(
        &self,
        thread_name: &str,
        work: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut M, T) -> bool + Send + 'static,
    ) -> std::io::Result<()>
    where
        M: Send + 'static,
    {
        let splash = self.clone();
        std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || {
                let value = work();
                if splash.update(|state| apply(state, value)) {
                    splash.invalidate();
                }
            })
            .map(drop)
    }
}

struct Live<M> {
    window: OverlayWindow,
    splash: SplashHandle<M>,
    spec: SplashSpec,
    origin: (f64, f64),
    scale: f64,
    retiring: bool,
    after_close: Vec<Box<dyn FnOnce() + Send>>,
}

/// At most one card at a time. Made for a `static`.
pub struct SplashHost<M> {
    live: Mutex<Option<Live<M>>>,
}

impl<M> Default for SplashHost<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M> SplashHost<M> {
    pub const fn new() -> Self {
        Self {
            live: Mutex::new(None),
        }
    }

    pub fn is_present(&self) -> bool {
        lock(&self.live).is_some()
    }

    /// Runs `then` after the card has closed, or now when there is none.
    pub fn when_closed(&self, then: impl FnOnce() + Send + 'static) {
        let mut slot = lock(&self.live);
        match slot.as_mut() {
            Some(live) => live.after_close.push(Box::new(then)),
            None => {
                drop(slot);
                then();
            }
        }
    }

    fn close(&self) {
        let Some(live) = lock(&self.live).take() else {
            return;
        };
        let report = live.spec.on_event;
        live.splash.overlay.hide();
        let owner = live.window.close_into_join_handle();
        report(SplashEvent::Retired {
            waiting: live.after_close.len(),
        });
        for then in live.after_close {
            then();
        }
        if owner.join().is_err() {
            report(SplashEvent::Failed {
                stage: "close",
                error: "owner_thread_panicked".to_string(),
            });
        }
    }
}

impl<M: SplashModel> SplashHost<M> {
    /// Opens the card made by `parts`, which runs only when none is up. `false` when it could not
    /// open; the reason goes to [`SplashSpec::on_event`].
    pub fn show(&self, parts: impl FnOnce() -> SplashParts<M>) -> bool {
        let mut slot = lock(&self.live);
        if slot.is_some() {
            return true;
        }
        let parts = parts();
        let report = parts.spec.on_event;
        let colour_managed = parts.color.is_some();
        match open(parts) {
            Ok(live) => {
                report(SplashEvent::Shown {
                    x: live.origin.0,
                    y: live.origin.1,
                    scale: live.scale,
                    colour_managed,
                });
                *slot = Some(live);
                true
            }
            Err(error) => {
                report(SplashEvent::Failed {
                    stage: "open",
                    error,
                });
                false
            }
        }
    }

    /// Shrinks the card into `target` (`[x, y, width, height]`, physical pixels), closes it, then
    /// runs `then`. Without a usable target it closes at once; with no card `then` runs now. A second
    /// call while it retires only adds its `then`.
    pub fn retire_then(
        &'static self,
        target: Option<[f64; 4]>,
        then: impl FnOnce() + Send + 'static,
    ) {
        let mut slot = lock(&self.live);
        let Some(live) = slot.as_mut() else {
            drop(slot);
            then();
            return;
        };
        live.after_close.push(Box::new(then));
        if live.retiring {
            return;
        }
        live.retiring = true;
        let splash = live.splash.clone();
        let (spec, origin, scale) = (live.spec, live.origin, live.scale);
        drop(slot);
        let spawned = std::thread::Builder::new()
            .name("splash-retire".into())
            .spawn(move || {
                if let Some(target) = usable_target(target) {
                    shrink(&splash, &spec, origin, scale, target);
                }
                self.close();
            });
        if let Err(error) = spawned {
            (spec.on_event)(SplashEvent::Failed {
                stage: "retire",
                error: error.to_string(),
            });
            self.close();
        }
    }
}

#[cfg(windows)]
fn primary_monitor() -> Result<(f64, [f64; 4]), String> {
    let monitor = rightkit_overlay::windows::monitor_at(0, 0)
        .ok_or_else(|| "no primary monitor".to_string())?;
    let work = monitor.work;
    Ok((
        monitor.scale(),
        [work.left, work.top, work.right, work.bottom],
    ))
}

#[cfg(not(windows))]
fn primary_monitor() -> Result<(f64, [f64; 4]), String> {
    Err(crate::OverlayError::Unsupported.to_string())
}

fn open<M: SplashModel>(parts: SplashParts<M>) -> Result<Live<M>, String> {
    let SplashParts {
        spec,
        model,
        look,
        actions,
        color,
    } = parts;
    let (scale, work) = primary_monitor()?;
    let origin = centred(
        work,
        f64::from(device_size(spec.width, scale)),
        f64::from(device_size(spec.height, scale)),
    );
    let window =
        OverlayWindow::create(OverlayConfig::passive(spec.name)).map_err(|e| e.to_string())?;
    let overlay = window.handle();
    let shared = Arc::new((
        Mutex::new(Shared {
            model,
            shrinking: false,
            closed: false,
        }),
        Condvar::new(),
    ));
    overlay.set_work_area_clamp(false);
    overlay.set_frame(Rect {
        x: origin.0 - spec.margin * scale,
        y: origin.1 - spec.margin * scale,
        width: spec.width + 2.0 * spec.margin,
        height: spec.height + 2.0 * spec.margin,
    });
    overlay.set_painter(Box::new(SplashPainter {
        shared: Arc::clone(&shared),
        spec,
        look,
        color,
        snapshot: None,
    }));
    let splash = SplashHandle { overlay, shared };
    let ticker = splash.clone();
    std::thread::Builder::new()
        .name("splash-ticker".into())
        .spawn(move || run_ticker(&ticker, &spec, scale, actions))
        .map_err(|e| format!("ticker thread: {e}"))?;
    splash.overlay.show();
    Ok(Live {
        window,
        splash,
        spec,
        origin,
        scale,
        retiring: false,
        after_close: Vec::new(),
    })
}

/// The top left that centres a `w` by `h` card in a work area `[left, top, right, bottom]`.
fn centred(work: [f64; 4], w: f64, h: f64) -> (f64, f64) {
    let [left, top, right, bottom] = work;
    (
        ((right - left - w) / 2.0).trunc() + left,
        ((bottom - top - h) / 2.0).trunc() + top,
    )
}

fn usable_target(target: Option<[f64; 4]>) -> Option<[f64; 4]> {
    target.filter(|t| t.iter().all(|v| v.is_finite()) && t[2] > 0.0 && t[3] > 0.0)
}

/// The window frame at progress `t` (`0.0..=1.0`, quadratic ease-in) from the card at `origin` to
/// `target`, with the margin scaled along.
fn shrink_frame(
    spec: &SplashSpec,
    origin: (f64, f64),
    scale: f64,
    target: [f64; 4],
    t: f64,
) -> Rect {
    let t = (t * t).clamp(0.0, 1.0);
    let lerp = |a: f64, b: f64| a + (b - a) * t;
    let [tx, ty, tw, th] = target;
    let (sw, sh) = (spec.width * scale, spec.height * scale);
    let (w, h) = (lerp(sw, tw).max(1.0), lerp(sh, th).max(1.0));
    let margin = spec.margin * scale;
    let (mx, my) = (margin * w / sw, margin * h / sh);
    Rect {
        x: lerp(origin.0, tx) - mx,
        y: lerp(origin.1, ty) - my,
        width: (w + 2.0 * mx) / scale,
        height: (h + 2.0 * my) / scale,
    }
}

fn shrink<M>(
    splash: &SplashHandle<M>,
    spec: &SplashSpec,
    origin: (f64, f64),
    scale: f64,
    target: [f64; 4],
) {
    let started = Instant::now();
    let mut s = lock(&splash.shared.0);
    s.shrinking = true;
    for i in 1..=spec.shrink_steps {
        if s.closed {
            return;
        }
        let t = f64::from(i) / f64::from(spec.shrink_steps);
        splash
            .overlay
            .set_frame(shrink_frame(spec, origin, scale, target, t));
        let deadline = started + spec.shrink_frame * i;
        while !s.closed {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            s = match splash.shared.1.wait_timeout(s, left) {
                Ok((s, _)) => s,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }
}

struct SplashPainter<M: SplashModel> {
    shared: SharedRef<M>,
    spec: SplashSpec,
    look: Box<dyn SplashLook<M::View>>,
    color: Option<DisplayTransform>,
    snapshot: Option<(Vec<u32>, u32, u32)>,
}

impl<M: SplashModel> SplashPainter<M> {
    fn draw(&mut self, ctx: &mut PaintCtx, view: &M::View) {
        let margin = self.spec.margin as f32;
        self.look.draw(ctx, view, margin, margin);
        if let Some(color) = &self.color {
            color.apply(ctx.pixels_mut());
        }
    }
}

impl<M: SplashModel> Painter for SplashPainter<M> {
    fn paint(&mut self, ctx: &mut PaintCtx, frame: FrameInfo) {
        let (view, shrinking) = {
            let shared = lock(&self.shared.0);
            (shared.model.view(), shared.shrinking)
        };
        if !shrinking {
            self.draw(ctx, &view);
            return;
        }
        if self.snapshot.is_none() {
            let scale = f64::from(scale_for_dpi(frame.dpi));
            let full = |size: f64| device_size(size + 2.0 * self.spec.margin, scale).unsigned_abs();
            let (w, h) = (full(self.spec.width), full(self.spec.height));
            let mut card = PaintCtx::offscreen(w, h, frame.dpi);
            self.draw(&mut card, &view);
            self.snapshot = Some((card.pixels().to_vec(), w, h));
        }
        if let Some((pixels, w, h)) = &self.snapshot {
            ctx.blit_premultiplied(
                pixels,
                *w,
                *h,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: f64::from(frame.size.width),
                    height: f64::from(frame.size.height),
                },
            );
        }
    }
}

/// Whether `next` is due at `now`; moves it past `now` in whole periods when it is.
fn due(next: &mut Instant, every: Duration, now: Instant) -> bool {
    if now < *next {
        return false;
    }
    let every = every.max(Duration::from_millis(1));
    while *next <= now {
        *next += every;
    }
    true
}

fn run_ticker<M: SplashModel>(
    splash: &SplashHandle<M>,
    spec: &SplashSpec,
    scale: f64,
    mut actions: Box<dyn SplashActions<M>>,
) {
    let events = splash.overlay.events();
    let start = Instant::now();
    let (mut next_step, mut next_second, mut next_poll) =
        (start + spec.step, start + SECOND, start);
    let mut regions_for = None;
    let animate = || {
        splash
            .overlay
            .animate(Animation::once(spec.step_transition_ms, Easing::Linear));
    };
    animate();
    loop {
        let now = Instant::now();
        if due(&mut next_step, spec.step, now) {
            splash.update(M::step);
            animate();
        }
        if due(&mut next_poll, spec.poll, now) {
            actions.poll(splash);
        }
        let mut repaint = due(&mut next_second, SECOND, now) && splash.update(M::second);
        actions.tick(splash);
        let key = splash.update(|m| m.layout_key());
        if regions_for != Some(key) {
            regions_for = Some(key);
            update_regions(splash, spec, scale);
            repaint = true;
        }
        if repaint {
            splash.invalidate();
        }

        let wake = next_step.min(next_second).min(next_poll);
        match events.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(OverlayEvent::HoverEnter(id)) => {
                splash.update(|m| m.set_hover(Some(id)));
                splash.invalidate();
            }
            Ok(OverlayEvent::HoverLeave(id)) => {
                splash.update(|m| {
                    if m.hover() == Some(id) {
                        m.set_hover(None);
                    }
                });
                splash.invalidate();
            }
            Ok(OverlayEvent::Click(id)) => actions.click(id, splash),
            Ok(OverlayEvent::Closed) | Err(RecvTimeoutError::Disconnected) => {
                lock(&splash.shared.0).closed = true;
                splash.shared.1.notify_all();
                return;
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn update_regions<M: SplashModel>(splash: &SplashHandle<M>, spec: &SplashSpec, scale: f64) {
    let view = splash.update(|m| m.view());
    let mut measure = PaintCtx::offscreen(1, 1, (scale * 96.0).round() as u32);
    let regions = M::regions(&mut measure, &view);
    splash.update(|m| {
        if m.hover()
            .is_some_and(|id| !regions.iter().any(|r| r.id == id))
        {
            m.set_hover(None);
        }
    });
    splash
        .overlay
        .set_hit_regions(offset_regions(regions, spec.margin));
}

fn offset_regions(regions: Vec<HitRegion>, margin: f64) -> Vec<HitRegion> {
    regions
        .into_iter()
        .map(|r| HitRegion {
            id: r.id,
            rect: Rect {
                x: r.rect.x + margin,
                y: r.rect.y + margin,
                width: r.rect.width,
                height: r.rect.height,
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn events_keep_their_log_names_and_details() {
        let line = |event: super::SplashEvent| event.log_line();
        assert_eq!(
            line(super::SplashEvent::Shown {
                x: 1.0,
                y: 2.0,
                scale: 1.5,
                colour_managed: true,
            }),
            (
                "splash_native_shown",
                "x=1 y=2 scale=1.5 colour_managed=true".to_string()
            )
        );
        assert_eq!(
            line(super::SplashEvent::Retired { waiting: 3 }),
            ("splash_native_retired", "waiting=3".to_string())
        );
        assert_eq!(
            line(super::SplashEvent::Failed {
                stage: "open",
                error: "gone".to_string(),
            }),
            ("splash_native_error", "stage=open error=gone".to_string())
        );
    }

    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const SPEC: SplashSpec = SplashSpec {
        name: "Test splash",
        width: 300.0,
        height: 200.0,
        margin: 20.0,
        step: Duration::from_millis(260),
        step_transition_ms: 180,
        poll: Duration::from_secs(2),
        shrink_steps: 16,
        shrink_frame: Duration::from_millis(14),
        on_event: |_| {},
    };

    #[test]
    fn the_card_is_centred_in_a_work_area_that_does_not_start_at_zero() {
        assert_eq!(
            centred([100.0, 40.0, 1100.0, 841.0], 300.0, 200.0),
            (450.0, 340.0)
        );
    }

    #[test]
    fn only_a_finite_target_with_a_size_is_shrunk_into() {
        let good = [1.0, 2.0, 30.0, 4.0];
        assert_eq!(usable_target(Some(good)), Some(good));
        for bad in [
            [f64::NAN, 2.0, 30.0, 4.0],
            [1.0, 2.0, 0.0, 4.0],
            [1.0, 2.0, 30.0, -4.0],
        ] {
            assert_eq!(usable_target(Some(bad)), None);
        }
        assert_eq!(usable_target(None), None);
    }

    #[test]
    fn the_shrink_starts_on_the_card_and_ends_on_the_target_with_a_scaled_margin() {
        let (origin, target) = ((500.0, 300.0), [900.0, 1000.0, 60.0, 20.0]);
        let first = shrink_frame(&SPEC, origin, 2.0, target, 0.0);
        assert_eq!(
            (first.x, first.y, first.width, first.height),
            (460.0, 260.0, 340.0, 240.0)
        );
        let last = shrink_frame(&SPEC, origin, 2.0, target, 1.0);
        assert_eq!((last.x, last.y), (896.0, 998.0));
        assert_eq!((last.width * 2.0, last.height * 2.0), (68.0, 24.0));
        let half = shrink_frame(&SPEC, origin, 2.0, target, 0.5);
        assert!(half.width > (first.width + last.width) / 2.0);
    }

    #[test]
    fn a_late_tick_runs_once_and_keeps_its_rhythm() {
        let start = Instant::now();
        let every = Duration::from_millis(100);
        let mut next = start + every;
        assert!(!due(&mut next, every, start));
        assert!(due(&mut next, every, start + Duration::from_millis(350)));
        assert_eq!(next, start + Duration::from_millis(400));
        assert!(due(
            &mut next,
            Duration::ZERO,
            start + Duration::from_millis(400)
        ));
    }

    #[test]
    fn with_no_card_a_waiting_closure_runs_at_once() {
        static HOST: SplashHost<()> = SplashHost::new();
        static RAN: AtomicUsize = AtomicUsize::new(0);
        HOST.when_closed(|| {
            RAN.fetch_add(1, Ordering::SeqCst);
        });
        HOST.close();
        assert_eq!(RAN.load(Ordering::SeqCst), 1);
        assert!(!HOST.is_present());
    }

    #[test]
    fn regions_move_into_the_window_by_the_margin() {
        let rect = Rect {
            x: 5.0,
            y: 6.0,
            width: 7.0,
            height: 8.0,
        };
        let moved = offset_regions(vec![HitRegion { id: 3, rect }], 20.0);
        assert_eq!(
            (moved[0].id, moved[0].rect.x, moved[0].rect.y),
            (3, 25.0, 26.0)
        );
        assert_eq!((moved[0].rect.width, moved[0].rect.height), (7.0, 8.0));
    }
}
