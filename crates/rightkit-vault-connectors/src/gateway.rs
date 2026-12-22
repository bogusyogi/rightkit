//! The gateway: policy first, secret second, network last, a receipt always.
//!
//! ```text
//! call -> plan (validate typed params) -> policy::authorize on host, method and canonical path
//!      -> Allow only: read the one secret -> connector.execute -> redacted result
//!      -> receipt (never a secret)
//! ```
//!
//! Approval-required and denied calls send nothing and never ask for the secret.

use std::sync::Arc;

use rightkit_password_vault::policy::{
    authorize, ApprovalMode, Decision, DenyReason, Grant, Operation, Principal,
    Request as PolicyRequest,
};
use rightkit_password_vault::SecretString;
use serde::{Deserialize, Serialize};

use crate::connector::{Authorization, Connector};
use crate::error::ConnectorError;
use crate::params::Params;
use crate::plan::RequestPlan;
use crate::shape::RedactedResult;
use crate::transport::Transport;
use crate::{cloudflare, github, gitlab, stripe};

/// Where the broker's one secret comes from. Called only after the policy allowed the call, with
/// the resource ID the broker resolved from the agent's alias.
pub trait SecretProvider {
    fn secret(&self, resource_id: &str) -> Result<SecretString, ConnectorError>;
}

/// What an agent asks for. The agent names a connector and an action, never a URL.
#[derive(Debug, Clone)]
pub struct CallRequest {
    pub request_id: String,
    pub task_id: String,
    pub principal_id: String,
    pub resource_alias: String,
    pub connector: String,
    pub action: String,
    pub params: Params,
    /// Shown to the owner. Never used as authority.
    pub reason: String,
    pub nonce: [u8; 16],
    pub deadline: u64,
}

/// The policy's context: the clock, the resolved resource, the principal and the grants.
#[derive(Debug, Clone, Copy)]
pub struct PolicyContext<'a> {
    pub now: u64,
    pub resource_id: &'a str,
    pub principal: &'a Principal,
    pub grants: &'a [Grant],
    /// The one request the owner just confirmed, for an action confirmed on each use. The caller
    /// spends the confirmation before the call.
    pub confirmed: Option<&'a RequestPlan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    Ok,
    ApprovalRequired,
    Denied,
    Expired,
    InvalidRequest,
    /// The credential could not be read or cannot be used in a header.
    Unavailable,
    /// The service answered with a non-2xx status.
    UpstreamError,
    /// Timeout, connection failure, forbidden destination, redirect or oversized response.
    TransportFailure,
    /// The response was not the declared shape.
    ResponseRejected,
}

impl ReceiptStatus {
    /// The CLI exit codes of the output contract.
    pub fn exit_code(self) -> i32 {
        match self {
            ReceiptStatus::Ok => 0,
            ReceiptStatus::ApprovalRequired => 10,
            ReceiptStatus::Denied => 11,
            ReceiptStatus::Unavailable => 12,
            ReceiptStatus::Expired => 13,
            ReceiptStatus::InvalidRequest => 14,
            ReceiptStatus::UpstreamError
            | ReceiptStatus::TransportFailure
            | ReceiptStatus::ResponseRejected => 15,
        }
    }
}

/// One line of the audit trail. It holds identifiers, the target and outcomes; never a parameter
/// value, header, body or secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub request_id: String,
    pub task_id: String,
    pub principal_id: String,
    pub connector: String,
    pub action: String,
    /// The exact host, empty when the call never got as far as a plan.
    pub target: String,
    pub method: String,
    /// True when the call changes state at the service (POST, PUT, PATCH or DELETE). Absent in an
    /// older receipt, where it reads as false.
    #[serde(default)]
    pub write: bool,
    /// The canonical path, without query.
    pub path: String,
    /// `None` when the request was refused before it reached the policy.
    pub decision: Option<Decision>,
    pub status: ReceiptStatus,
    pub http_status: Option<u16>,
    pub response_bytes: Option<usize>,
    /// Unix seconds, from the policy context's clock.
    pub at: u64,
}

impl Receipt {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

#[derive(Debug)]
pub struct CallOutcome {
    pub result: Result<RedactedResult, ConnectorError>,
    pub receipt: Receipt,
}

#[derive(Default)]
pub struct Gateway {
    connectors: Vec<Box<dyn Connector>>,
}

/// The grants the policy sees for one plan. An action the owner confirms on each use hands every
/// grant to `authorize` as `FreshEveryUse`, whatever grant is cached, unless `confirmed` is this
/// same request. Other plans see the grants as they are.
fn policy_grants(
    plan: &RequestPlan,
    grants: &[Grant],
    confirmed: Option<&RequestPlan>,
) -> Vec<Grant> {
    let fresh = plan.owner_confirms_each_use() && !confirmed.is_some_and(|c| c.same_request(plan));
    grants
        .iter()
        .map(|grant| {
            let mut grant = grant.clone();
            if fresh {
                grant.approval_mode = ApprovalMode::FreshEveryUse;
            }
            grant
        })
        .collect()
}

fn status_of(e: &ConnectorError) -> ReceiptStatus {
    match e {
        ConnectorError::SecretUnavailable | ConnectorError::SecretUnusable => {
            ReceiptStatus::Unavailable
        }
        ConnectorError::Upstream { .. } => ReceiptStatus::UpstreamError,
        ConnectorError::Timeout
        | ConnectorError::Transport
        | ConnectorError::AddressDenied
        | ConnectorError::RedirectRefused
        | ConnectorError::ResponseTooLarge => ReceiptStatus::TransportFailure,
        ConnectorError::ResponseRejected(_) => ReceiptStatus::ResponseRejected,
        ConnectorError::NotAuthorized => ReceiptStatus::Denied,
        _ => ReceiptStatus::InvalidRequest,
    }
}

impl Gateway {
    pub fn new() -> Self {
        Gateway::default()
    }

    /// The GitHub, Stripe, GitLab and Cloudflare connectors over one transport.
    pub fn standard(transport: Arc<dyn Transport>) -> Result<Self, ConnectorError> {
        let mut gateway = Gateway::new();
        gateway.register(Box::new(github::connector(Arc::clone(&transport))?))?;
        gateway.register(Box::new(stripe::connector(Arc::clone(&transport))?))?;
        gateway.register(Box::new(gitlab::connector(Arc::clone(&transport))?))?;
        gateway.register(Box::new(cloudflare::connector(transport)?))?;
        Ok(gateway)
    }

    /// Add a connector. A second connector with the same id is refused.
    pub fn register(&mut self, connector: Box<dyn Connector>) -> Result<(), ConnectorError> {
        if self.connectors.iter().any(|c| c.id() == connector.id()) {
            return Err(ConnectorError::InvalidDefinition("duplicate connector id"));
        }
        self.connectors.push(connector);
        Ok(())
    }

    pub fn connector(&self, id: &str) -> Option<&dyn Connector> {
        self.connectors
            .iter()
            .find(|c| c.id() == id)
            .map(|c| c.as_ref())
    }

    /// The plan and the policy request for a call. Offline: no secret, no network, no decision.
    pub fn plan(&self, call: &CallRequest) -> Result<(RequestPlan, PolicyRequest), ConnectorError> {
        let connector = self
            .connector(&call.connector)
            .ok_or(ConnectorError::UnknownConnector)?;
        let plan = connector.plan(&call.action, &call.params)?;
        let request = PolicyRequest {
            request_id: call.request_id.clone(),
            task_id: call.task_id.clone(),
            principal_id: call.principal_id.clone(),
            operation: Operation::ConnectorCall,
            resource_alias: call.resource_alias.clone(),
            canonical_target: plan.host().to_string(),
            method: Some(plan.method().as_str().to_string()),
            canonical_path: Some(plan.path().to_string()),
            params: call.params.clone(),
            reason: call.reason.clone(),
            nonce: call.nonce,
            deadline: call.deadline,
        };
        Ok((plan, request))
    }

    /// Run one call. `secrets` is asked for the credential only after an allow.
    pub fn call(
        &self,
        call: &CallRequest,
        ctx: &PolicyContext<'_>,
        secrets: &dyn SecretProvider,
    ) -> CallOutcome {
        let (plan, request) = match self.plan(call) {
            Ok(x) => x,
            Err(e) => return self.refused(call, None, None, e, ctx.now),
        };

        let grants = policy_grants(&plan, ctx.grants, ctx.confirmed);
        let decision = authorize(ctx.now, &request, ctx.resource_id, ctx.principal, &grants);
        let grant_id = match &decision {
            Decision::Allow { grant_id } => grant_id.clone(),
            Decision::ApprovalRequired => {
                return self.finish(
                    call,
                    Some(&plan),
                    Some(decision),
                    Err(ConnectorError::NotAuthorized),
                    ReceiptStatus::ApprovalRequired,
                    ctx.now,
                )
            }
            Decision::Deny { reason } => {
                let status = match reason {
                    DenyReason::DeadlinePassed => ReceiptStatus::Expired,
                    DenyReason::IncompleteRequest => ReceiptStatus::InvalidRequest,
                    _ => ReceiptStatus::Denied,
                };
                return self.finish(
                    call,
                    Some(&plan),
                    Some(decision),
                    Err(ConnectorError::NotAuthorized),
                    status,
                    ctx.now,
                );
            }
        };

        // Allowed. The response bound is the grant's; a grant that cannot be found allows nothing.
        let cap = ctx
            .grants
            .iter()
            .find(|g| g.id == grant_id)
            .map(|g| g.max_response_bytes)
            .unwrap_or(0);
        let authorization = Authorization::for_plan(&plan, grant_id, cap);

        let secret = match secrets.secret(ctx.resource_id) {
            Ok(s) => s,
            Err(_) => {
                return self.finish(
                    call,
                    Some(&plan),
                    Some(decision),
                    Err(ConnectorError::SecretUnavailable),
                    ReceiptStatus::Unavailable,
                    ctx.now,
                )
            }
        };
        let result = match self.connector(&call.connector) {
            Some(c) => c.execute(&call.action, &call.params, &secret, &authorization),
            None => Err(ConnectorError::UnknownConnector),
        };
        let status = match &result {
            Ok(_) => ReceiptStatus::Ok,
            Err(e) => status_of(e),
        };
        self.finish(call, Some(&plan), Some(decision), result, status, ctx.now)
    }

    fn refused(
        &self,
        call: &CallRequest,
        plan: Option<&RequestPlan>,
        decision: Option<Decision>,
        error: ConnectorError,
        now: u64,
    ) -> CallOutcome {
        let status = status_of(&error);
        self.finish(call, plan, decision, Err(error), status, now)
    }

    fn finish(
        &self,
        call: &CallRequest,
        plan: Option<&RequestPlan>,
        decision: Option<Decision>,
        result: Result<RedactedResult, ConnectorError>,
        status: ReceiptStatus,
        now: u64,
    ) -> CallOutcome {
        let (http_status, response_bytes) = match &result {
            Ok(r) => (Some(r.http_status()), Some(r.source_bytes())),
            Err(ConnectorError::Upstream { status }) => (Some(*status), None),
            Err(_) => (None, None),
        };
        let receipt = Receipt {
            request_id: call.request_id.clone(),
            task_id: call.task_id.clone(),
            principal_id: call.principal_id.clone(),
            connector: plan
                .map(|p| p.connector().to_string())
                .unwrap_or_else(|| sanitise(&call.connector)),
            action: plan
                .map(|p| p.action().to_string())
                .unwrap_or_else(|| sanitise(&call.action)),
            target: plan.map(|p| p.host().to_string()).unwrap_or_default(),
            method: plan
                .map(|p| p.method().as_str().to_string())
                .unwrap_or_default(),
            write: plan.map(RequestPlan::is_write).unwrap_or(false),
            path: plan.map(|p| p.path().to_string()).unwrap_or_default(),
            decision,
            status,
            http_status,
            response_bytes,
            at: now,
        };
        CallOutcome { result, receipt }
    }
}

/// Agent-supplied names in a receipt for a call that never planned: printable, short.
fn sanitise(raw: &str) -> String {
    raw.chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '?'
            }
        })
        .collect()
}
