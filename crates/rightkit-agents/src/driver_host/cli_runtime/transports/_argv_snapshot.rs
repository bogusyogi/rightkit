//! Frozen argv snapshots of the Claude and Codex launches. The adapter tests compare the
//! built argv with these.

/// The Claude argv for a first-turn launch with a fresh session id and the host app MCP
/// config. The order is that of `build_args_with`, with the host app MCP flags appended.
pub const CLAUDE_BASELINE_ARGV: &[&str] = &[
    "--print",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--session-id",
    "550e8400-e29b-41d4-a716-446655440000",
    "--tools",
    "",
    "--no-chrome",
    "--allowedTools",
    "mcp__rightkit",
    "--setting-sources",
    "",
    "--append-system-prompt",
    crate::driver_host::RUN_SCOPED_POLICY,
    "--strict-mcp-config",
    "--mcp-config",
    r#"{"mcpServers":{"host":{"args":[],"command":"/usr/local/bin/host-mcp"}}}"#,
];

/// The Codex argv for a baseline launch with `--strict-config` and no model override.
pub const CODEX_BASELINE_ARGV: &[&str] = &["app-server", "--stdio", "--strict-config"];

/// The Codex argv when a model id is supplied.
pub const CODEX_WITH_MODEL_ARGV: &[&str] = &[
    "-c",
    "model=\"o3\"",
    "app-server",
    "--stdio",
    "--strict-config",
];

/// The Claude argv when resuming an existing session.
pub const CLAUDE_RESUME_ARGV: &[&str] = &[
    "--print",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--resume",
    "existing-session",
    "--tools",
    "",
    "--no-chrome",
    "--allowedTools",
    "mcp__rightkit",
    "--setting-sources",
    "",
    "--append-system-prompt",
    crate::driver_host::RUN_SCOPED_POLICY,
    "--strict-mcp-config",
    "--mcp-config",
    r#"{"mcpServers":{"host":{"args":[],"command":"/usr/local/bin/host-mcp"}}}"#,
];
