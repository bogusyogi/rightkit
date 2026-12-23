use crate::types::{PermissionMode, WorkspaceTrust};

/// Trust/sandbox policy helpers (H6, spec §13).
///
/// This module governs **containment routing**: given a workspace's trust
/// posture, whether an autonomous run must be isolated into a worktree/
/// sandbox. It assumes tool execution in the workspace is already permitted.
///
/// It is distinct from the **first-open trust gate** in
/// [`crate::workspace_trust_gate`] (ENG-89), which answers a prior question
/// — whether any agent tool may run in this workspace at all, before an
/// explicit user trust decision has been recorded. Do not fold the two
/// together: containment decides *how* a permitted mutation is isolated;
/// the gate decides *whether* execution is permitted in the first place.
pub struct TrustPolicy;

impl TrustPolicy {
    /// Autonomous / unattended runs must be isolated.
    ///
    /// Returns `true` when the mode is [`PermissionMode::Bypass`] (the unsupervised
    /// "run everything" mode) but the workspace is not [`WorkspaceTrust::Sandboxed`]
    /// — i.e. the agent would mutate the real working tree unattended. The session
    /// routes through a git worktree when sandboxed; this surfaces the requirement
    /// (full auto-enforcement arrives with goal mode, post-S6).
    pub fn requires_isolation(mode: PermissionMode, trust: WorkspaceTrust) -> bool {
        mode == PermissionMode::Bypass && trust != WorkspaceTrust::Sandboxed
    }

    /// Rule 62: `Bypass` is refused in an `Untrusted` workspace (no trust record, or the label
    /// `untrusted`). Returns the error text, which names the trust state, when a session create
    /// or a mode change would combine the two.
    pub fn bypass_refusal(mode: PermissionMode, trust: WorkspaceTrust) -> Option<String> {
        (mode == PermissionMode::Bypass && trust == WorkspaceTrust::Untrusted).then(|| {
            "Bypass is refused in an untrusted workspace (workspace trust: untrusted); \
             trust the workspace first"
                .to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{PermissionMode, WorkspaceTrust};

    // Mirrors C# TrustPolicyTests [Theory].
    #[test]
    fn requires_isolation_only_for_unsandboxed_bypass() {
        // Bypass + Untrusted → true (would mutate real tree unattended)
        assert!(TrustPolicy::requires_isolation(
            PermissionMode::Bypass,
            WorkspaceTrust::Untrusted
        ));
        // Bypass + Trusted → true (still unsandboxed)
        assert!(TrustPolicy::requires_isolation(
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted
        ));
        // Bypass + Sandboxed → false (already isolated)
        assert!(!TrustPolicy::requires_isolation(
            PermissionMode::Bypass,
            WorkspaceTrust::Sandboxed
        ));
        // Ask + Untrusted → false (supervised, not autonomous)
        assert!(!TrustPolicy::requires_isolation(
            PermissionMode::Ask,
            WorkspaceTrust::Untrusted
        ));
        // AutoSafe + Trusted → false
        assert!(!TrustPolicy::requires_isolation(
            PermissionMode::AutoSafe,
            WorkspaceTrust::Trusted
        ));
    }
}

#[cfg(test)]
mod bypass_tests {
    use super::*;

    #[test]
    fn bypass_is_refused_only_in_an_untrusted_workspace() {
        let refusal =
            TrustPolicy::bypass_refusal(PermissionMode::Bypass, WorkspaceTrust::Untrusted)
                .expect("refused");
        assert!(refusal.contains("untrusted"), "{refusal}");
        for trust in [
            WorkspaceTrust::Trusted,
            WorkspaceTrust::Sandboxed,
            WorkspaceTrust::Locked,
        ] {
            assert!(TrustPolicy::bypass_refusal(PermissionMode::Bypass, trust).is_none());
        }
        for mode in [
            PermissionMode::Plan,
            PermissionMode::Ask,
            PermissionMode::AcceptEdits,
            PermissionMode::AutoSafe,
        ] {
            assert!(TrustPolicy::bypass_refusal(mode, WorkspaceTrust::Untrusted).is_none());
        }
    }
}
