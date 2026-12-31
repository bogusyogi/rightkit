use axum::{extract::State, response::Json, routing::get, Router};
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::api::DaemonState;

pub(crate) fn api_contract_routes() -> Router<DaemonState> {
    Router::new()
        .route("/api/contract", get(get_api_contract_handler))
        .route("/api/openapi.json", get(get_openapi_handler))
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiEndpoint {
    pub method: &'static str,
    pub path: &'static str,
    pub summary: &'static str,
}

#[path = "api_contract/endpoints.rs"]
mod endpoints;
pub(crate) use endpoints::*;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApiContract {
    name: &'static str,
    version: u32,
    endpoints: &'static [ApiEndpoint],
}

pub(crate) async fn get_api_contract_handler(
    State(state): State<DaemonState>,
) -> Json<ApiContract> {
    Json(ApiContract {
        name: crate::host_identity::interned(crate::host_identity::prefixed("daemon")),
        version: 1,
        endpoints: mounted_api_endpoints(mounts_workflows(&state)),
    })
}

pub(crate) async fn get_openapi_handler(State(state): State<DaemonState>) -> Json<Value> {
    Json(openapi_document(mounted_api_endpoints(mounts_workflows(
        &state,
    ))))
}

#[path = "api_contract/components.rs"]
mod components;
use components::*;

#[path = "api_contract/run_changes_components.rs"]
mod run_changes_components;
pub(crate) use run_changes_components::*;

#[path = "api_contract/document.rs"]
mod document;
pub(crate) use document::*;

#[path = "api_contract/operation.rs"]
mod operation;
use operation::*;

#[path = "api_contract/request_schemas.rs"]
mod request_schemas;
use request_schemas::*;

#[path = "api_contract/response_schemas.rs"]
mod response_schemas;
use response_schemas::*;

#[path = "api_contract/path_helpers.rs"]
mod path_helpers;
pub(crate) use path_helpers::*;

#[path = "api_contract/served_schemas.rs"]
mod served_schemas;
use served_schemas::*;
#[path = "api_contract/cli_provider_schemas.rs"]
mod cli_provider_schemas;
use cli_provider_schemas::*;

#[cfg(test)]
#[path = "api_contract/served_routes_check.rs"]
mod served_routes_check;

#[cfg(test)]
#[path = "api_contract/schema_checks.rs"]
pub(crate) mod schema_checks;

#[cfg(test)]
#[path = "api_contract/execution_reply.rs"]
mod execution_reply;
