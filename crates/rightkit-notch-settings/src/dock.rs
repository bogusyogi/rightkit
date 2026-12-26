//! What the docked notch windows read from the settings.

use rightkit_notch_ui::dock::DockSettings;
use rightkit_notch_ui::layout::Edge;

use crate::model::{Host, PillSettings, clamp_cadence};
use crate::words::NotchScope;

impl<H: Host> DockSettings for PillSettings<H> {
    fn main_display_only(&self) -> bool {
        matches!(self.notch_scope, NotchScope::MainDisplay)
    }
    fn preferred_display(&self) -> Option<&str> {
        self.display_preference.as_deref()
    }
    fn folds(&self) -> bool {
        self.folds
    }
    fn scale(&self) -> f32 {
        self.notch_scale()
    }
    fn place(&self, monitor: &str) -> Option<(Edge, u16)> {
        self.monitor(monitor)
            .enabled
            .then(|| (self.edge(monitor), self.position(monitor)))
    }
    fn minimise_wanted(&self) -> bool {
        self.notch_minimized
    }
    fn visible(&self) -> bool {
        self.visible
    }
    fn refresh_seconds(&self) -> u32 {
        clamp_cadence(self.cadence_seconds.into())
    }
}
