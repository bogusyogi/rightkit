//! Package pins and the inputs the import graph cannot see (Pulse#785, Pulse#786), asked through
//! the production `impact` and `federate` operations on two real scratch repositories.
//!
//! - `impact Cargo.lock` lists the notice and legal-manifest files;
//! - `impact` on a `build.rs` lists the Rust file that reads its `cargo:rustc-env` key with `env!`;
//! - a registry pin in a consumer `Cargo.toml` or `package.json` is bridged to the provider
//!   repository's crate or package by the exact name, and a federated `impact` on the provider's
//!   crate root lists the consumer's manifest; a pin nobody provides and a `path` dependency are
//!   no bridge.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rightkit_repo_graph::api::{BlueprintApi, BlueprintRequest, BlueprintResponse};
use rightkit_repo_graph::{cli, model::Operation, native_blueprint_operation, CancellationToken};
use serde_json::{json, Value};

const PROVIDER_FILES: &[(&str, &str)] = &[
    ("Cargo.lock", "version = 3\n"),
    ("NOTICE", "notices\n"),
    ("legal/receipt.json", "{\"licenses\": []}\n"),
    (
        "crates/fixture-lib/Cargo.toml",
        "[package]\nname = \"rightkit-fixture-lib\"\nversion = \"1.2.3\"\n",
    ),
    (
        "crates/fixture-lib/src/lib.rs",
        "pub fn answer() -> u32 {\n    1\n}\n",
    ),
    (
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
    ),
    (
        "app/build.rs",
        "fn main() {\n    println!(\"cargo:rustc-env=FIXTURE_STAMP=1\");\n}\n",
    ),
    (
        "app/src/main.rs",
        "const STAMP: &str = env!(\"FIXTURE_STAMP\");\nfn main() {\n    let _ = STAMP;\n}\n",
    ),
    (
        "packages/lib/package.json",
        "{\n  \"name\": \"@fixture/lib\",\n  \"version\": \"1.0.0\"\n}\n",
    ),
];

const CONSUMER_FILES: &[(&str, &str)] = &[
    (
        "qa/steps/Cargo.toml",
        "[package]\nname = \"fixture-steps\"\nversion = \"0.1.0\"\n\n[dependencies]\nrightkit-fixture-lib = \"=1.2.3\"\nserde = { version = \"1\", features = [] }\nlocal-helper = { path = \"../local\" }\n",
    ),
    ("qa/steps/src/main.rs", "fn main() {}\n"),
    (
        "web/package.json",
        "{\n  \"name\": \"web\",\n  \"dependencies\": {\n    \"@fixture/lib\": \"1.0.0\",\n    \"left-pad\": \"file:../left-pad\"\n  }\n}\n",
    ),
];

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-pin-bridge-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=pin-bridge",
            "-c",
            "user.email=pin-bridge@example.invalid",
        ])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn repository(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = scratch(name);
    for (path, text) in files {
        let target = root.join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("create folder");
        fs::write(target, text).expect("write file");
    }
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "repository"]);
    root
}

fn ask(root: &Path, id: &str, method: Operation, input: Value) -> BlueprintResponse {
    let mut request = BlueprintRequest::new(id, method, root.to_string_lossy().into_owned());
    request.deadline_ms = 30_000;
    for (key, value) in input.as_object().expect("input object") {
        request.input[key] = value.clone();
    }
    native_blueprint_operation().dispatch(request, CancellationToken::new())
}

fn impacted_paths(root: &Path, id: &str, seed: &str) -> BTreeSet<String> {
    let response = ask(root, id, Operation::Impact, json!({ "seed": seed }));
    assert!(response.ok, "impact {seed} failed: {:?}", response.error);
    let result = response.result.expect("impact result");
    result["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| node["path"].as_str().map(str::to_owned))
        .collect()
}

fn impacted_names(root: &Path, id: &str, seed: &str) -> BTreeSet<String> {
    let response = ask(root, id, Operation::Impact, json!({ "seed": seed }));
    assert!(response.ok, "impact {seed} failed: {:?}", response.error);
    let result = response.result.expect("impact result");
    result["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| node["name"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn pins_notices_and_env_keys_reach_impact_and_the_federated_bridge() {
    if !crate::alone(concat!(
        module_path!(),
        "::pins_notices_and_env_keys_reach_impact_and_the_federated_bridge"
    )) {
        return;
    }
    let provider = repository("provider", PROVIDER_FILES);
    let consumer = repository("consumer", CONSUMER_FILES);
    let state = scratch("state");
    assert!(rightkit_repo_graph::graph_dir::set_state_root(state));
    for (label, root) in [("provider", &provider), ("consumer", &consumer)] {
        let built = cli::run_one_shot(
            format!("pin-build-{label}"),
            Operation::Build,
            root.to_string_lossy().into_owned(),
            Some(60_000),
        );
        assert!(built.ok, "build of {label} failed: {:?}", built.error);
    }

    let lock = impacted_paths(&provider, "pin-impact-lock", "Cargo.lock");
    for notice in ["NOTICE", "legal/receipt.json"] {
        assert!(
            lock.contains(notice),
            "impact Cargo.lock must name {notice}: {lock:?}"
        );
    }

    let build_script = impacted_paths(&provider, "pin-impact-build-rs", "app/build.rs");
    assert!(
        build_script.contains("app/src/main.rs"),
        "impact on the build script must name the file that reads its env key: {build_script:?}"
    );

    let crate_root = impacted_names(
        &provider,
        "pin-impact-crate-root",
        "crates/fixture-lib/src/lib.rs",
    );
    assert!(
        crate_root.contains("cargo:rightkit-fixture-lib"),
        "impact on a crate root must reach the crate's package contract: {crate_root:?}"
    );

    let repositories = json!([
        {"repoId": "provider", "repoRoot": provider.to_string_lossy()},
        {"repoId": "consumer", "repoRoot": consumer.to_string_lossy()},
    ]);
    let federated = cli::federate(
        provider.to_string_lossy().into_owned(),
        repositories,
        "impact",
        json!({ "seed": "crates/fixture-lib/src/lib.rs" }),
        None,
        Some(30_000),
    )
    .expect("federated impact");

    let bridged: BTreeSet<String> = federated["contractBridges"]
        .as_array()
        .into_iter()
        .flatten()
        .inspect(|bridge| assert_eq!(bridge["kind"], "package_pin", "{bridge}"))
        .filter_map(|bridge| bridge["address"].as_str().map(str::to_owned))
        .collect();
    let expected: BTreeSet<String> = ["cargo:rightkit-fixture-lib", "npm:@fixture/lib"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        bridged, expected,
        "only an exact name both repositories declare is bridged; serde and a path dependency are not: {federated}"
    );

    let consumers: BTreeSet<String> = federated["crossRepoImpact"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["address"] == "cargo:rightkit-fixture-lib")
        .flat_map(|entry| {
            entry["consumerFiles"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|path| path.as_str().map(str::to_owned))
        .collect();
    assert!(
        consumers.contains("qa/steps/Cargo.toml"),
        "federated impact on the provider's crate root must list the consumer's manifest: {federated}"
    );
    assert!(
        !federated["crossRepoImpact"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry["address"] == "npm:@fixture/lib"),
        "the npm package was not reached from this seed: {federated}"
    );
}
