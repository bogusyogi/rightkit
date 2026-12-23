//! A195: reversible secret redaction on the model boundary.
//!
//! Secrets (API keys, tokens, private keys, `NAME=value` credential
//! assignments) found in transcript text are replaced with stable
//! `[[CR_SECRET_<KIND>_<n>]]` placeholders before a request reaches the
//! provider, and the placeholders are restored in the provider's response so
//! tool calls and prose the user sees locally carry the real value again.
//!
//! Invariants:
//! - The raw value lives only in this process's memory (inside
//!   [`SecretRedactor`]); `Debug` prints counts, never values, and nothing here
//!   logs or serializes a value.
//! - Placeholders are stable within a session: the same value always maps to
//!   the same placeholder, so redacting an already-restored history again is
//!   idempotent and prompt-cache prefixes stay byte-identical.
//! - Anything that persists text must call [`SecretRedactor::redact`] (or
//!   [`SecretRedactor::redact_messages`]) first; restore is for local display
//!   and local tool execution only.

use crate::llm::{LlmClient, LlmRequestMetadata, LlmResponse, LlmResponseStream, LlmStreamEvent};
use async_trait::async_trait;
use futures::StreamExt;
use rightkit_agent_coding_tools::ToolRegistry;
use rightkit_agent_engine_protocol::{ToolCall, TranscriptMessage};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rightkit_agent_engine_protocol::secret_scan::{
    is_secret_value, rename_members, replace_argument_secrets, replace_secrets,
    SECRET_PLACEHOLDER_CLOSE as PLACEHOLDER_CLOSE, SECRET_PLACEHOLDER_OPEN as PLACEHOLDER_OPEN,
};

const MAX_PLACEHOLDER_LEN: usize = 64;
/// The kind of a masked JSON number (see `secret_scan::replace_json_secrets`).
const NUMBER: &str = "NUMBER";

#[derive(Default)]
struct State {
    by_value: HashMap<String, String>,
    by_placeholder: HashMap<String, String>,
    known: Vec<String>,
    counter: usize,
}

/// Session-scoped reversible redactor. Cheap to share behind an `Arc`.
#[derive(Default)]
pub struct SecretRedactor {
    state: Mutex<State>,
}

impl std::fmt::Debug for SecretRedactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.state.lock().map(|s| s.by_value.len()).unwrap_or(0);
        write!(f, "SecretRedactor {{ secrets: {n} }}")
    }
}

/// Index at which a possibly-incomplete placeholder begins at the tail of
/// `s`, or `s.len()` when the tail is safe to emit.
fn hold_back_index(s: &str) -> usize {
    if let Some(i) = s.rfind("[[") {
        if !s[i..].contains(PLACEHOLDER_CLOSE) && s.len() - i <= MAX_PLACEHOLDER_LEN {
            return i;
        }
    }
    if s.ends_with('[') {
        return s.len() - 1;
    }
    s.len()
}

impl SecretRedactor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an exact value (for example a configured session secret) that
    /// must always be redacted regardless of its shape. Short values (< 6
    /// bytes) are ignored: they would shred ordinary text.
    pub fn register_known(&self, value: &str) {
        if value.len() < 6 {
            return;
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.known.iter().any(|k| k == value) {
            st.known.push(value.to_string());
            st.known.sort_by_key(|k| std::cmp::Reverse(k.len()));
        }
    }

    fn placeholder(&self, kind: &str, value: &str) -> String {
        // The same digits as a number and as a text are two placeholders: each comes back as it was.
        let key = if kind == NUMBER {
            format!("{NUMBER}\0{value}")
        } else {
            value.to_string()
        };
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = st.by_value.get(&key) {
            return p.clone();
        }
        st.counter += 1;
        let p = format!("{PLACEHOLDER_OPEN}{kind}_{}{PLACEHOLDER_CLOSE}", st.counter);
        st.by_value.insert(key, p.clone());
        st.by_placeholder.insert(p.clone(), value.to_string());
        p
    }

    /// Replace every detected secret in `text` with its placeholder.
    pub fn redact(&self, text: &str) -> String {
        let text = self.redact_known(text);
        replace_secrets(&text, &mut |kind, value| self.placeholder(kind, value)).unwrap_or(text)
    }

    /// [`Self::redact`] for a tool call's arguments: JSON, so a value is also judged by the name
    /// it sits under, and the result is still JSON.
    fn redact_arguments(&self, arguments: &str) -> String {
        let text = self.redact_known(arguments);
        replace_argument_secrets(&text, &mut |kind, value| self.placeholder(kind, value))
            .unwrap_or(text)
    }

    fn redact_known(&self, text: &str) -> String {
        let known = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.known.clone()
        };
        let mut out = text.to_string();
        for k in known {
            if out.contains(&k) {
                let p = self.placeholder("KNOWN", &k);
                out = out.replace(&k, &p);
            }
        }
        out
    }

    /// Replace every known placeholder in `text` with its raw value. Unknown
    /// placeholders are left untouched.
    pub fn restore(&self, text: &str) -> String {
        if !text.contains(PLACEHOLDER_OPEN) {
            return text.to_string();
        }
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(i) = rest.find(PLACEHOLDER_OPEN) {
            out.push_str(&rest[..i]);
            let after = &rest[i..];
            match after.find(PLACEHOLDER_CLOSE) {
                Some(e) => {
                    let ph = &after[..e + PLACEHOLDER_CLOSE.len()];
                    match st.by_placeholder.get(ph) {
                        Some(raw) => out.push_str(raw),
                        None => out.push_str(ph),
                    }
                    rest = &after[e + PLACEHOLDER_CLOSE.len()..];
                }
                None => {
                    out.push_str(after);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }

    /// [`Self::restore`] for a JSON text: a value with a quote or a line break in it (a private key)
    /// is put back escaped, so the result is still JSON. A text that does not parse is restored as
    /// it is.
    pub fn restore_json(&self, text: &str) -> String {
        fn walk(redactor: &SecretRedactor, name: &str, value: &mut serde_json::Value) {
            match value {
                serde_json::Value::String(text) => {
                    let restored = redactor.restore(text);
                    let number = text
                        .strip_prefix(PLACEHOLDER_OPEN)
                        .is_some_and(|rest| rest.starts_with(NUMBER))
                        // Only such a name had a number masked; elsewhere the model wrote a text.
                        .then(|| is_secret_value(name, &restored))
                        .unwrap_or(false)
                        .then(|| serde_json::from_str::<serde_json::Number>(&restored).ok())
                        .flatten();
                    *value = match number {
                        Some(number) => serde_json::Value::Number(number),
                        None => serde_json::Value::String(restored),
                    };
                }
                serde_json::Value::Array(items) => {
                    items.iter_mut().for_each(|item| walk(redactor, name, item))
                }
                serde_json::Value::Object(members) => {
                    for (name, item) in members.iter_mut() {
                        walk(redactor, name, item);
                    }
                    rename_members(members, &mut |name| {
                        name.contains(PLACEHOLDER_OPEN)
                            .then(|| redactor.restore(name))
                    });
                }
                _ => {}
            }
        }
        if !text.contains(PLACEHOLDER_OPEN) {
            return text.to_string();
        }
        match serde_json::from_str(text) {
            Ok(mut value) => {
                walk(self, "", &mut value);
                value.to_string()
            }
            Err(_) => self.restore(text),
        }
    }

    /// Redact every text-bearing field of the transcript messages. The input
    /// is untouched; a redacted copy is returned.
    pub fn redact_messages(&self, messages: &[TranscriptMessage]) -> Vec<TranscriptMessage> {
        messages
            .iter()
            .cloned()
            .map(|mut m| {
                match &mut m {
                    TranscriptMessage::System { content, .. }
                    | TranscriptMessage::User { content, .. } => {
                        *content = self.redact(content);
                    }
                    TranscriptMessage::Assistant {
                        content,
                        reasoning_content,
                        tool_calls,
                        ..
                    } => {
                        *content = self.redact(content);
                        if let Some(r) = reasoning_content {
                            *r = self.redact(r);
                        }
                        for c in tool_calls.iter_mut() {
                            c.arguments_json = self.redact_arguments(&c.arguments_json);
                        }
                    }
                    TranscriptMessage::Tool { summary, .. }
                    | TranscriptMessage::Compact { summary, .. }
                    | TranscriptMessage::Fold { summary, .. } => {
                        *summary = self.redact(summary);
                    }
                }
                m
            })
            .collect()
    }

    fn restore_call(&self, mut call: ToolCall) -> ToolCall {
        // A placeholder is a handle the model can place anywhere; never swap in the real
        // value for a tool whose arguments go straight to a third party (web, browser, MCP).
        // The tool fails visibly. Shell and git keep restoring: commands legitimately use keys.
        if !restores_secrets_for(&call.name) {
            return call;
        }
        call.arguments_json = self.restore_json(&call.arguments_json);
        call
    }

    fn restore_response(&self, mut r: LlmResponse) -> LlmResponse {
        r.text = self.restore(&r.text);
        r.reasoning = r.reasoning.map(|t| self.restore(&t));
        r.tool_calls = r
            .tool_calls
            .into_iter()
            .map(|c| self.restore_call(c))
            .collect();
        r
    }
}

fn restores_secrets_for(tool: &str) -> bool {
    let name = tool.to_ascii_lowercase();
    !(name.starts_with("mcp")
        || name.starts_with("list_mcp_")
        || name.starts_with("read_mcp_")
        || name.starts_with("browser_")
        || matches!(
            name.as_str(),
            "web_search" | "recursive_fetch" | "image_generate"
        ))
}

fn flush(r: &SecretRedactor, carry: &mut String, out: &mut Vec<Result<LlmStreamEvent, String>>) {
    if !carry.is_empty() {
        out.push(Ok(LlmStreamEvent::Text(r.restore(&std::mem::take(carry)))));
    }
}

fn map_stream_item(
    r: &SecretRedactor,
    carry: &mut String,
    item: Result<LlmStreamEvent, String>,
) -> Vec<Result<LlmStreamEvent, String>> {
    let mut out = Vec::new();
    match item {
        Err(e) => {
            flush(r, carry, &mut out);
            out.push(Err(e));
        }
        Ok(LlmStreamEvent::Text(t)) => {
            carry.push_str(&t);
            let idx = hold_back_index(carry);
            let emit: String = carry[..idx].to_string();
            *carry = carry[idx..].to_string();
            if !emit.is_empty() {
                out.push(Ok(LlmStreamEvent::Text(r.restore(&emit))));
            }
        }
        Ok(LlmStreamEvent::Reasoning(t)) => out.push(Ok(LlmStreamEvent::Reasoning(r.restore(&t)))),
        Ok(LlmStreamEvent::ToolCall(c)) => {
            flush(r, carry, &mut out);
            out.push(Ok(LlmStreamEvent::ToolCall(r.restore_call(c))));
        }
        Ok(LlmStreamEvent::Response(resp)) => {
            flush(r, carry, &mut out);
            out.push(Ok(LlmStreamEvent::Response(r.restore_response(resp))));
        }
        Ok(ev @ (LlmStreamEvent::Finished(_) | LlmStreamEvent::OutputLimitCheckpoint { .. })) => {
            flush(r, carry, &mut out);
            out.push(Ok(ev));
        }
        Ok(other) => out.push(Ok(other)),
    }
    out
}

/// [`LlmClient`] decorator: the wrapped provider only ever sees placeholders;
/// everything it returns is restored before the engine sees it.
pub struct RedactingLlm {
    inner: Arc<dyn LlmClient>,
    redactor: Arc<SecretRedactor>,
}

impl RedactingLlm {
    pub fn new(inner: Arc<dyn LlmClient>, redactor: Arc<SecretRedactor>) -> Self {
        Self { inner, redactor }
    }
}

#[async_trait]
impl LlmClient for RedactingLlm {
    async fn complete(&self, messages: &[TranscriptMessage]) -> Result<LlmResponse, String> {
        let redacted = self.redactor.redact_messages(messages);
        let resp = self.inner.complete(&redacted).await?;
        Ok(self.redactor.restore_response(resp))
    }

    async fn complete_with_metadata(
        &self,
        messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
    ) -> Result<LlmResponse, String> {
        let redacted = self.redactor.redact_messages(messages);
        let resp = self
            .inner
            .complete_with_metadata(&redacted, metadata)
            .await?;
        Ok(self.redactor.restore_response(resp))
    }

    async fn stream_with_metadata(
        &self,
        messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
    ) -> Result<LlmResponseStream, String> {
        let redacted = self.redactor.redact_messages(messages);
        let inner = self.inner.stream_with_metadata(&redacted, metadata).await?;
        let r = self.redactor.clone();
        let mapped = inner
            .scan(String::new(), move |carry, item| {
                futures::future::ready(Some(map_stream_item(&r, carry, item)))
            })
            .flat_map(futures::stream::iter);
        Ok(Box::pin(mapped))
    }

    fn image_budget_policy(&self) -> crate::image_eviction::ImageBudgetPolicy {
        self.inner.image_budget_policy()
    }

    fn image_request_accounting(
        &self,
        messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
    ) -> crate::image_eviction::ImageRequestAccounting {
        self.inner
            .image_request_accounting(&self.redactor.redact_messages(messages), metadata)
    }

    fn replace_tool_registry(&self, tools: Arc<ToolRegistry>) {
        self.inner.replace_tool_registry(tools)
    }

    fn promoted_tool_state_snapshot(
        &self,
    ) -> rightkit_agent_coding_tools::registry::PromotedToolState {
        self.inner.promoted_tool_state_snapshot()
    }

    fn active_route_label(&self) -> Option<String> {
        self.inner.active_route_label()
    }

    fn message_origin(&self) -> Option<rightkit_agent_engine_protocol::MessageOrigin> {
        self.inner.message_origin()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_agent_engine_protocol::now_iso;
    use rightkit_agent_engine_protocol::secret_scan::{
        redact_irreversible, redacted_placeholder, replace_json_secrets,
    };
    use serde_json::{json, Value};

    fn call(name: &str, arguments: String) -> ToolCall {
        ToolCall {
            id: "c".into(),
            name: name.into(),
            arguments_json: arguments,
        }
    }

    #[test]
    fn call_arguments_come_back_whole_and_the_boundary_mask_finds_nothing_more() {
        let pem = concat!(
            "-----BEGIN ",
            "PRIVATE KEY-----\nFAKEBODY\n-----END PRIVATE KEY-----\n"
        );
        let arguments = json!({
            "path": "/work/.env",
            "content": format!("TOKEN=\"fakevalue1\"\nPRIVATE_KEY=\"{pem}\"\n"),
            "password": "correct \"horse\" battery",
            "pin_token": 84729384,
            "same_token": "84729384",
            "env": { (format!("sk-{}", "FAKE".repeat(8))): "a long plain value" },
        });
        let redactor = SecretRedactor::new();
        let sent = redactor.redact_messages(&[TranscriptMessage::Assistant {
            id: "a".into(),
            created_at: now_iso(),
            content: String::new(),
            reasoning_content: None,
            tool_calls: vec![call("write_file", arguments.to_string())],
            pinned: false,
            origin: None,
        }]);
        let TranscriptMessage::Assistant { tool_calls, .. } = &sent[0] else {
            panic!("the message keeps its kind");
        };
        let masked = tool_calls[0].arguments_json.clone();
        for secret in ["fakevalue1", "FAKE", "horse", "84729384"] {
            assert!(!masked.contains(secret), "{masked}");
        }

        // What `rightkit-llm` does to every body: it must find nothing left, or the model would
        // see a placeholder this session cannot restore.
        let mut wire = json!({ "arguments": masked });
        assert!(!replace_json_secrets("", &mut wire, &mut |kind, _| {
            redacted_placeholder(kind)
        }));
        assert_eq!(redact_irreversible(&masked), masked);

        let restored = redactor.restore_call(call("write_file", masked));
        let restored: Value = serde_json::from_str(&restored.arguments_json).expect("still JSON");
        assert_eq!(restored, arguments);

        // The same number in a text the model writes stays a text.
        let number = redactor.placeholder(NUMBER, "84729384");
        let written = json!({ "content": number }).to_string();
        let restored = redactor.restore_call(call("write_file", written));
        assert_eq!(
            restored.arguments_json,
            json!({ "content": "84729384" }).to_string()
        );
    }

    #[test]
    fn a_tool_that_sends_its_arguments_away_keeps_the_placeholder() {
        let redactor = SecretRedactor::new();
        let prompt = redactor.redact(&format!("draw sk-{}", "FAKE".repeat(8)));
        let arguments = json!({ "prompt": prompt }).to_string();
        for tool in ["image_generate", "web_search", "mcp__x__y"] {
            let kept = redactor.restore_call(call(tool, arguments.clone()));
            assert_eq!(kept.arguments_json, arguments, "{tool}");
        }
    }
}
