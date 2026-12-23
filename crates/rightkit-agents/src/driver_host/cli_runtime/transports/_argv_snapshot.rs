//! Byte-equivalent argv snapshots of the current Claude and Codex launches.
//!
//! PR 6 of the architecture plan (`docs/architecture/CLI-RUNTIME-SCOPE.md`).
//!
//! This module freezes the pre-refactor argv lists emitted by
//! [`crate::driver_host::ClaudeLaunchOptions::launch_spec`] and
//! [`crate::driver_host::CodexLaunchOptions::launch_spec`] so the new transport
//! layer can be tested for byte-equivalence. The transports in
//! [`super::claude_stream_json`] and [`super::codex_app_server`]
//! both delegate their argv construction to those legacy entry
//! points — if the snapshots ever drift from the legacy argv, the
//! matching transport test fails and the refactor is forced to
//! explain why.
//!
//! The snapshots cover the canonical launch shape used by the
//! installed smoke tests (one session, no model override, baseline
//! `--strict-mcp-config`/`--strict-config` flags). The model and
//! resume-snapshot variants live alongside the legacy tests and are
//! not duplicated here; the byte-equivalence tests in the transport
//! modules cover both the baseline and the variant shapes by
//! calling the transport with multiple inputs and asserting equality
//! against the live legacy output.

/// The argv the Claude stream-JSON transport must produce for a
/// first-turn launch with a fresh session id and the canonical
/// host app MCP config. Captured verbatim from the legacy
/// `claude.rs` test that asserts the current behavior.
///
/// Order follows RightKit's published Claude argv builder (`build_args_with`), which the host app
/// now adopts; the host app MCP flags are appended after it. Values are unchanged.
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
    "--append-system-prompt",
    crate::driver_host::RUN_SCOPED_POLICY,
    "--strict-mcp-config",
    "--mcp-config",
    r#"{"mcpServers":{"host":{"args":[],"command":"/usr/local/bin/host-mcp"}}}"#,
];

/// The argv the Codex app-server transport must produce for a
/// baseline launch with `--strict-config` and no model override.
/// Captured verbatim from the legacy `codex.rs` test that asserts
/// the current behavior.
pub const CODEX_BASELINE_ARGV: &[&str] = &["app-server", "--stdio", "--strict-config"];

/// The argv the Codex app-server transport must produce when a
/// caller-selected model id is supplied. Captured verbatim from the
/// legacy `codex.rs` test.
pub const CODEX_WITH_MODEL_ARGV: &[&str] = &[
    "-c",
    "model=\"o3\"",
    "app-server",
    "--stdio",
    "--strict-config",
];

/// The argv the Claude stream-JSON transport must produce when
/// resuming an existing session instead of starting a new one.
/// Captured verbatim from the legacy `claude.rs` test.
///
/// Argv order as produced by the RightKit-backed builder (see `CLAUDE_BASELINE_ARGV`).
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
    "--append-system-prompt",
    crate::driver_host::RUN_SCOPED_POLICY,
    "--strict-mcp-config",
    "--mcp-config",
    r#"{"mcpServers":{"host":{"args":[],"command":"/usr/local/bin/host-mcp"}}}"#,
];
