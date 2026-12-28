//! How long after its start a host reached each stage, for comparing two builds or runs.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

struct Spans {
    began: Option<Instant>,
    reached: Vec<(&'static str, Duration)>,
}

/// Put one in a `static`. Only the first arrival at a stage counts.
pub struct StartSpans(Mutex<Spans>);

impl StartSpans {
    pub const fn new() -> Self {
        Self(Mutex::new(Spans {
            began: None,
            reached: Vec::new(),
        }))
    }

    /// The start every span is measured from.
    pub fn begin(&self) {
        let mut spans = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        spans.began.get_or_insert_with(Instant::now);
    }

    /// Does nothing before [`begin`](Self::begin) or for a stage already reached.
    pub fn mark(&self, stage: &'static str) {
        let mut spans = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(began) = spans.began else {
            return;
        };
        if spans.reached.iter().all(|(name, _)| *name != stage) {
            spans.reached.push((stage, began.elapsed()));
        }
    }

    /// An object of stage name to milliseconds since the start.
    pub fn report(&self) -> Value {
        let spans = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let fields: Map<String, Value> = spans
            .reached
            .iter()
            .map(|(name, after)| {
                let ms = u64::try_from(after.as_millis()).unwrap_or(u64::MAX);
                ((*name).to_string(), Value::from(ms))
            })
            .collect();
        Value::Object(fields)
    }
}

impl Default for StartSpans {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_keeps_its_first_time_and_nothing_counts_before_the_start() {
        let spans = StartSpans::new();
        spans.mark("early");
        spans.begin();
        spans.mark("ready");
        let first = spans.report();
        std::thread::sleep(Duration::from_millis(5));
        spans.begin();
        spans.mark("ready");
        assert_eq!(spans.report(), first);
        assert!(first.get("early").is_none());
        assert!(first["ready"].is_u64());
    }
}
