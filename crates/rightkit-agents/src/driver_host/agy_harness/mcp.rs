//! User-level MCP registration for `agy`.
//!
//! Unlike Claude Code (which accepts a per-invocation `--mcp-config`), `agy`
//! only reads MCP servers from its own user-level config (`agy mcp
//! add|list|remove`). Exposing the host app gateway therefore means writing
//! shared user state, so the registration is:
//!
//! - **uniquely named** (the host's server name, [`host_names::mcp_server_name`]) and
//!   registered **idempotently**: a row with that name that launches the host exe is left
//!   untouched, and a row that launches another exe is removed and added again;
//! - **argument-minimal**: `agy mcp add --type stdio <name> <host app
//!   exe> -- mcp-server`. No `--workspace` is baked in — `agy` starts MCP
//!   children in its own working directory, so the stdio server projects the
//!   turn's cwd — and no `--allow-mutate`, because a user-level entry cannot
//!   vary per turn or per permission mode. Vendor-native tools cover
//!   mutations under the vendor's own permission policy; the host app
//!   server contributes its governed read-only tool surface.
//!
//! Consequence to be aware of: the registration is shared user config. An
//! `agy` invoked outside the host app will also see the host's server, and
//! the server's workspace follows whatever cwd that `agy` runs in.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use crate::driver_host::host_names;

/// The MCP server name the default host registers inside agy's user config. The registration
/// uses [`host_names::mcp_server_name`], which is this value for a host that never named itself
/// and the host slug (`coderight` for the host `CODERIGHT`) for one that did.
pub const HOST_MCP_SERVER_NAME: &str = "rightkit-agent";

const MCP_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// The (agy, host exe) pairs this process has registered, so a turn does not probe agy again.
static REGISTERED: Mutex<BTreeSet<(PathBuf, PathBuf)>> = Mutex::new(BTreeSet::new());

/// Ensure `agy`'s user-level MCP config contains a stdio server named
/// [`host_names::mcp_server_name`] launching `host_exe mcp-server`.
///
/// Idempotent: if `agy mcp list` already shows a row with that name launching
/// `host_exe`, the config is left alone; a row launching another exe is replaced. Any probe
/// failure — binary missing, timeout, nonzero exit, add rejection — is a
/// typed error; the caller decides whether MCP-less operation is acceptable.
pub fn ensure_host_mcp_registered(agy_path: &Path, host_exe: &Path) -> Result<(), String> {
    let key = (agy_path.to_path_buf(), host_exe.to_path_buf());
    if registered().contains(&key) {
        return Ok(());
    }
    register_once(agy_path, host_exe)?;
    registered().insert(key);
    Ok(())
}

fn registered() -> MutexGuard<'static, BTreeSet<(PathBuf, PathBuf)>> {
    REGISTERED.lock().unwrap_or_else(|e| e.into_inner())
}

fn register_once(agy_path: &Path, host_exe: &Path) -> Result<(), String> {
    let name = host_names::mcp_server_name();
    match host_mcp_registration(agy_path, &name, host_exe)? {
        McpRegistration::Current => return Ok(()),
        McpRegistration::Stale => {
            run_agy_mcp(
                agy_path,
                &["mcp", "remove", name.as_str()],
                &format!("agy mcp remove {name}"),
            )?;
        }
        McpRegistration::Absent => {}
    }
    let argv = super::launch::mcp_add_argv(&name, host_exe, &["mcp-server".to_string()]);
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    run_agy_mcp(agy_path, &argv, &format!("agy mcp add {name}"))
}

/// Run one `agy mcp` subcommand; a failure carries its status and stderr.
fn run_agy_mcp(agy_path: &Path, argv: &[&str], action: &str) -> Result<(), String> {
    let output = crate::discovery::run_bounded(agy_path, argv, MCP_PROBE_TIMEOUT)
        .ok_or_else(|| format!("{action} timed out or could not be launched"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{action} failed ({}): {}",
            output.status,
            stderr.trim()
        ))
    }
}

/// What `agy mcp list` says about the host's server.
#[derive(Debug, PartialEq, Eq)]
enum McpRegistration {
    /// No row carries the host's name.
    Absent,
    /// The row with the host's name launches the host exe.
    Current,
    /// The row with the host's name launches something else.
    Stale,
}

fn host_mcp_registration(
    agy_path: &Path,
    name: &str,
    host_exe: &Path,
) -> Result<McpRegistration, String> {
    let output = crate::discovery::run_bounded(agy_path, &["mcp", "list"], MCP_PROBE_TIMEOUT)
        .ok_or_else(|| "agy mcp list timed out or could not be launched".to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "agy mcp list failed ({}): {}",
            output.status,
            stderr.trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(classify_mcp_list(
        &stdout,
        name,
        &host_exe.to_string_lossy(),
    ))
}

/// Classify the `agy mcp list` table (`NAME TYPE STATUS COMMAND/URL`) for one
/// server. The name is the first token of a row; the command column is the rest.
fn classify_mcp_list(listing: &str, name: &str, host_exe: &str) -> McpRegistration {
    let row = listing
        .lines()
        .find(|line| line.split_whitespace().next() == Some(name));
    match row {
        None => McpRegistration::Absent,
        Some(line) => {
            let columns = line.trim_start().strip_prefix(name).unwrap_or_default();
            if names_exe(columns, host_exe) {
                McpRegistration::Current
            } else {
                McpRegistration::Stale
            }
        }
    }
}

/// Whether `columns` holds `exe` as a whole token, bare or quoted.
fn names_exe(columns: &str, exe: &str) -> bool {
    !exe.is_empty()
        && columns.match_indices(exe).any(|(at, _)| {
            let before = columns[..at].chars().next_back();
            let after = columns[at + exe.len()..].chars().next();
            !matches!(before, Some(c) if !is_token_edge(c))
                && !matches!(after, Some(c) if !is_token_edge(c))
        })
}

fn is_token_edge(c: char) -> bool {
    c.is_whitespace() || c == '"' || c == '\''
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_launching_another_exe_is_stale() {
        let listing = "NAME TYPE STATUS COMMAND/URL\nrightkit-agent stdio connected /old/rightkit-agent mcp-server\n";
        assert_eq!(
            classify_mcp_list(listing, "rightkit-agent", "/new/rightkit-agent"),
            McpRegistration::Stale
        );
    }

    #[test]
    fn a_row_launching_the_host_exe_is_current() {
        let listing = "rightkit-agent stdio connected /new/rightkit-agent mcp-server\n";
        assert_eq!(
            classify_mcp_list(listing, "rightkit-agent", "/new/rightkit-agent"),
            McpRegistration::Current
        );
    }

    #[test]
    fn a_longer_path_ending_in_the_host_exe_is_stale() {
        let listing = "rightkit-agent stdio connected /b/x/rightkit-agent mcp-server\n";
        assert_eq!(
            classify_mcp_list(listing, "rightkit-agent", "/x/rightkit-agent"),
            McpRegistration::Stale
        );
    }

    #[test]
    fn a_missing_name_is_absent() {
        let listing = "other stdio connected /new/rightkit-agent mcp-server\n";
        assert_eq!(
            classify_mcp_list(listing, "rightkit-agent", "/new/rightkit-agent"),
            McpRegistration::Absent
        );
    }
}
