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
