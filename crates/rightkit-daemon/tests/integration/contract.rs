//! The method table refuses wildcard, empty and device-unscoped methods at construction, and its
//! allowlist is what the wire enforces. A handler can gate a method on the connecting executable,
//! and fails closed. Host and client run in this process over the real current-user-only endpoint.
use rightkit_daemon::contract::{Caller, MethodPolicy, MethodTable, TableError};
use rightkit_daemon::*;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Rec {
    seen: Mutex<Vec<(String, Option<PeerIdentity>, Caller)>>,
}

impl Handler for Rec {
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        self.seen.lock().unwrap().push((
            method.to_string(),
            cx.peer().cloned(),
            cx.origin().clone(),
        ));
        Ok(params.clone())
    }
}

fn table() -> MethodTable {
    MethodTable::new()
        .method("open", MethodPolicy::local(["*"]))
        .method("narrow", MethodPolicy::local(["alpha"]).and_remote(["s"]))
        .method("remote_only", MethodPolicy::remote(["s"]))
}

fn start() -> (tempfile::TempDir, Suite, Hosted, Arc<Rec>) {
    let dir = tempfile::tempdir().unwrap();
    let suite = Suite::at(dir.path().join("suite")).unwrap();
    let cfg = ServiceConfig::new("tbl", "test", 5, "test", Allowlist::new()).with_methods(&table());
    let rec = Arc::new(Rec::default());
    let hosted = host(&suite, cfg, rec.clone()).expect("host starts");
    (dir, suite, hosted, rec)
}

#[test]
fn the_method_table_drives_the_local_allowlist() {
    let (_d, suite, _h, rec) = start();
    let alpha = Client::connect(&suite, "tbl", "alpha").unwrap();
    let beta = Client::connect(&suite, "tbl", "beta").unwrap();

    // hello advertises what the table allows each app. An app with its own entry does not inherit
    // the "*" entry.
    let methods = |c: &Client| -> Vec<String> {
        c.hello()["methods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(methods(&alpha), ["narrow"]);
    assert_eq!(methods(&beta), ["open"]);

    assert_eq!(alpha.call("narrow", json!(1)).unwrap(), json!(1));
    assert_eq!(beta.call("open", json!(2)).unwrap(), json!(2));
    assert_eq!(
        alpha.call("open", json!(0)).unwrap_err().code,
        ERROR_NOT_ALLOWED
    );
    assert_eq!(
        beta.call("narrow", json!(3)).unwrap_err().code,
        ERROR_NOT_ALLOWED
    );
    // A remote-only method is not reachable by any local app, even a wildcard one.
    assert_eq!(
        alpha.call("remote_only", json!(4)).unwrap_err().code,
        ERROR_NOT_ALLOWED
    );
    assert_eq!(
        alpha.call("unlisted", json!(5)).unwrap_err().code,
        ERROR_NOT_ALLOWED
    );
    assert!(beta.call("ping", json!({})).is_ok());

    // The handler saw exactly the allowed calls, each with a typed local caller and a peer.
    let seen = rec.seen.lock().unwrap();
    let names: Vec<&str> = seen.iter().map(|(m, _, _)| m.as_str()).collect();
    assert_eq!(names, ["narrow", "open"]);
    for (_, peer, caller) in seen.iter() {
        assert!(peer.is_some());
        assert!(matches!(caller, Caller::LocalApp { .. }));
        assert_eq!(caller.peer(), peer.as_ref());
    }
}

#[test]
fn wildcard_glob_and_empty_method_names_are_refused_at_construction() {
    for bad in [
        "*", "", "a*", "a?", "[a]", "{a}", "a b", "a/b", "a%2Fb", "a#b", "a\\b", "a\n",
    ] {
        let r = MethodTable::new().try_method(bad, MethodPolicy::local(["*"]));
        assert!(
            matches!(r, Err(TableError::EmptyMethod | TableError::BadMethod(_))),
            "{bad:?} accepted"
        );
    }
    for ok in ["echo", "job.update", "a-b_c:d", "speech.transcribe"] {
        assert!(MethodTable::new()
            .try_method(ok, MethodPolicy::local(["a"]))
            .is_ok());
    }
    // A table cannot carry a `*` method, so the allowlist cannot grow a method wildcard from it.
    let t = MethodTable::new().method("echo", MethodPolicy::local(["a"]));
    assert!(!t.allowlist().permits("a", "anything"));
}

#[test]
#[should_panic(expected = "MethodTable::method")]
fn the_infallible_builder_panics_on_a_wildcard_method() {
    let _ = MethodTable::new().method("*", MethodPolicy::local(["a"]));
}

#[test]
fn a_device_scope_must_be_named_and_an_empty_one_admits_no_device() {
    for policy in [
        MethodPolicy::local(["a"]).and_remote(Vec::<String>::new()),
        MethodPolicy::remote(Vec::<String>::new()),
        MethodPolicy::local(["a"]).and_remote([] as [&str; 0]),
    ] {
        assert_eq!(
            MethodTable::new()
                .try_method("m", policy.clone())
                .unwrap_err(),
            TableError::NoDeviceScopes("m".into())
        );
    }
    // A local-only method needs no scope.
    assert!(MethodTable::new()
        .try_method("m", MethodPolicy::local(["a"]))
        .is_ok());
}

// ---- server-side executable check (CallContext::verify_peer_executable) ----------

/// Gates `owner` on the connecting process being the expected program, and reports the answer.
struct Gate {
    owner: HostExpectation,
    other: HostExpectation,
    empty: HostExpectation,
    refused: HostExpectation,
}

impl Handler for Gate {
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        _params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        let expect = match method {
            "owner" => &self.owner,
            "other" => &self.other,
            "empty" => &self.empty,
            _ => &self.refused,
        };
        match cx.verify_peer_executable(expect) {
            Ok(host) => Ok(json!({ "pid": host.pid })),
            Err(e) => Err(ServiceError::new(
                ERROR_FORBIDDEN,
                format!("owner only: {:?}", e.reason),
            )),
        }
    }
}

#[test]
fn a_handler_can_gate_a_method_on_the_connecting_executable_and_fails_closed() {
    let exe = std::env::current_exe().unwrap();
    // Some other file that exists: the expectation must not match this process.
    let elsewhere = std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .expect("the crate manifest exists");
    let table = MethodTable::new()
        .method("owner", MethodPolicy::local(["*"]))
        .method("other", MethodPolicy::local(["*"]))
        .method("empty", MethodPolicy::local(["*"]))
        .method("verifier", MethodPolicy::local(["*"]));
    let dir = tempfile::tempdir().unwrap();
    let suite = Suite::at(dir.path().join("suite")).unwrap();
    let cfg = ServiceConfig::new("gate", "test", 5, "test", Allowlist::new()).with_methods(&table);
    let gate = Arc::new(Gate {
        owner: HostExpectation::executable(&exe),
        other: HostExpectation::executable(elsewhere),
        empty: HostExpectation::default(),
        refused: HostExpectation::executable(&exe)
            .with_verifier(|_| Err("signer not accepted".to_string())),
    });
    let _host = host(&suite, cfg, gate).expect("host starts");
    let client = Client::connect(&suite, "gate", "app").unwrap();

    // This test process is the client, so its own executable passes and is named in the answer.
    let ok = client.call("owner", json!({})).unwrap();
    assert_eq!(ok["pid"], std::process::id());
    // A different program, no program at all, and a refusing verifier (the code-signature hook)
    // are all refused: nothing is assumed.
    for method in ["other", "empty", "verifier"] {
        let err = client.call(method, json!({})).unwrap_err();
        assert_eq!(err.code, ERROR_FORBIDDEN, "{method}");
    }
}
