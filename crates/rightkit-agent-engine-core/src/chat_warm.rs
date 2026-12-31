//! `/warm` for one chat: the switch its person flips and what one idle request would cost. The
//! session and its engine share it.

use tokio::sync::watch;

/// What one idle request of this chat costs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WarmQuote {
    /// USD per 1k tokens read from the cache.
    pub read_per_1k: f64,
    /// Tokens of history the chat holds now; 0 before its first reply.
    pub tokens: u64,
}

/// `Err` says why this provider or model cannot keep a cache warm.
pub type WarmAnswer = Result<WarmQuote, &'static str>;

#[derive(Debug)]
pub struct ChatWarm {
    on: watch::Sender<bool>,
    answer: watch::Sender<Option<WarmAnswer>>,
}

impl ChatWarm {
    pub fn new(on: bool) -> Self {
        Self {
            on: watch::Sender::new(on),
            answer: watch::Sender::new(None),
        }
    }

    pub fn is_on(&self) -> bool {
        *self.on.borrow()
    }

    pub fn set(&self, on: bool) {
        self.on.send_replace(on);
    }

    /// Wakes the session loop when the switch moves.
    pub fn switched(&self) -> watch::Receiver<bool> {
        self.on.subscribe()
    }

    /// The engine says what it can do, each time it is between turns.
    pub fn publish(&self, answer: WarmAnswer) {
        self.answer.send_replace(Some(answer));
    }

    /// The engine's last answer; waits for the first one while the session is starting.
    pub async fn answer(&self) -> Option<WarmAnswer> {
        let mut seen = self.answer.subscribe();
        let first = seen.wait_for(Option::is_some);
        let answer = tokio::time::timeout(std::time::Duration::from_secs(20), first).await;
        let Ok(Ok(answer)) = answer else {
            return None;
        };
        *answer
    }
}
