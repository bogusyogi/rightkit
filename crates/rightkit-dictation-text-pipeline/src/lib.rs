//! The app text pipeline: deterministic polish, vocabulary, screen context,
//! bounded remote cleanup, and canonical polish evaluation.

#![allow(
    clippy::result_large_err,
    clippy::large_enum_variant,
    clippy::too_many_arguments,
    clippy::doc_lazy_continuation,
    clippy::manual_clamp
)]

pub mod canonical_polish_harness;
pub mod guardrail_replay;
pub mod host;
pub mod l1c1_serialize;
pub mod l3_cleanup;
pub mod provider_keys;
pub mod screen_vocab;
pub mod settings;
pub mod text_polish;
pub mod vocabulary;

// Shared size bound used by focus capture and cleanup sanitization. Keeping it
// here prevents UI/focus implementation details from leaking into this crate.
pub mod focus {
    pub const FIELD_CONTEXT_MAX_CHARS: usize = 1_500;
}

#[cfg(test)]
mod test_support {
    use std::path::PathBuf;
    use std::sync::{Mutex, MutexGuard, OnceLock};

    use rightkit_dictation_core::settings::SettingsBlob;

    use crate::settings::{replace_runtime_config, L3Policy, L3_POLICY_KEY};
    use crate::vocabulary::{configure_product_terms, ProductTerms};

    /// Serializes the tests that change process-global state: the pushed runtime config, the
    /// provider keys, the payload ledger and the calibration route.
    pub(crate) fn global_state() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Installs one temporary app data root for this test binary. A test that reads settings or
    /// writes under the root calls this first, so it never resolves a real per-user folder.
    pub(crate) fn data_root() -> PathBuf {
        static ROOT: OnceLock<PathBuf> = OnceLock::new();
        ROOT.get_or_init(|| {
            let root = std::env::temp_dir().join(format!(
                "rightkit-text-pipeline-test-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).expect("create test data root");
            assert!(rightkit_dictation_core::app_paths::set_app_data_root(
                root.clone()
            ));
            root
        })
        .clone()
    }

    /// Pushes a runtime config the way the native shell does.
    pub(crate) fn push_config(is_pro: bool, policy: Option<L3Policy>) {
        let mut blob = SettingsBlob {
            is_pro: Some(is_pro),
            ..Default::default()
        };
        if let Some(policy) = policy {
            blob.extras
                .insert(L3_POLICY_KEY.to_string(), policy.to_extra());
        }
        replace_runtime_config(blob);
    }

    /// The fixture product vocabulary. Every test that depends on product terms installs it, so
    /// the process-global value is the same whichever test runs first.
    pub(crate) fn product_terms() {
        configure_product_terms(ProductTerms {
            built_in: &[
                "Heard Right",
                "HeardRight",
                "Zephyr",
                "Zephyr stop",
                "Zephyr send",
                "Zephyr cancel",
            ],
            core: &["HeardRight", "Zephyr"],
        });
    }
}
