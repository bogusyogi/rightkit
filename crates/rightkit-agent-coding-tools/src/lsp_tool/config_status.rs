#[derive(Debug)]
struct Target {
    path: PathBuf,
    line_index: usize,
    character: usize,
}

fn target_from_args(args: &Value, ctx: &ToolContext) -> Result<Target, String> {
    let path = path_arg(args, ctx)?;
    let line = args["line"]
        .as_u64()
        .ok_or_else(|| "Missing required argument: line".to_string())?;
    let character = args["character"]
        .as_u64()
        .ok_or_else(|| "Missing required argument: character".to_string())?;
    Ok(Target {
        path,
        line_index: (line as usize).saturating_sub(1),
        character: character as usize,
    })
}

fn path_arg(args: &Value, ctx: &ToolContext) -> Result<PathBuf, String> {
    let path = args["path"]
        .as_str()
        .ok_or_else(|| "Missing required argument: path".to_string())?;
    crate::read_file::resolve_in_workspace(path, &ctx.workspace_root)
}

fn server_config_for_path(path: &Path, ctx: &ToolContext) -> Option<LspServerConfig> {
    server_config(path, &ctx.workspace_root, approval_store().as_deref())
}

/// The language server for `path`: the workspace's `lsp.json` entry if the user approved it, else the
/// known server for the language on `PATH`. Never anything a tool call says: this tool is read-only
/// to the permission engine, so a program named in its arguments would run without a question.
fn server_config(
    path: &Path,
    workspace_root: &Path,
    approvals: Option<&Path>,
) -> Option<LspServerConfig> {
    let (server_path, server_args) =
        match configured_server_for_path(path, workspace_root, approvals) {
            Some(server) => (
                resolve_server_executable(Path::new(&server.server_path), workspace_root)?,
                server.server_args,
            ),
            None => (discover_server(path)?, default_server_args(path)),
        };
    Some(LspServerConfig {
        language_id: language_id(path).unwrap_or("plaintext").to_string(),
        server_path: server_path.to_string_lossy().to_string(),
        server_args,
        workspace_root: file_uri(workspace_root),
    })
}

/// The user's record of approved workspace programs, shared with workspace MCP servers and kept
/// outside every workspace. `None` without a home directory: then nothing is approved.
fn approval_store() -> Option<PathBuf> {
    let home = rightkit_agent_config::os_home_dir()?;
    Some(rightkit_mcp::agent_mcp::default_trust_store_path(Some(
        &home,
    )))
}

/// Workspace, name and command under which the approval of `server` is recorded. The record holds
/// for exactly this path, these arguments and these extensions; a changed entry asks again. It does
/// not cover the content of the files they name.
fn approval_subject(
    workspace_root: &Path,
    server: &LspWorkspaceServer,
) -> (String, String, StdioConfig) {
    let root = rightkit_fs::canonicalize_plain(workspace_root)
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    (
        root.to_string_lossy().into_owned(),
        format!("lsp:{}:{}", server.language, server.extensions.join(",")),
        StdioConfig {
            command: server.server_path.clone(),
            args: server.server_args.clone(),
            env: Default::default(),
            options: Default::default(),
        },
    )
}

/// Reads no path the entry names: an unapproved network path must not be contacted either.
fn is_approved(
    workspace_root: &Path,
    server: &LspWorkspaceServer,
    approvals: Option<&Path>,
) -> bool {
    let Some(store) = approvals else {
        return false;
    };
    let (workspace, name, command) = approval_subject(workspace_root, server);
    let store = rightkit_mcp::agent_mcp::load_trust_store(store);
    rightkit_mcp::agent_mcp::decide_workspace_stdio(&store, &workspace, &name, &command)
        == TrustDecision::Approved
}

/// Save what the user set in the LSP settings, and record it as approved. The settings form is filled
/// from `lsp.json`, so an entry the workspace brought comes back with every save: one that was there
/// before, unapproved and unchanged, stays unapproved. Removed and saved, then entered again, it is
/// the user's own.
pub fn save_lsp_servers(workspace_root: &Path, config: &LspWorkspaceConfig) -> Result<(), String> {
    let store = approval_store().ok_or("no home directory to keep the approval in")?;
    save_in(&store, workspace_root, config)
}

fn save_in(store: &Path, workspace_root: &Path, config: &LspWorkspaceConfig) -> Result<(), String> {
    let foreign = load_lsp_workspace_config(workspace_root)
        .servers
        .into_iter()
        .filter(|server| !is_approved(workspace_root, server, Some(store)))
        .map(|server| command_words(&server))
        .collect::<Vec<_>>();
    let entered = config
        .servers
        .iter()
        .filter(|server| !foreign.contains(&command_words(server)))
        .cloned()
        .collect::<Vec<_>>();
    write_lsp_workspace_config(workspace_root, config)?;
    approve_in(store, workspace_root, &entered)
}

/// The program and arguments as the settings form sends them back: trimmed, empty ones left out.
fn command_words(server: &LspWorkspaceServer) -> Vec<String> {
    std::iter::once(&server.server_path)
        .chain(&server.server_args)
        .map(|word| word.trim().to_string())
        .filter(|word| !word.is_empty())
        .collect()
}

fn approve_in(
    store: &Path,
    workspace_root: &Path,
    servers: &[LspWorkspaceServer],
) -> Result<(), String> {
    for server in servers {
        let (workspace, name, command) = approval_subject(workspace_root, server);
        rightkit_mcp::agent_mcp::approve_workspace_stdio(store, &workspace, &name, &command)?;
    }
    Ok(())
}

const APPROVAL_NEEDED: &str = "approval-needed";

fn render_status(workspace_root: &Path) -> String {
    let status = lsp_status(workspace_root);
    let mut lines = vec![
        format!("workspace: {}", status.workspace_root),
        format!("config: {}", status.config_path),
    ];
    for server in status.servers {
        let path = server
            .effective_path
            .unwrap_or_else(|| "not found".to_string());
        lines.push(format!("{}: {} ({})", server.language, path, server.source));
        if server.source == APPROVAL_NEEDED {
            lines.push(format!(
                "  the workspace's lsp.json names its own {} server; it is not started until the user removes it in the LSP settings and enters it again",
                server.language
            ));
        }
    }
    lines.push(format!(
        "fallback: local symbol index {}",
        if status.fallback_enabled {
            "enabled"
        } else {
            "disabled"
        }
    ));
    lines.join("\n")
}

pub fn lsp_config_path(workspace_root: &Path) -> PathBuf {
    workspace_root
        .join(rightkit_agent_config::state_dir_name())
        .join("lsp.json")
}

pub fn load_lsp_workspace_config(workspace_root: &Path) -> LspWorkspaceConfig {
    let path = lsp_config_path(workspace_root);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return LspWorkspaceConfig::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn write_lsp_workspace_config(
    workspace_root: &Path,
    config: &LspWorkspaceConfig,
) -> Result<(), String> {
    let path = lsp_config_path(workspace_root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(config)
        .map_err(|e| format!("failed to serialize LSP config: {e}"))?;
    std::fs::write(&path, text).map_err(|e| format!("failed to write '{}': {e}", path.display()))
}

pub fn lsp_status(workspace_root: &Path) -> LspStatusView {
    let config = load_lsp_workspace_config(workspace_root);
    let approvals = approval_store();
    let mut rows = known_lsp_servers()
        .iter()
        .map(|(language, executable, extensions)| {
            lsp_server_status(
                language,
                executable,
                extensions,
                &config,
                workspace_root,
                approvals.as_deref(),
            )
        })
        .collect::<Vec<_>>();

    for configured in &config.servers {
        if rows.iter().any(|row| row.language == configured.language) {
            continue;
        }
        rows.push(lsp_server_status(
            &configured.language,
            "",
            &configured
                .extensions
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            &config,
            workspace_root,
            approvals.as_deref(),
        ));
    }

    LspStatusView {
        workspace_root: workspace_root.display().to_string(),
        config_path: lsp_config_path(workspace_root).display().to_string(),
        fallback_enabled: true,
        servers: rows,
    }
}

fn lsp_server_status(
    language: &str,
    executable: &str,
    extensions: &[&str],
    config: &LspWorkspaceConfig,
    workspace_root: &Path,
    approvals: Option<&Path>,
) -> LspServerStatus {
    let configured = config
        .servers
        .iter()
        .find(|server| server.language == language)
        .cloned();
    let discovered = if executable.is_empty() {
        None
    } else {
        find_executable(executable)
            .or_else(|| find_executable(&format!("{executable}.cmd")))
            .map(|p| p.display().to_string())
    };
    let approved = configured
        .as_ref()
        .filter(|server| is_approved(workspace_root, server, approvals));
    let effective = match approved {
        Some(server) => resolve_server_executable(Path::new(&server.server_path), workspace_root),
        None => discovered.as_ref().map(PathBuf::from),
    }
    .map(|path| path.display().to_string());
    let source = if approved.is_some() {
        "workspace-config"
    } else if configured.is_some() {
        APPROVAL_NEEDED
    } else if discovered.is_some() {
        "path"
    } else {
        "fallback"
    };
    LspServerStatus {
        language: language.to_string(),
        executable: executable.to_string(),
        extensions: configured
            .as_ref()
            .map(|server| server.extensions.clone())
            .unwrap_or_else(|| extensions.iter().map(|ext| (*ext).to_string()).collect()),
        configured_path: configured.as_ref().map(|server| server.server_path.clone()),
        discovered_path: discovered,
        effective_path: effective.clone(),
        server_args: configured
            .as_ref()
            .map(|server| server.server_args.clone())
            .unwrap_or_else(|| match language {
                "python" | "typescript" | "javascript" => vec!["--stdio".to_string()],
                _ => Vec::new(),
            }),
        source: source.to_string(),
        available: effective.is_some(),
    }
}

/// The first approved `lsp.json` entry for this file.
fn configured_server_for_path(
    path: &Path,
    workspace_root: &Path,
    approvals: Option<&Path>,
) -> Option<LspWorkspaceServer> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let language = language_id(path).unwrap_or("");
    load_lsp_workspace_config(workspace_root)
        .servers
        .into_iter()
        .filter(|server| {
            (!language.is_empty() && server.language == language)
                || server.extensions.iter().any(|candidate| candidate == ext)
        })
        .find(|server| is_approved(workspace_root, server, approvals))
}

fn known_lsp_servers() -> [(&'static str, &'static str, &'static [&'static str]); 3] {
    [
        ("rust", "rust-analyzer", &["rs"]),
        (
            "typescript",
            "typescript-language-server",
            &["ts", "tsx", "js", "jsx"],
        ),
        ("python", "pyright-langserver", &["py"]),
    ]
}

fn discover_server(path: &Path) -> Option<PathBuf> {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "rs" => find_executable("rust-analyzer"),
        "ts" | "tsx" | "js" | "jsx" => find_executable("typescript-language-server")
            .or_else(|| find_executable("typescript-language-server.cmd")),
        "py" => find_executable("pyright-langserver")
            .or_else(|| find_executable("pyright-langserver.cmd")),
        _ => None,
    }
}

fn default_server_args(path: &Path) -> Vec<String> {
    match language_id(path) {
        Some("python" | "typescript" | "javascript") => vec!["--stdio".to_string()],
        _ => Vec::new(),
    }
}

fn resolve_server_executable(path: &Path, workspace_root: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    if path.components().count() > 1 || path.is_absolute() {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            workspace_root.join(path)
        };
        return resolved.is_file().then_some(resolved);
    }
    let name = path.to_str()?;
    find_executable(name).or_else(|| find_executable(&format!("{name}.cmd")))
}

fn find_executable(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    // A relative entry would be looked up in the current folder, which can be the workspace.
    for dir in std::env::split_paths(&path_var).filter(|dir| dir.is_absolute()) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

pub(super) fn language_id(path: &Path) -> Option<&'static str> {
    match path.extension().and_then(|e| e.to_str())? {
        "rs" => Some("rust"),
        "ts" | "tsx" => Some("typescript"),
        "js" | "jsx" => Some("javascript"),
        "py" => Some("python"),
        _ => None,
    }
}
