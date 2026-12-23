//! `TAURI_CONFIG` for a build whose target OS is not the host's.

use crate::env;

/// The broker's patch, which drops the sidecars only.
const SIDECARS_ONLY: &str = r#"{"bundle":{"externalBin":[]}}"#;
/// Also drops the resources, which a cross-target check does not have.
const NO_BUNDLE_FILES: &str = r#"{"bundle":{"externalBin":null,"resources":null}}"#;

/// Call before `tauri_build`. For a foreign target OS, when `TAURI_CONFIG` is unset or holds the
/// sidecars-only patch, it is replaced by one that drops both sidecars and resources. A
/// `TAURI_CONFIG` the caller set to anything else is left alone.
pub fn relax_foreign_target_bundle() {
    let foreign = env::target_os().is_some_and(|target| target != std::env::consts::OS);
    if needs_patch(
        foreign,
        env::tauri_config_is_set(),
        env::tauri_config().as_deref(),
    ) {
        env::set_tauri_config(NO_BUNDLE_FILES);
    }
}

fn needs_patch(foreign: bool, is_set: bool, config: Option<&str>) -> bool {
    foreign && (!is_set || config == Some(SIDECARS_ONLY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_foreign_target_without_its_own_config_is_patched() {
        assert!(needs_patch(true, false, None));
        assert!(needs_patch(true, true, Some(SIDECARS_ONLY)));
        assert!(!needs_patch(true, true, Some("{}")));
        assert!(!needs_patch(true, true, None));
        assert!(!needs_patch(false, false, None));
        assert!(!needs_patch(false, true, Some(SIDECARS_ONLY)));
    }
}
