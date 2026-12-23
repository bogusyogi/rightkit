//! Structured approval request contracts ported from Codex's protocol.
//!
//! DIRECT_PORT_RUST (atom `S:I4`): ported from codex `codex-rs/protocol/src/
//! protocol.rs:963` and `approvals.rs` (`ExecApprovalRequestEvent`,
//! `ReviewDecision`, `ExecPolicyAmendment`, network/guardian approval
//! contexts, elicitation requests). San's three-way `PermissionDecision`
//! (`Permit`/`Reject`/`Prompt`) and the `PermissionGateRequest`/
//! `PermissionGateResponse` pair are the same-family the host app seam these
//! Codex types are wired through — see `docs/canon/daemon-master-canon-
//! atoms.md` for the exact donor revision and NOTICE entry. No behavioral
//! changes were made to the ported shapes beyond the module path
//! (`codex_protocol` -> `rightkit_agent_engine_protocol::approvals`).

use rightkit_approvals::Binding;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// San's three-way permission result: permit, reject, or human prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionDecision {
    Permit,
    Reject,
    Prompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionDecisionResult {
    pub decision: PermissionDecision,
    pub reason: String,
    pub tool_name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default)]
    pub reviewable: bool,
}

/// Structured pending request sent to an operator surface. `tool_call_id`
/// binds response to one concrete invocation; `input` remains untrusted data.
/// `binding` is what the operator approves: the digest of the exact final
/// payload, its destination, expiry and revision (the approvals core's rule).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGateRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub tool_call_id: String,
    pub tool_name: String,
    pub description: String,
    pub input: Value,
    /// Read as an empty binding when absent, so a record written without one (an app's own
    /// protocol copy) still reads. Left out of the JSON while empty under
    /// [`WireShape::Flat`](crate::wire::WireShape).
    #[serde(default, skip_serializing_if = "crate::wire::omit_binding")]
    pub binding: Binding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGateResponse {
    pub allow: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExecPolicyAmendment {
    pub command: Vec<String>,
}
impl ExecPolicyAmendment {
    pub fn new(command: Vec<String>) -> Self {
        Self { command }
    }
    pub fn command(&self) -> &[String] {
        &self.command
    }
}
impl From<Vec<String>> for ExecPolicyAmendment {
    fn from(command: Vec<String>) -> Self {
        Self { command }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkApprovalProtocol {
    Http,
    Https,
    Socks5Tcp,
    Socks5Udp,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkApprovalContext {
    pub host: String,
    pub protocol: NetworkApprovalProtocol,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPolicyRuleAction {
    Allow,
    Deny,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkPolicyAmendment {
    pub host: String,
    pub action: NetworkPolicyRuleAction,
}

/// Exact effect context bound to a pending approval callback.
///
/// Two hosts persist this record in two shapes and both read back here. The binding shape
/// (`binding`, written by RightKit hosts) carries the approvals core's binding; the flat shape
/// (`payload_digest` plus `effects`, `arguments_json`, `requested_at`, `reason`, `policy_source`
/// and `proposed_change`) carries the digest as one string. A host fills the fields of its own
/// shape and leaves the rest at [`Default`]; unset optional fields are not written, an empty
/// `binding` is left out under [`WireShape::Flat`](crate::wire::WireShape).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingApprovalContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub tool_name: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub network: Option<NetworkApprovalContext>,
    /// EFF-002, on the approvals core's rule: the digest of the final
    /// post-transform payload shown to the approver (mandatory), the
    /// destination the call reaches, the expiry and the revision. Session
    /// grants bind to [`PendingApprovalContext::payload_digest`]. Read as an empty binding when
    /// absent, so a record written without one (an app's own protocol copy) still reads.
    #[serde(default, skip_serializing_if = "crate::wire::omit_binding")]
    pub binding: Binding,
    /// Flat shape: digest of the final post-transform payload shown to the approver, as one
    /// string. Session grants bind to it. Optional for back-compat; read it through
    /// [`PendingApprovalContext::payload_digest`]. Not written by hosts of the binding shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_digest: Option<String>,
    /// What the call changes, whether it leaves the sandbox and whether it can be undone, as
    /// worked out when the request was raised. Absent on data stored before this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<ApprovalEffects>,
    /// The tool call's arguments as the model sent them (JSON text), so a client that reloaded can
    /// draw the same card the live event drew. Absent on data stored before this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments_json: Option<String>,
    /// When the request was raised (ISO 8601).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_at: Option<String>,
    /// Why the policy asked, in the policy's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The policy source that raised the ask (for example `mode:ask`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_source: Option<String>,
    /// Preview of what the call would change (a diff for edit tools), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_change: Option<String>,
}

/// A yes, no or not-known answer shown on an approval card.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalFactValue {
    Yes,
    No,
    #[default]
    Unknown,
}

/// One yes/no/unknown answer with a short plain reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalFact {
    #[serde(default)]
    pub value: ApprovalFactValue,
    #[serde(default)]
    pub reason: String,
}

impl ApprovalFact {
    pub fn new(value: ApprovalFactValue, reason: impl Into<String>) -> Self {
        Self {
            value,
            reason: reason.into(),
        }
    }
}

/// What a vendor CLI says about its own approval request, for the card. Display text only: it is
/// vendor data, never a grant, and `suggestions` are not installed by showing them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApprovalCardDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Why the CLI asks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The CLI's suggested "always allow" permission updates.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<Value>,
    pub default_to_no: bool,
}

/// The three facts an approval card shows: what the call changes, whether it leaves the sandbox
/// and whether it can be undone. `changes` holds the paths the call names (workspace-relative
/// when inside the workspace) and is empty when the call names none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalEffects {
    #[serde(default)]
    pub changes: Vec<String>,
    #[serde(default)]
    pub changes_summary: String,
    #[serde(default)]
    pub leaves_sandbox: ApprovalFact,
    #[serde(default)]
    pub can_be_undone: ApprovalFact,
}

/// Prefix of an effect payload digest (`sha256:<hex>`); the binding holds the hex.
pub const EFFECT_DIGEST_PREFIX: &str = "sha256:";

/// The approvals core binding for one tool call: `effect_digest` is the
/// engine's effect payload digest (`sha256:<hex>` or bare hex) of the final
/// payload, `destination` what the call reaches (the network host, else the
/// tool). No expiry of its own (the pending request lives until answered or
/// cancelled) and revision 0.
pub fn effect_binding(effect_digest: &str, destination: &str) -> Binding {
    Binding::new(
        effect_digest
            .strip_prefix(EFFECT_DIGEST_PREFIX)
            .unwrap_or(effect_digest),
        destination,
    )
}

impl PendingApprovalContext {
    /// The effect payload digest in the engine's form, `sha256:<hex>`, the
    /// key session payload grants are stored under.
    ///
    /// Taken from the binding; a record of the flat shape (empty binding) answers with its
    /// `payload_digest` field as stored.
    pub fn payload_digest(&self) -> String {
        if self.binding.args.is_empty() {
            if let Some(digest) = self.payload_digest.as_deref().filter(|d| !d.is_empty()) {
                return digest.to_string();
            }
        }
        format!("{EFFECT_DIGEST_PREFIX}{}", self.binding.args)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuardianRiskLevel {
    Low,
    Medium,
    High,
    Critical,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuardianUserAuthorization {
    Unknown,
    Low,
    Medium,
    High,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuardianAssessmentOutcome {
    Allow,
    Deny,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardianAssessmentStatus {
    InProgress,
    Approved,
    Denied,
    TimedOut,
    Aborted,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardianAssessmentDecisionSource {
    Agent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardianCommandSource {
    Shell,
    UnifiedExec,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GuardianAssessmentAction {
    Command {
        source: GuardianCommandSource,
        command: String,
        cwd: String,
    },
    Execve {
        source: GuardianCommandSource,
        program: String,
        argv: Vec<String>,
        cwd: String,
    },
    WriteStdin {
        approval_id: String,
        process_id: String,
        stdin: String,
        cwd: String,
    },
    ApplyPatch {
        cwd: String,
        files: Vec<String>,
    },
    NetworkAccess {
        target: String,
        host: String,
        protocol: NetworkApprovalProtocol,
        port: u16,
    },
    McpToolCall {
        server: String,
        tool_name: String,
        connector_id: Option<String>,
        connector_name: Option<String>,
        tool_title: Option<String>,
    },
    RequestPermissions {
        reason: Option<String>,
        permissions: Value,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuardianAssessmentEvent {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_item_id: Option<String>,
    #[serde(default)]
    pub turn_id: String,
    #[serde(default)]
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at_ms: Option<i64>,
    pub status: GuardianAssessmentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_level: Option<GuardianRiskLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_authorization: Option<GuardianUserAuthorization>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_source: Option<GuardianAssessmentDecisionSource>,
    pub action: GuardianAssessmentAction,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecApprovalKind {
    #[default]
    Command,
    WriteStdin,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Approved,
    ApprovedForSession,
    ApprovedExecpolicyAmendment {
        proposed_execpolicy_amendment: ExecPolicyAmendment,
    },
    NetworkPolicyAmendment {
        network_policy_amendment: NetworkPolicyAmendment,
    },
    Abort,
}
impl ReviewDecision {
    pub const fn is_approved(&self) -> bool {
        matches!(
            self,
            Self::Approved
                | Self::ApprovedForSession
                | Self::ApprovedExecpolicyAmendment { .. }
                | Self::NetworkPolicyAmendment {
                    network_policy_amendment: NetworkPolicyAmendment {
                        action: NetworkPolicyRuleAction::Allow,
                        ..
                    }
                }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecApprovalRequestEvent {
    #[serde(default)]
    pub kind: ExecApprovalKind,
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    #[serde(default)]
    pub turn_id: String,
    pub started_at_ms: i64,
    pub command: Vec<String>,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_approval_context: Option<NetworkApprovalContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_execpolicy_amendment: Option<ExecPolicyAmendment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_network_policy_amendments: Option<Vec<NetworkPolicyAmendment>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_decisions: Option<Vec<ReviewDecision>>,
}
impl ExecApprovalRequestEvent {
    pub fn effective_approval_id(&self) -> String {
        self.approval_id
            .clone()
            .unwrap_or_else(|| self.call_id.clone())
    }
    pub fn effective_available_decisions(&self) -> Vec<ReviewDecision> {
        self.available_decisions.clone().unwrap_or_else(|| {
            let mut out = vec![ReviewDecision::Approved];
            if let Some(prefix) = &self.proposed_execpolicy_amendment {
                out.push(ReviewDecision::ApprovedExecpolicyAmendment {
                    proposed_execpolicy_amendment: prefix.clone(),
                });
            }
            out.push(ReviewDecision::Abort);
            out
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ElicitationRequest {
    Form {
        message: String,
        requested_schema: Value,
    },
    Url {
        message: String,
        url: String,
        elicitation_id: String,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElicitationRequestEvent {
    pub turn_id: Option<String>,
    pub server_name: String,
    pub id: String,
    pub request: ElicitationRequest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ElicitationAction {
    Accept,
    Decline,
    Cancel,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exec_policy_amendment_is_transparent_array() {
        let amendment = ExecPolicyAmendment::new(vec!["cargo".into(), "check".into()]);
        assert_eq!(
            serde_json::to_string(&amendment).unwrap(),
            r#"["cargo","check"]"#
        );
        assert_eq!(
            amendment.command(),
            &["cargo".to_string(), "check".to_string()]
        );
    }
    #[test]
    fn approval_decisions_keep_codex_wire_tags() {
        let value = serde_json::to_value(ReviewDecision::ApprovedForSession).unwrap();
        assert_eq!(value, serde_json::json!("approved_for_session"));
        let value = serde_json::to_value(NetworkApprovalProtocol::Https).unwrap();
        assert_eq!(value, serde_json::json!("https"));
    }
    #[test]
    fn approval_id_falls_back_to_call_id() {
        let request = ExecApprovalRequestEvent {
            kind: ExecApprovalKind::Command,
            call_id: "call-1".into(),
            approval_id: None,
            turn_id: String::new(),
            started_at_ms: 0,
            command: vec!["echo".into()],
            cwd: "/tmp".into(),
            reason: None,
            network_approval_context: None,
            proposed_execpolicy_amendment: None,
            proposed_network_policy_amendments: None,
            available_decisions: None,
        };
        assert_eq!(request.effective_approval_id(), "call-1");
    }
    #[test]
    fn san_permission_gate_contract_round_trips() {
        let request = PermissionGateRequest {
            request_id: Some("req-1".into()),
            tool_call_id: "call-1".into(),
            tool_name: "Bash".into(),
            description: "run command".into(),
            input: serde_json::json!({"command":"git status"}),
            binding: Binding::default(),
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["toolCallId"], "call-1");
        assert_eq!(
            serde_json::from_value::<PermissionDecision>(serde_json::json!("prompt")).unwrap(),
            PermissionDecision::Prompt
        );
    }
}
