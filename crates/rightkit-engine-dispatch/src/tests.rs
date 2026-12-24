//! Regression test for the second engine run: a brief delivered after the first check and before the attempt is written
//! must be answered as delivered, with no attempt recorded and nothing spawned. The fake store and host implement the
//! ports with made-up data and no real database or process; `brief_state_locked` is the only read that matters here.
use std::cell::Cell;
use std::path::{Path, PathBuf};

use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::Fail;
use serde_json::{json, Value};

use crate::child::EngineRecord;
use crate::commands::{dispatch, Dispatch};
use crate::port::{
    AttemptRead, AttemptStore, AttemptTxn, BatchEnvelope, BriefView, DispatchHost, NewAttempt,
    RunningRow,
};
use crate::protocol::DispatchAttempt;
use crate::EngineDef;

/// The brief is `issued` on the first read and `delivered` on every later one (a delivery lands in the window).
struct Host {
    reads: Cell<u32>,
}

impl DispatchHost for Host {
    fn load_brief(&self, _scope: &Scope, _request_id: &str) -> Result<Option<BriefView>, Fail> {
        let n = self.reads.get();
        self.reads.set(n + 1);
        let (state, deliveries) = if n == 0 {
            ("issued", Vec::new())
        } else {
            (
                "delivered",
                vec![json!({ "deliverable": "made-up-row", "request_id": "req-delivered-race" })],
            )
        };
        Ok(Some(BriefView {
            state: state.to_string(),
            document: json!({ "hook": "made-up hook" }),
            deliveries,
        }))
    }

    fn check_scope(&self, _scope: &Scope) -> Result<(), Fail> {
        Ok(())
    }

    fn check_brief(&self, _document: &Value) -> Result<Value, Fail> {
        unreachable!("no pre-flight runs without an installed engine")
    }

    fn gate_hook(&self, _: &Scope, _: &str, _: &str, _: &str) -> Result<Option<String>, Fail> {
        unreachable!("no text gate runs without an installed engine")
    }

    fn accept_batch(
        &self,
        _: &Scope,
        _: &str,
        _: &[BatchEnvelope],
        _: bool,
        _: &str,
    ) -> Result<Vec<Value>, Fail> {
        unreachable!("nothing is run, so nothing is accepted")
    }

    fn locate_engine(&self, _engine: &EngineDef) -> Result<PathBuf, String> {
        Err("no engine is installed in this test".to_string())
    }

    fn scratch_root(&self) -> &Path {
        Path::new("/nonexistent-made-up-scratch-root")
    }
}

/// One store whose every row set is empty and whose brief state, read under the write lock, is `delivered`.
struct Store;

struct Rows;

impl AttemptStore for Store {
    fn read(&self) -> Result<Box<dyn AttemptRead + '_>, Fail> {
        Ok(Box::new(Rows))
    }

    fn write(&self) -> Result<Box<dyn AttemptTxn + '_>, Fail> {
        Ok(Box::new(Rows))
    }
}

impl AttemptRead for Rows {
    fn attempt(&self, _attempt_id: i64) -> Result<Option<DispatchAttempt>, Fail> {
        Ok(None)
    }

    fn list(&self, _: &Scope, _: Option<&str>) -> Result<Vec<DispatchAttempt>, Fail> {
        Ok(Vec::new())
    }

    fn running(&self, _: &Scope, _: Option<&str>) -> Result<Vec<RunningRow>, Fail> {
        Ok(Vec::new())
    }

    fn latest_outcome(&self, _: &Scope, _: &str) -> Result<Option<String>, Fail> {
        Ok(None)
    }

    fn last_delivered(&self, _: &Scope, _: &str) -> Result<Option<DispatchAttempt>, Fail> {
        Ok(None)
    }
}

impl AttemptTxn for Rows {
    fn brief_state_locked(&self, _: &Scope, _: &str) -> Result<Option<String>, Fail> {
        Ok(Some("delivered".to_string()))
    }

    fn insert(&mut self, _row: &NewAttempt<'_>) -> Result<i64, Fail> {
        unreachable!("a delivered request records no attempt")
    }

    fn finish(&mut self, _: i64, _: &str, _: Option<i32>, _: &str, _: &Value) -> Result<(), Fail> {
        unreachable!("a delivered request finishes no attempt")
    }

    fn settle_if_running(&mut self, _: i64, _: &str, _: &str, _: &Value) -> Result<bool, Fail> {
        unreachable!("only a delivered request's leftovers are settled, and there are none")
    }

    fn record_engine(&mut self, _: i64, _: &EngineRecord) -> Result<bool, Fail> {
        unreachable!("nothing is spawned")
    }

    fn record_sweep(&mut self, _: i64, _: &str, _: &str, _: &str) -> Result<(), Fail> {
        unreachable!("no dead rows exist")
    }

    fn commit(self: Box<Self>) -> Result<(), Fail> {
        Ok(())
    }
}

#[test]
fn delivery_between_check_and_write_spawns_nothing() {
    let store = Store;
    let host = Host {
        reads: Cell::new(0),
    };
    let engines = [EngineDef {
        id: "made-up-engine",
        app: "Made Up App",
        exe: "made-up-engine-exe",
    }];
    let ctx = Dispatch {
        store: &store,
        host: &host,
        engines: &engines,
    };
    let input = json!({
        "scope": { "venture": "made-up-venture", "channel": "made-up-channel", "account": "made-up-account" },
        "request_id": "req-delivered-race",
        "engine": "made-up-engine",
        "project_dir": std::env::temp_dir(),
        "now": "2026-12-24T10:00:00Z",
    });

    let out =
        dispatch(&ctx, "dispatch.run", input).expect("a delivered request is a normal result");

    assert_eq!(out["outcome"], "delivered");
    assert_eq!(out["spawned"], false);
    assert_eq!(out["brief_state"], "delivered");
    assert_eq!(out["attempt"], Value::Null);
    assert_eq!(
        host.reads.get(),
        2,
        "the brief is read again under the write lock"
    );
}
