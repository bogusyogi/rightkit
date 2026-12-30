//! 0.2.1: the dispatcher's error frame carries `retryable` only when it is configured to.

use std::io::{BufReader, Cursor};
use std::sync::{Arc, Mutex};

use crate::{serve, CommandSet, Dispatcher, JobError, JobResult, Sink};
use serde_json::Value;

#[derive(Clone, Default)]
struct SharedBuf(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for SharedBuf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Fails;
impl CommandSet for Fails {
    fn methods(&self) -> Vec<String> {
        vec!["fail".into()]
    }
    fn call(&self, _: &str, _: &Value, _: bool, _: &Sink) -> JobResult<Value> {
        Err(JobError::retryable("later", "try again"))
    }
}

#[test]
fn dispatcher_error_retryable_is_optional() {
    for include in [true, false] {
        let d = Dispatcher::new("t", "1")
            .with(Arc::new(Fails))
            .with_error_retryable(include);
        let out = SharedBuf::default();
        serve(
            Arc::new(d),
            BufReader::new(Cursor::new(
                r#"{"type":"request","id":1,"method":"fail","params":{}}"#,
            )),
            out.clone(),
            false,
        )
        .unwrap();
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        let resp: Value = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .find(|f| f["type"] == "response")
            .unwrap();
        assert_eq!(resp["error"].get("retryable").is_some(), include, "{resp}");
        assert_eq!(resp["error"]["code"], "later");
    }
}
