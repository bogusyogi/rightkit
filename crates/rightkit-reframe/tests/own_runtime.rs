//! Reframe refuses a runtime library that its bundle's manifest does not vouch for. `configure`
//! looks beside the running program, so this test copies itself into a folder of its own and
//! runs the copy there. What counts as a match is tested in `rightkit-onnx`.

use std::path::Path;
use std::process::Command;

use rightkit_onnx::runtime_filename;
use sha2::{Digest, Sha256};

const CHILD: &str = "RIGHTKIT_REFRAME_OWN_RUNTIME_CHILD";

#[test]
fn child_configures_beside_a_tampered_library() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let refused = rightkit_reframe::ort_rt::configure()
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains(runtime_filename()) && refused.contains("has sha256"),
        "{refused}"
    );
    assert!(std::env::var_os("ORT_DYLIB_PATH").is_none());
}

#[test]
fn a_tampered_library_beside_the_program_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir
        .path()
        .join(if cfg!(windows) { "app.exe" } else { "app" });
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    write_tampered_bundle(&dir.path().join("runtime"));

    let child = Command::new(&program)
        .args(["--exact", "child_configures_beside_a_tampered_library"])
        .env(CHILD, "1")
        .env_remove("ORT_DYLIB_PATH")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && said.contains("1 passed"),
        "{said}"
    );
}

/// The library has the length the manifest gives, and other bytes.
fn write_tampered_bundle(runtime: &Path) {
    let genuine = b"genuine runtime";
    let digest: String = Sha256::digest(genuine)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::fs::create_dir(runtime).unwrap();
    std::fs::write(runtime.join(runtime_filename()), b"evil    runtime").unwrap();
    let manifest = serde_json::json!({
        "files": [{ "path": runtime_filename(), "sha256": digest, "bytes": genuine.len() }]
    });
    std::fs::write(runtime.join("manifest.json"), manifest.to_string()).unwrap();
}
