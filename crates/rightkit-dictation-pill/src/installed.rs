//! The controller behind a configuration that installs on first use: every call that needs the
//! configuration installs it first, and a refused clip or hint card is logged. The application
//! declares one `static` with its configuration, hint content and event names.

use std::sync::Once;

use crate::clipboard::ClipItem;
use crate::hint::HintContent;
use crate::host_glue::{install_once, show_clipboard_logged, show_hint_logged, HintEvents, Sink};
use crate::{ClipRefusal, Config, PillEvent, Visibility};

pub struct InstalledPill {
    /// `Once::new()`.
    pub once: Once,
    /// Prefix of the install-error event ([`install_once`]).
    pub event_prefix: &'static str,
    pub log: Sink,
    pub build: fn() -> Config,
    /// The application's content for a hint kind; `None` for one it does not show.
    pub hint_content: fn(kind: &str) -> Option<HintContent>,
    pub hint_events: HintEvents<'static>,
    /// Event of a refused clip card.
    pub clip_refused_event: &'static str,
}

impl InstalledPill {
    /// Install the configuration if no call has yet.
    pub fn ensure_config(&'static self) {
        install_once(&self.once, self.event_prefix, self.log, self.build);
    }

    /// Bring the overlays up; whether a generation is running.
    pub fn ensure_installed(&'static self) -> bool {
        self.ensure_config();
        crate::ensure_installed_supervised().is_running()
    }

    pub fn apply_event(&'static self, event: &PillEvent, visibility: Visibility) {
        self.ensure_config();
        crate::apply_event_supervised(event, visibility);
    }

    pub fn set_visibility(&'static self, visibility: Visibility) {
        self.ensure_config();
        crate::set_visibility(visibility);
    }

    pub fn reveal(&'static self, intro: bool) {
        self.ensure_config();
        crate::reveal(intro);
    }

    pub fn reveal_if_shown(&'static self, intro: bool) {
        self.ensure_config();
        crate::reveal_if_shown(intro);
    }

    pub fn reassert_topmost(&'static self) {
        self.ensure_config();
        crate::reassert_topmost();
    }

    pub fn dismiss_hint(&'static self) {
        self.ensure_config();
        crate::dismiss_hint();
    }

    pub fn hide_all_surfaces(&'static self) {
        self.ensure_config();
        crate::hide_all_surfaces();
    }

    pub fn dismiss_clipboard(&'static self, generation: u64) {
        self.ensure_config();
        crate::dismiss_clipboard(generation);
    }

    pub fn show_clipboard(
        &'static self,
        items: Vec<ClipItem>,
        single: bool,
        generation: u64,
    ) -> Result<(), ClipRefusal> {
        self.ensure_config();
        show_clipboard_logged(
            self.log,
            self.clip_refused_event,
            items,
            single,
            |items, single| crate::show_clipboard(items, single, generation),
        )
    }

    pub fn show_hint_kind(&'static self, kind: &str) -> bool {
        self.ensure_config();
        show_hint_logged(
            self.log,
            self.hint_events,
            (self.hint_content)(kind),
            crate::show_hint,
        )
    }

    pub fn overlay_hwnds(&'static self) -> Vec<isize> {
        self.ensure_config();
        crate::overlay_hwnds()
    }
}
