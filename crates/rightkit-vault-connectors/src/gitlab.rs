//! The GitLab connector: `mr.list` on `gitlab.com`, read-only.
//!
//! The project is an integer ID (a `Number`) and the state one word of a fixed set; nothing else
//! reaches the path. The token goes in the `PRIVATE-TOKEN` header. Only a merge request's number,
//! title, state and web link survive: the description, the author and every other field are
//! dropped.

use std::sync::Arc;

use crate::action::{ActionSpec, AuthHeader, HttpMethod, ResponseShape};
use crate::connector::SpecConnector;
use crate::error::ConnectorError;
use crate::params::{ParamKind, ParamSpec, Place};
use crate::transport::Transport;

/// The connector id the gateway routes `gitlab` calls to.
pub const ID: &str = "gitlab";
/// The one host this connector reaches.
pub const HOST: &str = "gitlab.com";

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The actions, validated by `SpecConnector::new`: `mr.list` only.
pub fn actions() -> Vec<ActionSpec> {
    vec![ActionSpec {
        name: "mr.list".to_string(),
        host: HOST.to_string(),
        method: HttpMethod::Get,
        path: "/api/v4/projects/{id}/merge_requests".to_string(),
        params: vec![
            ParamSpec::new("id", Place::Path, ParamKind::Number),
            ParamSpec::new(
                "state",
                Place::Query,
                ParamKind::Enum {
                    values: words(&["opened", "closed", "locked", "merged", "all"]),
                },
            )
            .optional(Some("opened")),
        ],
        headers: std::collections::BTreeMap::new(),
        auth: AuthHeader {
            header: "PRIVATE-TOKEN".to_string(),
            prefix: String::new(),
        },
        response: ResponseShape {
            list: true,
            items_path: None,
            fields: words(&["iid", "title", "state", "web_url"]),
            top_fields: Vec::new(),
            max_items: 50,
        },
        owner_confirms_each_use: false,
        max_response_bytes: 256 * 1024,
        timeout_secs: 15,
    }]
}

/// The GitLab connector over `transport`.
pub fn connector(transport: Arc<dyn Transport>) -> Result<SpecConnector, ConnectorError> {
    SpecConnector::new(ID, actions(), transport)
}
