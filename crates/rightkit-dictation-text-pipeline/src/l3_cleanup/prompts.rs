//! Prompt text, prompt-version identifiers, and model-routing constants for
//! the bounded cloud semantic lanes (L1 app polish, L2 prompt polish, L3
//! summary). Everything here is compile-time data; no runtime state.

// The instruction text and model ids are shared with the native shells.
#[cfg(test)]
pub(crate) use rightkit_text_polish::rewrite_prompts::{
    APP_FIELD_CONTEXT_INSTRUCTION, APP_SYS_15 as APP_SYS_GENERAL, APP_WIRE_CONTEXT_PREFIX,
};
use rightkit_text_polish::rewrite_prompts::{GROQ_FALLBACK_MODEL, GROQ_PRIMARY_MODEL};
pub(crate) use rightkit_text_polish::rewrite_prompts::{PROMPT_SYS_CORE, SUMMARY_SYS_CORE};

pub(crate) const PROMPT_VERSION: &str = "l3c_v1";
// One L1 prompt, no profile routing and no overlays.
pub(crate) const APP_PROMPT_AI_VERSION: &str = "l1_app_polish_prompt_15";
// Compatibility alias for test fixtures that name the generic L1 route.

pub(crate) fn is_app_prompt_version(prompt_version: &str) -> bool {
    prompt_version == APP_PROMPT_AI_VERSION
}
pub(crate) const PROMPT_POLISH_VERSION: &str = "l2_prompt_polish_prompt_v9";
pub(crate) const SUMMARY_PROMPT_VERSION: &str = "l3_summarize_prompt_v7";
// Product routing uses Groq only: Qwen3.8 for L1, same for L2/L3,
// then Groq GPT-OSS-120B (see docs/results/2026-09-06-qwen38-*).
// Without a Groq key, no cloud attempt occurs and local fallback remains.
// Same-provider/model fallback is intentional and
// sequential — first structurally-valid response wins.
pub(crate) const L1_GROQ_PRIMARY: &str = GROQ_PRIMARY_MODEL;
pub(crate) const L1_GROQ_SAME_PROVIDER_FALLBACK: &str = GROQ_FALLBACK_MODEL;
pub(crate) const L2_GROQ_PRIMARY: &str = GROQ_PRIMARY_MODEL;
pub(crate) const L2_GROQ_SAME_PROVIDER_FALLBACK: &str = GROQ_FALLBACK_MODEL;
pub(crate) const L3_GROQ_PRIMARY: &str = GROQ_PRIMARY_MODEL;
pub(crate) const L3_GROQ_SAME_PROVIDER_FALLBACK: &str = GROQ_FALLBACK_MODEL;
pub(crate) const DEFAULT_GROQ_MODEL: &str = L1_GROQ_PRIMARY;
