//! LLM moment ranking: a provider trait, the Anthropic Messages API implementation,
//! the strict request/response shapes, and the validation that snaps whatever the model
//! says onto recogniser word boundaries.
//!
//! The model never sees or returns times. It gets sentences with ids and returns
//! `start_sentence` / `end_sentence` ids; [`crate::ranking`] resolves those to the
//! first and last non-filler words, so a proposal can only start at a word start and
//! end at a word end, and anything unresolvable is rejected with a reason.
//!
//! The API key is read from the OS secret store (service `app.orthiclabs.cutright`,
//! account `anthropic`) and from nowhere else: no environment variable, no file.
//! The HTTP transport and the request body are rightkit-llm's; the prompt, the tool
//! schema, the strict parse and the error mapping are CutRight's.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use rightkit_llm::{
    ChatRequest, ChatResponse, Client, ClientConfig, HttpError, LlmError, Provider, ProxyMode,
    RetryPolicy, StaticCredentials, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::judge::JudgeVerdict;

pub const SECRET_SERVICE: &str = "app.orthiclabs.cutright";
pub const SECRET_ACCOUNT: &str = "anthropic";
pub const DEFAULT_MODEL: &str = "claude-sonnet-5-5";
pub const ANTHROPIC_URL: &str = "https://api.anthropic.com/v1/messages";
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
pub const TOOL_NAME: &str = "report_moments";

/// rightkit-llm's Anthropic provider id; the key is looked up under this id.
const PROVIDER_ID: &str = "anthropic";
/// Whole-call deadline, as the former ureq global timeout (120 s, no retries).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentenceItem {
    /// `s0001`, `s0002`, ... stable across chunks (global sentence index + 1).
    pub id: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MomentRequest {
    pub sentences: Vec<SentenceItem>,
    pub max_moments: usize,
    pub min_duration_ms: i64,
    pub ideal_min_ms: i64,
    pub ideal_max_ms: i64,
    pub max_duration_ms: i64,
}

/// One ranked moment as the model must return it (strict: unknown fields rejected).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LlmMoment {
    pub start_sentence: String,
    pub end_sentence: String,
    /// The line that makes a viewer stay, quoted from the transcript.
    pub hook_text: String,
    pub reason: String,
    /// 0.0..=1.0, higher is better.
    pub score: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("no Anthropic key in the OS secret store ({0})")]
    NoKey(String),
    #[error("transport: {0}")]
    Transport(String),
    #[error("provider answered HTTP {0}")]
    Status(u16),
    #[error("malformed provider response: {0}")]
    Malformed(String),
}

pub trait MomentProvider {
    fn name(&self) -> &str;
    fn model(&self) -> &str;
    fn rank_moments(&self, request: &MomentRequest) -> Result<Vec<LlmMoment>, ProviderError>;
}

/// The strict JSON schema the model is held to (tool input schema).
pub fn moments_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["moments"],
        "properties": {
            "moments": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["start_sentence", "end_sentence", "hook_text", "reason", "score"],
                    "properties": {
                        "start_sentence": { "type": "string", "description": "id of the first sentence, e.g. s0012" },
                        "end_sentence": { "type": "string", "description": "id of the last sentence (same or later)" },
                        "hook_text": { "type": "string", "description": "the opening line that hooks the viewer, quoted exactly from the transcript" },
                        "reason": { "type": "string", "description": "one sentence on why this stands alone as a short" },
                        "score": { "type": "number", "description": "0.0 to 1.0, how strong the moment is" }
                    }
                }
            }
        }
    })
}

const SYSTEM: &str = "You pick the best self-contained moments of a talk for short vertical \
videos. You are given numbered transcript sentences with start/end seconds. Choose moments \
that open on a strong hook, make sense without the rest of the talk, and end on a finished \
thought. A moment is a run of consecutive sentences; give its first and last sentence id. \
Stay inside the duration limits. Do not overlap moments. Quote the hook line exactly. \
Answer only by calling the report_moments tool.";

pub fn user_prompt(req: &MomentRequest) -> String {
    let mut s = format!(
        "Duration limits for a moment: at least {} s, at most {} s, ideally {}-{} s. \
         Return up to {} moments, best first.\n\nTranscript sentences:\n",
        req.min_duration_ms / 1000,
        req.max_duration_ms / 1000,
        req.ideal_min_ms / 1000,
        req.ideal_max_ms / 1000,
        req.max_moments
    );
    for x in &req.sentences {
        s.push_str(&sentence_line(x));
    }
    s
}

/// One sentence as the prompt shows it: id, times in seconds, text.
pub fn sentence_line(x: &SentenceItem) -> String {
    format!(
        "{} [{:.1}-{:.1}] {}\n",
        x.id,
        x.start_ms as f64 / 1000.0,
        x.end_ms as f64 / 1000.0,
        x.text
    )
}

/// Characters of [`sentence_line`], for the token budget.
pub fn sentence_chars(x: &SentenceItem) -> usize {
    sentence_line(x).chars().count()
}

/// Characters of the prompt that does not depend on the sentences: the system prompt and
/// the header. Pass a request whose `sentences` is empty.
pub fn fixed_prompt_chars(shell: &MomentRequest) -> usize {
    SYSTEM.chars().count() + user_prompt(shell).chars().count()
}

/// The chat request for one chunk: the system prompt, one user turn, and the forced
/// strict `report_moments` tool, as rightkit-llm's `ChatRequest` expresses it.
fn moments_request(model: &str, max_tokens: u32, req: &MomentRequest) -> ChatRequest {
    let mut chat = ChatRequest::simple(model, SYSTEM, &user_prompt(req));
    chat.max_tokens = max_tokens;
    chat.tools.push(
        ToolSpec::new(
            TOOL_NAME,
            "Report the ranked short-form moments.",
            moments_schema(),
        )
        .strict(true),
    );
    chat.force_tool = Some(TOOL_NAME.to_string());
    chat
}

/// The Messages API request body exactly as rightkit-llm builds and sends it: a forced
/// strict tool call so the answer is JSON that matches [`moments_schema`].
pub fn build_request_body(model: &str, max_tokens: u32, req: &MomentRequest) -> Value {
    rightkit_llm::anthropic::build_body(&moments_request(model, max_tokens, req), false)
}

/// Finds the forced tool call in a Messages API response and parses it strictly.
pub fn parse_response(response: &Value) -> Result<Vec<LlmMoment>, ProviderError> {
    let bad = |m: &str| ProviderError::Malformed(m.to_string());
    let block = response
        .get("content")
        .and_then(Value::as_array)
        .and_then(|c| {
            c.iter().find(|b| {
                b.get("type").and_then(Value::as_str) == Some("tool_use")
                    && b.get("name").and_then(Value::as_str) == Some(TOOL_NAME)
            })
        })
        .ok_or_else(|| bad("no report_moments tool call in the response"))?;
    let input = block
        .get("input")
        .ok_or_else(|| bad("tool call has no input"))?;
    parse_moments(input)
}

/// The forced tool call's input from a rightkit-llm response, parsed strictly.
fn tool_moments(response: &ChatResponse) -> Result<Vec<LlmMoment>, ProviderError> {
    let bad = |m: &str| ProviderError::Malformed(m.to_string());
    let input = response
        .tool_input(TOOL_NAME)
        .ok_or_else(|| bad("no report_moments tool call in the response"))?;
    if input.is_null() {
        return Err(bad("tool call has no input"));
    }
    parse_moments(input)
}

/// Strict parse of the tool input into the typed [`JudgeVerdict`]; see that type for
/// the rules. Returns the moments only.
pub fn parse_moments(input: &Value) -> Result<Vec<LlmMoment>, ProviderError> {
    JudgeVerdict::from_tool_input(input).map(|v| v.moments)
}

/// Maps a rightkit-llm failure onto CutRight's provider errors. Transport text is
/// scrubbed of the key as well as by rightkit-http's own redaction.
fn map_llm_error(e: LlmError, key: &str) -> ProviderError {
    match e {
        LlmError::Http(HttpError::Status { status, .. }) => ProviderError::Status(status),
        LlmError::Http(HttpError::Json(m)) | LlmError::Malformed(m) => ProviderError::Malformed(m),
        LlmError::MissingCredential(p) => {
            ProviderError::NoKey(format!("no credential for provider '{p}'"))
        }
        other => {
            let text = other.to_string();
            let text = if key.is_empty() {
                text
            } else {
                text.replace(key, "<redacted>")
            };
            ProviderError::Transport(text)
        }
    }
}

/// Anthropic Messages API provider. The transport is rightkit-llm's; the key is held
/// in memory only and never shown by `Debug`.
pub struct AnthropicProvider {
    model: String,
    key: String,
    url: String,
    max_tokens: u32,
    provider: rightkit_llm::anthropic::AnthropicProvider,
}

impl fmt::Debug for AnthropicProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnthropicProvider")
            .field("model", &self.model)
            .field("url", &self.url)
            .field("key", &"<redacted>")
            .finish()
    }
}

impl AnthropicProvider {
    /// `model` defaults to [`DEFAULT_MODEL`].
    pub fn new(model: Option<&str>, key: String) -> Self {
        // Pre-port policy: one attempt, 120 s whole-call deadline, environment proxy
        // variables honoured (ureq's default), and the key scrubbed from error text.
        let config = ClientConfig {
            request_timeout: REQUEST_TIMEOUT,
            connect_timeout: Some(REQUEST_TIMEOUT),
            response_timeout: Some(REQUEST_TIMEOUT),
            retry: RetryPolicy::none(),
            proxy: ProxyMode::Environment,
            ..ClientConfig::default()
        }
        .redact_values(vec![key.clone()]);
        let client = Client::new(config);
        let credentials = Arc::new(StaticCredentials::default().with(PROVIDER_ID, &key));
        Self {
            model: model.unwrap_or(DEFAULT_MODEL).to_string(),
            key,
            url: ANTHROPIC_URL.into(),
            max_tokens: 4096,
            provider: rightkit_llm::anthropic::AnthropicProvider::new(
                rightkit_llm::anthropic::ANTHROPIC_BASE_URL,
                client,
                credentials,
            ),
        }
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    /// Reads the key from the OS secret store; `NoKey` when there is none (or this
    /// platform has no reader), which the caller turns into a heuristic fallback.
    pub fn from_secret_store(model: Option<&str>) -> Result<Self, ProviderError> {
        read_secret().map(|key| Self::new(model, key))
    }
}

/// Background read: never prompts. `KeyringCompat` keeps keys written by the
/// earlier keyring-based reader readable on Windows.
fn read_secret() -> Result<String, ProviderError> {
    use rightkit_credentials::{Config, Namespace, Store, WindowsTarget};
    let ns = Namespace::new(SECRET_SERVICE)
        .map_err(|e| ProviderError::NoKey(format!("secret store unavailable: {e}")))?
        .windows_target(WindowsTarget::KeyringCompat);
    let config = Config::new(ns).guard_mode(rightkit_credentials::GuardMode::Deny);
    let secret = Store::open(config)
        .get(SECRET_ACCOUNT)
        .map_err(|e| ProviderError::NoKey(format!("secret store error: {e}")))?;
    match secret.as_ref().map(|s| s.expose_str()) {
        Some(Ok(v)) if !v.trim().is_empty() => Ok(v.trim().to_string()),
        _ => Err(ProviderError::NoKey(
            "no entry for app.orthiclabs.cutright / anthropic".into(),
        )),
    }
}

impl MomentProvider for AnthropicProvider {
    fn name(&self) -> &str {
        "anthropic"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn rank_moments(&self, request: &MomentRequest) -> Result<Vec<LlmMoment>, ProviderError> {
        let chat = moments_request(&self.model, self.max_tokens, request);
        let response = self
            .provider
            .complete(&chat)
            .map_err(|e| map_llm_error(e, &self.key))?;
        tool_moments(&response)
    }
}

#[cfg(test)]
mod tests {
    // LLM ranking with a mocked provider (no network), the strict request/response shapes,
    // and the heuristic fallback. One optional live test is `#[ignore]`d.

    use std::cell::RefCell;

    use crate::llm::*;
    use crate::*;
    use rightkit_transcript::{
        EndSource, ModelRef, Span, Transcript, Word, LEGACY_SCHEMA as SCHEMA,
    };
    use serde_json::json;

    const HEX: &str = "efefefefefefefefefefefefefefefefefefefefefefefefefefefefefefefef";

    /// Nine 8-second sentences (ids s0001..s0009), 0.6 s apart, 16 words... 8 words each.
    fn talk() -> Transcript {
        let texts = [
            "Here is how we plan the whole week ahead.",
            "Did you know that nobody tells you the biggest mistake?",
            "Most people skip the review and it costs them dearly.",
            "The truth is tested results show forty percent gains.",
            "That is why a simple routine wins in the end.",
            "Next we move on to the boring budget details.",
            "Honestly the spreadsheet needs a lot of careful attention.",
            "Never stop asking what if the plan could be better.",
            "Thanks for watching and see you next time everyone.",
        ];
        let mut words = Vec::new();
        let mut t = 1_000u64;
        for text in texts {
            let ws: Vec<&str> = text.split_whitespace().collect();
            let per = 8_000 / ws.len() as u64;
            for w in ws {
                words.push(Word {
                    text: w.into(),
                    start_ms: t,
                    end_ms: t + per - 60,
                    confidence: Some(0.95),
                    end_source: EndSource::Model,
                });
                t += per;
            }
            t += 600;
        }
        let vad = words
            .iter()
            .map(|w| Span {
                start_ms: w.start_ms,
                end_ms: w.end_ms,
            })
            .collect();
        Transcript {
            schema: SCHEMA.into(),
            source_blake3: HEX.into(),
            language: "en".into(),
            duration_ms: t + 1_000,
            words,
            vad,
            model: ModelRef {
                id: "m".into(),
                revision: "1".into(),
                backend: "synthetic".into(),
            },
        }
    }

    struct Mock {
        moments: Vec<LlmMoment>,
        fail: Option<String>,
        seen: RefCell<Vec<MomentRequest>>,
    }

    impl Mock {
        fn ok(moments: Vec<LlmMoment>) -> Self {
            Self {
                moments,
                fail: None,
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl MomentProvider for Mock {
        fn name(&self) -> &str {
            "mock"
        }
        fn model(&self) -> &str {
            "mock-1"
        }
        fn rank_moments(&self, r: &MomentRequest) -> Result<Vec<LlmMoment>, ProviderError> {
            self.seen.borrow_mut().push(r.clone());
            match &self.fail {
                Some(m) => Err(ProviderError::Transport(m.clone())),
                None => Ok(self.moments.clone()),
            }
        }
    }

    fn moment(a: &str, b: &str, hook: &str, score: f64) -> LlmMoment {
        LlmMoment {
            start_sentence: a.into(),
            end_sentence: b.into(),
            hook_text: hook.into(),
            reason: "because".into(),
            score,
        }
    }

    fn ranked(tr: &Transcript, p: &dyn MomentProvider) -> Proposals {
        propose_shorts_ranked(&ProposeInput::new(tr), &ShortsProfile::default(), 5, Ok(p)).unwrap()
    }

    #[test]
    fn llm_moments_snap_to_word_edges_and_blend_with_stage_scores() {
        let tr = talk();
        let mock = Mock::ok(vec![
            moment(
                "s0002",
                "s0005",
                "Did you know that nobody tells you the biggest mistake?",
                0.9,
            ),
            moment(
                "s0006",
                "s0009",
                "Next we move on to the boring budget details",
                0.3,
            ),
        ]);
        let out = ranked(&tr, &mock);
        assert_eq!(out.ranking.method, "llm");
        assert_eq!(out.ranking.provider.as_deref(), Some("mock"));
        assert_eq!(out.ranking.fallback_reason, None);
        assert_eq!(out.ranking.llm_moments_returned, 2);
        assert_eq!(out.ranking.llm_moments_accepted, 2);
        assert_eq!(out.status, "proposed");
        assert_eq!(out.selected_id, None);
        assert_eq!(out.proposals.len(), 2);

        // The model saw sentences with ids and times, never asked for times.
        let seen = mock.seen.borrow();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].sentences.len(), 9);
        assert_eq!(seen[0].sentences[1].id, "s0002");
        assert!(seen[0].sentences[1].text.starts_with("Did you know"));

        let top = &out.proposals[0];
        assert_eq!(top.llm.as_ref().unwrap().start_sentence, "s0002");
        // Edges are exactly the first/last word of those sentences.
        assert_eq!(top.start_ms, tr.words[top.first_word].start_ms);
        assert_eq!(top.end_ms, tr.words[top.last_word].end_ms);
        assert!(top.transcript.starts_with("Did you know"));
        assert!(top.transcript.ends_with("in the end."));
        let ev = top.llm.as_ref().unwrap();
        assert!(ev.hook_verified);
        assert_eq!(
            top.title,
            "Did you know that nobody tells you the biggest mistake?"
        );
        // Blend: half model score, half heuristic composite; both recorded.
        let expect = 0.5 * ev.heuristic_composite + 0.5 * 0.9;
        assert!((top.scores.composite - expect).abs() < 1e-9);
        assert!(top.scores.hook.value >= 0.8);
        assert!(top.rationale.contains("model score 0.90"));
        assert!(out.proposals[0].scores.composite > out.proposals[1].scores.composite);
    }

    #[test]
    fn invalid_moments_are_rejected_with_reasons() {
        let tr = talk();
        let mock = Mock::ok(vec![
            moment("s0099", "s0100", "x", 0.9),            // unknown ids
            moment("s0005", "s0002", "x", 0.9),            // reversed
            moment("s0001", "s0001", "Here is", 0.9),      // 8 s: under the 5 s... fits? 8 s is ok
            moment("s0002", "s0003", "Did you know", 1.5), // score out of range
            moment("s0003", "s0004", "totally invented hook", 0.7), // hook not in window
        ]);
        let out = ranked(&tr, &mock);
        assert_eq!(out.ranking.llm_moments_returned, 5);
        assert_eq!(
            out.ranking.llm_moments_accepted, 2,
            "{:?}",
            out.ranking.llm_rejections
        );
        let r = out.ranking.llm_rejections.join(" | ");
        assert!(r.contains("unknown sentence id"), "{r}");
        assert!(r.contains("precedes"), "{r}");
        assert!(r.contains("outside 0..=1"), "{r}");
        // The invented hook survives (the window is real) but is flagged and not used as title.
        let p = out
            .proposals
            .iter()
            .find(|p| p.llm.as_ref().unwrap().start_sentence == "s0003")
            .unwrap();
        assert!(!p.llm.as_ref().unwrap().hook_verified);
        assert!(!p.title.contains("invented"));
        // Every accepted proposal is word-aligned.
        for p in &out.proposals {
            assert_eq!(p.start_ms, tr.words[p.first_word].start_ms);
            assert_eq!(p.end_ms, tr.words[p.last_word].end_ms);
        }
    }

    #[test]
    fn heuristic_gates_still_apply_to_model_picks() {
        let tr = talk();
        // s0005 opens on "That is why": a dangling opener the standalone check rejects.
        let mock = Mock::ok(vec![
            moment("s0005", "s0006", "That is why a simple routine wins", 0.95),
            moment("s0005", "s0005", "That is why", 0.9),
        ]);
        let out = ranked(&tr, &mock);
        // Nothing valid -> heuristic fallback, with the reason.
        assert_eq!(out.ranking.method, "heuristic");
        let why = out.ranking.fallback_reason.as_deref().unwrap();
        assert!(why.contains("no usable moments"), "{why}");
        assert_eq!(out.ranking.llm_moments_accepted, 0);
        assert!(out
            .ranking
            .llm_rejections
            .iter()
            .any(|r| r.contains("standalone_context")));
        assert!(
            !out.proposals.is_empty(),
            "the heuristic scorer still proposes"
        );
    }

    #[test]
    fn missing_key_and_provider_errors_fall_back_and_say_so() {
        let tr = talk();
        let profile = ShortsProfile::default();
        let none = propose_shorts_ranked(
            &ProposeInput::new(&tr),
            &profile,
            3,
            Err("no Anthropic key in the OS secret store".into()),
        )
        .unwrap();
        assert_eq!(none.ranking.method, "heuristic");
        assert!(none
            .ranking
            .fallback_reason
            .as_deref()
            .unwrap()
            .contains("no Anthropic key"));
        assert!(none.proposals.iter().all(|p| p.llm.is_none()));
        // Same proposals as the plain heuristic entry point.
        let plain = propose_shorts(&ProposeInput::new(&tr), &profile, 3).unwrap();
        assert_eq!(none.proposals, plain.proposals);
        assert_eq!(plain.ranking.fallback_reason, None);

        let failing = Mock {
            moments: vec![],
            fail: Some("connection refused".into()),
            seen: RefCell::new(Vec::new()),
        };
        let out = ranked(&tr, &failing);
        assert_eq!(out.ranking.method, "heuristic");
        assert!(out
            .ranking
            .fallback_reason
            .as_deref()
            .unwrap()
            .contains("provider error: transport: connection refused"));
        assert!(!out.proposals.is_empty());
    }

    #[test]
    fn long_transcripts_are_sent_in_chunks() {
        let tr = talk();
        let mut profile = ShortsProfile::default();
        profile.llm.max_sentences_per_request = 4;
        let mock = Mock::ok(vec![]);
        let _ = propose_shorts_ranked(&ProposeInput::new(&tr), &profile, 3, Ok(&mock)).unwrap();
        let seen = mock.seen.borrow();
        assert_eq!(seen.len(), 3); // 9 sentences in chunks of 4, 4, 1
        assert_eq!(seen[1].sentences[0].id, "s0005");
    }

    #[test]
    fn request_body_is_a_forced_strict_tool_call_with_the_default_model() {
        let req = MomentRequest {
            sentences: vec![SentenceItem {
                id: "s0001".into(),
                start_ms: 0,
                end_ms: 2_000,
                text: "Hello there.".into(),
            }],
            max_moments: 3,
            min_duration_ms: 5_000,
            ideal_min_ms: 15_000,
            ideal_max_ms: 45_000,
            max_duration_ms: 90_000,
        };
        let body = build_request_body(DEFAULT_MODEL, 4096, &req);
        assert_eq!(DEFAULT_MODEL, "claude-sonnet-5-5");
        assert_eq!(body["model"], "claude-sonnet-5-5");
        assert_eq!(
            body["tool_choice"],
            json!({"type": "tool", "name": "report_moments"})
        );
        assert_eq!(body["tools"][0]["strict"], true);
        let schema = &body["tools"][0]["input_schema"];
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["properties"]["moments"]["items"]["required"],
            json!([
                "start_sentence",
                "end_sentence",
                "hook_text",
                "reason",
                "score"
            ])
        );
        // rightkit-llm sends the user turn as a text content block.
        let prompt = body["messages"][0]["content"][0]["text"].as_str().unwrap();
        assert!(prompt.contains("s0001 [0.0-2.0] Hello there."));
        assert!(prompt.contains("at least 5 s"));
        // No times are requested back.
        assert!(!body.to_string().contains("start_ms"));
        assert_eq!(
            AnthropicProvider::new(None, "k".into()).model(),
            "claude-sonnet-5-5"
        );
        assert_eq!(
            AnthropicProvider::new(Some("other"), "k".into()).model(),
            "other"
        );
    }

    #[test]
    fn responses_parse_strictly() {
        let ok = json!({"content": [
            {"type": "text", "text": "ok"},
            {"type": "tool_use", "id": "t", "name": "report_moments", "input": {"moments": [
                {"start_sentence": "s0001", "end_sentence": "s0002", "hook_text": "h", "reason": "r", "score": 0.8}
            ]}}
        ]});
        let m = parse_response(&ok).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].score, 0.8);
        for bad in [
            json!({"content": [{"type": "text", "text": "no tool"}]}),
            json!({"content": [{"type": "tool_use", "name": "report_moments", "input": {"moments": [
                {"start_sentence": "s1", "end_sentence": "s2", "hook_text": "h", "reason": "r", "score": 2.0}]}}]}),
            json!({"content": [{"type": "tool_use", "name": "report_moments", "input": {"moments": [
                {"start_sentence": "s1", "end_sentence": "s2", "hook_text": "h", "reason": "r", "score": 0.5, "start_ms": 5}]}}]}),
            json!({"content": [{"type": "tool_use", "name": "report_moments", "input": {"moments": [
                {"start_sentence": "s1"}]}}]}),
            json!({"content": [{"type": "tool_use", "name": "report_moments", "input": {"extra": 1, "moments": []}}]}),
        ] {
            assert!(
                matches!(parse_response(&bad), Err(ProviderError::Malformed(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_provider_debug_output_never_shows_the_key() {
        let p = AnthropicProvider::new(None, "sk-ant-very-secret".into());
        assert!(!format!("{p:?}").contains("very-secret"));
    }
}
