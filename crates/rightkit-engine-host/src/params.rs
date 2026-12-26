//! Reading a method's params and shaping its reply, with the failures a method table answers.

use rightkit_job_queue::JobError;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

/// Why a method refused, mapped to its error code.
pub enum Failure {
    /// `invalid_params`.
    Params(String),
    /// `command_failed`.
    Engine(String),
    /// `response_too_large`.
    TooLarge(String),
    /// The given code.
    Coded(&'static str, String),
}

impl From<Failure> for JobError {
    fn from(failure: Failure) -> JobError {
        match failure {
            Failure::Params(message) => JobError::new("invalid_params", message),
            Failure::Engine(message) => JobError::new("command_failed", message),
            Failure::TooLarge(message) => JobError::new("response_too_large", message),
            Failure::Coded(code, message) => JobError::new(code, message),
        }
    }
}

pub type Reply = Result<Value, Failure>;

/// A required param; a missing or null one is refused.
pub fn req<T: DeserializeOwned>(params: &Value, key: &str) -> Result<T, Failure> {
    match params.get(key) {
        None | Some(Value::Null) => Err(Failure::Params(format!("missing param `{key}`"))),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|e| Failure::Params(format!("bad param `{key}`: {e}"))),
    }
}

/// An optional param; missing and null are `None`.
pub fn opt<T: DeserializeOwned>(params: &Value, key: &str) -> Result<Option<T>, Failure> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone())
            .map(Some)
            .map_err(|e| Failure::Params(format!("bad param `{key}`: {e}"))),
    }
}

/// A `(message, code)` error as a coded failure.
pub fn coded((message, code): (String, &'static str)) -> Failure {
    Failure::Coded(code, message)
}

/// A command's `Result` as a reply.
pub fn out<T: Serialize>(result: Result<T, String>) -> Reply {
    plain(result.map_err(Failure::Engine)?)
}

/// A value as a reply.
pub fn plain<T: Serialize>(value: T) -> Reply {
    serde_json::to_value(value).map_err(|e| Failure::Engine(e.to_string()))
}

/// The answer to [`INIT_METHOD`](crate::wire::INIT_METHOD): its params are an object or absent.
pub fn init(params: &Value) -> Reply {
    match params {
        Value::Object(_) | Value::Null => Ok(serde_json::json!({})),
        _ => Err(Failure::Params("params must be a JSON object".into())),
    }
}

#[cfg(test)]
mod init_tests {
    use super::*;

    #[test]
    fn init_takes_an_object_or_nothing() {
        for params in [Value::Null, serde_json::json!({ "a": 1 })] {
            assert!(matches!(init(&params), Ok(reply) if reply == serde_json::json!({})));
        }
        for params in [serde_json::json!([]), serde_json::json!("x")] {
            assert!(matches!(init(&params), Err(Failure::Params(_))));
        }
    }
}
