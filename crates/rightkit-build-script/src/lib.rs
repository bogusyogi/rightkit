//! Build-script helpers for Right Suite apps. Each line builder returns the exact `cargo:` line
//! as a string, and the `emit_*` functions print them. The crate reads no product name: every
//! variable name an app's build identity uses comes in through [`IdentityVars`].
//!
//! [`env`] and [`tauri`] read the build environment. Feature `swift` builds and links a SwiftPM static
//! library; feature `windows-resources` embeds an app's manifest and icon. Without features the crate
//! has no dependencies.

pub mod acl;
pub mod env;
#[cfg(feature = "swift")]
pub mod swift;
pub mod tauri;
#[cfg(feature = "windows-resources")]
pub mod windows;
#[cfg(feature = "windows-icon")]
pub mod windows_icon;

use std::fs;
use std::path::Path;

/// Names of the build identity variables. With `prefix` `MAILRIGHT_BUILD_`, the commit variable is
/// `MAILRIGHT_BUILD_COMMIT`; the app's `build_info` reads it with `env!`.
#[derive(Debug, Clone, Copy)]
pub struct IdentityVars<'a> {
    /// Prefix of every identity variable, for example `MAILRIGHT_BUILD_`.
    pub prefix: &'a str,
    /// Variable the release tooling exports. Its value `release` (trimmed) requests a release
    /// build; any other value, or no value, is a dev build.
    pub release_var: &'a str,
}

/// Cargo profile name: the segment before `build` in `OUT_DIR` (`.../<profile>/build/<pkg>/out`),
/// else `profile` (the `PROFILE` variable), else `unknown`.
pub fn profile_name(out_dir: &str, profile: Option<&str>) -> String {
    let parts: Vec<&str> = out_dir.split(['/', '\\']).collect();
    if let Some(i) = parts.iter().rposition(|p| *p == "build") {
        if i > 0 && !parts[i - 1].is_empty() {
            return parts[i - 1].to_string();
        }
    }
    profile.unwrap_or("unknown").to_string()
}

/// The `cargo:rustc-env` and `cargo:rerun-if-*` lines of a build identity, in the order the app's
/// build script printed them. `profile` comes from [`profile_name`]; `release` is true only for a
/// release request; `overrides` is true when `Cargo.toml` carries a `RIGHTKIT OVERRIDE` line;
/// `has_lock` is true when `Cargo.lock` exists.
pub fn identity_lines(
    vars: &IdentityVars<'_>,
    profile: &str,
    release: bool,
    overrides: bool,
    has_lock: bool,
) -> Vec<String> {
    let p = vars.prefix;
    let requested = if release { "release" } else { "dev" };
    let mut lines = vec![
        format!("cargo:rustc-env={p}COMMIT=gate"),
        format!("cargo:rustc-env={p}COMMIT_SHORT=gate"),
        format!("cargo:rustc-env={p}DIRTY=0"),
        format!("cargo:rustc-env={p}TIME=reproducible"),
        format!("cargo:rustc-env={p}PROFILE={profile}"),
        format!("cargo:rustc-env={p}CHANNEL_REQUEST={requested}"),
        format!("cargo:rustc-env={p}OVERRIDES={}", u8::from(overrides)),
        format!("cargo:rerun-if-env-changed={}", vars.release_var),
        "cargo:rerun-if-changed=Cargo.toml".to_string(),
    ];
    if has_lock {
        lines.push("cargo:rerun-if-changed=Cargo.lock".to_string());
    }
    lines
}

/// Print this build's identity from the calling build script's environment: `CARGO_MANIFEST_DIR`
/// (`Cargo.toml`, `Cargo.lock`), `OUT_DIR` and `PROFILE`, and the release variable in `vars`.
/// Reads no git state and no clock, so the output is the same for the same inputs.
pub fn emit_build_identity(vars: &IdentityVars<'_>) {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let manifest = Path::new(&manifest);
    let overrides = fs::read_to_string(manifest.join("Cargo.toml"))
        .is_ok_and(|t| t.contains("RIGHTKIT OVERRIDE"));
    let release = std::env::var(vars.release_var)
        .ok()
        .is_some_and(|v| v.trim() == "release");
    let profile = profile_name(
        &std::env::var("OUT_DIR").unwrap_or_default(),
        std::env::var("PROFILE").ok().as_deref(),
    );
    let has_lock = manifest.join("Cargo.lock").exists();
    for line in identity_lines(vars, &profile, release, overrides, has_lock) {
        println!("{line}");
    }
}

/// The Common Controls v6 side-by-side dependency, without its `cargo:` prefix. Tauri's window
/// stack imports comctl32 v6 symbols, so the binary must name this dependency in its manifest.
const COMMON_CONTROLS: &str = "/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'";

/// Windows, app binary: the Common Controls dependency as a link argument.
pub fn windows_app_link_line() -> String {
    format!("cargo:rustc-link-arg={COMMON_CONTROLS}")
}

/// Windows, a secondary binary (the dev entry point): embed the manifest in it, then name the
/// same dependency. `tauri-build` embeds the manifest in the app's own binary only.
pub fn windows_bin_link_lines() -> Vec<String> {
    vec![
        "cargo:rustc-link-arg-bins=/MANIFEST:EMBED".to_string(),
        format!("cargo:rustc-link-arg-bins={COMMON_CONTROLS}"),
    ]
}

/// Windows, DLL planting: the loader resolves `bin`'s own imports from System32 only, never from
/// the folder the binary sits in.
pub fn windows_system32_imports_line(bin: &str) -> String {
    format!("cargo:rustc-link-arg-bin={bin}=/DEPENDENTLOADFLAG:0x800")
}

/// Print [`windows_system32_imports_line`] for `bin` when the build host is Windows with MSVC.
pub fn link_system32_imports(bin: &str) {
    if cfg!(all(windows, target_env = "msvc")) {
        println!("{}", windows_system32_imports_line(bin));
    }
}

/// Print the link arguments of the app binary for the target: Common Controls on Windows.
pub fn link_app() {
    if env::target_os().as_deref() == Some("windows") {
        println!("{}", windows_app_link_line());
    }
}

/// Print the link arguments of a secondary binary (the dev entry point) for the target: the
/// manifest on Windows, the Swift runtime path on macOS.
pub fn link_secondary_bin() {
    for line in secondary_bin_lines(env::target_os().as_deref()) {
        println!("{line}");
    }
}

fn secondary_bin_lines(target_os: Option<&str>) -> Vec<String> {
    match target_os {
        Some("windows") => windows_bin_link_lines(),
        Some("macos") => vec![macos_swift_rpath_line()],
        _ => Vec::new(),
    }
}

/// Print the rebuild triggers: the script runs again when one of `files` or of the environment
/// variables `vars` changes.
pub fn rerun_if_changed(files: &[&str], vars: &[&str]) {
    for file in files {
        println!("cargo:rerun-if-changed={file}");
    }
    for var in vars {
        println!("cargo:rerun-if-env-changed={var}");
    }
}

/// macOS: the Swift runtime search path, for binaries that link Swift libraries.
pub fn macos_swift_rpath_line() -> String {
    "cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secondary_binary_gets_the_arguments_of_its_target() {
        assert_eq!(secondary_bin_lines(Some("windows")).len(), 2);
        assert_eq!(
            secondary_bin_lines(Some("macos")),
            [macos_swift_rpath_line()]
        );
        assert!(secondary_bin_lines(Some("linux")).is_empty());
    }

    #[test]
    fn the_named_binary_loads_its_imports_from_system32() {
        assert_eq!(
            windows_system32_imports_line("app"),
            "cargo:rustc-link-arg-bin=app=/DEPENDENTLOADFLAG:0x800"
        );
    }

    #[test]
    fn profile_comes_from_the_out_dir_segment_before_build() {
        assert_eq!(
            profile_name("/x/out/release/build/app-1a2b/out", None),
            "release"
        );
        assert_eq!(
            profile_name("C:\\t\\debug\\build\\app-1\\out", Some("release")),
            "debug"
        );
    }

    #[test]
    fn profile_falls_back_to_profile_then_unknown() {
        assert_eq!(profile_name("/nowhere/out", Some("release")), "release");
        assert_eq!(profile_name("", None), "unknown");
        assert_eq!(profile_name("/build/out", None), "unknown");
    }

    #[test]
    fn identity_lines_keep_the_app_output() {
        let vars = IdentityVars {
            prefix: "MAILRIGHT_BUILD_",
            release_var: "MAILRIGHT_RELEASE_CHANNEL",
        };
        assert_eq!(
            identity_lines(&vars, "release", false, false, true),
            vec![
                "cargo:rustc-env=MAILRIGHT_BUILD_COMMIT=gate",
                "cargo:rustc-env=MAILRIGHT_BUILD_COMMIT_SHORT=gate",
                "cargo:rustc-env=MAILRIGHT_BUILD_DIRTY=0",
                "cargo:rustc-env=MAILRIGHT_BUILD_TIME=reproducible",
                "cargo:rustc-env=MAILRIGHT_BUILD_PROFILE=release",
                "cargo:rustc-env=MAILRIGHT_BUILD_CHANNEL_REQUEST=dev",
                "cargo:rustc-env=MAILRIGHT_BUILD_OVERRIDES=0",
                "cargo:rerun-if-env-changed=MAILRIGHT_RELEASE_CHANNEL",
                "cargo:rerun-if-changed=Cargo.toml",
                "cargo:rerun-if-changed=Cargo.lock",
            ]
        );
    }

    #[test]
    fn identity_lines_request_release_and_skip_missing_lock() {
        let vars = IdentityVars {
            prefix: "X_",
            release_var: "X_CHANNEL",
        };
        let lines = identity_lines(&vars, "debug", true, true, false);
        assert_eq!(lines[5], "cargo:rustc-env=X_CHANNEL_REQUEST=release");
        assert_eq!(lines[6], "cargo:rustc-env=X_OVERRIDES=1");
        assert_eq!(lines.len(), 9);
    }

    #[test]
    fn link_lines_keep_the_app_output() {
        assert_eq!(
            windows_app_link_line(),
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
        assert_eq!(
            windows_bin_link_lines(),
            vec![
                "cargo:rustc-link-arg-bins=/MANIFEST:EMBED".to_string(),
                "cargo:rustc-link-arg-bins=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'".to_string(),
            ]
        );
        assert_eq!(
            macos_swift_rpath_line(),
            "cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift"
        );
    }
}
