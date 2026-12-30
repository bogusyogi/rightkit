//! Bounded cloud semantic cleanup: the L1 app-polish, L2 prompt-polish, and
//! L3 summary lanes plus their provider roster, transport, wire compiler,
//! and acceptance guardrails.
//!
//! The `pub(crate) use ...::*` re-exports below preserve a merged-namespace
//! surface the unit tests and sibling modules (`guardrail_replay`,
//! `text_polish`) resolve against.

mod acceptance;
mod lanes;
mod ops;
// Product-set cleanup policy: from the pushed runtime config, never the environment.
mod policy;
mod prompts;
mod providers;
mod race;
mod state;
mod transport;
mod wire;

static PLATFORM_POLISH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Select the desktop's two-model dictation policy during host setup, before
/// processing requests. Consent, eligibility and the provider remain unchanged.
pub fn use_platform_polish() {
    PLATFORM_POLISH.store(true, std::sync::atomic::Ordering::Release);
}

fn platform_polish() -> bool {
    PLATFORM_POLISH.load(std::sync::atomic::Ordering::Acquire)
}

// Public API.
pub use lanes::{
    app_polish_outcome, app_polish_outcome_with_receipts, cleanup_enabled, prompt_polish_outcome,
    prompt_polish_outcome_with_receipts, summarize_outcome, summarize_outcome_with_receipts,
};
pub use ops::{health, record_local_fallback};
pub use state::{CleanupHealth, CleanupOutcome, PolishContext};
pub(crate) use transport::remove_payload_log;
pub use transport::{configure_wire_identity, set_polish_payload_log, wire_identity, WireIdentity};

// Crate-internal surface: `guardrail_replay` resolves acceptance's pub(crate) fns through this glob.
pub(crate) use acceptance::*;

#[cfg(test)]
mod tests;
