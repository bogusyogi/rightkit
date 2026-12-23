//! What the telemetry emitters put on disk. Temporary folders only; the one test that needs the
//! process-wide data root and settings is `structured_recording_evidence_survives_redaction`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rightkit_dictation_telemetry::telemetry;
use rightkit_dictation_telemetry::TelemetrySettings;
use rightkit_transcript_library::delivery::{
    DeliveryOutcome, DeliveryRecord, ForegroundTarget, TargetSnapshot,
};
use serde_json::{json, Value};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "rightkit-telemetry-emit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn parsed_lines(text: &str) -> Vec<Value> {
    text.lines()
        .map(|line| serde_json::from_str(line).expect("valid JSONL"))
        .collect()
}

#[test]
fn an_appended_message_is_one_json_line_with_schema_and_level() {
    let folder = Folder::new();
    let path = folder.0.join("events.jsonl");
    let message = "phase=capture result=ok";

    telemetry::append_or_stderr_to(
        &path,
        json!({ "event": "size_capture", "level": "info", "message": message }),
    );
    telemetry::flush_pending_logs().expect("drain queued diagnostics");

    let events = parsed_lines(&std::fs::read_to_string(&path).expect("log written"));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event"], "size_capture");
    assert_eq!(events[0]["message"], message);
    assert_eq!(events[0]["schema_version"], 1);
    assert_eq!(events[0]["level"], "info");
}

#[test]
fn clipboard_copy_telemetry_never_persists_transcript_content() {
    let folder = Folder::new();
    let path = folder.0.join("events.jsonl");
    let sentinel = "CONFIDENTIAL transcript words must never enter telemetry";

    telemetry::log_clipboard_copy_to(&path, true, sentinel.chars().count());
    telemetry::flush_pending_logs().expect("drain queued diagnostics");

    let written = std::fs::read_to_string(&path).expect("clipboard telemetry event");
    let event: Value = serde_json::from_str(written.lines().last().unwrap()).unwrap();
    assert_eq!(event["event"], "copy_text_to_clipboard");
    assert_eq!(event["text_chars"], sentinel.chars().count());
    assert!(event.get("message").is_none());
    assert!(event.get("head").is_none());
    assert!(!written.contains(sentinel));
    assert!(!written.contains("CONFIDENTIAL"));
}

#[test]
fn append_or_stderr_does_not_panic_on_unwritable_path() {
    let folder = Folder::new();
    let file = folder.0.join("not-a-folder");
    std::fs::write(&file, b"not a directory").unwrap();

    telemetry::append_or_stderr_to(
        &file.join("sub").join("events.jsonl"),
        json!({ "event": "fallback_test", "message": "unwritable" }),
    );
    telemetry::flush_pending_logs().expect("finish failed append attempt");
}

#[test]
fn ordinary_diagnostics_disabled_writes_nothing() {
    let folder = Folder::new();
    let path = folder.0.join("events.jsonl");

    telemetry::append_if_enabled_to(
        &path,
        false,
        json!({ "event": "must_not_persist", "message": "private" }),
    );
    telemetry::flush_pending_logs().expect("drain queued diagnostics");

    assert!(!path.exists());
}

#[test]
fn ordinary_diagnostics_redact_content_and_secrets_before_disk() {
    let folder = Folder::new();
    let path = folder.0.join("events.jsonl");

    telemetry::append_if_enabled_to(
        &path,
        true,
        json!({
            "event": "delivery_error",
            "message": "status=failed retryable=false",
            "target": { "window_title": "Private document" },
            "detail": "gsk_live_1234567890abcdef"
        }),
    );
    telemetry::flush_pending_logs().expect("drain queued diagnostics");

    let written = std::fs::read_to_string(&path).expect("enabled diagnostics log");
    assert!(written.contains("status=failed retryable=false"));
    assert!(!written.contains("Private document"));
    assert!(!written.contains("gsk_live_1234567890abcdef"));
    assert!(written.contains("[redacted:diagnostics]"));
}

#[test]
fn append_rotates_large_events_jsonl() {
    let folder = Folder::new();
    let path = folder.0.join("events.jsonl");
    std::fs::write(&path, vec![b'x'; 10 * 1024 * 1024]).expect("seed large log");

    telemetry::append_or_stderr_to(
        &path,
        json!({ "event": "rotation_test", "message": "after rotate" }),
    );
    telemetry::flush_pending_logs().expect("drain queued diagnostics");

    assert!(folder.0.join("events.jsonl.1").exists());
    let current = std::fs::read_to_string(&path).expect("new current log");
    assert!(current.contains("rotation_test"));
    assert!(std::fs::metadata(&path).unwrap().len() < 1024);
}

fn enabled() -> TelemetrySettings {
    TelemetrySettings {
        developer_mode: false,
        diagnostics_enabled: true,
        app_version: None,
        app_revision: None,
    }
}

#[test]
fn structured_recording_evidence_survives_redaction() {
    let folder = Folder::new();
    assert!(rightkit_dictation_core::app_paths::set_app_data_root(
        folder.0.clone()
    ));
    assert!(rightkit_dictation_telemetry::install_settings_provider(
        enabled
    ));

    telemetry::log_input_trigger("middle_mouse");
    telemetry::log_transcript_final(
        "session-42",
        "private final words",
        Some("private raw words"),
        Some(50_166),
    );
    let target = TargetSnapshot {
        process_id: Some(123),
        process_name: Some("PrivateCustomerApp".to_string()),
        window_title: Some("Confidential customer document".to_string()),
        window_handle: Some(456),
        focused_control_handle: Some(789),
        foreground_target: Some(ForegroundTarget::WindowHandle { handle: 456 }),
        focused_text_input: Some(true),
        is_elevated: Some(false),
        stop_continuity: None,
        exe_path: None,
    };
    let delivery = DeliveryRecord::new(
        "delivery-42",
        "private delivered words",
        DeliveryOutcome::Pasted,
        target,
    )
    .with_raw(Some("private raw words".to_string()), Some(50_166));
    telemetry::log_delivery(&delivery, Some("session-42"), Some(true));
    telemetry::flush_pending_logs().expect("drain queued diagnostics");

    let written = std::fs::read_to_string(telemetry::log_path()).expect("structured log");
    let events = parsed_lines(&written);
    let find = |name: &str| {
        events
            .iter()
            .find(|event| event["event"] == name)
            .unwrap_or_else(|| panic!("missing {name}"))
    };
    assert_eq!(find("input_trigger")["source"], "middle_mouse");
    let transcript = find("transcript_final_received");
    assert_eq!(transcript["session_id"], "session-42");
    assert_eq!(transcript["recording_ms"], 50_166);
    assert_eq!(transcript["text_words"], 3);
    assert_eq!(transcript["raw_text_words"], 3);
    let recorded = find("delivery_recorded");
    assert_eq!(recorded["session_id"], "session-42");
    assert_eq!(recorded["recording_ms"], 50_166);
    assert_eq!(recorded["pre_polish_words"], 3);
    assert_eq!(recorded["delivered_words"], 3);
    assert_eq!(recorded["send_enter"], true);
    assert_eq!(recorded["focus"]["target_kind"], "window_handle");
    assert_eq!(recorded["focus"]["text_input"], true);
    assert_eq!(recorded["focus"]["elevated"], false);
    assert_eq!(recorded["outcome"]["kind"], "paste_keystroke_sent");
    for private in [
        "private final words",
        "private raw words",
        "private delivered words",
        "PrivateCustomerApp",
        "Confidential customer document",
    ] {
        assert!(!written.contains(private), "{private}");
    }
}

/// A sink that blocks on open (a FIFO with no reader) must not hold the producer.
#[cfg(target_os = "macos")]
#[test]
fn blocked_log_sink_does_not_hold_the_recording_producer() {
    use std::os::unix::fs::OpenOptionsExt;

    // `O_NONBLOCK` on macOS; a reader opened this way releases the blocked writer.
    const O_NONBLOCK: i32 = 0x0004;

    let folder = Folder::new();
    let fifo = folder.0.join("blocked.jsonl");
    assert!(std::process::Command::new("/usr/bin/mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let (done, result) = std::sync::mpsc::channel();
    let sink = fifo.clone();
    let producer = std::thread::spawn(move || {
        telemetry::append_or_stderr_to(&sink, json!({ "event": "blocked_sink" }));
        let _ = done.send(());
    });
    let returned = result
        .recv_timeout(std::time::Duration::from_secs(5))
        .is_ok();
    // Always unblock the sink before asserting.
    let _reader = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(&fifo)
        .expect("release blocked writer");
    producer.join().expect("producer thread");
    telemetry::flush_pending_logs().expect("drain after releasing sink");
    assert!(returned, "recording producer waited for log I/O");
}
