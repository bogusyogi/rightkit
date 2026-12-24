//! The build stamp a release puts beside its program.

use serde_json::{Value, json};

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

/// The version answer: `version` with the commit and tree hash of the build stamp.
pub fn version_value(version: Value) -> Value {
    let stamp = build_stamp();
    let field = |key: &str| {
        stamp
            .as_ref()
            .and_then(|s| s.get(key).cloned())
            .unwrap_or(Value::Null)
    };
    json!({"schema_version":1,"version":version,"commit":field("commit"),"tree_sha256":field("tree_sha256")})
}
