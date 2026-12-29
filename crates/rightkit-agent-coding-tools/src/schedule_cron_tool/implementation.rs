// `schedule_cron` — register/list/cancel cron-style scheduled prompt records.
//
// Store schedules in a workspace-persisted registry with cron_expr, prompt, id.
// A cron expression is checked by `rightkit-scheduler`, the parser the runner reads it with.
// The daemon runner consumes due records and submits them into deterministic
// `schedule-<id>` sessions.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_scheduler::store::{set_entry, ScheduleStore};
pub use rightkit_scheduler::ScheduleLifecycleState;
use rightkit_scheduler::{DeliveryTarget, ScheduleEntry};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
// Time zone normalisation and offsets are `rightkit-scheduler`'s (one copy for the tool and the
// daemon runner).
pub use rightkit_scheduler::timezone::{normalize_time_zone, time_zone_offset_minutes_at};
mod tool;
#[allow(unused_imports)]
pub use tool::*;
mod args;
#[allow(unused_imports)]
pub use args::*;
mod timezone;
#[allow(unused_imports)]
pub use timezone::*;
mod storage_cron_uuid;
#[allow(unused_imports)]
pub use storage_cron_uuid::*;
