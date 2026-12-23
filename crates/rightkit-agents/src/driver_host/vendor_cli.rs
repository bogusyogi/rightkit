//! Detection and capability projection for subscription vendor CLIs that run
//! turns outside the host app's own provider stack: Claude Code (`claude`) and
//! the Antigravity CLI (`agy`).
//!
//! the host app never borrows these vendors' OAuth tokens — it runs the vendor's
//! own installed CLI as the agent and the CLI authenticates itself. This
//! module is the shared read-only probe every presentation surface (`/model`,
//! `/providers`, turn dispatch) uses to answer "is the binary installed, where,
//! which version, and what models does it offer" without duplicating PATH or
//! platform-specific install-location knowledge.
//!
//! Every spawned probe is a bounded, non-interactive `--version`/`models`-style
//! call run through `crate::discovery::run_bounded` (short timeout, capped output,
//! whole-tree kill, no console window on Windows), so probing a missing or wedged CLI can
//! never hang a picker or flash a console on the operator's desktop.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// The two subscription vendor CLIs the host app can dispatch turns onto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VendorCli {
    ClaudeCode,
    Antigravity,
}

impl VendorCli {
    /// The provider id used on routes (`claude-code/<model>`,
    /// `antigravity/<model>`). This is deliberately *not* the existing driver
    /// kind (`claude`): the route namespace describes which CLI runs the turn,
    /// while the driver kind describes a daemon-side protocol binding.
    pub fn provider_id(self) -> &'static str {
        match self {
            VendorCli::ClaudeCode => "claude-code",
            VendorCli::Antigravity => "antigravity",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            VendorCli::ClaudeCode => "Claude Code",
            VendorCli::Antigravity => "Antigravity",
        }
    }

    /// The executable name searched on `PATH`.
    pub fn binary_name(self) -> &'static str {
        match self {
            VendorCli::ClaudeCode => "claude",
            VendorCli::Antigravity => "agy",
        }
    }

    /// One-line remediation shown when the binary is not installed.
    pub fn install_hint(self) -> &'static str {
        match self {
            VendorCli::ClaudeCode => "install with `npm install -g @anthropic-ai/claude-code`",
            VendorCli::Antigravity => {
                "install the Antigravity CLI (agy) from https://antigravity.google"
            }
        }
    }

    /// How the operator signs the vendor CLI in. the host app never drives the
    /// vendor's own login flow — it reports the exact command to run.
    pub fn login_hint(self) -> &'static str {
        match self {
            VendorCli::ClaudeCode => "run `claude` in your terminal, then `/login`",
            VendorCli::Antigravity => "run `agy` in your terminal and sign in",
        }
    }

    /// Map a route provider id back to its vendor CLI. Returns `None` for
    /// every non-vendor provider id so callers can branch on `Some(..)` alone.
    pub fn from_provider_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "claude-code" => Some(VendorCli::ClaudeCode),
            "antigravity" => Some(VendorCli::Antigravity),
            _ => None,
        }
    }
}

/// What a detection probe learned about one vendor CLI.
///
/// `signed_in` is `None` when the vendor exposes no cheap non-interactive
/// status probe — absence of information is never reported as "signed out".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorCliStatus {
    pub installed: bool,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    /// `None` = unknown (no cheap non-interactive status command exists).
    pub signed_in: Option<bool>,
}

#[derive(Clone)]
struct VendorSnapshot {
    status: VendorCliStatus,
    models: Vec<(String, String)>,
}

/// The snapshot of `kind`, probed once per distinct value of the host's disable variable
/// ([`crate::driver_host::host_names::disable_vendor_clis_env_name`]), which the probe reads. A
/// host that names itself after an earlier call therefore gets a snapshot taken under its own
/// variable (the earlier one stays leaked and unused); repeated calls reuse the snapshot.
fn snapshot(kind: VendorCli) -> &'static VendorSnapshot {
    static SNAPSHOTS: Mutex<Vec<(VendorCli, String, &'static VendorSnapshot)>> =
        Mutex::new(Vec::new());
    let variable = crate::driver_host::host_names::disable_vendor_clis_env_name();
    let mut snapshots = SNAPSHOTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // `&(_, _, known)` copies the `&'static` snapshot out of the entry.
    if let Some(&(_, _, known)) = snapshots
        .iter()
        .find(|(known_kind, known_variable, _)| *known_kind == kind && *known_variable == variable)
    {
        return known;
    }
    let taken: &'static VendorSnapshot = Box::leak(Box::new(probe(kind)));
    snapshots.push((kind, variable, taken));
    taken
}

/// One official status/catalog snapshot per process, shared by every picker
/// and CLI projection. Restarting the host app observes vendor sign-in changes.
pub fn detect(kind: VendorCli) -> VendorCliStatus {
    snapshot(kind).status.clone()
}

/// Hosts that must never execute real vendor CLIs (isolated e2e harnesses)
/// set this; the vendor is then reported as not installed. This is the default host's variable;
/// the probe reads [`crate::driver_host::host_names::disable_vendor_clis_env_name`],
/// which is `<PREFIX>_DISABLE_VENDOR_CLIS` for a host that named itself
/// (`CODERIGHT_DISABLE_VENDOR_CLIS` for the host `CODERIGHT`).
pub const DISABLE_VENDOR_CLIS_ENV: &str = "RIGHTKIT_DISABLE_VENDOR_CLIS";

/// Antigravity's own switch that stops `agy` forking its detached
/// `--bg-updater`, whose `agy --version` grandchild otherwise gets a fresh
/// visible console that `CREATE_NO_WINDOW` on our spawn cannot reach.
pub const AGY_DISABLE_AUTO_UPDATE_ENV: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

fn vendor_clis_disabled() -> bool {
    std::env::var_os(crate::driver_host::host_names::disable_vendor_clis_env_name())
        .is_some_and(|value| !value.is_empty() && value != "0")
}

fn probe(kind: VendorCli) -> VendorSnapshot {
    let located = if vendor_clis_disabled() {
        None
    } else {
        locate_binary(kind)
    };
    let Some(path) = located else {
        return VendorSnapshot {
            status: VendorCliStatus {
                installed: false,
                path: None,
                version: None,
                signed_in: None,
            },
            models: Vec::new(),
        };
    };
    let version = crate::discovery::run_bounded(&path, &["--version"], Duration::from_secs(5))
        .and_then(|output| {
            if output.status.success() {
                String::from_utf8(output.stdout)
                    .ok()
                    .and_then(|text| text.lines().next().map(str::trim).map(str::to_string))
                    .filter(|line| !line.is_empty())
            } else {
                None
            }
        });
    let (signed_in, models) = match kind {
        VendorCli::ClaudeCode => (
            claude_signed_in(&path),
            vec![
                ("opus".to_string(), "Opus".to_string()),
                ("sonnet".to_string(), "Sonnet".to_string()),
                ("haiku".to_string(), "Haiku".to_string()),
            ],
        ),
        VendorCli::Antigravity => {
            match crate::discovery::run_bounded(&path, &["models"], Duration::from_secs(10)) {
                Some(output) => {
                    agy_model_status(output.status.success(), &output.stdout, &output.stderr)
                }
                None => (None, Vec::new()),
            }
        }
    };
    VendorSnapshot {
        status: VendorCliStatus {
            installed: true,
            path: Some(path),
            version,
            signed_in,
        },
        models,
    }
}

/// `(id, display)` model rows for the route picker's level 2.
///
/// Claude Code exposes no non-interactive model-list command (`claude --help`
/// has none), so its list is the CLI's own aliases — `opus`, `sonnet`,
/// `haiku` — which `--model` accepts directly. Antigravity prints a live
/// `<id>\t<display>` table via `agy models`. An uninstalled binary always
/// produces an empty list rather than a fabricated catalogue.
pub fn list_models(kind: VendorCli) -> Vec<(String, String)> {
    snapshot(kind).models.clone()
}

fn agy_model_status(
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
) -> (Option<bool>, Vec<(String, String)>) {
    if success {
        return (
            Some(true),
            parse_agy_models(&String::from_utf8_lossy(stdout)),
        );
    }
    let auth_error = [stdout, stderr].iter().any(|bytes| {
        let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
        [
            "unauthenticated",
            "unauthorized",
            "not signed in",
            "not logged in",
            "authentication required",
            "authentication failed",
            "please log in",
            "please sign in",
            "login required",
            "sign-in required",
            "invalid_grant",
        ]
        .iter()
        .any(|needle| text.contains(needle))
    });
    (auth_error.then_some(false), Vec::new())
}

/// Parse `agy models` output: `<id>\t<display name>` rows, skipping the
/// `Fetching available models...` status line, blanks, and any header rows
/// that are not tab-separated.
pub fn parse_agy_models(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim_end();
            let (id, display) = line.split_once('\t')?;
            let id = id.trim();
            let display = display.trim();
            if id.is_empty() || display.is_empty() {
                return None;
            }
            Some((id.to_string(), display.to_string()))
        })
        .collect()
}

/// Locate the vendor binary: `PATH` first, then the vendor's documented
/// install location (Antigravity installs to `%LOCALAPPDATA%\agy\bin\agy.exe`
/// outside `PATH` on some setups).
fn locate_binary(kind: VendorCli) -> Option<PathBuf> {
    if let Some(path) = find_on_path(kind.binary_name()) {
        return Some(path);
    }
    match kind {
        VendorCli::Antigravity => std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|root| root.join("agy").join("bin").join("agy.exe"))
            .filter(|path| path.is_file()),
        VendorCli::ClaudeCode => None,
    }
}

/// First match for `name` on `PATH`, honouring the executable extensions the
/// platform actually launches (`PATHEXT` on Windows).
fn find_on_path(name: &str) -> Option<PathBuf> {
    crate::driver_host::binary_lookup::find_on_path(name)
}

/// `claude auth status` prints `{"loggedIn": bool, ...}` without prompting: the one cheap
/// sign-in probe a vendor CLI currently offers. The parse is RightKit's.
fn claude_signed_in(path: &std::path::Path) -> Option<bool> {
    let output = crate::discovery::run_bounded(path, &["auth", "status"], Duration::from_secs(10))?;
    crate::discovery::claude_auth_status(&output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_models_distinguishes_signed_in_auth_failure_and_network_failure() {
        let (signed_in, models) = agy_model_status(true, b"gemini\tGemini\n", b"");
        assert_eq!(signed_in, Some(true));
        assert_eq!(models.len(), 1);
        assert_eq!(
            agy_model_status(false, b"", b"Unauthenticated: please sign in").0,
            Some(false)
        );
        assert_eq!(
            agy_model_status(false, b"", b"connection timed out").0,
            None
        );
    }

    #[test]
    fn provider_id_roundtrips_through_from_provider_id() {
        for kind in [VendorCli::ClaudeCode, VendorCli::Antigravity] {
            assert_eq!(VendorCli::from_provider_id(kind.provider_id()), Some(kind));
        }
        assert_eq!(VendorCli::from_provider_id("openai"), None);
        assert_eq!(VendorCli::from_provider_id("claude"), None);
        assert_eq!(VendorCli::from_provider_id(""), None);
        assert_eq!(
            VendorCli::from_provider_id(" CLAUDE-CODE "),
            Some(VendorCli::ClaudeCode)
        );
    }

    #[test]
    fn parse_agy_models_reads_tab_separated_rows() {
        let output = "Fetching available models...\n\
                      gemini-3.8-flash-high\tGemini 3.8 Flash (High)\n\
                      claude-sonnet-4-6\tClaude Sonnet 4.6 (Thinking)\n\
                      \n\
                      gpt-oss-120b-medium\tGPT-OSS 120B (Medium)\n";
        let models = parse_agy_models(output);
        assert_eq!(
            models,
            vec![
                (
                    "gemini-3.8-flash-high".to_string(),
                    "Gemini 3.8 Flash (High)".to_string()
                ),
                (
                    "claude-sonnet-4-6".to_string(),
                    "Claude Sonnet 4.6 (Thinking)".to_string()
                ),
                (
                    "gpt-oss-120b-medium".to_string(),
                    "GPT-OSS 120B (Medium)".to_string()
                ),
            ]
        );
    }

    #[test]
    fn parse_agy_models_skips_headers_blanks_and_malformed_rows() {
        assert_eq!(parse_agy_models(""), Vec::<(String, String)>::new());
        let output = "Fetching available models...\n\
                      ID\t\n\
                      \tNo Id\n\
                      no-tab-here\n\
                      only\tone\n";
        assert_eq!(
            parse_agy_models(output),
            vec![("only".to_string(), "one".to_string())]
        );
    }
}
