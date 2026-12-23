//! Fill a [`SupervisorConfig`] from the key slots handed to the engine.

use crate::SupervisorConfig;
use rightkit_ai_keys::{SidecarKey, SidecarKeyState};
use rightkit_dictation_core::engine::SecretString;

/// `slots` are the Groq, OpenRouter and NVIDIA reads, in that order; a missing slot counts as a
/// read error, never as "no key". `product_provider` is the id the product routes to, and its
/// state is the first slot's.
pub fn supervisor_config_from_keys(
    slots: impl IntoIterator<Item = SidecarKey>,
    product_provider: &str,
    asr_backend: String,
    dictation_language: String,
    ai_polish_enabled: bool,
) -> SupervisorConfig {
    let mut slots = slots.into_iter();
    let mut next = || {
        slots.next().unwrap_or(SidecarKey {
            value: None,
            state: SidecarKeyState::ReadError,
        })
    };
    let (groq, openrouter, nvidia) = (next(), next(), next());
    let readiness = rightkit_ai_keys::Readiness::of(product_provider, groq.state);
    let any_key_read_error =
        rightkit_ai_keys::any_read_error([groq.state, openrouter.state, nvidia.state]);
    SupervisorConfig {
        asr_backend,
        dictation_language,
        ai_polish_enabled,
        groq_state: groq.state.label().to_string(),
        nvidia_state: nvidia.state.label().to_string(),
        openrouter_state: openrouter.state.label().to_string(),
        product_provider_state: readiness.label().to_string(),
        product_provider_ready: readiness.is_ready(),
        any_key_read_error,
        groq_key: groq.value.map(SecretString::new),
        nvidia_key: nvidia.value.map(SecretString::new),
        openrouter_key: openrouter.value.map(SecretString::new),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_slots_are_read_errors() {
        let config =
            supervisor_config_from_keys(Vec::new(), "groq", "a".into(), "en".into(), false);
        assert!(config.any_key_read_error);
        assert!(!config.product_provider_ready);
        assert_eq!(config.product_provider_state, "groq_key_read_error");
    }

    #[test]
    fn product_provider_readiness_requires_groq() {
        let key = |state| SidecarKey {
            value: (state == SidecarKeyState::Present).then(|| "key".to_string()),
            state,
        };
        for (groq, openrouter, nvidia, expected, ready) in [
            (
                SidecarKeyState::Absent,
                SidecarKeyState::Present,
                SidecarKeyState::Present,
                "groq_key_absent",
                false,
            ),
            (
                SidecarKeyState::ReadError,
                SidecarKeyState::Present,
                SidecarKeyState::Present,
                "groq_key_read_error",
                false,
            ),
            (
                SidecarKeyState::Present,
                SidecarKeyState::Absent,
                SidecarKeyState::Absent,
                "ready",
                true,
            ),
        ] {
            let config = supervisor_config_from_keys(
                [key(groq), key(openrouter), key(nvidia)],
                "groq",
                "a".into(),
                "en".into(),
                true,
            );
            assert_eq!(config.product_provider_state, expected);
            assert_eq!(config.product_provider_ready, ready);
        }
    }
}
