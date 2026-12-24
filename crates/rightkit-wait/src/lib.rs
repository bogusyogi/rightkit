#![forbid(unsafe_code)]

mod replace;
mod wake;

use std::thread;
use std::time::{Duration, Instant};

pub use replace::{Alive, Replaceable, Stuck, Watch};
pub use wake::Wake;

#[derive(Clone, Copy, Debug)]
pub struct Wait {
    what: &'static str,
}

#[must_use]
pub const fn named(what: &'static str) -> Wait {
    Wait { what }
}

impl Wait {
    #[must_use]
    pub fn what(&self) -> &'static str {
        self.what
    }

    pub fn poll_until<T>(
        &self,
        deadline: Instant,
        step: Duration,
        mut check: impl FnMut() -> Option<T>,
    ) -> Option<T> {
        loop {
            if let Some(found) = check() {
                return Some(found);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            thread::sleep(step.min(deadline - now));
        }
    }

    pub fn settle(&self, duration: Duration) {
        thread::sleep(duration);
    }

    #[cfg(feature = "tokio")]
    pub async fn settle_async(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }

    #[cfg(feature = "tokio")]
    pub async fn poll_until_async<T>(
        &self,
        deadline: Instant,
        step: Duration,
        mut check: impl FnMut() -> Option<T>,
    ) -> Option<T> {
        loop {
            if let Some(found) = check() {
                return Some(found);
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            tokio::time::sleep(step.min(deadline - now)).await;
        }
    }
}
