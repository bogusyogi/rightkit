//! The Cloudflare connector: `zone.list` on `api.cloudflare.com`, read-only.
//!
//! The token goes in `Authorization: Bearer`. Paging is bounded by the parameters: `page` is 1 to
//! 100 and `per_page` 1 to 50. Only a zone's ID, name and status survive, plus the service's total
//! count from `result_info`; the account, name servers and every other field are dropped.

use std::sync::Arc;

use crate::action::{ActionSpec, AuthHeader, HttpMethod, ResponseShape};
use crate::connector::SpecConnector;
use crate::error::ConnectorError;
use crate::params::{ParamKind, ParamSpec, Place};
use crate::transport::Transport;

/// The connector id the gateway routes `cloudflare` calls to.
pub const ID: &str = "cloudflare";
/// The one host this connector reaches.
pub const HOST: &str = "api.cloudflare.com";

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The actions, validated by `SpecConnector::new`: `zone.list` only.
pub fn actions() -> Vec<ActionSpec> {
    vec![ActionSpec {
        name: "zone.list".to_string(),
        host: HOST.to_string(),
        method: HttpMethod::Get,
        path: "/client/v4/zones".to_string(),
        params: vec![
            ParamSpec::new("page", Place::Query, ParamKind::Limit { max: 100 })
                .optional(Some("1")),
            ParamSpec::new("per_page", Place::Query, ParamKind::Limit { max: 50 })
                .optional(Some("20")),
        ],
        headers: std::collections::BTreeMap::new(),
        auth: AuthHeader::bearer(),
        response: ResponseShape {
            list: true,
            items_path: Some("result".to_string()),
            fields: words(&["id", "name", "status"]),
            top_fields: words(&["result_info.total_count"]),
            max_items: 50,
        },
        owner_confirms_each_use: false,
        max_response_bytes: 256 * 1024,
        timeout_secs: 15,
    }]
}

/// The Cloudflare connector over `transport`.
pub fn connector(transport: Arc<dyn Transport>) -> Result<SpecConnector, ConnectorError> {
    SpecConnector::new(ID, actions(), transport)
}
