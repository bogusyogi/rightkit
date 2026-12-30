use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
}

#[derive(Subcommand, Debug, PartialEq)]
pub enum AppCommand {
    /// Print a machine-readable app handoff payload for a session.
    Handoff {
        /// Session ID to hand off.
        session_id: String,
    },
    /// Open the desktop app on a session via the registered {app}:// link.
    Open {
        /// Session ID to open.
        session_id: String,
    },
}

#[derive(Subcommand, Debug, PartialEq)]
pub enum McpCommand {
    /// List configured MCP servers.
    List {
        /// Workspace root for workspace-scoped MCP config.
        #[arg(long)]
        workspace_root: Option<String>,
        /// Accepted for parity; list already emits JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print {APP_NAME}'s stdio MCP server status and tool counts.
    Status,
    /// Print one MCP server from the configured list.
    Get {
        /// MCP server name.
        name: String,
        /// Workspace root for workspace-scoped MCP config.
        #[arg(long)]
        workspace_root: Option<String>,
    },
    /// Add or replace an MCP server from a daemon request JSON file.
    #[command(alias = "add")]
    AddJson {
        /// JSON file matching the daemon's save-MCP-server request body.
        path: String,
    },
    /// Import the MCP servers of a `{"mcpServers": {...}}` file (the shape of a `.mcp.json`) into
    /// this config. A server without a `type` is stdio when it names a `command`, HTTP when it
    /// names a `url`. A server of the same name is replaced, as `add-json` does. A dry run
    /// without `--yes`.
    Import {
        /// The file to read.
        path: String,
        /// Config scope to write.
        #[arg(long, default_value = "user")]
        scope: String,
        /// Workspace root when --scope workspace is used. A workspace stdio server stays
        /// unapproved (not launched) until `mcp approve NAME`.
        #[arg(long)]
        workspace_root: Option<String>,
    },
    /// Remove an MCP server from user or workspace config.
    Remove {
        /// MCP server name.
        name: String,
        /// Config scope to edit.
        #[arg(long, default_value = "user")]
        scope: String,
        /// Workspace root when --scope workspace is used.
        #[arg(long)]
        workspace_root: Option<String>,
    },
    /// Probe an MCP server launch/connect path.
    Probe {
        /// MCP server name.
        name: String,
        /// Config scope to read.
        #[arg(long, default_value = "user")]
        scope: String,
        /// Workspace root when --scope workspace is used.
        #[arg(long)]
        workspace_root: Option<String>,
    },
    /// Test an MCP server connection (probe + pass/fail output).
    Test {
        /// MCP server name.
        name: String,
        /// Config scope to read.
        #[arg(long, default_value = "user")]
        scope: String,
        /// Workspace root when --scope workspace is used.
        #[arg(long)]
        workspace_root: Option<String>,
        /// Emit structured JSON instead of human-readable pass/fail.
        #[arg(long)]
        json: bool,
    },
    /// Trigger OAuth/login flow for an MCP server that requires auth.
    Login {
        /// MCP server name.
        name: String,
        /// Config scope to read.
        #[arg(long, default_value = "user")]
        scope: String,
        /// Workspace root when --scope workspace is used.
        #[arg(long)]
        workspace_root: Option<String>,
    },
    /// List the workspace stdio MCP servers waiting for your approval.
    Approvals {
        /// Workspace root whose `.mcp.json` declares the servers.
        #[arg(long)]
        workspace_root: String,
    },
    /// Approve a workspace stdio MCP server, bound to exactly its command, args and env.
    Approve {
        /// MCP server name.
        name: String,
        /// Workspace root whose `.mcp.json` declares the server.
        #[arg(long)]
        workspace_root: String,
    },
    /// List curated installable MCP servers from the built-in catalog.
    Catalog {
        /// Accepted for parity; catalog already emits JSON.
        #[arg(long)]
        json: bool,
    },
    /// Resolve a curated catalog entry and add it (config write, same as add-json).
    Install {
        /// Catalog entry name (see `{app} mcp catalog`).
        name: String,
        /// Config scope to write.
        #[arg(long, default_value = "user")]
        scope: String,
        /// Workspace root when --scope workspace is used.
        #[arg(long)]
        workspace_root: Option<String>,
    },
}

#[derive(Subcommand, Debug, PartialEq)]
pub enum PluginCommand {
    /// List installed plugins.
    List {
        /// Accepted for parity; list already emits JSON.
        #[arg(long)]
        json: bool,
    },
    /// List marketplace plugins from the local marketplace catalog.
    Marketplace,
    /// Reload plugins from disk.
    Reload,
    /// Install a plugin from a local directory, a git repository or npm.
    Install {
        /// Local plugin directory, or a git source: `git:<url>`,
        /// `github:owner/repo`, `git@host:path`, or an https/ssh URL ending
        /// in `.git`; append `#ref` for a branch or tag, or `#<sha>` (7 to 40 hex
        /// digits) to pin a commit: the repository is cloned in full, that commit
        /// checked out and verified, or nothing is installed. `npm:<spec>` packs
        /// an npm package (scripts never run).
        source_path: String,
        /// Replace an existing plugin with the same id.
        #[arg(long)]
        overwrite: bool,
    },
    /// Install a plugin from the marketplace catalog.
    InstallMarketplace {
        /// Marketplace plugin id.
        id: String,
        /// Expected plugin checksum, when pinning an install.
        #[arg(long)]
        expected_sha256: Option<String>,
        /// Replace an existing plugin with the same id.
        #[arg(long)]
        overwrite: bool,
        /// Allow file:// URLs in the marketplace catalog.
        #[arg(long)]
        allow_file_urls: bool,
    },
    /// Sync the local marketplace catalog from a checksum-pinned URL.
    MarketplaceSync {
        /// Catalog URL.
        catalog_url: String,
        /// Expected catalog checksum.
        #[arg(long)]
        expected_sha256: String,
        /// Allow unsigned marketplace entries.
        #[arg(long)]
        allow_unsigned: bool,
        /// Allow file:// catalog URLs.
        #[arg(long)]
        allow_file_urls: bool,
    },
    /// Remove an installed plugin: its folder, its enabled record, and with them its commands
    /// and tools. A dry run without `--yes`.
    Remove {
        /// Plugin id.
        id: String,
    },
    /// Enable an installed plugin.
    Enable {
        /// Plugin id.
        id: String,
    },
    /// Disable an installed plugin.
    Disable {
        /// Plugin id.
        id: String,
    },
}

#[derive(Subcommand, Debug, PartialEq)]
pub enum PermissionCommand {
    /// Set a live session permission mode.
    Mode {
        /// Session id.
        session_id: String,
        /// plan | ask | accept-edits | auto-safe | bypass.
        mode: String,
    },
    /// List live session permission rules.
    Rules {
        /// Session id.
        session_id: String,
    },
    /// Add a live session permission rule.
    RuleAdd {
        /// Session id.
        session_id: String,
        /// allow | ask | deny.
        effect: String,
        /// Tool or command pattern.
        pattern: String,
    },
    /// Remove a live session permission rule by index.
    RuleRemove {
        /// Session id.
        session_id: String,
        /// Rule index from `permission rules`.
        index: usize,
    },
}

#[derive(Subcommand, Debug, PartialEq)]
pub enum ProviderCommand {
    /// Add an OpenAI-compatible (or Anthropic-compatible) server of your own.
    Add {
        name: String,
        #[arg(long = "base-url")]
        base_url: String,
        /// A model the server serves.
        #[arg(long)]
        model: String,
        /// `openai` (the default) or `anthropic`.
        #[arg(long, value_parser = ["openai", "anthropic"])]
        protocol: Option<String>,
        /// The NAME of the environment variable that holds its key.
        #[arg(long = "key-env")]
        key_env: Option<String>,
    },
    /// Remove a server you added.
    Remove { name: String },
    /// Turn a provider on: its models are listed and used again.
    Enable { provider: String },
    /// Turn a provider off: none of its models is listed or used. Its key stays.
    Disable { provider: String },
    /// Every provider: signed in or not, where its key comes from, and whether it is on.
    List {
        /// Print one JSON object with a `providers` array.
        #[arg(long)]
        json: bool,
    },
    /// Read provider key configuration status.
    Status {
        /// Provider id: one of anthropic, openai, openrouter, opencode, opencode-go, commandcode, minimax, tinyfish, google, mistral, claude-code, antigravity.
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
    },
    /// Start supported-subscription OAuth login.
    Login {
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
    },
    /// Remove provider OAuth/API credentials owned by daemon.
    Logout {
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
    },
    /// Store an API key for a gateway provider.
    Connect {
        /// Provider id: one of anthropic, openai, openrouter, opencode, opencode-go, commandcode, minimax, tinyfish, google, mistral, claude-code, antigravity.
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
    },
    /// Write an API key to `<state root>/.env` on a host with no OS
    /// credential store (a container, a headless server). The key is read from
    /// stdin, never from an argument.
    #[command(name = "set-key")]
    SetKey {
        /// Provider id: one of anthropic, openai, openrouter, opencode, opencode-go, commandcode, minimax, tinyfish, google, mistral, claude-code, antigravity.
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
    },
    /// Test the credential currently selected by runtime resolution.
    Test {
        /// Provider id: one of anthropic, openai, openrouter, opencode, opencode-go, commandcode, minimax, tinyfish, google, mistral, claude-code, antigravity.
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
    },
    /// Replace the stored API key for a gateway provider.
    ///
    /// Rotation is a replace, not an append: the previous key is overwritten
    /// and is not recoverable afterwards. The daemon is the only store, so a
    /// failed rotation leaves the previous key in place rather than clearing
    /// it.
    Rotate {
        /// Provider id: one of anthropic, openai, openrouter, opencode, opencode-go, commandcode, minimax, tinyfish, google, mistral, claude-code, antigravity.
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
    },
    /// Remove the stored API key for a gateway provider.
    Disconnect {
        /// Provider id: one of anthropic, openai, openrouter, opencode, opencode-go, commandcode, minimax, tinyfish, google, mistral, claude-code, antigravity.
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
    },
    /// List models available through the inference catalog.
    Models {
        /// Provider id: one of anthropic, openai, openrouter, opencode, opencode-go, commandcode, minimax, tinyfish, google, mistral, claude-code, antigravity. Accepted for parity; the catalog is not
        /// currently filterable by provider key.
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
    },
    /// Toggle a model's visibility for a gateway provider.
    #[command(name = "set-visibility")]
    SetVisibility {
        /// Provider id: one of anthropic, openai, openrouter, opencode, opencode-go, commandcode, minimax, tinyfish, google, mistral, claude-code, antigravity.
        #[arg(value_parser = parse_provider_key_provider)]
        provider: String,
        /// Model slug.
        model: String,
        /// Set the model visible (pass --visible=false to hide).
        #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
        visible: bool,
    },
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum ConfigCommand {
    /// Print one setting, or all of them.
    Get { key: Option<String> },
    /// Save a setting in your config.toml, checked first.
    Set { key: String, value: String },
    /// Remove a setting from your config.toml.
    Unset { key: String },
    /// Print where your config.toml is.
    Path,
    /// Write your settings, without any key or sign-in, to a file or the screen.
    Export { file: Option<String> },
    /// Replace your settings with a file's, after checking it.
    Import { file: String },
}

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum ModelCommand {
    /// Models of the providers you have set up.
    List {
        /// One provider only.
        #[arg(long)]
        provider: Option<String>,
        /// Show the models that are turned off too.
        #[arg(long)]
        all: bool,
        /// Print one JSON object with a `models` array.
        #[arg(long)]
        json: bool,
    },
    /// Turn models on again.
    Enable {
        /// `provider/model`, one or more.
        #[arg(required = true)]
        models: Vec<String>,
    },
    /// Turn models off: not listed, not offered, not used.
    Disable {
        /// `provider/model`, one or more.
        #[arg(required = true)]
        models: Vec<String>,
    },
}

/// Every provider id the credential resolver and the `/providers` screen know
/// (`host_credentials::provider_env_names`, `provider_setup::SCREEN_PROVIDERS`).
pub(super) const PROVIDER_IDS: &[&str] = &[
    "anthropic",
    "openai",
    "openrouter",
    "opencode",
    "opencode-go",
    "commandcode",
    "minimax",
    "tinyfish",
    "google",
    "mistral",
    "claude-code",
    "antigravity",
];

/// The built-in provider ids, in the order `provider list` shows them.
pub(crate) fn cli_provider_ids() -> &'static [&'static str] {
    PROVIDER_IDS
}

pub(crate) fn parse_provider_key_provider(value: &str) -> Result<String, String> {
    if PROVIDER_IDS.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(format!(
            "unknown provider `{value}`; expected one of {}",
            PROVIDER_IDS.join(", ")
        ))
    }
}

#[derive(Subcommand, Debug, PartialEq)]
pub enum LocalModelCommand {
    /// Print local hardware readiness for model setup.
    Hardware,
    /// Print the local model catalog recommended for this machine.
    Catalog,
}

#[derive(Subcommand, Debug, PartialEq)]
pub enum HooksCommand {
    /// Print redacted hook configuration status from the running daemon.
    Status,
    /// List registered hooks (event, kind, source, id, revoked state).
    List,
    /// Dry-run matching hooks against a synthetic event. Does NOT mutate state.
    Test {
        /// Hook event to dry-run (any event `{app} hooks list` names).
        event: String,
        /// Optional tool name tested against each hook's own matcher (e.g. "shell").
        #[arg(long)]
        matcher: Option<String>,
    },
    /// Revoke a hook id (`<Event>#<n>`) for this daemon session/restore it.
    Revoke {
        /// Hook id as `{app} hooks list` prints it (e.g. `PreToolUse#0`).
        id: String,
        /// Restore a previously-revoked hook instead of revoking it.
        #[arg(long)]
        restore: bool,
    },
}

#[derive(Subcommand, Debug, PartialEq)]
pub enum ToolsetCommand {
    /// List available toolset profiles.
    List {
        /// Accepted for parity; list already emits JSON.
        #[arg(long)]
        json: bool,
    },
    /// List tool gateway readiness.
    Gateways {
        /// Accepted for parity; gateways already emits JSON.
        #[arg(long)]
        json: bool,
    },
}
