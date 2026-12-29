//! The event a failover chain reports; recorded and replayed by the agent providers.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailoverEvent {
    pub from: String,
    pub to: Option<String>,
    pub reason: String,
    /// `true` when `from` was skipped without a call because its breaker was cooling (no
    /// attempt was made on it); `false` when `from` failed an attempt. Orthic-Labs/rightkit#661.
    pub breaker_skipped: bool,
}
