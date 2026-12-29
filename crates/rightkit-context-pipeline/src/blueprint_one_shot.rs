use rightkit_repo_graph::native_blueprint_operation;
use rightkit_repo_graph::BlueprintRequest;
use rightkit_repo_graph::BlueprintResponse;
use rightkit_repo_graph::CancellationToken;
use rightkit_repo_graph::OneShotExecutor;

pub fn dispatch_native(
    request: BlueprintRequest,
    cancellation: CancellationToken,
) -> BlueprintResponse {
    crate::paths::install_blueprint_state_root();
    OneShotExecutor::new(native_blueprint_operation()).dispatch(request, cancellation)
}
