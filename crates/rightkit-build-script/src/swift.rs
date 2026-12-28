//! A SwiftPM package built in release and linked statically into a Rust binary.

use crate::env;
use rightkit_child_process::command_std;
use std::path::{Path, PathBuf};

/// Where the OS keeps the Swift runtime libraries; a binary linking Swift needs it on its rpath.
pub const RUNTIME_RPATH: &str = "-Wl,-rpath,/usr/lib/swift";

/// The package to build and what the Rust binary must link with it.
pub struct SwiftPackage<'a> {
    /// The folder holding `Package.swift`.
    pub package_dir: &'a Path,
    /// The static library product.
    pub library: &'a str,
    /// The SwiftPM scratch folder, created under `OUT_DIR`.
    pub scratch_name: &'a str,
    /// Apple frameworks to link.
    pub frameworks: &'a [&'a str],
}

/// Runs a code generator the package's sources depend on, before the package is built. The build
/// script reruns when the script or any of `inputs` changes.
pub fn generate(program: &str, script: &Path, inputs: &[&Path]) -> Result<(), String> {
    for path in inputs.iter().chain([&script]) {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    match command_std(program).arg(script).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("code generation failed: {status}")),
        Err(error) => Err(format!("failed to start code generation: {error}")),
    }
}

/// Builds the package for the target architecture and prints the link instructions. The build
/// script reruns when `SWIFT_EXEC` or a file of the package changes.
pub fn build_static_library(package: &SwiftPackage<'_>) -> Result<(), String> {
    build_library(package, false)
}

/// Dedicated offscreen QA targets only. Keep the normal release flags unchanged.
pub fn build_offscreen_qa_library(package: &SwiftPackage<'_>) -> Result<(), String> {
    build_library(package, true)
}

fn build_library(package: &SwiftPackage<'_>, offscreen: bool) -> Result<(), String> {
    let library = package.library;
    let scratch_dir = env::out_dir()?.join(package.scratch_name);
    let arch = swift_arch(env::target_arch().as_deref())?;

    println!("cargo:rerun-if-env-changed=SWIFT_EXEC");
    for path in watched(package.package_dir)? {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let swift = env::swift_exec();
    let command = |extra: &[&str]| {
        let mut command = command_std(&swift);
        command
            .args([
                "build",
                "--disable-sandbox",
                "--build-system",
                "native",
                "--package-path",
            ])
            .arg(package.package_dir)
            .arg("--scratch-path")
            .arg(&scratch_dir)
            .args(["-c", "release", "--arch", arch])
            .args(extra);
        if offscreen {
            command.args(["-Xswiftc", "-DRIGHTKIT_OFFSCREEN_QA"]);
        }
        command
    };

    let build = command(&[])
        .status()
        .map_err(|error| format!("failed to start SwiftPM: {error}"))?;
    if !build.success() {
        return Err(format!("SwiftPM failed while building {library}: {build}"));
    }

    let bin_path = command(&["--show-bin-path"])
        .output()
        .map_err(|error| format!("failed to resolve SwiftPM output directory: {error}"))?;
    if !bin_path.status.success() {
        return Err(format!(
            "SwiftPM failed while resolving {library} output directory: {}",
            bin_path.status
        ));
    }
    let bin_path = String::from_utf8(bin_path.stdout)
        .map_err(|error| format!("SwiftPM output path is not UTF-8: {error}"))?;
    let bin_path = bin_path.trim();
    if bin_path.is_empty() {
        return Err(format!(
            "SwiftPM returned an empty {library} output directory"
        ));
    }

    for line in link_lines(bin_path, library, package.frameworks) {
        println!("{line}");
    }
    Ok(())
}

fn swift_arch(target_arch: Option<&str>) -> Result<&'static str, String> {
    match target_arch {
        Some("aarch64") => Ok("arm64"),
        Some("x86_64") => Ok("x86_64"),
        Some(arch) => Err(format!(
            "unsupported macOS Swift target architecture: {arch}"
        )),
        None => Err("missing CARGO_CFG_TARGET_ARCH".into()),
    }
}

/// Every file and folder below `package_dir`, without dot entries such as `.build`.
fn watched(package_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(package_dir).map_err(|error| {
        format!(
            "missing Swift package at {}: {error}",
            package_dir.display()
        )
    })?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!(
                "read Swift package entry in {}: {error}",
                package_dir.display()
            )
        })?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            let inner = watched(&path)?;
            paths.push(path);
            paths.extend(inner);
        } else {
            paths.push(path);
        }
    }
    Ok(paths)
}

fn link_lines(bin_path: &str, library: &str, frameworks: &[&str]) -> Vec<String> {
    let mut lines = vec![
        format!("cargo:rustc-link-search=native={bin_path}"),
        format!("cargo:rustc-link-lib=static={library}"),
    ];
    lines.extend(
        frameworks
            .iter()
            .map(|framework| format!("cargo:rustc-link-lib=framework={framework}")),
    );
    lines.push(format!("cargo:rustc-link-arg={RUNTIME_RPATH}"));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_architectures_map_to_swift_ones() {
        assert_eq!(swift_arch(Some("aarch64")).unwrap(), "arm64");
        assert_eq!(swift_arch(Some("x86_64")).unwrap(), "x86_64");
        assert!(swift_arch(Some("riscv64")).unwrap_err().contains("riscv64"));
        assert!(swift_arch(None).is_err());
    }

    #[test]
    fn link_lines_name_the_library_and_frameworks_in_order() {
        assert_eq!(
            link_lines("/out", "Panel", &["AppKit", "SwiftUI"]),
            [
                "cargo:rustc-link-search=native=/out",
                "cargo:rustc-link-lib=static=Panel",
                "cargo:rustc-link-lib=framework=AppKit",
                "cargo:rustc-link-lib=framework=SwiftUI",
                "cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift",
            ]
        );
    }

    #[test]
    fn every_source_is_watched_and_dot_entries_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Sources/Panel")).unwrap();
        std::fs::create_dir_all(root.join(".build")).unwrap();
        std::fs::write(root.join("Package.swift"), "").unwrap();
        std::fs::write(root.join("Sources/Panel/View.swift"), "").unwrap();
        std::fs::write(root.join(".build/out"), "").unwrap();

        let mut found = watched(root).unwrap();
        found.sort();
        let mut expected = [
            "Package.swift",
            "Sources",
            "Sources/Panel",
            "Sources/Panel/View.swift",
        ]
        .map(|path| root.join(path))
        .to_vec();
        expected.sort();
        assert_eq!(found, expected);
        assert!(watched(&root.join("absent")).is_err());
    }
}
