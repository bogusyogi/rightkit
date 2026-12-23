//! The Windows application manifest and icon. Both files stay assets of the app.

use std::path::Path;

/// The manifest's text, for `tauri_build::WindowsAttributes::app_manifest`.
pub fn read_manifest(manifest: &Path) -> Result<String, String> {
    println!("cargo:rerun-if-changed={}", manifest.display());
    std::fs::read_to_string(manifest).map_err(|error| {
        format!(
            "failed to read Win32 application manifest at {}: {error}",
            manifest.display()
        )
    })
}

/// Has the MSVC linker embed the manifest into every binary of this package.
pub fn embed_manifest_in_bins(manifest: &Path) {
    for line in manifest_link_lines(manifest) {
        println!("{line}");
    }
}

fn manifest_link_lines(manifest: &Path) -> [String; 3] {
    [
        format!("cargo:rerun-if-changed={}", manifest.display()),
        "cargo:rustc-link-arg-bins=/MANIFEST:EMBED".to_string(),
        format!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        ),
    ]
}

/// Compiles a resource holding the manifest and the icon into the binary `bin`. The resource
/// script is written to `OUT_DIR/<bin>.rc`.
#[cfg(windows)]
pub fn embed_identity_and_icon(bin: &str, manifest: &Path, icon: &Path) -> Result<(), String> {
    let out_dir =
        crate::env::out_dir().map_err(|error| format!("resource directory (OUT_DIR): {error}"))?;
    let resource = out_dir.join(format!("{bin}.rc"));

    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rerun-if-changed={}", icon.display());

    std::fs::write(&resource, resource_script(manifest, icon)).map_err(|error| {
        format!(
            "failed to write Windows resource at {}: {error}",
            resource.display()
        )
    })?;

    embed_resource::compile_for(resource, [bin], embed_resource::NONE)
        .manifest_required()
        .map_err(|error| format!("failed to embed identity and icon into {bin}: {error}"))
}

#[cfg(any(windows, test))]
fn resource_script(manifest: &Path, icon: &Path) -> String {
    let rc_path = |path: &Path| path.to_string_lossy().replace('\\', "/");
    format!(
        "#define RT_MANIFEST 24\n1 RT_MANIFEST \"{}\"\n1 ICON \"{}\"\n",
        rc_path(manifest),
        rc_path(icon),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resource_script_uses_forward_slashes() {
        let script = resource_script(
            Path::new(r"C:\app\app.manifest"),
            Path::new(r"C:\app\i.ico"),
        );
        assert_eq!(
            script,
            "#define RT_MANIFEST 24\n1 RT_MANIFEST \"C:/app/app.manifest\"\n1 ICON \"C:/app/i.ico\"\n"
        );
    }

    #[test]
    fn the_linker_is_given_the_manifest() {
        let lines = manifest_link_lines(Path::new("app.manifest"));
        assert_eq!(lines[1], "cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        assert_eq!(
            lines[2],
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:app.manifest"
        );
    }

    #[test]
    fn a_missing_manifest_is_named_in_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("absent.manifest");
        let error = read_manifest(&missing).unwrap_err();
        assert!(error.contains("absent.manifest"), "{error}");
        std::fs::write(&missing, "<assembly/>").unwrap();
        assert_eq!(read_manifest(&missing).unwrap(), "<assembly/>");
    }
}
