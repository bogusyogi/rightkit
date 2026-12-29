//! mpv JSON IPC messages: the requests this crate sends and the messages it reads back.
//!
//! Only the fixed requests built here ever reach mpv. Nothing from a caller is spliced into a command
//! name or an option: values go in as JSON values in their own array slot.

use serde_json::{json, Value};

/// Property observations this crate registers. The number is mpv's observation id.
pub const OBSERVED: &[(u64, &str)] = &[
    (1, "pause"),
    (2, "time-pos"),
    (3, "duration"),
    (4, "volume"),
    (5, "speed"),
    (6, "track-list"),
    (7, "hwdec-current"),
    (8, "idle-active"),
    (9, "eof-reached"),
    (10, "media-title"),
    (11, "paused-for-cache"),
    (12, "chapter-list"),
    (13, "mouse-pos"),
    (14, "sub-delay"),
];

/// One request line (newline-terminated JSON) carrying `request_id`.
pub fn request(request_id: u64, command: Value) -> String {
    let mut line = json!({ "command": command, "request_id": request_id }).to_string();
    line.push('\n');
    line
}

pub fn observe(id: u64, name: &str) -> Value {
    json!(["observe_property", id, name])
}

pub fn set_property(name: &str, value: Value) -> Value {
    json!(["set_property", name, value])
}

const INPUT_MESSAGE: &str = "rk-input";

/// Binds `key` in mpv's window to a fixed mpv command.
pub fn bind(key: &str, command: &str) -> Value {
    json!(["keybind", key, command])
}

/// Binds `key` in mpv's window to tell the host about it, as [`Incoming::Input`] `name`.
pub fn forward(key: &str, name: &str) -> Value {
    bind(key, &format!("script-message {INPUT_MESSAGE} {name}"))
}

/// A message read from mpv.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// The reply to a request.
    Reply {
        request_id: u64,
        ok: bool,
        error: String,
    },
    /// An observed property changed (`data` is `Value::Null` when the property is unavailable).
    Property { name: String, data: Value },
    /// A new file started loading.
    StartFile,
    /// The file was loaded and playback can start.
    FileLoaded,
    /// The current file ended; `reason` is mpv's (`eof`, `stop`, `quit`, `error`, `redirect`, `unknown`).
    EndFile {
        reason: String,
        error: Option<String>,
    },
    /// A key or click the host asked mpv to pass on (see [`forward`]).
    Input(String),
    /// mpv is shutting down.
    Shutdown,
    /// Anything else (log lines, other events). Ignored.
    Other,
}

/// Reads one message from the IPC channel. A value of the wrong shape is `None`.
pub fn parse(v: &Value) -> Option<Incoming> {
    let obj = v.as_object()?;
    if let Some(event) = obj.get("event").and_then(Value::as_str) {
        return Some(match event {
            "property-change" => Incoming::Property {
                name: obj.get("name")?.as_str()?.to_owned(),
                data: obj.get("data").cloned().unwrap_or(Value::Null),
            },
            "start-file" => Incoming::StartFile,
            "file-loaded" => Incoming::FileLoaded,
            "end-file" => Incoming::EndFile {
                reason: obj
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned(),
                error: obj
                    .get("file_error")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            },
            "client-message" => {
                match obj.get("args").and_then(Value::as_array).map(Vec::as_slice) {
                    Some([Value::String(kind), Value::String(name)]) if kind == INPUT_MESSAGE => {
                        Incoming::Input(name.clone())
                    }
                    _ => Incoming::Other,
                }
            }
            "shutdown" => Incoming::Shutdown,
            _ => Incoming::Other,
        });
    }
    if let Some(id) = obj.get("request_id").and_then(Value::as_u64) {
        let error = obj
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        return Some(Incoming::Reply {
            request_id: id,
            ok: error == "success",
            error,
        });
    }
    Some(Incoming::Other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Option<Incoming> {
        super::parse(&serde_json::from_str(line).ok()?)
    }

    // rk-test: pure
    #[test]
    fn requests_are_single_json_lines() {
        let line = request(7, set_property("pause", json!(true)));
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1);
        let v: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(v["request_id"], 7);
        assert_eq!(v["command"], json!(["set_property", "pause", true]));
    }

    // rk-test: pure
    #[test]
    fn hostile_values_stay_values() {
        // A title or path with quotes and newlines is a JSON string, never a second command.
        let line = request(
            1,
            json!(["loadfile", "a\"\n{\"command\":[\"quit\"]}", "replace"]),
        );
        assert_eq!(line.matches('\n').count(), 1);
    }

    // rk-test: pure
    #[test]
    fn parses_events_and_replies() {
        assert_eq!(
            parse(r#"{"event":"property-change","id":2,"name":"time-pos","data":12.5}"#),
            Some(Incoming::Property {
                name: "time-pos".into(),
                data: json!(12.5)
            })
        );
        assert_eq!(
            parse(r#"{"event":"property-change","id":3,"name":"duration"}"#),
            Some(Incoming::Property {
                name: "duration".into(),
                data: Value::Null
            })
        );
        assert_eq!(
            parse(r#"{"event":"end-file","reason":"error","file_error":"loading failed"}"#),
            Some(Incoming::EndFile {
                reason: "error".into(),
                error: Some("loading failed".into())
            })
        );
        assert_eq!(
            parse(r#"{"event":"start-file","playlist_entry_id":1}"#),
            Some(Incoming::StartFile)
        );
        assert_eq!(
            parse(r#"{"request_id":4,"error":"success","data":null}"#),
            Some(Incoming::Reply {
                request_id: 4,
                ok: true,
                error: "success".into()
            })
        );
        assert_eq!(
            parse(r#"{"request_id":5,"error":"property unavailable"}"#),
            Some(Incoming::Reply {
                request_id: 5,
                ok: false,
                error: "property unavailable".into()
            })
        );
        assert_eq!(parse("not json"), None);
        assert_eq!(parse(r#"{"event":"log-message"}"#), Some(Incoming::Other));
    }
}
