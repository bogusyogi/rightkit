//! Read tmux's current input settings with one probe shared by keyboard and mouse setup.
//!
//! Mouse capture is suppressed only when the containing session explicitly reports mouse off.
//! Missing tmux or an inconclusive probe preserves the normal input policy.

use rightkit_child_process::{OwnedCommand, StreamOptions, run_streaming};
use std::ffi::OsStr;
use std::path::Path;

/// Capture policy for the current terminal setup, shared by fullscreen and overlays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum MouseCapture {
    #[default]
    Enabled,
    DisabledByTmux,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Options {
    pub(super) extended_keys_format: Option<String>,
    pub(super) mouse_capture: MouseCapture,
}

/// Adapted seam for the donor's `codex_utils_path::system_executable`: locate
/// `name` on `PATH`. tmux is a POSIX subsystem so PATH lookup suffices; no
/// PATHEXT probing is needed.
pub(crate) fn system_executable(name: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Adapted seam for the donor's `codex_utils_path::system_path`: the sanitized
/// PATH the probe subprocess should see.
pub(crate) fn system_path() -> std::io::Result<std::ffi::OsString> {
    std::env::var_os("PATH")
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "PATH is not set"))
}

pub(super) fn options() -> Options {
    let pane = std::env::var("TMUX_PANE").ok();
    if std::env::var_os("TMUX").is_none() && pane.is_none() {
        return Options::default();
    }
    let Some(executable) = system_executable("tmux") else {
        return Options::default();
    };
    let Ok(path) = system_path() else {
        return Options::default();
    };
    read_options(pane.as_deref(), |args| run_probe(&executable, &path, args))
}

/// One tmux probe through the shared child-process owner: no deadline (as the old `output()` call
/// had), hidden console window, null stdin, stderr discarded, stdout collected in full.
fn run_probe(executable: &Path, path: &OsStr, args: &[&str]) -> Option<Vec<u8>> {
    let mut owned = OwnedCommand::new(executable);
    owned.command_mut().env("PATH", path).args(args);
    let options = StreamOptions::new().stdout_tail_cap(0).stderr_tail_cap(0);
    let mut stdout = Vec::new();
    let output = run_streaming(
        owned,
        &options,
        &|| false,
        &mut |chunk: &[u8]| stdout.extend_from_slice(chunk),
        &mut |_line: &str| {},
    )
    .ok()?;
    output.status.success().then_some(stdout)
}

fn read_options(pane: Option<&str>, mut run: impl FnMut(&[&str]) -> Option<Vec<u8>>) -> Options {
    let mut args = vec!["display-message", "-p"];
    if let Some(pane) = pane {
        args.extend(["-t", pane]);
    }
    args.push("#{extended-keys-format}\t#{mouse}");
    let mut options = Options::default();
    if let Some(output) = run(&args).and_then(|output| String::from_utf8(output).ok())
        && let Some((format, mouse)) = output.trim_end_matches(['\r', '\n']).split_once('\t')
    {
        options.extended_keys_format =
            (!format.trim().is_empty()).then(|| format.trim().to_owned());
        if matches!(mouse.trim(), "0" | "off") {
            options.mouse_capture = MouseCapture::DisabledByTmux;
        }
    }
    // Preserve keyboard compatibility with tmux versions that cannot expand the format.
    if options.extended_keys_format.is_none() {
        options.extended_keys_format = run(&["show-options", "-gqv", "extended-keys-format"])
            .and_then(|output| String::from_utf8(output).ok())
            .map(|output| output.trim().to_owned())
            .filter(|output| !output.is_empty());
    }
    options
}

#[cfg(test)]
mod tests {
    use super::{MouseCapture, Options, read_options};

    #[test]
    fn input_probe_targets_the_containing_pane_and_only_disables_confirmed_mouse_off() {
        for (mouse, mouse_capture) in [
            ("0", MouseCapture::DisabledByTmux),
            ("off", MouseCapture::DisabledByTmux),
            ("1", MouseCapture::Enabled),
            ("on", MouseCapture::Enabled),
            ("unknown", MouseCapture::Enabled),
        ] {
            let mut calls = Vec::new();
            let options = read_options(Some("%42"), |args| {
                calls.push(args.join(" "));
                Some(format!("csi-u\t{mouse}\n").into_bytes())
            });
            assert_eq!(
                options,
                Options {
                    extended_keys_format: Some("csi-u".to_owned()),
                    mouse_capture,
                },
                "mouse {mouse}"
            );
            assert_eq!(
                calls,
                ["display-message -p -t %42 #{extended-keys-format}\t#{mouse}"]
            );
        }
    }

    #[test]
    fn keyboard_fallback_preserves_confirmed_mouse_policy_without_guessing_on_failure() {
        for (output, mouse_capture) in [
            (Some(b"\t0\n".to_vec()), MouseCapture::DisabledByTmux),
            (Some(b"\t\n".to_vec()), MouseCapture::Enabled),
            (Some(vec![0xff]), MouseCapture::Enabled),
            (None, MouseCapture::Enabled),
        ] {
            let mut calls = Vec::new();
            let options = read_options(None, |args| {
                calls.push(args.join(" "));
                if args[0] == "display-message" {
                    output.clone()
                } else {
                    Some(b"xterm\n".to_vec())
                }
            });
            assert_eq!(
                options,
                Options {
                    extended_keys_format: Some("xterm".to_owned()),
                    mouse_capture,
                }
            );
            assert_eq!(
                calls,
                [
                    "display-message -p #{extended-keys-format}\t#{mouse}",
                    "show-options -gqv extended-keys-format",
                ]
            );
        }
        assert_eq!(read_options(Some("%42"), |_| None), Options::default());
    }
}
