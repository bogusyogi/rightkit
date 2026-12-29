//! SARIF export of a built repository, through the public query entry point.

use rightkit_repo_graph::cli;
use rightkit_repo_graph::Operation;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use tempfile::{tempdir, TempDir};

const RUST_LIB: &str = "pub fn compute_total(items: &[u32]) -> u32 {\n    items.iter().sum()\n}\n\npub fn report(items: &[u32]) -> u32 {\n    compute_total(items)\n}\n";

const TS_UTIL: &str =
    "export function formatPrice(n: number): string {\n  return '$' + n.toFixed(2);\n}\n";
const TS_APP: &str = "import { formatPrice } from './util';\nexport function renderCart(n: number): string {\n  return formatPrice(n);\n}\n";
const PY_HELPERS: &str = "def normalize_name(value):\n    return value.strip()\n";
const PY_MAIN: &str = "from .helpers import normalize_name\n\ndef clean_input(value):\n    return normalize_name(value)\n\ndef handle_request(value):\n    return clean_input(value)\n";

/// Serializes the journeys of this file. Each one builds its own repository, but the freshness
/// probe runs bounded git calls and index builds that compete for the CPU when the tests run in
/// parallel, so a sibling journey can miss a probe budget and read "unavailable" (#441). The
/// budgets themselves are unchanged.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Git with an empty global and system configuration (`config`), no signing and no hooks.
fn isolated_git(config: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    command
        .env("GIT_CONFIG_GLOBAL", config)
        .env("GIT_CONFIG_SYSTEM", config)
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath="]);
    command
}

fn git(root: &Path, args: &[&str]) {
    let config = tempfile::NamedTempFile::new().unwrap();
    let out = isolated_git(config.path())
        .args(args)
        .current_dir(root)
        .output()
        .expect("git available");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// Multi-language repository committed to git; `.agent/` (Blueprint's own store) is ignored.
fn fixture() -> TempDir {
    let root = tempdir().unwrap();
    let r = root.path();
    git(r, &["init", "--quiet"]);
    git(r, &["config", "user.email", "e2e@example.invalid"]);
    git(r, &["config", "user.name", "E2E"]);
    write(r, ".gitignore", ".agent/\nnode_modules/\nignored_dir/\n");
    write(r, "src/lib.rs", RUST_LIB);
    write(r, "web/util.ts", TS_UTIL);
    write(r, "web/app.ts", TS_APP);
    write(r, "svc/helpers.py", PY_HELPERS);
    write(r, "svc/main.py", PY_MAIN);
    git(r, &["add", "-A"]);
    git(r, &["commit", "--quiet", "-m", "seed"]);
    root
}

fn root_str(root: &Path) -> String {
    root.to_string_lossy().into_owned()
}

fn build(root: &Path) -> Value {
    let response = cli::run_one_shot("e2e-build", Operation::Build, root_str(root), Some(120_000));
    assert!(response.ok, "build failed: {:?}", response.error);
    response.result.expect("build result")
}

#[test]
fn findings_export_sarif_after_build() {
    if !crate::alone(concat!(
        module_path!(),
        "::findings_export_sarif_after_build"
    )) {
        return;
    }
    let _serial = serial();
    let repo = fixture();
    let r = repo.path();
    build(r);
    let sarif = cli::run_query(
        "e2e-sarif",
        Operation::FindingsSarif,
        root_str(r),
        json!({}),
        Some(30_000),
    )
    .expect("sarif");
    assert_eq!(sarif["kind"], "findings.sarif");
    let findings = cli::run_query(
        "e2e-findings",
        Operation::FindingsGet,
        root_str(r),
        json!({}),
        Some(30_000),
    )
    .expect("findings");
    assert_eq!(findings["kind"], "findings.get");
}

#[test]
fn findings_over_changed_files_are_not_called_current() {
    if !crate::alone(concat!(
        module_path!(),
        "::findings_over_changed_files_are_not_called_current"
    )) {
        return;
    }
    let _serial = serial();
    let repo = fixture();
    let r = repo.path();
    write(r, "web/broken.ts", "import { x } from \"./gone.js\";\n");
    build(r);
    let ask = |input: Value| {
        cli::run_query(
            "e2e-findings",
            Operation::FindingsGet,
            root_str(r),
            input,
            Some(30_000),
        )
        .expect("findings")
    };
    // "." is the whole repository, not a filter that matches nothing.
    let all = ask(json!({}));
    assert_eq!(ask(json!({"paths": ["."]}))["findings"], all["findings"]);
    write(r, "web/util.ts", "export const changed = 1;\n");
    assert_eq!(ask(json!({}))["freshness"], "stale");
}
