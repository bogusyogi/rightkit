#[allow(unused_imports)]
use super::*;

pub(crate) fn schedules_path(ctx: &ToolContext) -> PathBuf {
    ctx.workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("schedules.json")
}

pub(crate) fn schedule_store(ctx: &ToolContext) -> ScheduleStore {
    ScheduleStore::new(schedules_path(ctx))
}

/// The scheduler's own check, plus the host's choice whether `7` may name Sunday.
pub(crate) fn check_cron(expr: &str) -> Result<(), String> {
    rightkit_scheduler::time::validate_cron(expr)?;
    let weekday = expr.split_whitespace().nth(4).unwrap_or_default();
    let names_seven = weekday.split(',').any(|item| {
        let values = item.split('/').next().unwrap_or_default();
        values.split('-').any(|value| value.parse() == Ok(7_u8))
    });
    if names_seven && !crate::tool_options::schedule_cron_sunday_seven() {
        return Err("weekday 7 is not accepted; Sunday is 0".to_string());
    }
    Ok(())
}

// Simple UUID generation fallback (since uuid crate may not be available)
pub(crate) mod uuid {
    pub struct Uuid(String);

    impl Uuid {
        pub fn new_v4() -> Self {
            use std::time::{SystemTime, UNIX_EPOCH};
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos();
            Uuid(format!("{:08x}-{:04x}", nanos, nanos >> 16))
        }

        pub fn to_string(&self) -> String {
            self.0.clone()
        }
    }
}
