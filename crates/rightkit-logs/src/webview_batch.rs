//! Log events a web page sends to its host. The page is untrusted: text is scrubbed, the event name
//! and the batch are cut to a length, and any other level is `info`.

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::{cap_batch, scrub_value, EventRecord, Level, DEFAULT_BATCH_CAP};

const NAME_CAP: usize = 96;

#[derive(Deserialize)]
pub struct WebviewEvent {
    #[serde(default)]
    ts_ms: i64,
    #[serde(default)]
    level: String,
    event: String,
    #[serde(flatten)]
    fields: Map<String, Value>,
}

impl WebviewEvent {
    fn into_record(self, source: &str, prefix: &str) -> EventRecord {
        let mut scrubbed = Value::Object(self.fields);
        scrub_value(&mut scrubbed);
        let mut fields = match scrubbed {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        fields.insert("source".into(), Value::from(source));
        if self.ts_ms > 0 {
            fields.insert("page_ts_ms".into(), Value::from(self.ts_ms));
        }
        let name: String = self.event.chars().take(NAME_CAP).collect();
        let level = match self.level.as_str() {
            "error" => Level::Error,
            "warn" => Level::Warn,
            _ => Level::Info,
        };
        let mut record = EventRecord::new(self.ts_ms, level, format!("{prefix}{name}"));
        record.fields = fields;
        record
    }
}

/// The records of one batch: `source` is their `source` field and `prefix` starts every name.
pub fn webview_batch(events: Vec<WebviewEvent>, source: &str, prefix: &str) -> Vec<EventRecord> {
    cap_batch(
        events
            .into_iter()
            .map(|event| event.into_record(source, prefix))
            .collect(),
        DEFAULT_BATCH_CAP,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_page_event_is_named_and_marked_by_the_host() {
        let event: WebviewEvent = serde_json::from_value(json!({
            "ts_ms": 5, "level": "fatal", "event": "x".repeat(200), "source": "forged", "n": 1,
        }))
        .expect("event");
        let records = webview_batch(vec![event], "webview", "web.");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].event, format!("web.{}", "x".repeat(96)));
        assert_eq!(records[0].fields["source"], "webview");
        assert_eq!(records[0].fields["page_ts_ms"], 5);
        assert_eq!(records[0].fields["n"], 1);
        assert!(matches!(records[0].level, Level::Info));
    }
}
