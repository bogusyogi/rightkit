//! Pulse #307 item 4: architecture orientation on a repository that has a `CODEOWNERS` file, a
//! manifest, a build configuration file and a document that makes claims about the anchor returns
//! the `owner`, `tests`, `component`, `config` and `governingClaims` sections as evaluated and populated,
//! not `not_evaluated`, `unavailable` or an empty list.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_repo_graph::{cli, graph_dir, model::Operation};
use serde_json::Value;

const ANCHOR: &str = "orient_target";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-orient-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("parent")).expect("create folder");
    fs::write(path, text).expect("write fixture file");
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@localhost")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@localhost")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn section<'a>(answer: &'a Value, key: &str) -> &'a Value {
    answer
        .get(key)
        .unwrap_or_else(|| panic!("the answer has no {key} section: {answer}"))
}

fn assert_populated(answer: &Value, key: &str, needle: &str) {
    let section = section(answer, key);
    assert_eq!(
        section["disposition"], "evaluated",
        "{key} is not evaluated: {section}"
    );
    let returned = section["returnedCount"].as_u64().unwrap_or(0);
    assert!(returned >= 1, "{key} is evaluated but empty: {section}");
    let items = section["items"].to_string();
    assert!(
        items.contains(needle),
        "{key} does not carry {needle}: {section}"
    );
}

#[test]
fn architecture_orientation_populates_owner_component_config_and_claims() {
    if !crate::alone(concat!(
        module_path!(),
        "::architecture_orientation_populates_owner_component_config_and_claims"
    )) {
        return;
    }
    let root = scratch("repo");
    let state = scratch("state");
    write(
        &root,
        "CODEOWNERS",
        "* @fixture/everyone\n/src/ @fixture/core-team\n",
    );
    write(
        &root,
        "Cargo.toml",
        "[package]\nname = \"orient-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &root,
        "src/lib.rs",
        &format!("pub fn {ANCHOR}(value: u32) -> u32 {{\n    value + 1\n}}\n"),
    );
    write(
        &root,
        "tests/orient_target_test.rs",
        &format!(
            "use orient_fixture::{ANCHOR};\n\n#[test]\nfn {ANCHOR}_adds_one() {{\n    assert_eq!({ANCHOR}(1), 2);\n}}\n"
        ),
    );
    write(
        &root,
        "docs/design.md",
        &format!(
            "# Design\n\nThe `{ANCHOR}` function in `src/lib.rs` must never allocate.\n\nThe `{ANCHOR}` function is required to stay pure.\n"
        ),
    );
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "fixture"]);

    assert!(graph_dir::set_state_root(state.clone()));
    let built = cli::run_one_shot(
        "orientation-build",
        Operation::Build,
        root.to_string_lossy().into_owned(),
        Some(60_000),
    );
    assert!(built.ok, "build failed: {:?}", built.error);

    let answer = cli::architecture_orientation(
        root.to_string_lossy().into_owned(),
        ANCHOR,
        Some(rightkit_repo_graph::model::MAX_DEADLINE_MS),
    )
    .expect("architecture orientation");

    assert_populated(&answer, "owner", "@fixture/core-team");
    assert_populated(&answer, "component", "orient-fixture");
    assert_populated(&answer, "config", "Cargo.toml");
    assert_populated(&answer, "tests", "orient_target_test");
    assert_populated(&answer, "governingClaims", "must never allocate");

    let constraints = section(&answer, "derivedConstraints");
    assert_eq!(
        constraints["disposition"], "evaluated",
        "derivedConstraints is not evaluated: {constraints}"
    );

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}
