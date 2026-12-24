//! Where the host's log and event lines go. Ids and words only.

use serde_json::Value;

pub trait HostSink {
    /// Publishes an event on the host's bus.
    fn emit(&self, topic: &str, fields: Value);
    fn info(&self, event: &str, fields: Value);
    fn warn(&self, event: &str, fields: Value);
    fn error(&self, event: &str, fields: Value);
}
