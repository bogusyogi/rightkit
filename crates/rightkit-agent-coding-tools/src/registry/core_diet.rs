//! The smaller always-on tool block (`harness_options::core_diet`): what a normal edit task needs, in
//! short words. Only the request's tool block changes: a tool keeps its own description, schema and
//! argument checks, and a tool taken out of the block is found and loaded through `tool_search`.

use crate::harness_options;
use crate::tool_options;
use serde_json::{json, Value};

/// The tools every request carries.
pub(super) const DIET_TOOL_NAMES: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "shell",
    "search",
    "list_files",
    "tool_search",
];

const READ_PLAIN: &str = "Read a file. First line: `tag <id>`, the file's version; then number, tab, text per line. At most 2000 lines per call; page with offset/limit.";
const READ_TAGGED: &str = "Read a file. First line: `tag <id>`, the file's version; the other lines look like `     1:a3f: text`. At most 2000 lines per call; page with offset/limit.";
const READ_HASHED: &str = "Read a file. Lines look like `     1:a3f: text` (number and line hash). At most 2000 lines per call; page with offset/limit.";
const EDIT_LINES: &str = "Change a file. By line: tag (from your latest read, symbol search or edit), start_line, end_line, new_string; '' deletes; end_line = start_line - 1 inserts before start_line. Lines must have been read; a stale tag is refused with the current lines. By text: old_string, exact and unique unless replace_all, without line prefixes. The result gives the new tag.";
const EDIT_PLAIN: &str = "Replace old_string, exact file text without line numbers and unique unless replace_all, with new_string. An exact match needs no prior read.";
const EDIT_HASHED: &str = "Replace old_string, exact and unique unless replace_all, with new_string. old_string may keep read_file's line prefixes; a stale one is refused. An exact match needs no prior read.";
const SEARCH_SYMBOL: &str = "Find code; respects .gitignore. symbol: a name or Type::name returns its definition with line numbers (Rust, Python, Go, JS, TS). pattern: regex over file contents.";
const SEARCH_PATTERN: &str = "Regex search over file contents; respects .gitignore.";
const TOOL_SEARCH: &str = "Find and load any tool not listed here: several edits or a patch in one call, task list, asking the user, leaving plan mode, git, web, browser, sub-agents, skills, code intelligence, notebooks, MCP. Say what you need in a few words; matches can be called from the next step. No query: an index of every tool.";

fn text() -> Value {
    json!({ "type": "string" })
}

fn integer() -> Value {
    json!({ "type": "integer" })
}

fn boolean() -> Value {
    json!({ "type": "boolean" })
}

fn schema(required: &[&str], properties: Value) -> Value {
    let mut schema = json!({ "type": "object", "properties": properties });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

fn read_file() -> (&'static str, Value) {
    let mut properties = json!({
        "path": text(),
        "offset": { "type": "integer", "description": "First line, 1-based" },
        "limit": integer(),
        "page": { "type": "integer", "description": "PDF page" },
        "page_limit": integer()
    });
    if tool_options::read_file_windows() {
        properties["allow_large"] = json!({ "type": "boolean", "description": "Up to 1 MiB" });
    }
    let description = if harness_options::read_plain() {
        READ_PLAIN
    } else if harness_options::line_edit() {
        READ_TAGGED
    } else {
        READ_HASHED
    };
    (description, schema(&["path"], properties))
}

fn edit_file() -> (&'static str, Value) {
    if harness_options::line_edit() {
        let properties = json!({
            "path": text(),
            "tag": text(),
            "start_line": integer(),
            "end_line": integer(),
            "old_string": text(),
            "new_string": text(),
            "replace_all": boolean()
        });
        return (EDIT_LINES, schema(&["path", "new_string"], properties));
    }
    let properties = json!({
        "path": text(),
        "old_string": text(),
        "new_string": text(),
        "replace_all": boolean()
    });
    let description = if harness_options::read_plain() {
        EDIT_PLAIN
    } else {
        EDIT_HASHED
    };
    (
        description,
        schema(&["path", "old_string", "new_string"], properties),
    )
}

fn search() -> (&'static str, Value) {
    let mut properties = json!({
        "pattern": text(),
        "path": { "type": "string", "description": "File or folder" },
        "file_glob": text(),
        "case_sensitive": { "type": "boolean", "description": "Default false" },
        "output_mode": { "type": "string", "enum": ["content", "files_with_matches", "count"] },
        "context": { "type": "integer", "description": "Lines around each match" },
        "before_context": integer(),
        "after_context": integer(),
        "max_results": integer(),
        "cursor": { "type": "string", "description": "From a truncated result" }
    });
    if tool_options::search_workspace_grep() {
        properties["multiline"] = boolean();
    }
    if harness_options::symbol() {
        properties["symbol"] = text();
        return (SEARCH_SYMBOL, schema(&[], properties));
    }
    (SEARCH_PATTERN, schema(&["pattern"], properties))
}

#[cfg(feature = "host")]
fn shell() -> (&'static str, Value) {
    let mut properties = json!({
        "command": text(),
        "timeout_ms": { "type": "integer", "description": "Default 30000, max 300000" },
        "run_in_background": { "type": "boolean", "description": "For servers and watchers; returns a shell_id" },
        "execution_channel": { "type": "string", "enum": ["pipe", "pty"], "description": "pty: interactive" },
        "pty_size": {
            "type": "object",
            "properties": { "rows": integer(), "cols": integer() },
            "required": ["rows", "cols"]
        }
    });
    if crate::shell::shell_workdir() {
        properties["workdir"] = text();
    }
    (
        "Run a shell command in the workspace; returns stdout and stderr together, at most 50 KB.",
        schema(&["command"], properties),
    )
}

/// The short definition of a tool in the diet block; `None` for every other tool.
pub(super) fn short_definition(name: &str) -> Option<(&'static str, Value)> {
    Some(match name {
        "read_file" => read_file(),
        "edit_file" => edit_file(),
        "search" => search(),
        #[cfg(feature = "host")]
        "shell" => shell(),
        "write_file" => (
            "Create or overwrite a file. Overwriting needs a complete read_file of it first.",
            schema(
                &["path", "content"],
                json!({ "path": text(), "content": text() }),
            ),
        ),
        "list_files" => (
            "List workspace files; respects .gitignore.",
            schema(
                &[],
                json!({
                    "path": text(),
                    "glob": { "type": "string", "description": "'*.rs' or 'src/**/*.rs'" },
                    "max": integer()
                }),
            ),
        ),
        "tool_search" => (TOOL_SEARCH, schema(&[], json!({ "query": text() }))),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::context::ToolContext;
    use crate::harness_options::test_switches::force;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};

    fn block(registry: &ToolRegistry) -> Vec<Value> {
        tool_defs_for_messages(registry, &PromotedToolState::new())
    }

    fn names(block: &[Value]) -> Vec<&str> {
        block
            .iter()
            .filter_map(|def| def["function"]["name"].as_str())
            .collect()
    }

    fn bytes(block: &[Value]) -> usize {
        serde_json::to_vec(block).unwrap().len()
    }

    #[test]
    fn the_diet_block_is_smaller_and_holds_only_the_edit_task_tools() {
        let registry = ToolRegistry::build_default().with_lazy_loading(true);
        let before = block(&registry);
        assert!(names(&before).contains(&"multi_edit"));
        let _on = force(&["core_diet"]);
        let after = block(&registry);
        for name in names(&after) {
            assert!(
                DIET_TOOL_NAMES.contains(&name) || !CORE_TOOL_NAMES.contains(&name),
                "{name}"
            );
        }
        assert!(bytes(&after) * 2 < bytes(&before));
    }

    /// An argument in a short schema that the tool does not take would be a broken promise.
    #[test]
    fn short_schemas_name_only_arguments_the_tool_takes() {
        let arms: [&[&'static str]; 2] = [&[], &["read_plain", "line_edit", "symbol"]];
        for switches in arms {
            let _on = force(switches);
            let registry = ToolRegistry::build_default();
            for name in DIET_TOOL_NAMES {
                let Some(tool) = registry.get(name) else {
                    continue;
                };
                let (_, short) = short_definition(name).expect("a short definition");
                let full = tool.input_schema();
                assert_eq!(short["required"], full["required"], "{name}");
                for argument in short["properties"].as_object().unwrap().keys() {
                    assert!(
                        full["properties"].get(argument).is_some(),
                        "{name}: {argument}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn a_tool_out_of_the_block_is_found_and_promoted_with_its_full_schema() {
        use rightkit_agent_engine_protocol::{ToolCall, TranscriptMessage};
        let _on = force(&["core_diet"]);
        let registry = ToolRegistry::build_default().with_lazy_loading(true);
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "s1",
            dir.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        );
        let finder = registry.get("tool_search").unwrap();
        for name in CORE_TOOL_NAMES
            .iter()
            .filter(|name| !DIET_TOOL_NAMES.contains(name))
        {
            let Some(tool) = registry.get(name) else {
                continue;
            };
            let found = finder.execute(json!({ "query": name }), &ctx).await;
            let messages = vec![
                TranscriptMessage::Assistant {
                    id: "a1".into(),
                    created_at: "t".into(),
                    content: String::new(),
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        extra_content: None,
                        id: "s1".into(),
                        name: "tool_search".into(),
                        arguments_json: "{}".into(),
                    }],
                    pinned: false,
                    origin: None,
                },
                TranscriptMessage::Tool {
                    id: "r1".into(),
                    created_at: "t".into(),
                    tool_call_id: "s1".into(),
                    summary: found.content,
                    output: None,
                    trust: None,
                    is_error: false,
                    pinned: false,
                    process_id: None,
                },
            ];
            let promoted = tool_defs_for_full_history(&registry, &messages);
            let shipped = promoted
                .iter()
                .find(|def| def["function"]["name"] == **name)
                .unwrap_or_else(|| panic!("{name} was not promoted"));
            assert_eq!(shipped["function"]["description"], tool.description());
        }
    }

    #[test]
    fn without_tool_search_nothing_is_taken_out() {
        let _on = force(&["core_diet"]);
        let mut registry = ToolRegistry::build_default().with_lazy_loading(true);
        assert!(!registry.is_prelude_tool("multi_edit"));
        registry.remove("tool_search");
        assert!(registry.is_prelude_tool("multi_edit"));
        assert!(!registry.is_prelude_tool("web_search"));
    }
}
