//! Compaction before a model's dearer tier for long prompts (`priced_compact`).
//!
//! Let `A` be the tokens a compaction would fold away, `σ` the summary that replaces them, `S` what
//! is kept after it, `R` the requests still to come, and `c`, `w`, `o`, `f` the prices of a cache
//! read, a cache write, an output token and a summarizer input token, all relative to a fresh input
//! token. Over the next `R` requests, not compacting costs `R·c·(A+S)`. Compacting costs `w·(σ+S)`
//! on the first and `c·(σ+S)` on each other one, plus the summary call: `f·I + o·σ` for an input of
//! `I` tokens. Compacting is cheaper exactly when
//!
//! ```text
//! R·c·(A − σ)  >  (w − c)·(σ + S) + f·I + o·σ
//! ```
//!
//! A model may charge every token of a prompt over a threshold at a multiple. When the next
//! [`TIER_LEAD_REQUESTS`] requests would pass it, the extra charge of the requests a compaction
//! keeps under it is added to the left side.
//!
//! The left side and the first term on the right are Keel's rule. Keel writes its digest without a
//! model; here a model writes the summary, so its call is priced too.
//!
//! `R` is not known. The estimate is "about as many requests as the session has already made", at
//! least 3 and at most `compact_horizon` (40).
//!
//! The formula leaves out what a summary loses. On models with dear cache reads it chose summaries
//! from 30,000 tokens on, and the model then read files and thought through steps a second time:
//! half as many turns again, and twice to thirteen times the output. So a price alone does not
//! start a compaction; it takes the dearer tier of a long prompt coming near. Otherwise the
//! window-percentage tiers decide.

use rightkit_agent_engine_protocol::TranscriptMessage;

const MIN_REMAINING_REQUESTS: u64 = 3;
const MIN_SUMMARY_TOKENS: u64 = 800;
/// Requests before the dearer tier at which it starts to count. Until then waiting costs nothing.
const TIER_LEAD_REQUESTS: u64 = 2;
const DEFAULT_SUMMARY_CAP_TOKENS: u64 = 4_096;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PricedPolicy {
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
    pub summary_input: f64,
    /// Fold-away tokens below which the check is not worth making.
    pub min_evict: u64,
    /// Most requests the estimate of the remaining work may assume.
    pub horizon: u64,
    /// `(threshold, input multiple)` of the long-prompt tier.
    pub long_prompt: Option<(u64, f64)>,
}

impl Default for PricedPolicy {
    fn default() -> Self {
        Self {
            cache_read: 0.1,
            cache_write: 1.25,
            output: 5.0,
            summary_input: 1.0,
            min_evict: 6_000,
            horizon: 40,
            long_prompt: None,
        }
    }
}

/// Whether clearing old tool output early can only cost money. Each clearing makes the provider
/// write the rest of the history to its cache again, at over ten times the price of reading it.
/// It pays for itself only by keeping the prompt under a length at which the model gets dearer, or
/// where nothing is cached. A model without known prices is taken to cache, as nearly all do.
pub(crate) fn clearing_only_costs(prices: &crate::usage::ModelPrices) -> bool {
    prices.long_context_tier.is_none() && (!prices.priced || prices.cache_per_1k.is_some())
}

impl PricedPolicy {
    /// The price ratios of the model in use. A model with no curated prices, or none for its
    /// cache, keeps the defaults: a guess must not decide when to compact.
    pub(crate) fn for_prices(prices: &crate::usage::ModelPrices) -> Self {
        let defaults = Self::default();
        let Some((read, write)) = prices.cache_per_1k else {
            return defaults;
        };
        let input = prices.prompt_per_1k;
        let usable = |price: f64| price.is_finite() && price > 0.0;
        if !(prices.priced && usable(input) && usable(prices.completion_per_1k) && usable(read)) {
            return defaults;
        }
        Self {
            cache_read: read / input,
            cache_write: if usable(write) {
                write / input
            } else {
                defaults.cache_write
            },
            output: prices.completion_per_1k / input,
            long_prompt: prices
                .long_context_tier
                .map(|(threshold, input, _)| (threshold, input)),
            ..defaults
        }
    }
}

/// Token counts of the history a compaction would act on, by the engine's own estimate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Measured {
    /// `A`: as the provider sees it, after stale tool output has been cleared from the request.
    pub evictable: u64,
    /// `S`
    pub kept: u64,
    /// `σ`, expected.
    pub summary: u64,
    /// `I`: the same messages as `A`, uncleared, which is what the summarizer is sent.
    pub summarizer_input: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Verdict {
    pub remaining_requests: u64,
    pub saving: f64,
    pub cost: f64,
    pub pays: bool,
}

/// `(evictable, kept)` tokens of `messages` after its system block, split by the compactor's own
/// partition with its newest `tail` messages kept. An earlier summary is evictable: the new one
/// replaces it.
fn split_tokens(
    messages: &[TranscriptMessage],
    tail: usize,
    meter: fn(&[TranscriptMessage]) -> u32,
) -> (u64, u64) {
    let tokens = |messages: &[TranscriptMessage]| u64::from(meter(messages));
    let start = messages
        .iter()
        .take_while(|message| matches!(message, TranscriptMessage::System { .. }))
        .count();
    let body = &messages[start..];
    let earlier_summaries: u64 = body
        .iter()
        .filter(|message| matches!(message, TranscriptMessage::Compact { .. }))
        .map(|message| tokens(std::slice::from_ref(message)))
        .sum();
    // The partition's own rule, as places: partitioning would copy the whole history, and this runs
    // on most steps of a long session. The meters add up message by message.
    let folded = crate::compactor::folded_indexes(body, tail);
    let mut next = folded.iter().copied().peekable();
    let (mut evictable, mut kept) = (0u64, 0u64);
    for (index, message) in body.iter().enumerate() {
        let size = || tokens(std::slice::from_ref(message));
        if next.next_if_eq(&index).is_some() {
            evictable += size();
        } else if !matches!(message, TranscriptMessage::Compact { .. }) {
            kept += size();
        }
    }
    (evictable + earlier_summaries, kept)
}

/// Measure the history. `wire` is `canonical` as the request projection renders it.
/// The expected summary is the size of the last one when there is one, else a tenth of what it
/// would replace, within `[800, summary_cap]`.
pub(crate) fn measure(
    canonical: &[TranscriptMessage],
    wire: &[TranscriptMessage],
    summary_cap: Option<u32>,
) -> Measured {
    let tail =
        crate::compactor::recent_turn_message_count(canonical, crate::compactor::PRICED_TAIL);
    let (evictable, kept) = split_tokens(wire, tail, crate::compactor::estimate_transcript_tokens);
    let (summarizer_input, _) = split_tokens(
        canonical,
        tail,
        crate::compactor::estimate_summarizer_tokens,
    );
    let previous = canonical.iter().rev().find_map(|message| match message {
        TranscriptMessage::Compact { .. } => Some(u64::from(
            crate::compactor::estimate_transcript_tokens(std::slice::from_ref(message)),
        )),
        _ => None,
    });
    let cap = summary_cap
        .map_or(DEFAULT_SUMMARY_CAP_TOKENS, u64::from)
        .max(MIN_SUMMARY_TOKENS);
    Measured {
        evictable,
        kept,
        summary: previous
            .unwrap_or(evictable / 10)
            .clamp(MIN_SUMMARY_TOKENS, cap),
        summarizer_input,
    }
}

/// The extra charge, over the next `requests`, for prompts above the long-prompt threshold that a
/// compaction would keep below it. `prompt` is the size of the last request.
fn long_prompt_saving(
    policy: &PricedPolicy,
    sizes: &Measured,
    prompt: u64,
    requests_so_far: u64,
    requests: u64,
) -> f64 {
    let Some((threshold, multiple)) = policy.long_prompt else {
        return 0.0;
    };
    let growth = prompt / requests_so_far.max(1);
    if prompt + TIER_LEAD_REQUESTS * growth <= threshold {
        return 0.0;
    }
    let folded = sizes.evictable.saturating_sub(sizes.summary);
    let extra = |size: u64| {
        if size > threshold {
            (multiple - 1.0) * policy.cache_read * size as f64
        } else {
            0.0
        }
    };
    (1..=requests)
        .map(|request| {
            let size = prompt + request * growth;
            extra(size) - extra(size.saturating_sub(folded))
        })
        .sum()
}

pub(crate) fn evaluate(
    policy: &PricedPolicy,
    sizes: &Measured,
    prompt: u64,
    requests_so_far: u64,
) -> Verdict {
    let remaining = requests_so_far
        .max(MIN_REMAINING_REQUESTS)
        .min(policy.horizon);
    let tier = long_prompt_saving(policy, sizes, prompt, requests_so_far, remaining);
    let saving =
        remaining as f64 * policy.cache_read * sizes.evictable.saturating_sub(sizes.summary) as f64
            + tier;
    let cost = (policy.cache_write - policy.cache_read) * (sizes.summary + sizes.kept) as f64
        + policy.summary_input * sizes.summarizer_input as f64
        + policy.output * sizes.summary as f64;
    Verdict {
        remaining_requests: remaining,
        saving,
        cost,
        pays: tier > 0.0 && sizes.evictable >= policy.min_evict && saving > cost,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Transcript;

    const METER: fn(&[TranscriptMessage]) -> u32 = crate::compactor::estimate_transcript_tokens;

    fn cheaper(policy: &PricedPolicy, sizes: &Measured, requests: u64) -> bool {
        let verdict = evaluate(policy, sizes, 0, requests);
        verdict.saving > verdict.cost
    }

    fn sizes(evictable: u64, kept: u64, summary: u64) -> Measured {
        Measured {
            evictable,
            kept,
            summary,
            summarizer_input: evictable,
        }
    }

    #[test]
    fn it_pays_exactly_past_the_break_even() {
        let policy = PricedPolicy {
            min_evict: 0,
            ..PricedPolicy::default()
        };
        // R=40: 40·0.1·(A−1000) against 1.15·(1000+2000) + A + 5·1000, so A = 12450 / 3 = 4150.
        assert!(!cheaper(&policy, &sizes(4_140, 2_000, 1_000), 40));
        assert!(cheaper(&policy, &sizes(4_160, 2_000, 1_000), 40));
    }

    #[test]
    fn a_cheaper_cache_read_asks_for_a_longer_history() {
        let mut prices = crate::usage::ModelPrices {
            prompt_per_1k: 0.002,
            completion_per_1k: 0.01,
            priced: true,
            cache_per_1k: Some((0.0001, 0.0025)),
            long_context_tier: None,
        };
        let policy = PricedPolicy::for_prices(&prices);
        assert!((policy.cache_read - 0.05).abs() < 1e-9);
        let history = sizes(10_000, 2_000, 1_000);
        assert!(cheaper(&PricedPolicy::default(), &history, 40));
        assert!(!cheaper(&policy, &history, 40));
        assert!(cheaper(&policy, &sizes(20_000, 2_000, 1_000), 40));
        assert!(clearing_only_costs(&prices));
        prices.long_context_tier = Some((100_000, 5.0, 5.0));
        assert!(!clearing_only_costs(&prices));
        prices.long_context_tier = None;
        prices.cache_per_1k = None;
        assert!(!clearing_only_costs(&prices));
        prices.priced = false;
        assert!(clearing_only_costs(&prices));
        assert_eq!(PricedPolicy::for_prices(&prices), PricedPolicy::default());
    }

    #[test]
    fn a_short_session_does_not_pay_for_a_summary() {
        // R·c = 0.3 < f = 1: reading the history once costs more than carrying it.
        let verdict = evaluate(
            &PricedPolicy::default(),
            &sizes(200_000, 2_000, 1_000),
            0,
            1,
        );
        assert_eq!(verdict.remaining_requests, 3);
        assert!(!verdict.pays);
    }

    #[test]
    fn the_estimate_of_the_remaining_requests_is_capped() {
        let verdict = evaluate(&PricedPolicy::default(), &sizes(50_000, 1, 1), 0, 5_000);
        assert_eq!(verdict.remaining_requests, 40);
        // Cheaper by the formula, but no dearer tier is near.
        assert!(verdict.saving > verdict.cost && !verdict.pays);
    }

    #[test]
    fn a_small_history_is_left_alone_whatever_the_price() {
        assert!(!evaluate(&PricedPolicy::default(), &sizes(5_999, 0, 1), 0, 40).pays);
    }

    #[test]
    fn the_long_prompt_tier_counts_only_when_it_is_near() {
        let policy = PricedPolicy {
            long_prompt: Some((100_000, 5.0)),
            ..PricedPolicy::default()
        };
        // Carrying 45,000 tokens for ten more requests is cheaper than a summary at one rate.
        let history = sizes(45_000, 20_000, 1_000);
        assert!(!evaluate(&PricedPolicy::default(), &history, 98_000, 10).pays);
        assert!(!evaluate(&policy, &history, 60_000, 10).pays);
        assert!(evaluate(&policy, &history, 98_000, 10).pays);
        // A compaction that stays over the threshold saves nothing on the tier.
        let small = sizes(7_000, 20_000, 1_000);
        assert!(!evaluate(&policy, &small, 180_000, 10).pays);
    }

    #[test]
    fn a_free_summary_reduces_to_the_reference_rule() {
        let policy = PricedPolicy {
            output: 0.0,
            summary_input: 0.0,
            min_evict: 0,
            ..PricedPolicy::default()
        };
        // R·c·(A−σ) > (w−c)·(σ+S): 10·0.1·(A−500) > 1.15·(500+1500), so A > 2800.
        assert!(!cheaper(&policy, &sizes(2_790, 1_500, 500), 10));
        assert!(cheaper(&policy, &sizes(2_810, 1_500, 500), 10));
    }

    #[test]
    fn splitting_without_a_copy_counts_what_the_partition_would() {
        let mut transcript = Transcript::new();
        transcript.push_system("system ".repeat(40));
        for turn in 0..40 {
            if turn % 9 == 0 {
                transcript.push_user(format!("ask {turn} ").repeat(30));
            }
            let call = rightkit_agent_engine_protocol::ToolCall {
                extra_content: None,
                id: format!("call-{turn}"),
                name: "shell".into(),
                arguments_json: format!("{{\"command\":\"{}\"}}", "x".repeat(turn * 97)),
            };
            transcript.push_assistant("step ".repeat(turn), None, vec![call]);
        }
        let mut messages = transcript.messages().to_vec();
        messages.insert(
            12,
            TranscriptMessage::Compact {
                id: "compact-1".into(),
                created_at: String::new(),
                summary: "summary ".repeat(50),
                dropped_count: 1,
                pinned: false,
            },
        );
        let meter: fn(&[TranscriptMessage]) -> u32 = crate::compactor::estimate_transcript_tokens;
        for tail in [0, 1, 8, 30, 200] {
            let body = &messages[1..];
            let (folded, kept) =
                crate::compactor::partition_authoritative_messages(body.to_vec(), tail);
            let summaries: u64 = body
                .iter()
                .filter(|message| matches!(message, TranscriptMessage::Compact { .. }))
                .map(|message| u64::from(meter(std::slice::from_ref(message))))
                .sum();
            assert_eq!(
                split_tokens(&messages, tail, meter),
                (
                    u64::from(meter(&folded)) + summaries,
                    u64::from(meter(&kept))
                ),
                "tail {tail}"
            );
        }
    }

    #[test]
    fn the_recent_messages_and_the_user_turns_are_not_counted_as_evictable() {
        let mut transcript = Transcript::new();
        transcript.push_system("system ".repeat(400));
        transcript.push_user("task ".repeat(400));
        const TAIL: usize = 8;
        let (evictable, kept) = split_tokens(transcript.messages(), TAIL, METER);
        assert_eq!(evictable, 0);
        assert!(kept > 0);
        for _ in 0..TAIL {
            transcript.push_assistant("recent", None, Vec::new());
        }
        assert_eq!(split_tokens(transcript.messages(), TAIL, METER).0, 0);
        transcript.push_assistant("newest", None, Vec::new());
        assert!(split_tokens(transcript.messages(), TAIL, METER).0 > 0);
    }

    #[test]
    fn what_the_compactor_would_keep_is_not_priced_as_evictable() {
        let mut transcript = Transcript::new();
        transcript.push_user("task");
        for _ in 0..30 {
            transcript.push_assistant("step ".repeat(200), None, Vec::new());
        }
        let messages = transcript.messages();
        let (folded, kept) = crate::compactor::partition_recent_turns(
            messages.to_vec(),
            crate::compactor::PRICED_TAIL,
        );
        // The newest eight and the user's request.
        assert_eq!(kept.len(), 9);
        assert_eq!(
            measure(messages, messages, None).evictable,
            u64::from(crate::compactor::estimate_transcript_tokens(&folded))
        );
    }

    #[test]
    fn the_last_summary_sets_the_expected_size_within_its_limits() {
        let mut transcript = Transcript::new();
        transcript.replace(vec![TranscriptMessage::Compact {
            id: "compact-1".into(),
            created_at: String::new(),
            summary: "word ".repeat(100_000),
            dropped_count: 1,
            pinned: true,
        }]);
        let messages = transcript.messages();
        assert_eq!(measure(messages, messages, Some(2_000)).summary, 2_000);
        assert_eq!(measure(&[], &[], None).summary, MIN_SUMMARY_TOKENS);
    }
}
