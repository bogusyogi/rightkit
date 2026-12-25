//! An engine sidecar's events in the shell's log runtime (feature `logs`): its stderr lines and
//! protocol errors, redacted before they are written, so the app's log export and clear cover them.
//!
//! The supervisor's sinks are plain closures, so the app keeps one [`EngineLog`] in a `static`,
//! wires the sinks to it and [`attach`](EngineLog::attach)es it once the runtime is installed.
//! Events before that are dropped.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use rightkit_logs::{scrub_text, EventRecord, Level, RedactionPolicy};
use serde_json::{Map, Value};
use tauri::{AppHandle, Manager, Wry};

use crate::logs_commands::{now_ms, LogsRuntime};

#[derive(Default)]
pub struct EngineLog {
    app: OnceLock<AppHandle<Wry>>,
}

impl EngineLog {
    pub const fn new() -> Self {
        Self {
            app: OnceLock::new(),
        }
    }

    /// Send later events to `app`'s log runtime. The first call wins.
    pub fn attach(&self, app: &AppHandle<Wry>) {
        let _ = self.app.set(app.clone());
    }

    /// One line of the engine's stderr.
    pub fn stderr(&self, line: &str) {
        self.append(Level::Info, "engine_stderr", "engine", "line", line);
    }

    /// A reply or frame of the engine that broke its protocol.
    pub fn protocol_error(&self, detail: &str) {
        self.append(
            Level::Warn,
            "engine_protocol_error",
            "supervisor",
            "detail",
            detail,
        );
    }

    /// Wait for queued records to reach the file. `false` when there is no runtime or it did not
    /// drain in `timeout`.
    pub fn flush(&self, timeout: Duration) -> bool {
        self.runtime().is_some_and(|runtime| runtime.flush(timeout))
    }

    fn runtime(&self) -> Option<tauri::State<'_, LogsRuntime>> {
        self.app.get()?.try_state::<LogsRuntime>()
    }

    fn append(&self, level: Level, event: &str, source: &str, key: &str, text: &str) {
        if let Some(runtime) = self.runtime() {
            let record = redacted(level, event, source, key, text);
            let _ = runtime.writer().append(record);
        }
    }
}

/// Delete `<dir>/<name>`, the engine log file an app wrote itself before its engine events moved
/// into the shell runtime's log. Diagnostic data only, so a file that is absent or cannot be
/// removed is left as it is. A `name` that is not a plain file name (absolute, `..`, or holding a
/// separator) is refused, so nothing outside `dir` is deleted.
pub fn remove_retired_log(dir: &Path, name: &str) {
    let plain = !name.contains(['/', '\\'])
        && Path::new(name).file_name() == Some(std::ffi::OsStr::new(name));
    if plain {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

fn redacted(level: Level, event: &str, source: &str, key: &str, text: &str) -> EventRecord {
    let mut fields = Value::Object(Map::from_iter([
        ("source".to_owned(), Value::String(source.to_owned())),
        (key.to_owned(), Value::String(scrub_text(text))),
    ]));
    RedactionPolicy::default().redact_value(&mut fields);
    let mut record = EventRecord::new(now_ms(), level, event);
    if let Value::Object(fields) = fields {
        record.fields = fields;
    }
    record
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_file_name_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("logs");
        std::fs::create_dir(&dir).unwrap();
        let outside = root.path().join("keep.log");
        std::fs::write(&outside, b"x").unwrap();
        std::fs::write(dir.join("engine.log"), b"x").unwrap();
        for name in ["../keep.log", "..\\keep.log", outside.to_str().unwrap()] {
            remove_retired_log(&dir, name);
            assert!(outside.exists(), "{name}");
        }
        remove_retired_log(&dir, "engine.log");
        assert!(!dir.join("engine.log").exists());
    }

    #[test]
    fn an_engine_line_is_scrubbed_before_it_is_recorded() {
        let line = "cannot open /Users/ada/clip.mov";
        let record = redacted(Level::Info, "engine_stderr", "engine", "line", line);
        assert_eq!(record.fields["source"], "engine");
        assert_eq!(record.fields["line"], scrub_text(line));
        assert!(!record.fields["line"].to_string().contains("ada"));
    }
}
