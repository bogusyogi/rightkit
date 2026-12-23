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

/// Runs `body`, then puts the pasteboard's earlier text back whatever `body` answered. Non-text contents are not kept.
/// The earlier text is read before `body` runs; when it cannot be read, `body` does not run.
pub fn preserving<T>(body: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let prior = read()?;
    then_restore(body(), || write(&prior))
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
    fn an_empty_probe_is_refused() {
        assert!(round_trip("").is_err());
    }
}
