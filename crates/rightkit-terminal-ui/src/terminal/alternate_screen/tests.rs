//! Mouse capture is cleaned up when the alternate screen's input setup or teardown fails.

#![cfg(unix)]

use super::*;
use std::num::NonZeroU16;

// Capture-specific tests must not inherit the tmux session running the test binary.
fn enter_with_mouse_enabled(
    screen: &AlternateScreen,
    writer: &mut impl Write,
    capture_mouse: bool,
) -> Result<()> {
    screen.enter(writer, capture_mouse)?;
    if screen
        .mouse_capture_disabled
        .swap(/*val*/ false, Ordering::Relaxed)
        && capture_mouse
    {
        screen.configure_input(writer, capture_mouse)?;
    }
    Ok(())
}

struct FailOnce {
    output: Vec<u8>,
    sequence: &'static [u8],
    failed: bool,
}

impl Write for FailOnce {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        if bytes == self.sequence && !self.failed {
            self.failed = true;
            return Err(std::io::Error::other("injected cleanup write failure"));
        }
        self.output.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

#[test]
fn failed_mouse_encoding_setup_is_cleaned_up() {
    let screen = AlternateScreen::default();
    let mut output = Vec::new();
    enter_with_mouse_enabled(&screen, &mut output, /*capture_mouse*/ false).unwrap();
    let mut writer = FailOnce {
        output,
        sequence: b"\x1b[?1006h",
        failed: false,
    };

    assert!(
        screen
            .configure_input(&mut writer, /*capture_mouse*/ true)
            .is_err()
    );
    screen.leave(&mut writer).unwrap();

    let mut terminal = vt100::Parser::new(
        /*rows*/ NonZeroU16::new(24).unwrap(),
        /*cols*/ NonZeroU16::new(80).unwrap(),
        /*scrollback_len*/ 0,
    );
    terminal.process(&writer.output);
    assert_eq!(
        (
            terminal.screen().alternate_screen(),
            terminal.screen().mouse_protocol_mode(),
            terminal.screen().mouse_protocol_encoding(),
        ),
        (
            false,
            vt100::MouseProtocolMode::None,
            vt100::MouseProtocolEncoding::Default,
        ),
    );
}

#[test]
fn failed_mouse_cleanup_still_leaves_owned_screen_and_remains_retryable() {
    let screen = AlternateScreen::default();
    let mut output = Vec::new();
    enter_with_mouse_enabled(&screen, &mut output, /*capture_mouse*/ true).unwrap();
    let mut writer = FailOnce {
        output,
        sequence: b"\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l",
        failed: false,
    };
    assert!(screen.leave(&mut writer).is_err());
    for sequence in [
        b"\x1b[?1003l",
        b"\x1b[?1002l",
        b"\x1b[?1000l",
        b"\x1b[?1006l",
    ] {
        assert!(
            writer
                .output
                .windows(sequence.len())
                .any(|bytes| bytes == sequence)
        );
    }
    assert_eq!(
        (
            screen.active.load(Ordering::Relaxed),
            screen.mouse_active.load(Ordering::Relaxed)
        ),
        (false, true),
    );
    screen
        .restore(&mut writer, KeyboardRestore::ResetAfterExit)
        .unwrap();
    let mut terminal = vt100::Parser::new(
        /*rows*/ NonZeroU16::new(24).unwrap(),
        /*cols*/ NonZeroU16::new(80).unwrap(),
        /*scrollback_len*/ 0,
    );
    terminal.process(&writer.output);
    assert_eq!(
        (
            screen.active.load(Ordering::Relaxed),
            screen.mouse_active.load(Ordering::Relaxed),
            terminal.screen().alternate_screen(),
            terminal.screen().mouse_protocol_mode(),
        ),
        (false, false, false, vt100::MouseProtocolMode::None),
    );
}
