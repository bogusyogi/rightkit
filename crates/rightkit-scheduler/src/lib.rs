//! Agent schedule model: bot profiles and schedule lifecycle types, schedule specs (cron, once,
//! interval, monitor) with legacy parsing, due-minute computation in IANA time zones, and time
//! zone normalisation. The daemon runner that claims and fires schedules lives with the host
//! server; this crate holds the portable model it runs on.

pub mod model;
pub mod profile;
pub mod rows;
pub mod runner;
pub mod service;
pub mod store;
#[cfg(feature = "sync")]
pub mod synced;
pub mod ticker;
pub mod time;
pub mod timezone;
#[cfg(feature = "iana-full")]
mod timezone_full;

pub use model::{occurrence_id, runs_under, DeliveryTarget, ScheduleEntry, ScheduleSpec};
pub use profile::{
    BotBudget, BotProfileV1, BrowserPolicy, MisfirePolicy, OverlapPolicy, ScheduleKind,
    ScheduleLifecycleState, VerifierBinding,
};
pub use rows::{
    delete_row, get_row, init_rows_table, list_rows, upsert_row, ScheduleRow, MAX_ROW_ID_BYTES,
    MAX_ROW_LABEL_CHARS,
};
pub use runner::{
    claim_due, claim_schedule, hold_schedule, init_claim_tables, interrupt_unfinished,
    record_outcome, Claim, RunOutcome, RunnerError, RunnerSchedule, TickOutcome,
    MAX_CATCHUP_MINUTES, ON_TIME_GRACE_MINUTES,
};
pub use store::{ScheduleRecords, ScheduleStore, ScheduleStoreError};
pub use time::{current_epoch_minute, next_due_epoch_minute_in_time_zone};
pub use timezone::{normalize_time_zone, time_zone_offset_minutes_at};

// Check branch only: selects this crate for a hosted run; never merged.
