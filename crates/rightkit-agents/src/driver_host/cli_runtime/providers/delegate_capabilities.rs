//! Honest delegate capabilities (DLG-3): each delegate lists every capability as supported,
//! unsupported or unknown, with the probe that decided it and the vendor version.
//!
//! The probe here reads the vendor's own `--help` text, which the caller captured with
//! `StdioProcessIo::capture_with_native_adapter` (bounded, sandboxed) next to its `--version`
//! call. A flag the help text lists is `Supported`; a flag it lacks, when help text was captured,
//! is `Unsupported`; with no help text every capability is `Unknown`. Nothing is assumed from a
//! vendor's name or from an older version. This module launches nothing.

use crate::driver_host::contracts::{
    CapabilitySupport, DelegateCapability, DelegateCapabilityReport, DELEGATE_CAPABILITY_NAMES,
};

/// The help-text token that shows a capability, per delegate. A capability a delegate has no
/// token for stays `Unknown`: the help text cannot show it, so no probe here decides it.
type FlagProbes = [(&'static str, &'static str)];

/// Claude Code (`claude --help`).
pub const CLAUDE_FLAG_PROBES: &FlagProbes = &[
    ("streaming_turns", "--output-format"),
    ("session_resume", "--resume"),
    ("model_selection", "--model"),
    ("extra_directories", "--add-dir"),
    ("mcp_gateway", "--mcp-config"),
    ("per_call_approvals", "--permission-prompt-tool"),
];

/// Antigravity (`agy --help`, v1.2.16 flag surface). `agy` has no per-invocation MCP config flag
/// (its gateway is registered once at user level) and no per-call approval hook, so those two
/// have no token and read `Unknown` until a probe that can show them exists.
pub const AGY_FLAG_PROBES: &FlagProbes = &[
    ("streaming_turns", "--output-format"),
    ("session_resume", "--conversation"),
    ("model_selection", "--model"),
    ("extra_directories", "--add-dir"),
];

/// Build a delegate's report from its captured `--help` text. `help` is `None` when the help call
/// failed or timed out: every capability is then `Unknown`.
pub fn capability_report_from_help(
    delegate: &str,
    vendor_version: Option<&str>,
    help: Option<&str>,
    probes: &FlagProbes,
) -> DelegateCapabilityReport {
    let Some(help) = help else {
        return DelegateCapabilityReport::all_unknown(
            delegate,
            vendor_version,
            "no probe has run: the vendor's --help output was not captured",
        );
    };
    let capabilities = DELEGATE_CAPABILITY_NAMES
        .iter()
        .map(
            |name| match probes.iter().find(|(capability, _)| capability == name) {
                Some((_, flag)) => DelegateCapability {
                    name: (*name).to_string(),
                    support: if help.contains(flag) {
                        CapabilitySupport::Supported
                    } else {
                        CapabilitySupport::Unsupported
                    },
                    probe: format!(
                        "{delegate} --help {} {flag}",
                        if help.contains(flag) {
                            "lists"
                        } else {
                            "does not list"
                        }
                    ),
                },
                None => DelegateCapability {
                    name: (*name).to_string(),
                    support: CapabilitySupport::Unknown,
                    probe: "no probe has run: --help cannot show this capability".to_string(),
                },
            },
        )
        .collect();
    DelegateCapabilityReport {
        delegate: delegate.to_string(),
        vendor_version: vendor_version.map(str::to_string),
        capabilities,
    }
}

/// Muse (`muse serve`). The driver is not written: the `muse serve` protocol is not documented
/// in this repository, so no probe exists and every capability is `Unknown` (CodeRight's driver
/// list must not offer a control for it until a probe does).
pub fn muse_capability_report(vendor_version: Option<&str>) -> DelegateCapabilityReport {
    DelegateCapabilityReport::all_unknown(
        "muse",
        vendor_version,
        "no probe has run: the muse serve driver is not written",
    )
}
