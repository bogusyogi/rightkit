//! Local wall time to UTC for the calendar cache, and RFC 3339 instants: `rightkit_time::zones`,
//! which holds the one copy of the zone tables.

pub use rightkit_time::zones::{
    format_instant, now_secs, parse_fold, parse_instant, parse_local, to_utc, Fold, SUPPORTED_ZONES,
};
