//! Programs with their own global shortcut: pressing it opens the program, brings it forward, or
//! minimises it when it is in front.

use crate::apps;
use crate::host::log_info;
use rightkit_hotkeys::windows::GlobalHotkeys;
use rightkit_launcher::config::AppHotkey;
use std::sync::{Mutex, PoisonError};

struct AppKeys {
    kit: GlobalHotkeys,
    bound: Vec<rightkit_hotkeys::Chord>,
    last: Vec<AppHotkey>,
}

static APP_KEYS: Mutex<Option<AppKeys>> = Mutex::new(None);
static TARGETS: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());

/// Registers exactly `wanted`, replacing what an earlier call registered. The hotkey loop starts
/// with the first shortcut.
pub fn sync(wanted: Vec<AppHotkey>) {
    let mut slot = APP_KEYS.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_none() {
        if wanted.is_empty() {
            return;
        }
        match GlobalHotkeys::new(pressed) {
            Ok(kit) => {
                *slot = Some(AppKeys {
                    kit,
                    bound: Vec::new(),
                    last: Vec::new(),
                });
            }
            Err(error) => {
                log_info("launcher", &[("result", "no_thread"), ("error", &error)]);
                return;
            }
        }
    }
    let Some(keys) = slot.as_mut() else {
        return;
    };
    if keys.last == wanted {
        return;
    }
    for bound in keys.bound.drain(..) {
        if let Err(error) = keys.kit.unregister(&bound) {
            log_info(
                "launcher_hotkey_unregister_failed",
                &[("error", &format!("{error:?}"))],
            );
        }
    }
    TARGETS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    for row in &wanted {
        let Some(chord) = chord(&row.hotkey) else {
            log_info(
                "launcher",
                &[("result", "app_key_unknown"), ("hotkey", &row.hotkey)],
            );
            continue;
        };
        match keys.kit.register(&chord) {
            Ok(id) => {
                TARGETS
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((id, row.path.clone()));
                keys.bound.push(chord);
            }
            Err(_) => log_info(
                "launcher",
                &[("result", "app_key_refused"), ("hotkey", &row.hotkey)],
            ),
        }
    }
    keys.last = wanted;
}

/// A shortcut as the settings write it, such as `opt+1` or `cmd+shift+k`: one key with at least
/// one modifier, `opt` meaning Alt and `cmd` the Windows key.
fn chord(text: &str) -> Option<rightkit_hotkeys::Chord> {
    let (mut ctrl, mut alt, mut shift, mut win) = (false, false, false, false);
    let mut key = None;
    for part in text.split('+') {
        match part.trim().to_ascii_lowercase().as_str() {
            "ctrl" => ctrl = true,
            "opt" | "alt" => alt = true,
            "shift" => shift = true,
            "cmd" | "win" => win = true,
            other => {
                if key.is_some() {
                    return None;
                }
                key = Some(other.to_string());
            }
        }
    }
    let key = key?;
    if !(ctrl || alt || shift || win) {
        return None;
    }
    let mut kit = String::new();
    for (held, word) in [
        (ctrl, "Ctrl+"),
        (alt, "Alt+"),
        (shift, "Shift+"),
        (win, "Win+"),
    ] {
        if held {
            kit.push_str(word);
        }
    }
    kit.push_str(&key);
    rightkit_hotkeys::parse_chord(&kit).ok()
}

fn pressed(id: i32) {
    let path = TARGETS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(held, _)| *held == id)
        .map(|(_, path)| path.clone());
    if let Some(path) = path {
        apps::toggle(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::chord;

    #[test]
    fn a_shortcut_needs_one_key_and_a_modifier() {
        assert!(chord("opt+1").is_some());
        assert!(chord("cmd+shift+k").is_some());
        assert!(chord("k").is_none());
        assert!(chord("ctrl+a+b").is_none());
    }
}
