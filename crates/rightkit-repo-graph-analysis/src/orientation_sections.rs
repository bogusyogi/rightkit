//! The five architecture orientation sections the 2026-10-16 port-scope decision left
//! `not_evaluated`: `owner`, `component`, `config`, `governingClaims` and `derivedConstraints`.
//!
//! No source for owner, component or config orientation survives in the old Blueprint: neither the
//! Cortex package (`final-9ad4dd19` at `267bae38e~1`) nor the CodeRight `blueprint/src` tree (at
//! `727d3a115~1`) carried them (`graph/orientation.mjs` there is the cold-start projection that
//! [`crate::orientation_projection`] already ports). They are implemented here to the section
//! contract of [`crate::contracts::OrientationSectionV1`], from facts already in the repository
//! and the generation:
//!
//! - `owner`: the last matching rule of the repository's `CODEOWNERS` file (`.github/`, root or
//!   `docs/`, in GitHub's precedence order), matched with gitignore semantics.
//! - `component`: the manifest-rooted components that enclose the anchor (`package.json`,
//!   `Cargo.toml`, `pyproject.toml`, `go.mod`, `pom.xml`, Gradle, `Package.swift`), innermost
//!   first, or the top-level directory when no manifest encloses it.
//! - `config`: the `CONFIGURES` edges that touch the anchor and the build and runtime
//!   configuration files in the anchor's ancestor directories.
//! - `governingClaims`: the document claims whose joins name the anchor's file or the anchor
//!   itself, from the projection [`crate::doc_claims`] writes.
//! - `derivedConstraints`: the governing claims that state a constraint. The wording rule is the
//!   old `GOTCHA_RE` of `scripts/cortex.mjs` (`brief`'s gotchas: `do not`, `never`, `missing`,
//!   `not implemented`, `not shipped`, `not built`, `stale`, `drift`, `contradict`, `gotcha`,
//!   `warning`), widened with the modal verbs `must`, `should not`, `always`, `required`,
//!   `forbidden` and `prohibited`.

use crate::contracts::OrientationSectionV1;
use crate::graph::GraphGeneration;
use crate::model::GraphNode;
use ignore::gitignore::GitignoreBuilder;
use regex::Regex;
use rightkit_db::rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

const SECTION_LIMIT: usize = 20;
const CLAIM_ROW_LIMIT: i64 = 200;
const COMPONENT_CHAIN_LIMIT: usize = 4;
const MAX_CODEOWNERS_BYTES: u64 = 1_048_576;
const MAX_CODEOWNERS_RULES: usize = 5_000;
const CODEOWNERS_LOCATIONS: [&str; 3] = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];
const MANIFESTS: [(&str, &str); 8] = [
    ("package.json", "npm"),
    ("Cargo.toml", "cargo"),
    ("pyproject.toml", "python"),
    ("go.mod", "go"),
    ("pom.xml", "maven"),
    ("build.gradle", "gradle"),
    ("build.gradle.kts", "gradle"),
    ("Package.swift", "swift"),
];
const EXTRA_CONFIG_FILES: [&str; 5] = [
    "Cargo.toml",
    "rust-toolchain.toml",
    "pyproject.toml",
    ".env.example",
    "tauri.conf.json",
];

static CONSTRAINT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:do not|don't|never|must not|must|should not|shall not|always|forbidden|prohibited|required|missing|not implemented|not shipped|not built|stale|drift|contradict|gotcha|warning)\b",
    )
    .expect("constraint pattern")
});
static PROHIBITION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:do not|don't|never|must not|should not|shall not|forbidden|prohibited)\b")
        .expect("prohibition pattern")
});
static OBLIGATION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:must|always|required|shall)\b").expect("obligation pattern")
});
static INLINE_CODE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"`[^`]*`").expect("inline code pattern"));

/// What the sections read: the repository, the loaded graph, and (when the store opens) the
/// document projection.
pub struct OrientationSources<'a> {
    pub root: &'a Path,
    pub generation: &'a GraphGeneration,
    pub connection: Option<&'a Connection>,
}

fn serialized(section: OrientationSectionV1) -> Value {
    serde_json::to_value(&section)
        .unwrap_or_else(|_| json!({"disposition": "unavailable", "reason": "serialize_failed"}))
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The directories that enclose `path`, innermost first, ending with the repository root (`""`).
fn ancestor_dirs(path: &str) -> Vec<String> {
    let mut dirs = Vec::new();
    let mut current = path;
    while let Some((parent, _)) = current.rsplit_once('/') {
        dirs.push(parent.to_owned());
        current = parent;
    }
    dirs.push(String::new());
    dirs
}

fn join_dir(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// The five sections for one anchor, as `(response key, serialized section)` pairs. `anchor` is
/// the resolved node id of the architecture request, if it resolved to exactly one node.
pub fn sections(
    sources: &OrientationSources<'_>,
    anchor: Option<&str>,
) -> Vec<(&'static str, Value)> {
    let node = anchor.and_then(|id| sources.generation.nodes.iter().find(|node| node.id == id));
    let path = node.and_then(|node| node.path.as_deref());
    let reason = if anchor.is_some() {
        "anchor_has_no_path"
    } else {
        "no_unique_anchor"
    };
    let (owner, component, config) = match (node, path) {
        (Some(node), Some(path)) => (
            owner_section(sources.root, path),
            component_section(sources, path),
            config_section(sources, node, path),
        ),
        _ => (
            OrientationSectionV1::unavailable(reason),
            OrientationSectionV1::unavailable(reason),
            OrientationSectionV1::unavailable(reason),
        ),
    };
    let (claims, constraints) = match (node, path) {
        (Some(node), Some(path)) => claim_sections(sources.connection, &node.id, path),
        _ => (
            OrientationSectionV1::unavailable(reason),
            OrientationSectionV1::unavailable(reason),
        ),
    };
    vec![
        ("owner", serialized(owner)),
        ("component", serialized(component)),
        ("config", serialized(config)),
        ("governingClaims", serialized(claims)),
        ("derivedConstraints", serialized(constraints)),
    ]
}

fn owner_section(root: &Path, path: &str) -> OrientationSectionV1 {
    for location in CODEOWNERS_LOCATIONS {
        let full = root.join(location);
        let Ok(metadata) = fs::metadata(&full) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        if metadata.len() > MAX_CODEOWNERS_BYTES {
            return OrientationSectionV1::unavailable("codeowners_too_large");
        }
        let Ok(text) = fs::read_to_string(&full) else {
            return OrientationSectionV1::unavailable("codeowners_unreadable");
        };
        return match_codeowners(root, location, &text, path);
    }
    OrientationSectionV1::unavailable("no_codeowners_file")
}

/// The last rule of a `CODEOWNERS` file that matches `path` owns it. Patterns follow gitignore
/// semantics, which is how GitHub reads them; a `!` pattern is not valid there and is skipped.
fn match_codeowners(root: &Path, file: &str, text: &str, path: &str) -> OrientationSectionV1 {
    let mut winner: Option<(usize, String, Vec<String>)> = None;
    for (index, raw) in text.lines().enumerate().take(MAX_CODEOWNERS_RULES) {
        let line = raw.split('#').next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        let Some(pattern) = parts.next() else {
            continue;
        };
        if pattern.starts_with('!') {
            continue;
        }
        let owners: Vec<String> = parts.map(str::to_owned).collect();
        let mut builder = GitignoreBuilder::new(root);
        if builder.add_line(None, pattern).is_err() {
            continue;
        }
        let Ok(matcher) = builder.build() else {
            continue;
        };
        if matcher.matched_path_or_any_parents(path, false).is_ignore() {
            winner = Some((index + 1, pattern.to_owned(), owners));
        }
    }
    match winner {
        Some((line, pattern, owners)) => OrientationSectionV1::evaluated(
            vec![json!({
                "path": path,
                "owners": owners,
                "rule": {"file": file, "line": line, "pattern": pattern},
            })],
            Some(1),
            false,
        ),
        None => {
            let mut section = OrientationSectionV1::empty_evaluated();
            section.reason = Some("no_matching_codeowners_rule".to_owned());
            section
        }
    }
}

/// The package name a manifest declares, when its format is one this module reads.
fn manifest_name(root: &Path, manifest: &str) -> Option<String> {
    let full = root.join(manifest);
    let text = fs::read_to_string(full).ok()?;
    if manifest.ends_with("package.json") {
        let value: Value = serde_json::from_str(&text).ok()?;
        return value.get("name")?.as_str().map(str::to_owned);
    }
    if manifest.ends_with("Cargo.toml") {
        return crate::doc_claims::cargo_package(&text).map(|(name, _)| name);
    }
    None
}

fn file_nodes<'a>(generation: &'a GraphGeneration) -> impl Iterator<Item = &'a str> + 'a {
    generation
        .nodes
        .iter()
        .filter(|node| node.kind == "file")
        .filter_map(|node| node.path.as_deref())
}

fn component_section(sources: &OrientationSources<'_>, path: &str) -> OrientationSectionV1 {
    let manifests: HashSet<&str> = file_nodes(sources.generation)
        .filter(|file| MANIFESTS.iter().any(|(name, _)| *name == basename(file)))
        .collect();
    let indexed_manifest = |candidate: &str| -> bool {
        manifests.contains(candidate)
            || sources.connection.is_some_and(|connection| {
                connection
                    .query_row(
                        "SELECT 1 FROM files WHERE path = ?1",
                        rightkit_db::rusqlite::params![candidate],
                        |_| Ok(()),
                    )
                    .is_ok()
            })
    };
    let count_files = |dir: &str| -> usize {
        if let Some(connection) = sources.connection {
            let counted: Result<i64, _> = if dir.is_empty() {
                connection.query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
            } else {
                connection.query_row(
                    "SELECT COUNT(*) FROM files WHERE substr(path, 1, length(?1)) = ?1",
                    rightkit_db::rusqlite::params![format!("{dir}/")],
                    |row| row.get(0),
                )
            };
            if let Ok(counted) = counted {
                return usize::try_from(counted).unwrap_or(0);
            }
        }
        if dir.is_empty() {
            return file_nodes(sources.generation).count();
        }
        let prefix = format!("{dir}/");
        file_nodes(sources.generation)
            .filter(|file| file.starts_with(&prefix))
            .count()
    };
    let mut items: Vec<Value> = Vec::new();
    for dir in ancestor_dirs(path) {
        if items.len() >= COMPONENT_CHAIN_LIMIT {
            break;
        }
        let found = MANIFESTS
            .iter()
            .map(|(name, kind)| (join_dir(&dir, name), *kind))
            .find(|(candidate, _)| indexed_manifest(candidate));
        let Some((manifest, kind)) = found else {
            continue;
        };
        let name = manifest_name(sources.root, &manifest)
            .or_else(|| (!dir.is_empty()).then(|| basename(&dir).to_owned()))
            .or_else(|| {
                sources
                    .root
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            });
        items.push(json!({
            "name": name,
            "kind": kind,
            "root": if dir.is_empty() { "." } else { dir.as_str() },
            "manifest": manifest,
            "role": if items.is_empty() { "innermost" } else { "enclosing" },
            "fileCount": count_files(&dir),
        }));
    }
    if items.is_empty() {
        let area = path.split('/').next().filter(|_| path.contains('/'));
        items.push(json!({
            "name": area.unwrap_or("."),
            "kind": "directory",
            "root": area.unwrap_or("."),
            "manifest": Value::Null,
            "role": "innermost",
            "fileCount": count_files(area.unwrap_or("")),
        }));
    }
    let total = items.len() as u64;
    OrientationSectionV1::evaluated(items, Some(total), false)
}

fn node_summary(node: &GraphNode) -> Value {
    json!({"id": node.id, "kind": node.kind, "path": node.path, "name": node.name})
}

fn config_section(
    sources: &OrientationSources<'_>,
    anchor: &GraphNode,
    path: &str,
) -> OrientationSectionV1 {
    let own = [anchor.id.clone(), format!("file:{path}")];
    let mut touching: Vec<(&str, &str, bool)> = Vec::new();
    for edge in &sources.generation.edges {
        if edge.kind != "CONFIGURES" {
            continue;
        }
        let source_own = own.contains(&edge.source);
        let target_own = edge
            .target
            .as_deref()
            .is_some_and(|target| own.iter().any(|id| id == target));
        let (other, configured_by) = if target_own && !source_own {
            (edge.source.as_str(), true)
        } else if source_own && !target_own {
            (edge.target.as_deref().unwrap_or(""), false)
        } else {
            continue;
        };
        if other.is_empty() {
            continue;
        }
        touching.push((edge.id.as_str(), other, configured_by));
    }
    let wanted: HashSet<&str> = touching
        .iter()
        .take(SECTION_LIMIT)
        .map(|(_, other, _)| *other)
        .collect();
    let by_id: HashMap<&str, &GraphNode> = sources
        .generation
        .nodes
        .iter()
        .filter(|node| wanted.contains(node.id.as_str()))
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut items: Vec<Value> = touching
        .iter()
        .take(SECTION_LIMIT)
        .map(|(edge, other, configured_by)| {
            let node = match by_id.get(other) {
                Some(node) => node_summary(node),
                None => json!({"id": other}),
            };
            json!({
                "kind": "configures_edge",
                "edgeId": edge,
                "direction": if *configured_by { "configuredBy" } else { "configures" },
                "node": node,
            })
        })
        .collect();
    let mut total = touching.len() as u64;

    let config_names: HashSet<&str> = crate::static_provider::BUILD_CONFIG_FILES
        .iter()
        .chain(EXTRA_CONFIG_FILES.iter())
        .copied()
        .collect();
    let present: HashSet<&str> = file_nodes(sources.generation)
        .filter(|file| config_names.contains(basename(file)))
        .collect();
    let mut names: Vec<&str> = config_names.iter().copied().collect();
    names.sort_unstable();
    for dir in ancestor_dirs(path) {
        for name in &names {
            let candidate = join_dir(&dir, name);
            let indexed = present.contains(candidate.as_str())
                || sources.connection.is_some_and(|connection| {
                    connection
                        .query_row(
                            "SELECT 1 FROM files WHERE path = ?1",
                            rightkit_db::rusqlite::params![candidate.as_str()],
                            |_| Ok(()),
                        )
                        .is_ok()
                });
            if !indexed {
                continue;
            }
            total += 1;
            if items.len() < SECTION_LIMIT {
                items.push(json!({
                    "kind": "config_file",
                    "path": candidate,
                    "scope": if dir.is_empty() { "." } else { dir.as_str() },
                }));
            }
        }
    }
    if items.is_empty() {
        return OrientationSectionV1::empty_evaluated();
    }
    let truncated = total > items.len() as u64;
    OrientationSectionV1::evaluated(items, Some(total), truncated)
}

struct GoverningClaim {
    claim_id: String,
    source: Option<String>,
    line: Option<i64>,
    text: String,
    status: Option<String>,
    edge_kind: String,
    provenance: Option<String>,
    scope: &'static str,
}

fn load_governing_claims(
    connection: &Connection,
    anchor_id: &str,
    path: &str,
) -> Result<Option<Vec<GoverningClaim>>, rightkit_db::rusqlite::Error> {
    let documents: i64 =
        connection.query_row("SELECT COUNT(*) FROM documents", [], |row| row.get(0))?;
    if documents == 0 {
        return Ok(None);
    }
    let mut statement = connection.prepare(
        "SELECT c.id, c.source, c.line, c.text, c.status, e.kind, e.confidence_class, e.target \
         FROM claim_code_edges e JOIN claims c ON c.id = e.claim_id \
         WHERE e.evidence_code_path = ?1 OR e.target = ?2 OR e.source = ?2 \
         ORDER BY CASE e.kind WHEN 'contradicts' THEN 0 WHEN 'supports' THEN 1 \
         WHEN 'supersedes' THEN 2 ELSE 3 END, c.source, c.line LIMIT ?3",
    )?;
    let rows = statement.query_map(
        rightkit_db::rusqlite::params![path, anchor_id, CLAIM_ROW_LIMIT],
        |row| {
            let target: String = row.get(7)?;
            Ok(GoverningClaim {
                claim_id: row.get(0)?,
                source: row.get(1)?,
                line: row.get(2)?,
                text: row.get(3)?,
                status: row.get(4)?,
                edge_kind: row.get(5)?,
                provenance: row.get(6)?,
                scope: if target == anchor_id { "node" } else { "file" },
            })
        },
    )?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut claims = Vec::new();
    for row in rows {
        let claim = row?;
        if seen.insert(claim.claim_id.clone()) {
            claims.push(claim);
        }
    }
    Ok(Some(claims))
}

fn constraint_modality(text: &str) -> &'static str {
    if PROHIBITION_RE.is_match(text) {
        "prohibition"
    } else if OBLIGATION_RE.is_match(text) {
        "obligation"
    } else {
        "caution"
    }
}

fn claim_sections(
    connection: Option<&Connection>,
    anchor_id: &str,
    path: &str,
) -> (OrientationSectionV1, OrientationSectionV1) {
    let unavailable = |reason: &str| {
        (
            OrientationSectionV1::unavailable(reason),
            OrientationSectionV1::unavailable(reason),
        )
    };
    let Some(connection) = connection else {
        return unavailable("document_projection_unreadable");
    };
    let claims = match load_governing_claims(connection, anchor_id, path) {
        Ok(Some(claims)) => claims,
        Ok(None) => return unavailable("document_projection_missing"),
        Err(_) => return unavailable("document_projection_query_failed"),
    };
    let governing: Vec<Value> = claims
        .iter()
        .take(SECTION_LIMIT)
        .map(|claim| {
            json!({
                "claimId": claim.claim_id,
                "source": claim.source,
                "line": claim.line,
                "text": claim.text,
                "status": claim.status,
                "edgeKind": claim.edge_kind,
                "provenance": claim.provenance,
                "scope": claim.scope,
            })
        })
        .collect();
    let governing_section = if claims.is_empty() {
        OrientationSectionV1::empty_evaluated()
    } else {
        let total = claims.len() as u64;
        let truncated = claims.len() > governing.len();
        OrientationSectionV1::evaluated(governing, Some(total), truncated)
    };
    let constraints: Vec<Value> = claims
        .iter()
        .filter_map(|claim| {
            let plain = INLINE_CODE_RE.replace_all(&claim.text, "");
            CONSTRAINT_RE.is_match(&plain).then(|| {
                json!({
                    "constraint": claim.text,
                    "modality": constraint_modality(&plain),
                    "claimId": claim.claim_id,
                    "source": claim.source,
                    "line": claim.line,
                    "edgeKind": claim.edge_kind,
                    "scope": claim.scope,
                })
            })
        })
        .collect();
    let constraint_section = if constraints.is_empty() {
        OrientationSectionV1::empty_evaluated()
    } else {
        let total = constraints.len() as u64;
        let truncated = constraints.len() > SECTION_LIMIT;
        OrientationSectionV1::evaluated(
            constraints.into_iter().take(SECTION_LIMIT).collect(),
            Some(total),
            truncated,
        )
    };
    (governing_section, constraint_section)
}
