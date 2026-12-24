//! The controls of a dictation pill, its hint card and its clip card, and what a click on each one
//! does. The host draws and names them and chooses their region ids and action tags.
//!
//! Moved from HeardRight `pill_native_win/painters.rs` (`button_region`, `hint_region`,
//! `clip_region`).

use crate::draw::VRect;
use crate::regions::{Action, ActionTag, Cursor, HoverRole, Region, RegionId};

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
