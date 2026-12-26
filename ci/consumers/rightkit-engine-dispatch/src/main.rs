use std::path::{Path, PathBuf};

use rightkit_engine_dispatch::{
    dispatch, AttemptRead, AttemptStore, AttemptTxn, BatchEnvelope, BriefView, Dispatch,
    DispatchHost, EngineDef, METHODS, WRITE_METHODS,
};
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn refusal<T>() -> Result<T, Fail> {
    Err(("foreign_scope", "no such channel".to_string()))
}

/// A host that stores no channel, so every scoped call is refused before a store or an engine is used.
struct NoChannels(PathBuf);

impl DispatchHost for NoChannels {
    fn load_brief(&self, _: &Scope, _: &str) -> Result<Option<BriefView>, Fail> {
        Ok(None)
    }
    fn check_scope(&self, _: &Scope) -> Result<(), Fail> {
        refusal()
    }
    fn check_brief(&self, _: &Value) -> Result<Value, Fail> {
        refusal()
    }
    fn gate_hook(&self, _: &Scope, _: &str, _: &str, _: &str) -> Result<Option<String>, Fail> {
        refusal()
    }
    fn accept_batch(
        &self,
        _: &Scope,
        _: &str,
        _: &[BatchEnvelope],
        _: bool,
        _: &str,
    ) -> Result<Vec<Value>, Fail> {
        refusal()
    }
    fn scratch_root(&self) -> &Path {
        &self.0
    }
}

struct NoStore;

impl AttemptStore for NoStore {
    fn read(&self) -> Result<Box<dyn AttemptRead + '_>, Fail> {
        refusal()
    }
    fn write(&self) -> Result<Box<dyn AttemptTxn + '_>, Fail> {
        refusal()
    }
}

fn main() {
    let host = NoChannels(std::env::temp_dir());
    let engines = [EngineDef {
        id: "editor",
        app: "Editor",
        exe: "editor-engine",
    }];
    let ctx = Dispatch {
        store: &NoStore,
        host: &host,
        engines: &engines,
    };
    let code = |method: &str, input: Value| dispatch(&ctx, method, input).err().map(|e| e.0);
    let scope = json!({ "venture": "v", "channel": "c", "account": "a" });

    check(
        "every writing method is a routed method",
        WRITE_METHODS.iter().all(|m| METHODS.contains(m)) && !WRITE_METHODS.contains(&"dispatch.list"),
    );
    check(
        "an unknown method is refused",
        code("dispatch.nope", json!({})) == Some("unknown_method"),
    );
    check(
        "a run with no input is refused",
        code("dispatch.run", json!({})) == Some("bad_input"),
    );
    check(
        "a list of a scope the host does not know gives the host's refusal",
        code("dispatch.list", json!({ "scope": scope })) == Some("foreign_scope"),
    );
    check(
        "a list of an unknown request is refused",
        code("dispatch.list", json!({ "scope": scope, "request_id": "r" }))
            == Some("unknown_request"),
    );
}
