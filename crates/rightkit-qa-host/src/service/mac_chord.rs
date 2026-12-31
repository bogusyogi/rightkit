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

/// How long the page has to say whether it took the chord.
const ANSWER: Duration = Duration::from_millis(1500);

/// Leaves "page" when a listener prevented the default, else "free". The key goes to the document that holds the focus, so
/// the listener goes there too, through every frame of this page's own origin. Answers "frame" when one was entered.
const LISTEN: &str = r"(function(){
  var top=window,w=window; top.__rkChord='';
  for(;;){
    var a=w.document.activeElement,next=null;
    if(a&&(a.tagName==='IFRAME'||a.tagName==='FRAME')){try{a.contentWindow.document.body;next=a.contentWindow}catch(e){next=null}}
    if(!next)break;
    w=next;
  }
  w.addEventListener('keydown',function(e){top.setTimeout(function(){top.__rkChord=e.defaultPrevented?'page':'free'})},{capture:true,once:true});
  return w===top?'page':'frame';
})()";

/// A code that a tester may show, and the message, which it may not.
pub type Refusal = (&'static str, String);

fn failed(message: String) -> Refusal {
    ("control_error", message)
}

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
pub fn allowed(edit: &str, clipboard: bool) -> Result<(), Refusal> {
    if matches!(edit, "copy:" | "cut:") && !clipboard {
        return Err((
            "clipboard_consent",
            "this chord writes the computer's clipboard; save it first and give the order with \"clipboard\": true".to_owned(),
        ));
    }
    Ok(())
}

pub fn press<R: Runtime>(
    win: &Page<R>,
    evs: &[KeyEv],
    edit: &'static str,
    pace: u64,
) -> Result<(), Refusal> {
    let framed = native::eval(win, LISTEN).map_err(failed)? == "frame";
    keys_settled(win, evs, pace).map_err(failed)?;
    let end = Instant::now() + ANSWER;
    loop {
        let answer = native::eval(win, "String(window.__rkChord)").map_err(failed)?;
        match answer.as_str() {
            "page" => return Ok(()),
            "free" => break,
            // A frame that runs no script calls no listener, so nothing in it can have taken the chord.
            _ if Instant::now() >= end && framed => break,
            _ if Instant::now() >= end => {
                return Err((
                    "chord_unseen",
                    "the page did not see the chord, so nothing was edited: is the caret in a frame of another origin?".to_owned(),
                ))
            }
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    native::edit_unless_key(win, edit).map_err(failed)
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
