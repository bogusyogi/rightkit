//! The one typed wire envelope for Right Suite sidecars and local services.
//!
//! Every app used to carry its own: ScrapeRight `EngineFrame` (hello/ready/
//! request/response/event/bye), HeardRight `EngineFrame` (`schema_name`,
//! `request_id`, `session_id`, `trace_id`, `payload`, `error`) wrapped again
//! by its speech-service `ServiceEnvelope`, CutRight/GenRight their own
//! protocol crates. They all reduce to this set of JSON-lines frames, which is
//! also what `rightkit-job-queue` engines and `rightkit-daemon` hosts speak:
//!
//! ```text
//! {"type":"hello","engine":"x","version":"1","contract_version":1}
//! {"type":"ready"}
//! {"type":"request","id":7,"method":"transcribe","params":{...},"session_id":"s1","trace_id":"t"}
//! {"type":"event","id":7,"event":{...}}                 progress of request 7
//! {"type":"event","session_id":"s1","event":{...}}      unsolicited (no id)
//! {"type":"response","id":7,"ok":true,"result":{...}}
//! {"type":"response","id":7,"ok":false,"error":{"code":"x","message":"y","retryable":false}}
//! {"type":"bye","reason":"shutdown"}
//! ```
//!
//! `method` carries what HeardRight calls `schema_name`; `session_id` and
//! `trace_id` are optional correlation fields that survive the round trip.
//! Parsing is lenient about unknown fields so versions can add to a frame.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A typed error as carried in a failed `response`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireError {
    pub code: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
    /// Optional structured data (e.g. the platform of a `needs_auth`). Absent
    /// or `null` on the wire reads as `None`; written only when present, so
    /// older peers see the frame they always saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl WireError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
            details: None,
        }
    }
    pub fn retryable(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: true,
            details: None,
        }
    }
    /// Attaches structured `details`; `Value::Null` clears them.
    pub fn with_details(mut self, details: Value) -> Self {
        self.details = if details.is_null() {
            None
        } else {
            Some(details)
        };
        self
    }
    pub fn details(&self) -> Option<&Value> {
        self.details.as_ref()
    }
    /// One field of an object `details`, or `None`.
    pub fn detail(&self, key: &str) -> Option<&Value> {
        self.details.as_ref().and_then(|d| d.get(key))
    }
}

/// One frame of the envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Frame {
    /// First frame from the child/host. `engine`, `version`, `contract_version`
    /// are the identity fields every engine already sends; other fields the
    /// peer adds are ignored here (read the raw `Value` to see them).
    Hello {
        #[serde(default)]
        engine: String,
        #[serde(default)]
        version: String,
        #[serde(default)]
        contract_version: u32,
    },
    /// The peer finished its own warm-up (models loaded, snapshots applied).
    Ready,
    Request {
        id: u64,
        method: String,
        #[serde(default)]
        params: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trace_id: Option<String>,
    },
    /// `id` is set for progress of a request, absent for an unsolicited event.
    Event {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        event: Value,
    },
    Response {
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<WireError>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    /// Orderly goodbye; the stream ends next.
    Bye {
        #[serde(default)]
        reason: String,
    },
}

impl Frame {
    pub fn request(id: u64, method: impl Into<String>, params: Value) -> Frame {
        Frame::Request {
            id,
            method: method.into(),
            params,
            session_id: None,
            trace_id: None,
        }
    }
    pub fn ok(id: u64, result: Value) -> Frame {
        Frame::Response {
            id,
            ok: true,
            result: Some(result),
            error: None,
            session_id: None,
        }
    }
    pub fn err(id: u64, error: WireError) -> Frame {
        Frame::Response {
            id,
            ok: false,
            result: None,
            error: Some(error),
            session_id: None,
        }
    }
    pub fn event(id: Option<u64>, event: Value) -> Frame {
        Frame::Event {
            id,
            session_id: None,
            event,
        }
    }
    /// The frame as a JSON value, with the field order and presence the derive writes.
    /// `include_error_retryable` false drops `retryable` from a failed response's `error` (a peer
    /// whose wire `error` is `{code, message}`); it changes nothing in any other frame.
    pub fn to_value(&self, include_error_retryable: bool) -> Value {
        let mut value = serde_json::to_value(self).expect("a wire frame encodes to JSON");
        if !include_error_retryable {
            if let Some(error) = value.get_mut("error").and_then(Value::as_object_mut) {
                error.remove("retryable");
            }
        }
        value
    }
    /// The request id this frame answers or reports on, if any.
    pub fn id(&self) -> Option<u64> {
        match self {
            Frame::Request { id, .. } | Frame::Response { id, .. } => Some(*id),
            Frame::Event { id, .. } => *id,
            _ => None,
        }
    }
}

/// The `hello` a local service host (`rightkit-daemon`) answers with. It is not the engine
/// [`Frame::Hello`]: it carries no `engine` or `contract_version`, and says which service, role and
/// rank answered, the protocol it speaks and what this caller may call. [`ServiceHello::to_value`]
/// writes `{type, ok: true, service, role, rank, version, protocol_major, protocol_minor, methods,
/// frame_limit, max_message, chunk_bytes}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceHello {
    pub service: String,
    pub role: String,
    pub rank: u8,
    pub version: String,
    pub protocol_major: u32,
    pub protocol_minor: u32,
    /// The methods this caller may call.
    pub methods: Vec<String>,
    pub frame_limit: usize,
    pub max_message: usize,
    pub chunk_bytes: usize,
}

#[derive(Serialize)]
struct ServiceHelloWire<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    ok: bool,
    service: &'a str,
    role: &'a str,
    rank: u8,
    version: &'a str,
    protocol_major: u32,
    protocol_minor: u32,
    methods: &'a [String],
    frame_limit: usize,
    max_message: usize,
    chunk_bytes: usize,
}

#[derive(Serialize)]
struct ServiceHelloRefusedWire<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    ok: bool,
    error: &'a Value,
}

impl ServiceHello {
    /// The accepted hello as a JSON value.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(ServiceHelloWire {
            kind: "hello",
            ok: true,
            service: &self.service,
            role: &self.role,
            rank: self.rank,
            version: &self.version,
            protocol_major: self.protocol_major,
            protocol_minor: self.protocol_minor,
            methods: &self.methods,
            frame_limit: self.frame_limit,
            max_message: self.max_message,
            chunk_bytes: self.chunk_bytes,
        })
        .expect("a hello encodes to JSON")
    }

    /// The refusal a service answers a bad or unauthorised `hello` with:
    /// `{"type":"hello","ok":false,"error":<error>}`.
    pub fn refused(error: &Value) -> Value {
        serde_json::to_value(ServiceHelloRefusedWire {
            kind: "hello",
            ok: false,
            error,
        })
        .expect("a hello refusal encodes to JSON")
    }
}
