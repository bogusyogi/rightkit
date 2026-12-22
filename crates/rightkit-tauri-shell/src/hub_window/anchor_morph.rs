//! The hub growing out of, and shrinking back into, a host-drawn native window (a pill): where
//! the anchor is read from and one cached [`ShellStyle`]. The motion and the reveal guard are
//! [`super::morph`]'s. Windows, feature `overlay`.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tauri::{Runtime, WebviewWindow, Window};

use super::morph::{
    ease_out_quart, from_anchor, to_anchor, Anchor, MorphFrame, MorphTiming, ShellStyle,
};
use super::{window_snapshot, EventSink, RevealSource};

/// The host's values for an anchor morph.
#[derive(Clone, Copy)]
pub struct AnchorMorphSpec {
    pub class_name: &'static str,
    pub window_name: &'static str,
    pub fill_colorref: u32,
    pub max_corner_px: i32,
    pub clearance_px: i32,
    pub duration: Duration,
    pub frame: Duration,
    /// Names the anchor in errors: `<anchor_name> missing for <..>`.
    pub anchor_name: &'static str,
    /// Names the grow and the shrink in errors.
    pub open_name: &'static str,
    pub return_name: &'static str,
    /// Logged with the window snapshot once the grown window is shown.
    pub shown_event: &'static str,
    /// The anchor's native window handle.
    pub anchor_hwnd: fn() -> Option<isize>,
    /// The anchor's visible rectangle (x, y, width, height) in physical pixels.
    pub anchor_rect: fn() -> Option<[f64; 4]>,
    pub source: RevealSource,
    pub sink: EventSink,
    /// Runs before the motion starts (keep the anchor on top).
    pub before_start: fn(),
}

/// An anchor morph; the host declares it as a `static`.
pub struct AnchorMorph {
    spec: AnchorMorphSpec,
    style: OnceLock<Result<Arc<ShellStyle>, String>>,
}

impl AnchorMorph {
    pub const fn new(spec: AnchorMorphSpec) -> Self {
        Self {
            spec,
            style: OnceLock::new(),
        }
    }

    fn anchor(&self, what: &str) -> Result<Anchor, String> {
        let name = self.spec.anchor_name;
        let hwnd = (self.spec.anchor_hwnd)().ok_or_else(|| format!("{name} missing for {what}"))?;
        let rect =
            (self.spec.anchor_rect)().ok_or_else(|| format!("{name} not laid out for {what}"))?;
        Anchor::new(hwnd, MorphFrame::from_rect_f64(rect))
    }

    fn style(&self) -> Result<&Arc<ShellStyle>, String> {
        self.style
            .get_or_init(|| {
                ShellStyle::new(
                    self.spec.class_name,
                    self.spec.window_name,
                    self.spec.fill_colorref,
                    self.spec.max_corner_px,
                )
                .map(Arc::new)
            })
            .as_ref()
            .map_err(|err| err.clone())
    }

    fn timing(&self) -> MorphTiming {
        MorphTiming::new(self.spec.duration, self.spec.frame)
    }

    /// Grow `win` out of the anchor.
    pub fn open<R: Runtime>(&self, win: &WebviewWindow<R>) -> Result<(), String> {
        let anchor = self.anchor(self.spec.open_name)?;
        let sink = self.spec.sink;
        let shown_event = self.spec.shown_event;
        from_anchor(
            win,
            self.style()?,
            self.timing(),
            ease_out_quart,
            anchor,
            self.spec.clearance_px,
            self.spec.source,
            sink,
            self.spec.before_start,
            move |shown| sink(shown_event, &window_snapshot(shown)),
        )
    }

    /// Shrink `win` back into the anchor.
    pub fn close<R: Runtime>(&self, win: &Window<R>) -> Result<(), String> {
        let anchor = self.anchor(self.spec.return_name)?;
        to_anchor(
            win,
            self.style()?,
            self.timing(),
            ease_out_quart,
            anchor,
            self.spec.source,
            self.spec.sink,
            self.spec.before_start,
        )
    }
}
