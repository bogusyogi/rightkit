//! A local service for one program: the one installed beside this engine and signed by the app's owner.
use std::sync::Arc;

use rightkit_daemon::contract::{MethodPolicy, MethodTable};
use rightkit_daemon::{
    Allowlist, CallContext, Emit, Handler, HostExpectation, HostOptions, PeerPolicy, Service,
    ServiceConfig, ServiceError, Suite, ERROR_FORBIDDEN,
};
use rightkit_password_vault::engine::JobResult;
use serde_json::Value;

/// Who may call, and under which names. Every call checks that the process on the other end is signed by `signers` AND is
/// the file `program` beside this executable; neither answer is kept.
#[derive(Clone)]
pub struct SiblingService {
    /// The name the service is published under.
    pub service: String,
    /// The app label its caller connects with.
    pub app: String,
    /// The caller's program name, without `.exe`.
    pub program: String,
    /// The engine's version.
    pub version: String,
    pub signers: PeerPolicy,
}

pub(crate) type Dispatch = Arc<dyn Fn(&str, &Value) -> JobResult<Value> + Send + Sync>;

impl SiblingService {
    pub(crate) fn start(
        &self,
        suite: &Suite,
        kind: &str,
        methods: &'static [&'static str],
        dispatch: Dispatch,
    ) -> Result<Service, String> {
        let apps = vec![self.app.clone()];
        let table = methods.iter().fold(MethodTable::new(), |table, method| {
            table.method(*method, MethodPolicy::local(apps.clone()))
        });
        let allowlist = Allowlist::new().allow(&self.app, methods.iter().copied());
        Service::builder()
            .methods(table)
            .handler(Arc::new(SiblingHandler {
                program: sibling_file(&self.program),
                signers: self.signers.clone(),
                dispatch,
            }))
            .local(
                suite,
                ServiceConfig::new(&self.service, kind, 1, &self.version, allowlist),
                HostOptions::new(),
            )
            .start()
            .map_err(|e| e.to_string())
    }
}

/// The file name of a program on this platform.
pub fn sibling_file(program: &str) -> String {
    format!("{program}{}", std::env::consts::EXE_SUFFIX)
}

struct SiblingHandler {
    program: String,
    signers: PeerPolicy,
    dispatch: Dispatch,
}

impl Handler for SiblingHandler {
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        let admitted = cx.verify_peer_signed(&self.signers).is_ok()
            && HostExpectation::sibling_executable(self.program.clone())
                .is_ok_and(|expected| cx.verify_peer_executable(&expected).is_ok());
        if !admitted {
            return Err(ServiceError::new(
                ERROR_FORBIDDEN,
                "the caller is not the program this service is for",
            ));
        }
        (self.dispatch)(method, params).map_err(|e| ServiceError::new(e.code, e.message))
    }
}
