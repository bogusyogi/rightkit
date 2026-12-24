//! What a call acts on, stated by tool: the files, commands and addresses among its arguments.
//!
//! Permission rules and approval cards read only this, never the names of a call's arguments: the
//! model can add any argument, and the same name means different things (`source` is a file to one
//! tool and the text of a cell to another). A tool without a statement, such as every MCP and plugin
//! tool, cannot satisfy a rule written for an argument. Every built-in tool needs a row here; a test
//! over the registry fails when one is missing.

use serde_json::Value;

/// What one call acts on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolStatement {
    /// Files and folders it reads or writes, as written in the call.
    pub paths: Vec<String>,
    /// Text that a shell, an interpreter or the system runs.
    pub commands: Vec<String>,
    pub urls: Vec<String>,
}

struct Row {
    tools: &'static [&'static str],
    paths: &'static [&'static str],
    commands: &'static [&'static str],
    urls: &'static [&'static str],
    /// Arguments whose names look like one of the three, but are not something the call acts on.
    other: &'static [&'static str],
}

const NONE: Row = Row {
    tools: &[],
    paths: &[],
    commands: &[],
    urls: &[],
    other: &[],
};

const ROWS: &[Row] = &[
    Row {
        tools: &["shell", "powershell"],
        commands: &["command"],
        other: &["workdir"],
        ..NONE
    },
    Row {
        tools: &["task_create", "Bash", "bash"],
        commands: &["command"],
        ..NONE
    },
    Row {
        tools: &["repl", "run_program"],
        commands: &["code"],
        ..NONE
    },
    Row {
        tools: &["exec"],
        commands: &["source"],
        ..NONE
    },
    Row {
        tools: &["process"],
        commands: &["input", "input_base64"],
        other: &["input_sequence", "reconcile_unacknowledged_input"],
        ..NONE
    },
    Row {
        tools: &[
            "read_file",
            "write_file",
            "edit_file",
            "multi_edit",
            "undo_edit",
            "view_image",
            "list_files",
            "lsp",
            "artifact_create",
            "worktree_enter",
            "worktree_exit",
            "Glob",
            "Grep",
            "LS",
        ],
        paths: &["path"],
        ..NONE
    },
    Row {
        tools: &["search"],
        paths: &["path"],
        other: &["file_glob"],
        ..NONE
    },
    // The file tools of a vendor CLI.
    Row {
        tools: &["Read", "Write", "Edit", "MultiEdit"],
        paths: &["file_path"],
        ..NONE
    },
    Row {
        tools: &["NotebookEdit"],
        paths: &["notebook_path"],
        ..NONE
    },
    // The programs behind these four take options that write files or run other programs.
    Row {
        tools: &["ocr"],
        paths: &["image_path"],
        commands: &["binary", "extra_args"],
        ..NONE
    },
    Row {
        tools: &["ocr_onnx"],
        paths: &["image_path"],
        other: &["model_dir", "extra_args"],
        ..NONE
    },
    Row {
        tools: &["web_extract"],
        commands: &["binary", "extra_args"],
        urls: &["url"],
        ..NONE
    },
    Row {
        tools: &["media_fetch"],
        paths: &["output_path"],
        commands: &["binary", "extra_args"],
        urls: &["url"],
        ..NONE
    },
    Row {
        tools: &["ffmpeg_extract"],
        paths: &["input_path", "output_path"],
        commands: &["binary", "extra_args"],
        ..NONE
    },
    Row {
        tools: &[
            "browser_open",
            "browser_fetch",
            "recursive_fetch",
            "WebFetch",
        ],
        urls: &["url"],
        ..NONE
    },
    Row {
        tools: &["browser_act"],
        paths: &["path"],
        urls: &["url"],
        ..NONE
    },
    Row {
        tools: &["read_mcp_resource"],
        urls: &["uri"],
        ..NONE
    },
    Row {
        tools: &["github"],
        paths: &["path"],
        urls: &["base_url"],
        other: &["commit_path"],
        ..NONE
    },
    Row {
        tools: &["cloudflare"],
        paths: &["workspace_path"],
        ..NONE
    },
    Row {
        tools: &["git_clone"],
        paths: &["repo_path"],
        urls: &["remote_url"],
        ..NONE
    },
    // Their paths start at the top folder of the repository; see `state`.
    Row {
        tools: &["git_read", "git_merge"],
        paths: &["path"],
        other: &["repo_path", "source"],
        ..NONE
    },
    Row {
        tools: &["git_write", "git_diff", "git_lfs_scan", "git_lfs_fetch"],
        paths: &["paths"],
        urls: &["remote_url"],
        other: &["repo_path", "expected_remote_url"],
        ..NONE
    },
    Row {
        tools: &["git_fetch", "git_history_ops", "workspace_checkpoint"],
        other: &["repo_path", "expected_remote_url"],
        ..NONE
    },
    Row {
        tools: &["flyio"],
        other: &["mount_path"],
        ..NONE
    },
    Row {
        tools: &["tunnel", "cloudflare_tunnel", "dev_tunnel_proxy"],
        other: &["local_host", "public_hostname"],
        ..NONE
    },
    // Its `prompt` is a command in one mode; see `shell_command`.
    Row {
        tools: &["schedule_cron"],
        other: &["workdir", "script_allowlist"],
        ..NONE
    },
    Row {
        tools: &["wasm_compute"],
        other: &["input_base64"],
        ..NONE
    },
    Row {
        tools: &["invoke_skill"],
        other: &["file", "args"],
        ..NONE
    },
    Row {
        tools: &["research_report"],
        other: &["sources"],
        ..NONE
    },
    // Read by `state` itself.
    Row {
        tools: &["apply_patch"],
        ..NONE
    },
    Row {
        tools: &["file_service"],
        other: &["path", "destination"],
        ..NONE
    },
    Row {
        tools: &["notebook"],
        other: &["path", "notebook_path", "source", "new_source"],
        ..NONE
    },
    Row {
        tools: &["spawn_subagent"],
        ..NONE
    },
    // They act on nothing that a rule could name.
    Row {
        tools: &[
            "advisor",
            "artifact_delete",
            "artifact_list",
            "artifact_read",
            "artifact_update",
            "ask_user",
            "async_inbox",
            "attach_verdict",
            "brief",
            "browser_close",
            "browser_console",
            "browser_read",
            "browser_screenshot",
            "computer",
            "config",
            "context7",
            "exit_plan_mode",
            "finalize_artifact",
            "followup_subagent",
            "get_shell_output",
            "get_time",
            "image_generate",
            "interrupt_subagent",
            "kill_shell",
            "list_mcp_resources",
            "list_mcp_sources",
            "list_mcp_tools",
            "send_message",
            "sequentialthinking",
            "sleep",
            "synthetic_output",
            "task_get",
            "task_list",
            "task_output",
            "task_stop",
            "task_update",
            "team_create",
            "team_delete",
            "todo_write",
            "tool_search",
            "wait_for_subagents",
            "web_search",
        ],
        ..NONE
    },
];

/// Arguments that a tool reads only for some of its operations: `(tool, argument, key of the
/// operation, operations)`. For any other operation they are not something the call acts on.
const ONLY_FOR: &[(&str, &str, &str, &[&str])] = &[
    ("git_read", "path", "operation", &["show", "blame"]),
    (
        "git_write",
        "paths",
        "operation",
        &["stage", "unstage", "discard"],
    ),
    ("git_write", "remote_url", "operation", &["set_remote"]),
    ("github", "path", "action", &["get_file"]),
    (
        "cloudflare",
        "workspace_path",
        "action",
        &["upload_r2_object"],
    ),
    ("browser_act", "path", "action", &["upload"]),
    ("browser_act", "url", "action", &["navigate"]),
    ("repl", "code", "operation", &["eval"]),
    ("process", "input", "operation", &["input"]),
    ("process", "input_base64", "operation", &["input"]),
];

/// Built-in tools whose effect lies in the tool they pass the call on to, so none is stated here.
const PASSES_ON: &[&str] = &["mcp_call"];

fn row(tool: &str) -> Option<&'static Row> {
    ROWS.iter().find(|row| row.tools.contains(&tool))
}

/// Whether there is a statement for `tool`.
pub fn is_stated(tool: &str) -> bool {
    row(tool).is_some()
}

/// The command that a tool other than the shell tools starts in the system's shell, now or on a
/// schedule. Such a call is judged like a shell call.
pub fn shell_command<'a>(tool: &str, args: &'a Value) -> Option<&'a str> {
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let command = match tool {
        "task_create" => text("command"),
        "schedule_cron" => text("prompt").filter(|_| {
            text("operation") == Some("register")
                && text("mode").is_some_and(|mode| mode.eq_ignore_ascii_case("scriptOnly"))
        }),
        _ => None,
    };
    command.map(str::trim).filter(|command| !command.is_empty())
}

/// What a call of `tool` with `args` acts on; `None` when nothing is stated about the tool.
pub fn state(tool: &str, args: &Value) -> Option<ToolStatement> {
    let row = row(tool)?;
    let read = |keys: &[&str]| {
        let keys: Vec<&str> = keys
            .iter()
            .copied()
            .filter(|key| {
                ONLY_FOR
                    .iter()
                    .find(|(name, argument, ..)| *name == tool && argument == key)
                    .is_none_or(|(_, _, operation, operations)| {
                        args.get(operation)
                            .and_then(Value::as_str)
                            .is_some_and(|operation| operations.contains(&operation))
                    })
            })
            .collect();
        texts(args, &keys)
    };
    let mut paths = read(row.paths);
    let mut commands = read(row.commands);
    match tool {
        "schedule_cron" => commands.extend(shell_command(tool, args).map(String::from)),
        "apply_patch" => {
            let patch = args.get("patch").and_then(Value::as_str);
            paths = crate::apply_patch::patch_files(patch.unwrap_or_default());
        }
        "file_service" => {
            let operation = args.get("operation").or_else(|| args.get("action"));
            let batch = operation
                .and_then(Value::as_str)
                .is_some_and(|operation| operation.trim().eq_ignore_ascii_case("batch"));
            let items = match args.get("operations").and_then(Value::as_array) {
                Some(items) if batch => items.as_slice(),
                _ => std::slice::from_ref(args),
            };
            // It reads `to` for `destination`, though its schema does not say so.
            paths = items
                .iter()
                .flat_map(|item| texts(item, &["path", "destination", "to"]))
                .collect();
        }
        "notebook" => {
            let key = match args.get("notebook_path") {
                Some(_) => "notebook_path",
                None => "path",
            };
            paths = texts(args, &[key]);
        }
        "spawn_subagent" => paths = texts(&args["worktree"], &["path"]),
        name if name.starts_with("git_") && name != "git_clone" => {
            let repo = args.get("repo_path").and_then(Value::as_str);
            let repo = repo.unwrap_or_default().trim().trim_end_matches('/');
            // The repository may be `repo_path` or a folder above it, so the file is one of the two.
            if !repo.is_empty() && repo != "." {
                let below: Vec<String> =
                    paths.iter().map(|path| format!("{repo}/{path}")).collect();
                paths.extend(below);
            }
        }
        _ => {}
    }
    Some(ToolStatement {
        paths,
        commands,
        urls: read(row.urls),
    })
}

/// The texts under `keys`, also those of a list; blank ones are left out.
fn texts(args: &Value, keys: &[&str]) -> Vec<String> {
    keys.iter()
        .filter_map(|key| args.get(key))
        .flat_map(|value| match value {
            Value::Array(items) => items.as_slice(),
            one => std::slice::from_ref(one),
        })
        .filter_map(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(String::from)
        .collect()
}

/// Whether `tool` has an argument that something runs.
#[cfg(test)]
pub(crate) fn runs_commands(tool: &str) -> bool {
    tool == "schedule_cron" || row(tool).is_some_and(|row| !row.commands.is_empty())
}

/// What is missing from the statement of `tool`: the tool itself, or arguments in its schema that
/// look like a path, a command or an address and have no place in its row. A host can check the
/// tools it adds with this.
pub fn unstated(tool: &str, schema: &Value) -> Vec<String> {
    if PASSES_ON.contains(&tool) {
        return Vec::new();
    }
    let Some(row) = row(tool) else {
        return vec![tool.to_string()];
    };
    // Whole words, so that `description` is no `script`.
    let looks_like_one = |key: &str| {
        key.split('_').any(|word| {
            [
                "path",
                "file",
                "dir",
                "url",
                "uri",
                "host",
                "hostname",
                "command",
                "cmd",
                "script",
                "binary",
                "source",
                "destination",
                "code",
                "input",
                "arg",
            ]
            .contains(&word.strip_suffix('s').unwrap_or(word))
        })
    };
    schema["properties"]
        .as_object()
        .into_iter()
        .flat_map(|properties| properties.keys())
        .filter(|key| looks_like_one(key))
        .filter(|key| {
            ![row.paths, row.commands, row.urls, row.other]
                .iter()
                .any(|known| known.contains(&key.as_str()))
        })
        .map(|key| format!("{tool}.{key}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn paths(tool: &str, args: Value) -> Vec<String> {
        state(tool, &args).expect("a statement").paths
    }

    #[test]
    fn a_tool_is_stated_once() {
        let mut tools: Vec<&str> = ROWS.iter().flat_map(|row| row.tools).copied().collect();
        let all = tools.len();
        tools.sort_unstable();
        tools.dedup();
        assert_eq!(tools.len(), all);
    }

    #[test]
    fn only_what_the_tool_reads_is_stated() {
        let decoy = json!({ "path": "a", "destination": "README.md", "command": "ls", "url": "x" });
        let stated = state("write_file", &decoy).unwrap();
        assert_eq!(stated.paths, ["a"]);
        assert!(stated.commands.is_empty() && stated.urls.is_empty());
        assert!(paths("shell", decoy).is_empty());
        assert_eq!(state("mcp__fs__move", &json!({ "path": "a" })), None);
        assert_eq!(state("mcp_call", &json!({ "path": "a" })), None);
    }

    #[test]
    fn a_batch_a_copy_and_a_patch_state_every_file() {
        let batch = json!({ "operation": "batch", "path": "decoy", "operations": [
            { "operation": "delete", "path": "a" },
            { "operation": "move", "path": "b", "destination": "c" },
        ]});
        assert_eq!(paths("file_service", batch), ["a", "b", "c"]);
        let copy = json!({ "operation": "copy", "path": "a", "to": "../b", "operations": [{ "path": "x" }] });
        assert_eq!(paths("file_service", copy), ["a", "../b"]);
        let patch = json!({ "path": "README.md", "patch": "*** a\n+++ x\n*** b\n+++ y" });
        assert_eq!(paths("apply_patch", patch), ["a", "b"]);
    }

    #[test]
    fn a_cell_and_a_branch_are_not_files() {
        let cell =
            json!({ "operation": "edit_cell", "path": "a.ipynb", "source": "open('target/x')" });
        assert_eq!(paths("notebook", cell), ["a.ipynb"]);
        let cell = json!({ "notebook_path": "b.ipynb", "path": "decoy", "new_source": "x" });
        assert_eq!(paths("notebook", cell), ["b.ipynb"]);
        assert!(paths("git_merge", json!({ "source": "x/target/y" })).is_empty());
        let staged = json!({ "repo_path": "sub/", "paths": ["a", "b"] });
        assert!(
            paths("git_write", staged.clone()).is_empty(),
            "no operation"
        );
        let mut staged = staged;
        staged["operation"] = "stage".into();
        assert_eq!(paths("git_write", staged), ["a", "b", "sub/a", "sub/b"]);
    }

    #[test]
    fn an_argument_the_operation_does_not_read_is_not_stated() {
        let push = json!({ "operation": "push", "paths": ["docs/a"] });
        assert!(paths("git_write", push).is_empty());
        let merge = json!({ "action": "merge_pr", "path": "docs/a" });
        assert!(paths("github", merge).is_empty());
        let file = json!({ "action": "get_file", "path": "docs/a" });
        assert_eq!(paths("github", file), ["docs/a"]);
    }

    #[test]
    fn options_for_another_program_are_stated() {
        let fetch = json!({ "url": "u", "output_path": "out/x", "extra_args": ["--exec", "rm x"] });
        let stated = state("media_fetch", &fetch).unwrap();
        assert_eq!(stated.commands, ["--exec", "rm x"]);
    }

    #[test]
    fn a_scheduled_script_is_a_shell_command_and_a_scheduled_prompt_is_not() {
        let script = json!({ "operation": "register", "mode": "SCRIPTONLY", "prompt": " rm x " });
        assert_eq!(shell_command("schedule_cron", &script), Some("rm x"));
        assert_eq!(state("schedule_cron", &script).unwrap().commands, ["rm x"]);
        let prompt = json!({ "operation": "register", "prompt": "rm x" });
        assert_eq!(shell_command("schedule_cron", &prompt), None);
        assert_eq!(
            shell_command("write_file", &json!({ "command": "ls" })),
            None
        );
    }
}
