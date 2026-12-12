//! File-input provider: the edges between a file and the file it names without importing it.
//! Each is a CONFIGURES edge from the named file (the input) to the naming file (the reader), the
//! crate's direction for CONFIGURES (the source configures the target: `config.consumers` walks
//! it out from a config file, and the orientation config section reads the source as the
//! configurer). `impact` walks edges from their target to their source, so each is paired with a
//! READS edge from the reading file to the named file, and `impact` on the named file lists the
//! file that reads it:
//! - `include_str!`, `include_bytes!` and `include!` with a string literal path, relative to the
//!   file that holds the macro;
//! - `cargo:rerun-if-changed=` in a `build.rs`, relative to the package directory;
//! - a `Cargo.toml` `path` dependency and each workspace member, to the member's `Cargo.toml`;
//! - a `package.json` `file:` or `link:` dependency and each `workspaces` member, to the
//!   target's `package.json`.
//!
//! Like the other providers this is a line scan and a JSON read, not a build: a path built by
//! `concat!`, `env!` or a format argument is not an edge, and a target outside the scan is none.

use regex::Regex;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::ops::Bound;
use std::sync::OnceLock;

use super::{ProviderContext, ProviderOutput};
use crate::graph::cargo_manifest::{join_repo_path, parse_manifest};
use crate::graph::FileRecord;
use crate::model::GraphEdge;

pub const PROVIDER_ID: &str = "blueprint-file-inputs";
pub const PROVIDER_VERSION: &str = "file-inputs-v3";

fn include_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"\b(include_str|include_bytes|include)\s*!\s*\(\s*"([^"\\]+)"\s*\)"#)
            .expect("include pattern")
    })
}

fn rerun_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"cargo::?rerun-if-changed=([^"\\{}]+)"#).expect("rerun-if-changed pattern")
    })
}

fn directory_of(path: &str) -> &str {
    path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

fn child(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}

fn segment_matches(pattern: &str, segment: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == segment,
        Some((start, end)) => {
            segment.len() >= start.len() + end.len()
                && segment.starts_with(start)
                && segment.ends_with(end)
        }
    }
}

/// The directories of the scan that hold `manifest_name` and match `pattern` (relative to
/// `directory`; a `*` stands for part of one segment).
fn member_directories(
    ctx: &ProviderContext<'_>,
    directory: &str,
    pattern: &str,
    manifest_name: &str,
) -> Vec<String> {
    let pattern = pattern
        .trim()
        .trim_start_matches("./")
        .trim_end_matches('/');
    if pattern.is_empty() {
        return Vec::new();
    }
    let Some(joined) = join_repo_path(directory, pattern) else {
        return Vec::new();
    };
    if !joined.contains('*') {
        let manifest = child(&joined, manifest_name);
        return if ctx.file_map.contains_key(&manifest) {
            vec![joined]
        } else {
            Vec::new()
        };
    }
    let wanted: Vec<&str> = joined.split('/').collect();
    let literal = wanted
        .iter()
        .take_while(|segment| !segment.contains('*'))
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    let prefix = if literal.is_empty() {
        String::new()
    } else {
        format!("{literal}/")
    };
    let mut found = BTreeSet::new();
    for path in ctx
        .file_map
        .range::<str, _>((Bound::Included(prefix.as_str()), Bound::Unbounded))
        .map(|(key, _)| key)
        .take_while(|key| key.starts_with(&prefix))
    {
        if path.rsplit('/').next() != Some(manifest_name) {
            continue;
        }
        let member = directory_of(path);
        let segments: Vec<&str> = member.split('/').collect();
        if segments.len() == wanted.len()
            && wanted
                .iter()
                .zip(&segments)
                .all(|(pattern, segment)| segment_matches(pattern, segment))
        {
            found.insert(member.to_owned());
        }
    }
    found.into_iter().collect()
}

fn line_of(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|line| line.contains(needle))
        .map_or(1, |index| index + 1)
}

struct Edges<'a, 'c> {
    ctx: &'a ProviderContext<'c>,
    file: &'a FileRecord,
    seen: BTreeSet<(String, &'static str)>,
    /// Every path the file names, whether or not it exists in the scan.
    named: BTreeSet<String>,
    out: Vec<GraphEdge>,
}

impl Edges<'_, '_> {
    fn push(&mut self, target: &str, relation: &'static str, line: usize, written: &str) {
        self.named.insert(target.to_owned());
        if target == self.file.path
            || !self.ctx.file_map.contains_key(target)
            || !self.seen.insert((target.to_owned(), relation))
        {
            return;
        }
        let evidence = json!({
            "path": self.file.path,
            "startLine": line,
            "endLine": line,
            "contentHash": self.file.content_hash,
            "provider": PROVIDER_ID,
            "providerVersion": PROVIDER_VERSION,
            "precisionTier": "EXACT_SYNTAX",
            "confidenceTier": "EXACT_RESOLUTION",
            "confidence": 1.0,
            "resolved": true,
            "relation": relation,
            "writtenPath": written,
        });
        self.out.push(GraphEdge {
            id: format!(
                "edge:CONFIGURES:file:{target}->file:{}:{PROVIDER_ID}:{relation}",
                self.file.path
            ),
            kind: "CONFIGURES".into(),
            source: format!("file:{target}"),
            target: Some(format!("file:{}", self.file.path)),
            generation_id: String::new(),
            evidence: vec![evidence.clone()],
        });
        self.out.push(GraphEdge {
            id: format!(
                "edge:READS:file:{}->file:{target}:{PROVIDER_ID}:{relation}",
                self.file.path
            ),
            kind: "READS".into(),
            source: format!("file:{}", self.file.path),
            target: Some(format!("file:{target}")),
            generation_id: String::new(),
            evidence: vec![evidence],
        });
    }
}

fn package_directory(ctx: &ProviderContext<'_>, path: &str) -> String {
    let mut directory = directory_of(path);
    loop {
        if ctx.file_map.contains_key(&child(directory, "Cargo.toml")) {
            return directory.to_owned();
        }
        if directory.is_empty() {
            return directory_of(path).to_owned();
        }
        directory = directory_of(directory);
    }
}

fn rust_inputs(edges: &mut Edges<'_, '_>, text: &str) {
    let directory = directory_of(&edges.file.path).to_owned();
    let package = package_directory(edges.ctx, &edges.file.path);
    let is_build_script = edges.file.path.rsplit('/').next() == Some("build.rs");
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("//") {
            continue;
        }
        for found in include_re().captures_iter(line) {
            let relation = match &found[1] {
                "include_str" => "include_str",
                "include_bytes" => "include_bytes",
                _ => "include",
            };
            if let Some(target) = join_repo_path(&directory, &found[2]) {
                edges.push(&target, relation, index + 1, &found[2]);
            }
        }
        if is_build_script {
            for found in rerun_re().captures_iter(line) {
                let written = found[1].trim();
                if let Some(target) = join_repo_path(&package, written) {
                    edges.push(&target, "rerun_if_changed", index + 1, written);
                }
            }
        }
    }
}

fn cargo_inputs(edges: &mut Edges<'_, '_>, text: &str) {
    let directory = directory_of(&edges.file.path).to_owned();
    let manifest = parse_manifest(text);
    for (member, line) in &manifest.members {
        for found in member_directories(edges.ctx, &directory, member, "Cargo.toml") {
            edges.push(
                &child(&found, "Cargo.toml"),
                "workspace_member",
                *line,
                member,
            );
        }
    }
    for (path, line) in &manifest.path_dependencies {
        if let Some(found) = join_repo_path(&directory, path) {
            edges.push(&child(&found, "Cargo.toml"), "path_dependency", *line, path);
        }
    }
}

fn package_json_inputs(edges: &mut Edges<'_, '_>, text: &str) {
    let Ok(manifest) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let directory = directory_of(&edges.file.path).to_owned();
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        let Some(table) = manifest.get(section).and_then(Value::as_object) else {
            continue;
        };
        for value in table.values().filter_map(Value::as_str) {
            let Some(rest) = value
                .strip_prefix("file:")
                .or_else(|| value.strip_prefix("link:"))
            else {
                continue;
            };
            let Some(found) = join_repo_path(&directory, rest) else {
                continue;
            };
            let line = line_of(text, value);
            let manifest_path = child(&found, "package.json");
            if edges.ctx.file_map.contains_key(&manifest_path) {
                edges.push(&manifest_path, "package_file_dependency", line, value);
            } else {
                edges.push(&found, "package_file_dependency", line, value);
            }
        }
    }
    let workspaces = manifest.get("workspaces").and_then(|value| match value {
        Value::Array(items) => Some(items),
        Value::Object(object) => object.get("packages").and_then(Value::as_array),
        _ => None,
    });
    for member in workspaces.into_iter().flatten().filter_map(Value::as_str) {
        let line = line_of(text, member);
        for found in member_directories(edges.ctx, &directory, member, "package.json") {
            edges.push(
                &child(&found, "package.json"),
                "workspace_member",
                line,
                member,
            );
        }
    }
}

/// Registry entry for `blueprint-file-inputs`: the CONFIGURES edges of every `.rs` file,
/// `Cargo.toml` and `package.json` of the context.
pub fn run(ctx: &ProviderContext<'_>) -> ProviderOutput {
    let mut output = ProviderOutput::default();
    for file in ctx.files {
        let name = file.path.rsplit('/').next().unwrap_or("");
        let kind: fn(&mut Edges<'_, '_>, &str) = if name == "Cargo.toml" {
            cargo_inputs
        } else if name == "package.json" {
            package_json_inputs
        } else if file.path.ends_with(".rs") {
            rust_inputs
        } else {
            continue;
        };
        let Some(text) = file.text.as_deref() else {
            continue;
        };
        let mut edges = Edges {
            ctx,
            file,
            seen: BTreeSet::new(),
            named: BTreeSet::new(),
            out: Vec::new(),
        };
        kind(&mut edges, text);
        output.edges.append(&mut edges.out);
    }
    output
}

/// The files of the scan whose file-input edges depend on one of `touched`, the paths a change
/// created or deleted: a file that names one of them (its edge appears or goes) and a manifest
/// whose member glob could now match one. Refreshing exactly these keeps the edges as a full
/// build derives them. Text is read from the record or, for a digest-only record, from disk.
pub(crate) fn readers_of(
    repo_root: &std::path::Path,
    file_map: &std::collections::BTreeMap<String, &FileRecord>,
    touched: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut readers = BTreeSet::new();
    if touched.is_empty() {
        return readers;
    }
    let basenames: Vec<&str> = touched
        .iter()
        .map(|path| path.rsplit('/').next().unwrap_or(path))
        .collect();
    for (path, file) in file_map {
        let name = path.rsplit('/').next().unwrap_or("");
        let manifest = name == "Cargo.toml" || name == "package.json";
        let kind: fn(&mut Edges<'_, '_>, &str) = if name == "Cargo.toml" {
            cargo_inputs
        } else if name == "package.json" {
            package_json_inputs
        } else if path.ends_with(".rs") {
            rust_inputs
        } else {
            continue;
        };
        let text = match (&file.text, file.bytes.is_empty()) {
            (Some(text), _) => text.clone(),
            (None, false) => String::from_utf8_lossy(&file.bytes).into_owned(),
            (None, true) => match std::fs::read_to_string(&file.absolute_path) {
                Ok(text) => text,
                Err(_) => continue,
            },
        };
        // A manifest may name members by a glob, so only a source file is filtered by name.
        if !manifest && !basenames.iter().any(|base| text.contains(base)) {
            continue;
        }
        let one_file = [(*file).clone()];
        let ctx = ProviderContext {
            repo_root,
            files: &one_file,
            file_map,
        };
        let mut edges = Edges {
            ctx: &ctx,
            file,
            seen: BTreeSet::new(),
            named: BTreeSet::new(),
            out: Vec::new(),
        };
        kind(&mut edges, &text);
        if edges.named.iter().any(|named| touched.contains(named)) {
            readers.insert(path.clone());
        }
    }
    readers
}
