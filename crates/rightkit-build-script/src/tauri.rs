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

/// The patch of a build that has no staged sidecar.
const NO_SIDECARS: &str = r#"{"bundle":{"externalBin":null}}"#;

/// Call before `tauri_build::build`, with `tauri_build::is_dev()`. A plain check or test must not require the staged
/// sidecar, so a dev build drops it, for `tauri_build` and for the crate's own `generate_context!`.
pub fn relax_dev_sidecars(dev: bool) {
    if let Some((patch, line)) = dev_patch(dev) {
        env::set_tauri_config(patch);
        println!("{line}");
    }
}

fn dev_patch(dev: bool) -> Option<(&'static str, String)> {
    dev.then(|| {
        (
            NO_SIDECARS,
            format!("cargo:rustc-env=TAURI_CONFIG={NO_SIDECARS}"),
        )
    })
}

fn needs_patch(foreign: bool, is_set: bool, config: Option<&str>) -> bool {
    foreign && (!is_set || config == Some(SIDECARS_ONLY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dev_build_drops_the_sidecars_and_a_release_build_keeps_them() {
        assert_eq!(dev_patch(false), None);
        assert_eq!(
            dev_patch(true),
            Some((
                NO_SIDECARS,
                r#"cargo:rustc-env=TAURI_CONFIG={"bundle":{"externalBin":null}}"#.to_string()
            ))
        );
    }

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
