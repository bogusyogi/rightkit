// CLI verbs and flags that stand on their own: `login` / `logout` for any
// provider and `import claude-code`.
//
// Included as a module of `main_runtime` (see `main_runtime.rs`).

// ── login / logout ───────────────────────────────────────────────────────────

use super::*;

/// `{app} login PROVIDER [--with-api-key]`.
///
/// `github` is the device flow. `PROVIDER --with-api-key` reads the key from
/// stdin and stores it exactly as `provider set-key` does (a dry run without
/// `--yes`, like every other write). Without the flag a provider signs in the
/// way `provider login` does (OAuth, or a vendor CLI's own sign-in).
pub(super) async fn cli_login(provider: &str, with_api_key: bool, yes: bool) -> i32 {
    let provider = provider.trim();
    if provider.eq_ignore_ascii_case("github") {
        if with_api_key {
            eprintln!(
                "GitHub signs in with the device flow, not an API key; run `{} login github`.",
                crate::host_identity::app()
            );
            return 2;
        }
        let result =
            tokio::task::spawn_blocking(crate::github_signin::device_sign_in_with_terminal).await;
        return match result {
            Ok(Ok(())) => {
                println!("GitHub sign-in saved.");
                0
            }
            Ok(Err(error)) => {
                eprintln!("GitHub sign-in failed: {error}");
                1
            }
            Err(error) => {
                eprintln!("GitHub sign-in failed: {error}");
                1
            }
        };
    }
    if provider.is_empty() {
        eprintln!(
            "`{} login` needs a provider id",
            crate::host_identity::app()
        );
        return 2;
    }
    if with_api_key {
        if !yes {
            return cli_gate::dry_run_exit(
                "login",
                "write",
                serde_json::json!({
                    "provider": provider,
                    "would": "read an API key from stdin and store it for this provider",
                }),
            );
        }
        return cli_provider_set_key(provider);
    }
    cli_provider(ProviderCommand::Login {
        provider: provider.to_string(),
    })
    .await
}

/// `{app} logout PROVIDER`: GitHub's sign-in, or what `provider logout`
/// removes (an OAuth sign-in, or the stored API key).
pub(super) async fn cli_logout(provider: &str) -> i32 {
    let provider = provider.trim();
    if provider.eq_ignore_ascii_case("github") {
        return match crate::github_signin::sign_out() {
            Ok(()) => {
                println!("GitHub sign-in removed.");
                0
            }
            Err(error) => {
                eprintln!("GitHub sign-out failed: {error}");
                1
            }
        };
    }
    if provider.is_empty() {
        eprintln!(
            "`{} logout` needs a provider id",
            crate::host_identity::app()
        );
        return 2;
    }
    cli_provider(ProviderCommand::Logout {
        provider: provider.to_string(),
    })
    .await
}

// ── run --worktree, apply ────────────────────────────────────────────────────

// ── import claude-code ───────────────────────────────────────────────────────

/// One chat read from another tool's files.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ImportedChat {
    pub(super) source_id: String,
    pub(super) title: String,
    pub(super) cwd: String,
    pub(super) started: Option<String>,
    /// `(role, text, timestamp)`, role `user` or `assistant`.
    pub(super) messages: Vec<(&'static str, String, Option<String>)>,
}

/// Biggest transcript file the importer reads.
pub(super) const IMPORT_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// The text of one Claude Code message: a string, or the `text` blocks of a
/// content array (tool calls, tool results and thinking are not text).
pub(super) fn claude_code_message_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(text) => text.trim().to_string(),
        serde_json::Value::Array(blocks) => blocks
            .iter()
            .filter(|block| block.get("type").and_then(serde_json::Value::as_str) == Some("text"))
            .filter_map(|block| block.get("text").and_then(serde_json::Value::as_str))
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Parse one Claude Code project transcript (JSONL: one JSON object per line, `type` `user`
/// or `assistant`, `message.role`, `message.content`, `cwd`, `sessionId`, `timestamp`).
/// Side-chain, meta and compaction-summary lines are skipped; consecutive turns of one role
/// are merged. `None` when the file holds no text turn.
pub(super) fn parse_claude_code_transcript(file_stem: &str, text: &str) -> Option<ImportedChat> {
    let mut chat = ImportedChat {
        source_id: String::new(),
        title: String::new(),
        cwd: String::new(),
        started: None,
        messages: Vec::new(),
    };
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if chat.source_id.is_empty() {
            if let Some(id) = value.get("sessionId").and_then(serde_json::Value::as_str) {
                chat.source_id = id.to_string();
            }
        }
        if chat.cwd.is_empty() {
            if let Some(cwd) = value.get("cwd").and_then(serde_json::Value::as_str) {
                chat.cwd = cwd.to_string();
            }
        }
        let role = match value.get("type").and_then(serde_json::Value::as_str) {
            Some("user") => "user",
            Some("assistant") => "assistant",
            _ => continue,
        };
        let flag = |key: &str| value.get(key).and_then(serde_json::Value::as_bool) == Some(true);
        if flag("isSidechain") || flag("isMeta") || flag("isCompactSummary") {
            continue;
        }
        let Some(content) = value.get("message").and_then(|m| m.get("content")) else {
            continue;
        };
        let body = claude_code_message_text(content);
        if body.is_empty() {
            continue;
        }
        let timestamp = value
            .get("timestamp")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        if chat.started.is_none() {
            chat.started = timestamp.clone();
        }
        match chat.messages.last_mut() {
            Some((last_role, last_text, _)) if *last_role == role => {
                last_text.push_str("\n\n");
                last_text.push_str(&body);
            }
            _ => chat.messages.push((role, body, timestamp)),
        }
    }
    if chat.messages.is_empty() {
        return None;
    }
    if chat.source_id.is_empty() {
        chat.source_id = file_stem.to_string();
    }
    chat.title = chat
        .messages
        .iter()
        .find(|(role, _, _)| *role == "user")
        .map(|(_, text, _)| {
            let first = text.lines().next().unwrap_or("").trim();
            let mut title: String = first.chars().take(80).collect();
            if first.chars().count() > 80 {
                title.push_str("...");
            }
            title
        })
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Imported chat".to_string());
    Some(chat)
}

/// `~/.claude/projects`, where Claude Code keeps one folder per project.
pub(super) fn claude_code_projects_dir() -> Option<std::path::PathBuf> {
    rightkit_agent_config::os_home_dir().map(|home| home.join(".claude").join("projects"))
}

/// The chats of one workspace found under `projects`: every `<project>/<session>.jsonl`
/// whose recorded `cwd` is the workspace or below it. Symlinks and files over
/// [`IMPORT_MAX_FILE_BYTES`] are skipped.
pub(super) fn collect_claude_code_chats(
    projects: &std::path::Path,
    workspace: &std::path::Path,
) -> Vec<ImportedChat> {
    let mut chats = Vec::new();
    let Ok(project_dirs) = std::fs::read_dir(projects) else {
        return chats;
    };
    for project in project_dirs.flatten() {
        let Ok(files) = std::fs::read_dir(project.path()) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > IMPORT_MAX_FILE_BYTES {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("chat")
                .to_string();
            let Some(chat) = parse_claude_code_transcript(&stem, &String::from_utf8_lossy(&bytes))
            else {
                continue;
            };
            if std::path::Path::new(&chat.cwd).starts_with(workspace) {
                chats.push(chat);
            }
        }
    }
    chats.sort_by(|a, b| (&a.started, &a.source_id).cmp(&(&b.started, &b.source_id)));
    chats
}

/// The session id one imported chat gets: stable, so a second import finds the first.
pub(super) fn imported_session_id(source: ImportSource, source_id: &str) -> String {
    let safe: String = source_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .take(120)
        .collect();
    match source {
        ImportSource::ClaudeCode => format!("imported-claude-code-{safe}"),
    }
}

/// `{app} import claude-code [--dry-run] [--json] [--workspace PATH]`.
///
/// Without `--yes` (or with `--dry-run`) it lists what it would import and changes
/// nothing. With `--yes` it creates one dormant session per chat through
/// the daemon (`POST /sessions/import`): the text of each turn only, no model call.
/// The workspace must be trusted: reading another tool's chats is the trust gate's
/// business. Importing the same chat twice is a no-op (`already_imported`).
pub(super) async fn cli_import(
    source: ImportSource,
    dry_run: bool,
    json: bool,
    workspace: Option<&str>,
    yes: bool,
) -> i32 {
    let workspace = workspace
        .map(str::to_string)
        .unwrap_or_else(default_cli_workspace);
    let workspace_path = std::path::Path::new(&workspace)
        .canonicalize()
        .unwrap_or_else(|_| std::path::PathBuf::from(&workspace));
    let source_name = match source {
        ImportSource::ClaudeCode => "claude-code",
    };
    let perform = yes && !dry_run;
    if perform
        && workspace_trust_for(&workspace_path.to_string_lossy())
            != rightkit_agent_policy::WorkspaceTrust::Trusted
    {
        return cli_gate::refuse_exit(
            "import",
            RunExitCode::UntrustedWorkspace,
            "this workspace is not trusted: trust it from the TUI or the desktop app (`/trust`) before importing chats into it; `--dry-run` lists them without that",
        );
    }
    let Some(projects) = claude_code_projects_dir() else {
        eprintln!("cannot find the home directory, so there is no Claude Code data to read");
        return 1;
    };
    let chats = match source {
        ImportSource::ClaudeCode => collect_claude_code_chats(&projects, &workspace_path),
    };
    let listing: Vec<serde_json::Value> = chats
        .iter()
        .map(|chat| {
            serde_json::json!({
                "source_id": chat.source_id,
                "title": chat.title,
                "messages": chat.messages.len(),
                "cwd": chat.cwd,
                "started": chat.started,
            })
        })
        .collect();
    if !perform {
        if json {
            println!(
                "{}",
                serde_json::json!({
                    "source": source_name,
                    "workspace": workspace_path,
                    "dry_run": true,
                    "chats": listing,
                })
            );
        } else {
            println!(
                "{} chat(s) from {source_name} would be imported for {}:",
                chats.len(),
                workspace_path.display()
            );
            for chat in &chats {
                println!(
                    "  {} ({} messages) {}",
                    chat.source_id,
                    chat.messages.len(),
                    chat.title
                );
            }
            if !chats.is_empty() {
                println!("Pass --yes to import them.");
            }
        }
        return 0;
    }
    let Some((base_url, token)) = crate::cli_presence::resolve_daemon_or_autostart().await else {
        return host_unreachable_exit(false);
    };
    let mut results = Vec::new();
    let mut failed = false;
    for chat in &chats {
        let session_id = imported_session_id(source, &chat.source_id);
        let messages: Vec<serde_json::Value> = chat
            .messages
            .iter()
            .map(|(role, text, timestamp)| {
                serde_json::json!({ "role": role, "text": text, "timestamp": timestamp })
            })
            .collect();
        let body = serde_json::json!({
            "id": session_id,
            "title": chat.title,
            "workspaceRoot": workspace_path,
            "source": source_name,
            "messages": messages,
        });
        let status = match rightkit_agent_daemon::http_client::daemon_call(
            rightkit_http::Method::Post,
            &format!("{base_url}/sessions/import"),
            &token,
            Some(&body),
        )
        .await
        {
            Ok(resp) if rightkit_agent_daemon::http_client::is_success(resp.status) => "imported",
            Ok(resp) if resp.status == 409 => "already_imported",
            Ok(resp) => {
                eprintln!(
                    "daemon returned {} importing chat {}",
                    resp.status, chat.source_id
                );
                failed = true;
                "failed"
            }
            Err(error) => {
                eprintln!("Failed to contact daemon: {error}");
                failed = true;
                "failed"
            }
        };
        results.push(serde_json::json!({
            "source_id": chat.source_id,
            "session_id": session_id,
            "status": status,
            "messages": chat.messages.len(),
        }));
    }
    if json {
        println!(
            "{}",
            serde_json::json!({
                "source": source_name,
                "workspace": workspace_path,
                "dry_run": false,
                "chats": results,
            })
        );
    } else {
        for result in &results {
            println!(
                "{} {} -> session {}",
                result["status"].as_str().unwrap_or(""),
                result["source_id"].as_str().unwrap_or(""),
                result["session_id"].as_str().unwrap_or("")
            );
        }
        if results.is_empty() {
            println!(
                "No {source_name} chats found for {}.",
                workspace_path.display()
            );
        }
    }
    if failed {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod cli_extras_tests {
    use super::*;

    #[test]
    fn review_scope_names_the_scope_and_refuses_an_option_looking_commit() {
        assert_eq!(
            review_scope(None, false, None).unwrap(),
            ReviewScope::Current
        );
        assert_eq!(
            review_scope(Some(" main "), false, None).unwrap(),
            ReviewScope::Base("main".to_string())
        );
        assert_eq!(
            review_scope(None, true, None).unwrap(),
            ReviewScope::Uncommitted
        );
        assert_eq!(
            review_scope(None, false, Some("abc1234")).unwrap(),
            ReviewScope::Commit("abc1234".to_string())
        );
        assert!(review_scope(None, false, Some("--output=x")).is_err());
        assert!(review_scope(None, false, Some("a b")).is_err());
        let goal = build_cli_review_goal(&[], &ReviewScope::Uncommitted, &[]);
        assert!(goal.contains("uncommitted") && goal.contains("working tree"));
        let goal = build_cli_review_goal(&[], &ReviewScope::Commit("abc1234".to_string()), &[]);
        assert!(goal.contains("git show abc1234"));
    }

    #[test]
    fn a_claude_code_transcript_keeps_text_turns_only() {
        let lines = [
            r#"{"type":"queue-operation","sessionId":"s1"}"#,
            r#"{"type":"user","sessionId":"s1","cwd":"/w","timestamp":"2026-11-01T10:00:00Z","message":{"role":"user","content":"first question"}}"#,
            r#"{"type":"assistant","sessionId":"s1","cwd":"/w","timestamp":"2026-11-01T10:00:02Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"part one"}]}}"#,
            r#"{"type":"assistant","sessionId":"s1","cwd":"/w","message":{"role":"assistant","content":[{"type":"tool_use","id":"t","name":"Bash","input":{}}]}}"#,
            r#"{"type":"assistant","sessionId":"s1","cwd":"/w","message":{"role":"assistant","content":[{"type":"text","text":"part two"}]}}"#,
            r#"{"type":"user","sessionId":"s1","cwd":"/w","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":"x"}]}}"#,
            r#"{"type":"user","sessionId":"s1","cwd":"/w","isMeta":true,"message":{"role":"user","content":"meta"}}"#,
            r#"{"type":"user","sessionId":"s1","cwd":"/w","isSidechain":true,"message":{"role":"user","content":"side"}}"#,
            "not json",
        ]
        .join("\n");
        let chat = parse_claude_code_transcript("file-stem", &lines).expect("a chat");
        assert_eq!(chat.source_id, "s1");
        assert_eq!(chat.cwd, "/w");
        assert_eq!(chat.title, "first question");
        assert_eq!(chat.messages.len(), 2);
        assert_eq!(chat.messages[0].0, "user");
        assert_eq!(chat.messages[1].0, "assistant");
        assert_eq!(chat.messages[1].1, "part one\n\npart two");
        assert!(parse_claude_code_transcript("x", r#"{"type":"mode"}"#).is_none());
    }

    #[test]
    fn a_plugin_ref_of_seven_to_forty_hex_digits_is_a_commit() {
        assert!(is_commit_sha_ref("abc1234"));
        assert!(is_commit_sha_ref(&"a".repeat(40)));
        assert!(!is_commit_sha_ref("abc123"));
        assert!(!is_commit_sha_ref(&"a".repeat(41)));
        assert!(!is_commit_sha_ref("v1.2.3"));
        assert!(!is_commit_sha_ref("release-1"));
    }

    #[test]
    fn imported_session_ids_are_stable_and_safe() {
        assert_eq!(
            imported_session_id(ImportSource::ClaudeCode, "ab12/../cd"),
            "imported-claude-code-ab12----cd"
        );
    }
}
