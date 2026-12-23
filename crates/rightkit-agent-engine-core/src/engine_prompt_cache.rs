//! Engine seam for prompt-cache break detection (atom `VG-001`).
//!
//! `prompt_cache_break` holds the donor-ported mechanism; this file feeds it
//! the engine's own request snapshot before every provider call and turns a
//! detected break into a durable `promptCacheBreak` event after the response.

use super::*;
use crate::prompt_cache_break::{Fnv, PromptStateInput, ResponseCacheUsage};

/// The per-turn volatile goal overlay rides the very end of the request and is
/// never part of a cacheable prefix.
const GOAL_REMINDER_ID: &str = "goal-reminder";

fn is_volatile_tail(message: &TranscriptMessage) -> bool {
    matches!(message, TranscriptMessage::System { id, .. } if id == GOAL_REMINDER_ID)
}

/// What the prompt-size estimate is made of. Every estimate the engine records or logs names this
/// basis, and is compared with the provider's receipt once the response arrives.
pub(crate) const COVERAGE_ESTIMATE_BASIS: &str =
    "bytes/4 over visible message text and tool schemas; not a tokenizer";

/// The estimate sent with each session's latest request, kept until that response's receipt
/// arrives. Bounded: a session whose response never arrives leaves one entry, and the map is
/// cleared if it ever grows past `MAX_PENDING_ESTIMATES`.
static PENDING_ESTIMATES: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, u64>>,
> = std::sync::OnceLock::new();
const MAX_PENDING_ESTIMATES: usize = 256;

fn pending_estimates() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, u64>> {
    PENDING_ESTIMATES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether sending one request first and waiting for its first token pays before parallel workers
/// share a prefix. The thresholds are measured figures (MSR-0), so neither has a default: a field
/// left `None` means the policy is not configured and the answer is always no.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WarmStartPolicy {
    /// Smallest shared prefix, in tokens, worth warming.
    pub min_prefix_tokens: Option<u64>,
    /// Fewest parallel workers that make warming worth the wait.
    pub min_workers: Option<usize>,
}

impl WarmStartPolicy {
    /// Warm only when both thresholds are set and both are met.
    pub fn pays(&self, prefix_tokens: u64, workers: usize) -> bool {
        match (self.min_prefix_tokens, self.min_workers) {
            (Some(min_prefix), Some(min_workers)) => {
                prefix_tokens >= min_prefix && workers >= min_workers
            }
            _ => false,
        }
    }
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

impl SessionEngine {
    /// Phase 1: snapshot the provider request about to be sent. `wire` is the
    /// exact provider-visible message list (system tier first), `tool_defs`
    /// the tool block serialized for this request, `routing_key` the
    /// provider-side cache routing key.
    pub(super) fn record_prompt_cache_request(
        &mut self,
        wire: &[TranscriptMessage],
        tool_defs: &[serde_json::Value],
        routing_key: Option<&str>,
        promoted_tools: &std::collections::HashSet<String>,
    ) {
        let visible: Vec<&TranscriptMessage> = wire
            .iter()
            .filter(|message| !is_volatile_tail(message))
            .collect();
        let system_len = visible
            .iter()
            .take_while(|message| matches!(message, TranscriptMessage::System { .. }))
            .count();
        let system: Vec<&str> = visible[..system_len]
            .iter()
            .filter_map(|message| match message {
                TranscriptMessage::System { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .collect();
        let message_hashes: Vec<u64> = visible[system_len..]
            .iter()
            .map(|message| provider_visible_message_hash(message))
            .collect();

        // Placement signature: the provider marks the end of the stable system
        // tier and the tool block, so those boundaries moving is a placement
        // change even when no byte of content changed.
        let mut placement = Fnv::default();
        placement.write(&(system_len as u64).to_le_bytes());
        placement.write(&[u8::from(!tool_defs.is_empty())]);

        // Routing key + anything else the provider keys the cache on that the
        // engine does not model individually.
        let mut extra = Fnv::default();
        extra.write_field(routing_key.unwrap_or_default().as_bytes());

        let mut promoted: Vec<&str> = promoted_tools.iter().map(String::as_str).collect();
        promoted.sort_unstable();
        let mut promotion = Fnv::default();
        for name in promoted {
            promotion.write_field(name.as_bytes());
        }

        let model = self
            .llm
            .active_route_label()
            .or_else(|| {
                self.repair_attribution
                    .as_ref()
                    .and_then(|(_, model)| model.clone())
            })
            .unwrap_or_default();
        let cache_eligible = provider_cache_eligible(&model);
        let coverage_estimate = provider_cache_coverage_tokens(&visible, tool_defs);
        if let Some(estimate) = coverage_estimate {
            let mut pending = pending_estimates();
            if pending.len() >= MAX_PENDING_ESTIMATES {
                pending.clear();
            }
            pending.insert(self.session_id.clone(), estimate);
        }

        let input = PromptStateInput::new(model)
            .with_system(&system)
            .with_tool_defs(tool_defs)
            .with_message_hashes(message_hashes)
            .with_effort(self.effort.clone().unwrap_or_default())
            .with_extra_body_hash(extra.finish())
            .with_cache_control_hash(placement.finish())
            .with_compaction_epoch(self.compaction_epoch)
            .with_tool_promotion_hash(promotion.finish())
            .with_cache_coverage(cache_eligible, coverage_estimate);
        // The lifetime this request asks for, as the request loop chose it; none for `None`.
        match super::engine_loop::cache_retention_for(
            self.subagent_role.is_some(),
            self.conduit.human_subscriber_count(),
        ) {
            crate::llm::CacheRetention::Long => {
                self.prompt_cache_break
                    .note_cache_ttl_ms(crate::prompt_cache_break::CACHE_TTL_1HOUR_MS);
            }
            crate::llm::CacheRetention::Short => {
                self.prompt_cache_break
                    .note_cache_ttl_ms(crate::prompt_cache_break::CACHE_TTL_5MIN_MS);
            }
            crate::llm::CacheRetention::None => {}
        }
        self.prompt_cache_break.record_request(input, now_ms());
    }

    /// Phase 2: classify the response's cache usage and, on a break, publish
    /// the durable `promptCacheBreak` event and a tracing line.
    pub(super) fn check_prompt_cache_break(
        &mut self,
        sid: &str,
        prompt_tokens: u32,
        cache_read_tokens: u32,
        cache_creation_tokens: u32,
    ) {
        // Check the estimate against the provider's receipt (its input size is the sum of all three).
        let receipt_tokens = u64::from(prompt_tokens)
            .saturating_add(u64::from(cache_read_tokens))
            .saturating_add(u64::from(cache_creation_tokens));
        if let Some(estimate) = pending_estimates().remove(sid) {
            if let Some(permille) = estimate.saturating_mul(1000).checked_div(receipt_tokens) {
                tracing::debug!(
                    session_id = %sid,
                    estimate_tokens = estimate,
                    receipt_tokens,
                    estimate_permille_of_receipt = permille,
                    basis = COVERAGE_ESTIMATE_BASIS,
                    "[PROMPT SIZE] estimate vs provider receipt"
                );
            }
        }
        let Some(found) = self.prompt_cache_break.check_response(ResponseCacheUsage {
            input_tokens: u64::from(prompt_tokens),
            cache_read_tokens: u64::from(cache_read_tokens),
            cache_creation_tokens: u64::from(cache_creation_tokens),
        }) else {
            return;
        };
        let cost = self
            .usage
            .estimate_cache_miss_cost_usd(found.tokens_lost, found.cache_creation_tokens);
        if found.expected {
            tracing::info!(
                session_id = %sid,
                reason = found.reason.as_str(),
                tokens_lost = found.tokens_lost,
                turn = found.turn,
                detail = %found.detail,
                "[PROMPT CACHE BREAK] expected"
            );
        } else {
            tracing::warn!(
                session_id = %sid,
                reason = found.reason.as_str(),
                tokens_lost = found.tokens_lost,
                estimated_cost_lost_usd = cost,
                turn = found.turn,
                detail = %found.detail,
                "[PROMPT CACHE BREAK] unexpected: provider prompt cache was not reused"
            );
        }
        let session_id = sid.to_string();
        self.emit(|seq| ProtocolEvent::PromptCacheBreak {
            session_id,
            seq,
            created_at: now_iso(),
            reason: found.reason.as_str().to_string(),
            expected: found.expected,
            tokens_lost: i64::try_from(found.tokens_lost).unwrap_or(i64::MAX),
            estimated_cost_lost: cost,
            turn: i64::try_from(found.turn).unwrap_or(i64::MAX),
            detail: found.detail.clone(),
            previous_cache_read_tokens: i64::try_from(found.previous_cache_read_tokens)
                .unwrap_or(i64::MAX),
            cache_read_tokens: i64::try_from(found.cache_read_tokens).unwrap_or(i64::MAX),
            cache_creation_tokens: i64::try_from(found.cache_creation_tokens).unwrap_or(i64::MAX),
        });
    }
}

fn provider_visible_message_hash(message: &TranscriptMessage) -> u64 {
    let mut hash = Fnv::default();
    match message {
        TranscriptMessage::System { content, .. } => {
            hash.write_field(b"system").write_field(content.as_bytes());
        }
        TranscriptMessage::User { content, .. } => {
            hash.write_field(b"user").write_field(content.as_bytes());
        }
        TranscriptMessage::Assistant {
            content,
            reasoning_content,
            tool_calls,
            ..
        } => {
            hash.write_field(b"assistant")
                .write_field(content.as_bytes());
            if let Some(reasoning) = reasoning_content {
                hash.write_field(reasoning.as_bytes());
            }
            if let Ok(bytes) = serde_json::to_vec(tool_calls) {
                hash.write_field(&bytes);
            }
        }
        TranscriptMessage::Tool { summary, .. } => {
            hash.write_field(b"tool").write_field(summary.as_bytes());
        }
        TranscriptMessage::Compact { summary, .. } | TranscriptMessage::Fold { summary, .. } => {
            hash.write_field(b"summary").write_field(summary.as_bytes());
        }
    }
    hash.finish()
}

fn provider_cache_eligible(route: &str) -> bool {
    let route = route.to_ascii_lowercase();
    ["claude", "anthropic", "gpt-", "openai", "deepseek"]
        .iter()
        .any(|provider| route.contains(provider))
}

fn provider_cache_coverage_tokens(
    messages: &[&TranscriptMessage],
    tool_defs: &[serde_json::Value],
) -> Option<u64> {
    let message_bytes = messages
        .iter()
        .map(|message| match message {
            TranscriptMessage::System { content, .. }
            | TranscriptMessage::User { content, .. }
            | TranscriptMessage::Assistant { content, .. } => content.len() as u64,
            TranscriptMessage::Tool { summary, .. }
            | TranscriptMessage::Compact { summary, .. }
            | TranscriptMessage::Fold { summary, .. } => summary.len() as u64,
        })
        .sum::<u64>();
    let tool_bytes = serde_json::to_vec(tool_defs).ok()?.len() as u64;
    let bytes = message_bytes.saturating_add(tool_bytes);
    (bytes > 0).then_some(bytes.saturating_add(3) / 4)
}

#[cfg(test)]
mod tests {
    //! A real `SessionEngine` against a provider that simulates prefix caching: the engine
    //! must hand the detector the wire it sends and publish what the detector finds.
    use crate::compaction_archive::WireProjection;
    use crate::engine::{SessionEngine, SessionEngineConfig};
    use crate::llm::{LlmResponseStream, LlmStreamEvent};
    use crate::{Conduit, LlmClient, LlmRequestMetadata, LlmResponse};
    use async_trait::async_trait;
    use rightkit_agent_coding_tools::ToolRegistry;
    use rightkit_agent_engine_protocol::{ProtocolEvent, TranscriptMessage};
    use rightkit_agent_policy::PermissionMode;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    /// Simulates a provider prompt cache: whatever leading messages are byte-equal
    /// to the previous request are served from cache, the rest is written. This is
    /// independent of the detector, so a break only appears when the wire prefix
    /// really diverged.
    struct PrefixCacheProvider {
        previous: Mutex<Vec<String>>,
    }

    impl PrefixCacheProvider {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                previous: Mutex::new(Vec::new()),
            })
        }
    }

    fn approx_tokens(messages: &[String]) -> u32 {
        messages
            .iter()
            .map(|message| message.len() / 4)
            .sum::<usize>() as u32
    }

    #[async_trait]
    impl LlmClient for PrefixCacheProvider {
        async fn complete(&self, _messages: &[TranscriptMessage]) -> Result<LlmResponse, String> {
            Ok(LlmResponse::text("ok"))
        }

        async fn stream_with_metadata(
            &self,
            messages: &[TranscriptMessage],
            _metadata: &LlmRequestMetadata,
        ) -> Result<LlmResponseStream, String> {
            let current: Vec<String> = messages
                .iter()
                .filter_map(rightkit_llm::agent_providers::transcript_to_wire)
                .map(|message| serde_json::to_string(&message).expect("serialize wire message"))
                .collect();
            let mut previous = self.previous.lock().unwrap();
            let common = previous
                .iter()
                .zip(current.iter())
                .take_while(|(a, b)| a == b)
                .count();
            let cache_read = approx_tokens(&current[..common]);
            let cache_creation = approx_tokens(&current[common..]);
            *previous = current;
            Ok(Box::pin(futures::stream::iter([
                Ok(LlmStreamEvent::Text("ok".into())),
                Ok(LlmStreamEvent::Usage {
                    // Provider-normalised: excludes cache reads and writes.
                    prompt_tokens: 40,
                    completion_tokens: 5,
                    cache_read_tokens: cache_read,
                    cache_creation_tokens: cache_creation,
                }),
                Ok(LlmStreamEvent::Finished(Some("stop".into()))),
            ])))
        }
    }

    /// A wire projection the test drives between turns.
    struct Mutations {
        change_system: AtomicBool,
        drop_history: AtomicBool,
    }

    impl WireProjection for Mutations {
        fn project(&self, canonical: &[TranscriptMessage]) -> Vec<TranscriptMessage> {
            let mut wire = canonical.to_vec();
            if self.change_system.load(Ordering::SeqCst) {
                if let Some(TranscriptMessage::System { content, .. }) = wire.first_mut() {
                    content.push_str("\nPOLICY CHANGED MID-SESSION");
                }
            }
            if self.drop_history.load(Ordering::SeqCst) {
                // Keep the system tier and the newest message only.
                let system = wire
                    .iter()
                    .take_while(|message| matches!(message, TranscriptMessage::System { .. }))
                    .count();
                if wire.len() > system + 1 {
                    wire.drain(system..wire.len() - 1);
                }
            }
            wire
        }
    }

    struct Rig {
        engine: SessionEngine,
        conduit: Arc<Conduit>,
        mutations: Arc<Mutations>,
        _workspace: tempfile::TempDir,
    }

    fn rig() -> Rig {
        crate::engine::tests::use_scratch_state();
        let workspace = tempfile::tempdir().expect("workspace");
        let conduit = Arc::new(Conduit::new(1024));
        let mut engine = SessionEngine::new(
            PrefixCacheProvider::new(),
            Arc::new(ToolRegistry::build_default()),
            conduit.clone(),
            SessionEngineConfig {
                session_id: "cache-break".into(),
                permission_mode: PermissionMode::Bypass,
                workspace_root: workspace.path().to_path_buf(),
                day_key: "2026-01-01".into(),
                ..Default::default()
            },
        );
        // ~2.7k tokens of stable system prompt, kept under the 12 kB stable-kernel
        // ceiling so the session stays on the normal (non-degraded) cache path.
        engine.set_system_prompt("S".repeat(11_000));
        engine.set_run_changes_sink(Arc::new(crate::InMemoryRunChangesSink::default()));
        engine.set_run_origin_sink(Arc::new(
            crate::run_origin::InMemoryOriginSink::always_ready(),
        ));
        let mutations = Arc::new(Mutations {
            change_system: AtomicBool::new(false),
            drop_history: AtomicBool::new(false),
        });
        engine.set_wire_projection(mutations.clone());
        Rig {
            engine,
            conduit,
            mutations,
            _workspace: workspace,
        }
    }

    /// Warm a substantial prefix once; subsequent turns append a small suffix.
    /// VG-001 measures reusable provider bytes, not newly submitted input.
    fn big_message(label: &str) -> String {
        let bytes = if label == "turn 1" { 60_000 } else { 200 };
        format!("{label} {}", "u".repeat(bytes))
    }

    struct Break {
        reason: String,
        expected: bool,
        tokens_lost: i64,
        turn: i64,
        detail: String,
    }

    fn breaks(conduit: &Conduit) -> Vec<Break> {
        conduit
            .events_after(0)
            .into_iter()
            .filter_map(|event| match event {
                ProtocolEvent::PromptCacheBreak {
                    reason,
                    expected,
                    tokens_lost,
                    turn,
                    detail,
                    ..
                } => Some(Break {
                    reason,
                    expected,
                    tokens_lost,
                    turn,
                    detail,
                }),
                _ => None,
            })
            .collect()
    }

    fn hit_rates(conduit: &Conduit) -> Vec<f64> {
        conduit
            .events_after(0)
            .into_iter()
            .filter_map(|event| match event {
                ProtocolEvent::TurnUsage { cache_hit_pct, .. } => Some(cache_hit_pct),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn engine_steady_session_has_high_hit_rate_and_no_breaks() {
        let mut rig = rig();
        for turn in 1..=5 {
            rig.engine
                .submit_user_message(&big_message(&format!("turn {turn}")))
                .await
                .expect("turn completes");
        }
        let rates = hit_rates(&rig.conduit);
        assert_eq!(rates.len(), 5, "{rates:?}");
        assert_eq!(rates[0], 0.0);
        for (index, rate) in rates.iter().enumerate().skip(1) {
            assert!(*rate >= 90.0, "turn {} at {rate:.1}%: {rates:?}", index + 1);
        }
        assert!(
            breaks(&rig.conduit).is_empty(),
            "no break expected in a steady session"
        );
    }

    #[tokio::test]
    async fn engine_system_prompt_change_mid_session_is_exactly_one_unexpected_system_break() {
        let mut rig = rig();
        for turn in 1..=3 {
            rig.engine
                .submit_user_message(&big_message(&format!("turn {turn}")))
                .await
                .expect("turn completes");
        }
        assert!(breaks(&rig.conduit).is_empty(), "warm-up must be clean");

        // The deliberate mid-session system prompt change.
        rig.mutations.change_system.store(true, Ordering::SeqCst);
        for turn in 4..=6 {
            rig.engine
                .submit_user_message(&big_message(&format!("turn {turn}")))
                .await
                .expect("turn completes");
        }

        let found = breaks(&rig.conduit);
        assert_eq!(found.len(), 1, "exactly one break: {} events", found.len());
        let found = &found[0];
        assert_eq!(found.reason, "system", "{}", found.detail);
        assert!(!found.expected, "a system prompt change is not deliberate");
        assert_eq!(found.turn, 4, "the first request after the change");
        assert!(found.tokens_lost > 9_000, "{}", found.tokens_lost);
        assert!(
            found.detail.contains("system prompt changed"),
            "{}",
            found.detail
        );

        // The cache re-warms on the very next turn: the new prefix is stable.
        let rates = hit_rates(&rig.conduit);
        assert!(rates[3] < 5.0, "{rates:?}");
        assert!(rates[4] >= 90.0 && rates[5] >= 90.0, "{rates:?}");
    }

    #[tokio::test]
    async fn engine_compaction_is_an_expected_break_not_an_alarm() {
        let mut rig = rig();
        for turn in 1..=3 {
            rig.engine
                .submit_user_message(&big_message(&format!("turn {turn}")))
                .await
                .expect("turn completes");
        }
        // What a compaction does on the wire: history collapses and the epoch moves.
        rig.engine.restore_compaction_epoch(1);
        rig.mutations.drop_history.store(true, Ordering::SeqCst);
        rig.engine
            .submit_user_message(&big_message("turn 4"))
            .await
            .expect("turn completes");

        let found = breaks(&rig.conduit);
        assert_eq!(found.len(), 1, "one break for one compaction");
        assert_eq!(found[0].reason, "compaction", "{}", found[0].detail);
        assert!(found[0].expected, "compaction is a deliberate cache break");
        assert!(found[0].tokens_lost > 10_000, "{}", found[0].tokens_lost);
    }

    #[tokio::test]
    async fn engine_history_rewrite_without_compaction_is_an_unexpected_messages_break() {
        let mut rig = rig();
        for turn in 1..=3 {
            rig.engine
                .submit_user_message(&big_message(&format!("turn {turn}")))
                .await
                .expect("turn completes");
        }
        // Same history collapse, but the compaction epoch did NOT move: nothing
        // sanctioned this, so it must be flagged.
        rig.mutations.drop_history.store(true, Ordering::SeqCst);
        rig.engine
            .submit_user_message(&big_message("turn 4"))
            .await
            .expect("turn completes");

        let found = breaks(&rig.conduit);
        assert_eq!(found.len(), 1, "one break");
        assert_eq!(found[0].reason, "messagesEdited", "{}", found[0].detail);
        assert!(!found[0].expected);
        assert!(
            found[0].detail.contains("message 0 of 1 edited"),
            "{}",
            found[0].detail
        );
    }
}
