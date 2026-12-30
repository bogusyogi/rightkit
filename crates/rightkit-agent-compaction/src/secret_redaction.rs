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
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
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
    scanned: Scanned,
}

/// A text by a hash keyed with this process's own random keys, its length, and whether it was
/// scanned as tool-call arguments.
type TextKey = (u64, usize, bool);

/// What a scan left in place of a text; `None` when it found nothing to replace.
type ScanResult = Option<Arc<str>>;

/// Scan results by text. Every request carries the whole history, and finding secrets reads every
/// byte of it, so without this each request scans again all that the one before it scanned.
/// Holds at most two generations of [`SCANNED_TEXTS`] texts and [`SCANNED_BYTES`] of results; a
/// result used again moves to the newer one.
#[derive(Default)]
struct Scanned {
    keys: RandomState,
    young: HashMap<TextKey, ScanResult>,
    young_bytes: usize,
    old: HashMap<TextKey, ScanResult>,
}

const SCANNED_TEXTS: usize = 65_536;
const SCANNED_BYTES: usize = 4 * 1024 * 1024;

impl Scanned {
    fn get(&mut self, key: &TextKey) -> Option<ScanResult> {
        if let Some(result) = self.young.get(key) {
            return Some(result.clone());
        }
        let result = self.old.remove(key)?;
        self.insert(*key, result.clone());
        Some(result)
    }

    fn insert(&mut self, key: TextKey, result: ScanResult) {
        if self.young.len() >= SCANNED_TEXTS || self.young_bytes >= SCANNED_BYTES {
            self.old = std::mem::take(&mut self.young);
            self.young_bytes = 0;
        }
        self.young_bytes += result.as_ref().map_or(0, |text| text.len());
        self.young.insert(key, result);
    }

    fn clear(&mut self) {
        self.young.clear();
        self.young_bytes = 0;
        self.old.clear();
    }
}

static LIVE: std::sync::LazyLock<Mutex<HashMap<String, std::sync::Weak<SecretRedactor>>>> =
    std::sync::LazyLock::new(Default::default);

/// The payload of one event as its session's log should keep it: each secret under the placeholder
/// the provider was sent, so a session continued from the log sends the same history. The store's
/// own one-way mask runs after this and leaves placeholders as they are. A payload of a session
/// with no live redactor, or of a partial reply, is returned unchanged.
pub fn mask_for_log(payload: &str) -> Cow<'_, str> {
    let Ok(mut event) = serde_json::from_str::<serde_json::Value>(payload) else {
        return Cow::Borrowed(payload);
    };
    let text_of = |name: &str| event.get(name).and_then(serde_json::Value::as_str);
    if text_of("type").is_some_and(|kind| kind.ends_with("Delta")) {
        return Cow::Borrowed(payload);
    }
    let Some(redactor) = text_of("sessionId").and_then(|id| {
        LIVE.lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .and_then(std::sync::Weak::upgrade)
    }) else {
        return Cow::Borrowed(payload);
    };
    if redactor.mask_logged("", &mut event) {
        Cow::Owned(event.to_string())
    } else {
        Cow::Borrowed(payload)
    }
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

    /// The redactor of a live session, which the writer of its log finds by the session's id
    /// (see [`mask_for_log`]). It numbers from a random place: a continued session has its earlier
    /// placeholders in its history, and a new secret must not take one of their names.
    pub fn for_session(session_id: &str) -> Arc<Self> {
        let redactor = Arc::new(Self::new());
        let base = RandomState::new().hash_one(session_id) % 900_000 + 100_000;
        redactor
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .counter = base as usize;
        let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        live.retain(|_, redactor| redactor.strong_count() > 0);
        live.insert(session_id.to_string(), Arc::downgrade(&redactor));
        redactor
    }

    /// Every text of a logged event with this session's placeholders, as a request carries them.
    fn mask_logged(&self, name: &str, value: &mut serde_json::Value) -> bool {
        match value {
            // Sealed provider blocks are returned as they came, or not at all.
            _ if name == "nativeReasoning" => false,
            serde_json::Value::String(text) => {
                let arguments = matches!(name, "arguments" | "argumentsJson");
                match self.scan_once(text, arguments) {
                    Some(masked) => {
                        *text = masked.to_string();
                        true
                    }
                    None => false,
                }
            }
            serde_json::Value::Array(items) => items.iter_mut().fold(false, |changed, item| {
                self.mask_logged(name, item) | changed
            }),
            serde_json::Value::Object(members) => {
                members.iter_mut().fold(false, |changed, (name, item)| {
                    self.mask_logged(name, item) | changed
                })
            }
            _ => false,
        }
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
            // A text found clean before may hold this value.
            st.scanned.clear();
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
        self.scan(text, false).unwrap_or_else(|| text.to_string())
    }

    /// `text` with its secrets replaced, or `None` when it has none. `arguments` are a tool
    /// call's: JSON, so a value is also judged by the name it sits under, and the result is still
    /// JSON.
    fn scan(&self, text: &str, arguments: bool) -> Option<String> {
        let known = self.redact_known(text);
        let replace = &mut |kind: &'static str, value: &str| self.placeholder(kind, value);
        let replaced = if arguments {
            replace_argument_secrets(&known, replace)
        } else {
            replace_secrets(&known, replace)
        };
        replaced.or_else(|| (known != text).then_some(known))
    }

    /// [`Self::scan`], done once per distinct text.
    fn scan_once(&self, text: &str, arguments: bool) -> ScanResult {
        let (key, known) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let key = (st.scanned.keys.hash_one(text), text.len(), arguments);
            if let Some(result) = st.scanned.get(&key) {
                return result;
            }
            (key, st.known.len())
        };
        let result: ScanResult = self.scan(text, arguments).map(Arc::from);
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // A value registered while this text was scanned may be in it: keep no result then.
        if st.known.len() == known {
            st.scanned.insert(key, result.clone());
        }
        result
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
                    // Only under a secret name was a number masked; elsewhere the model wrote a text.
                    let number = (text
                        .strip_prefix(PLACEHOLDER_OPEN)
                        .is_some_and(|rest| rest.starts_with(NUMBER))
                        && is_secret_value(name, &restored))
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
        self.redact_request(messages).into_owned()
    }

    /// [`Self::redact_messages`] without a copy when no message holds a secret.
    fn redact_request<'a>(
        &self,
        messages: &'a [TranscriptMessage],
    ) -> Cow<'a, [TranscriptMessage]> {
        let mut copy: Option<Vec<TranscriptMessage>> = None;
        for (index, message) in messages.iter().enumerate() {
            if let Some(redacted) = self.redact_message(message) {
                copy.get_or_insert_with(|| messages.to_vec())[index] = redacted;
            }
        }
        copy.map_or(Cow::Borrowed(messages), Cow::Owned)
    }

    /// The message with its secrets replaced, or `None` when it has none.
    fn redact_message(&self, message: &TranscriptMessage) -> Option<TranscriptMessage> {
        match message {
            TranscriptMessage::System { content, .. } | TranscriptMessage::User { content, .. } => {
                let text = self.scan_once(content, false)?;
                let mut redacted = message.clone();
                if let TranscriptMessage::System { content, .. }
                | TranscriptMessage::User { content, .. } = &mut redacted
                {
                    *content = text.to_string();
                }
                Some(redacted)
            }
            TranscriptMessage::Assistant {
                content,
                reasoning_content,
                tool_calls,
                ..
            } => {
                let text = self.scan_once(content, false);
                let reasoning = reasoning_content
                    .as_deref()
                    .and_then(|reasoning| self.scan_once(reasoning, false));
                let arguments: Vec<ScanResult> = tool_calls
                    .iter()
                    .map(|call| self.scan_once(&call.arguments_json, true))
                    .collect();
                if text.is_none() && reasoning.is_none() && arguments.iter().all(Option::is_none) {
                    return None;
                }
                let mut redacted = message.clone();
                if let TranscriptMessage::Assistant {
                    content,
                    reasoning_content,
                    tool_calls,
                    ..
                } = &mut redacted
                {
                    if let Some(text) = text {
                        *content = text.to_string();
                    }
                    if let Some(reasoning) = reasoning {
                        *reasoning_content = Some(reasoning.to_string());
                    }
                    for (call, arguments) in tool_calls.iter_mut().zip(arguments) {
                        if let Some(arguments) = arguments {
                            call.arguments_json = arguments.to_string();
                        }
                    }
                }
                Some(redacted)
            }
            TranscriptMessage::Tool { summary, .. }
            | TranscriptMessage::Compact { summary, .. }
            | TranscriptMessage::Fold { summary, .. } => {
                let text = self.scan_once(summary, false)?;
                let mut redacted = message.clone();
                if let TranscriptMessage::Tool { summary, .. }
                | TranscriptMessage::Compact { summary, .. }
                | TranscriptMessage::Fold { summary, .. } = &mut redacted
                {
                    *summary = text.to_string();
                }
                Some(redacted)
            }
        }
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
        let redacted = self.redactor.redact_request(messages);
        let resp = self.inner.complete(&redacted).await?;
        Ok(self.redactor.restore_response(resp))
    }

    async fn complete_with_metadata(
        &self,
        messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
    ) -> Result<LlmResponse, String> {
        let redacted = self.redactor.redact_request(messages);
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
        let redacted = self.redactor.redact_request(messages);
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
            .image_request_accounting(&self.redactor.redact_request(messages), metadata)
    }

    fn replace_tool_registry(&self, tools: Arc<ToolRegistry>) {
        self.inner.replace_tool_registry(tools)
    }

    fn promoted_tool_state_snapshot(
        &self,
    ) -> rightkit_agent_coding_tools::registry::PromotedToolState {
        self.inner.promoted_tool_state_snapshot()
    }

    fn can_request_no_output(&self) -> bool {
        self.inner.can_request_no_output()
    }

    fn active_route_label(&self) -> Option<String> {
        self.inner.active_route_label()
    }

    fn message_origin(&self) -> Option<rightkit_agent_engine_protocol::MessageOrigin> {
        self.inner.message_origin()
    }

    fn native_reasoning(&self, reply: &TranscriptMessage) -> Option<serde_json::Value> {
        self.inner.native_reasoning(reply)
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
            extra_content: None,
            id: "c".into(),
            name: name.into(),
            arguments_json: arguments,
        }
    }

    fn tool_result(text: &str) -> TranscriptMessage {
        TranscriptMessage::Tool {
            id: "t".into(),
            created_at: now_iso(),
            tool_call_id: "c".into(),
            summary: text.into(),
            output: None,
            trust: None,
            is_error: false,
            pinned: false,
            process_id: None,
        }
    }

    fn summary(message: &TranscriptMessage) -> &str {
        match message {
            TranscriptMessage::Tool { summary, .. } => summary,
            _ => panic!("not a tool result"),
        }
    }

    #[test]
    fn the_log_keeps_the_placeholder_that_was_sent() {
        let secret = format!("sk-{}", "FAKE".repeat(8));
        let redactor = SecretRedactor::for_session("s-f95");
        let sent = redactor.redact(&format!("key {secret} end"));
        let event = serde_json::json!({"type": "toolResultAdded", "sessionId": "s-f95",
            "result": {"summary": format!("key {secret} end")}});
        let logged = mask_for_log(&event.to_string()).into_owned();
        assert!(
            !logged.contains("FAKE") && logged.contains(&sent),
            "{logged}"
        );
        // A continued session numbers a new secret apart from the old ones.
        let again = SecretRedactor::for_session("s-f95");
        assert_ne!(again.redact(&secret), redactor.redact(&secret));
    }

    #[test]
    fn a_text_is_scanned_once_and_a_clean_request_is_not_copied() {
        let redactor = SecretRedactor::new();
        let clean = [tool_result("nothing here"), tool_result("nor here")];
        assert!(matches!(redactor.redact_request(&clean), Cow::Borrowed(_)));
        let secret = format!("TOKEN={}", "fakevalue1");
        let mut history = clean.to_vec();
        history.push(tool_result(&secret));
        let first = redactor.redact_messages(&history);
        assert_eq!(summary(&first[0]), "nothing here");
        assert!(!summary(&first[2]).contains("fakevalue1"));
        let texts = redactor.state.lock().unwrap().scanned.young.len();
        assert_eq!(texts, 3);
        let second = redactor.redact_messages(&history);
        assert_eq!(summary(&first[2]), summary(&second[2]));
        assert_eq!(redactor.state.lock().unwrap().scanned.young.len(), texts);
    }

    #[test]
    fn a_value_registered_later_is_replaced_in_a_text_already_found_clean() {
        let redactor = SecretRedactor::new();
        let history = [tool_result("the word is plainwords")];
        assert_eq!(
            summary(&redactor.redact_messages(&history)[0]),
            "the word is plainwords"
        );
        redactor.register_known("plainwords");
        assert!(!summary(&redactor.redact_messages(&history)[0]).contains("plainwords"));
    }

    #[test]
    fn the_scan_results_are_bounded() {
        let mut scanned = Scanned::default();
        for n in 0..SCANNED_TEXTS as u64 * 3 {
            scanned.insert((n, 0, false), None);
        }
        assert!(scanned.young.len() + scanned.old.len() <= SCANNED_TEXTS * 2);
        let kept = *scanned.old.keys().next().unwrap();
        assert!(scanned.get(&kept).is_some());
        assert!(scanned.young.contains_key(&kept));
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
