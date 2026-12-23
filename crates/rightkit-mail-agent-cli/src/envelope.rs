//! Error envelope, exit codes and the mapping from transport and gate
//! failures to the client's stable error codes. `product` is the host's product name.

use rightkit_daemon::{
    ServiceError, ERROR_CONNECTION_CLOSED, ERROR_HOST_HANDOFF, ERROR_NOT_ALLOWED, ERROR_TIMEOUT,
    ERROR_UNAVAILABLE,
};
use serde_json::{json, Value};

/// A failure the client reports as `{"error":{"code","message"}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError {
    pub code: &'static str,
    pub message: String,
    /// A fixed reason code from the app (`approval_denied`, `send_failed`).
    pub reason: Option<&'static str>,
}

impl EngineError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        EngineError {
            code,
            message: message.into(),
            reason: None,
        }
    }
    pub fn bad_usage(message: impl Into<String>) -> Self {
        Self::new("bad_usage", message)
    }
    pub fn internal() -> Self {
        Self::new("internal", "Internal error.")
    }
    pub fn not_paired(product: &str) -> Self {
        Self::new(
            "not_paired",
            format!(
                "This engine is not paired with {product}. Pair it in {product} Settings, Agents."
            ),
        )
    }
    /// 2 for bad usage, 1 for every other refusal.
    pub fn exit_code(&self) -> i32 {
        if self.code == "bad_usage" {
            2
        } else {
            1
        }
    }
    pub fn to_json(&self) -> Value {
        let mut err = json!({"code": self.code, "message": self.message});
        if let Some(r) = self.reason {
            err["reason"] = json!(r);
        }
        json!({ "error": err })
    }
}

/// Gate codes the client passes through unchanged.
const GATE_CODES: [&str; 15] = [
    "unauthorised",
    "app_locked",
    "forbidden_profile",
    "account_not_allowed",
    "not_implemented",
    "bad_request",
    "draft_failed",
    "mutation_failed",
    "attachment_failed",
    "rate_limited",
    "approval_denied",
    "draft_changed",
    "send_failed",
    "trash_failed",
    "internal",
];

/// Reason codes the app attaches to `approval_denied`, `send_failed` and
/// `trash_failed`. Any other text is dropped, so a reply cannot smuggle free
/// text through them.
const REASONS: [&str; 12] = [
    "user",
    "timeout",
    "unknown_outcome",
    "no_credentials",
    "fetch_failed",
    "not_permitted",
    "gmail_error",
    "write_failed",
    "blocked",
    "scan_incomplete",
    "busy",
    "thread_missing",
];

fn fixed_message(code: &str, product: &str) -> String {
    let text = match code {
        "unauthorised" => "Unknown or revoked pairing key.",
        "app_locked" => return format!("{product} is locked."),
        "forbidden_profile" => "This agent's profile does not allow that method.",
        "account_not_allowed" => "This agent may not use that account.",
        "not_implemented" => "That method is not available yet.",
        "draft_failed" => {
            "The draft could not be created. Check your Drafts folder before trying again."
        }
        "rate_limited" => "Too many requests. Try again later.",
        "mutation_failed" => {
            "The change did not finish and may be partly applied on the mail server. The next sync shows the real state; check before trying again."
        }
        "attachment_failed" => "The attachment could not be exported.",
        "approval_denied" => "The user did not approve this request.",
        "draft_changed" => "The draft changed after the user saw it. Nothing was sent.",
        "send_failed" => "The send did not complete. Check the Sent folder before trying again.",
        "trash_failed" => "The move to Trash did not complete. Check Trash before trying again.",
        _ => "Internal error.",
    };
    text.to_string()
}

/// The app answers every gate refusal as `{"error":{"code","message"}}` in
/// the transport's success slot. A result never has `error` as its only key.
pub fn map_gate_value(v: Value, product: &str) -> Result<Value, EngineError> {
    let Some(obj) = v.as_object() else {
        return Err(EngineError::internal());
    };
    if obj.len() == 1 {
        if let Some(err) = obj.get("error") {
            let code = err.get("code").and_then(Value::as_str).unwrap_or("");
            let Some(&known) = GATE_CODES.iter().find(|c| **c == code) else {
                return Err(EngineError::internal());
            };
            // bad_request and rate_limited text is a fixed sentence from the
            // app (a validation message, or which cap was reached); cap it.
            let message = if known == "bad_request" || known == "rate_limited" {
                err.get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        if known == "rate_limited" {
                            fixed_message(known, product)
                        } else {
                            "Bad request.".to_string()
                        }
                    })
                    .chars()
                    .take(200)
                    .collect()
            } else {
                fixed_message(known, product)
            };
            let mut e = EngineError::new(known, message);
            e.reason = err
                .get("reason")
                .and_then(Value::as_str)
                .and_then(|r| REASONS.iter().find(|k| **k == r).copied());
            return Err(e);
        }
    }
    Ok(v)
}

/// No host record, an unreachable endpoint, a dropped connection or a host
/// handing off all mean the app is not there to answer.
pub fn is_app_not_running(e: &ServiceError) -> bool {
    [
        ERROR_UNAVAILABLE,
        ERROR_CONNECTION_CLOSED,
        ERROR_HOST_HANDOFF,
    ]
    .contains(&e.code.as_str())
}

/// Transport failure to client error code.
pub fn map_service_error(e: &ServiceError, product: &str) -> EngineError {
    if is_app_not_running(e) {
        return EngineError::new(
            "app_not_running",
            format!("{product} is not running. Start it and try again."),
        );
    }
    match e.code.as_str() {
        c if c == ERROR_NOT_ALLOWED => EngineError::new("bad_request", "Method not allowed."),
        c if c == ERROR_TIMEOUT => {
            EngineError::new("internal", format!("{product} did not answer in time."))
        }
        _ => EngineError::internal(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRODUCT: &str = "ExampleMail";

    #[test]
    fn exit_codes_and_shape() {
        let e = EngineError::bad_usage("x");
        assert_eq!(e.exit_code(), 2);
        assert_eq!(e.to_json()["error"]["code"], "bad_usage");
        assert_eq!(EngineError::not_paired(PRODUCT).exit_code(), 1);
    }

    #[test]
    fn gate_errors_map_to_codes() {
        for code in GATE_CODES {
            let v = json!({"error": {"code": code, "message": "anything"}});
            let e = map_gate_value(v, PRODUCT).unwrap_err();
            assert_eq!(e.code, code);
            if code != "bad_request" && code != "rate_limited" {
                assert_eq!(e.message, fixed_message(code, PRODUCT));
            }
        }
    }

    #[test]
    fn unknown_gate_code_is_internal_and_results_pass_through() {
        let v = json!({"error": {"code": "weird", "message": "Bearer abc"}});
        let e = map_gate_value(v, PRODUCT).unwrap_err();
        assert_eq!(e.code, "internal");
        assert!(!e.message.contains("Bearer"));
        let ok = json!({"accounts": []});
        assert_eq!(map_gate_value(ok.clone(), PRODUCT).unwrap(), ok);
        let e = map_gate_value(json!([1]), PRODUCT).unwrap_err();
        assert_eq!(e.code, "internal");
    }

    #[test]
    fn transport_errors_map() {
        let c = |code: &str| map_service_error(&ServiceError::new(code, "detail"), PRODUCT).code;
        assert_eq!(c("service_unavailable"), "app_not_running");
        assert_eq!(c("connection_closed"), "app_not_running");
        assert_eq!(c("request_not_allowed"), "bad_request");
        assert_eq!(c("request_timeout"), "internal");
        assert_eq!(c("io"), "internal");
    }
}
