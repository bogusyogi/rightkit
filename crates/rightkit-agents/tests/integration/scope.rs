//! No-SDK, no-HTTP scope invariant: this crate speaks vendor CLI protocols over stdio only.
//! The driver host (`src/driver_host` and its pipe, `src/vendor_mcp_pipe.rs`) supervises the
//! vendor CLIs on tokio with an MCP gateway, so the source scans cover the protocol modules
//! beside it. Changing a list below requires changing the design first.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN_DEPENDENCIES: &[&str] = &[
    // HTTP clients and servers
    "reqwest",
    "hyper",
    "axum",
    "ureq",
    "isahc",
    "surf",
    "attohttpc",
    "curl",
    "rightkit-http",
    // vendor SDKs and MCP
    "anthropic",
    "anthropic-sdk",
    "openai",
    "async-openai",
    "openai-api",
    "aws-sdk-bedrock",
    "rmcp",
    "mcp",
    "rust-mcp-sdk",
    // Node bridges
    "napi",
    "neon",
];

const FORBIDDEN_SOURCE_TOKENS: &[&str] = &[
    "api.anthropic.com",
    "api.openai.com",
    "chatgpt.com/backend-api",
    "generativelanguage.googleapis.com",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "reqwest::",
    "hyper::",
    "axum::",
];

/// This crate and the lower crate it re-exports.
fn crate_dirs() -> [PathBuf; 2] {
    let own = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let lower = own.join("../rightkit-agent-driver-host");
    [own, lower]
}

fn manifests() -> Vec<String> {
    crate_dirs()
        .iter()
        .map(|dir| fs::read_to_string(dir.join("Cargo.toml")).unwrap())
        .collect()
}

fn forbidden_dependency_hits(manifest: &str) -> Vec<String> {
    let mut hits = Vec::new();
    for line in manifest.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let name = if line.starts_with('[') {
            // `[dependencies.reqwest]` style tables name the crate in the header.
            line.trim_matches(|c| c == '[' || c == ']')
                .rsplit('.')
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        } else {
            line.split('=').next().unwrap_or("").trim().to_string()
        };
        if FORBIDDEN_DEPENDENCIES.contains(&name.as_str()) {
            hits.push(name);
        }
    }
    hits
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Every source file of both crates.
fn source_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in crate_dirs() {
        rs_files(&dir.join("src"), &mut files);
    }
    files
}

/// The protocol modules: every source file outside the driver host.
fn protocol_files() -> Vec<PathBuf> {
    let mut files = source_files();
    files.retain(|file| {
        !file
            .components()
            .any(|part| part.as_os_str() == "driver_host")
            && file.file_name().unwrap() != "vendor_mcp_pipe.rs"
    });
    assert!(!files.is_empty());
    files
}

fn forbidden_source_hits(text: &str) -> Vec<&'static str> {
    FORBIDDEN_SOURCE_TOKENS
        .iter()
        .copied()
        .filter(|token| text.contains(token))
        .collect()
}

#[test]
fn manifest_has_no_http_sdk_mcp_or_node_dependency() {
    for manifest in manifests() {
        let hits = forbidden_dependency_hits(&manifest);
        assert!(hits.is_empty(), "forbidden dependencies: {hits:?}");
    }
}

#[test]
fn source_names_no_vendor_api_host_key_or_http_runtime() {
    let mut hits = Vec::new();
    for file in protocol_files() {
        let text = fs::read_to_string(&file).unwrap();
        for token in forbidden_source_hits(&text) {
            hits.push(format!("{}: {token}", file.display()));
        }
    }
    assert!(hits.is_empty(), "forbidden source tokens: {hits:#?}");
}

#[test]
fn default_features_enable_nothing() {
    for text in manifests() {
        assert!(text.contains("default = []"));
    }
}

#[test]
fn no_fake_cli_ships_in_the_default_build() {
    for text in manifests() {
        assert!(!text.contains("[[bin]]") && !text.contains("[[example]]"));
        assert!(!text.contains("fake"), "no fake-cli feature or target");
    }
    let files = source_files();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        assert!(
            !source.contains("RK_FAKE_CLI") && !source.contains("fake_cli"),
            "{} names the test-only fake CLI",
            file.display()
        );
    }
}

/// `--permission-prompt-tool` normally names an MCP tool. The one use here passes the
/// literal `stdio` (the control channel on the child's own stdin/stdout), never an MCP tool,
/// and only `claude.rs` may spell it.
#[test]
fn permission_prompt_flag_is_only_the_stdio_control_channel() {
    for file in protocol_files() {
        let source = fs::read_to_string(&file).unwrap();
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        if name == "claude.rs" {
            assert_eq!(
                source.matches("--permission-prompt-tool").count(),
                1,
                "claude.rs spells the flag exactly once"
            );
            assert!(source.contains("(\"--permission-prompt-tool\", \"stdio\")"));
        } else {
            assert!(
                !source.contains("--permission-prompt-tool"),
                "{} names the permission prompt flag",
                file.display()
            );
        }
        // `claude.rs` spells the prefix once: the name it reports for a connector call, which
        // host guards recognise an outside tool by. It names no tool to the CLI.
        let connector_name = usize::from(name == "claude.rs");
        assert_eq!(
            source.matches("mcp__").count(),
            connector_name,
            "{} names an MCP tool",
            file.display()
        );
        if name == "claude.rs" {
            assert!(source.contains("Some(format!(\"mcp__{server}__{name}\"))"));
        }
    }
}
