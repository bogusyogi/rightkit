//! The live usage rings: the poll loop over Claude and Codex, its backoff and saved readings,
//! the extra command-line profiles and the other accounts' last readings.
//!
//! The host gives its words ([`Wording`]), its switches, log, account book and Desktop cache
//! ([`UsageHost`]) and its names ([`UsageConfig`]).

mod cards;
mod engine;
mod model;
mod saved;
mod sources;

pub use cards::{RingCard, source_name};
pub use engine::{
    AccountRing, AgentSession, ClaudeIds, DesktopReading, Mismatch, Profile, SavedReading,
    SessionState, Toggle, UsageConfig, UsageEngine, UsageHost, backoff_seconds, now_secs,
};
pub use model::{
    Age, Block, DAILY_PACE_KEY, Extras, LimitName, LimitWindow, LineState, Pace, Provider, Status,
    Summary, Usage, Wording, age, claude_windows, codex_credits_text, codex_windows, daily_pace,
    pace_figure, unknown_past_reset,
};
pub use saved::{last_saved_reading, record_reading};
pub use sources::{
    CREDENTIAL_MAX_BYTES, RESPONSE_MAX_BYTES, claude_reset_credits, codex_home, home, https_client,
    https_get, read_small_json,
};
