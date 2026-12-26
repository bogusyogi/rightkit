//! What a settings change starts in the running application: the native surfaces that read a
//! setting, and the engine restarts.

use std::collections::BTreeMap;

use rightkit_dictation_core::settings::SettingsBlob;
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
        apply_patch(
            patch,
            self.requires_engine_restart,
            self.asr_backend,
            commit,
            |patch| self.run_surfaces(patch),
        )
    }
}

fn apply_patch<T>(
    patch: Value,
    requires_engine_restart: fn(&Value) -> bool,
    asr_backend: fn() -> String,
    commit: impl FnOnce(Value) -> Result<T, String>,
    run_surfaces: impl FnOnce(&Value) -> Result<(), String>,
) -> Result<T, String> {
    let needs_restart = requires_engine_restart(&patch);
    let backend_before = (needs_restart && touches(&patch, &["asr_backend"])).then(asr_backend);
    let saved = commit(patch.clone())?;
    // A failed surface is reported after the engine restart and sync, which the saved patch needs.
    let surfaces = run_surfaces(&patch);
    if touches(&patch, &["ai_polish_enabled", "ai_polish_mode"]) {
        restart_sidecar_for_l3_env("ai_polish_enabled");
    }
    let backend_changed = backend_before.is_some_and(|before| before != asr_backend());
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
    surfaces.map(|()| saved)
}

#[cfg(target_os = "macos")]
const PUSH_TO_TALK_KEY_SETTING: &str = "mac_push_to_talk_key";
#[cfg(not(target_os = "macos"))]
const PUSH_TO_TALK_KEY_SETTING: &str = "push_to_talk_key";

fn push_to_talk_key(settings: &SettingsBlob) -> String {
    #[cfg(target_os = "macos")]
    {
        settings.mac_push_to_talk_key_or_default()
    }
    #[cfg(not(target_os = "macos"))]
    {
        settings.push_to_talk_key_or_default()
    }
}

/// The settings effects of a dictation application: which setting each desktop surface reads.
/// A surface that is `None` does not exist on this platform.
#[derive(Clone, Copy)]
pub struct DictationSurfaces {
    /// The settings as they are stored now.
    pub settings: fn() -> SettingsBlob,
    /// Redraw the pill after `pill_visibility`.
    pub pill_visibility: fn() -> Result<(), String>,
    /// Reload after `sound_effects_on` or `sound_effects_volume`.
    pub action_sounds: Option<fn()>,
    pub push_to_talk: Option<fn(bool)>,
    /// Reads `mac_push_to_talk_key` on macOS and `push_to_talk_key` elsewhere.
    pub push_to_talk_key: Option<fn(&str)>,
    pub middle_mouse_recording: Option<fn(bool)>,
    /// Whether the patch changes something the engine reads only at its start.
    pub requires_engine_restart: fn(&Value) -> bool,
    /// The backend that is stored now.
    pub asr_backend: fn() -> String,
}

impl DictationSurfaces {
    /// Every optional surface absent; name the present ones over this.
    pub const fn new(
        settings: fn() -> SettingsBlob,
        pill_visibility: fn() -> Result<(), String>,
        requires_engine_restart: fn(&Value) -> bool,
        asr_backend: fn() -> String,
    ) -> Self {
        Self {
            settings,
            pill_visibility,
            action_sounds: None,
            push_to_talk: None,
            push_to_talk_key: None,
            middle_mouse_recording: None,
            requires_engine_restart,
            asr_backend,
        }
    }

    fn run_surfaces(&self, patch: &Value) -> Result<(), String> {
        if touches(patch, &["pill_visibility"]) {
            (self.pill_visibility)()?;
        }
        if touches(patch, &["sound_effects_on", "sound_effects_volume"]) {
            if let Some(reload) = self.action_sounds {
                reload();
            }
        }
        if touches(patch, &["push_to_talk"]) {
            if let Some(set) = self.push_to_talk {
                set((self.settings)().push_to_talk_or_default());
            }
        }
        if touches(patch, &[PUSH_TO_TALK_KEY_SETTING]) {
            if let Some(set) = self.push_to_talk_key {
                set(&push_to_talk_key(&(self.settings)()));
            }
        }
        if touches(patch, &["middle_mouse_recording"]) {
            if let Some(set) = self.middle_mouse_recording {
                set((self.settings)().middle_mouse_recording_or_default());
            }
        }
        Ok(())
    }

    /// The effects after stored values were put back without a patch: the input surfaces read their
    /// settings again, and a restored backend or compute profile restarts the engine.
    pub fn after_restore(&self, restored: &BTreeMap<String, Value>, context: &str) {
        let settings = (self.settings)();
        if let Some(set) = self.push_to_talk {
            set(settings.push_to_talk_or_default());
        }
        if let Some(set) = self.push_to_talk_key {
            set(&push_to_talk_key(&settings));
        }
        if let Some(set) = self.middle_mouse_recording {
            set(settings.middle_mouse_recording_or_default());
        }
        if restored.contains_key("asr_backend") {
            restart_sidecar_for_asr_compute("asr_backend");
        } else if restored.contains_key("asr_compute_profile") {
            restart_sidecar_for_asr_compute("asr_compute_profile");
        }
        sync_sidecar_runtime_snapshot_best_effort(context);
    }

    /// [`SettingsEffects::apply`] over these surfaces.
    pub fn apply<T>(
        &self,
        patch: Value,
        commit: impl FnOnce(Value) -> Result<T, String>,
    ) -> Result<T, String> {
        apply_patch(
            patch,
            self.requires_engine_restart,
            self.asr_backend,
            commit,
            |patch| self.run_surfaces(patch),
        )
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
        let refused =
            apply_at_revision::<()>(json!({}), Some("x"), |_, _| panic!("must not apply"));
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

    static SURFACE_CALLS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    fn record(call: String) {
        SURFACE_CALLS.lock().unwrap().push(call);
    }

    #[test]
    fn each_setting_reaches_its_own_surface_with_the_stored_value() {
        let surfaces = DictationSurfaces {
            action_sounds: Some(|| record("sounds".into())),
            push_to_talk: Some(|on| record(format!("ptt={on}"))),
            push_to_talk_key: Some(|key| record(format!("key={key}"))),
            middle_mouse_recording: Some(|on| record(format!("mouse={on}"))),
            ..DictationSurfaces::new(
                || SettingsBlob {
                    push_to_talk: Some(false),
                    push_to_talk_key: Some("desktop-key".into()),
                    mac_push_to_talk_key: Some("mac-key".into()),
                    middle_mouse_recording: Some(false),
                    ..SettingsBlob::default()
                },
                || {
                    record("pill".into());
                    Ok(())
                },
                |_| false,
                String::new,
            )
        };
        let (key_setting, other_setting, key) = if cfg!(target_os = "macos") {
            ("mac_push_to_talk_key", "push_to_talk_key", "key=mac-key")
        } else {
            (
                "push_to_talk_key",
                "mac_push_to_talk_key",
                "key=desktop-key",
            )
        };
        for (setting, expected) in [
            ("pill_visibility", "pill"),
            ("sound_effects_on", "sounds"),
            ("sound_effects_volume", "sounds"),
            ("push_to_talk", "ptt=false"),
            (key_setting, key),
            ("middle_mouse_recording", "mouse=false"),
        ] {
            assert_eq!(surfaces.run_surfaces(&json!({ setting: 1 })), Ok(()));
            assert_eq!(
                std::mem::take(&mut *SURFACE_CALLS.lock().unwrap()),
                [expected],
                "{setting}"
            );
        }
        assert_eq!(surfaces.run_surfaces(&json!({ other_setting: 1 })), Ok(()));
        assert!(SURFACE_CALLS.lock().unwrap().is_empty());
        let all = json!({
            "middle_mouse_recording": 1,
            "push_to_talk": 1,
            "pill_visibility": 1,
            "sound_effects_on": 1,
            (key_setting): 1,
        });
        assert_eq!(surfaces.run_surfaces(&all), Ok(()));
        assert_eq!(
            std::mem::take(&mut *SURFACE_CALLS.lock().unwrap()),
            ["pill", "sounds", "ptt=false", key, "mouse=false"]
        );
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
