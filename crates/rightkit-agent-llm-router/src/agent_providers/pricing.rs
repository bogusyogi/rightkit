//! Model pricing and cost estimation. Prices are USD per 1M tokens, sourced
//! from the loadable [`crate::agent_providers::model_metadata`] table (bundled
//! `assets/model-metadata.toml`, replaced only by a signed catalog refresh).
//! Unknown models fall back to a conservative default so a missing entry never
//! silently reports zero cost.
//!
//! The cost arithmetic is `crate::PriceTable` (one row per lookup, built
//! from the the host app catalog row that `capability_of` resolved). This module
//! only owns the the host app policy around it: which catalog row applies (the
//! provider/model slug identity incl. the one native alias), the conservative
//! default for an unpriced model, and the per-1k / task-footprint helpers.
//!
//! The model catalog (compaction, reasoning, tier) is read from `model_metadata.rs`.

use crate::{ModelPrice, PriceTable, Usage};

use crate::agent_providers::model_metadata::{capability_of, ModelCapability};

/// Conservative fallback when a model isn't in the table.
const DEFAULT_PROMPT_PER_M: f64 = 1.0;
const DEFAULT_COMPLETION_PER_M: f64 = 3.0;

/// Fallback context window when a model isn't in the table.
const DEFAULT_CONTEXT_WINDOW_TOKENS: u64 = 32_768;

fn price_of(model: &str) -> (f64, f64) {
    capability_of(model)
        .map(|m| (m.prompt_per_m, m.completion_per_m))
        .unwrap_or((DEFAULT_PROMPT_PER_M, DEFAULT_COMPLETION_PER_M))
}

/// Prompt-cache price multipliers over the input price, `(read, write)`, where they differ from the
/// table default (read 0.1x, write 1.25x). The write is the 5-minute rate (1.25x); the engine adds the
/// 1-hour premium (2x in all) only on requests that asked for an hour
/// (the engine's one-hour cache write factor). Opus and Sonnet 5.5 and 5.6 read at 0.05x,
/// Fable and Mythos 5.1 and Fable 5.2 at 0.025x (Anthropic's pricing table, 2026-11-03; Fable 5.2 on 2026-11-09). Ids routed
/// through a gateway carry a vendor prefix (`anthropic/claude-...`) and keep the default.
fn cache_multipliers(slug: &str) -> (Option<f64>, Option<f64>) {
    if !slug.starts_with("claude-") {
        return (None, None);
    }
    let read = if ["sonnet-5-5", "opus-5-5", "sonnet-5-6", "opus-5-6"]
        .iter()
        .any(|model| slug.contains(model))
    {
        Some(0.05)
    } else if slug.contains("fable-5-1")
        || slug.contains("mythos-5-1")
        || slug.contains("fable-5-2")
    {
        Some(0.025)
    } else {
        None
    };
    (read, Some(1.25))
}

/// USD cost of `usage` at the given per-1M prices, computed by rightkit-llm's
/// `PriceTable`. `None` only when the row is rejected as invalid (negative or
/// non-finite price in a user override file).
fn table_cost(slug: &str, prompt_per_m: f64, completion_per_m: f64, usage: &Usage) -> Option<f64> {
    let table = PriceTable::from_rows(vec![ModelPrice {
        slug: slug.to_string(),
        input_per_m: prompt_per_m,
        output_per_m: completion_per_m,
        context_window: None,
        cache_read_multiplier: cache_multipliers(slug).0,
        cache_write_multiplier: cache_multipliers(slug).1,
    }])
    .ok()?;
    table.cost(slug, usage)
}

fn row_cost(row: &ModelCapability, usage: &Usage) -> Option<f64> {
    table_cost(&row.slug, row.prompt_per_m, row.completion_per_m, usage)
}

#[cfg(test)]
#[test]
fn a_row_with_a_cache_price_prices_the_cache() {
    let rows: Vec<ModelCapability> =
        super::model_metadata::parse(include_str!("../../assets/model-metadata-extra.toml"))
            .unwrap();
    for row in rows
        .iter()
        .filter(|row| !row.slug.starts_with("anthropic/"))
    {
        let read = row.cache_read_per_m.expect(&row.slug);
        assert!(read > 0.0 && read < row.prompt_per_m, "{}", row.slug);
    }
}

/// True when `model` has a curated price entry in the table. Used to
/// distinguish "priced at the conservative default" from "genuinely unknown,
/// report null cost" for per-session cost attribution.
pub fn is_priced_model(model: &str) -> bool {
    capability_of(model).is_some()
}

/// Prompt and completion price per 1k tokens for a model (used to seed the
/// engine's `UsageAccount`).
pub fn price_per_1k(model: &str) -> (f64, f64) {
    let (p, c) = price_of(model);
    (p / 1000.0, c / 1000.0)
}

/// Cache read and write price per 1k tokens for a model, or `None` when the model is unpriced or its row
/// has no cache price (cost then stays "unknown" rather than guessed).
/// Writes are priced at the 5-minute rate; the engine adds the 1-hour premium per request that asked
/// for an hour.
pub fn cache_price_per_1k(model: &str) -> Option<(f64, f64)> {
    // The metadata table only holds vendor-prefixed slugs (`anthropic/claude-...`), so the native
    // check is on the id the caller routes with, not on the matched row's slug.
    let row = capability_of(model)?;
    if !model.starts_with("claude-") {
        // No surcharge for filling the cache is known on these routes.
        return row
            .cache_read_per_m
            .map(|read| (read / 1000.0, row.prompt_per_m / 1000.0));
    }
    let (prompt_per_m, _) = price_of(model);
    let (read_multiplier, write_multiplier) = cache_multipliers(model);
    Some((
        prompt_per_m / 1000.0 * read_multiplier.unwrap_or(0.1),
        prompt_per_m / 1000.0 * write_multiplier.unwrap_or(1.25),
    ))
}

/// The long-prompt tier of a model: `(threshold in input tokens, prompt multiplier, completion
/// multiplier)` over the base rates, or `None` when the model is billed at one rate. A request whose
/// input (uncached plus cache read and write) exceeds the threshold is billed at the multiples.
pub fn long_context_tier(model: &str) -> Option<(u64, f64, f64)> {
    let row = capability_of(model)?;
    let threshold = row.long_context_threshold_tokens?;
    let prompt = row.long_prompt_per_m? / row.prompt_per_m;
    let completion = row.long_completion_per_m? / row.completion_per_m;
    (prompt.is_finite() && completion.is_finite() && prompt > 0.0 && completion > 0.0)
        .then_some((threshold, prompt, completion))
}

/// Estimate the USD cost of a turn.
pub fn estimate_cost(model: &str, prompt_tokens: u32, completion_tokens: u32) -> f64 {
    let usage = Usage {
        input_tokens: u64::from(prompt_tokens),
        output_tokens: u64::from(completion_tokens),
        cache_read_tokens: 0,
        cache_write_tokens: 0,
    };
    capability_of(model)
        .and_then(|row| row_cost(row, &usage))
        .or_else(|| {
            table_cost(
                "default",
                DEFAULT_PROMPT_PER_M,
                DEFAULT_COMPLETION_PER_M,
                &usage,
            )
        })
        .unwrap_or(0.0)
}

/// Context window size in tokens for a model slug. Falls back to 32k if unknown.
pub fn context_window_tokens(model: &str) -> u64 {
    capability_of(model)
        .map(|m| m.context_window_tokens)
        .unwrap_or(DEFAULT_CONTEXT_WINDOW_TOKENS)
}

/// Compaction-relevant model capability. Unknown models are deliberately
/// `None`: the caller must surface unknown capacity and disable automatic
/// lossy context decisions instead of trusting the generic 32k compatibility
/// fallback returned by [`context_window_tokens`].
pub fn compaction_capability(
    model: &str,
) -> Option<crate::agent_providers::model_metadata::ModelCapability> {
    capability_of(model).cloned()
}

/// Typical token footprint of a single agent task, for cost preflight when
/// actual usage isn't known yet.
pub const TASK_PROMPT_TOKENS: u32 = 6_000;
pub const TASK_COMPLETION_TOKENS: u32 = 2_000;

/// Projected cost of one task executed by `model`.
pub fn projected_task_cost(model: &str) -> f64 {
    estimate_cost(model, TASK_PROMPT_TOKENS, TASK_COMPLETION_TOKENS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_model_priced_from_table() {
        crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
        // deepseek-v4-pro: 0.435 + 0.87 per 1M tokens (see model-metadata.toml).
        let c = estimate_cost("deepseek/deepseek-v4-pro", 1_000_000, 1_000_000);
        assert!((c - 1.305).abs() < 1e-9, "got {c}");
    }

    #[test]
    fn unknown_model_uses_default() {
        crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
        let c = estimate_cost("acme/mystery", 1_000_000, 0);
        assert!((c - DEFAULT_PROMPT_PER_M).abs() < 1e-9);
    }

    #[test]
    fn is_priced_model_distinguishes_known_from_default_fallback() {
        crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
        assert!(is_priced_model("deepseek/deepseek-v4-pro"));
        assert!(!is_priced_model("acme/mystery"));
    }

    #[test]
    fn expensive_model_costs_more_than_cheap() {
        crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
        let pricey = projected_task_cost("qwen/qwen3.7-max");
        let cheap = projected_task_cost("deepseek/deepseek-v4-flash");
        assert!(pricey > cheap);
    }

    #[test]
    fn price_per_1k_scales_from_per_m() {
        crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
        let (p, _) = price_per_1k("deepseek/deepseek-v4-pro");
        assert!((p - 0.000435).abs() < 1e-12);
    }

    #[test]
    fn grok_build_uses_curated_openrouter_pricing_and_window() {
        crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
        let c = estimate_cost("x-ai/grok-build-0.1", 1_000_000, 1_000_000);
        assert!((c - 3.0).abs() < 1e-9);
        assert_eq!(context_window_tokens("x-ai/grok-build-0.1"), 256_000);
    }

    #[test]
    fn final_roster_models_have_curated_prices() {
        crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
        let models = [
            "z-ai/glm-5.2",
            "moonshotai/kimi-k2.6",
            "moonshotai/kimi-k2.5",
            "minimax/minimax-m3",
            "xiaomi/mimo-v2.5",
            "xiaomi/mimo-v2.5-pro",
            "qwen/qwen3.7-max",
            "qwen/qwen3.7-plus",
            "qwen/qwen3-vl-235b-a22b-instruct",
            "deepseek/deepseek-v4-pro",
            "deepseek/deepseek-v4-flash",
            "z-ai/glm-4.7",
        ];

        for model in models {
            assert_ne!(
                price_of(model),
                (DEFAULT_PROMPT_PER_M, DEFAULT_COMPLETION_PER_M),
                "{model} should not fall back to the default price"
            );
            assert_ne!(
                context_window_tokens(model),
                DEFAULT_CONTEXT_WINDOW_TOKENS,
                "{model} should not fall back to the default window"
            );
        }
    }

    /// Onboarding surfaces these slugs on the model-selection step, so they
    /// must be priced rather than silently defaulted.
    #[test]
    fn onboarding_surfaced_models_have_curated_prices() {
        crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
        let models = [
            "anthropic/claude-sonnet-4.5",
            "openai/gpt-5.1",
            "google/gemini-3-pro",
            "deepseek/deepseek-v4",
        ];

        for model in models {
            assert!(is_priced_model(model), "{model} must have a metadata entry");
        }
    }
}
