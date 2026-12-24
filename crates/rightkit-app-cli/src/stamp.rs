//! The build stamp a release puts beside its program.

use serde_json::{Value, json};
use std::sync::OnceLock;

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

/// The stamp's `key` when it is exactly `len` lowercase hex characters.
pub fn hex_field<'a>(stamp: &'a Value, key: &str, len: usize) -> Option<&'a str> {
    stamp.get(key)?.as_str().filter(|text| {
        text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The full commit id the stamp names.
pub fn commit() -> Option<String> {
    hex_field(&build_stamp()?, "commit", 40).map(str::to_string)
}

/// The first ten characters of [`commit`], else `dev`. Read once.
pub fn short_commit() -> &'static str {
    static COMMIT: OnceLock<String> = OnceLock::new();
    COMMIT.get_or_init(|| {
        commit().map_or_else(|| "dev".to_string(), |commit| commit[..10].to_string())
    })
}

/// `<version>+<short commit>`: how a program names its build to a peer.
pub fn versioned_build(version: &str) -> String {
    format!("{version}+{}", short_commit())
}
