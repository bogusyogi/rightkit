//! Context binding and receipts for a runtime that has no context route: the decision is taken
//! once per process, every receipt names it, and nothing is delivered or written.

use std::ffi::{c_char, CStr, CString};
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

    /// [`Self::binding_json`] as an owned C string; null if it cannot be one.
    pub fn binding_c_string(&self) -> *mut c_char {
        into_c_string(self.binding_json())
    }

    /// The receipt for a C caller, as an owned C string. A null `request_id` or any argument that is
    /// not UTF-8 answers the error receipt with `invalid`.
    ///
    /// # Safety
    /// Each pointer must be null or a valid NUL-terminated C string.
    pub unsafe fn receipt_c_string(
        &self,
        request_id: *const c_char,
        agent_id: *const c_char,
        expected_binding_id: *const c_char,
        invalid: &str,
    ) -> *mut c_char {
        // SAFETY: the caller's contract for each pointer is the one documented on this function.
        let (request, agent, expected) = unsafe {
            (
                optional_text(request_id),
                optional_text(agent_id),
                optional_text(expected_binding_id),
            )
        };
        let (Ok(Some(request)), Ok(agent), Ok(expected)) = (request, agent, expected) else {
            return into_c_string(self.receipt_error_json(invalid));
        };
        into_c_string(self.receipt_json(&request, agent.as_deref(), expected.as_deref()))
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

fn into_c_string(json: String) -> *mut c_char {
    CString::new(json).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// Reads a C string that may be null. `Err` means it was not valid UTF-8.
///
/// # Safety
/// `pointer` must be null or a valid NUL-terminated C string.
unsafe fn optional_text(pointer: *const c_char) -> Result<Option<String>, ()> {
    if pointer.is_null() {
        return Ok(None);
    }
    // SAFETY: the pointer is non-null and the caller guarantees a valid NUL-terminated string.
    let text = unsafe { CStr::from_ptr(pointer) };
    text.to_str()
        .map(|value| Some(value.to_owned()))
        .map_err(|_| ())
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
