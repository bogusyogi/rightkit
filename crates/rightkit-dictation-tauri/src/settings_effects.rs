//! What a settings change starts in the running application: the native surfaces that read a
//! setting, and the engine restarts.

use serde_json::Value;

use crate::sidecar::{
    restart_sidecar_for_asr_compute, restart_sidecar_for_l3_env,
    sync_sidecar_runtime_snapshot_best_effort,
};

/// Runs after a patch that carries one of `keys` is saved.
#[derive(Clone, Copy)]
pub struct SettingsEffect {
    pub keys: &'static [&'static str],
    pub run: fn() -> Result<(), String>,
}

/// The effects of one application's settings.
#[derive(Clone, Copy)]
pub struct SettingsEffects {
    /// Run in this order, before any engine restart.
    pub surfaces: &'static [SettingsEffect],
    /// Whether the patch changes something the engine reads only at its start.
    pub requires_engine_restart: fn(&Value) -> bool,
    /// The backend that is stored now.
    pub asr_backend: fn() -> String,
}

#[derive(Debug, PartialEq, Eq)]
enum EngineRestart {
    Backend,
    Compute,
}

fn touches(patch: &Value, keys: &[&str]) -> bool {
    keys.iter().any(|key| patch.get(key).is_some())
}

/// A backend change restarts the engine only when the stored value really changed; a new compute
/// profile always does. One restart covers both.
fn engine_restart(
    needs_restart: bool,
    compute_patched: bool,
    backend_changed: bool,
) -> Option<EngineRestart> {
    if !needs_restart {
        None
    } else if backend_changed {
        Some(EngineRestart::Backend)
    } else {
        compute_patched.then_some(EngineRestart::Compute)
    }
}

impl SettingsEffects {
    fn run_surfaces(&self, patch: &Value) -> Result<(), String> {
        for effect in self.surfaces {
            if touches(patch, effect.keys) {
                (effect.run)()?;
            }
        }
        Ok(())
    }

    /// Save `patch` with `commit`, then run its effects. Nothing runs when the save fails.
    pub fn apply<T>(
        &self,
        patch: Value,
        commit: impl FnOnce(Value) -> Result<T, String>,
    ) -> Result<T, String> {
        let needs_restart = (self.requires_engine_restart)(&patch);
        let backend_before =
            (needs_restart && touches(&patch, &["asr_backend"])).then(self.asr_backend);
        let saved = commit(patch.clone())?;
        self.run_surfaces(&patch)?;
        if touches(&patch, &["ai_polish_enabled", "ai_polish_mode"]) {
            restart_sidecar_for_l3_env("ai_polish_enabled");
        }
        let backend_changed = backend_before.is_some_and(|before| before != (self.asr_backend)());
        match engine_restart(
            needs_restart,
            touches(&patch, &["asr_compute_profile"]),
            backend_changed,
        ) {
            Some(EngineRestart::Backend) => restart_sidecar_for_asr_compute("asr_backend"),
            Some(EngineRestart::Compute) => restart_sidecar_for_asr_compute("asr_compute_profile"),
            None => {}
        }
        sync_sidecar_runtime_snapshot_best_effort("settings_patch");
        Ok(saved)
    }
}

/// The body of a revision-checked settings patch command: parse the revision the renderer sent
/// back, run `apply` under it, and answer with the committed snapshot. A malformed revision is
/// refused as a conflict and nothing is applied.
pub fn apply_at_revision<B>(
    patch: serde_json::Value,
    expected_revision: Option<&str>,
    apply: impl FnOnce(serde_json::Value, Option<u64>) -> Result<(B, u64), String>,
) -> Result<rightkit_app_settings::RevisionedSnapshot<B>, String> {
    let expected = expected_revision
        .map(rightkit_app_settings::parse_revision)
        .transpose()?;
    let (values, revision) = apply(patch, expected)?;
    Ok(rightkit_app_settings::RevisionedSnapshot {
        values,
        revision: revision.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_patch_runs_under_the_parsed_revision_and_a_malformed_one_applies_nothing() {
        let saved = apply_at_revision(json!({}), Some("7"), |_, expected| Ok((expected, 8)))
            .expect("applied");
        assert_eq!(saved.values, Some(7));
        assert_eq!(saved.revision, "8");
        let refused = apply_at_revision::<()>(json!({}), Some("x"), |_, _| {
            panic!("must not apply")
        });
        assert!(refused.is_err_and(|error| error.starts_with("revision_conflict: ")));
    }

    #[test]
    fn one_restart_covers_a_backend_and_a_compute_change() {
        assert_eq!(
            engine_restart(true, true, true),
            Some(EngineRestart::Backend)
        );
        assert_eq!(
            engine_restart(true, true, false),
            Some(EngineRestart::Compute)
        );
        assert_eq!(engine_restart(true, false, false), None);
        assert_eq!(engine_restart(false, true, true), None);
    }

    static PILL_RUNS: AtomicUsize = AtomicUsize::new(0);
    static SOUND_RUNS: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn only_the_surfaces_of_the_patched_keys_run() {
        let effects = SettingsEffects {
            surfaces: &[
                SettingsEffect {
                    keys: &["pill"],
                    run: || {
                        PILL_RUNS.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    },
                },
                SettingsEffect {
                    keys: &["sound_on", "sound_volume"],
                    run: || {
                        SOUND_RUNS.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    },
                },
            ],
            requires_engine_restart: |_| false,
            asr_backend: String::new,
        };
        assert_eq!(
            effects.run_surfaces(&json!({ "sound_on": true, "sound_volume": 1 })),
            Ok(())
        );
        assert_eq!(PILL_RUNS.load(Ordering::SeqCst), 0);
        assert_eq!(SOUND_RUNS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_failed_save_is_the_answer() {
        let effects = SettingsEffects {
            surfaces: &[],
            requires_engine_restart: |_| false,
            asr_backend: String::new,
        };
        let saved: Result<(), String> = effects.apply(json!({}), |_| Err("locked".into()));
        assert_eq!(saved, Err("locked".to_string()));
    }
}
