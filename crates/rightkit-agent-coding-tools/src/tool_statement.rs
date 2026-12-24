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
        commands: &["input"],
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
    Row {
        tools: &["ocr"],
        paths: &["image_path"],
        commands: &["binary"],
        ..NONE
    },
    Row {
        tools: &["ocr_onnx"],
        paths: &["image_path"],
        other: &["model_dir"],
        ..NONE
    },
    Row {
        tools: &["web_extract"],
        commands: &["binary"],
        urls: &["url"],
        ..NONE
    },
    Row {
        tools: &["media_fetch"],
        paths: &["output_path"],
        commands: &["binary"],
        urls: &["url"],
        ..NONE
    },
    Row {
        tools: &["ffmpeg_extract"],
        paths: &["input_path", "output_path"],
        commands: &["binary"],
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
    // Their paths are relative to `repo_path`; see `state`.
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
    Row {
        tools: &["schedule_cron"],
        other: &["workdir", "script_allowlist"],
        ..NONE
    },
    Row {
        tools: &["invoke_skill"],
        other: &["file"],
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
            "wasm_compute",
            "web_search",
        ],
        ..NONE
    },
];

/// Built-in tools whose effect lies in the tool they pass the call on to, so none is stated here.
#[cfg(test)]
const PASSES_ON: &[&str] = &["mcp_call"];

fn row(tool: &str) -> Option<&'static Row> {
    ROWS.iter().find(|row| row.tools.contains(&tool))
}

/// Whether there is a statement for `tool`.
pub fn is_stated(tool: &str) -> bool {
    row(tool).is_some()
}

/// What a call of `tool` with `args` acts on; `None` when nothing is stated about the tool.
pub fn state(tool: &str, args: &Value) -> Option<ToolStatement> {
    let row = row(tool)?;
    let mut paths = texts(args, row.paths);
    match tool {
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
            if !repo.is_empty() && repo != "." {
                for path in &mut paths {
                    *path = format!("{repo}/{path}");
                }
            }
        }
        _ => {}
    }
    Some(ToolStatement {
        paths,
        commands: texts(args, row.commands),
        urls: texts(args, row.urls),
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

/// What is missing from the statement of `tool`: the tool itself, or arguments in its schema that
/// look like a path, a command or an address and have no place in its row.
#[cfg(test)]
pub(crate) fn unstated(tool: &str, schema: &Value) -> Vec<String> {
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
        assert_eq!(paths("git_write", staged), ["sub/a", "sub/b"]);
    }
}
