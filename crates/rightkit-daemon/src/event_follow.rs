//! A client's place in a daemon's event stream: the cursor to resume from, retried delivery of
//! each frame, and the ids already dealt with.

use std::collections::VecDeque;
use std::time::Duration;

use serde_json::{json, Value};

#[derive(Debug, Default)]
pub struct EventFollow {
    cursor: Option<u64>,
    seen: VecDeque<String>,
}

/// How often a failed frame is tried, and the pause after each failure.
#[derive(Clone, Copy, Debug)]
pub struct Retry {
    pub tries: usize,
    pub pause: Duration,
}

impl EventFollow {
    /// Subscribe parameters for `topics`, resuming after the last frame taken.
    pub fn params(&self, topics: &[&str]) -> Value {
        let mut params = json!({"topics": topics});
        if let Some(cursor) = self.cursor {
            params["after"] = json!(cursor);
        }
        params
    }

    /// Hands `frame` to `handle`, again after a failure, then moves past it either way.
    pub fn deliver<E>(
        &mut self,
        frame: &Value,
        retry: Retry,
        mut handle: impl FnMut(&Value, &mut Self) -> Result<(), E>,
        mut failed: impl FnMut(&E),
    ) {
        // A frame is always handed over at least once, even with `tries: 0`.
        for _ in 0..retry.tries.max(1) {
            match handle(frame, self) {
                Ok(()) => break,
                Err(error) => {
                    failed(&error);
                    rightkit_wait::named("an event frame retry").settle(retry.pause);
                }
            }
        }
        if let Some(next) = frame.get("next").and_then(Value::as_u64) {
            self.cursor = Some(next);
        }
    }

    pub fn has_seen(&self, id: &str) -> bool {
        self.seen.iter().any(|seen| seen == id)
    }

    /// Remembers `id`, keeping at most `most`.
    pub fn mark_seen(&mut self, id: &str, most: usize) {
        self.seen.push_back(id.to_string());
        while self.seen.len() > most {
            self.seen.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_that_keeps_failing_is_still_passed() {
        let mut follow = EventFollow::default();
        let mut tries = 0;
        let retry = Retry {
            tries: 3,
            pause: Duration::ZERO,
        };
        follow.deliver(
            &json!({"next": 7}),
            retry,
            |_, _| {
                tries += 1;
                Err(())
            },
            |()| {},
        );
        assert_eq!(tries, 3);
        assert_eq!(follow.params(&["a"]), json!({"topics": ["a"], "after": 7}));
    }

    #[test]
    fn zero_tries_still_hands_the_frame_over_once() {
        let mut follow = EventFollow::default();
        let mut handled = 0;
        let retry = Retry {
            tries: 0,
            pause: Duration::ZERO,
        };
        follow.deliver(
            &json!({"next": 7}),
            retry,
            |_, _| {
                handled += 1;
                Ok::<(), ()>(())
            },
            |()| {},
        );
        assert_eq!(handled, 1);
    }

    #[test]
    fn only_the_latest_ids_are_remembered() {
        let mut follow = EventFollow::default();
        follow.mark_seen("a", 1);
        follow.mark_seen("b", 1);
        assert!(!follow.has_seen("a"));
        assert!(follow.has_seen("b"));
    }
}
