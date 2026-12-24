// Background task tools for durable agent-managed work.
//
// `todo_write` is the lightweight in-turn checklist. These `task_*` tools are
// for longer-lived records and shell-backed background work that an agent can
// create, list, poll, update, and stop.

#[cfg(feature = "host")]
use crate::background_shell::{GetShellOutputTool, KillShellTool};
use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_engine_protocol::{TaskNode, TaskState};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static TASK_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub node: TaskNode,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub shell_id: Option<String>,
    #[serde(default)]
    pub output: String,
}

pub type TaskStore = Arc<Mutex<HashMap<String, TaskRecord>>>;

pub struct TaskCreateTool;
pub struct TaskUpdateTool;
pub struct TaskGetTool;

pub struct TaskListTool;
pub struct TaskOutputTool;
pub struct TaskStopTool;

/// The command a `task_create` call runs, if any.
fn task_command(args: &Value) -> Option<&str> {
    args.get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|command| !command.is_empty())
}

#[async_trait::async_trait]
impl Tool for TaskCreateTool {
    fn name(&self) -> &str {
        "task_create"
    }

    /// With a command it is a shell call, and is judged as one; without, it only keeps a record.
    fn capability_class_for(&self, args: &Value) -> Option<rightkit_agent_policy::CapabilityClass> {
        task_command(args).map(|_| rightkit_agent_policy::CapabilityClass::Shell)
    }

    #[cfg(feature = "host")]
    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        task_command(args).and_then(|_| crate::shell::ShellTool.durable_write_kind(args))
    }

    fn description(&self) -> &str {
        "Create a durable background task record. If `command` is provided, starts it with the background shell runner and returns both task_id and shell_id. If `kind` is `local_agent`, delegates the task to a configured sub-agent role and stores the result."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["title"],
            "properties": {
                "title": { "type": "string" },
                "kind": { "type": "string", "enum": ["record", "shell", "local_agent"], "description": "Task type. Defaults to shell when command is present, otherwise record." },
                "command": { "type": "string", "description": "Optional shell command to run in the background" },
                "task": { "type": "string", "description": "Optional task prompt for local_agent tasks. Defaults to title." },
                "done_when": { "type": "string" },
                "deps": { "type": "array", "items": { "type": "string" } },
                "assigned_role": { "type": "string" },
                "category": { "type": "string" }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let title = match args["title"].as_str().map(str::trim) {
            Some(title) if !title.is_empty() => title.to_string(),
            _ => return ToolResult::error("Missing required argument: title"),
        };
        let command = task_command(&args);
        let requested_kind = args["kind"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if command.is_some() && matches!(requested_kind, Some("local_agent")) {
            return ToolResult::error("task_create: local_agent tasks cannot also set command");
        }
        let shell_id = if let Some(command) = command {
            // A command-backed task needs a background shell. On a host that
            // cannot spawn processes, say so in the tool result rather than
            // silently creating a task that will never run — an unexplained
            // no-op is a tool the model retries.
            #[cfg(not(feature = "host"))]
            {
                let _ = command;
                return ToolResult::error(
                    "host_capability_unavailable: task_create with a command needs a background shell, which this host cannot spawn. Create the task without a command, or hand the work to a paired host or CI.",
                );
            }
            #[cfg(feature = "host")]
            {
                // The shell tool's own path: its guards, permission check, sandbox and limits.
                let started = crate::shell::ShellTool
                    .execute(
                        json!({ "command": command, "run_in_background": true }),
                        ctx,
                    )
                    .await;
                match started.process_id {
                    Some(shell_id) if !started.is_error => Some(shell_id),
                    _ => return started,
                }
            }
        } else {
            None
        };
        let now = now_string();
        let id = format!("task-{}", TASK_SEQ.fetch_add(1, Ordering::Relaxed));
        let mut record = TaskRecord {
            node: TaskNode {
                id: id.clone(),
                title: title.clone(),
                deps: string_array(&args["deps"]),
                done_when: args["done_when"].as_str().unwrap_or_default().to_string(),
                done_when_predicates: Vec::new(),
                state: if shell_id.is_some() {
                    TaskState::InProgress
                } else {
                    TaskState::Open
                },
                category: args["category"].as_str().unwrap_or("task").to_string(),
                estimated_duration: String::new(),
                assigned_role: args["assigned_role"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                escalation_path: String::new(),
                open_questions: Vec::new(),
                created_at: now.clone(),
                updated_at: now,
            },
            kind: if shell_id.is_some() {
                "shell".into()
            } else if matches!(requested_kind, Some("local_agent")) {
                "local_agent".into()
            } else {
                "record".into()
            },
            command: command.map(str::to_string),
            shell_id,
            output: String::new(),
        };
        if record.kind == "local_agent" {
            let role = record.node.assigned_role.trim().to_string();
            if role.is_empty() {
                return ToolResult::error("task_create: local_agent tasks require assigned_role");
            }
            let Some(spawner) = &ctx.spawner else {
                return ToolResult::error(
                    "task_create: local_agent task requires sub-agent orchestration in this context",
                );
            };
            let task = args["task"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&title);
            record.node.state = TaskState::InProgress;
            let result = spawner
                .spawn(
                    &role,
                    task,
                    &ctx.session_id,
                    crate::context::SubagentSpawnOptions::default(),
                )
                .await;
            record.node.updated_at = now_string();
            match result {
                Ok(output) => {
                    record.node.state = TaskState::Done;
                    record.output = output;
                }
                Err(e) => {
                    record.node.state = TaskState::Failed;
                    record.output = format!("local_agent failed: {e}");
                }
            }
        }
        let mut records = match load_effective_records(ctx) {
            Ok(records) => records,
            Err(e) => return ToolResult::error(e),
        };
        // The counter restarts with the daemon: never reuse an id that is already on disk.
        let mut id = id;
        while records.contains_key(&id) {
            id = format!("task-{}", TASK_SEQ.fetch_add(1, Ordering::Relaxed));
        }
        record.node.id = id.clone();
        records.insert(id.clone(), record.clone());
        if let Err(e) = save_records(ctx, &mut records) {
            return ToolResult::error(e);
        }
        set_memory_records(ctx, records);
        ToolResult::ok(render_record(&record))
    }
}
