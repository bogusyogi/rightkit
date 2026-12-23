//! The keyboard chord, desktop focus, paste target window and speaker playback a delivery journey
//! needs.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rightkit_automation::win::input::{send_input_batch, vk, RawInput};

use crate::harness::Scenario;
use crate::live_app::wait_until;
use crate::util::sleep_ms;

const PASTE_TARGET_SCRIPT: &str = include_str!("paste_target.ps1");
const PLAY_WAV_SCRIPT: &str = include_str!("play_wav.ps1");
const KEY_D: u16 = 0x44;
const CHORD_HOLD_MS: u64 = 80;
const DESKTOP_IMAGE: &str = "explorer.exe";
const DESKTOP_WAIT: Duration = Duration::from_secs(4);
const DESKTOP_POLL_MS: u64 = 200;

/// Presses `keys` in order, holds, and releases them in reverse order.
pub fn press_chord(keys: &[u16], hold_ms: u64) -> Result<(), String> {
    let downs: Vec<RawInput> = keys.iter().map(|key| RawInput::key_down(*key)).collect();
    let ups: Vec<RawInput> = keys
        .iter()
        .rev()
        .map(|key| RawInput::key_up(*key))
        .collect();
    send_input_batch(&downs).map_err(|error| format!("{error:?}"))?;
    sleep_ms(hold_ms);
    send_input_batch(&ups).map_err(|error| format!("{error:?}"))?;
    Ok(())
}

/// Holds `key` for `hold_ms` and returns the moment just before its release. `name` is the key's
/// name in errors.
pub fn hold_key(key: u16, name: &str, hold_ms: u64) -> Result<Instant, String> {
    send_input_batch(&[RawInput::key_down(key)])
        .map_err(|error| format!("press {name}: {error:?}"))?;
    sleep_ms(hold_ms);
    let released = Instant::now();
    send_input_batch(&[RawInput::key_up(key)])
        .map_err(|error| format!("release {name}: {error:?}"))?;
    Ok(released)
}

/// The lower-case image name of the process that owns the foreground window.
pub fn foreground_image() -> Option<String> {
    let front = crate::focus_watch::frontmost()?;
    let pid = front.split(':').next()?.to_string();
    let listing = rightkit_child_process::command_std("tasklist.exe")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&listing.stdout).to_lowercase();
    text.split(',')
        .next()
        .map(|field| field.trim().trim_matches('"').to_string())
}

fn desktop_has_foreground() -> bool {
    let deadline = Instant::now() + DESKTOP_WAIT;
    while Instant::now() < deadline {
        if foreground_image().as_deref() == Some(DESKTOP_IMAGE) {
            return true;
        }
        sleep_ms(DESKTOP_POLL_MS);
    }
    false
}

/// Restores the windows Win+D hid when dropped.
pub struct DesktopHold {
    toggled: bool,
}

impl Drop for DesktopHold {
    fn drop(&mut self) {
        if self.toggled {
            if let Err(error) = press_chord(&[vk::LWIN, KEY_D], CHORD_HOLD_MS) {
                eprintln!("restore the windows hidden by Win+D: {error}");
            }
        }
    }
}

/// Gives the desktop the foreground with Win+D.
pub fn focus_desktop() -> Result<DesktopHold, String> {
    let mut hold = DesktopHold { toggled: false };
    for _ in 0..2 {
        press_chord(&[vk::LWIN, KEY_D], CHORD_HOLD_MS)
            .map_err(|error| format!("press Win+D: {error}"))?;
        hold.toggled = !hold.toggled;
        if desktop_has_foreground() {
            return Ok(hold);
        }
    }
    Err(format!(
        "the desktop did not take the foreground after Win+D: {:?}",
        foreground_image()
    ))
}

fn powershell(script: &Path) -> Command {
    let mut command = rightkit_child_process::command_std("powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn remove_if_present(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        assert!(
            error.kind() == std::io::ErrorKind::NotFound,
            "remove {}: {error}",
            path.display()
        );
    }
}

struct Target(Child);

impl Drop for Target {
    fn drop(&mut self) {
        if let Err(error) = self.0.kill() {
            eprintln!("paste target kill: {error}");
        }
        if let Err(error) = self.0.wait() {
            eprintln!("paste target wait: {error}");
        }
    }
}

/// A foreground window with one text box, whose content the journey reads back.
pub struct PasteTarget {
    _window: std::io::Result<Target>,
    script: PathBuf,
    out: PathBuf,
    ready: PathBuf,
}

impl PasteTarget {
    /// Opens the window titled `title`; its temp files start with `file_prefix`. Panics unless it
    /// becomes the foreground window.
    pub fn open(sc: &Scenario, title: &str, file_prefix: &str, label: &str) -> PasteTarget {
        let base = std::env::temp_dir().join(format!(
            "{file_prefix}-paste-{}-{label}",
            std::process::id()
        ));
        let script = PathBuf::from(format!("{}.ps1", base.display()));
        let out = PathBuf::from(format!("{}.txt", base.display()));
        let ready = PathBuf::from(format!("{}.ready", out.display()));
        remove_if_present(&out);
        remove_if_present(&ready);
        let written = std::fs::write(&script, PASTE_TARGET_SCRIPT);
        assert!(written.is_ok(), "write {}: {written:?}", script.display());
        let spawned = powershell(&script)
            .arg("-Out")
            .arg(&out)
            .arg("-Title")
            .arg(title)
            .spawn();
        assert!(
            spawned.is_ok(),
            "start the paste target window: {spawned:?}"
        );
        let target = PasteTarget {
            _window: spawned.map(Target),
            script,
            out,
            ready,
        };
        let foreground: String = wait_until(
            "the paste target window did not open within 30 s",
            Duration::from_secs(30),
            || {
                Ok(std::fs::read_to_string(&target.ready)
                    .ok()
                    .filter(|text| !text.trim().is_empty()))
            },
        );
        sc.note(format!(
            "{label}: paste target foreground {}",
            foreground.trim()
        ));
        assert_eq!(
            foreground.trim(),
            "True",
            "the paste target window did not become the foreground window"
        );
        target
    }

    /// Waits for at least `floor` words containing `word` in the text box.
    pub fn wait_pasted(&self, floor: usize, word: &str) -> String {
        let pasted: String = wait_until(
            "the pasted transcript in the paste target's text box",
            Duration::from_secs(10),
            || {
                let text = std::fs::read_to_string(&self.out).unwrap_or_default();
                if text.split_whitespace().count() >= floor && text.to_lowercase().contains(word) {
                    return Ok(Some(text));
                }
                Err(format!("the text box holds: {text:?}"))
            },
        );
        pasted.trim().to_string()
    }
}

impl Drop for PasteTarget {
    fn drop(&mut self) {
        for path in [&self.script, &self.out, &self.ready] {
            if let Err(error) = std::fs::remove_file(path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("remove {}: {error}", path.display());
                }
            }
        }
    }
}

/// Plays `wav` on the default speakers at `level` (0 to 1), unmuted, and restores both.
pub fn play_wav_on_speakers(wav: &Path, level: f32) -> Result<(), String> {
    let script =
        std::env::temp_dir().join(format!("rightkit-qa-play-{}.ps1", crate::util::new_id()));
    std::fs::write(&script, PLAY_WAV_SCRIPT)
        .map_err(|error| format!("write {}: {error}", script.display()))?;
    let played = powershell(&script)
        .arg("-Wav")
        .arg(wav)
        .arg("-Level")
        .arg(level.to_string())
        .status();
    remove_if_present(&script);
    match played {
        Ok(status) if status.success() => Ok(()),
        other => Err(format!("{other:?}")),
    }
}
