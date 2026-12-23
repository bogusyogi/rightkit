//! The state of a stalled-aware splash card, ready for [`SplashHost`](crate::splash::SplashHost):
//! the looping loader, the stall flag, a status note from a background action, the hovered button
//! and a wallpaper loaded once. The app gives its buttons, image type, clock text, button
//! rectangles, stages and every label ([`SplashCard`]).

use std::sync::Arc;

use crate::splash::{SplashHandle, SplashModel};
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
