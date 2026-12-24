//! A pasteboard probe for leak journeys. `desktop_mac::read_clipboard` turns a failed read into an empty text, so a
//! probe is written and read back first; without that round trip an empty read could not be told from a failed one.
//! Wired for macOS only: elsewhere every call answers `BLOCKED`, never a pass.

/// The text on the pasteboard. The value is never printed here.
#[cfg(target_os = "macos")]
pub fn read() -> Result<String, String> {
    Ok(crate::desktop_mac::read_clipboard())
}

#[cfg(not(target_os = "macos"))]
pub fn read() -> Result<String, String> {
    Err("BLOCKED: the clipboard check is wired for macOS only; this journey cannot cover this system".to_owned())
}

/// Puts `value` on the pasteboard.
#[cfg(target_os = "macos")]
pub fn write(value: &str) -> Result<(), String> {
    crate::desktop_mac::copy_clipboard(value)
        .map_err(|error| format!("write the clipboard: {error}"))
}

#[cfg(not(target_os = "macos"))]
pub fn write(_value: &str) -> Result<(), String> {
    Err(
        "BLOCKED: the clipboard is wired for macOS only; this journey cannot cover this system"
            .to_owned(),
    )
}

/// Writes `probe` and reads it back. `probe` holds no secret and is not empty.
pub fn round_trip(probe: &str) -> Result<(), String> {
    if probe.is_empty() {
        return Err("an empty clipboard probe proves nothing".to_owned());
    }
    write(probe)?;
    if read()? != probe {
        return Err(
            "the clipboard probe did not read back, so the clipboard check cannot run".to_owned(),
        );
    }
    Ok(())
}

/// Runs `body`, then puts the pasteboard's earlier text back whatever `body` answered. A pasteboard that holds a
/// picture, a file or anything else `write` could not put back is refused as `BLOCKED`, and `body` does not run. The
/// formatting of a text is not kept.
pub fn preserving<T>(body: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    refuse_what_a_text_cannot_restore()?;
    let prior = read()?;
    then_restore(body(), || write(&prior))
}

#[cfg(target_os = "macos")]
fn refuse_what_a_text_cannot_restore() -> Result<(), String> {
    let info = crate::desktop_mac::osascript("clipboard info")
        .map_err(|error| format!("read the clipboard's types: {error}"))?;
    match unsaved(&info) {
        Some(name) => Err(format!(
            "BLOCKED: the clipboard holds {name}, which this journey could not put back; copy some text, then run it again"
        )),
        None => Ok(()),
    }
}

/// `read` refuses here.
#[cfg(not(target_os = "macos"))]
fn refuse_what_a_text_cannot_restore() -> Result<(), String> {
    Ok(())
}

/// What a text could not put back, from AppleScript's `clipboard info`: each type's name followed by its size. The same
/// rule as `kindsOf` and `unsaved` in `qa/go/clipboard`.
#[cfg(any(target_os = "macos", test))]
fn unsaved(info: &str) -> Option<&'static str> {
    let mut held = info
        .trim()
        .split(", ")
        .step_by(2)
        .filter(|name| !name.is_empty())
        .peekable();
    held.peek()?;
    let mut text = false;
    for name in held {
        match name {
            "string" | "Unicode text" | "«class utf8»" | "«class ut16»" => text = true,
            "«class furl»" | "file URL" | "alias" => return Some("a file"),
            "TIFF picture" | "GIF picture" | "JPEG picture" | "picture" | "«class PNGf»"
            | "«class 8BPS»" | "«class BMP »" | "«class TPIC»" | "«class icns»"
            | "«class PDF »" | "«class jp2 »" | "«class heic»" => return Some("a picture"),
            _ => {}
        }
    }
    (!text).then_some("something that is not text")
}

/// The body's error wins; a failed restore fails a body that passed.
fn then_restore<T>(
    outcome: Result<T, String>,
    restore: impl FnOnce() -> Result<(), String>,
) -> Result<T, String> {
    let restored = restore();
    outcome.and_then(|value| restored.map(|()| value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_restore_runs_after_a_failed_body_and_a_failed_restore_is_not_a_pass() {
        let mut restored = false;
        let failed = then_restore::<()>(Err("body".to_owned()), || {
            restored = true;
            Ok(())
        });
        assert_eq!(failed, Err("body".to_owned()));
        assert!(restored);
        let unrestored = then_restore(Ok(()), || Err("restore".to_owned()));
        assert_eq!(unrestored, Err("restore".to_owned()));
    }

    #[test]
    fn only_a_text_or_an_empty_clipboard_can_be_put_back() {
        for (info, want) in [
            ("\n", None),
            (
                "«class utf8», 5, «class ut16», 12, string, 5, Unicode text, 10\n",
                None,
            ),
            (
                "«class HTML», 90, «class RTF », 40, «class utf8», 5\n",
                None,
            ),
            (
                "«class furl», 20, «class utf8», 5, string, 5\n",
                Some("a file"),
            ),
            ("TIFF picture, 1000, «class PNGf», 500\n", Some("a picture")),
            ("«class abcd», 8\n", Some("something that is not text")),
        ] {
            assert_eq!(unsaved(info), want, "{info:?}");
        }
    }

    #[test]
    fn an_empty_probe_is_refused() {
        assert!(round_trip("").is_err());
    }
}
