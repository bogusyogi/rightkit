//! The global shortcuts of every [`window_layout`](crate::window_layout) action plus one extra
//! shortcut of the host: the default or chosen chord of each, registration, the dispatch of a
//! press, the refusals, and the state as JSON for a settings page. The host passes its table of
//! defaults, its words and its stored choices.

use std::sync::{Mutex, PoisonError};

use rightkit_hotkeys::windows::GlobalHotkeys;
use rightkit_hotkeys::{Chord, ChordSlots, Platform, portable};

use crate::display_off;
use crate::window_layout::{ALL, Action, apply};

/// What the application supplies.
pub trait Host: Sync {
    /// The shortcut an action has until the user chooses one; empty for none.
    fn default_shortcut(&self, action: Action) -> &'static str;
    /// The id of the extra shortcut in the chosen list.
    fn extra_id(&self) -> &'static str;
    /// Whether the window actions are on. The extra shortcut is held either way.
    fn enabled(&self) -> bool;
    /// The stored choices, one `id=shortcut` entry each.
    fn chosen(&self) -> Vec<String>;
    /// The stored answer to the extra shortcut's conflict: `Some(false)` leaves the other program
    /// its keys.
    fn extra_conflict_answer(&self) -> Option<bool>;
    /// The extra shortcut was refused; `display` names its keys.
    fn extra_refused(&self, display: &str);
    fn extra_pressed(&self);
    fn title(&self, action: Action) -> &'static str;
    fn group_title(&self, group: &'static str) -> &'static str;
    /// The sentence for an action whose shortcut another program holds.
    fn refused_error(&self) -> &'static str;
    /// The sentence for the extra shortcut another program holds.
    fn extra_error(&self, display: &str) -> String;
    fn log(&self, event: &str, fields: &[(&str, &str)]);
}

pub struct WindowShortcuts {
    host: &'static dyn Host,
    kit: Mutex<Option<GlobalHotkeys>>,
    slots: ChordSlots,
    refused: Mutex<Vec<&'static str>>,
}

fn texts(chord: &Chord) -> (String, String) {
    portable::texts(chord, Platform::Windows)
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

impl WindowShortcuts {
    pub const fn new(host: &'static dyn Host) -> Self {
        Self {
            host,
            kit: Mutex::new(None),
            slots: ChordSlots::new(),
            refused: Mutex::new(Vec::new()),
        }
    }

    pub fn start(&'static self) {
        let kit = match GlobalHotkeys::new(move |id| self.pressed(id)) {
            Ok(kit) => kit,
            Err(error) => {
                self.host
                    .log("window_keys", &[("result", "no_thread"), ("error", &error)]);
                return;
            }
        };
        let mut held = self.kit.lock().unwrap_or_else(PoisonError::into_inner);
        self.hold(held.insert(kit));
    }

    /// Brings the registrations in line with what the host now wants.
    pub fn sync(&self) {
        let held = self.kit.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kit) = held.as_ref() {
            self.hold(kit);
        }
    }

    /// Records the shortcut chosen for the action `id`. False for an unknown id or shortcut.
    pub fn choose(&self, chosen: &mut Vec<String>, id: &str, shortcut: &str) -> bool {
        if id == display_off::ACTION_ID {
            return portable::choose(chosen, id, shortcut, "");
        }
        let Some(action) = Action::from_id(id) else {
            return false;
        };
        portable::choose(chosen, id, shortcut, self.host.default_shortcut(action))
    }

    /// Records the extra shortcut; empty removes it.
    pub fn choose_extra(&self, chosen: &mut Vec<String>, shortcut: &str) -> bool {
        portable::choose(chosen, self.host.extra_id(), shortcut, "")
    }

    pub fn is_extra(&self, entry: &str) -> bool {
        portable::is_for(entry, self.host.extra_id())
    }

    /// Clears every window shortcut; the extra one and display sleep stay.
    pub fn clear_windows(&self, chosen: &mut Vec<String>) {
        chosen.retain(|entry| {
            self.is_extra(entry) || portable::is_for(entry, display_off::ACTION_ID)
        });
    }

    /// `{"shortcut","display","error"}` of the extra shortcut.
    pub fn extra_json(&self, chosen: &[String]) -> String {
        let (shortcut, display) = self
            .extra_chord(chosen)
            .map(|chord| texts(&chord))
            .unwrap_or_default();
        let refused = self
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&self.host.extra_id());
        let error = if refused {
            self.host.extra_error(&display)
        } else {
            String::new()
        };
        format!(
            "{{\"shortcut\":{},\"display\":{},\"error\":{}}}",
            quoted(&shortcut),
            quoted(&display),
            quoted(&error),
        )
    }

    /// `{"enabled","actions":[...],"displayOff":{...}}` with one entry per action and the display
    /// sleep shortcut.
    pub fn state_json(&self, chosen: &[String]) -> String {
        let refused = self
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut out = format!("{{\"enabled\":{},\"actions\":[", self.host.enabled());
        for (index, action) in ALL.iter().enumerate() {
            let (shortcut, display) = self
                .chord_of(*action, chosen)
                .map(|chord| texts(&chord))
                .unwrap_or_default();
            let group = action.group();
            let error = if refused.contains(&action.id()) {
                self.host.refused_error()
            } else {
                ""
            };
            if index > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                "{{\"id\":{},\"title\":{},\"group\":{},\"groupTitle\":{},\"shortcut\":{},\"display\":{},\"default\":{},\"error\":{}}}",
                quoted(action.id()),
                quoted(self.host.title(*action)),
                quoted(group),
                quoted(self.host.group_title(group)),
                quoted(&shortcut),
                quoted(&display),
                quoted(self.host.default_shortcut(*action)),
                quoted(error),
            ));
        }
        let (shortcut, display) = portable::chosen(chosen, display_off::ACTION_ID)
            .and_then(portable::parse)
            .map(|chord| texts(&chord))
            .unwrap_or_default();
        let error = if display_off::windows::refused() {
            self.host.refused_error()
        } else {
            ""
        };
        out.push_str(&format!(
            "],\"displayOff\":{{\"shortcut\":{},\"display\":{},\"error\":{}}}}}",
            quoted(&shortcut),
            quoted(&display),
            quoted(error),
        ));
        out
    }

    fn chord_of(&self, action: Action, chosen: &[String]) -> Option<Chord> {
        let own = portable::chosen(chosen, action.id());
        portable::parse(own.unwrap_or(self.host.default_shortcut(action)))
    }

    fn extra_chord(&self, chosen: &[String]) -> Option<Chord> {
        chosen
            .iter()
            .filter(|entry| self.is_extra(entry))
            .find_map(|entry| portable::parse(entry.split_once('=')?.1))
    }

    fn pressed(&self, id: i32) {
        match self.slots.slot_of(id).map(|at| ALL.get(at)) {
            Some(Some(action)) => apply(*action),
            Some(None) => self.host.extra_pressed(),
            None => {}
        }
    }

    fn slot_id(&self, slot: usize) -> &'static str {
        ALL.get(slot)
            .map_or_else(|| self.host.extra_id(), |action| action.id())
    }

    fn hold(&self, kit: &GlobalHotkeys) {
        let chosen = self.host.chosen();
        let on = self.host.enabled();
        let mut wanted: Vec<Option<Chord>> = ALL
            .iter()
            .map(|action| on.then(|| self.chord_of(*action, &chosen)).flatten())
            .collect();
        wanted.push(self.extra_chord(&chosen));
        let report = self.slots.sync(
            kit,
            &wanted,
            |slot| slot != ALL.len() || allow_extra(self.host.extra_conflict_answer()),
            |slot, chord| {
                if slot == ALL.len() {
                    self.host.extra_refused(&texts(chord).1);
                }
            },
            |error| {
                self.host.log(
                    "window_keys",
                    &[("result", "unregister_failed"), ("error", error)],
                );
            },
        );
        let refused: Vec<&'static str> = report
            .refused
            .iter()
            .map(|slot| self.slot_id(*slot))
            .collect();
        let count = report.held.to_string();
        let lost = refused.len().to_string();
        let mut last = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        if *last != refused || on {
            self.host
                .log("window_keys", &[("held", &count), ("refused", &lost)]);
        }
        *last = refused;
    }
}

/// The extra shortcut is registered unless the stored answer was to leave it.
fn allow_extra(answer: Option<bool>) -> bool {
    answer != Some(false)
}

#[cfg(test)]
mod extra_tests {
    use super::allow_extra;

    #[test]
    fn only_an_answer_to_leave_it_blocks_the_extra_shortcut() {
        assert!(allow_extra(None));
        assert!(allow_extra(Some(true)));
        assert!(!allow_extra(Some(false)));
    }
}
