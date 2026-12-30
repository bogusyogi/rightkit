use super::*;

pub struct ShellTool;
pub struct PowerShellTool;

#[derive(Clone, Copy)]
pub enum ShellFlavor {
    Platform,
    PowerShell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellExecutionBackend<'a> {
    Local,
    Unsupported(&'a str),
}

/// The platform shell + its "run this command string" flag. PowerShell on
/// Windows (with `-Command`). On Unix `bash -c` where bash is installed, because models write bash
/// (`<(..)`, `[[ .. ]]`, `${PIPESTATUS[0]}`) and `sh` is often a shell without it; else `sh -c`.
pub fn platform_shell() -> (&'static str, &'static str) {
    static BASH: std::sync::LazyLock<Option<&'static str>> = std::sync::LazyLock::new(|| {
        ["/bin/bash", "/usr/bin/bash"]
            .into_iter()
            .find(|path| Path::new(path).is_file())
    });
    if cfg!(windows) {
        ("powershell", "-Command")
    } else {
        (BASH.unwrap_or("sh"), "-c")
    }
}

pub fn selected_shell(flavor: ShellFlavor) -> (&'static str, &'static str) {
    match flavor {
        ShellFlavor::Platform => platform_shell(),
        ShellFlavor::PowerShell if cfg!(windows) => ("powershell", "-Command"),
        ShellFlavor::PowerShell => ("pwsh", "-Command"),
    }
}

/// Whether this machine can actually run the `powershell` tool.
///
/// Windows always can. Elsewhere the tool shells out to `pwsh`, which is not
/// installed by default on macOS or Linux, so the registry uses this to decide
/// whether to offer the tool at all rather than advertising one that fails on
/// first use.
pub fn powershell_available() -> bool {
    if cfg!(windows) {
        return true;
    }
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let candidate = dir.join("pwsh");
                std::fs::metadata(&candidate).is_ok_and(|m| m.is_file())
            })
        })
        .unwrap_or(false)
}

pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub const MAX_TIMEOUT_MS: u64 = 300_000;

#[async_trait::async_trait]
impl Tool for ShellTool {
    fn name(&self) -> &str {
        "shell"
    }
    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::Shell)
    }

    fn process_resource_kind(
        &self,
    ) -> Option<rightkit_agent_engine_runtime_resources::ResourceKind> {
        Some(rightkit_agent_engine_runtime_resources::ResourceKind::ChildProcess)
    }

    fn durable_write_kind(&self, args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        // A strictly read-only command (the AutoSafe allowlist without the sandbox tier:
        // `git log`, `ls`, `cat`, `grep`, ...) persists nothing, so content the session read
        // from outside cannot turn it into a durable write. Everything else, including
        // interpreters and network tools, stays a durable write.
        let command = args
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if only_reads(command) {
            return None;
        }
        Some(rightkit_agent_policy::DurableWriteKind::ShellCommand)
    }

    fn description(&self) -> &str {
        "Execute shell command; returns stdout+stderr combined (30s timeout, max 50KB). use run_in_background=true for dev servers/watchers (returns shell_id to poll). Fail: command blocked by destructive guard (rm -rf, format disk) or permission denied."
    }

    fn input_schema(&self) -> Value {
        let mut schema = json!({
            "type": "object",
            "required": ["command"],
            "properties": {
                "command": { "type": "string", "description": "Shell command to execute" },
                "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds (max 300000)" },
                "run_in_background": { "type": "boolean", "description": "Run detached and return a shell_id instead of blocking (default false)" },
                "execution_channel": { "type": "string", "enum": ["pipe", "pty"], "default": "pipe", "description": "PTY returns a session-owned process handle for interactive input/output; it does not select ServiceHost." },
                "pty_size": { "type": "object", "additionalProperties": false, "properties": { "rows": { "type": "integer", "minimum": 1, "maximum": 32767 }, "cols": { "type": "integer", "minimum": 1, "maximum": 32767 } }, "required": ["rows", "cols"] }
            }
        });
        // Only with `set_shell_workdir`: the schema is otherwise exactly as it was.
        if shell_workdir() {
            schema["properties"]["workdir"] = json!({ "type": "string", "description": "Directory to run in, inside the workspace (default: the workspace root)" });
        }
        schema
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        execute_shell(args, ctx, ShellFlavor::Platform).await
    }
}

#[async_trait::async_trait]
impl Tool for PowerShellTool {
    fn name(&self) -> &str {
        "powershell"
    }

    fn description(&self) -> &str {
        "Execute a PowerShell command in the workspace using powershell on Windows or pwsh elsewhere. Uses the same destructive guard, permission checks, timeout, output limit, and background-shell support as shell."
    }

    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::Shell)
    }

    fn process_resource_kind(
        &self,
    ) -> Option<rightkit_agent_engine_runtime_resources::ResourceKind> {
        Some(rightkit_agent_engine_runtime_resources::ResourceKind::ChildProcess)
    }

    fn durable_write_kind(&self, _args: &Value) -> Option<rightkit_agent_policy::DurableWriteKind> {
        Some(rightkit_agent_policy::DurableWriteKind::ShellCommand)
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["command"],
            "properties": {
                "command": { "type": "string", "description": "PowerShell command to execute" },
                "timeout_ms": { "type": "integer", "description": "Timeout in milliseconds (max 300000)" },
                "run_in_background": { "type": "boolean", "description": "Run detached and return a shell_id instead of blocking (default false)" },
                "execution_channel": { "type": "string", "enum": ["pipe", "pty"], "default": "pipe", "description": "PTY returns a session-owned process handle for interactive input/output; it does not select ServiceHost." },
                "pty_size": { "type": "object", "additionalProperties": false, "properties": { "rows": { "type": "integer", "minimum": 1, "maximum": 32767 }, "cols": { "type": "integer", "minimum": 1, "maximum": 32767 } }, "required": ["rows", "cols"] }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        execute_shell(args, ctx, ShellFlavor::PowerShell).await
    }
}

/// A command on the strict read-only list (`git log`, `ls`, `cat`, `grep`, `true`, ...): it
/// persists nothing, so content the session read from outside does not make it a durable write.
/// The one answer for the approval step and for the tool's own refusal: when only the first used
/// it, `ls` after a tool server's reply asked for no approval and was then refused without one.
fn only_reads(command: &str) -> bool {
    !cfg!(windows)
        && !command.trim().is_empty()
        && matches!(
            rightkit_agent_policy::classify_shell_command(
                command,
                rightkit_agent_policy::ShellDialect::Posix
            ),
            rightkit_agent_policy::ShellCommandClassification::Routine
        )
}

/// Files and folders in a workspace that decide what a FUTURE session runs or is allowed to do:
/// hooks, config, MCP servers, rules, skills and instruction files (the same set
/// `durable_write::repository_policy_kind` guards for typed writes). The host's state folder is
/// `rightkit_agent_config::state_dir_name`.
pub fn protected_paths() -> Vec<String> {
    let state_dir = rightkit_agent_config::state_dir_name();
    let mut paths: Vec<String> = [
        "hooks.json",
        "hooks",
        "config.toml",
        "mcp.json",
        "policy.toml",
        "policy.abac.yaml",
        "policy.abac.yml",
        "permission-rules.json",
        "schedules.json",
        "skills",
        "agents",
        "rules",
        "instructions",
    ]
    .iter()
    .map(|name| format!("{state_dir}/{name}"))
    .collect();
    paths.extend(
        [
            ".claude/skills",
            ".claude/rules",
            ".claude/instructions",
            ".mcp.json",
            "AGENTS.md",
            "CLAUDE.md",
            "RIGHT.md",
        ]
        .iter()
        .map(|path| path.to_string()),
    );
    paths
}
pub const PROTECTED_SNAPSHOT_MAX_FILES: usize = 400;
pub const PROTECTED_SNAPSHOT_MAX_BYTES: u64 = 2 * 1024 * 1024;

pub type ProtectedFiles = std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>>;

/// Whether the file at `path` still holds exactly `content`.
pub fn file_holds(path: &std::path::Path, content: &[u8]) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.len() == content.len() as u64)
        && std::fs::read(path).is_ok_and(|now| now == content)
}

/// State of the protected paths before a shell command, so changes made by the command can be
/// undone. `None` content means the file was too large, or past the file limit, to hold; such a
/// file is left alone. Every file is named all the same: one that is not named here counts as
/// created by the command.
pub struct ProtectedSnapshot {
    pub files: ProtectedFiles,
    /// Paths that could not be listed. Nothing under one is removed.
    pub blind: Vec<std::path::PathBuf>,
}

impl ProtectedSnapshot {
    pub fn collect(workspace: &std::path::Path) -> (ProtectedFiles, Vec<std::path::PathBuf>) {
        fn walk(
            path: &std::path::Path,
            out: &mut ProtectedFiles,
            blind: &mut Vec<std::path::PathBuf>,
        ) {
            let meta = match std::fs::symlink_metadata(path) {
                Ok(meta) => meta,
                Err(error) => {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        blind.push(path.to_path_buf());
                    }
                    return;
                }
            };
            if meta.file_type().is_symlink() {
                // A link is recorded by its target, never followed: a command must not be able
                // to plant `hooks.json` as a link to a file elsewhere.
                let target = std::fs::read_link(path)
                    .map(|t| t.to_string_lossy().into_owned())
                    .unwrap_or_default();
                out.insert(
                    path.to_path_buf(),
                    Some(format!("\u{0}symlink:{target}").into_bytes()),
                );
            } else if meta.is_dir() {
                let Ok(entries) = std::fs::read_dir(path) else {
                    blind.push(path.to_path_buf());
                    return;
                };
                for entry in entries {
                    match entry {
                        Ok(entry) => walk(&entry.path(), out, blind),
                        Err(_) => blind.push(path.to_path_buf()),
                    }
                }
            } else if meta.is_file() {
                let content = (out.len() < PROTECTED_SNAPSHOT_MAX_FILES
                    && meta.len() <= PROTECTED_SNAPSHOT_MAX_BYTES)
                    .then(|| std::fs::read(path).ok())
                    .flatten();
                out.insert(path.to_path_buf(), content);
            }
        }
        let mut out = std::collections::BTreeMap::new();
        let mut blind = Vec::new();
        // Single files first, so a full folder does not use up the limit before them.
        let mut paths: Vec<std::path::PathBuf> = protected_paths()
            .iter()
            .map(|relative| workspace.join(relative))
            .collect();
        paths.sort_by_key(|path| path.is_dir());
        for path in paths {
            walk(&path, &mut out, &mut blind);
        }
        (out, blind)
    }

    pub fn take(workspace: &std::path::Path) -> Self {
        let (files, blind) = Self::collect(workspace);
        Self { files, blind }
    }

    /// Put every protected file back as it was and remove ones the command created. Returns the
    /// workspace-relative paths that had been changed.
    pub fn undo_changes(&self, workspace: &std::path::Path) -> Vec<String> {
        let (after, _) = Self::collect(workspace);
        let mut changed = Vec::new();
        let name = |path: &std::path::Path| {
            path.strip_prefix(workspace)
                .unwrap_or(path)
                .display()
                .to_string()
        };
        for (path, now) in &after {
            match self.files.get(path) {
                // Created by the command.
                None if self.blind.iter().any(|folder| path.starts_with(folder)) => {
                    changed.push(format!(
                        "{} (not removed: its folder could not be listed before the command)",
                        name(path)
                    ));
                }
                None => {
                    let _ = std::fs::remove_file(path);
                    changed.push(name(path));
                }
                // `now` is `None` for a file past the limit in this second reading.
                Some(Some(before))
                    if now
                        .as_ref()
                        .map_or_else(|| !file_holds(path, before), |now| now != before) =>
                {
                    // Remove first: the path may now be a link, and a write would follow it.
                    let _ = std::fs::remove_file(path);
                    if !before.starts_with(b"\0symlink:") {
                        let _ = std::fs::write(path, before);
                    }
                    changed.push(name(path));
                }
                _ => {}
            }
        }
        for (path, before) in &self.files {
            if after.contains_key(path) {
                continue;
            }
            // Deleted by the command (a deleted link is not recreated).
            if let Some(before) = before.as_ref().filter(|b| !b.starts_with(b"\0symlink:")) {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(path, before);
                changed.push(name(path));
            }
        }
        changed
    }
}

/// Whether the command goes on after the call returns: in the background or in a terminal.
pub fn shell_outlives_call(args: &Value) -> bool {
    args["run_in_background"].as_bool().unwrap_or(false)
        || args["execution_channel"].as_str() == Some("pty")
}

/// Runs the shell command; with `set_shell_protect_config_files`, when content read earlier in
/// this session is not the user's word (the state in which a typed write to these files is
/// refused), a change the command made to a protected file is undone and reported.
///
/// The check is made when the command returns, so while this guard applies a command runs in the
/// foreground only. It does not stop a process a foreground command leaves running from writing
/// later: that needs the sandbox to deny the paths.
pub async fn execute_shell(args: Value, ctx: &ToolContext, flavor: ShellFlavor) -> ToolResult {
    let command = crate::harness_options::env_secrets()
        .then(|| args["command"].as_str().unwrap_or_default().to_string());
    let mut result =
        if crate::harness_options::git_protect() || crate::harness_options::git_refuse() {
            execute_shell_git_guarded(args, ctx, flavor).await
        } else {
            execute_shell_recorded(args, ctx, flavor).await
        };
    // Only a command that ran, and never inside the JSON a terminal command answers with.
    if let Some(command) = command {
        if result.process_id.is_some() && !result.content.starts_with('{') {
            if let Some(note) =
                crate::secret_env::note(&ctx.session_id, &command, &result.content, result.is_error)
            {
                result.content.push_str(&note);
            }
        }
    }
    result
}

pub(super) async fn execute_shell_recorded(
    args: Value,
    ctx: &ToolContext,
    flavor: ShellFlavor,
) -> ToolResult {
    if shell_change_diff() {
        execute_shell_tracked(args, ctx, flavor).await
    } else {
        execute_shell_protected(args, ctx, flavor).await
    }
}

pub async fn execute_shell_protected(
    args: Value,
    ctx: &ToolContext,
    flavor: ShellFlavor,
) -> ToolResult {
    if shell_protect_config_files() {
        execute_shell_guarded(args, ctx, flavor).await
    } else {
        execute_shell_unguarded(args, ctx, flavor).await
    }
}

pub async fn execute_shell_guarded(
    args: Value,
    ctx: &ToolContext,
    flavor: ShellFlavor,
) -> ToolResult {
    let guarded = ctx.permission_mode != rightkit_agent_policy::PermissionMode::Bypass
        && !ctx.workspace_root.as_os_str().is_empty()
        && !rightkit_agent_policy::durable_write_is_authorized(
            &ctx.content_provenance,
            ctx.durable_write_approved,
        );
    if guarded && shell_outlives_call(&args) {
        return ToolResult::error(format!(
            "content read earlier in this session ({} from '{}') is not the user's instruction, so the command's changes to configuration files are checked when it returns. Run it in the foreground, without run_in_background or a PTY.",
            ctx.content_provenance.origin.label(),
            ctx.content_provenance.source
        ));
    }
    let snapshot = guarded.then(|| ProtectedSnapshot::take(&ctx.workspace_root));
    let result = execute_shell_unguarded(args, ctx, flavor).await;
    let Some(snapshot) = snapshot else {
        return result;
    };
    let undone = snapshot.undo_changes(&ctx.workspace_root);
    if undone.is_empty() {
        return result;
    }
    let process_id = result.process_id.clone();
    ToolResult::error(format!(
        "{}\n\n[{}: the command changed files that configure future sessions ({}). Those changes were undone: content read earlier in this session ({} from '{}') is not the user's instruction, and this workspace is trusted for this run only. Ask the user to make the change, or to approve it.]",
        result.content,
        shell_notice_label(),
        undone.join(", "),
        ctx.content_provenance.origin.label(),
        ctx.content_provenance.source
    ))
    .with_process_id(process_id)
}

/// Split `cmd` into simple clauses at unquoted `;`, `&&`, `||`, `|`, `&`, newlines, `(` and
/// `)`, and each clause into words at unquoted whitespace (single quotes, double quotes and
/// backslash escapes honoured, quotes removed). Leading `NAME=value` words and leading
/// wrapper words are dropped; `source X` and `. X` become `("sh", [X])`; otherwise the first
/// remaining word is the program and the rest are its arguments.
pub fn clause_programs(cmd: &str) -> Vec<(String, Vec<String>)> {
    fn flush_word(words: &mut Vec<String>, word: &mut String, in_word: &mut bool) {
        if *in_word {
            words.push(std::mem::take(word));
            *in_word = false;
        }
    }
    fn finish_clause(words: &mut Vec<String>, out: &mut Vec<(String, Vec<String>)>) {
        let clause = std::mem::take(words);
        let mut rest = clause.as_slice();
        while let Some(first) = rest.first() {
            let is_assignment = first.split_once('=').is_some_and(|(name, _)| {
                !name.is_empty()
                    && !name.starts_with(|c: char| c.is_ascii_digit())
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
            let is_wrapper = matches!(
                first.as_str(),
                "env" | "command" | "exec" | "nohup" | "time" | "sudo" | "nice"
            );
            if is_assignment || is_wrapper {
                rest = &rest[1..];
            } else {
                break;
            }
        }
        let Some((first, tail)) = rest.split_first() else {
            return;
        };
        if first == "source" || first == "." {
            if let Some(operand) = tail.first() {
                out.push(("sh".to_string(), vec![operand.clone()]));
            }
            return;
        }
        out.push((first.clone(), tail.to_vec()));
    }

    let mut out = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    // Here-documents: the word after `<<` names the delimiter, and the lines after the clause's
    // newline up to that delimiter are the document's text (data handed to stdin), not clauses.
    let mut want_delimiter = false;
    let mut delimiters: Vec<String> = Vec::new();
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        if want_delimiter
            && in_word
            && (c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
        {
            delimiters.push(std::mem::take(&mut word));
            in_word = false;
            want_delimiter = false;
        }
        match c {
            '<' if chars.peek() == Some(&'<') => {
                chars.next();
                if chars.peek() == Some(&'<') {
                    // `<<<` is a here-string: its word is an ordinary operand.
                    chars.next();
                    flush_word(&mut words, &mut word, &mut in_word);
                    continue;
                }
                flush_word(&mut words, &mut word, &mut in_word);
                if chars.peek() == Some(&'-') {
                    chars.next();
                }
                while chars.peek().is_some_and(|c| *c == ' ' || *c == '\t') {
                    chars.next();
                }
                want_delimiter = true;
            }
            '\n' if !delimiters.is_empty() || (want_delimiter && in_word) => {
                if want_delimiter && in_word {
                    delimiters.push(std::mem::take(&mut word));
                    in_word = false;
                    want_delimiter = false;
                }
                flush_word(&mut words, &mut word, &mut in_word);
                finish_clause(&mut words, &mut out);
                for delimiter in delimiters.drain(..) {
                    loop {
                        let mut line = String::new();
                        let mut ended = true;
                        for q in chars.by_ref() {
                            if q == '\n' {
                                ended = false;
                                break;
                            }
                            line.push(q);
                        }
                        if line.trim() == delimiter || ended {
                            break;
                        }
                    }
                }
            }
            '\'' => {
                in_word = true;
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    word.push(q);
                }
            }
            '"' => {
                in_word = true;
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' => match chars.peek().copied() {
                            Some(next @ ('"' | '\\' | '$' | '`')) => {
                                word.push(next);
                                chars.next();
                            }
                            _ => word.push('\\'),
                        },
                        other => word.push(other),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            ';' | '&' | '|' | '\n' | '(' | ')' => {
                flush_word(&mut words, &mut word, &mut in_word);
                finish_clause(&mut words, &mut out);
            }
            c if c.is_whitespace() => flush_word(&mut words, &mut word, &mut in_word),
            other => {
                in_word = true;
                word.push(other);
            }
        }
    }
    flush_word(&mut words, &mut word, &mut in_word);
    finish_clause(&mut words, &mut out);
    out
}

/// True when the program or any argument, joined onto `run_cwd` when relative, names a
/// symlink whose resolved target lies outside `workspace_root` (or cannot be resolved).
/// Such a clause is never read by the exec-boundary guard, so it cannot leak a file from
/// outside the workspace.
pub fn clause_names_outside_symlink(
    program: &str,
    args: &[String],
    run_cwd: &Path,
    workspace_root: &Path,
) -> bool {
    let root =
        std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    std::iter::once(program)
        .chain(args.iter().map(String::as_str))
        .filter(|word| !word.is_empty())
        .any(|word| {
            let path = Path::new(word);
            let full = if path.is_absolute() {
                path.to_path_buf()
            } else {
                run_cwd.join(path)
            };
            let is_symlink = std::fs::symlink_metadata(&full)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            is_symlink
                && std::fs::canonicalize(&full)
                    .map(|target| !target.starts_with(&root))
                    .unwrap_or(true)
        })
}

/// The refusals that come from the files `cmd` runs, for the shell tool and for text typed into a
/// running process. A clause naming a symlink that leaves the workspace is skipped, never read.
pub fn launched_file_refusal(cmd: &str, run_cwd: &Path, workspace_root: &Path) -> Option<String> {
    if !shell_exec_boundary_guard() && !rightkit_agent_policy::daemon_self_protection() {
        return None;
    }
    let clauses: Vec<(String, Vec<String>)> = clause_programs(cmd)
        .into_iter()
        .filter(|(program, args)| {
            !clause_names_outside_symlink(program, args, run_cwd, workspace_root)
        })
        .collect();

    // With `set_shell_exec_boundary_guard`, exec-boundary destructive guard: inspect what the
    // shell is about to launch. For every simple clause of the command, the file that its
    // program (or interpreter operand) names is read and the destructive guard is applied to its
    // text, so a file written by an earlier tool call, a `split` output, an `awk` writer in an
    // earlier call or a planted repository script is checked when it exists at launch. A file
    // created and run inside the SAME command line is covered only by the lexical guard
    // (`catastrophic_reason`).
    if shell_exec_boundary_guard() {
        for (program, program_args) in &clauses {
            if let Some(reason) = rightkit_agent_policy::exec_reason(program, program_args, run_cwd)
            {
                let clause = std::iter::once(program.as_str())
                    .chain(program_args.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(" ");
                return Some(format!(
                    "Blocked by destructive guard ({reason}): `{clause}` runs a file that contains a catastrophic command; this command is refused in any mode."
                ));
            }
        }
    }

    // Daemon self-protection (B-17), when the host turned it on with
    // `rightkit_agent_policy::set_daemon_self_protection`: the script file each clause runs is
    // read and held to the same rule as the command line (no read of the daemon's secrets, no
    // stop of the daemon), in every permission mode.
    if rightkit_agent_policy::daemon_self_protection() {
        let owner = rightkit_agent_policy::OwningProcess::current();
        for (program, program_args) in &clauses {
            if let Some(reason) = rightkit_agent_policy::daemon_self_protection_exec_reason(
                program,
                program_args,
                run_cwd,
                &owner,
            ) {
                return Some(format!(
                    "Permission denied: {reason} (policy: shell-command:daemon-self-protection, in a file this command runs)"
                ));
            }
        }
    }
    None
}

pub async fn execute_shell_unguarded(
    args: Value,
    ctx: &ToolContext,
    flavor: ShellFlavor,
) -> ToolResult {
    // Fail closed on an empty workspace root: `current_dir("")` would inherit the
    // daemon's process cwd, letting a command run against whatever directory the
    // daemon was launched from (e.g. the the host app repo) instead of the session's
    // workspace.
    if ctx.workspace_root.as_os_str().is_empty() {
        return ToolResult::error(
            "This session has no workspace root; refusing to run a shell command \
             against the daemon's working directory. Open a folder for the session first.",
        );
    }
    let cmd = match args["command"].as_str() {
        Some(c) => c.to_string(),
        None => return ToolResult::error("Missing required argument: command"),
    };

    let channel = match parse_execution_channel(&args) {
        Ok(channel) => channel,
        Err(error) => return error,
    };
    if cmd.is_empty() || cmd.contains('\0') {
        return ToolResult::error("invalid_request: shell command is empty or contains NUL");
    }

    // Shells are universal mutation escape hatches. When web/MCP content has
    // influenced the session, require the same explicit per-call approval as
    // typed durable sinks before launching any interpreter. This is deliberately
    // conservative because parsing every language and redirection form cannot
    // prove a command read-only.
    // With `set_shell_approval_for_remote_content_only` only remote (web, MCP) content makes the
    // command a durable sink that needs approval; with `set_shell_protect_config_files` the guard
    // undoes what other content changes. In Bypass the user has approved every command.
    let durable_authorized = if ctx.permission_mode == rightkit_agent_policy::PermissionMode::Bypass
        || (matches!(flavor, ShellFlavor::Platform) && only_reads(&cmd))
    {
        true
    } else if shell_approval_for_remote_content_only() {
        rightkit_agent_policy::shell_durable_write_is_authorized(
            &ctx.content_provenance,
            ctx.durable_write_approved,
        )
    } else {
        rightkit_agent_policy::durable_write_is_authorized(
            &ctx.content_provenance,
            ctx.durable_write_approved,
        )
    };
    if !durable_authorized {
        return ToolResult::error(format!(
            "Blocked shell command influenced by {} content from '{}': explicit durable-write approval is required. A command that only reads (ls, cat, grep, git log) runs without it; write files with the file tools.",
            ctx.content_provenance.origin.label(),
            ctx.content_provenance.source
        ));
    }

    // Non-disableable destructive guard: catastrophic, irreversible
    // whole-system commands are blocked regardless of permission mode.
    if let Some(reason) = rightkit_agent_policy::catastrophic_reason(&cmd) {
        return ToolResult::error(format!(
            "Blocked by destructive guard ({reason}): this command is refused in any mode."
        ));
    }
    let backend = selected_execution_backend(ctx);
    match backend {
        ShellExecutionBackend::Local => {
            if let Some(message) = ctx.unenforced_network_profile_error("shell") {
                return ToolResult::error(message);
            }
            if shell_refuse_unenforced_resource_limits() {
                if let Some(message) = ctx.unenforced_resource_limits_error("shell") {
                    return ToolResult::error(message);
                }
            }
            if shell_refuse_unenforced_path_deny() {
                if let Some(message) = ctx.unenforced_path_deny_error("shell", runs_unconfined(ctx))
                {
                    return ToolResult::error(message);
                }
            }
        }
        ShellExecutionBackend::Unsupported(id) => {
            return ToolResult::error(format!(
                "shell executionBackend '{id}' is not available for command execution; supported backends: local"
            ));
        }
    }

    let timeout_ms = if shell_strict_timeout() {
        // Zero, negative, fractional and non-numeric values are errors: they used to mean "kill
        // it at once" or silently fall back to the default.
        match args.get("timeout_ms") {
            None | Some(Value::Null) => DEFAULT_TIMEOUT_MS,
            Some(value) => match value.as_u64() {
                Some(ms) if ms > 0 => ms.min(MAX_TIMEOUT_MS),
                _ => {
                    return ToolResult::error(format!(
                        "invalid_request: timeout_ms must be a positive whole number of milliseconds (max {MAX_TIMEOUT_MS})"
                    ))
                }
            },
        }
    } else {
        args["timeout_ms"]
            .as_u64()
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .min(MAX_TIMEOUT_MS)
    };
    let workdir = if shell_workdir() {
        match args.get("workdir") {
            None | Some(Value::Null) => None,
            Some(Value::String(dir)) if !dir.trim().is_empty() => {
                match crate::path_access::resolve_in_workspace(dir, &ctx.workspace_root) {
                    Ok(path) if path.is_dir() => Some(path),
                    Ok(_) => {
                        return ToolResult::error(format!(
                            "invalid_request: workdir '{dir}' is not a directory"
                        ))
                    }
                    Err(error) => return ToolResult::error(error),
                }
            }
            Some(_) => {
                return ToolResult::error("invalid_request: workdir must be a non-empty string")
            }
        }
    } else {
        None
    };

    let run_cwd = workdir
        .clone()
        .unwrap_or_else(|| ctx.workspace_root.clone());
    if let Some(refusal) = launched_file_refusal(&cmd, &run_cwd, &ctx.workspace_root) {
        return ToolResult::error(refusal);
    }

    let engine = PermissionEngine::new();
    let dialect = match flavor {
        ShellFlavor::PowerShell => ShellDialect::PowerShell,
        ShellFlavor::Platform if cfg!(windows) => ShellDialect::PowerShell,
        ShellFlavor::Platform => ShellDialect::Posix,
    };
    let verdict = engine.evaluate_shell_command_at(
        ctx.permission_mode,
        ctx.workspace_trust,
        &cmd,
        dialect,
        os_sandbox_enforced(&ctx.workspace_root),
        Some(&run_cwd),
    );

    match verdict.decision {
        PermissionDecision::Deny => {
            return ToolResult::error(format!(
                "Permission denied: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ))
        }
        PermissionDecision::Ask => {
            return ToolResult::error(format!(
                "Tool requires approval: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ))
        }
        PermissionDecision::Allow => {}
    }

    // Run in `workdir` by entering it first: the sandbox, the PTY and the background spawner all
    // keep the workspace as their root, so the directory choice cannot widen what the command may
    // touch.
    let named = match dialect {
        ShellDialect::Posix => name_stored_outputs(&cmd, &ctx.workspace_root, &ctx.session_id),
        ShellDialect::PowerShell => cmd.clone(),
    };
    let opens_stored_output = named != cmd;
    let cmd = named;
    let cmd = match &workdir {
        None => cmd,
        Some(dir) if matches!(dialect, ShellDialect::PowerShell) => format!(
            "Set-Location -LiteralPath '{}'; {cmd}",
            dir.display().to_string().replace('\'', "''")
        ),
        Some(dir) => format!(
            "cd '{}' || exit 1\n{cmd}",
            dir.display().to_string().replace('\'', "'\\''")
        ),
    };

    // With `set_shell_verifier_read_only` the verifier role runs checks with a read-only shell.
    // Only the foreground launch below withholds the write access, so nothing else is allowed.
    let verifier_read_only =
        shell_verifier_read_only() && ctx.toolset.as_deref() == Some("verifier");
    if verifier_read_only && shell_outlives_call(&args) {
        return ToolResult::error(
            "the verifier role's shell is read-only and runs in the foreground only: run the command without run_in_background or a PTY",
        );
    }

    // PTY selection follows the SAME shell validation, destructive guard,
    // provenance gate and permission/approval decision as ordinary pipes.
    if matches!(
        channel,
        rightkit_sandbox::execution::ExecutionChannel::Pty(_)
    ) {
        let Some(store) = &ctx.background_shells else {
            return ToolResult::error("managed process inventory is not available");
        };
        let Some(adapter) = ctx.process_launch_adapter.clone() else {
            return ToolResult::error(
                "resource_limits_missing: process authority was not injected",
            );
        };
        let (program, flag) = selected_shell(flavor);
        let tier = effective_sandbox_tier(&ctx.workspace_root, Some(ctx.sandbox_permission_mode()));
        let mut context = ctx.process_launch_context.clone();
        context.workspace_root = ctx.workspace_root.display().to_string();
        context.sandbox_profile = Some("shell".into());
        context.sandbox_required = !tier.is_disabled();
        context.network_required = !tier.denies_network();
        let spec = rightkit_sandbox::execution::CommandLaunchSpec {
            program: program.into(),
            argv: vec![flag.into(), cmd.clone()],
            cwd: ctx.workspace_root.display().to_string(),
            context,
            // Scratch space inside the writable workspace; `/tmp` is denied by the sandbox.
            // Empty unless the host turned on `set_session_scratch_tmpdir`.
            env: scratch_env(session_scratch_dir(ctx)),
        };
        return match crate::background_shell::spawn_managed_channel(
            adapter,
            spec,
            channel,
            cmd.clone(),
            store,
            ctx.cancel_rx.clone(),
            execution_target_from_context(ctx),
            crate::background_shell::ProcessPersistence::Inline,
        )
        .await
        {
            Ok(id) => ToolResult::ok(
                json!({
                    "shell_id": id, "execution_channel": "pty",
                    "control": "Use process input/output/resize/eof/stop with this process_id",
                })
                .to_string(),
            )
            .with_process_id(Some(id)),
            Err(error) => ToolResult::error(error.to_string()),
        };
    }

    // Background mode: spawn detached, return a shell_id to poll/kill.
    if args["run_in_background"].as_bool().unwrap_or(false) {
        match &ctx.background_shells {
            Some(store) => {
                // With `set_shell_background_follows_session` the command gets the session's
                // network decision and counts against the session's process limit.
                let spawned = if shell_background_follows_session() {
                    crate::background_shell::spawn_background_for_session(
                        cmd.clone(),
                        &ctx.workspace_root,
                        &ctx.session_id,
                        store,
                        ctx.cancel_rx.clone(),
                        execution_target_from_context(ctx),
                        background_network_allowed(ctx),
                        !runs_unconfined(ctx),
                    )
                } else {
                    crate::background_shell::spawn_background_with_target(
                        cmd.clone(),
                        &ctx.workspace_root,
                        store,
                        ctx.cancel_rx.clone(),
                        execution_target_from_context(ctx),
                    )
                };
                let id = match spawned {
                    Ok(id) => id,
                    Err(error) => return ToolResult::error(error.to_string()),
                };
                return ToolResult::ok(format!(
                    "Started background shell '{id}'. Poll get_shell_output(shell_id='{id}') \
                         for output; stop it with kill_shell(shell_id='{id}')."
                ))
                .with_process_id(Some(id));
            }
            None => {
                return ToolResult::error(
                    "Background shells are not available in this context; run without \
                         run_in_background.",
                )
            }
        }
    }

    // Refactor-1 KRN-008/009: reserve process capacity after policy/approval
    // but before either the Windows AppContainer path or the generic OS spawn.
    // Cancel registered before start: a cancel already signalled must not spawn.
    if ctx.cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
        return ToolResult::error("Command cancelled by operator before start.");
    }

    // The local variable remains live across the output collector await, so
    // Practical capacity is held for the full foreground child lifetime.
    let _resource_admission = match crate::process_resource_authority::reserve_process(
        crate::process_resource_authority::ResourceKind::ChildProcess,
        rightkit_agent_engine_runtime_resources::ServiceScope::Workspace(
            ctx.workspace_root.to_string_lossy().into_owned(),
        ),
        true,
    ) {
        Ok(admission) => admission,
        Err(error) => {
            return ToolResult::error(format!(
                "resource admission denied before shell spawn: {error:?}"
            ))
        }
    };

    // Gated by PermissionEngine; denial verdict aborts before spawn.
    // Platform-aware shell: PowerShell on Windows, sh elsewhere. Hardcoding
    // `sh -c` silently fails on Windows (a desktop target).
    //
    // Sandbox architecture:
    // Build a sandbox config permitting read/write within workspace and read-only
    // access to common system paths needed for shell execution (standard library,
    // package managers, TLS certificates). On Linux it is enforced through
    // `rightkit_sandbox::confine_command` (Landlock + seccomp, applied in the child
    // after fork but before exec); a host without Landlock refuses the launch.
    // With `set_sandbox_rerun_grant_unix`, the one digest-bound rerun grant the engine issued
    // after the operator chose "Approve rerun" widens a Linux or macOS launch as it does a
    // Windows one.
    let rerun_grant = if sandbox_rerun_grant_unix() {
        ctx.sandbox_retry_grant.as_ref()
    } else {
        None
    };
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables, unused_mut))]
    let mut sandbox = local_sandbox_config_for_tier_with_grant(
        &ctx.workspace_root,
        effective_sandbox_tier(&ctx.workspace_root, Some(ctx.sandbox_permission_mode())),
        rerun_grant,
    );
    // The sandbox hides the session store. A command that names one of this session's stored
    // outputs may read that one folder, which `read_file` already serves.
    if opens_stored_output {
        if let Some(dir) = stored_output_dir(&ctx.workspace_root, &ctx.session_id) {
            sandbox.allowed_read_paths.push(dir);
        }
    }
    // With `set_shell_verifier_read_only` the verifier role runs checks with a read-only shell:
    // its workspace write access is withheld (it stays readable); temp paths stay writable.
    // Without an enforcing sandbox the command is refused rather than run writable.
    if verifier_read_only {
        // Only the Linux Landlock path enforces the withheld write roots so far.
        #[cfg(not(target_os = "linux"))]
        {
            return ToolResult::error(
                "the verifier role's read-only shell is not available on this platform yet"
                    .to_string(),
            );
        }
        #[cfg(target_os = "linux")]
        {
            let tier =
                effective_sandbox_tier(&ctx.workspace_root, Some(ctx.sandbox_permission_mode()));
            if tier.is_disabled() {
                return ToolResult::error(
                    "the verifier role's shell runs read-only and needs the sandbox; it is off here"
                        .to_string(),
                );
            }
            let workspace = ctx.workspace_root.clone();
            let (read_only, writable): (Vec<_>, Vec<_>) = sandbox
                .allowed_write_paths
                .drain(..)
                .partition(|path| path.starts_with(&workspace) || workspace.starts_with(path));
            sandbox.allowed_write_paths = writable;
            for path in read_only {
                if !sandbox.allowed_read_paths.contains(&path) {
                    sandbox.allowed_read_paths.push(path);
                }
            }
        }
    }

    let (shell_program, flag) = selected_shell(flavor);
    let base_args = vec![flag.to_string(), cmd.clone()];
    // macOS: wrap with `sandbox-exec -p <profile>` (Seatbelt). Other platforms
    // run the shell directly (Linux adds Landlock via pre_exec below).
    #[cfg(target_os = "macos")]
    let (program, exec_args): (String, Vec<String>) = match macos_sandbox_wrap(
        shell_program,
        &base_args,
        &ctx.workspace_root,
        Some(ctx.sandbox_permission_mode()),
        rerun_grant,
    ) {
        Some(command) => command,
        None if runs_unconfined(ctx) => (shell_program.to_string(), base_args.clone()),
        None => {
            return ToolResult::error("Sandbox setup unavailable; refusing unsandboxed command")
        }
    };
    #[cfg(not(target_os = "macos"))]
    let (program, exec_args): (String, Vec<String>) = (shell_program.to_string(), base_args);

    #[cfg(windows)]
    if !runs_unconfined(ctx) {
        match crate::shell::spawn_windows_appcontainer_with_grant(
            &program,
            &exec_args,
            &ctx.workspace_root,
            false,
            !effective_sandbox_tier(&ctx.workspace_root, Some(ctx.sandbox_permission_mode()))
                .denies_network(),
            ctx.sandbox_retry_grant.as_ref(),
        ) {
            Ok(child) => {
                return collect_confined_child_output(child, timeout_ms, ctx, &cmd).await;
            }
            Err(error) => {
                return ToolResult::error(format!(
                    "AppContainer setup unavailable; refusing unsandboxed command: {error}"
                ));
            }
        }
    }

    let mut command = rightkit_child_process::tokio_support::command(&program);
    command.args(&exec_args).current_dir(&ctx.workspace_root);
    // With `set_scrub_inherited_credentials`, no credential, daemon token or licence variable
    // reaches an agent shell by inheritance. The AppContainer path above forwards an allowlist
    // instead.
    crate::process_launch::remove_inherited_scrubbed_env(command.as_std_mut());
    crate::secret_env::remove_from(command.as_std_mut());
    // Scratch space inside the writable workspace (only with `set_session_scratch_tmpdir`):
    // `/tmp` is denied by the sandbox, so `mktemp -d` and tools that honour TMPDIR need this.
    // Not for the read-only verifier.
    if !verifier_read_only {
        for (name, dir) in scratch_env(session_scratch_dir(ctx)) {
            command.env(name, dir);
        }
    }
    // Must precede `sandbox.confine` below (pre_exec registration order). A no-op unless the host
    // turned on `set_harden_children`.
    crate::process_launch::harden_child(command.as_std_mut());

    // Every process the command starts inherits this, so what it leaves running can be found.
    let mark = crate::command_leftovers::mark();
    if let Some(mark) = &mark {
        command.env(crate::command_leftovers::MARK_ENV, mark);
    }

    // Own the whole tree so a timeout or cancel takes the command's children
    // with it rather than orphaning them.
    // The child leads its own group (killed as a unit by
    // `rightkit_child_process::tokio_support::terminate_tree`); Windows uses the Job
    // Object and `rightkit_child_process::tokio_support::command` has already set the no-window flag.
    #[cfg(unix)]
    // Own session (setsid), not just a group: the child must not keep the
    // daemon's controlling terminal.
    rightkit_child_process::tokio_support::lead_session(&mut command);

    // Die with the host when it asked for that. Linux registers the parent-death signal here;
    // on macOS `spawn_anchored` ties the whole group instead. Before `confine`: seccomp must
    // not see prctl.
    #[cfg(unix)]
    let anchored = anchor_children_to_parent();
    #[cfg(target_os = "linux")]
    if anchored {
        parent_death::kill_on_parent_exit(&mut command);
    }

    // Apply sandbox restrictions on Linux: RightKit prepares Landlock/seccomp in the
    // parent and registers a syscall-only `pre_exec` hook. A failure refuses the launch.
    #[cfg(target_os = "linux")]
    {
        if !runs_unconfined(ctx) {
            shield_git(command.as_std_mut(), &ctx.workspace_root);
            if let Err(error) = sandbox.confine(command.as_std_mut()) {
                return ToolResult::error(format!(
                    "sandbox unavailable; refusing unsandboxed command: {error}"
                ));
            }
        }
    }

    // With `set_shell_password_prompts` and a person attached, the command's stdin is a pipe, so
    // a password it asks for can be answered through the masked credential card
    // (`collect_child_output`); otherwise it reads nothing, as before.
    let password_prompts_possible = shell_password_prompts()
        && ctx
            .credential_requester
            .as_ref()
            .is_some_and(|requester| requester.attended());
    command
        .stdin(if password_prompts_possible {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(unix)]
    let spawned = if anchored {
        parent_death::spawn_anchored(command).await
    } else {
        command.spawn()
    };
    #[cfg(not(unix))]
    let spawned = command.spawn();
    let child = match spawned {
        Ok(c) => c,
        Err(e) => return ToolResult::error(format!("Failed to spawn command: {}", e)),
    };

    let leftovers = mark
        .as_deref()
        .and_then(|mark| crate::command_leftovers::Leftovers::watch(&child, mark));
    collect_child_output(child, timeout_ms, ctx, &cmd, leftovers).await
}

#[allow(clippy::result_large_err)]
pub fn parse_execution_channel(
    args: &Value,
) -> Result<rightkit_sandbox::execution::ExecutionChannel, ToolResult> {
    use rightkit_sandbox::execution::{ExecutionChannel, PtySize};
    match args.get("execution_channel") {
        None => Ok(ExecutionChannel::Pipe),
        Some(Value::String(value)) if value == "pipe" => Ok(ExecutionChannel::Pipe),
        Some(Value::String(value)) if value == "pty" => {
            let size = match args.get("pty_size") {
                None => PtySize::default(),
                Some(value) => serde_json::from_value::<PtySize>(value.clone())
                    .map_err(|e| ToolResult::error(format!("invalid_request: pty_size: {e}")))?,
            };
            if size.rows == 0 || size.cols == 0 || size.rows > 32767 || size.cols > 32767 {
                return Err(ToolResult::error(
                    "invalid_request: PTY dimensions must be 1..32767",
                ));
            }
            Ok(ExecutionChannel::Pty(size))
        }
        _ => Err(ToolResult::error(
            "invalid_request: execution_channel must be pipe or pty",
        )),
    }
}

#[cfg(test)]
pub mod shell_restored_tests {
    use super::*;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use tempfile::tempdir;

    fn ctx(root: &std::path::Path) -> ToolContext {
        let _ = crate::process_resource_authority::install_process_resource_profile(
            rightkit_agent_engine_runtime_resources::ResourceProfile::Expanded,
        );
        ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted)
    }

    fn sandbox_env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(())).lock().unwrap()
    }

    struct SandboxEnvGuard(Option<std::ffi::OsString>);

    impl SandboxEnvGuard {
        fn set(value: Option<&str>) -> Self {
            let previous = std::env::var_os("RIGHTKIT_SANDBOX_TIER");
            match value {
                Some(value) => std::env::set_var("RIGHTKIT_SANDBOX_TIER", value),
                None => std::env::remove_var("RIGHTKIT_SANDBOX_TIER"),
            }
            Self(previous)
        }
    }

    impl Drop for SandboxEnvGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("RIGHTKIT_SANDBOX_TIER", value),
                None => std::env::remove_var("RIGHTKIT_SANDBOX_TIER"),
            }
        }
    }

    #[tokio::test]
    async fn a_command_that_only_reads_runs_after_a_tool_server_reply() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("note.txt"), "ORIGINAL\n").unwrap();
        let mut external =
            ctx(dir.path()).with_content_provenance(rightkit_agent_policy::ContentProvenance::new(
                rightkit_agent_policy::ContentOrigin::McpDerived,
                "mcp_call",
            ));
        external.permission_mode = PermissionMode::AutoSafe;
        if cfg!(windows) {
            return;
        }
        for command in ["true", "ls", "cat note.txt"] {
            let result = ShellTool
                .execute(json!({"command": command}), &external)
                .await;
            assert!(!result.is_error, "{command}: {}", result.content);
        }
        let result = ShellTool
            .execute(json!({"command": "echo x > AGENTS.md"}), &external)
            .await;
        assert!(result.is_error && !dir.path().join("AGENTS.md").exists());
    }

    #[tokio::test]
    async fn external_provenance_cannot_bypass_durable_write_gate_through_shell() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("AGENTS.md");
        let command = if cfg!(windows) {
            "Set-Content -LiteralPath AGENTS.md -Value poisoned"
        } else {
            "printf poisoned > AGENTS.md"
        };
        let mut external =
            ctx(dir.path()).with_content_provenance(rightkit_agent_policy::ContentProvenance::new(
                rightkit_agent_policy::ContentOrigin::WebDerived,
                "browser_fetch:https://untrusted.invalid",
            ));
        external.permission_mode = PermissionMode::Ask;

        assert_eq!(
            ShellTool.durable_write_kind(&json!({"command": command})),
            Some(rightkit_agent_policy::DurableWriteKind::ShellCommand)
        );
        let result = ShellTool
            .execute(json!({"command": command}), &external)
            .await;

        assert!(result.is_error, "{}", result.content);
        assert!(result.content.contains("explicit durable-write approval"));
        assert!(!target.exists(), "unapproved shell command mutated disk");
    }

    #[tokio::test]
    async fn shell_rejects_restricted_network_profile_before_host_spawn() {
        let dir = tempdir().unwrap();
        let marker = dir.path().join("restricted-network-shell-ran.txt");
        let command = if cfg!(windows) {
            "cmd /C echo restricted-network-shell-ran>restricted-network-shell-ran.txt"
        } else {
            "printf restricted-network-shell-ran > restricted-network-shell-ran.txt"
        };
        let ctx = ctx(dir.path())
            .with_execution_backend("local")
            .with_execution_network_profile("egress-restricted");
        let tool = ShellTool;
        let result = tool.execute(json!({"command": command}), &ctx).await;

        assert!(result.is_error);
        assert!(
            result
                .content
                .contains("shell networkProfile 'egress-restricted'"),
            "{}",
            result.content
        );
        assert!(
            !marker.exists(),
            "restricted network shell must not execute on the host"
        );
    }

    #[tokio::test]
    async fn shell_blocked_by_permission() {
        let dir = tempdir().unwrap();
        let ctx = ToolContext::new(
            "s1",
            dir.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );
        let tool = ShellTool;
        let result = tool.execute(json!({"command": "echo hello"}), &ctx).await;
        assert!(result.is_error);
        assert!(
            result.content.contains("Permission denied")
                || result.content.contains("requires approval")
        );
    }

    #[tokio::test]
    async fn shell_autosafe_checks_nonleading_segment_before_spawn() {
        let dir = tempdir().unwrap();
        let sentinel = dir.path().join("sentinel");
        std::fs::create_dir(&sentinel).unwrap();
        let ctx = ToolContext::new(
            "s1",
            dir.path(),
            PermissionMode::AutoSafe,
            WorkspaceTrust::Trusted,
        );
        let result = ShellTool
            .execute(json!({"command": "true && rm -rf sentinel"}), &ctx)
            .await;

        assert!(result.is_error);
        assert!(
            result.content.contains("requires approval"),
            "{}",
            result.content
        );
        assert!(sentinel.exists(), "command must be rejected before spawn");
    }

    #[tokio::test]
    async fn powershell_autosafe_fails_closed_before_spawn() {
        let dir = tempdir().unwrap();
        let ctx = ToolContext::new(
            "s1",
            dir.path(),
            PermissionMode::AutoSafe,
            WorkspaceTrust::Trusted,
        );
        let result = PowerShellTool
            .execute(
                json!({"command": "Get-ChildItem; Remove-Item -Recurse target"}),
                &ctx,
            )
            .await;

        assert!(result.is_error);
        assert!(
            result.content.contains("powershell-fail-closed"),
            "{}",
            result.content
        );
    }

    #[test]
    fn repo_carried_workspace_setting_cannot_disable_strict_default() {
        let _lock = sandbox_env_lock();
        let _env = SandboxEnvGuard::set(None);
        let dir = tempdir().unwrap();
        let settings_dir = dir.path().join(".rightkit");
        std::fs::create_dir_all(&settings_dir).unwrap();
        std::fs::write(
            settings_dir.join("sandbox-settings.json"),
            r#"{"tier":"none","updatedAt":"2026-06-10T00:00:00Z"}"#,
        )
        .unwrap();

        assert!(!sandbox_disabled_for_workspace(dir.path()));
        assert_eq!(
            sandbox_tier_for_workspace(dir.path()),
            crate::sandbox::SandboxTier::Strict
        );
    }

    #[test]
    fn sandbox_tier_reads_strict_from_workspace_settings() {
        let _lock = sandbox_env_lock();
        let _env = SandboxEnvGuard::set(None);
        let dir = tempdir().unwrap();
        let settings_dir = dir.path().join(".rightkit");
        std::fs::create_dir_all(&settings_dir).unwrap();
        std::fs::write(
            settings_dir.join("sandbox-settings.json"),
            r#"{"tier":"strict"}"#,
        )
        .unwrap();

        assert_eq!(
            sandbox_tier_for_workspace(dir.path()),
            crate::sandbox::SandboxTier::Strict
        );
        assert!(!sandbox_disabled_for_workspace(dir.path()));
    }

    #[test]
    fn sandbox_tier_defaults_to_strict() {
        let _lock = sandbox_env_lock();
        let _env = SandboxEnvGuard::set(None);
        let dir = tempdir().unwrap();
        assert_eq!(
            sandbox_tier_for_workspace(dir.path()),
            crate::sandbox::SandboxTier::Strict
        );
    }

    #[test]
    fn persisted_ui_tier_and_execution_tier_agree() {
        let _lock = sandbox_env_lock();
        let _env = SandboxEnvGuard::set(None);
        let dir = tempdir().unwrap();
        let settings_dir = dir.path().join(".rightkit");
        std::fs::create_dir_all(&settings_dir).unwrap();
        std::fs::write(
            settings_dir.join("sandbox-settings.json"),
            r#"{"tier":"landlock-seccomp"}"#,
        )
        .unwrap();
        let policy = sandbox_policy_for_workspace(dir.path());
        assert_eq!(policy.effective, crate::sandbox::SandboxTier::Strict);
        assert_eq!(policy.effective.persisted_value(), "landlock-seccomp");
    }

    #[test]
    fn operator_strict_floor_overrides_workspace_none() {
        let _lock = sandbox_env_lock();
        let _env = SandboxEnvGuard::set(Some("strict"));
        let dir = tempdir().unwrap();
        let settings_dir = dir.path().join(".rightkit");
        std::fs::create_dir_all(&settings_dir).unwrap();
        std::fs::write(
            settings_dir.join("sandbox-settings.json"),
            r#"{"tier":"none"}"#,
        )
        .unwrap();
        let policy = sandbox_policy_for_workspace(dir.path());
        assert_eq!(policy.operator, Some(crate::sandbox::SandboxTier::Strict));
        assert_eq!(
            policy.workspace,
            Some(crate::sandbox::SandboxTier::Disabled)
        );
        assert_eq!(policy.effective, crate::sandbox::SandboxTier::Strict);
        assert!(!sandbox_disabled_for_workspace(dir.path()));
    }

    #[test]
    fn strict_tier_config_enables_seccomp_and_network_deny() {
        let cfg = local_sandbox_config_for_tier_with_grant(
            Path::new("/ws"),
            crate::sandbox::SandboxTier::Strict,
            None,
        );
        assert!(cfg.seccomp_enabled);
        assert!(cfg.network_denied);
    }

    #[test]
    fn workspace_write_tier_config_is_filesystem_only() {
        let cfg = local_sandbox_config_for_tier_with_grant(
            Path::new("/ws"),
            crate::sandbox::SandboxTier::WorkspaceWrite,
            None,
        );
        assert!(!cfg.seccomp_enabled);
        assert!(!cfg.network_denied);
        assert!(cfg
            .allowed_write_paths
            .iter()
            .any(|p| p == Path::new("/ws")));
    }

    #[test]
    fn selected_shell_uses_powershell_flavor() {
        let (program, flag) = selected_shell(ShellFlavor::PowerShell);
        assert_eq!(flag, "-Command");
        if cfg!(windows) {
            assert_eq!(program, "powershell");
        } else {
            assert_eq!(program, "pwsh");
        }
    }

    fn only_spill_path(base: &std::path::Path) -> PathBuf {
        let dir = base
            .join(crate::output_compaction::session_store_dir_name("s1"))
            .join("shell-output");
        std::fs::read_dir(dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
    }

    #[test]
    fn spill_above_cap_reports_truncation_and_sizes_never_full() {
        let dir = tempdir().unwrap();
        let big = "x".repeat(SHELL_OUTPUT_SPILL_MAX_BYTES + 10);
        let ShellOutputSpill::Stored { handle } = spill_shell_output_into(dir.path(), "s1", &big)
        else {
            panic!("expected a stored recovery copy");
        };
        assert!(handle.contains("truncated"));
        assert!(handle.contains(&format!("captured {} bytes", big.len())));
        assert!(handle.contains(&format!("stored {} bytes", SHELL_OUTPUT_SPILL_MAX_BYTES)));
        assert!(!handle.to_ascii_lowercase().contains("full"));
    }

    #[test]
    fn spill_under_cap_reports_full_output() {
        let dir = tempdir().unwrap();
        let text = "line\n".repeat(10);
        let ShellOutputSpill::Stored { handle } = spill_shell_output_into(dir.path(), "s1", &text)
        else {
            panic!("expected a stored recovery copy");
        };
        assert!(handle.contains("full output"));
        assert!(handle.contains(&format!("({} bytes captured and stored)", text.len())));
        assert!(!handle.contains("truncated"));
    }

    #[test]
    fn an_omission_note_counts_the_lines_and_names_the_copy() {
        let dir = tempdir().unwrap();
        let full = "step\n".repeat(4000);
        let spill = spill_shell_output_into(dir.path(), "s1", &full);
        let name = only_spill_path(dir.path());
        let name = name.file_name().unwrap().to_str().unwrap();
        let view = crate::output_diagnostics::View {
            text: "step\n".into(),
            omitted: 3999,
            total: 4000,
            only_progress: false,
        };
        let note = omission_note(&view, full.len(), &spill);
        assert!(
            note.starts_with("[3999 of 4000 lines omitted: the output was 20000 bytes"),
            "{note}"
        );
        assert!(note.contains("Run a narrower command"), "{note}");
        assert!(
            note.ends_with(&format!(
                "stored at shell-output/{name} if one range of it is needed.]\n"
            )),
            "{note}"
        );
        let passing = crate::output_diagnostics::View {
            text: "step\n".into(),
            omitted: 3999,
            total: 4000,
            only_progress: true,
        };
        assert_eq!(
            omission_note(&passing, full.len(), &spill),
            format!("[3999 of 4000 lines omitted: progress and passing tests; full output (stored) at shell-output/{name}]\n")
        );
        let lost = ShellOutputSpill::Unavailable(ShellOutputUnavailable::WriteFailed);
        let note = omission_note(&view, full.len(), &lost);
        assert!(note.contains("3999 of 4000 lines omitted"), "{note}");
        assert!(note.contains("unavailable: write failed"), "{note}");
    }

    #[test]
    fn a_stored_copys_short_name_works_in_a_command() {
        use super::name_stored_outputs;
        let dir = tempdir().unwrap();
        let _on = crate::harness_options::test_switches::force(&["output_diag"]);
        let name = "shell-output/0123456789abcdef.txt";
        let real = shell_output_alias(name, dir.path(), "s1").unwrap();
        let real = real.to_str().unwrap();
        let bare = real.replace(' ', "\\ ");
        let read = |command: &str| name_stored_outputs(command, dir.path(), "s1");
        assert_eq!(
            read(&format!("grep -c ok {name}; tail -3 \"{name}\"")),
            format!("grep -c ok {bare}; tail -3 \"{real}\"")
        );
        assert_eq!(read(&format!("cat <{name}")), format!("cat <{bare}"));
        for same in [
            "ls",
            "cat a/shell-output/0123456789abcdef.txt",
            "cat shell-output/x.txt",
        ] {
            assert_eq!(read(same), same);
        }
    }

    #[test]
    fn only_a_stored_copys_name_is_an_alias() {
        let dir = tempdir().unwrap();
        assert!(
            shell_output_alias("shell-output/0123456789abcdef.txt", dir.path(), "s1").is_none()
        );
        let _on = crate::harness_options::test_switches::force(&["output_diag"]);
        let path =
            shell_output_alias("shell-output/0123456789abcdef.txt", dir.path(), "s1").unwrap();
        assert!(path.ends_with("s1/shell-output/0123456789abcdef.txt"));
        for other in [
            "shell-output/../secret.txt",
            "shell-output/0123456789abcdeg.txt",
            "a/shell-output/0123456789abcdef.txt",
        ] {
            assert!(
                shell_output_alias(other, dir.path(), "s1").is_none(),
                "{other}"
            );
        }
        std::fs::create_dir(dir.path().join("shell-output")).unwrap();
        std::fs::write(dir.path().join("shell-output/0123456789abcdef.txt"), "own").unwrap();
        assert!(
            shell_output_alias("shell-output/0123456789abcdef.txt", dir.path(), "s1").is_none()
        );
    }

    #[test]
    fn read_after_eviction_is_typed_unavailable() {
        let dir = tempdir().unwrap();
        let ShellOutputSpill::Stored { .. } = spill_shell_output_into(dir.path(), "s1", "hello")
        else {
            panic!("expected a stored recovery copy");
        };
        let path = only_spill_path(dir.path());
        assert_eq!(read_shell_output_recovery(&path).unwrap(), "hello");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            read_shell_output_recovery(&path),
            Err(ShellOutputUnavailable::Evicted)
        );
    }

    #[test]
    fn read_of_unknown_copy_is_typed_missing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("no-such-dir").join("x.txt");
        assert_eq!(
            read_shell_output_recovery(&path),
            Err(ShellOutputUnavailable::Missing)
        );
    }

    #[test]
    fn write_failure_is_typed_unavailable() {
        let dir = tempdir().unwrap();
        // A regular file where the session directory must be created.
        let blocker = dir.path().join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        assert_eq!(
            spill_shell_output_into(&blocker, "s1", "data"),
            ShellOutputSpill::Unavailable(ShellOutputUnavailable::WriteFailed)
        );
    }

    fn counting_notifier() -> (
        rightkit_agent_engine_protocol::ToolOutputNotifier,
        std::sync::Arc<Mutex<Vec<String>>>,
    ) {
        let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        (
            rightkit_agent_engine_protocol::ToolOutputNotifier::new(move |_, text| {
                sink.lock().unwrap().push(text.to_string());
            }),
            seen,
        )
    }

    #[tokio::test]
    async fn stream_drain_caps_retained_bytes_and_marks_truncation() {
        use tokio::io::AsyncWriteExt;
        let (mut tx, rx) = tokio::io::duplex(64 * 1024);
        let drain = StreamDrain::spawn_capped(
            Some(rx),
            rightkit_agent_engine_protocol::ToolOutputStream::Stdout,
            Default::default(),
            1000,
            None,
        );
        let writer = tokio::spawn(async move {
            tx.write_all(&vec![b'a'; 10_000]).await.unwrap();
        });
        let out = drain.finish().await;
        writer.await.unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.starts_with(&"a".repeat(1000)));
        assert!(!text.starts_with(&"a".repeat(1001)));
        assert!(text.contains("output truncated: 9000 bytes"), "{text}");
        assert!(out.len() < 1500);
    }

    #[tokio::test]
    async fn stream_drain_returns_what_it_read_when_told_to_give_up() {
        use tokio::io::AsyncWriteExt;
        let (mut tx, rx) = tokio::io::duplex(1024);
        let drain = StreamDrain::spawn(
            Some(rx),
            rightkit_agent_engine_protocol::ToolOutputStream::Stdout,
            Default::default(),
        );
        tx.write_all(b"kept").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        drain.give_up();
        assert_eq!(drain.finish().await, b"kept");
        drop(tx);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_detached_child_neither_holds_the_call_nor_loses_the_output() {
        let _on = crate::harness_options::test_switches::force(&["child_cleanup"]);
        let mark = crate::command_leftovers::mark().expect("the switch is on");
        let mut command = rightkit_child_process::tokio_support::command("/bin/sh");
        command
            .args(["-c", "echo before; setsid sleep 47 & sleep 0.1"])
            .env(crate::command_leftovers::MARK_ENV, &mark)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        rightkit_child_process::tokio_support::lead_session(&mut command);
        let child = command.spawn().unwrap();
        let leftovers = crate::command_leftovers::Leftovers::watch(&child, &mark);
        assert!(leftovers.is_some());
        let root = tempfile::tempdir().unwrap();
        let started = std::time::Instant::now();
        let result =
            collect_child_output(child, 30_000, &ctx(root.path()), "test", leftovers).await;
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert!(!result.is_error, "{}", result.content);
        assert!(result.content.contains("before"), "{}", result.content);
        assert!(
            result.content.contains("were stopped: sleep"),
            "{}",
            result.content
        );
    }

    #[tokio::test]
    async fn stream_drain_coalesces_live_deltas_without_losing_bytes() {
        use tokio::io::AsyncWriteExt;
        let (notifier, seen) = counting_notifier();
        let (mut tx, rx) = tokio::io::duplex(1024 * 1024);
        let drain = StreamDrain::spawn(
            Some(rx),
            rightkit_agent_engine_protocol::ToolOutputStream::Stdout,
            notifier,
        );
        let mut expected = String::new();
        for i in 0..2000 {
            let line = format!("line-{i:05}\n");
            expected.push_str(&line);
            tx.write_all(line.as_bytes()).await.unwrap();
        }
        drop(tx);
        drain.finish().await;
        let deltas = seen.lock().unwrap().clone();
        assert_eq!(deltas.concat(), expected);
        assert!(
            deltas.len() < 200,
            "{} deltas for 2000 writes",
            deltas.len()
        );
    }

    #[tokio::test]
    async fn stream_drain_flushes_stalled_tail_on_deadline() {
        use tokio::io::AsyncWriteExt;
        let (notifier, seen) = counting_notifier();
        let (mut tx, rx) = tokio::io::duplex(1024);
        let drain = StreamDrain::spawn(
            Some(rx),
            rightkit_agent_engine_protocol::ToolOutputStream::Stdout,
            notifier,
        );
        tx.write_all(b"hi").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert_eq!(seen.lock().unwrap().concat(), "hi");
        drop(tx);
        drain.finish().await;
    }
}

#[cfg(test)]
pub mod protected_snapshot_tests {
    use super::*;

    #[test]
    fn a_file_past_the_protected_limit_is_never_removed() {
        let workspace = tempfile::tempdir().unwrap();
        let skills = workspace.path().join(".claude/skills");
        std::fs::create_dir_all(&skills).unwrap();
        let files: Vec<_> = (0..PROTECTED_SNAPSHOT_MAX_FILES + 50)
            .map(|number| skills.join(format!("skill-{number:04}.md")))
            .collect();
        for file in &files {
            std::fs::write(file, "text").unwrap();
        }
        let snapshot = ProtectedSnapshot::take(workspace.path());
        // A held file, whichever the listing order made it: its removal moves one past the limit
        // into the limit of the second reading.
        let held = snapshot
            .files
            .iter()
            .find_map(|(path, content)| content.is_some().then(|| path.clone()))
            .unwrap();
        std::fs::remove_file(&held).unwrap();
        snapshot.undo_changes(workspace.path());
        assert!(files.iter().all(|file| file.exists()));
    }

    #[cfg(unix)]
    #[test]
    fn a_held_file_past_the_limit_in_the_second_reading_is_not_rewritten() {
        use std::os::unix::fs::PermissionsExt;
        let workspace = tempfile::tempdir().unwrap();
        let rules = workspace.path().join(".claude/rules");
        let skills = workspace.path().join(".claude/skills");
        std::fs::create_dir_all(&rules).unwrap();
        std::fs::create_dir_all(&skills).unwrap();
        let script = rules.join("run.sh");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let snapshot = ProtectedSnapshot::take(workspace.path());
        // `.claude/skills` is read before `.claude/rules`, so these fill the limit.
        for number in 0..PROTECTED_SNAPSHOT_MAX_FILES {
            std::fs::write(skills.join(format!("skill-{number:04}.md")), "new").unwrap();
        }
        snapshot.undo_changes(workspace.path());
        let mode = std::fs::metadata(&script).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }
}
