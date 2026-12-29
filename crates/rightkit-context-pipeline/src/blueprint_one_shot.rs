use rightkit_repo_graph::{
    native_blueprint_operation, BlueprintRequest, BlueprintResponse, CancellationToken,
    OneShotExecutor, Operation,
};
use serde_json::{json, Value};
use std::path::PathBuf;

pub fn dispatch_native(
    request: BlueprintRequest,
    cancellation: CancellationToken,
) -> BlueprintResponse {
    crate::paths::install_blueprint_state_root();
    OneShotExecutor::new(native_blueprint_operation()).dispatch(request, cancellation)
}
