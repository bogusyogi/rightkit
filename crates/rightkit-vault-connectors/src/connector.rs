//! The [`Connector`] trait and [`SpecConnector`], the one implementation every built-in and owner
//! action uses.
//!
//! `execute` takes an [`Authorization`]. Only [`crate::Gateway::call`] can make one, and only after
//! `policy::authorize` answered `Decision::Allow` for the very host, method and path the call
//! plans.
//! A caller that skips the policy has no way to run an action.

use std::fmt;
use std::sync::Arc;

use rightkit_password_vault::SecretString;

use crate::action::{ActionSpec, HttpMethod};
use crate::error::ConnectorError;
use crate::params::Params;
use crate::plan::RequestPlan;
use crate::shape::RedactedResult;
use crate::transport::Transport;

/// Proof that the policy allowed one exact request. Created by the gateway after an allow.
#[derive(Debug, Clone)]
pub struct Authorization {
    grant_id: String,
    host: String,
    method: HttpMethod,
    path: String,
    max_response_bytes: u64,
}

impl Authorization {
    pub(crate) fn for_plan(plan: &RequestPlan, grant_id: String, max_response_bytes: u64) -> Self {
        Authorization {
            grant_id,
            host: plan.host().to_string(),
            method: plan.method(),
            path: plan.path().to_string(),
            max_response_bytes,
        }
    }

    pub fn grant_id(&self) -> &str {
        &self.grant_id
    }

    /// The grant's response bound. `execute` applies the lower of it and the action's own.
    pub fn max_response_bytes(&self) -> u64 {
        self.max_response_bytes
    }

    fn covers(&self, plan: &RequestPlan) -> bool {
        self.host == plan.host() && self.method == plan.method() && self.path == plan.path()
    }
}

pub trait Connector: Send + Sync {
    /// Stable id: `a-z 0-9 _ . -`, for example `github`.
    fn id(&self) -> &str;

    /// The fixed actions. An agent can name one of these and nothing else.
    fn actions(&self) -> &[ActionSpec];

    fn transport(&self) -> &dyn Transport;

    fn action(&self, name: &str) -> Option<&ActionSpec> {
        self.actions().iter().find(|a| a.name == name)
    }

    /// Build the request an action would send, without a secret and without the network.
    fn plan(&self, action: &str, params: &Params) -> Result<RequestPlan, ConnectorError> {
        self.action(action)
            .ok_or(ConnectorError::UnknownAction)?
            .plan(self.id(), params)
    }

    /// Run one action. The request is rebuilt from `params` and must be the one `authorization`
    /// covers; the secret goes only into the declared auth header; the answer is the allow-listed,
    /// redacted result.
    fn execute(
        &self,
        action: &str,
        params: &Params,
        secret: &SecretString,
        authorization: &Authorization,
    ) -> Result<RedactedResult, ConnectorError> {
        let plan = self.plan(action, params)?;
        if !authorization.covers(&plan) {
            return Err(ConnectorError::NotAuthorized);
        }
        let plan = plan.with_response_cap(authorization.max_response_bytes());
        let prepared = plan.bind(secret)?;
        let raw = self.transport().send(&prepared)?;
        plan.shape_response(secret, raw.status, &raw.body)
    }
}

/// A connector made of validated [`ActionSpec`]s and a transport.
pub struct SpecConnector {
    id: String,
    actions: Vec<ActionSpec>,
    transport: Arc<dyn Transport>,
}

impl SpecConnector {
    /// Validate the id and every action; action names must be unique.
    pub fn new(
        id: &str,
        actions: Vec<ActionSpec>,
        transport: Arc<dyn Transport>,
    ) -> Result<Self, ConnectorError> {
        if id.is_empty()
            || id.len() > 64
            || !id.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-')
            })
        {
            return Err(ConnectorError::InvalidDefinition("connector id"));
        }
        if actions.is_empty() || actions.len() > 64 {
            return Err(ConnectorError::InvalidDefinition("action count"));
        }
        for (i, a) in actions.iter().enumerate() {
            a.validate()?;
            if actions.iter().skip(i + 1).any(|b| b.name == a.name) {
                return Err(ConnectorError::InvalidDefinition("duplicate action name"));
            }
        }
        Ok(SpecConnector {
            id: id.to_string(),
            actions,
            transport,
        })
    }
}

impl Connector for SpecConnector {
    fn id(&self) -> &str {
        &self.id
    }

    fn actions(&self) -> &[ActionSpec] {
        &self.actions
    }

    fn transport(&self) -> &dyn Transport {
        self.transport.as_ref()
    }
}

impl fmt::Debug for SpecConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpecConnector")
            .field("id", &self.id)
            .field(
                "actions",
                &self
                    .actions
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}
