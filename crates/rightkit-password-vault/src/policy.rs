//! Agent policy: one pure decision function. No I/O, no clock, no model in the loop.
//!
//! An agent or workload (a principal) asks to perform one operation on one resource. `authorize`
//! answers allow, approval required, or deny from the request, the principal and the grants alone.
//! Default deny; an agent can never be granted plaintext, credential management or a run profile.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalType {
    Human,
    LocalAgent,
    Workload,
    RemoteAgent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalStatus {
    Active,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    DiscoverAlias,
    /// One typed connector action. The broker turns it into one HTTPS
    /// request whose host, method and path must all match the grant.
    ConnectorCall,
    OauthDelegate,
    SshSign,
    BrowserLogin,
    WebauthnAssert,
    /// Owner-only CLI feature. Never reachable from MCP or the SDK.
    RunProfile,
    RevealPlaintext,
    ManageCredential,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// The grant itself is enough until it expires or its budget runs out.
    Standing,
    /// Every use needs fresh owner verification, whatever is cached.
    FreshEveryUse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Principal {
    pub id: String,
    pub kind: PrincipalType,
    pub device_key: Vec<u8>,
    pub harness: Option<String>,
    pub tenant: Option<String>,
    pub status: PrincipalStatus,
}

/// Issued and signed by an owner-controlled key. Never a bearer secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub principal_id: String,
    /// Stable ID of the credential or service this grant covers.
    pub resource_id: String,
    pub operation: Operation,
    /// The exact host this grant may reach.
    pub audience: String,
    pub allowed_methods: Vec<String>,
    /// For example `/repos/{owner}/{repo}/pulls`. A `{name}` matches exactly
    /// one path segment. There are no wildcards.
    pub path_templates: Vec<String>,
    pub expires_at: u64,
    /// Uses remaining. The broker decrements it on each allowed call.
    pub use_budget: u32,
    pub approval_mode: ApprovalMode,
    pub policy_version: u32,
    pub max_response_bytes: u64,
    pub network_profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub request_id: String,
    pub task_id: String,
    pub principal_id: String,
    pub operation: Operation,
    /// The agent's name for the resource. The broker resolves it to a
    /// resource ID before calling `authorize`.
    pub resource_alias: String,
    /// The exact host the request will reach, after canonicalisation.
    pub canonical_target: String,
    pub method: Option<String>,
    /// The request path after canonicalisation, without query or fragment.
    /// Required for a connector call.
    pub canonical_path: Option<String>,
    pub params: BTreeMap<String, String>,
    /// Shown to the owner. Never used as authority.
    pub reason: String,
    pub nonce: [u8; 16],
    pub deadline: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    PrincipalMismatch,
    PrincipalRevoked,
    OperationNeverAllowed,
    DeadlinePassed,
    /// A connector call that names no method or no path. Fail closed.
    IncompleteRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow { grant_id: String },
    ApprovalRequired,
    Deny { reason: DenyReason },
}

/// The status every CLI and MCP call reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    ApprovalRequired,
    Denied,
    Unavailable,
    Expired,
    InvalidRequest,
}

impl Status {
    /// CLI exit codes. Transport failure is 15 and has no status value.
    pub fn exit_code(self) -> i32 {
        match self {
            Status::Ok => 0,
            Status::ApprovalRequired => 10,
            Status::Denied => 11,
            Status::Unavailable => 12,
            Status::Expired => 13,
            Status::InvalidRequest => 14,
        }
    }
}

/// Does `path` match `template`?
///
/// Both are split on `/`. A `{name}` segment in the template matches exactly
/// one non-empty path segment. Everything else must be equal. A path that is
/// not already canonical never matches: no query, no fragment, no empty,
/// `.` or `..` segment, no backslash and no encoded slash.
pub fn path_matches(template: &str, path: &str) -> bool {
    if !template.starts_with('/') || !path.starts_with('/') {
        return false;
    }
    let lowered = path.to_ascii_lowercase();
    if path.contains(['?', '#', '\\']) || lowered.contains("%2f") || lowered.contains("%5c") {
        return false;
    }
    let want: Vec<&str> = template[1..].split('/').collect();
    let have: Vec<&str> = path[1..].split('/').collect();
    if want.len() != have.len() {
        return false;
    }
    want.iter().zip(have.iter()).all(|(w, h)| {
        if h.is_empty() || *h == "." || *h == ".." {
            return false;
        }
        let is_placeholder = w.len() > 2 && w.starts_with('{') && w.ends_with('}');
        is_placeholder || w == h
    })
}

/// Decide one request. Pure: no I/O, no clock, no model.
///
/// `now`, `principal` and `resource_id` are the context; `grants` is the
/// policy. `resource_id` is what the broker resolved `request.resource_alias`
/// to. Default deny. Operations an agent may never hold a grant for are
/// refused outright. A connector call must name a method and a path, and the
/// host, the method and the path must all match one grant. Anything else
/// with no usable grant needs the owner's approval.
pub fn authorize(
    now: u64,
    request: &Request,
    resource_id: &str,
    principal: &Principal,
    grants: &[Grant],
) -> Decision {
    if principal.id != request.principal_id {
        return Decision::Deny {
            reason: DenyReason::PrincipalMismatch,
        };
    }
    if principal.status != PrincipalStatus::Active {
        return Decision::Deny {
            reason: DenyReason::PrincipalRevoked,
        };
    }
    if now > request.deadline {
        return Decision::Deny {
            reason: DenyReason::DeadlinePassed,
        };
    }
    if principal.kind != PrincipalType::Human
        && matches!(
            request.operation,
            Operation::RevealPlaintext | Operation::ManageCredential | Operation::RunProfile
        )
    {
        return Decision::Deny {
            reason: DenyReason::OperationNeverAllowed,
        };
    }
    if request.operation == Operation::ConnectorCall
        && (request.method.is_none() || request.canonical_path.is_none())
    {
        return Decision::Deny {
            reason: DenyReason::IncompleteRequest,
        };
    }

    let usable = grants.iter().find(|g| {
        g.principal_id == request.principal_id
            && g.operation == request.operation
            && g.resource_id == resource_id
            && g.audience == request.canonical_target
            && g.expires_at > now
            && g.use_budget > 0
            && match &request.method {
                Some(method) => g.allowed_methods.iter().any(|m| m == method),
                None => true,
            }
            && match &request.canonical_path {
                Some(path) => g.path_templates.iter().any(|t| path_matches(t, path)),
                None => true,
            }
    });

    match usable {
        Some(g) if g.approval_mode == ApprovalMode::Standing => Decision::Allow {
            grant_id: g.id.clone(),
        },
        _ => Decision::ApprovalRequired,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESOURCE: &str = "res-github-readonly";

    fn agent(status: PrincipalStatus) -> Principal {
        Principal {
            id: "agent-1".into(),
            kind: PrincipalType::LocalAgent,
            device_key: vec![],
            harness: Some("example-harness".into()),
            tenant: None,
            status,
        }
    }

    fn request(operation: Operation, host: &str) -> Request {
        Request {
            request_id: "req-1".into(),
            task_id: "task-1".into(),
            principal_id: "agent-1".into(),
            operation,
            resource_alias: "github".into(),
            canonical_target: host.into(),
            method: Some("GET".into()),
            canonical_path: Some("/repos/acme/app/pulls".into()),
            params: BTreeMap::new(),
            reason: "list open pull requests".into(),
            nonce: [0; 16],
            deadline: 2_000,
        }
    }

    fn grant(expires_at: u64, use_budget: u32, approval_mode: ApprovalMode) -> Grant {
        Grant {
            id: "grant-1".into(),
            principal_id: "agent-1".into(),
            resource_id: RESOURCE.into(),
            operation: Operation::ConnectorCall,
            audience: "api.github.com".into(),
            allowed_methods: vec!["GET".into()],
            path_templates: vec!["/repos/{owner}/{repo}/pulls".into()],
            expires_at,
            use_budget,
            approval_mode,
            policy_version: 1,
            max_response_bytes: 1 << 20,
            network_profile: "public-https".into(),
        }
    }

    #[test]
    fn a_matching_standing_grant_allows() {
        let d = authorize(
            1_000,
            &request(Operation::ConnectorCall, "api.github.com"),
            RESOURCE,
            &agent(PrincipalStatus::Active),
            &[grant(1_500, 3, ApprovalMode::Standing)],
        );
        assert_eq!(
            d,
            Decision::Allow {
                grant_id: "grant-1".into()
            }
        );
    }

    #[test]
    fn no_grant_means_approval_not_access() {
        let d = authorize(
            1_000,
            &request(Operation::ConnectorCall, "api.github.com"),
            RESOURCE,
            &agent(PrincipalStatus::Active),
            &[],
        );
        assert_eq!(d, Decision::ApprovalRequired);
    }

    #[test]
    fn an_expired_or_spent_grant_does_not_allow() {
        let req = request(Operation::ConnectorCall, "api.github.com");
        let who = agent(PrincipalStatus::Active);
        let expired = authorize(
            1_000,
            &req,
            RESOURCE,
            &who,
            &[grant(999, 3, ApprovalMode::Standing)],
        );
        let spent = authorize(
            1_000,
            &req,
            RESOURCE,
            &who,
            &[grant(1_500, 0, ApprovalMode::Standing)],
        );
        assert_eq!(expired, Decision::ApprovalRequired);
        assert_eq!(spent, Decision::ApprovalRequired);
    }

    #[test]
    fn a_grant_for_one_host_does_not_reach_another() {
        let d = authorize(
            1_000,
            &request(Operation::ConnectorCall, "evil.example"),
            RESOURCE,
            &agent(PrincipalStatus::Active),
            &[grant(1_500, 3, ApprovalMode::Standing)],
        );
        assert_eq!(d, Decision::ApprovalRequired);
    }

    #[test]
    fn a_method_outside_the_grant_does_not_allow() {
        let mut req = request(Operation::ConnectorCall, "api.github.com");
        req.method = Some("DELETE".into());
        let d = authorize(
            1_000,
            &req,
            RESOURCE,
            &agent(PrincipalStatus::Active),
            &[grant(1_500, 3, ApprovalMode::Standing)],
        );
        assert_eq!(d, Decision::ApprovalRequired);
    }

    #[test]
    fn a_path_outside_the_template_does_not_allow() {
        // The grant covers /repos/{owner}/{repo}/pulls on api.github.com.
        // The same host and method on another path must not ride on it.
        for path in [
            "/user/emails",
            "/repos/acme/app/issues",
            "/repos/acme/app/pulls/7",
        ] {
            let mut req = request(Operation::ConnectorCall, "api.github.com");
            req.canonical_path = Some(path.into());
            let d = authorize(
                1_000,
                &req,
                RESOURCE,
                &agent(PrincipalStatus::Active),
                &[grant(1_500, 3, ApprovalMode::Standing)],
            );
            assert_eq!(
                d,
                Decision::ApprovalRequired,
                "path {path} must not be allowed"
            );
        }
    }

    #[test]
    fn a_connector_call_without_method_or_path_fails_closed() {
        let who = agent(PrincipalStatus::Active);
        let grants = [grant(1_500, 3, ApprovalMode::Standing)];

        let mut no_path = request(Operation::ConnectorCall, "api.github.com");
        no_path.canonical_path = None;
        let mut no_method = request(Operation::ConnectorCall, "api.github.com");
        no_method.method = None;

        for req in [no_path, no_method] {
            let d = authorize(1_000, &req, RESOURCE, &who, &grants);
            assert_eq!(
                d,
                Decision::Deny {
                    reason: DenyReason::IncompleteRequest
                }
            );
        }
    }

    #[test]
    fn path_templates_match_one_segment_per_placeholder() {
        let t = "/repos/{owner}/{repo}/pulls";
        assert!(path_matches(t, "/repos/acme/app/pulls"));
        assert!(!path_matches(t, "/repos/acme/pulls"));
        assert!(!path_matches(t, "/repos/acme/app/extra/pulls"));
        assert!(!path_matches(t, "/repos//app/pulls"));
        assert!(!path_matches(t, "/repos/acme/../pulls"));
        assert!(!path_matches(t, "/repos/acme/app%2Fx/pulls"));
        assert!(!path_matches(t, "/repos/acme/app/pulls?state=all"));
        assert!(!path_matches(t, "repos/acme/app/pulls"));
        assert!(!path_matches("/user", "/user/emails"));
    }

    #[test]
    fn an_agent_can_never_run_a_profile() {
        let mut req = request(Operation::RunProfile, "localhost");
        req.canonical_path = None;
        let d = authorize(1_000, &req, RESOURCE, &agent(PrincipalStatus::Active), &[]);
        assert_eq!(
            d,
            Decision::Deny {
                reason: DenyReason::OperationNeverAllowed
            }
        );
    }

    #[test]
    fn fresh_every_use_always_asks() {
        let d = authorize(
            1_000,
            &request(Operation::ConnectorCall, "api.github.com"),
            RESOURCE,
            &agent(PrincipalStatus::Active),
            &[grant(1_500, 3, ApprovalMode::FreshEveryUse)],
        );
        assert_eq!(d, Decision::ApprovalRequired);
    }

    #[test]
    fn an_agent_can_never_be_granted_plaintext() {
        let d = authorize(
            1_000,
            &request(Operation::RevealPlaintext, "api.github.com"),
            RESOURCE,
            &agent(PrincipalStatus::Active),
            &[],
        );
        assert_eq!(
            d,
            Decision::Deny {
                reason: DenyReason::OperationNeverAllowed
            }
        );
    }

    #[test]
    fn a_revoked_principal_is_denied() {
        let d = authorize(
            1_000,
            &request(Operation::ConnectorCall, "api.github.com"),
            RESOURCE,
            &agent(PrincipalStatus::Revoked),
            &[grant(1_500, 3, ApprovalMode::Standing)],
        );
        assert_eq!(
            d,
            Decision::Deny {
                reason: DenyReason::PrincipalRevoked
            }
        );
    }
}
