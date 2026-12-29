//! Rust imports resolve to files (Pulse#784). A `use` or `extern crate` names a module of the
//! same crate (`crate::`, `self::`, `super::`, a child module) or the library of another crate of
//! the repository, and the stored IMPORTS edge lands on that module's file with a resolved tier,
//! so `impact <file> --direction in` lists the files that use it. A Rust file's module surface is
//! no longer `unsupported`.
//!
//! The repository is a two-crate workspace written to a scratch folder and built in process.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rightkit_repo_graph::graph::{build_generation, GraphGeneration, GraphOptions};

const FILES: &[(&str, &str)] = &[
    ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
    (
        "crates/pulse-core/Cargo.toml",
        "[package]\nname = \"pulse-core\"\nversion = \"0.1.0\"\n",
    ),
    (
        "crates/pulse-core/src/lib.rs",
        "pub mod model;\npub mod util;\npub use model::Thing;\n",
    ),
    (
        "crates/pulse-core/src/model.rs",
        "use crate::util::helper;\nuse super::util;\npub struct Thing;\n",
    ),
    (
        "crates/pulse-core/src/util/mod.rs",
        "pub mod inner;\npub fn helper() {}\n",
    ),
    (
        "crates/pulse-core/src/util/inner.rs",
        "use super::helper;\npub fn deep() { helper(); }\n",
    ),
    (
        "crates/pulse-app/Cargo.toml",
        "[package]\nname = \"pulse-app\"\nversion = \"0.1.0\"\n\n[dependencies]\npulse-core = { path = \"../pulse-core\" }\n",
    ),
    (
        "crates/pulse-app/src/main.rs",
        "use pulse_core::model::Thing;\nuse pulse_core::{util::helper, Thing as Other};\nuse std::fmt;\nfn main() { helper(); let _ = (Thing, Other); }\n",
    ),
];

const CORE: &str = "crates/pulse-core/src";
const APP_MAIN: &str = "crates/pulse-app/src/main.rs";

fn scratch(name: &str) -> PathBuf {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    loop {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rk-rust-imports-{}-{sequence}-{name}",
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

/// The files `source` imports through resolved IMPORTS edges, each with its confidence tier.
fn imported(generation: &GraphGeneration, source: &str) -> BTreeSet<(String, String)> {
    generation
        .edges
        .iter()
        .filter(|edge| edge.kind == "IMPORTS" && edge.source == format!("file:{source}"))
        .filter_map(|edge| {
            let target = edge.target.as_deref()?.strip_prefix("file:")?.to_owned();
            let tier = edge.evidence[0]["confidenceTier"].as_str()?.to_owned();
            Some((target, tier))
        })
        .collect()
}

fn files(generation: &GraphGeneration, source: &str) -> BTreeSet<String> {
    imported(generation, source)
        .into_iter()
        .map(|(target, _)| target)
        .collect()
}

#[test]
fn use_paths_resolve_to_module_files_with_a_resolved_tier() {
    if !crate::alone(concat!(
        module_path!(),
        "::use_paths_resolve_to_module_files_with_a_resolved_tier"
    )) {
        return;
    }
    let generation = built();

    let main = imported(&generation, APP_MAIN);
    let expected = [
        format!("{CORE}/model.rs"),
        format!("{CORE}/util/mod.rs"),
        format!("{CORE}/lib.rs"),
    ];
    for path in &expected {
        assert!(
            main.contains(&(path.clone(), "EXACT_RESOLUTION".to_owned())),
            "{APP_MAIN} must import {path} at EXACT_RESOLUTION, got {main:?}"
        );
    }
    assert_eq!(
        main.len(),
        expected.len(),
        "no heuristic or stray target: {main:?}"
    );

    assert!(
        files(&generation, &format!("{CORE}/model.rs")).contains(&format!("{CORE}/util/mod.rs")),
        "`use crate::util::helper` and `use super::util` land on util/mod.rs"
    );
    assert!(
        files(&generation, &format!("{CORE}/util/inner.rs"))
            .contains(&format!("{CORE}/util/mod.rs")),
        "`use super::helper` in util/inner.rs lands on its parent module util/mod.rs"
    );
    assert!(
        files(&generation, &format!("{CORE}/lib.rs")).contains(&format!("{CORE}/model.rs")),
        "`pub use model::Thing` names the child module model"
    );

    let external = generation
        .edges
        .iter()
        .filter(|edge| edge.kind == "IMPORTS" && edge.source == format!("file:{APP_MAIN}"))
        .find(|edge| edge.evidence[0]["specifier"] == "std::fmt")
        .expect("std::fmt edge");
    assert!(
        external.target.is_none(),
        "an external crate stays unresolved"
    );
}

#[test]
fn files_that_use_a_module_are_the_incoming_imports_of_its_file() {
    if !crate::alone(concat!(
        module_path!(),
        "::files_that_use_a_module_are_the_incoming_imports_of_its_file"
    )) {
        return;
    }
    let generation = built();
    let library = format!("file:{CORE}/lib.rs");
    let callers: BTreeSet<&str> = generation
        .edges
        .iter()
        .filter(|edge| edge.kind == "IMPORTS" && edge.target.as_deref() == Some(library.as_str()))
        .map(|edge| edge.source.as_str())
        .collect();
    let main = format!("file:{APP_MAIN}");
    assert_eq!(callers, BTreeSet::from([main.as_str()]));
}

#[test]
fn rust_module_surface_is_parsed_not_unsupported() {
    if !crate::alone(concat!(
        module_path!(),
        "::rust_module_surface_is_parsed_not_unsupported"
    )) {
        return;
    }
    let generation = built();
    let node = generation
        .nodes
        .iter()
        .find(|node| node.id == format!("file:{APP_MAIN}"))
        .expect("main.rs file node");
    let surface = &node.evidence[0]["moduleSurface"];
    assert_eq!(surface["parseStatus"], "ok");
    assert_eq!(surface["language"], "rust");
    let requests = surface["requests"].as_array().expect("requests");
    assert!(
        requests
            .iter()
            .any(|request| request["specifier"] == "pulse_core::model::Thing"),
        "{requests:?}"
    );
    let edge = generation
        .edges
        .iter()
        .find(|edge| edge.kind == "IMPORTS" && edge.source == format!("file:{APP_MAIN}"))
        .expect("an IMPORTS edge");
    assert_eq!(edge.evidence[0]["moduleSurface"]["parseStatus"], "ok");
}

const CRATE_ROOTS: &[(&str, &str)] = &[
    ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
    (
        "crates/dup/Cargo.toml",
        "[package]\nname = \"dup\"\nversion = \"0.1.0\"\n",
    ),
    (
        "crates/dup/src/lib.rs",
        "pub mod model;\npub struct Thing;\n",
    ),
    ("crates/dup/src/model.rs", "use super::Thing;\n"),
    (
        "crates/dup/src/main.rs",
        "mod cli;\nuse dup::model::Thing;\nfn main() { let _ = Thing; }\n",
    ),
    ("crates/dup/src/cli.rs", "use super::Thing;\n"),
    (
        "crates/alpha/Cargo.toml",
        "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n\n[lib]\nname = \"common\"\n",
    ),
    ("crates/alpha/src/lib.rs", "pub fn f() {}\n"),
    (
        "crates/beta/Cargo.toml",
        "[package]\nname = \"beta\"\nversion = \"0.1.0\"\n\n[lib]\nname = \"common\"\n",
    ),
    ("crates/beta/src/lib.rs", "pub fn f() {}\n"),
    (
        "crates/stray/Cargo.toml",
        "[package]\nname = \"stray\"\nversion = \"0.1.0\"\n",
    ),
    (
        "crates/stray/src/main.rs",
        "use common::f;\nfn main() { f(); }\n",
    ),
    (
        "crates/user/Cargo.toml",
        "[package]\nname = \"user\"\nversion = \"0.1.0\"\n\n[dependencies]\ncommon = { path = \"../alpha\" }\n",
    ),
    (
        "crates/user/src/main.rs",
        "use common::f;\nfn main() { f(); }\n",
    ),
    (
        "crates/clash/Cargo.toml",
        "[package]\nname = \"clash\"\nversion = \"0.1.0\"\n\n[dependencies]\ncommon = { path = \"../alpha\" }\n",
    ),
    (
        "crates/clash/src/main.rs",
        "mod common;\nuse common::g;\nfn main() { g(); }\n",
    ),
    ("crates/clash/src/common.rs", "pub fn g() {}\n"),
];

#[test]
fn lib_and_main_sharing_a_directory_are_separate_crate_roots() {
    if !crate::alone(concat!(
        module_path!(),
        "::lib_and_main_sharing_a_directory_are_separate_crate_roots"
    )) {
        return;
    }
    let root = scratch("roots");
    for (path, text) in CRATE_ROOTS {
        let target = root.join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("create folder");
        fs::write(target, text).expect("write file");
    }
    let generation = build_generation(&root, &GraphOptions::default()).expect("build graph");

    assert_eq!(
        files(&generation, "crates/dup/src/model.rs"),
        BTreeSet::from(["crates/dup/src/lib.rs".to_owned()]),
        "`super::` in a library module is the library root, not main.rs"
    );
    assert_eq!(
        files(&generation, "crates/dup/src/cli.rs"),
        BTreeSet::from(["crates/dup/src/main.rs".to_owned()]),
        "`super::` in a module main.rs declares is main.rs"
    );
    assert!(
        files(&generation, "crates/dup/src/main.rs").contains("crates/dup/src/model.rs"),
        "main.rs reaches the library by its crate name"
    );

    assert!(
        files(&generation, "crates/stray/src/main.rs").is_empty(),
        "a library name shared by two crates, neither a dependency, names no file"
    );
    assert_eq!(
        files(&generation, "crates/user/src/main.rs"),
        BTreeSet::from(["crates/alpha/src/lib.rs".to_owned()]),
        "the dependency's library wins over the other crate of the same name"
    );
    let clash = generation.edges.iter().filter(|edge| {
        edge.kind == "IMPORTS"
            && edge.source == "file:crates/clash/src/main.rs"
            && edge.evidence[0]["specifier"] == "common::g"
    });
    for edge in clash {
        assert!(
            edge.target.is_none(),
            "a module and a dependency crate of one name is ambiguous: no exact edge, got {:?}",
            edge.target
        );
    }
}

const DISCOVERY: &[(&str, &str)] = &[
    ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
    (
        "crates/gated/Cargo.toml",
        "[package]\nname = \"gated\"\nversion = \"0.1.0\"\nedition = \"2021\"\nautobins = false\n\n[[bin]]\nname = \"tool\"\n",
    ),
    ("crates/gated/src/main.rs", "use crate::util::f;\nfn main() { f(); }\n"),
    ("crates/gated/src/util.rs", "pub fn f() {}\n"),
    (
        "crates/gated/src/bin/tool.rs",
        "use crate::extra::g;\nfn main() { g(); }\n",
    ),
    ("crates/gated/src/bin/extra.rs", "pub fn g() {}\n"),
    (
        "crates/legacy/Cargo.toml",
        "[package]\nname = \"legacy\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"cli\"\npath = \"cli/main.rs\"\n",
    ),
    ("crates/legacy/src/main.rs", "use crate::util::f;\nfn main() { f(); }\n"),
    ("crates/legacy/src/util.rs", "pub fn f() {}\n"),
    ("crates/legacy/cli/main.rs", "use crate::args::a;\nfn main() { a(); }\n"),
    ("crates/legacy/cli/args.rs", "pub fn a() {}\n"),
    (
        "crates/modern/Cargo.toml",
        "[package]\nname = \"modern\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[[bin]]\nname = \"cli\"\npath = \"cli/main.rs\"\n",
    ),
    ("crates/modern/src/main.rs", "use crate::util::f;\nfn main() { f(); }\n"),
    ("crates/modern/src/util.rs", "pub fn f() {}\n"),
    ("crates/modern/cli/main.rs", "fn main() {}\n"),
];

#[test]
fn disabled_target_discovery_keeps_only_declared_targets() {
    if !crate::alone(concat!(
        module_path!(),
        "::disabled_target_discovery_keeps_only_declared_targets"
    )) {
        return;
    }
    let root = scratch("discovery");
    for (path, text) in DISCOVERY {
        let target = root.join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("create folder");
        fs::write(target, text).expect("write file");
    }
    let generation = build_generation(&root, &GraphOptions::default()).expect("build graph");
    let exact = |source: &str| -> BTreeSet<String> {
        imported(&generation, source)
            .into_iter()
            .filter(|(_, tier)| tier == "EXACT_RESOLUTION")
            .map(|(target, _)| target)
            .collect()
    };

    assert!(
        exact("crates/gated/src/main.rs").is_empty(),
        "autobins = false: src/main.rs is not a crate root"
    );
    assert_eq!(
        exact("crates/gated/src/bin/tool.rs"),
        BTreeSet::from(["crates/gated/src/bin/extra.rs".to_owned()]),
        "a declared [[bin]] without a path is still a root, at src/bin/<name>.rs"
    );
    assert!(
        exact("crates/legacy/src/main.rs").is_empty(),
        "2015 edition with a [[bin]] declared: src/main.rs is not discovered"
    );
    assert_eq!(
        exact("crates/legacy/cli/main.rs"),
        BTreeSet::from(["crates/legacy/cli/args.rs".to_owned()]),
        "the declared [[bin]] path stays a root"
    );
    assert_eq!(
        exact("crates/modern/src/main.rs"),
        BTreeSet::from(["crates/modern/src/util.rs".to_owned()]),
        "from the 2018 edition on, src/main.rs is discovered beside a declared [[bin]]"
    );
}
