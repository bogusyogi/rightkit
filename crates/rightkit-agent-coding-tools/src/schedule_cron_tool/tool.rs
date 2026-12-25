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

const SCHEDULE_ADMIN_TOOLSET: &str = "schedule-admin";

/// Complete schedule trigger vocabulary shared by CLI/daemon adapters.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ScheduleTrigger {
    Once {
        at_unix_ms: i64,
    },
    Cron {
        expression: String,
        time_zone: String,
    },
    Interval {
        every_seconds: u64,
        start_unix_ms: Option<i64>,
    },
    Monitor {
        topic: String,
        filter: Option<String>,
    },
}

impl ScheduleTrigger {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Once { .. } => Ok(()),
            Self::Cron {
                expression,
                time_zone,
            } if expression.trim().is_empty() || time_zone.trim().is_empty() => {
                Err("cron requires expression and time zone".into())
            }
            Self::Cron { .. } => Ok(()),
            Self::Interval { every_seconds, .. } if *every_seconds == 0 => {
                Err("interval must be positive".into())
            }
            Self::Interval { .. } => Ok(()),
            Self::Monitor { topic, .. } if topic.trim().is_empty() => {
                Err("monitor topic is empty".into())
            }
            Self::Monitor { .. } => Ok(()),
        }
    }

    pub fn next_run_at(&self, after_unix_ms: i64) -> Result<Option<i64>, String> {
        self.validate()?;
        Ok(match self {
            Self::Once { at_unix_ms } => (*at_unix_ms > after_unix_ms).then_some(*at_unix_ms),
            Self::Interval {
                every_seconds,
                start_unix_ms,
            } => {
                let step = (*every_seconds as i64).saturating_mul(1_000);
                let start = start_unix_ms.unwrap_or(after_unix_ms.saturating_add(step));
                if start > after_unix_ms {
                    Some(start)
                } else {
                    Some(
                        start.saturating_add(
                            ((after_unix_ms - start) / step + 1).saturating_mul(step),
                        ),
                    )
                }
            }
            // Cron preview must use daemon timezone rules; refuse rather than
            // claiming that no run exists.
            Self::Cron { .. } => {
                return Err("cron preview is available through the daemon schedule API".into())
            }
            Self::Monitor { .. } => None,
        })
    }
}

pub struct ScheduleCronTool {
    description: std::sync::OnceLock<String>,
}

impl ScheduleCronTool {
    pub fn new() -> Self {
        Self {
            description: std::sync::OnceLock::new(),
        }
    }
}

impl Default for ScheduleCronTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for ScheduleCronTool {
    fn name(&self) -> &str {
        "schedule_cron"
    }

    fn is_read_only(&self) -> bool {
        false
    }

    /// A script that will run on a schedule is a shell call, and is judged as one.
    fn capability_class_for(&self, args: &Value) -> Option<rightkit_agent_policy::CapabilityClass> {
        crate::tool_statement::shell_command("schedule_cron", args)
            .map(|_| rightkit_agent_policy::CapabilityClass::Shell)
    }

    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        match args.get("operation").and_then(Value::as_str) {
            Some("register" | "cancel") => Some(rightkit_agent_policy::DurableWriteKind::Schedule),
            _ => None,
        }
    }

    fn description(&self) -> &str {
        // Composed on first ask and kept for this tool instance only, so it follows the names and
        // options the host has set by the time the tool is built, not a process-wide first read.
        self.description.get_or_init(|| {
            format!(
                "Register/list/cancel durable cron-style scheduled prompt records in {}/schedules.json. Ops: register(cron_expr, prompt), list(), cancel(id). Cron: '*/5 * * * *' = every 5min; '0 9 * * *' = 9am daily. The daemon runner claims due records once per minute and submits prompts into schedule-<id> sessions. Fail: invalid cron syntax.",
                rightkit_agent_config::state_dir_name()
            )
        })
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["operation"],
            "properties": {
                "operation": {
                    "type": "string",
                    "enum": ["register", "list", "cancel", "preview"],
                    "description": "Operation to perform"
                },
                "cron_expr": {
                    "type": "string",
                    "description": "5-field cron expression (minute hour day month weekday) for register operation"
                },
                "prompt": {
                    "type": "string",
                    "description": "The prompt text to execute on schedule (register operation)"
                },
                "time_zone": {
                    "type": "string",
                    "description": "Optional timezone for cron matching, e.g. UTC, UTC+05:30, America/New_York, Europe/London, Asia/Kolkata"
                },
                "skills": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional skill ids to attach as schedule metadata"
                },
                "workdir": {
                    "type": "string",
                    "description": "Optional absolute working directory for the scheduled job"
                },
                "toolset": {
                    "type": "string",
                    "description": "Optional toolset profile to record for this scheduled job"
                },
                "execution_backend": {
                    "type": "string",
                    "description": "Optional execution backend id to record for this scheduled job"
                },
                "delivery": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "kind": { "type": "string" },
                            "target": { "type": "string" }
                        },
                        "required": ["kind"]
                    },
                    "description": "Optional delivery targets such as desktop_notification, session_message, telegram_chat, webhook, or file_artifact"
                },
                "mode": {
                    "type": "string",
                    "enum": ["agent", "scriptOnly"],
                    "description": "Scheduled job mode. scriptOnly runs the prompt as a command only when it exactly matches script_allowlist."
                },
                "script_allowlist": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Exact command strings permitted when mode is scriptOnly"
                },
                "max_runtime_seconds": {
                    "type": "integer",
                    "description": "Maximum runtime in seconds for scriptOnly schedules; script is killed if it exceeds this limit"
                },
                "id": {
                    "type": "string",
                    "description": "Schedule ID to cancel (cancel operation)"
                },
                "trigger": {
                    "type": "object",
                    "description": "One-shot, cron, interval, or monitor trigger used by preview"
                }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let operation = match args["operation"].as_str() {
            Some(op) => op,
            None => return ToolResult::error("Missing required argument: operation"),
        };

        match operation {
            "register" => {
                if let Err(message) = require_schedule_admin_for_mutation(ctx) {
                    return ToolResult::error(message);
                }
                if let Err(message) = require_schedule_write_authorization(ctx) {
                    return ToolResult::error(message);
                }
                if let Some(reason) = crate::tool_statement::shell_command("schedule_cron", &args)
                    .and_then(rightkit_agent_policy::catastrophic_reason)
                {
                    return ToolResult::error(format!(
                        "Blocked by destructive guard ({reason}): this command is refused in any mode."
                    ));
                }
                let cron_expr = args["cron_expr"].as_str().unwrap_or("");
                if cron_expr.trim().is_empty() && args.get("trigger").is_none() {
                    return ToolResult::error("Missing cron_expr or trigger for register");
                }
                let prompt = match args["prompt"].as_str() {
                    Some(p) => p,
                    None => return ToolResult::error("Missing prompt for register"),
                };
                self.register_schedule(cron_expr, prompt, args["time_zone"].as_str(), &args, ctx)
            }
            "preview" => {
                let trigger = match args
                    .get("trigger")
                    .cloned()
                    .ok_or_else(|| "Missing trigger for preview".to_string())
                    .and_then(|value| {
                        serde_json::from_value::<ScheduleTrigger>(value).map_err(|e| e.to_string())
                    }) {
                    Ok(value) => value,
                    Err(message) => return ToolResult::error(message),
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_millis() as i64)
                    .unwrap_or_default();
                match trigger.next_run_at(now) {
                    Ok(Some(next)) => ToolResult::ok(format!("nextRunAtUnixMs={next}")),
                    Ok(None) => ToolResult::ok("no scheduled run"),
                    Err(message) => ToolResult::error(message),
                }
            }
            "list" => self.list_schedules(ctx),
            "cancel" => {
                if let Err(message) = require_schedule_admin_for_mutation(ctx) {
                    return ToolResult::error(message);
                }
                if let Err(message) = require_schedule_write_authorization(ctx) {
                    return ToolResult::error(message);
                }
                let id = match args["id"].as_str() {
                    Some(i) => i,
                    None => return ToolResult::error("Missing id for cancel"),
                };
                self.cancel_schedule(id, ctx)
            }
            other => ToolResult::error(format!("Unknown operation: {}", other)),
        }
    }
}

impl ScheduleCronTool {
    fn register_schedule(
        &self,
        cron_expr: &str,
        prompt: &str,
        time_zone: Option<&str>,
        args: &Value,
        ctx: &ToolContext,
    ) -> ToolResult {
        let mut trigger = match args.get("trigger").cloned() {
            Some(value) => match serde_json::from_value::<ScheduleTrigger>(value) {
                Ok(trigger) => trigger,
                Err(error) => return ToolResult::error(format!("Invalid trigger: {error}")),
            },
            None => ScheduleTrigger::Cron {
                expression: cron_expr.to_string(),
                time_zone: time_zone.unwrap_or("UTC").to_string(),
            },
        };
        if let Err(error) = trigger.validate() {
            return ToolResult::error(error);
        }
        let encoded_expr = match &trigger {
            ScheduleTrigger::Once { at_unix_ms } => format!("once:{at_unix_ms}"),
            ScheduleTrigger::Cron { expression, .. } => expression.clone(),
            ScheduleTrigger::Interval {
                every_seconds,
                start_unix_ms,
            } => {
                format!(
                    "interval:{every_seconds}:{}",
                    start_unix_ms.map(|v| v.to_string()).unwrap_or_default()
                )
            }
            ScheduleTrigger::Monitor { topic, filter } => {
                format!("monitor:{topic}:{}", filter.clone().unwrap_or_default())
            }
        };
        // Validate cron syntax only for cron triggers; all other trigger kinds
        // are encoded in legacy cron_expr for one scheduler consumer.
        let syntax = if matches!(trigger, ScheduleTrigger::Cron { .. }) {
            check_cron(&encoded_expr)
        } else {
            Ok(())
        };
        match syntax {
            Ok(()) => {
                // Without a zone of its own the call keeps the one its trigger names.
                let wanted = match (time_zone, &trigger) {
                    (Some(zone), _) => zone,
                    (None, ScheduleTrigger::Cron { time_zone, .. }) => time_zone,
                    (None, _) => "UTC",
                };
                let time_zone = match normalize_time_zone(wanted) {
                    Ok(tz) => tz,
                    Err(e) => return ToolResult::error(format!("Invalid time zone: {e}")),
                };
                if let ScheduleTrigger::Cron {
                    time_zone: trigger_tz,
                    ..
                } = &mut trigger
                {
                    *trigger_tz = time_zone.clone();
                }
                let skills = string_array_arg(args, "skills");
                let workdir = args["workdir"]
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(|value| value.to_string());
                if let Some(workdir) = &workdir {
                    let path = PathBuf::from(workdir);
                    if !path.is_absolute() {
                        return ToolResult::error("workdir must be an absolute path");
                    }
                    if !path_stays_inside(&path, &ctx.workspace_root) {
                        return ToolResult::error("workdir must stay inside the workspace");
                    }
                }
                let toolset = optional_string_arg(args, "toolset");
                let execution_backend = optional_string_arg(args, "execution_backend");
                let delivery = match delivery_arg(args, ctx) {
                    Ok(delivery) => delivery,
                    Err(e) => return ToolResult::error(e),
                };
                let script_allowlist = string_array_arg(args, "script_allowlist");
                let mode = args["mode"].as_str().unwrap_or("agent");
                if !mode.eq_ignore_ascii_case("agent") && !mode.eq_ignore_ascii_case("scriptOnly") {
                    return ToolResult::error("mode must be agent or scriptOnly");
                }
                let max_runtime_seconds = args["max_runtime_seconds"].as_u64().filter(|v| *v > 0);
                let id = format!(
                    "schedule_{}",
                    uuid::Uuid::new_v4().to_string()[0..8].to_string()
                );
                let entry = ScheduleEntry {
                    id: id.clone(),
                    cron_expr: encoded_expr,
                    prompt: prompt.to_string(),
                    time_zone: time_zone.clone(),
                    skills,
                    workdir,
                    toolset,
                    execution_backend,
                    delivery,
                    script_allowlist,
                    mode: if mode.eq_ignore_ascii_case("scriptOnly") {
                        "scriptOnly".to_string()
                    } else {
                        "agent".to_string()
                    },
                    paused: false,
                    source_recipe_id: None,
                    recipe_params: Default::default(),
                    max_runtime_seconds,
                };

                let stored = schedule_store(ctx).update(|records| {
                    if records.contains_key(&id) {
                        return Err(format!("Schedule '{id}' already exists; try again"));
                    }
                    let mut record = json!({});
                    set_entry(&mut record, &entry);
                    record["trigger"] = json!(trigger);
                    record["lifecycle"] = json!(ScheduleLifecycleState::conservative());
                    records.insert(id.clone(), record);
                    Ok(())
                });
                if let Err(error) = stored.map_err(String::from).and_then(|result| result) {
                    return ToolResult::error(error);
                }

                ToolResult::ok(format!(
                    "Registered schedule '{}' with cron expression '{}' in {}",
                    id, cron_expr, time_zone
                ))
            }
            Err(e) => ToolResult::error(format!("Invalid cron expression: {}", e)),
        }
    }

    fn list_schedules(&self, ctx: &ToolContext) -> ToolResult {
        let schedules = match schedule_store(ctx).entries() {
            Ok(s) => s,
            Err(e) => return ToolResult::error(e.to_string()),
        };

        if schedules.is_empty() {
            return ToolResult::ok("No schedules registered");
        }

        let mut output = String::from("Registered schedules:\n");
        for entry in schedules.values() {
            output.push_str(&format!(
                "  [{}] {} -> '{}'\n",
                entry.id, entry.cron_expr, entry.prompt
            ));
            output.push_str(&format!("      time zone: {}\n", entry.time_zone));
        }

        ToolResult::ok(output)
    }

    fn cancel_schedule(&self, id: &str, ctx: &ToolContext) -> ToolResult {
        let store = schedule_store(ctx);
        if !store.exists() {
            return ToolResult::error(format!("Schedule '{}' not found", id));
        }
        match store.update(|records| records.remove(id).ok_or(())) {
            Ok(Ok(_)) => ToolResult::ok(format!("Cancelled schedule '{}'", id)),
            Ok(Err(())) => ToolResult::error(format!("Schedule '{}' not found", id)),
            Err(error) => ToolResult::error(error.to_string()),
        }
    }
}

#[cfg(test)]
mod schedule_cron_tests {
    use super::*;
    use rightkit_agent_policy::{ContentOrigin, ContentProvenance, PermissionMode, WorkspaceTrust};

    #[tokio::test]
    async fn a_scheduled_script_is_judged_as_a_shell_call() {
        let script = |prompt: &str| {
            json!({
                "operation": "register", "cron_expr": "* * * * *", "mode": "scriptOnly",
                "prompt": prompt, "script_allowlist": [prompt],
            })
        };
        let tool = ScheduleCronTool::new();
        assert_eq!(
            tool.capability_class_for(&script("rm -rf build")),
            Some(rightkit_agent_policy::CapabilityClass::Shell)
        );
        let prompt = json!({"operation": "register", "prompt": "rm -rf build"});
        assert_eq!(tool.capability_class_for(&prompt), None);

        let workspace = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            workspace.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );
        let refused = tool.execute(script("rm -rf /"), &ctx).await;
        assert!(refused.is_error, "{}", refused.content);
        assert!(
            refused.content.contains("destructive guard"),
            "{}",
            refused.content
        );
    }

    #[test]
    fn only_schedule_mutations_declare_a_durable_write() {
        let tool = ScheduleCronTool::new();
        assert_eq!(
            tool.durable_write_kind(&json!({"operation": "register"})),
            Some(rightkit_agent_policy::DurableWriteKind::Schedule)
        );
        assert_eq!(
            tool.durable_write_kind(&json!({"operation": "cancel"})),
            Some(rightkit_agent_policy::DurableWriteKind::Schedule)
        );
        assert_eq!(tool.durable_write_kind(&json!({"operation": "list"})), None);
    }

    #[tokio::test]
    async fn external_schedule_mutation_needs_per_call_approval_but_list_does_not() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_content_provenance(ContentProvenance::new(
            ContentOrigin::WebDerived,
            "browser_fetch",
        ));

        let rejected = tool
            .execute(
                json!({"operation": "register", "cron_expr": "0 9 * * *", "prompt": "persist this"}),
                &ctx,
            )
            .await;
        assert!(rejected.is_error, "{}", rejected.content);
        assert!(rejected.content.contains("requires explicit approval"));
        assert!(!schedules_path(&ctx).exists());

        let listed = tool.execute(json!({"operation": "list"}), &ctx).await;
        assert!(!listed.is_error, "{}", listed.content);
    }

    #[tokio::test]
    async fn test_register_schedule() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(
                json!({"operation": "register", "cron_expr": "*/5 * * * *", "prompt": "test prompt"}),
                &ctx,
            )
            .await;

        assert!(!result.is_error);
        assert!(result.content.contains("schedule_"));
    }

    #[tokio::test]
    async fn test_invalid_cron() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(
                json!({"operation": "register", "cron_expr": "* * * *", "prompt": "test"}),
                &ctx,
            )
            .await;

        assert!(result.is_error);
    }

    #[tokio::test]
    async fn register_takes_the_expressions_the_runner_takes() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );
        let register =
            |expr: &str| json!({"operation": "register", "cron_expr": expr, "prompt": "p"});

        let listed = tool
            .execute(register("0 9,17 * jan,jul MON-FRI"), &ctx)
            .await;
        assert!(!listed.is_error, "{}", listed.content);
        let zero_step = tool.execute(register("*/0 * * * *"), &ctx).await;
        assert!(zero_step.is_error, "{}", zero_step.content);
    }

    #[tokio::test]
    async fn test_list_schedules() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );

        let _ = tool
            .execute(
                json!({"operation": "register", "cron_expr": "0 9 * * *", "prompt": "morning"}),
                &ctx,
            )
            .await;

        let result = tool.execute(json!({"operation": "list"}), &ctx).await;

        assert!(!result.is_error);
        assert!(result.content.contains("morning"));
    }

    #[tokio::test]
    async fn test_schedules_persist_in_workspace_between_tool_instances() {
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );

        let first = ScheduleCronTool::new();
        let registered = first
            .execute(
                json!({"operation": "register", "cron_expr": "0 9 * * *", "prompt": "morning"}),
                &ctx,
            )
            .await;
        assert!(!registered.is_error);

        let second = ScheduleCronTool::new();
        let listed = second.execute(json!({"operation": "list"}), &ctx).await;

        assert!(!listed.is_error);
        assert!(listed.content.contains("morning"));
        assert!(listed.content.contains("0 9 * * *"));
    }

    /// A bot's schedule as the daemon writes it, with a field of a build to come.
    fn bot_record() -> Value {
        json!({
            "id": "bot-1", "cron_expr": "0 9 * * *", "prompt": "p", "time_zone": "UTC",
            "source_recipe_id": "r", "recipe_params": {"a": "b"},
            "botProfile": {"id": "b", "enabled": true},
            "trigger": {"kind": "cron", "expression": "0 9 * * *", "time_zone": "UTC"},
            "lifecycle": {"paused": false, "overlap": "skip", "misfire": "skip", "retryLimit": 2},
            "fromTomorrow": {"a": [1, 2]}
        })
    }

    #[tokio::test]
    async fn register_and_cancel_leave_every_other_schedule_as_it_was() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );
        std::fs::create_dir_all(schedules_path(&ctx).parent().unwrap()).unwrap();
        std::fs::write(
            schedules_path(&ctx),
            json!({"bot-1": bot_record()}).to_string(),
        )
        .unwrap();

        let registered = tool
            .execute(
                json!({"operation": "register", "cron_expr": "0 7 * * *", "prompt": "mine"}),
                &ctx,
            )
            .await;
        assert!(!registered.is_error, "{}", registered.content);
        let records = schedule_store(&ctx).records().unwrap();
        assert_eq!(records["bot-1"], bot_record());
        let mine = records.keys().find(|id| *id != "bot-1").unwrap().clone();

        let cancelled = tool
            .execute(json!({"operation": "cancel", "id": mine}), &ctx)
            .await;
        assert!(!cancelled.is_error, "{}", cancelled.content);
        let records = schedule_store(&ctx).records().unwrap();
        assert_eq!(Value::Object(records), json!({"bot-1": bot_record()}));
    }

    #[tokio::test]
    async fn a_schedule_deleted_elsewhere_does_not_come_back() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );
        let register = |prompt: &str| json!({"operation": "register", "cron_expr": "0 9 * * *", "prompt": prompt});
        assert!(!tool.execute(register("first"), &ctx).await.is_error);
        std::fs::write(schedules_path(&ctx), "{}").unwrap();
        assert!(!tool.execute(register("second"), &ctx).await.is_error);
        let raw = std::fs::read_to_string(schedules_path(&ctx)).unwrap();
        assert!(!raw.contains("first"), "{raw}");
        assert!(raw.contains("second"), "{raw}");
    }

    #[tokio::test]
    async fn a_trigger_keeps_the_time_zone_it_names() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );
        let result = tool
            .execute(
                json!({
                    "operation": "register",
                    "prompt": "morning",
                    "trigger": {"kind": "cron", "expression": "0 9 * * *", "time_zone": "Asia/Kolkata"}
                }),
                &ctx,
            )
            .await;
        assert!(!result.is_error, "{}", result.content);
        let records = schedule_store(&ctx).records().unwrap();
        let record = records.values().next().unwrap();
        assert_eq!(record["time_zone"], "Asia/Kolkata");
        assert_eq!(record["trigger"]["time_zone"], "Asia/Kolkata");
    }

    #[tokio::test]
    async fn scheduled_channel_requires_schedule_admin_for_register() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "schedule-test",
            temp_dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_mcp_channel("schedule")
        .with_toolset("full");

        let result = tool
            .execute(
                json!({"operation": "register", "cron_expr": "0 9 * * *", "prompt": "morning"}),
                &ctx,
            )
            .await;

        assert!(result.is_error);
        assert!(
            result.content.contains("schedule-admin"),
            "{}",
            result.content
        );
        assert!(
            !schedules_path(&ctx).exists(),
            "non-admin scheduled session must not create schedules.json"
        );
    }

    #[tokio::test]
    async fn scheduled_channel_requires_schedule_admin_for_cancel() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let admin_ctx = ToolContext::new(
            "schedule-test",
            temp_dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_mcp_channel("schedule")
        .with_toolset(SCHEDULE_ADMIN_TOOLSET);
        let registered = tool
            .execute(
                json!({"operation": "register", "cron_expr": "0 9 * * *", "prompt": "morning"}),
                &admin_ctx,
            )
            .await;
        assert!(!registered.is_error, "{}", registered.content);
        let raw_before = std::fs::read_to_string(schedules_path(&admin_ctx)).unwrap();
        let schedule_id = raw_before
            .split('"')
            .find(|part| part.starts_with("schedule_"))
            .expect("schedule id")
            .to_string();

        let non_admin_ctx = ToolContext::new(
            "schedule-test",
            temp_dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_mcp_channel("schedule")
        .with_toolset("full");
        let result = tool
            .execute(
                json!({"operation": "cancel", "id": schedule_id}),
                &non_admin_ctx,
            )
            .await;

        assert!(result.is_error);
        assert!(
            result.content.contains("schedule-admin"),
            "{}",
            result.content
        );
        let raw_after = std::fs::read_to_string(schedules_path(&non_admin_ctx)).unwrap();
        assert_eq!(raw_after, raw_before);
    }

    #[tokio::test]
    async fn scheduled_channel_allows_schedule_admin_register() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "schedule-test",
            temp_dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_mcp_channel("schedule")
        .with_toolset(SCHEDULE_ADMIN_TOOLSET);

        let result = tool
            .execute(
                json!({"operation": "register", "cron_expr": "0 9 * * *", "prompt": "morning"}),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "{}", result.content);
        let raw = std::fs::read_to_string(schedules_path(&ctx)).unwrap();
        assert!(raw.contains("morning"), "{raw}");
    }

    #[test]
    fn normalize_time_zone_accepts_common_iana_names() {
        assert_eq!(
            normalize_time_zone("america/new_york").unwrap(),
            "America/New_York"
        );
        assert_eq!(
            normalize_time_zone("Asia/Calcutta").unwrap(),
            "Asia/Kolkata"
        );
        assert_eq!(normalize_time_zone("UTC+5:30").unwrap(), "UTC+05:30");
    }

    #[test]
    fn iana_time_zone_offsets_respect_dst_rules() {
        // Epoch minutes of 2026-01-15 12:00 UTC and 2026-07-15 12:00 UTC.
        let january_noon_utc: i64 = 29_474_640;
        let july_noon_utc: i64 = 29_735_280;

        assert_eq!(
            time_zone_offset_minutes_at("America/New_York", january_noon_utc).unwrap(),
            -5 * 60
        );
        assert_eq!(
            time_zone_offset_minutes_at("America/New_York", july_noon_utc).unwrap(),
            -4 * 60
        );
        assert_eq!(
            time_zone_offset_minutes_at("Europe/London", january_noon_utc).unwrap(),
            0
        );
        assert_eq!(
            time_zone_offset_minutes_at("Europe/London", july_noon_utc).unwrap(),
            60
        );
    }

    #[tokio::test]
    async fn register_schedule_persists_iana_time_zone() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(
                json!({
                    "operation": "register",
                    "cron_expr": "0 9 * * *",
                    "prompt": "morning",
                    "time_zone": "US/Eastern"
                }),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "{}", result.content);
        let raw = std::fs::read_to_string(schedules_path(&ctx)).unwrap();
        assert!(raw.contains("America/New_York"), "{raw}");
    }

    #[tokio::test]
    async fn register_schedule_persists_job_metadata() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        // Bypass mode: this test asserts allowPrivateNetwork persistence, not the
        // permission gate itself (see the dedicated allow_private_network_* tests
        // below) — Plan/Ask modes would reject the Network-class approval needed
        // for allowPrivateNetwork: true and never reach the persisted-entry assert.
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(
                json!({
                    "operation": "register",
                    "cron_expr": "0 9 * * *",
                    "prompt": "morning",
                    "skills": ["review", "qa"],
                    "workdir": temp_dir.path().to_string_lossy(),
                    "toolset": "review",
                    "execution_backend": "local",
                    "delivery": [{
                        "kind": "session_message",
                        "target": "s1",
                        "allowPrivateNetwork": true
                    }],
                    "mode": "agent"
                }),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "{}", result.content);
        let schedules = schedule_store(&ctx).entries().unwrap();
        let entry = schedules.values().next().unwrap();
        assert_eq!(entry.skills, vec!["review", "qa"]);
        assert_eq!(entry.toolset.as_deref(), Some("review"));
        assert_eq!(entry.execution_backend.as_deref(), Some("local"));
        assert_eq!(entry.delivery[0].kind, "session_message");
        assert!(entry.delivery[0].allow_private_network);
        assert_eq!(entry.mode, "agent");
        assert!(!entry.paused);
    }

    #[tokio::test]
    async fn register_schedule_rejects_allow_private_network_without_approval() {
        // Ask mode: a caller-supplied allowPrivateNetwork=true must not silently
        // bypass the net_guard SSRF check — it needs an explicit approval decision.
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Ask,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(
                json!({
                    "operation": "register",
                    "cron_expr": "0 9 * * *",
                    "prompt": "morning",
                    "delivery": [{
                        "kind": "webhook",
                        "target": "http://internal.example/hook",
                        "allowPrivateNetwork": true
                    }]
                }),
                &ctx,
            )
            .await;

        assert!(result.is_error, "{}", result.content);
        assert!(
            result.content.contains("allowPrivateNetwork") || result.content.contains("approval"),
            "{}",
            result.content
        );
        assert!(
            !schedules_path(&ctx).exists(),
            "no schedule should be persisted when approval is denied"
        );
    }

    #[tokio::test]
    async fn register_schedule_allows_allow_private_network_with_bypass_approval() {
        // Bypass mode is the explicit approval channel (mirrors write_file/shell's
        // own destructive-escalation contract) — allowPrivateNetwork=true proceeds.
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(
                json!({
                    "operation": "register",
                    "cron_expr": "0 9 * * *",
                    "prompt": "morning",
                    "delivery": [{
                        "kind": "webhook",
                        "target": "http://internal.example/hook",
                        "allowPrivateNetwork": true
                    }]
                }),
                &ctx,
            )
            .await;

        assert!(!result.is_error, "{}", result.content);
        let schedules = schedule_store(&ctx).entries().unwrap();
        let entry = schedules.values().next().unwrap();
        assert!(entry.delivery[0].allow_private_network);
    }

    #[tokio::test]
    async fn register_schedule_rejects_relative_workdir() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(
                json!({
                    "operation": "register",
                    "cron_expr": "0 9 * * *",
                    "prompt": "morning",
                    "workdir": "relative/path"
                }),
                &ctx,
            )
            .await;

        assert!(result.is_error);
        assert!(result.content.contains("workdir must be an absolute path"));
    }

    #[tokio::test]
    async fn register_schedule_rejects_absolute_workdir_outside_workspace() {
        let tool = ScheduleCronTool::new();
        let temp_dir = tempfile::tempdir().unwrap();
        // A sibling directory outside the workspace, kept in its own tempdir so
        // the test leaves nothing behind beside the workspace.
        let outside_dir = tempfile::tempdir().unwrap();
        let outside = outside_dir.path().to_path_buf();
        let ctx = ToolContext::new(
            "test",
            temp_dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(
                json!({
                    "operation": "register",
                    "cron_expr": "0 9 * * *",
                    "prompt": "morning",
                    "workdir": outside.to_string_lossy()
                }),
                &ctx,
            )
            .await;

        assert!(result.is_error);
        assert!(result
            .content
            .contains("workdir must stay inside the workspace"));
    }
}
