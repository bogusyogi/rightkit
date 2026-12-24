//! The state of a stalled-aware splash card, ready for [`SplashHost`](crate::splash::SplashHost):
//! the looping loader, the stall flag, a status note from a background action, the hovered button
//! and a wallpaper loaded once. The app gives its buttons, image type, clock text, button
//! rectangles, stages and every label ([`SplashCard`]).

use std::sync::Arc;

use crate::splash::{SplashActions, SplashEvent, SplashHandle, SplashModel};
use crate::splash_progress::SplashProgress;
use crate::{HitRegion, PaintCtx, Rect};

/// What one app's card is made of.
pub trait SplashCard: 'static {
    type Button: Copy + Send + 'static;
    type Image: Send + Sync + 'static;
    /// The region id of a button.
    fn region(button: Self::Button) -> u32;
    fn button(region: u32) -> Option<Self::Button>;
    /// The clock text the card shows now: time and date.
    fn clock() -> (String, String);
    /// The buttons on the card for this view, relative to the card's top left.
    fn button_rects(measure: &mut PaintCtx, view: &CardView<Self>) -> Vec<(Self::Button, Rect)>;
}

/// The snapshot the app draws.
pub struct CardView<C: SplashCard + ?Sized> {
    pub step: usize,
    pub prev_step: usize,
    pub step_progress: f32,
    pub message: &'static str,
    pub stalled: bool,
    pub note: Option<String>,
    pub hover: Option<C::Button>,
    pub clock: (String, String),
    pub wallpaper: Option<Arc<C::Image>>,
    /// Changes with every wallpaper, for a painter that caches artwork.
    pub wallpaper_gen: u64,
}

/// The card's state.
pub struct CardState<C: SplashCard> {
    progress: SplashProgress<(String, String)>,
    pub stalled: bool,
    pub note: Option<String>,
    pub hover: Option<C::Button>,
    pub wallpaper: Option<Arc<C::Image>>,
    pub wallpaper_gen: u64,
}

impl<C: SplashCard> CardState<C> {
    /// `stages` are `(seconds waited, message)` in ascending order.
    pub fn new(
        stages: &'static [(u64, &'static str)],
        steps: usize,
        step_transition_ms: u32,
    ) -> Self {
        Self {
            progress: SplashProgress::new(stages, steps, step_transition_ms, C::clock()),
            stalled: false,
            note: None,
            hover: None,
            wallpaper: None,
            wallpaper_gen: 0,
        }
    }

    pub fn waited_secs(&self) -> u64 {
        self.progress.waited_secs()
    }

    /// Stores a loaded wallpaper; `false` (no repaint) when there is none.
    fn set_wallpaper(&mut self, image: Option<C::Image>) -> bool {
        let Some(image) = image else {
            return false;
        };
        self.wallpaper = Some(Arc::new(image));
        self.wallpaper_gen += 1;
        true
    }
}

impl<C: SplashCard> SplashModel for CardState<C> {
    type View = CardView<C>;

    fn view(&self) -> CardView<C> {
        CardView {
            step: self.progress.step_index(),
            prev_step: self.progress.prev_step(),
            step_progress: self.progress.step_progress(),
            message: self.progress.message(),
            stalled: self.stalled,
            note: self.note.clone(),
            hover: self.hover,
            clock: self.progress.clock().clone(),
            wallpaper: self.wallpaper.clone(),
            wallpaper_gen: self.wallpaper_gen,
        }
    }

    fn step(&mut self) {
        self.progress.advance();
    }

    fn second(&mut self) -> bool {
        self.progress.second(C::clock())
    }

    fn layout_key(&self) -> u64 {
        u64::from(self.stalled) | u64::from(self.note.is_some()) << 1
    }

    fn regions(measure: &mut PaintCtx, view: &CardView<C>) -> Vec<HitRegion> {
        C::button_rects(measure, view)
            .into_iter()
            .map(|(button, rect)| HitRegion {
                id: C::region(button),
                rect,
            })
            .collect()
    }

    fn hover(&self) -> Option<u32> {
        self.hover.map(C::region)
    }

    fn set_hover(&mut self, region: Option<u32>) {
        self.hover = region.and_then(C::button);
    }
}

fn note_text(
    result: Result<(), String>,
    done: String,
    failed: impl FnOnce(String) -> String,
) -> String {
    match result {
        Ok(()) => done,
        Err(error) => failed(error),
    }
}

/// Clears the card's note, runs `work` on a thread of its own, then shows `done`, or `failed`'s
/// text for the error. An `Err` means the thread did not start.
pub fn run_note<C: SplashCard>(
    splash: &SplashHandle<CardState<C>>,
    thread_name: &str,
    done: impl Into<String>,
    failed: impl FnOnce(String) -> String + Send + 'static,
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
) -> std::io::Result<()> {
    let done = done.into();
    splash.update(|state| state.note = None);
    splash.invalidate();
    splash.spawn_change(
        thread_name,
        move || note_text(work(), done, failed),
        |state, note| {
            state.note = Some(note);
            true
        },
    )
}

/// Loads the wallpaper once, off the ticker thread.
#[derive(Debug, Default)]
pub struct WallpaperOnce {
    requested: bool,
}

impl WallpaperOnce {
    fn claim(&mut self, ready: bool) -> bool {
        let claimed = ready && !self.requested;
        self.requested |= claimed;
        claimed
    }

    /// On the first call with `ready`, starts `load` on a thread of its own and puts its image on
    /// the card. Call it from `SplashActions::tick`. An `Err` means the thread did not start.
    pub fn request<C: SplashCard>(
        &mut self,
        ready: bool,
        splash: &SplashHandle<CardState<C>>,
        thread_name: &str,
        load: impl FnOnce() -> Option<C::Image> + Send + 'static,
    ) -> std::io::Result<()> {
        if !self.claim(ready) {
            return Ok(());
        }
        splash.spawn_change(thread_name, load, CardState::set_wallpaper)
    }
}

/// The work of a button whose outcome the card shows.
pub type NoteWork = Box<dyn FnOnce() -> Result<(), String> + Send>;

/// Runs one button: `note` runs work off the calling thread and writes the given words, or the
/// failure, on the card; `not_scheduled` reports a button that could not run.
pub type CardPress<B> =
    fn(B, note: &mut dyn FnMut(&'static str, NoteWork), not_scheduled: &mut dyn FnMut());

/// What one app's card does on a poll, a tick and a click: its values and side effects.
pub struct CardHooks<C: SplashCard> {
    /// Whether the card is stalled after `waited_secs`.
    pub stalled: fn(waited_secs: u64) -> bool,
    /// Whether the wallpaper can be loaded yet.
    pub wallpaper_ready: fn() -> bool,
    /// Loads the wallpaper, once, on a thread named `wallpaper_thread`.
    pub wallpaper: fn() -> Option<C::Image>,
    pub wallpaper_thread: &'static str,
    pub press: CardPress<C::Button>,
    /// The thread a button's work runs on.
    pub note_thread: &'static str,
    /// The card's words for a failed button.
    pub note_failed: fn(error: String) -> String,
    /// Reports a wallpaper or action failure.
    pub on_event: fn(SplashEvent),
}

/// The [`SplashActions`] of a [`CardState`] card.
pub struct CardActions<C: SplashCard> {
    hooks: CardHooks<C>,
    wallpaper: WallpaperOnce,
}

impl<C: SplashCard> CardActions<C> {
    pub fn new(hooks: CardHooks<C>) -> Self {
        Self {
            hooks,
            wallpaper: WallpaperOnce::default(),
        }
    }
}

fn report_failure(on_event: fn(SplashEvent), stage: &'static str, error: impl ToString) {
    on_event(SplashEvent::Failed {
        stage,
        error: error.to_string(),
    });
}

impl<C: SplashCard> SplashActions<CardState<C>> for CardActions<C> {
    fn poll(&mut self, splash: &SplashHandle<CardState<C>>) {
        let stalled = self.hooks.stalled;
        splash.update(|state| state.stalled = stalled(state.waited_secs()));
    }

    fn tick(&mut self, splash: &SplashHandle<CardState<C>>) {
        let started = self.wallpaper.request(
            (self.hooks.wallpaper_ready)(),
            splash,
            self.hooks.wallpaper_thread,
            self.hooks.wallpaper,
        );
        if let Err(error) = started {
            report_failure(self.hooks.on_event, "wallpaper", error);
        }
    }

    fn click(&mut self, region: u32, splash: &SplashHandle<CardState<C>>) {
        let Some(button) = C::button(region) else {
            return;
        };
        let (thread, failed, on_event) = (
            self.hooks.note_thread,
            self.hooks.note_failed,
            self.hooks.on_event,
        );
        (self.hooks.press)(
            button,
            &mut |done, work| {
                if let Err(error) = run_note(splash, thread, done, failed, work) {
                    report_failure(on_event, "action", error);
                }
            },
            &mut || report_failure(on_event, "action", "not_scheduled"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGES: [(u64, &str); 1] = [(0, "starting")];

    struct Card;

    impl SplashCard for Card {
        type Button = u8;
        type Image = u8;
        fn region(button: u8) -> u32 {
            u32::from(button) + 1
        }
        fn button(region: u32) -> Option<u8> {
            (region == 1).then_some(0)
        }
        fn clock() -> (String, String) {
            ("time".to_string(), "date".to_string())
        }
        fn button_rects(_: &mut PaintCtx, _: &CardView<Self>) -> Vec<(u8, Rect)> {
            Vec::new()
        }
    }

    #[test]
    fn the_layout_key_follows_the_stall_and_the_note() {
        let mut state = CardState::<Card>::new(&STAGES, 3, 180);
        assert_eq!(state.layout_key(), 0);
        state.stalled = true;
        state.note = Some("done".to_string());
        assert_eq!(state.layout_key(), 3);
        let view = state.view();
        assert_eq!((view.message, view.clock.0.as_str()), ("starting", "time"));
    }

    #[test]
    fn hover_round_trips_through_region_ids() {
        let mut state = CardState::<Card>::new(&STAGES, 3, 180);
        state.set_hover(Some(1));
        assert_eq!((state.hover, state.hover()), (Some(0), Some(1)));
        state.set_hover(Some(9));
        assert_eq!(state.hover(), None);
    }

    #[test]
    fn a_missing_wallpaper_changes_nothing() {
        let mut state = CardState::<Card>::new(&STAGES, 3, 180);
        assert!(!state.set_wallpaper(None));
        assert_eq!(state.wallpaper_gen, 0);
        assert!(state.set_wallpaper(Some(7)));
        assert_eq!(state.wallpaper_gen, 1);
    }

    #[test]
    fn the_wallpaper_is_claimed_once_and_only_when_ready() {
        let mut once = WallpaperOnce::default();
        assert!(!once.claim(false));
        assert!(once.claim(true));
        assert!(!once.claim(true));
    }

    #[test]
    fn the_note_is_the_done_text_or_the_apps_failure_text() {
        let failed = |error: String| format!("x {error}");
        assert_eq!(note_text(Ok(()), "ok".to_string(), failed), "ok");
        assert_eq!(
            note_text(Err("e".to_string()), "ok".to_string(), failed),
            "x e"
        );
    }
}
