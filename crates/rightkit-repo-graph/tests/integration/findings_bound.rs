//! A request's own response budget (`maxBytes`) bounds every check made while it is answered, not
//! only the final envelope (Pulse orthic#36 7574608168). `findings get` on real sources is larger
//! than the 16 KiB default: before this, it failed with `blueprint_oversized` however large a budget
//! the caller named, because the answer was checked against the default inside the operation.
//!
//! The corpus is this repository's own `packages/agent-ui-settings/src`, real TypeScript with
//! package imports, built in a child process with the store outside the copy, as Membrane does.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_repo_graph::api::{BlueprintApi, BlueprintRequest};
use rightkit_repo_graph::{cli, model::Operation, native_blueprint_operation, CancellationToken};

const STEP: &str = "RK_FINDINGS_STEP";
const ROOT: &str = "RK_FINDINGS_ROOT";
const STATE: &str = "RK_FINDINGS_STATE";
const BUDGET: &str = "RK_FINDINGS_BUDGET";

fn corpus() -> PathBuf {
    package_sources("agent-ui-settings")
}

fn package_sources(package: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages")
        .join(package)
        .join("src")
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create corpus folder");
    for entry in fs::read_dir(from).expect("read corpus folder") {
        let entry = entry.expect("corpus entry");
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &target);
        } else {
            fs::copy(&path, &target).expect("copy corpus file");
        }
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "user.name=findings",
            "-c",
            "user.email=findings@example.invalid",
        ])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-findings-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn step(operation: &str, root: &Path, state: &Path, budget: Option<u64>) -> String {
    let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
    command
        .args([
            "--exact",
            "findings_bound::findings_child_step",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STEP, operation)
        .env(ROOT, root)
        .env(STATE, state);
    if let Some(budget) = budget {
        command.env(BUDGET, budget.to_string());
    }
    let output = command.output().expect("run child step");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{operation} step failed: {text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

/// The child side of [`step`]; does nothing when run as an ordinary test.
#[test]
fn findings_child_step() {
    let (Ok(operation), Ok(root), Ok(state)) = (
        std::env::var(STEP),
        std::env::var(ROOT),
        std::env::var(STATE),
    ) else {
        return;
    };
    assert!(rightkit_repo_graph::graph_dir::set_state_root(
        PathBuf::from(state)
    ));
    match operation.as_str() {
        "build" => {
            // The default of 2 s is for an interactive read; a cold build on a busy machine needs more.
            let response =
                cli::run_one_shot("findings-build", Operation::Build, root, Some(60_000));
            assert!(
                response.ok,
                "build failed: {}",
                serde_json::to_string(&response).unwrap_or_default()
            );
        }
        "findings" => {
            let mut request = BlueprintRequest::new("findings-get", Operation::FindingsGet, root);
            request.deadline_ms = rightkit_repo_graph::model::MAX_DEADLINE_MS;
            if let Ok(budget) = std::env::var(BUDGET) {
                request.input["maxBytes"] =
                    serde_json::json!(budget.parse::<u64>().expect("budget"));
            }
            let response = native_blueprint_operation().dispatch(request, CancellationToken::new());
            let size = serde_json::to_vec(&response).expect("encode").len();
            match (&response.result, &response.error) {
                (Some(result), _) => {
                    let mut reasons = std::collections::BTreeMap::<String, usize>::new();
                    for omission in result["omissions"].as_array().into_iter().flatten() {
                        let reason = omission["reason"].as_str().unwrap_or("").to_owned();
                        *reasons.entry(reason).or_default() += 1;
                    }
                    println!(
                        "FINDINGS=ok bytes={size} findings={} omissions={reasons:?}",
                        result["findings"].as_array().map_or(0, Vec::len)
                    )
                }
                (None, Some(error)) => println!("FINDINGS=error {}", error.code),
                (None, None) => println!("FINDINGS=empty"),
            }
        }
        other => panic!("unknown step {other}"),
    }
}

fn answer(text: &str) -> &str {
    text.lines()
        .find_map(|line| line.split_once("FINDINGS=").map(|(_, rest)| rest))
        .unwrap_or_else(|| panic!("no findings line in: {text}"))
}

#[test]
fn a_requested_budget_bounds_the_findings_answer() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_requested_budget_bounds_the_findings_answer"
    )) {
        return;
    }
    let root = scratch("corpus");
    let state = scratch("state");
    copy_tree(&corpus(), &root);
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "corpus"]);
    step("build", &root, &state, None);

    let default = step("findings", &root, &state, None);
    assert_eq!(
        answer(&default),
        "error blueprint_oversized",
        "the corpus must be larger than the default bound, or this test proves nothing: {default}"
    );

    let budgeted = step("findings", &root, &state, Some(1_048_576));
    let line = answer(&budgeted);
    assert!(
        line.starts_with("ok "),
        "a 1 MiB budget must hold the findings answer: {budgeted}"
    );
    let bytes: usize = line
        .split_whitespace()
        .find_map(|field| field.strip_prefix("bytes="))
        .and_then(|value| value.parse().ok())
        .expect("bytes");
    assert!(bytes > 16_384 && bytes <= 1_048_576, "answer size {bytes}");

    let tight = step("findings", &root, &state, Some(2_048));
    assert_eq!(
        answer(&tight),
        "error blueprint_oversized",
        "a budget smaller than the answer is still refused: {tight}"
    );
}

/// Published packages that type-check have no broken relative import, so findings on their real
/// sources must be empty. `settings-ui` and `media-ui` re-export types with `export type { .. }`,
/// and `agent-ui-approvals` imports with inline `type` modifiers; both read as missing bindings
/// before this version.
#[test]
fn published_packages_have_no_findings() {
    if !crate::alone(concat!(
        module_path!(),
        "::published_packages_have_no_findings"
    )) {
        return;
    }
    for package in ["agent-ui-approvals", "settings-ui", "media-ui"] {
        let root = scratch(&format!("{package}-corpus"));
        let state = scratch(&format!("{package}-state"));
        copy_tree(&package_sources(package), &root);
        git(&root, &["init", "-q"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "corpus"]);
        step("build", &root, &state, None);
        let text = step("findings", &root, &state, Some(1_048_576));
        assert!(
            answer(&text).contains(" findings=0 "),
            "{package}: findings on a package that type-checks: {text}"
        );
    }
}

/// The negative side of `published_packages_have_no_findings`: a type-only import or re-export of a
/// name the module does not export is still reported (BP001). The corpus is `settings-ui`'s real
/// sources with three lines appended to `backends.ts`, each naming a binding `core.ts` lacks.
#[test]
fn type_imports_of_missing_names_are_still_reported() {
    if !crate::alone(concat!(
        module_path!(),
        "::type_imports_of_missing_names_are_still_reported"
    )) {
        return;
    }
    let root = scratch("missing-corpus");
    let state = scratch("missing-state");
    copy_tree(&package_sources("settings-ui"), &root);
    let file = root.join("backends.ts");
    let mut text = fs::read_to_string(&file).expect("read backends.ts");
    text.push_str("\nimport { type NoSuchCoreExport } from \"./core\";\n");
    text.push_str("import { type AlsoNotExported as Renamed } from \"./core\";\n");
    text.push_str("export type { NeverExported } from \"./core\";\n");
    fs::write(&file, text).expect("write backends.ts");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(
        &root,
        &["commit", "-qm", "corpus with three missing type names"],
    );
    step("build", &root, &state, None);
    let text = step("findings", &root, &state, Some(1_048_576));
    assert!(
        answer(&text).contains(" findings=3 "),
        "each of the three missing type names is one finding: {text}"
    );
}

/// An import written with the `.js` extension of its compiled output resolves to the `.ts` source,
/// so only the `.js` specifier with no source behind it is `module-not-found` (BP002, rightkit#1839).
#[test]
fn a_js_specifier_resolves_to_its_typescript_source() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_js_specifier_resolves_to_its_typescript_source"
    )) {
        return;
    }
    let root = scratch("js-specifier");
    let state = scratch("js-specifier-state");
    fs::create_dir_all(root.join("src")).expect("create src");
    fs::write(root.join("src/core.ts"), "export const one = 1;\n").expect("write core.ts");
    fs::write(
        root.join("src/main.ts"),
        "import { one } from \"./core.js\";\nimport { two } from \"./gone.js\";\n",
    )
    .expect("write main.ts");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "js specifiers"]);
    step("build", &root, &state, None);
    let text = step("findings", &root, &state, Some(1_048_576));
    assert!(
        answer(&text).contains(" findings=1 "),
        "only ./gone.js is missing: {text}"
    );
}
