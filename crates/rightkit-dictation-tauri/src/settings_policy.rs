//! Which ASR backend the engine runs for a stored choice and an entitlement, and the small
//! normalisations over the dictation settings (language, polish mode).
//!
//! No model id, default or sentence is fixed here: the host supplies the default backend, the
//! retired and legacy aliases, the supported list, the entitlement-gated prefix, and a sink for the
//! one diagnostic line.

use rightkit_app_settings::StoreHandle;
use rightkit_dictation_core::settings::{SettingsBlob, DEFAULT_ASR_BACKEND};
use rightkit_dictation_models::local_model_status::BACKEND_RETIRED;

/// Host event sink: `(event, detail)`.
pub type EventSink = fn(&str, &str);

/// The host's backend vocabulary.
#[derive(Debug, Clone, Copy)]
pub struct BackendPolicy<'a> {
    /// The backend used when nothing valid is stored.
    pub default_backend: &'a str,
    /// A retired selection that keeps RUNNING until `replacement_installed` reports the default's
    /// model on disk; flipping earlier would boot the engine at a missing model.
    pub retired_until_replacement: &'a str,
    /// Aliases that predate the sidecar split; they normalise to the default immediately.
    pub legacy_aliases: &'a [&'a str],
    /// Backends kept as stored.
    pub supported: &'a [&'a str],
    /// Backends whose name starts with this need the entitlement (case-insensitive, trimmed).
    pub entitled_prefix: &'a str,
    /// Event name logged when the stored value is unsupported.
    pub unsupported_event: &'a str,
}

/// The backends the dictation apps ship with: the retired selection runs until the default's model
/// is on disk, and Whisper needs the entitlement.
pub const STANDARD_BACKEND_POLICY: BackendPolicy<'static> = BackendPolicy {
    default_backend: DEFAULT_ASR_BACKEND,
    retired_until_replacement: BACKEND_RETIRED,
    legacy_aliases: &["parakeet", "parakeet-rnnt", "rnnt"],
    supported: &["parakeet-tdt", "whisper", "whisper-cli"],
    entitled_prefix: "whisper",
    unsupported_event: "unsupported_asr_backend",
};

/// The dictation language that leaves detection to the backend.
pub const AUTO_LANGUAGE: &str = "auto";

impl BackendPolicy<'_> {
    /// The stored backend as a registry alias (`stored` is the raw setting).
    pub fn resolve(
        &self,
        stored: Option<&str>,
        replacement_installed: impl FnOnce() -> bool,
        sink: EventSink,
    ) -> String {
        let value = stored
            .map(str::to_string)
            .unwrap_or_else(|| self.default_backend.to_string());
        let default_backend = self.default_backend;
        if value == self.retired_until_replacement {
            if replacement_installed() {
                default_backend.to_string()
            } else {
                value
            }
        } else if self.legacy_aliases.contains(&value.as_str()) {
            default_backend.to_string()
        } else if self.supported.contains(&value.as_str()) {
            value
        } else {
            sink(
                self.unsupported_event,
                &format!("backend={value}; falling back to {default_backend}"),
            );
            default_backend.to_string()
        }
    }

    /// Store the default in place of the retired selection, once the host has verified the
    /// replacement model on disk. Any other selection is left alone.
    pub fn retire_stored(&self, store: &StoreHandle<SettingsBlob>) -> Result<(), String> {
        store
            .transact_at(None, |blob| {
                blob.replace_retired_asr_backend(
                    self.retired_until_replacement,
                    self.default_backend,
                );
                Ok(())
            })
            .map(|_| ())
    }

    /// The backend the engine may be told to run for this entitlement. Without it the default is
    /// used however the setting reads; the stored setting is left alone, so the gated backend
    /// returns with the entitlement (`raw` is [`Self::resolve`]'s result or the raw setting).
    pub fn effective(&self, raw: &str, is_entitled: bool) -> String {
        if !is_entitled
            && raw
                .trim()
                .to_ascii_lowercase()
                .starts_with(self.entitled_prefix)
        {
            return self.default_backend.to_string();
        }
        raw.to_string()
    }
}

/// The dictation language: trimmed and lowercased; `auto_code` when unset or empty.
pub fn dictation_language(stored: Option<&str>, auto_code: &str) -> String {
    stored
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| auto_code.to_string())
}

/// `stored` when it is one of `allowed`, else `default_value` (the polish mode).
pub fn choice_or_default(stored: Option<&str>, allowed: &[&str], default_value: &str) -> String {
    match stored {
        Some(value) if allowed.contains(&value) => value.to_string(),
        _ => default_value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLICY: BackendPolicy<'static> = BackendPolicy {
        default_backend: "current",
        retired_until_replacement: "retired",
        legacy_aliases: &["alias"],
        supported: &["current", "other"],
        entitled_prefix: "other",
        unsupported_event: "unsupported",
    };

    #[test]
    fn a_retired_selection_runs_until_its_replacement_is_on_disk() {
        let silent: EventSink = |_, _| panic!("a retired selection is not unsupported");
        assert_eq!(POLICY.resolve(Some("retired"), || false, silent), "retired");
        assert_eq!(POLICY.resolve(Some("retired"), || true, silent), "current");
    }

    #[test]
    fn the_standard_policy_retires_unified_and_gates_whisper() {
        let policy = STANDARD_BACKEND_POLICY;
        let silent: EventSink = |_, _| panic!("a shipped selection is not unsupported");
        assert_eq!(
            policy.resolve(Some("parakeet-unified"), || false, silent),
            "parakeet-unified"
        );
        assert_eq!(
            policy.resolve(Some("parakeet-unified"), || true, silent),
            "parakeet-tdt"
        );
        for alias in ["parakeet", "parakeet-rnnt", "rnnt"] {
            assert_eq!(
                policy.resolve(Some(alias), || false, silent),
                "parakeet-tdt"
            );
        }
        for kept in ["parakeet-tdt", "whisper", "whisper-cli"] {
            assert_eq!(policy.resolve(Some(kept), || false, silent), kept);
        }
        assert_eq!(policy.effective("whisper", false), "parakeet-tdt");
        assert_eq!(policy.effective("whisper", true), "whisper");
        assert_eq!(dictation_language(None, AUTO_LANGUAGE), "auto");
    }

    #[test]
    fn only_a_retired_selection_asks_for_the_replacement() {
        for stored in [None, Some("current"), Some("alias")] {
            assert_eq!(
                POLICY.resolve(stored, || panic!("not asked"), |_, _| {}),
                "current"
            );
        }
    }
}
