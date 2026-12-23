//! The build stamp a release puts beside its program.

use serde_json::Value;

/// `build-stamp.json` beside the running program, or in the bundle's `Resources`.
pub fn build_stamp() -> Option<Value> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let bytes = [
        dir.join("build-stamp.json"),
        dir.join("../Resources/build-stamp.json"),
    ]
    .into_iter()
    .find_map(|path| std::fs::read(path).ok())?;
    serde_json::from_slice(&bytes).ok()
}
