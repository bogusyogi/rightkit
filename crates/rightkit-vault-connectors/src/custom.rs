//! Owner-defined custom actions.
//!
//! The owner declares them as data in a trusted UI: a connector id, and for each action one fixed
//! host, one method, one path template with typed parameters, one auth header and a response
//! allow-list. [`load_custom`] runs every action through `ActionSpec::validate`, the same check the
//! built-in connectors pass, and the result is an ordinary [`SpecConnector`]: it runs only through
//! [`crate::Gateway::call`], after the policy. An agent never composes a URL.
//!
//! ```json
//! {
//!   "connector": "custom.acme",
//!   "actions": [{
//!     "name": "order.read",
//!     "host": "api.acme.example",
//!     "method": "GET",
//!     "path": "/v1/orders/{order_id}",
//!     "params": [{"name": "order_id", "place": "path", "kind": {"type": "token"}}],
//!     "auth": {"header": "X-Api-Key", "prefix": ""},
//!     "response": {"fields": ["id", "status", "total"]}
//!   }]
//! }
//! ```

use std::sync::Arc;

use serde::Deserialize;

use crate::action::ActionSpec;
use crate::connector::SpecConnector;
use crate::error::ConnectorError;
use crate::transport::Transport;

/// Largest definition file accepted.
pub const MAX_CUSTOM_BYTES: usize = 256 * 1024;
/// Every owner-defined connector id starts with this, so none can shadow a built-in one.
pub const CUSTOM_PREFIX: &str = "custom.";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomFile {
    connector: String,
    actions: Vec<ActionSpec>,
}

/// Parse and validate an owner's definition. Any refusal is a fixed-phrase
/// `ConnectorError::InvalidDefinition`; nothing of the file is echoed.
pub fn load_custom(
    json: &str,
    transport: Arc<dyn Transport>,
) -> Result<SpecConnector, ConnectorError> {
    if json.len() > MAX_CUSTOM_BYTES {
        return Err(ConnectorError::InvalidDefinition("definition too large"));
    }
    let file: CustomFile = serde_json::from_str(json)
        .map_err(|_| ConnectorError::InvalidDefinition("malformed definition"))?;
    if !file.connector.starts_with(CUSTOM_PREFIX) || file.connector.len() == CUSTOM_PREFIX.len() {
        return Err(ConnectorError::InvalidDefinition(
            "custom connector id must start with `custom.`",
        ));
    }
    SpecConnector::new(&file.connector, file.actions, transport)
}
