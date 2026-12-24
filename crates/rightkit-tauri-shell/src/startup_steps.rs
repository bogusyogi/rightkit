//! How long each startup step took, logged under the host's names.

use std::time::Instant;

/// Milliseconds spent in each marked step since [`StartupSteps::start`].
pub struct StartupSteps {
    since: Instant,
    steps: Vec<(&'static str, u128)>,
}

impl StartupSteps {
    pub fn start() -> Self {
        Self {
            since: Instant::now(),
            steps: Vec::new(),
        }
    }

    /// End the running step under `key`; the next one starts now.
    pub fn mark(&mut self, key: &'static str) {
        self.steps.push((key, self.since.elapsed().as_millis()));
        self.since = Instant::now();
    }

    /// Log `event` with `key=<milliseconds>` for every marked step, space separated.
    pub fn log(self, event: &str, sink: fn(&str, &str)) {
        let detail: Vec<String> = self
            .steps
            .iter()
            .map(|(key, ms)| format!("{key}={ms}"))
            .collect();
        sink(event, &detail.join(" "));
    }
}
