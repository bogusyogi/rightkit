//! The controls of a dictation pill, its hint card and its clip card, and what a click on each one
//! does. The host draws and names them and chooses their region ids and action tags.
//!
//! Moved from HeardRight `pill_native_win/painters.rs` (`button_region`, `hint_region`,
//! `clip_region`).

use crate::draw::VRect;
use crate::regions::{Action, ActionTag, Cursor, HoverRole, Region, RegionId, Surface};

/// One control, by what it is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// Capsule: opens the application's window.
    Window,
    /// Capsule: starts a recording.
    Start,
    /// Capsule: copies the last transcript. A right press runs `recent_card`.
    CopyLast { recent_card: ActionTag },
    /// Capsule: cancels the recording.
    Cancel,
    /// Capsule: stops the recording.
    Stop,
    /// Capsule: stops the recording and sends.
    Send,
    /// A card's close button.
    Close,
    /// Hint card: keep the screenshot on the clipboard.
    ScreenshotClipboard,
    /// Hint card: keep the screenshot on disk.
    ScreenshotDisk,
    /// Clip card: copy the single card's shown payload.
    CopyShown,
    /// Clip card: switch the single card's payload.
    ToggleAlternate,
    /// Clip card: copy the row at this index.
    CopyRow(usize),
    /// Clip card: open the history.
    CardHistory,
    /// Clip card: open the application's window.
    CardWindow,
    /// Drawn as a control with nothing behind it.
    Inert,
}

impl Control {
    /// The control's hit region. `tag` is what `Callbacks::activate` receives; a control the pill
    /// handles itself never passes it on.
    pub fn region(self, id: RegionId, rect: VRect, tag: ActionTag) -> Region {
        let region = Region::new(id, rect, HoverRole::Control).cursor(Cursor::Pointer);
        match self {
            Control::Window | Control::Start => {
                region.action(Action::Host(tag)).closing_clip_on_success()
            }
            Control::CopyLast { recent_card } => {
                region.action(Action::HostFlash(tag)).secondary(recent_card)
            }
            Control::Cancel | Control::Stop | Control::Send => region.action(Action::Host(tag)),
            Control::Close => region.action(Action::Dismiss),
            Control::ScreenshotClipboard
            | Control::ScreenshotDisk
            | Control::CardHistory
            | Control::CardWindow => region.action(Action::Host(tag)).closing_card_after(),
            Control::CopyShown => region.action(Action::CopyCurrent),
            Control::ToggleAlternate => region.action(Action::ToggleAlternate),
            Control::CopyRow(index) => region.action(Action::CopyItem(index)),
            Control::Inert => region,
        }
    }
}

/// The host's region ids and action tags for the hint card and the clip card, and the control
/// behind each.
#[derive(Clone, Copy, Debug)]
pub struct CardRoutes {
    pub hint_close: RegionId,
    pub screenshot_clipboard: RegionId,
    pub screenshot_disk: RegionId,
    pub clip_close: RegionId,
    pub clip_copy: RegionId,
    pub clip_toggle: RegionId,
    pub clip_history: RegionId,
    pub clip_window: RegionId,
    /// The recent list's `rows` regions are numbered from `first_row`.
    pub first_row: RegionId,
    pub rows: usize,
    /// The card controls that reach the application, with the tag each one sends.
    pub actions: [(Control, ActionTag); 4],
}

impl CardRoutes {
    /// The control at `id` of a card. `None` for an unknown id and on the capsule, whose buttons
    /// the host lists itself.
    pub fn card_control(&self, surface: Surface, id: RegionId) -> Option<Control> {
        let control = match surface {
            Surface::Pill => return None,
            Surface::Hint if id == self.hint_close => Control::Close,
            Surface::Hint if id == self.screenshot_clipboard => Control::ScreenshotClipboard,
            Surface::Hint if id == self.screenshot_disk => Control::ScreenshotDisk,
            Surface::Hint => return None,
            Surface::Clip if id == self.clip_close => Control::Close,
            Surface::Clip if id == self.clip_copy => Control::CopyShown,
            Surface::Clip if id == self.clip_toggle => Control::ToggleAlternate,
            Surface::Clip if id == self.clip_history => Control::CardHistory,
            Surface::Clip if id == self.clip_window => Control::CardWindow,
            Surface::Clip => {
                let row = id.0.checked_sub(self.first_row.0)? as usize;
                return (row < self.rows).then_some(Control::CopyRow(row));
            }
        };
        Some(control)
    }

    /// The hit region at `id` of a card: inert for an unknown id. Only a control that reaches the
    /// application carries its tag.
    pub fn card_region(&self, surface: Surface, id: RegionId, rect: VRect) -> Region {
        let control = self.card_control(surface, id).unwrap_or(Control::Inert);
        let tag = self
            .actions
            .iter()
            .find(|(action, _)| *action == control)
            .map_or(ActionTag(0), |(_, tag)| *tag);
        control.region(id, rect, tag)
    }

    /// The control that sends `tag`: a `capsule` button's, else a card action's.
    pub fn control_for_tag(
        &self,
        tag: ActionTag,
        capsule: impl IntoIterator<Item = (Control, ActionTag)>,
    ) -> Option<Control> {
        capsule
            .into_iter()
            .chain(self.actions)
            .find(|(_, sent)| *sent == tag)
            .map(|(control, _)| control)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_capsule_opener_closes_the_clip_card_and_only_a_card_button_closes_its_card() {
        let tag = ActionTag(7);
        let region =
            |control: Control| control.region(RegionId(1), VRect::new(0.0, 0.0, 1.0, 1.0), tag);
        for control in [Control::Window, Control::Start] {
            let region = region(control);
            assert_eq!(region.action, Action::Host(tag));
            assert!(region.close_clip_on_success && !region.close_card_after);
        }
        for control in [Control::Cancel, Control::Stop, Control::Send] {
            let region = region(control);
            assert_eq!(region.action, Action::Host(tag));
            assert!(!region.close_clip_on_success && !region.close_card_after);
        }
        for control in [
            Control::ScreenshotClipboard,
            Control::ScreenshotDisk,
            Control::CardHistory,
            Control::CardWindow,
        ] {
            let region = region(control);
            assert_eq!(region.action, Action::Host(tag));
            assert!(region.close_card_after && !region.close_clip_on_success);
        }
        let copy = region(Control::CopyLast {
            recent_card: ActionTag(9),
        });
        assert_eq!(copy.action, Action::HostFlash(tag));
        assert_eq!(copy.secondary, Some(ActionTag(9)));
        assert_eq!(region(Control::CopyRow(2)).action, Action::CopyItem(2));
        assert_eq!(region(Control::Inert).action, Action::None);
    }
}
