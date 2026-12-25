//! An app that has finished onboarding stays out of the Dock.

use tauri::{ActivationPolicy, AppHandle, Runtime};

use crate::macos_dock::{Dock, DockEvents, EventSink};

impl Dock {
    /// Take the Accessory policy once onboarding is done; before that the policy is left alone.
    pub fn leave_when_onboarded<R: Runtime>(
        &'static self,
        app: &AppHandle<R>,
        onboarding_done: bool,
        events: &DockEvents,
        sink: EventSink,
    ) {
        if onboarding_done {
            self.set_policy(app, ActivationPolicy::Accessory, events, sink);
        }
    }
}
