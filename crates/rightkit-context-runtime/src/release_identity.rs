//! Stable release identity and per-process boot identity.

use rightkit_fs::digest::sha256_bytes;
use std::sync::OnceLock;

const STAMP_FILE: &str = "build-stamp.json";

struct SourceIdentity {
    commit: String,
    tree: String,
    kind: &'static str,
}

fn lowercase_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn read_stamp() -> Option<(String, String)> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let bytes = [
        dir.join(STAMP_FILE),
        dir.join("..").join("Resources").join(STAMP_FILE),
    ]
    .iter()
    .find_map(|path| std::fs::read(path).ok())?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let commit = value.get("commit")?.as_str()?;
    let tree = value.get("tree_sha256")?.as_str()?;
    (lowercase_hex(commit, 40) && lowercase_hex(tree, 64))
        .then(|| (commit.to_string(), tree.to_string()))
}

/// The `build-stamp.json` shipped beside the executable; a build without one is `dev`.
fn identity() -> &'static SourceIdentity {
    static IDENTITY: OnceLock<SourceIdentity> = OnceLock::new();
    IDENTITY.get_or_init(|| match read_stamp() {
        Some((commit, tree)) => SourceIdentity {
            commit,
            tree,
            kind: "file",
        },
        None => SourceIdentity {
            commit: "0".repeat(40),
            tree: sha256_bytes(b"dev"),
            kind: "dev",
        },
    })
}

/// The source tree the shipped stamp names, or the `dev` digest.
pub fn source_tree_sha256() -> Option<&'static str> {
    Some(identity().tree.as_str())
}

/// The commit the shipped stamp names, or zeros in a `dev` build.
pub fn source_commit() -> Option<&'static str> {
    Some(identity().commit.as_str())
}

/// Where the identity came from: file or dev.
pub fn source_kind() -> &'static str {
    identity().kind
}

/// Stable across every process built from the same verified Membrane source tree.
pub fn release_generation() -> String {
    format!("sha256:{}", source_tree_sha256().unwrap_or("unknown"))
}

/// Native release target encoded without relying on Cargo's build-script-only `TARGET` value.
pub const fn target_triple() -> &'static str {
    if cfg!(all(
        target_arch = "x86_64",
        target_os = "windows",
        target_env = "msvc"
    )) {
        "x86_64-pc-windows-msvc"
    } else if cfg!(all(
        target_arch = "aarch64",
        target_os = "windows",
        target_env = "msvc"
    )) {
        "aarch64-pc-windows-msvc"
    } else if cfg!(all(target_arch = "x86_64", target_os = "macos")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(
        target_arch = "x86_64",
        target_os = "linux",
        target_env = "gnu"
    )) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(
        target_arch = "aarch64",
        target_os = "linux",
        target_env = "gnu"
    )) {
        "aarch64-unknown-linux-gnu"
    } else {
        "unsupported"
    }
}

/// Random per process. This remains separate from release identity so restarts are observable.
pub fn service_generation() -> &'static str {
    static GENERATION: OnceLock<String> = OnceLock::new();
    GENERATION
        .get_or_init(|| {
            let mut random = [0u8; 32];
            if getrandom::fill(&mut random).is_ok() {
                format!("sha256:{}", sha256_bytes(&random))
            } else {
                format!(
                    "sha256:{}",
                    sha256_bytes(
                        format!("{}:{}", std::process::id(), crate::time::now_iso()).as_bytes()
                    )
                )
            }
        })
        .as_str()
}

/// Which engine answered: its name, the host build, the executable's digest and the process id.
pub fn engine_identity(engine: &str) -> serde_json::Value {
    static DIGEST: OnceLock<Option<String>> = OnceLock::new();
    let digest = DIGEST.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        std::fs::read(exe).ok().map(|bytes| sha256_bytes(&bytes))
    });
    serde_json::json!({
        "engine": engine,
        "version": crate::paths::HOST_BUILD,
        "binarySha256": digest,
        "pid": std::process::id(),
    })
}
