//! Context binding and receipts for a runtime that has no context route: the decision is taken
//! once per process, every receipt names it, and nothing is delivered or written.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

/// The host's context contract and the one binding of this runtime epoch (the life of this
/// process). One per process, in a `static`.
pub struct ContextOff {
    binding_schema: &'static str,
    receipt_schema: &'static str,
    state: &'static str,
    reason: &'static str,
    binding_id: OnceLock<String>,
    decisions: AtomicU32,
}

impl ContextOff {
    /// `binding_schema` and `receipt_schema` name the two JSON documents, `state` is one of the
    /// context contract's states and `reason` says why context is off.
    pub const fn new(
        binding_schema: &'static str,
        receipt_schema: &'static str,
        state: &'static str,
        reason: &'static str,
    ) -> Self {
        Self {
            binding_schema,
            receipt_schema,
            state,
            reason,
            binding_id: OnceLock::new(),
            decisions: AtomicU32::new(0),
        }
    }

    fn binding_id(&self) -> &str {
        self.binding_id.get_or_init(|| {
            self.decisions.fetch_add(1, Ordering::SeqCst);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            format!("mobile-context-{nanos:x}-{:x}", std::process::id())
        })
    }

    /// The binding as JSON (`bindingId`, `state`, `reason`, `path`, `decisions`), taking the
    /// decision the first time.
    pub fn binding_json(&self) -> String {
        let id = self.binding_id();
        format!(
            "{{\"schema\":{},\"bindingId\":{},\"state\":{},\"reason\":{},\"path\":\"none\",\"decisions\":{}}}",
            json_string(self.binding_schema),
            json_string(id),
            json_string(self.state),
            json_string(self.reason),
            self.decisions.load(Ordering::SeqCst)
        )
    }

    /// The receipt of one request. `accepted` is false when `expected_binding_id` is given and
    /// is not this epoch's binding.
    pub fn receipt_json(
        &self,
        request_id: &str,
        agent_id: Option<&str>,
        expected_binding_id: Option<&str>,
    ) -> String {
        let id = self.binding_id();
        let accepted = expected_binding_id.is_none_or(|expected| expected == id);
        format!(
            "{{\"schema\":{},\"requestId\":{},\"agentId\":{},\"bindingId\":{},\"accepted\":{},\"state\":{},\"reason\":{},\"delivered\":false,\"deliveryReceipt\":\"none\"}}",
            json_string(self.receipt_schema),
            json_string(request_id),
            agent_id.map_or_else(|| "null".to_string(), json_string),
            json_string(id),
            accepted,
            json_string(self.state),
            json_string(self.reason)
        )
    }

    /// The receipt document that refuses a call, with `error` as its reason.
    pub fn receipt_error_json(&self, error: &str) -> String {
        format!(
            "{{\"schema\":{},\"error\":{}}}",
            json_string(self.receipt_schema),
            json_string(error)
        )
    }
}

fn json_string(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                quoted.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}
