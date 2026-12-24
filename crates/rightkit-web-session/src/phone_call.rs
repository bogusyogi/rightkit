//! A paired phone's `browser.*` requests.

use rightkit_device_link_core::phone_service::{BrowserCall, PhoneError, str_param};
use serde_json::Value;

use crate::Browser;

impl Browser {
    /// Runs `method` for a phone that passed the gate and the key check.
    pub fn phone_call(
        &self,
        call: &BrowserCall<'_>,
        method: &str,
        params: &Value,
    ) -> Result<Value, PhoneError> {
        match method {
            "browser.pending" => self.pending(),
            "browser.challenge" => {
                self.challenge(call.nonces, call.device_id, str_param(params, "id")?)
            }
            "browser.approve" => self.approve(
                call.admin_root,
                call.nonces,
                call.device_id,
                call.phone,
                params,
            ),
            "browser.deny" => self.deny(call.device_id, str_param(params, "id")?),
            "browser.sessions" => self.sessions(call.device_id),
            "browser.frame" => self.frame(
                call.device_id,
                str_param(params, "session")?,
                params.get("after_seq").and_then(Value::as_u64).unwrap_or(0),
            ),
            "browser.input" => self.input(
                call.device_id,
                str_param(params, "session")?,
                params.get("events").unwrap_or(&Value::Null),
            ),
            "browser.done" => self.done(call.device_id, str_param(params, "session")?),
            _ => Err(PhoneError::new("unknown_method", "unknown browser method")),
        }
    }
}
