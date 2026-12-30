//! A refresh equals a full build for the edges that depend on which files exist (Pulse#784,
//! #785, rightkit#2298): Rust `use` paths follow `Cargo.toml`, crate roots and the module files
//! present, and file-input edges follow whether the file an `include_str!` names exists. An
//! unchanged file's edges move when such a change lands elsewhere, so the refresh must derive it
//! again.
//!
//! Each case builds a small repository, edits it, refreshes, and compares the store row for row
//! with a full build of the edited tree. Each build and refresh runs in its own process (this test
//! binary re-run for one step), as Membrane runs them.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_db::rusqlite::{Connection, OpenFlags};
use rightkit_repo_graph::graph_dir::graph_db_path;
use rightkit_repo_graph::{cli, model::Operation};

const STEP: &str = "RK_RUST_INPUTS_STEP";
const ROOT: &str = "RK_RUST_INPUTS_ROOT";
const STATE: &str = "RK_RUST_INPUTS_STATE";

/// The longest deadline a refresh request may carry (the default is 2 s). A time budget for a
/// slow machine; no assertion depends on it.
const REFRESH_DEADLINE_MS: u64 = 30_000;

fn write(root: &Path, path: &str, text: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().expect("parent")).expect("create directory");
    fs::write(target, text).expect("write file");
}

/// Runs one Blueprint operation on `root` in a fresh process, with the graph store under `state`.
fn step(operation: &str, root: &Path, state: &Path) -> String {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "refresh_rust_inputs::child_step",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(STEP, operation)
        .env(ROOT, root)
        .env(STATE, state)
        .output()
        .expect("run child step");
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
fn child_step() {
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
            let response =
                cli::run_one_shot("rust-inputs-build", Operation::Build, root, Some(300_000));
            assert!(
                response.ok,
                "build failed: {}",
                serde_json::to_string(&response).unwrap_or_default()
            );
        }
        "refresh" => {
            let answer =
                cli::manual_refresh(root, Some(REFRESH_DEADLINE_MS)).expect("incremental refresh");
            println!(
                "REFRESH_MODE={}",
                answer
                    .get("refreshMode")
                    .and_then(|mode| mode.as_str())
                    .unwrap_or("")
            );
            println!(
                "REFRESH_BATCHES={}",
                answer
                    .get("batches")
                    .and_then(|batches| batches.as_u64())
                    .unwrap_or(0)
            );
        }
        other => panic!("unknown step {other}"),
    }
}

fn git(root: &Path, args: &[&str]) {
    let config = tempfile::NamedTempFile::new().expect("empty git config");
    let status = std::process::Command::new("git")
        .env("GIT_CONFIG_GLOBAL", config.path())
        .env("GIT_CONFIG_SYSTEM", config.path())
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=rk", "-c", "user.email=rk@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath="])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-rust-inputs-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// One graph state root for this test process: the store location is set once per process.
fn state_dir() -> PathBuf {
    static STATE_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    STATE_DIR.get_or_init(|| scratch("state")).clone()
}

/// Generation ids name the store's own build and differ between any two builds by design.
fn without_generation(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .filter(|(key, _)| key != "generationId")
                .map(|(key, value)| (key, without_generation(value)))
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(without_generation).collect())
        }
        other => other,
    }
}

/// Every edge row, with its table key first, and every file row; evidence is compared as content.
fn dump(root: &Path, state: &Path) -> Vec<String> {
    assert!(rightkit_repo_graph::graph_dir::set_state_root(
        state.to_path_buf()
    ));
    let connection =
        Connection::open_with_flags(graph_db_path(root), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open store read-only");
    let marker = root.to_string_lossy().replace('\\', "/");
    let mut lines = Vec::new();
    for (table, sql) in [
        (
            "edge",
            "SELECT id, kind || '|' || source || '|' || COALESCE(target, '') || '|' || resolved || '|' || COALESCE(confidence_tier, ''), evidence FROM edges",
        ),
        (
            "file",
            "SELECT path, COALESCE(content_hash, '') || '|' || COALESCE(language, '') || '|' || COALESCE(provider, '') || '|' || COALESCE(parse_status, ''), '[]' FROM files",
        ),
    ] {
        let mut statement = connection.prepare(sql).expect("prepare dump");
        let found = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .expect("query dump");
        for row in found {
            let (key, fields, evidence) = row.expect("row");
            let evidence = serde_json::from_str::<serde_json::Value>(&evidence)
                .map(without_generation)
                .map(|value| value.to_string())
                .unwrap_or(evidence);
            lines.push(format!("{table}|{key}|{fields}|{evidence}").replace(&marker, ""));
        }
    }
    lines.sort();
    lines
}

/// Builds the repository `setup` writes, applies `edit`, refreshes, and asserts the store equals a
/// full build of the edited tree and that the edit moved the stored edges (so the comparison is
/// not between two unchanged graphs).
fn refresh_equals_build(case: &str, setup: impl Fn(&Path), edit: impl Fn(&Path)) {
    refresh_equals_build_in(case, 0, setup, edit);
}

/// As [`refresh_equals_build`]; with `min_batches` above zero it also asserts the refresh took the
/// staged batches path (a delta too large for one partial refresh) in at least that many batches.
fn refresh_equals_build_in(
    case: &str,
    min_batches: u64,
    setup: impl Fn(&Path),
    edit: impl Fn(&Path),
) {
    let live = scratch(&format!("{case}-live"));
    let state = state_dir();
    setup(&live);
    git(&live, &["init", "-q"]);
    git(&live, &["add", "-A"]);
    git(&live, &["commit", "-q", "-m", "fixture"]);
    step("build", &live, &state);
    let before = dump(&live, &state);
    edit(&live);
    git(&live, &["add", "-A"]);
    git(&live, &["commit", "-q", "--allow-empty", "-m", "edit"]);
    let refreshed_by = step("refresh", &live, &state);
    assert!(
        refreshed_by.contains("REFRESH_MODE=incremental"),
        "{case}: the refresh did not take the incremental path: {refreshed_by}"
    );
    let batches = refreshed_by
        .lines()
        .find_map(|line| line.strip_prefix("REFRESH_BATCHES="))
        .and_then(|count| count.trim().parse::<u64>().ok())
        .unwrap_or_else(|| panic!("{case}: no batch count in {refreshed_by}"));
    if min_batches == 0 {
        assert_eq!(batches, 0, "{case}: the refresh batched: {refreshed_by}");
    } else {
        assert!(
            batches >= min_batches,
            "{case}: expected at least {min_batches} batches, got {batches}: {refreshed_by}"
        );
    }
    let fresh = scratch(&format!("{case}-fresh"));
    copy_tree(&live, &fresh);
    step("build", &fresh, &state);
    let refreshed = dump(&live, &state);
    let rebuilt = dump(&fresh, &state);
    let only_refreshed: Vec<&String> = refreshed
        .iter()
        .filter(|line| !rebuilt.contains(line))
        .collect();
    let only_rebuilt: Vec<&String> = rebuilt
        .iter()
        .filter(|line| !refreshed.contains(line))
        .collect();
    assert!(
        only_refreshed.is_empty() && only_rebuilt.is_empty(),
        "{case}: the refreshed store differs from a full build\nonly after refresh: {only_refreshed:#?}\nonly in the full build: {only_rebuilt:#?}"
    );
    assert_ne!(
        before
            .iter()
            .filter(|line| line.starts_with("edge|"))
            .collect::<Vec<_>>(),
        refreshed
            .iter()
            .filter(|line| line.starts_with("edge|"))
            .collect::<Vec<_>>(),
        "{case}: the edit left every edge as it was, so the case proves nothing"
    );
    let _ = fs::remove_dir_all(&live);
    let _ = fs::remove_dir_all(&fresh);
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create destination");
    for entry in fs::read_dir(from).expect("read source") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

const PACKAGE: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n";

/// `util.rs` imports `crate::foo::X`; until `foo.rs` exists that path lands on `lib.rs`.
#[test]
fn creating_a_module_file_moves_the_paths_that_name_it() {
    if !crate::alone(concat!(
        module_path!(),
        "::creating_a_module_file_moves_the_paths_that_name_it"
    )) {
        return;
    }
    refresh_equals_build(
        "module_created",
        |root| {
            write(root, "Cargo.toml", PACKAGE);
            write(root, "src/lib.rs", "pub mod util;\npub mod foo;\n");
            write(
                root,
                "src/util.rs",
                "use crate::foo::X;\npub fn f() { let _ = X; }\n",
            );
        },
        |root| write(root, "src/foo.rs", "pub struct X;\n"),
    );
}

/// `main.rs` uses the library `core_lib` of a package it does not yet depend on, a looser match;
/// the path dependency makes it a declared one.
#[test]
fn adding_a_path_dependency_moves_the_paths_through_the_library() {
    if !crate::alone(concat!(
        module_path!(),
        "::adding_a_path_dependency_moves_the_paths_through_the_library"
    )) {
        return;
    }
    refresh_equals_build(
        "path_dependency",
        |root| {
            write(root, "app/Cargo.toml", PACKAGE);
            write(
                root,
                "app/src/main.rs",
                "use core_lib::thing;\nfn main() { thing(); }\n",
            );
            write(
                root,
                "core/Cargo.toml",
                "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\n",
            );
            write(root, "core/src/lib.rs", "pub fn thing() {}\n");
        },
        |root| {
            write(
                root,
                "app/Cargo.toml",
                &format!("{PACKAGE}\n[dependencies]\ncore-lib = {{ path = \"../core\" }}\n"),
            );
        },
    );
}

/// `main.rs` names the library `core_lib` with no dependency declared (a name-only user, as with
/// `workspace = true`); creating `core/src/thing.rs` moves the path it names.
#[test]
fn creating_a_module_file_moves_a_name_only_library_user() {
    if !crate::alone(concat!(
        module_path!(),
        "::creating_a_module_file_moves_a_name_only_library_user"
    )) {
        return;
    }
    refresh_equals_build(
        "name_only_user",
        |root| {
            write(root, "app/Cargo.toml", PACKAGE);
            write(
                root,
                "app/src/main.rs",
                "use core_lib::thing::Thing;\nfn main() { let _ = Thing; }\n",
            );
            write(
                root,
                "core/Cargo.toml",
                "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\n",
            );
            write(root, "core/src/lib.rs", "pub mod thing;\n");
        },
        |root| write(root, "core/src/thing.rs", "pub struct Thing;\n"),
    );
}

/// `scripts/tool.rs` belongs to no crate, so `use widget::Thing;` falls back to a file-name match
/// anywhere in the repository; creating `elsewhere/widget.rs` gives it a match.
#[test]
fn creating_a_file_moves_the_suffix_match_of_an_unowned_file() {
    if !crate::alone(concat!(
        module_path!(),
        "::creating_a_file_moves_the_suffix_match_of_an_unowned_file"
    )) {
        return;
    }
    refresh_equals_build(
        "suffix_fallback",
        |root| {
            write(root, "Cargo.toml", PACKAGE);
            write(root, "src/lib.rs", "pub fn f() {}\n");
            write(
                root,
                "scripts/tool.rs",
                "use widget::Thing;\nfn main() { let _ = Thing; }\n",
            );
        },
        |root| write(root, "elsewhere/widget.rs", "pub struct Thing;\n"),
    );
}

/// `lib.rs` and `main.rs` share `src/`, so a module file belongs to the root whose `mod` line
/// reaches it. `foo.rs` is unchanged; removing the `mod foo;` line from `lib.rs` leaves it owned by
/// no root, and the edge its `use` made must be derived again, as a full build derives it.
#[test]
fn removing_a_mod_line_from_a_shared_directory_root_moves_the_files_it_owned() {
    if !crate::alone(concat!(
        module_path!(),
        "::removing_a_mod_line_from_a_shared_directory_root_moves_the_files_it_owned"
    )) {
        return;
    }
    refresh_equals_build(
        "mod_line_removed",
        |root| {
            write(root, "Cargo.toml", PACKAGE);
            write(root, "src/lib.rs", "pub mod foo;\npub mod bar;\n");
            write(root, "src/main.rs", "fn main() {}\n");
            write(
                root,
                "src/foo.rs",
                "use crate::bar::Y;\npub fn f() { let _ = Y; }\n",
            );
            write(root, "src/bar.rs", "pub struct Y;\n");
        },
        |root| write(root, "src/lib.rs", "pub mod bar;\n"),
    );
}

/// `main.rs` embeds `data.txt`, which does not exist until the edit creates it.
#[test]
fn creating_an_included_file_adds_its_file_input_edge() {
    if !crate::alone(concat!(
        module_path!(),
        "::creating_an_included_file_adds_its_file_input_edge"
    )) {
        return;
    }
    refresh_equals_build(
        "include_created",
        |root| {
            write(root, "Cargo.toml", PACKAGE);
            write(
                root,
                "src/main.rs",
                "const DATA: &str = include_str!(\"data.txt\");\nfn main() { let _ = DATA; }\n",
            );
        },
        |root| write(root, "src/data.txt", "data\n"),
    );
}

/// The reverse: deleting the embedded file removes the edge.
#[test]
fn deleting_an_included_file_removes_its_file_input_edge() {
    if !crate::alone(concat!(
        module_path!(),
        "::deleting_an_included_file_removes_its_file_input_edge"
    )) {
        return;
    }
    refresh_equals_build(
        "include_deleted",
        |root| {
            write(root, "Cargo.toml", PACKAGE);
            write(
                root,
                "src/main.rs",
                "const DATA: &str = include_str!(\"data.txt\");\nfn main() { let _ = DATA; }\n",
            );
            write(root, "src/data.txt", "data\n");
        },
        |root| fs::remove_file(root.join("src/data.txt")).expect("delete the included file"),
    );
}

/// A `Cargo.toml` edit re-derives every Rust file. The fillers are many files of many functions,
/// so the re-derived set is over the share rule and also over one batch's row budget: the refresh
/// runs in at least two staged batches, and the set is chosen once, before they are cut. `main.rs`
/// is not in the event and its content is unchanged, yet the path dependency moves the `core_lib`
/// edge it declares; whichever batch holds it must derive it again, and none may fail on the
/// budget by choosing the set again.
#[test]
fn a_manifest_edit_in_a_batched_refresh_moves_the_unchanged_files_edges() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_manifest_edit_in_a_batched_refresh_moves_the_unchanged_files_edges"
    )) {
        return;
    }
    refresh_equals_build_in(
        "batched_manifest",
        2,
        |root| {
            write(root, "app/Cargo.toml", PACKAGE);
            write(
                root,
                "app/src/main.rs",
                "use core_lib::thing;\nfn main() { thing(); }\n",
            );
            for index in 0..420 {
                let body: String = (0..300)
                    .map(|item| format!("pub fn filler_{index}_{item}() {{}}\n"))
                    .collect();
                write(root, &format!("app/src/filler_{index}.rs"), &body);
            }
            write(
                root,
                "core/Cargo.toml",
                "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\n",
            );
            write(root, "core/src/lib.rs", "pub fn thing() {}\n");
        },
        |root| {
            write(
                root,
                "app/Cargo.toml",
                &format!("{PACKAGE}\n[dependencies]\ncore-lib = {{ path = \"../core\" }}\n"),
            );
        },
    );
}

/// Rule (b), the name form: a modify-only change to a library re-derives the packages that declare
/// it by name, here `workspace = true`, whose files hold edges into the library's modules.
#[test]
fn a_modify_of_a_library_moves_the_edges_of_a_workspace_name_dependent() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_modify_of_a_library_moves_the_edges_of_a_workspace_name_dependent"
    )) {
        return;
    }
    refresh_equals_build(
        "workspace_name_dependent",
        |root| {
            write(
                root,
                "Cargo.toml",
                "[workspace]\nmembers = [\"app\", \"core\"]\n\n[workspace.dependencies]\ncore-lib = { path = \"core\" }\n",
            );
            write(
                root,
                "app/Cargo.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ncore-lib = { workspace = true }\n",
            );
            write(
                root,
                "app/src/main.rs",
                "use core_lib::thing;\nfn main() { thing(); }\n",
            );
            write(
                root,
                "core/Cargo.toml",
                "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\n",
            );
            write(root, "core/src/lib.rs", "pub fn other() {}\n");
        },
        |root| {
            write(
                root,
                "core/src/lib.rs",
                "pub fn other() {}\npub fn thing() {}\n",
            )
        },
    );
}

#[test]
fn manifest_edit_keeps_the_crate_root_edge() {
    if !crate::alone(concat!(
        module_path!(),
        "::manifest_edit_keeps_the_crate_root_edge"
    )) {
        return;
    }
    refresh_equals_build(
        "crate_root_manifest",
        |root| {
            write(root, "Cargo.toml", PACKAGE);
            write(root, "src/lib.rs", "pub fn a() {}\n");
        },
        |root| {
            write(
                root,
                "Cargo.toml",
                &format!("{PACKAGE}description = \"x\"\n"),
            );
        },
    );
}

#[test]
fn repaired_crate_root_keeps_its_edge() {
    if !crate::alone(concat!(
        module_path!(),
        "::repaired_crate_root_keeps_its_edge"
    )) {
        return;
    }
    refresh_equals_build(
        "crate_root_dependent",
        |root| {
            write(root, "Cargo.toml", PACKAGE);
            write(
                root,
                "src/lib.rs",
                "mod helper;\nuse crate::helper::run;\npub fn a() { run(); }\n",
            );
        },
        |root| {
            write(
                root,
                "src/lib.rs",
                "mod helper;\nuse crate::helper::run;\npub fn a() { run(); }\npub fn b() {}\n",
            );
            git(root, &["add", "-A"]);
            git(root, &["commit", "-q", "-m", "first edit"]);
            step("refresh", root, &state_dir());
            write(root, "src/helper.rs", "pub fn run() {}\n");
        },
    );
}

#[test]
fn removed_tauri_command_loses_its_handler_edge() {
    if !crate::alone(concat!(
        module_path!(),
        "::removed_tauri_command_loses_its_handler_edge"
    )) {
        return;
    }
    refresh_equals_build(
        "tauri_both_sides",
        |root| {
            write(
                root,
                "a.ts",
                "import { invoke } from \"@tauri-apps/api/core\";\nexport function a() { void invoke(\"get_status\"); }\n",
            );
            write(
                root,
                "b.rs",
                "#[tauri::command]\npub fn get_status() -> u8 { 0 }\n",
            );
        },
        |root| {
            write(
                root,
                "a.ts",
                "import { invoke } from \"@tauri-apps/api/core\";\nexport function a() { void invoke(\"get_status\"); }\nexport const b = 1;\n",
            );
            write(root, "b.rs", "pub fn get_status() -> u8 { 0 }\n");
        },
    );
}

#[test]
fn entrypoint_facts_keep_the_program_and_no_argument() {
    if !crate::alone(concat!(
        module_path!(),
        "::entrypoint_facts_keep_the_program_and_no_argument"
    )) {
        return;
    }
    let facts = rightkit_repo_graph::providers::sql::extract_dockerfile_facts(
        "ENTRYPOINT [\"/usr/bin/app\", \"--password=hunter2\"]\nENTRYPOINT TOKEN=hunter2 run\nENTRYPOINT /bin/sh -c hunter2\n",
    );
    let names: Vec<&str> = facts.iter().map(|fact| fact.name.as_str()).collect();
    assert_eq!(names, ["app", "", "sh"]);
}

#[test]
fn full_build_reads_terraform_and_dockerfiles() {
    if !crate::alone(concat!(
        module_path!(),
        "::full_build_reads_terraform_and_dockerfiles"
    )) {
        return;
    }
    refresh_equals_build(
        "infra_text",
        |root| {
            write(root, "main.tf", "resource \"aws_s3_bucket\" \"logs\" {}\n");
            write(root, "Dockerfile", "FROM alpine:3\n");
        },
        |root| {
            write(root, "main.tf", "resource \"aws_s3_bucket\" \"data\" {}\n");
        },
    );
}
