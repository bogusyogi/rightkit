#[allow(unused_imports)]
use super::*;

#[derive(Debug)]
pub(crate) struct Target {
    pub(crate) path: PathBuf,
    pub(crate) line_index: usize,
    pub(crate) character: usize,
}

pub(crate) fn target_from_args(args: &Value, ctx: &ToolContext) -> Result<Target, String> {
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

pub(crate) fn path_arg(args: &Value, ctx: &ToolContext) -> Result<PathBuf, String> {
    let path = args["path"]
        .as_str()
        .ok_or_else(|| "Missing required argument: path".to_string())?;
    crate::read_file::resolve_in_workspace(path, &ctx.workspace_root)
}

pub(crate) fn server_config_for_path(path: &Path, ctx: &ToolContext) -> Option<LspServerConfig> {
    server_config(path, &ctx.workspace_root, approval_store().as_deref())
}

/// The language server for `path`: the workspace's `lsp.json` entry if the user approved it, else the
/// known server for the language on `PATH` if the user allowed those in this workspace (such a server
/// runs project code: rust-analyzer builds `build.rs`). Never anything a tool call says: this tool is
/// read-only to the permission engine, so a program named in its arguments would run unasked.
pub(crate) fn server_config(
    path: &Path,
    workspace_root: &Path,
    approvals: Option<&Path>,
) -> Option<LspServerConfig> {
    let approvals = Approvals::load(workspace_root, approvals);
    let config = load_lsp_workspace_config(workspace_root).ok()?;
    let (server_path, server_args) = match configured_server_for_path(path, config, &approvals) {
        Some(server) => (
            resolve_server_executable(Path::new(&server.server_path), workspace_root)?,
            server.server_args,
        ),
        None if approvals.discovered_allowed() => {
            (discover_server(path)?, default_server_args(path))
        }
        None => return None,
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
pub(crate) fn approval_store() -> Option<PathBuf> {
    let home = rightkit_agent_config::os_home_dir()?;
    Some(rightkit_mcp::agent_mcp::default_trust_store_path(Some(
        &home,
    )))
}

/// The name under which the user's permission for servers found on `PATH` is recorded.
pub(crate) const DISCOVERED: &str = "lsp";

/// What the user approved for one workspace.
pub(crate) struct Approvals {
    pub(crate) workspace: String,
    pub(crate) store: TrustStore,
}

impl Approvals {
    pub(crate) fn load(workspace_root: &Path, store: Option<&Path>) -> Self {
        Self {
            workspace: approval_workspace(workspace_root),
            store: store
                .map(rightkit_mcp::agent_mcp::load_trust_store)
                .unwrap_or_default(),
        }
    }

    /// Reads no path the entry names: an unapproved network path must not be contacted either.
    pub(crate) fn covers(&self, server: &LspWorkspaceServer) -> bool {
        self.holds(&approval_name(server), &approval_command(server))
    }

    pub(crate) fn discovered_allowed(&self) -> bool {
        self.holds(DISCOVERED, &discovered_command())
    }

    pub(crate) fn holds(&self, name: &str, command: &StdioConfig) -> bool {
        self.store
            .decide(&self.workspace, name, &stdio_server_spec(command))
            == TrustDecision::Approved
    }
}

pub(crate) fn approval_workspace(workspace_root: &Path) -> String {
    rightkit_fs::canonicalize_plain(workspace_root)
        .unwrap_or_else(|_| workspace_root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub(crate) fn approval_name(server: &LspWorkspaceServer) -> String {
    format!("lsp:{}:{}", server.language, server.extensions.join(","))
}

/// The approval holds for exactly this path and these arguments (and, by its name, these extensions);
/// a changed entry asks again. It does not cover the content of the files they name.
pub(crate) fn approval_command(server: &LspWorkspaceServer) -> StdioConfig {
    StdioConfig {
        command: server.server_path.clone(),
        args: server.server_args.clone(),
        env: Default::default(),
        options: Default::default(),
    }
}

pub(crate) fn discovered_command() -> StdioConfig {
    StdioConfig {
        command: "language servers found on PATH".into(),
        args: Vec::new(),
        env: Default::default(),
        options: Default::default(),
    }
}

/// Save what the user set in the LSP settings. Call it only for the user, never for a tool call. An
/// `lsp.json` that is there and cannot be read is an error, not overwritten.
pub fn save_lsp_settings(workspace_root: &Path, change: &LspSettingsChange) -> Result<(), String> {
    let store = approval_store().ok_or("no home directory to keep the approval in")?;
    save_in(&store, workspace_root, change)
}

pub(crate) fn save_in(store: &Path, workspace_root: &Path, change: &LspSettingsChange) -> Result<(), String> {
    let mut approvals = TrustStore::try_load(store)
        .map_err(|error| format!("trust store {} is unreadable: {error}", store.display()))?;
    load_lsp_workspace_config(workspace_root)?;
    if let Some(servers) = &change.servers {
        let config = LspWorkspaceConfig {
            servers: servers.clone(),
        };
        write_lsp_workspace_config(workspace_root, &config)?;
    }
    if change.approved.is_empty() && change.allow_discovered.is_none() {
        return Ok(());
    }
    let workspace = approval_workspace(workspace_root);
    for server in &change.approved {
        let command = stdio_server_spec(&approval_command(server));
        approvals.approve(&workspace, &approval_name(server), &command);
    }
    let discovered = stdio_server_spec(&discovered_command());
    match change.allow_discovered {
        Some(true) => approvals.approve(&workspace, DISCOVERED, &discovered),
        Some(false) => approvals.deny(&workspace, DISCOVERED, &discovered),
        None => {}
    }
    if let Some(parent) = store.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    approvals
        .save(store)
        .map_err(|error| format!("could not save the trust store: {error}"))
}

pub(crate) const NOT_ALLOWED: &str = "not-allowed";
pub(crate) const APPROVAL_NEEDED: &str = "approval-needed";

pub(crate) fn render_status(workspace_root: &Path) -> String {
    let status = lsp_status(workspace_root);
    let mut lines = vec![
        format!("workspace: {}", status.workspace_root),
        format!("config: {}", status.config_path),
    ];
    if let Some(error) = status.config_error {
        lines.push(format!("config not used: {error}"));
    }
    for server in status.servers {
        let path = server
            .effective_path
            .unwrap_or_else(|| "not found".to_string());
        lines.push(format!("{}: {} ({})", server.language, path, server.source));
        if server.source == NOT_ALLOWED {
            lines.push(
                "  not started until the user allows language servers for this workspace in the LSP settings"
                    .to_string(),
            );
        }
        if server.source == APPROVAL_NEEDED {
            lines.push(format!(
                "  the workspace's lsp.json names its own {} server; it is not started until the user approves it in the LSP settings",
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

/// The workspace's `lsp.json`; empty when there is none, an error when it cannot be read.
pub fn load_lsp_workspace_config(workspace_root: &Path) -> Result<LspWorkspaceConfig, String> {
    let path = lsp_config_path(workspace_root);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LspWorkspaceConfig::default())
        }
        Err(error) => return Err(format!("'{}' cannot be read: {error}", path.display())),
    };
    serde_json::from_str(&text)
        .map_err(|error| format!("'{}' is not valid: {error}", path.display()))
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
    status_with(workspace_root, approval_store().as_deref())
}

pub(crate) fn status_with(workspace_root: &Path, approvals: Option<&Path>) -> LspStatusView {
    let (config, config_error) = match load_lsp_workspace_config(workspace_root) {
        Ok(config) => (config, None),
        Err(error) => (LspWorkspaceConfig::default(), Some(error)),
    };
    let approvals = Approvals::load(workspace_root, approvals);
    let mut rows = known_lsp_servers()
        .iter()
        .map(|(language, executable, extensions)| {
            lsp_server_status(
                language,
                executable,
                extensions,
                &config,
                workspace_root,
                &approvals,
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
            &approvals,
        ));
    }

    LspStatusView {
        workspace_root: workspace_root.display().to_string(),
        config_path: lsp_config_path(workspace_root).display().to_string(),
        fallback_enabled: true,
        discovered_allowed: approvals.discovered_allowed(),
        config_error,
        servers: rows,
    }
}

pub(crate) fn lsp_server_status(
    language: &str,
    executable: &str,
    extensions: &[&str],
    config: &LspWorkspaceConfig,
    workspace_root: &Path,
    approvals: &Approvals,
) -> LspServerStatus {
    let configured = config
        .servers
        .iter()
        .find(|server| server.language == language)
        .cloned();
    let discovered = if executable.is_empty() {
        None
    } else {
        find_executable(executable).map(|p| p.display().to_string())
    };
    let approved = configured
        .as_ref()
        .filter(|server| approvals.covers(server));
    let effective = match approved {
        Some(server) => resolve_server_executable(Path::new(&server.server_path), workspace_root),
        None => discovered
            .as_ref()
            .filter(|_| approvals.discovered_allowed())
            .map(PathBuf::from),
    }
    .map(|path| path.display().to_string());
    let source = if approved.is_some() {
        "workspace-config"
    } else if configured.is_some() {
        APPROVAL_NEEDED
    } else if discovered.is_some() && !approvals.discovered_allowed() {
        NOT_ALLOWED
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
pub(crate) fn configured_server_for_path(
    path: &Path,
    config: LspWorkspaceConfig,
    approvals: &Approvals,
) -> Option<LspWorkspaceServer> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let language = language_id(path).unwrap_or("");
    config
        .servers
        .into_iter()
        .filter(|server| {
            (!language.is_empty() && server.language == language)
                || server.extensions.iter().any(|candidate| candidate == ext)
        })
        .find(|server| approvals.covers(server))
}

pub(crate) fn known_lsp_servers() -> [(&'static str, &'static str, &'static [&'static str]); 3] {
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

pub(crate) fn discover_server(path: &Path) -> Option<PathBuf> {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "rs" => find_executable("rust-analyzer"),
        "ts" | "tsx" | "js" | "jsx" => find_executable("typescript-language-server"),
        "py" => find_executable("pyright-langserver"),
        _ => None,
    }
}

pub(crate) fn default_server_args(path: &Path) -> Vec<String> {
    match language_id(path) {
        Some("python" | "typescript" | "javascript") => vec!["--stdio".to_string()],
        _ => Vec::new(),
    }
}

pub(crate) fn resolve_server_executable(path: &Path, workspace_root: &Path) -> Option<PathBuf> {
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
    find_executable(name)
}

pub(crate) fn find_executable(name: &str) -> Option<PathBuf> {
    find_executable_in(&std::env::var_os("PATH")?, name)
}

/// `name` in the folders of `path_var`. On Windows a bare name means its `.exe` or `.cmd`: npm
/// puts a shell script of the bare name beside the `.cmd`, and Windows cannot start it.
pub(crate) fn find_executable_in(path_var: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    let has_suffix = Path::new(name).extension().is_some_and(|extension| {
        ["exe", "cmd", "bat", "com"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    });
    let candidates = if cfg!(windows) && !has_suffix {
        vec![format!("{name}.exe"), format!("{name}.cmd")]
    } else {
        vec![name.to_string()]
    };
    // A relative entry would be looked up in the current folder, which can be the workspace.
    std::env::split_paths(path_var)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| candidates.iter().map(move |file| dir.join(file)))
        .find(|candidate| candidate.is_file())
}

pub(crate) fn language_id(path: &Path) -> Option<&'static str> {
    match path.extension().and_then(|e| e.to_str())? {
        "rs" => Some("rust"),
        "ts" | "tsx" => Some("typescript"),
        "js" | "jsx" => Some("javascript"),
        "py" => Some("python"),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod config_status_tests {
    use super::*;
    use tempfile::tempdir;

    /// Records the user's approval of every entry in a store of the test's own.
    fn approve(store: &Path, root: &Path, config: &LspWorkspaceConfig) {
        let change = LspSettingsChange {
            approved: config.servers.clone(),
            ..Default::default()
        };
        save_in(store, root, &change).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_bare_name_finds_the_cmd_shim_and_not_the_shell_script() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["server", "server.cmd"] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        let found = find_executable_in(dir.path().as_os_str(), "server");
        assert_eq!(found, Some(dir.path().join("server.cmd")));
    }

    #[test]
    fn workspace_lsp_config_roundtrips_and_status_prefers_the_approved_config() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let store = outside.path().join("approvals.json");
        let executable = dir.path().join("custom-rust-analyzer.exe");
        std::fs::write(&executable, "test executable identity").unwrap();
        let config = LspWorkspaceConfig {
            servers: vec![LspWorkspaceServer {
                language: "rust".to_string(),
                extensions: vec!["rs".to_string()],
                server_path: executable.display().to_string(),
                server_args: vec!["--stdio".to_string()],
            }],
        };

        write_lsp_workspace_config(dir.path(), &config).unwrap();

        let loaded = load_lsp_workspace_config(dir.path()).unwrap();
        assert_eq!(loaded, config);
        let target = dir.path().join("lib.rs");
        assert!(server_config(&target, dir.path(), Some(&store)).is_none());
        approve(&store, dir.path(), &config);
        let status = status_with(dir.path(), Some(&store));
        let rust = status
            .servers
            .iter()
            .find(|server| server.language == "rust")
            .unwrap();
        assert_eq!(
            rust.configured_path.as_deref(),
            Some(executable.to_str().unwrap())
        );
        assert_eq!(
            rust.effective_path.as_deref(),
            Some(executable.to_str().unwrap())
        );
        assert!(rust.available);
        assert_eq!(rust.source, "workspace-config");
        assert!(status.fallback_enabled);

        let resolved = server_config(&target, dir.path(), Some(&store)).unwrap();
        assert_eq!(resolved.server_path, executable.display().to_string());
    }

    #[test]
    fn an_approved_server_that_is_missing_is_not_reported_available() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let store = outside.path().join("approvals.json");
        let config = LspWorkspaceConfig {
            servers: vec![LspWorkspaceServer {
                language: "python".to_string(),
                extensions: vec!["py".to_string()],
                server_path: "rightkit-agent-deliberately-missing-pyright-server".to_string(),
                server_args: vec!["--stdio".to_string()],
            }],
        };
        write_lsp_workspace_config(dir.path(), &config).unwrap();
        approve(&store, dir.path(), &config);
        let status = status_with(dir.path(), Some(&store));
        let python = status
            .servers
            .iter()
            .find(|row| row.language == "python")
            .unwrap();
        assert_eq!(python.source, "workspace-config");
        assert!(!python.available);
        assert!(python.effective_path.is_none());
        assert!(server_config(&dir.path().join("x.py"), dir.path(), Some(&store)).is_none());
    }

    #[test]
    fn relative_configured_server_is_resolved_against_workspace() {
        let dir = tempdir().unwrap();
        std::fs::create_dir(dir.path().join("tools")).unwrap();
        let executable = dir.path().join("tools/server.exe");
        std::fs::write(&executable, "test executable identity").unwrap();
        assert_eq!(
            resolve_server_executable(Path::new("tools/server.exe"), dir.path()),
            Some(executable)
        );
        assert_eq!(default_server_args(Path::new("x.py")), vec!["--stdio"]);
        assert_eq!(default_server_args(Path::new("x.rs")), Vec::<String>::new());
    }
}
