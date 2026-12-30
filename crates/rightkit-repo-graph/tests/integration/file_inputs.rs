//! Files named without an import (Pulse#785). `include_str!`, `include_bytes!`, a `build.rs`
//! `rerun-if-changed`, a `Cargo.toml` path dependency or workspace member and a `package.json`
//! `file:` dependency or workspace member each store a CONFIGURES edge from the named file (the
//! input, the configurer) to the naming file (the reader), the direction `config.consumers` and the
//! orientation config section read, so `impact package.json` names the Rust file that embeds it.
//!
//! The repository is a small mixed Rust and Node workspace written to a scratch folder and built
//! in process.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rightkit_repo_graph::graph::{build_generation, GraphGeneration, GraphOptions};

const FILES: &[(&str, &str)] = &[
    (
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\", \"tools/missing\"]\n",
    ),
    (
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ncore = { path = \"../core\" }\n\n[dev-dependencies.extra]\npath = \"../extra\"\n",
    ),
    (
        "crates/core/Cargo.toml",
        "[package]\nname = \"core\"\nversion = \"0.1.0\"\n",
    ),
    (
        "crates/extra/Cargo.toml",
        "[package]\nname = \"extra\"\nversion = \"0.1.0\"\n",
    ),
    (
        "crates/app/src/main.rs",
        "const MANIFEST: &str = include_str!(\"../../../package.json\");\nconst TEMPLATE: &str = include_str!(\"data/template.txt\");\n// include_str!(\"data/commented.txt\")\nfn main() { let _ = (MANIFEST, TEMPLATE); }\n",
    ),
    ("crates/app/src/data/template.txt", "template\n"),
    ("crates/app/src/data/commented.txt", "commented\n"),
    (
        "crates/app/build.rs",
        "fn main() {\n    println!(\"cargo:rerun-if-changed=src/data/template.txt\");\n    println!(\"cargo:rerun-if-changed=build.rs\");\n}\n",
    ),
    (
        "package.json",
        "{\n  \"name\": \"root\",\n  \"workspaces\": [\"packages/*\"],\n  \"dependencies\": { \"local-lib\": \"file:packages/lib\" }\n}\n",
    ),
    ("packages/lib/package.json", "{ \"name\": \"local-lib\" }\n"),
    ("packages/other/package.json", "{ \"name\": \"other\" }\n"),
];

fn scratch(name: &str) -> PathBuf {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    loop {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rk-file-inputs-{}-{sequence}-{name}",
            std::process::id()
        ));
        let created = fs::create_dir(&dir);
        if matches!(&created, Err(error) if error.kind() == ErrorKind::AlreadyExists) {
            continue;
        }
        created.expect("scratch dir");
        return dir;
    }
}

fn write_all(root: &Path) {
    for (path, text) in FILES {
        let target = root.join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("create folder");
        fs::write(target, text).expect("write file");
    }
}

fn built() -> GraphGeneration {
    let root = scratch("workspace");
    write_all(&root);
    build_generation(&root, &GraphOptions::default()).expect("build graph")
}

/// `(source, target, relation)` of every file-input edge: the source is the named file, the
/// target the file that names it.
fn inputs(generation: &GraphGeneration) -> BTreeSet<(String, String, String)> {
    generation
        .edges
        .iter()
        .filter(|edge| {
            edge.evidence[0]["provider"] == "blueprint-file-inputs" && edge.kind == "CONFIGURES"
        })
        .map(|edge| {
            assert_eq!(edge.kind, "CONFIGURES");
            assert_eq!(edge.evidence[0]["resolved"], true);
            (
                edge.source.trim_start_matches("file:").to_owned(),
                edge.target
                    .as_deref()
                    .expect("target")
                    .trim_start_matches("file:")
                    .to_owned(),
                edge.evidence[0]["relation"]
                    .as_str()
                    .expect("relation")
                    .to_owned(),
            )
        })
        .collect()
}

fn triple(source: &str, target: &str, relation: &str) -> (String, String, String) {
    (source.to_owned(), target.to_owned(), relation.to_owned())
}

#[test]
fn include_macros_and_build_scripts_name_the_files_they_read() {
    if !crate::alone(concat!(
        module_path!(),
        "::include_macros_and_build_scripts_name_the_files_they_read"
    )) {
        return;
    }
    let found = inputs(&built());
    for expected in [
        triple("package.json", "crates/app/src/main.rs", "include_str"),
        triple(
            "crates/app/src/data/template.txt",
            "crates/app/src/main.rs",
            "include_str",
        ),
        triple(
            "crates/app/src/data/template.txt",
            "crates/app/build.rs",
            "rerun_if_changed",
        ),
    ] {
        assert!(
            found.contains(&expected),
            "missing {expected:?} in {found:?}"
        );
    }
    assert!(
        !found
            .iter()
            .any(|(source, _, _)| source == "crates/app/src/data/commented.txt"),
        "a commented include is not an edge: {found:?}"
    );
    assert!(
        !found.iter().any(|(source, target, _)| source == target),
        "a file never names itself: {found:?}"
    );
}

#[test]
fn manifests_name_their_members_and_path_dependencies() {
    if !crate::alone(concat!(
        module_path!(),
        "::manifests_name_their_members_and_path_dependencies"
    )) {
        return;
    }
    let found = inputs(&built());
    for expected in [
        triple("crates/app/Cargo.toml", "Cargo.toml", "workspace_member"),
        triple("crates/core/Cargo.toml", "Cargo.toml", "workspace_member"),
        triple("crates/extra/Cargo.toml", "Cargo.toml", "workspace_member"),
        triple(
            "crates/core/Cargo.toml",
            "crates/app/Cargo.toml",
            "path_dependency",
        ),
        triple(
            "crates/extra/Cargo.toml",
            "crates/app/Cargo.toml",
            "path_dependency",
        ),
        triple(
            "packages/lib/package.json",
            "package.json",
            "workspace_member",
        ),
        triple(
            "packages/other/package.json",
            "package.json",
            "workspace_member",
        ),
        triple(
            "packages/lib/package.json",
            "package.json",
            "package_file_dependency",
        ),
    ] {
        assert!(
            found.contains(&expected),
            "missing {expected:?} in {found:?}"
        );
    }
    assert!(
        !found
            .iter()
            .any(|(source, _, _)| source.contains("missing")),
        "a member that is not in the repository is not an edge: {found:?}"
    );
}

#[test]
fn impact_on_package_json_names_the_rust_file_that_embeds_it() {
    if !crate::alone(concat!(
        module_path!(),
        "::impact_on_package_json_names_the_rust_file_that_embeds_it"
    )) {
        return;
    }
    let generation = built();
    let readers: BTreeSet<&str> = generation
        .edges
        .iter()
        .filter(|edge| {
            edge.kind == "READS" && edge.evidence[0]["provider"] == "blueprint-file-inputs"
        })
        .filter(|edge| edge.target.as_deref() == Some("file:package.json"))
        .map(|edge| edge.source.as_str())
        .collect();
    assert!(
        readers.contains("file:crates/app/src/main.rs"),
        "{readers:?}"
    );
}
