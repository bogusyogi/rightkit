//! Edit chords of a hidden Mac app: Cmd+A, C, X and V.
//!
//! On a Mac these are key equivalents of the Edit menu, which acts on the key window. A hidden app has none, so the
//! chord is given to the page first, as a real one is, and if the page does not take it, the web view does the edit.

use std::time::{Duration, Instant};

use rightkit_automation::keys::appkit::FLAG_CMD;
use tauri::Runtime;

use super::input::{keys_settled, KeyEv};
use super::native;
use super::page::Page;

/// How long the page has to say whether it took the chord. A key pressed inside a frame is not seen by the outer page.
const ANSWER: Duration = Duration::from_millis(1500);

/// Leaves "page" when a listener prevented the default, else "free".
const LISTEN: &str = "(function(){window.__rkChord='';addEventListener('keydown',function(e){setTimeout(function(){window.__rkChord=e.defaultPrevented?'page':'free'})},{capture:true,once:true});return '1'})()";

/// The edit of a chord that is Command and one letter alone.
pub fn edit_of(flags: u64, chars: &str) -> Option<&'static str> {
    if flags != FLAG_CMD {
        return None;
    }
    match chars {
        "a" => Some("selectAll:"),
        "c" => Some("copy:"),
        "x" => Some("cut:"),
        "v" => Some("paste:"),
        _ => None,
    }
}

/// Copy and cut replace what the person at this computer has on the clipboard, so the order must say that it may.
pub fn allowed(edit: &str, clipboard: bool) -> Result<(), String> {
    if matches!(edit, "copy:" | "cut:") && !clipboard {
        return Err("clipboard_consent: this chord writes the computer's clipboard; save it first and give the order with \"clipboard\": true".to_owned());
    }
    Ok(())
}

pub fn press<R: Runtime>(
    win: &Page<R>,
    evs: &[KeyEv],
    edit: &'static str,
    pace: u64,
) -> Result<(), String> {
    native::eval(win, LISTEN)?;
    keys_settled(win, evs, pace)?;
    let end = Instant::now() + ANSWER;
    loop {
        match native::eval(win, "String(window.__rkChord)")?.as_str() {
            "page" => return Ok(()),
            "free" => break,
            _ if Instant::now() >= end => return Err(
                "the page did not see the chord, so nothing was edited: is the caret in a frame?"
                    .to_owned(),
            ),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    native::edit_unless_key(win, edit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_command_with_one_letter_is_an_edit() {
        assert_eq!(edit_of(FLAG_CMD, "v"), Some("paste:"));
        assert_eq!(edit_of(FLAG_CMD | 1 << 17, "v"), None, "Shift is held too");
        assert_eq!(edit_of(0, "v"), None);
        assert_eq!(edit_of(FLAG_CMD, "k"), None);
    }

    #[test]
    fn copy_and_cut_need_the_consent_and_paste_does_not() {
        assert!(allowed("copy:", false).is_err() && allowed("cut:", false).is_err());
        assert!(allowed("copy:", true).is_ok());
        assert!(allowed("paste:", false).is_ok() && allowed("selectAll:", false).is_ok());
    }
}
