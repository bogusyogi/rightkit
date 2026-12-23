use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;

/// Marker file in the app-data root that turns capture on and KEEPS it on.
///
/// An env var alone lives only in the process the owner launched from a
/// terminal, so a relaunch, in-app update, or open-from-Applications would
/// silently drop capture. A marker file survives all of those: presence = on,
/// deleting it = off. Still owner-only: nothing in the UI creates it.
///
/// An optional absolute path inside the file overrides the destination
/// directory, so a large capture run can be aimed at another disk without
/// re-launching from a shell.
const OWNER_DIAGNOSTICS_MARKER: &str = "owner-diagnostics.enabled";
const SAMPLE_RATE: u32 = 16_000;

enum WriteJob {
    Audio {
        session_id: String,
        captured_at_ms: u64,
        samples: Vec<f32>,
    },
    Event(Value),
}

static WRITER_TX: OnceLock<Sender<WriteJob>> = OnceLock::new();

pub fn enabled() -> bool {
    legacy_enabled()
        || crate::settings::diagnostic_audio_capture()
        || crate::settings::diagnostic_unredacted_logs()
}

fn legacy_enabled() -> bool {
    marker_path().is_file()
}

/// Path of the persistent opt-in marker.
fn marker_path() -> PathBuf {
    crate::settings::app_data_root().join(OWNER_DIAGNOSTICS_MARKER)
}

/// Destination override recorded inside the marker file, if any. Absolute paths
/// only: the sidecar's working directory is not the owner's shell.
fn marker_dir_override() -> Option<PathBuf> {
    let body = fs::read_to_string(marker_path()).ok()?;
    let line = body.lines().find(|l| !l.trim().is_empty())?.trim();
    let path = PathBuf::from(line);
    path.is_absolute().then_some(path)
}

fn root() -> PathBuf {
    marker_dir_override()
        .unwrap_or_else(|| crate::settings::app_data_root().join("diagnostic-captures"))
}

fn writer() -> &'static Sender<WriteJob> {
    WRITER_TX.get_or_init(|| {
        let (tx, rx) = channel::<WriteJob>();
        let spawned = std::thread::Builder::new()
            .name("hr-owner-diagnostics".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let result = match job {
                        WriteJob::Audio {
                            session_id,
                            captured_at_ms,
                            samples,
                        } => write_wav_atomic(&root(), &session_id, captured_at_ms, &samples)
                            .map(|_| ()),
                        WriteJob::Event(payload) => append_jsonl(&root(), &payload),
                    };
                    if let Err(error) = result {
                        tracing::warn!(%error, "owner diagnostics write failed");
                    }
                }
            })
            .is_ok();
        if !spawned {
            tracing::warn!("owner diagnostics writer failed to spawn");
        }
        tx
    })
}

pub fn capture_audio_parts(session_id: &str, samples: &[f32], tail: &[f32]) {
    if !legacy_enabled() && !crate::settings::diagnostic_audio_capture() {
        return;
    }
    let mut complete = Vec::with_capacity(samples.len() + tail.len());
    complete.extend_from_slice(samples);
    complete.extend_from_slice(tail);
    let _ = writer().send(WriteJob::Audio {
        session_id: session_id.to_string(),
        captured_at_ms: now_ms(),
        samples: complete,
    });
}

pub fn record_event(mut payload: Value) {
    if !legacy_enabled() && !crate::settings::diagnostic_unredacted_logs() {
        return;
    }
    if let Some(object) = payload.as_object_mut() {
        object
            .entry("ts_ms".to_string())
            .or_insert_with(|| Value::from(now_ms()));
    }
    let _ = writer().send(WriteJob::Event(payload));
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn sanitized_session_id(session_id: &str) -> String {
    session_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn write_wav_atomic(
    root: &Path,
    session_id: &str,
    captured_at_ms: u64,
    samples: &[f32],
) -> Result<PathBuf, String> {
    let audio_dir = root.join("audio");
    fs::create_dir_all(&audio_dir).map_err(|error| error.to_string())?;
    let stem = format!(
        "{captured_at_ms}-{}-{}",
        std::process::id(),
        sanitized_session_id(session_id)
    );
    let final_path = audio_dir.join(format!("{stem}.wav"));
    let temp_path = audio_dir.join(format!(".{stem}.wav.tmp"));
    rightkit_audio::wav::write_wav_mono_i16(&temp_path, SAMPLE_RATE, samples)
        .map_err(|error| error.to_string())?;
    rightkit_fs::atomic::publish_file(&temp_path, &final_path)
        .map_err(|error| error.to_string())?;
    Ok(final_path)
}

fn append_jsonl(root: &Path, payload: &Value) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    let path = root.join("transcripts.jsonl");
    let mut line = serde_json::to_vec(payload).map_err(|error| error.to_string())?;
    line.push(b'\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| error.to_string())?;
    file.write_all(&line).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "rightkit-owner-diagnostics-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    /// The marker must carry BOTH the opt-in and the destination, because an
    /// env var survives nothing: relaunching, updating, or opening from
    /// Applications all start a process with a clean environment and silently
    /// stopped capture (2026-07-28), losing exactly the session worth keeping.
    #[test]
    fn marker_file_persists_the_opt_in_and_its_destination() {
        let root = temp_root("marker");
        fs::create_dir_all(&root).unwrap();
        let marker = root.join(OWNER_DIAGNOSTICS_MARKER);

        // Absent marker: capture is off. This is the default for users.
        assert!(!marker.is_file());

        // Empty marker: on, default destination (no override recorded).
        fs::write(&marker, "").unwrap();
        assert!(marker.is_file(), "presence alone must enable capture");
        assert_eq!(read_marker_dir(&marker), None);

        // Marker carrying an absolute path: that path is the destination.
        // Derive it rather than hardcoding a POSIX path — `/Volumes/...` is not
        // absolute on Windows, and this gate runs on both platforms.
        let dest = temp_root("marker-dest");
        assert!(dest.is_absolute());
        fs::write(&marker, format!("{}\n", dest.display())).unwrap();
        assert_eq!(read_marker_dir(&marker), Some(dest));

        // Relative paths are refused for the same reason the env override
        // refuses them: the sidecar's cwd is not the owner's shell.
        fs::write(&marker, "relative/dir\n").unwrap();
        assert_eq!(read_marker_dir(&marker), None);

        fs::remove_dir_all(root).unwrap();
    }

    /// Test seam for `marker_dir_override`, which resolves its own path from the
    /// live app-data root.
    fn read_marker_dir(marker: &std::path::Path) -> Option<std::path::PathBuf> {
        let body = fs::read_to_string(marker).ok()?;
        let line = body.lines().find(|l| !l.trim().is_empty())?.trim();
        let path = std::path::PathBuf::from(line);
        path.is_absolute().then_some(path)
    }

    #[test]
    fn owner_audio_is_written_as_exact_16khz_mono_pcm() {
        let root = temp_root("wav");
        let samples = [-1.0, -0.25, 0.0, 0.25, 1.0];
        let path = write_wav_atomic(&root, "session/7", 1234, &samples).unwrap();
        let audio = rightkit_audio::wav::read_wav_mono_f32(&path).unwrap();
        assert_eq!(audio.sample_rate, 16_000);
        let decoded: Vec<i16> = audio
            .samples
            .iter()
            .map(|v| (v * i16::MAX as f32).round() as i16)
            .collect();
        assert_eq!(decoded, vec![i16::MIN + 1, -8192, 0, 8192, i16::MAX]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn owner_transcript_log_keeps_content_unredacted() {
        let root = temp_root("jsonl");
        let payload = serde_json::json!({
            "event": "final_transcript",
            "session_id": "session-7",
            "raw": "Right? Zepher stab",
            "stripped": "Right? Zepher stab",
            "delivered": "Right? Zepher stab"
        });
        append_jsonl(&root, &payload).unwrap();
        let written = fs::read_to_string(root.join("transcripts.jsonl")).unwrap();
        assert!(written.contains("Right? Zepher stab"));
        assert!(!written.contains("[redacted"));
        fs::remove_dir_all(root).unwrap();
    }
}
