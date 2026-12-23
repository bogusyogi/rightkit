// RuntimeService trait — the small health-reporting contract for background
// processes that the runtime host lists. Named `RuntimeService` (not `Service`)
// because "Service" alone is too generic in Rust and weakens grep quality.

use crate::runtime::health::ServiceHealth;

/// Lifecycle phases the host tracks. Each `RuntimeService` impl owns its own
/// phase transitions; the host only reads service health for diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServicePhase {
    /// Service is built but not actively running yet.
    Idle,
    /// Service is running normally.
    Running,
    /// Service is in a degraded state but still ticking (e.g. one account's
    /// sync failed; the scheduler continues with the next account).
    Degraded,
    /// Service has not been cut over yet; the existing shell-owned path still
    /// owns execution.
    Unwired,
}

impl ServicePhase {
    pub fn as_str(&self) -> &'static str {
        match self {
            ServicePhase::Idle => "idle",
            ServicePhase::Running => "running",
            ServicePhase::Degraded => "degraded",
            ServicePhase::Unwired => "unwired",
        }
    }
}

/// Health-reporting contract. The host does not start or stop services; those
/// still boot from the concrete app setup paths that need a window handle.
pub trait RuntimeService: Send + Sync {
    /// Stable name used in diagnostics and `ServiceHealth`. Must be unique
    /// across the host. Examples: `"sync"`, `"outbox"`, `"app_lock"`.
    fn name(&self) -> &'static str;

    /// Structured health payload — see `health::ServiceHealth`.
    fn health_snapshot(&self) -> ServiceHealth;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_phase_strings_are_stable_for_frontend() {
        // The frontend parses these strings. Renaming is a breaking change.
        assert_eq!(ServicePhase::Idle.as_str(), "idle");
        assert_eq!(ServicePhase::Running.as_str(), "running");
        assert_eq!(ServicePhase::Degraded.as_str(), "degraded");
        assert_eq!(ServicePhase::Unwired.as_str(), "unwired");
    }
}
