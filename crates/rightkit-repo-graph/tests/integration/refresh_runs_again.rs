//! A refresh reads the files as they are now, so an identical earlier one never answers for it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rightkit_repo_graph::api::{
    BlueprintError, BlueprintOperation, BlueprintRequest, RequestContext,
};
use rightkit_repo_graph::service::{NativeService, ServiceConfig};
use rightkit_repo_graph::{CancellationToken, Operation};
use serde_json::{json, Value};

struct Counting(AtomicU64);

impl BlueprintOperation for Counting {
    fn execute(
        &self,
        _request: &BlueprintRequest,
        _context: &RequestContext,
    ) -> Result<Value, BlueprintError> {
        Ok(json!({ "run": self.0.fetch_add(1, Ordering::SeqCst) }))
    }
}

#[test]
fn an_identical_refresh_runs_again() {
    if !crate::alone(concat!(module_path!(), "::an_identical_refresh_runs_again")) {
        return;
    }
    let root = tempfile::tempdir().expect("scratch dir");
    let path = root.path().to_string_lossy().into_owned();
    let service = NativeService::new(
        Arc::new(Counting(AtomicU64::new(0))),
        ServiceConfig::new(root.path()),
    );
    service.start().expect("start");
    let refresh = |id: &str| {
        let mut request = BlueprintRequest::new(id, Operation::Refresh, path.clone());
        request.deadline_ms = rightkit_repo_graph::model::MAX_DEADLINE_MS;
        service.dispatch_request(request, CancellationToken::new())
    };
    let (first, second) = (refresh("one"), refresh("two"));
    assert!(
        first.ok && second.ok,
        "{:?} {:?}",
        first.error,
        second.error
    );
    assert_ne!(first.result, second.result);
}
