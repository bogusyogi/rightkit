//! What a foreground command leaves running, found and stopped (`child_cleanup`). Linux
//! only: elsewhere nothing is ever watched, and the shell behaves as without the switch.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::Leftovers;

#[cfg(not(target_os = "linux"))]
mod elsewhere {
    #[derive(Clone, Debug)]
    pub enum Leftovers {}

    impl Leftovers {
        pub fn watch(_child: &tokio::process::Child, _mark: &str) -> Option<Self> {
            None
        }
        pub async fn stop(&self) -> super::Stopped {
            match *self {}
        }
        pub fn kill_now(&self) {
            match *self {}
        }
    }
}
#[cfg(not(target_os = "linux"))]
pub use elsewhere::Leftovers;

use std::time::Duration;

/// Set on the command, so every process it starts inherits it.
pub const MARK_ENV: &str = "RIGHTKIT_COMMAND_MARK";

/// How long the output may stay open after the command itself exited.
pub const EXIT_GRACE: Duration = Duration::from_secs(1);

/// Processes named in a note.
const MAX_NAMED: usize = 5;

/// The mark for one command, which no other command of this machine has; `None` with the switch off.
pub fn mark() -> Option<String> {
    (cfg!(target_os = "linux") && crate::harness_options::child_cleanup()).then(new_mark)
}

fn new_mark() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{}-{nanos}-{next}", std::process::id())
}

/// What `Leftovers::stop` did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stopped {
    /// Seen running, and seen to be gone afterwards.
    pub gone: Vec<String>,
    /// Signalled and still there.
    pub alive: Vec<String>,
}

impl Stopped {
    /// What the model is told, or `None` when there is nothing to say. `output_open`: something
    /// still held the command's output when its capture ended.
    pub fn note(&self, label: &str, output_open: bool) -> Option<String> {
        let mut parts = Vec::new();
        if !self.gone.is_empty() {
            parts.push(format!(
                "processes the command left running were stopped: {}",
                named(&self.gone)
            ));
        }
        if !self.alive.is_empty() {
            parts.push(format!(
                "these could not be stopped and are still running: {}",
                named(&self.alive)
            ));
        } else if output_open {
            parts.push(
                "something still holds the command's output open; it could not be identified and \
                 was not stopped, and output it writes from now on is lost"
                    .to_string(),
            );
        }
        if parts.is_empty() {
            return None;
        }
        Some(format!(
            "\n[{label}: {}. Use run_in_background for long-running processes.]\n",
            parts.join("; ")
        ))
    }
}

fn named(labels: &[String]) -> String {
    let mut text = labels
        .iter()
        .take(MAX_NAMED)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if labels.len() > MAX_NAMED {
        text.push_str(&format!(" and {} more", labels.len() - MAX_NAMED));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_claims_only_what_was_seen() {
        let label = |name: &str| vec![name.to_string()];
        let both = Stopped {
            gone: label("a (pid 2)"),
            alive: label("b (pid 3)"),
        }
        .note("host", true)
        .unwrap();
        assert!(both.contains("were stopped: a (pid 2)"), "{both}");
        assert!(
            both.contains("could not be stopped and are still running: b (pid 3)"),
            "{both}"
        );
        let unknown = Stopped::default().note("host", true).unwrap();
        assert!(unknown.contains("was not stopped"), "{unknown}");
        assert!(!unknown.contains("were stopped"), "{unknown}");
    }
}
