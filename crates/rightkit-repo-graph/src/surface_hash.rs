//! The surface hash of a file (Blueprint work order 02.1) and the resolve set a change implies.
//!
//! The surface is everything a dependent can observe of a file: its definitions' names, kinds,
//! visibility and declaration text (the signature), plus the parts of a body that decide what a
//! dependent sees: an inferred return type, a macro's definition or invocation, and a re-export.
//! A body edit that leaves all of that unchanged leaves the hash unchanged, so no other file is
//! re-resolved. Where the engine cannot tell (no source text), the surface counts as changed.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::identity::content_digest;
use crate::model::GraphNode;

/// Version of the surface rules. It prefixes every stored hash, so a rule change voids them all
/// and the next refresh treats each file's surface as changed.
pub const SURFACE_RULES_VERSION: &str = "surface-v2";

/// What `files.surface_hash` holds after the version prefix: one digest per definition name, and
/// one for everything in the surface that belongs to no name (re-exports, macro lines, unnamed
/// symbols).
#[derive(Debug, Serialize, Deserialize)]
struct SurfaceDigests {
    rest: String,
    names: BTreeMap<String, String>,
}

impl SurfaceDigests {
    fn parse(stored: &str) -> Option<Self> {
        let body = stored
            .strip_prefix(SURFACE_RULES_VERSION)?
            .strip_prefix(':')?;
        serde_json::from_str(body).ok()
    }
}

/// Per-symbol digests of a file, keyed `kind|qualifiedName`: the simple name and the digest of that
/// symbol's surface. The key `""` holds the file-level entries (re-exports and macros).
pub type SymbolDigests = BTreeMap<String, (String, String)>;

/// The surface of one file as computed from its symbols and text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceSnapshot {
    /// Hash stored in `files.surface_hash`.
    pub hash: String,
    /// Simple names of the file's definitions, for the name lookup in `refs`.
    pub names: BTreeSet<String>,
    /// True when no text was available: the surface cannot be compared and counts as changed.
    pub unknown: bool,
    /// Stored in `files.surface_symbols`, so a later change names only the symbols that changed.
    pub symbols: SymbolDigests,
}

impl SurfaceSnapshot {
    pub fn stored_symbols(&self) -> Option<String> {
        if self.unknown {
            return None;
        }
        serde_json::to_string(&self.symbols).ok()
    }
}

pub fn parse_stored_symbols(text: &str) -> Option<SymbolDigests> {
    serde_json::from_str(text).ok()
}

/// What changed between the stored surface and the new one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceDiff {
    /// True when dependents need no re-resolution on account of this file.
    pub unchanged: bool,
    /// Names whose referrers must be re-resolved: the old and new names of each definition that was
    /// added, removed or changed. A change in a part of the surface that belongs to no name, or a
    /// stored surface that cannot be read, names every old and new definition of the file.
    pub names: BTreeSet<String>,
}

static RUST_VIS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(pub(?:\s*\([^)]*\))?)\s").expect("rust visibility pattern"));
static TS_EXPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(export(?:\s+default)?|declare)\s").expect("ts export pattern")
});
static KEYWORD_VIS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(public|private|protected|internal|fileprivate|open)\b")
        .expect("keyword visibility pattern")
});
static RUST_REEXPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*pub(?:\s*\([^)]*\))?\s+use\s").expect("rust reexport pattern")
});
static TS_REEXPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*export\s+(?:\*|\{|type\s*\{|type\s*\*)").expect("ts reexport pattern")
});
static RUST_MACRO_DEF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*macro_rules!\s*(\w+)").expect("macro definition pattern"));
static MACRO_ATTR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*#\[(?:proc_macro|proc_macro_derive|proc_macro_attribute|macro_export)")
        .expect("macro attribute pattern")
});
static ITEM_MACRO_CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z_][\w:]*!\s*[(\[{]").expect("item macro invocation pattern")
});
static PY_ALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^__all__\s*[+]?=").expect("python __all__ pattern"));
static FN_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?(?:export\s+)?(?:default\s+)?(?:async\s+)?(?:unsafe\s+)?(?:const\s+)?(fn|function|def)\b")
        .expect("function line pattern")
});

fn labels_of(node: &GraphNode) -> Vec<String> {
    node.evidence
        .first()
        .and_then(|evidence| evidence.get("labels"))
        .and_then(serde_json::Value::as_array)
        .map(|labels| {
            labels
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn line_range(node: &GraphNode, total: usize) -> Option<(usize, usize)> {
    let evidence = node.evidence.first()?;
    let start = evidence.get("startLine")?.as_u64()? as usize;
    let end = evidence
        .get("endLine")
        .and_then(serde_json::Value::as_u64)
        .map_or(start, |value| value as usize);
    if start == 0 || start > total {
        return None;
    }
    Some((start - 1, end.clamp(start, total) - 1))
}

fn extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.contains('.') {
        name.rsplit('.').next().unwrap_or("")
    } else {
        ""
    }
}

fn visibility(path: &str, line: &str, name: &str) -> String {
    match extension(path) {
        "rs" => RUST_VIS
            .captures(line)
            .map_or("private", |captures| {
                captures.get(1).map_or("pub", |m| m.as_str())
            })
            .split_whitespace()
            .collect::<String>(),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => TS_EXPORT
            .captures(line)
            .and_then(|captures| captures.get(1).map(|m| m.as_str().to_owned()))
            .map(|found| found.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_else(|| {
                KEYWORD_VIS
                    .find(line)
                    .map_or("module", |m| m.as_str())
                    .to_owned()
            }),
        "py" => {
            if name.starts_with('_') && !name.starts_with("__") {
                "private".to_owned()
            } else {
                "public".to_owned()
            }
        }
        _ => KEYWORD_VIS
            .find(line)
            .map_or("default", |m| m.as_str())
            .to_owned(),
    }
}

/// The declaration text: the node's own `signature` when it has one, else the first line,
/// collapsed and cut at the body opener.
fn declaration(node: &GraphNode, line: &str) -> String {
    if let Some(signature) = node
        .evidence
        .first()
        .and_then(|evidence| evidence.get("signature"))
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
    {
        return signature.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    let cut = line.find('{').map_or(line, |index| &line[..index]);
    cut.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// True when the declaration leaves the return type to inference, so the body decides what a
/// dependent sees. Rust declares its returns except `-> impl Trait`, whose auto traits leak.
fn inferred_return(path: &str, declaration: &str) -> bool {
    if !FN_LINE.is_match(declaration) {
        return false;
    }
    match extension(path) {
        "rs" => declaration.contains("-> impl ") || declaration.contains("-> _"),
        "ts" | "tsx" => !declaration.contains("):") && !declaration.contains(") :"),
        "py" => !declaration.contains("->"),
        _ => false,
    }
}

/// The lines of a bracketed item from `start`: through the line where `(`, `[` and `{` balance.
fn balanced_block(lines: &[&str], start: usize) -> String {
    let mut depth: i64 = 0;
    let mut out = String::new();
    for line in lines.iter().skip(start).take(400) {
        for ch in line.chars() {
            match ch {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                _ => {}
            }
        }
        out.push_str(line);
        out.push('\n');
        if depth <= 0 {
            break;
        }
    }
    out
}

/// Compute the surface of `path` from its symbol nodes and source text.
pub fn compute(path: &str, nodes: &[GraphNode], text: Option<&str>) -> SurfaceSnapshot {
    let names: BTreeSet<String> = nodes
        .iter()
        .filter(|node| node.kind != "file")
        .filter_map(|node| node.name.clone())
        .collect();
    let Some(text) = text else {
        return SurfaceSnapshot {
            hash: format!("{SURFACE_RULES_VERSION}:unknown"),
            names,
            unknown: true,
            symbols: SymbolDigests::new(),
        };
    };
    let lines: Vec<&str> = text.lines().collect();
    let mut named: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut rest: BTreeSet<String> = BTreeSet::new();
    let mut groups: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    for node in nodes.iter().filter(|node| node.kind != "file") {
        let name = node.name.as_deref().unwrap_or("");
        let qualified = node
            .evidence
            .first()
            .and_then(|evidence| evidence.get("qualifiedName"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or(name);
        let mut labels = labels_of(node);
        labels.sort();
        let (line, body) = match line_range(node, lines.len()) {
            Some((start, end)) => (lines[start], Some((start, end))),
            None => ("", None),
        };
        let declared = declaration(node, line);
        let mut entry = format!(
            "{}|{}|{}|{}|{}",
            node.kind,
            qualified,
            labels.join(","),
            visibility(path, line, name),
            declared
        );
        let macro_like = RUST_MACRO_DEF.is_match(line)
            || (extension(path) == "rs"
                && body
                    .is_some_and(|(start, _)| start > 0 && MACRO_ATTR.is_match(lines[start - 1])));
        if macro_like || inferred_return(path, &declared) {
            if let Some((start, end)) = body {
                entry.push('|');
                entry.push_str(&content_digest(lines[start..=end].join("\n").as_bytes()));
            } else {
                entry.push_str("|body:unknown");
            }
        }
        groups
            .entry(format!("{}|{qualified}", node.kind))
            .or_insert_with(|| (name.to_owned(), Vec::new()))
            .1
            .push(entry.clone());
        match node.name.as_deref() {
            Some(name) => {
                named.entry(name).or_default().insert(entry);
            }
            None => {
                rest.insert(entry);
            }
        }
    }
    let is_python_package = path.ends_with("__init__.py");
    for (index, line) in lines.iter().enumerate() {
        let reexport = RUST_REEXPORT.is_match(line)
            || TS_REEXPORT.is_match(line)
            || PY_ALL.is_match(line)
            || (is_python_package && (line.starts_with("from ") || line.starts_with("import ")));
        let item_macro = extension(path) == "rs" && ITEM_MACRO_CALL.is_match(line);
        let macro_def = RUST_MACRO_DEF.is_match(line);
        if reexport || item_macro || macro_def {
            let kind = if reexport { "reexport" } else { "macro" };
            let item = format!("{kind}|{}", balanced_block(&lines, index));
            groups
                .entry(String::new())
                .or_insert_with(|| (String::new(), Vec::new()))
                .1
                .push(item.clone());
            rest.insert(item);
        }
    }
    let digest = |entries: BTreeSet<String>| {
        content_digest(
            entries
                .into_iter()
                .collect::<Vec<_>>()
                .join("\n")
                .as_bytes(),
        )
    };
    let digests = SurfaceDigests {
        rest: digest(rest),
        names: named
            .into_iter()
            .map(|(name, entries)| (name.to_owned(), digest(entries)))
            .collect(),
    };
    let symbols: SymbolDigests = groups
        .into_iter()
        .map(|(key, (name, mut members))| {
            members.sort();
            members.dedup();
            (key, (name, content_digest(members.join("\n").as_bytes())))
        })
        .collect();
    SurfaceSnapshot {
        hash: format!("{SURFACE_RULES_VERSION}:{}", serde_json::json!(digests)),
        names,
        unknown: false,
        symbols,
    }
}

/// Compare the stored surface with the new one. A missing stored hash, a rules-version change or
/// an unknown new surface counts as changed.
pub fn diff(
    stored_hash: Option<&str>,
    stored_symbols: Option<&SymbolDigests>,
    stored_names: &[String],
    new: &SurfaceSnapshot,
) -> SurfaceDiff {
    let unchanged = !new.unknown && stored_hash == Some(new.hash.as_str());
    if unchanged {
        return SurfaceDiff {
            unchanged: true,
            names: BTreeSet::new(),
        };
    }
    // The stored symbol digests are the finer record; a row without them falls back to the
    // per-name digests in the stored hash.
    let narrowed = match stored_symbols {
        _ if new.unknown => None,
        Some(stored) => changed_symbol_names(stored, new),
        None => changed_digest_names(stored_hash, stored_names, new),
    };
    let names = narrowed.unwrap_or_else(|| {
        let mut all = new.names.clone();
        all.extend(stored_names.iter().cloned());
        all
    });
    SurfaceDiff {
        unchanged: false,
        names,
    }
}

/// The names whose per-name digest in the stored hash differs, or `None` when the stored hash
/// cannot be read or the unnamed part of the surface changed.
fn changed_digest_names(
    stored_hash: Option<&str>,
    stored_names: &[String],
    new: &SurfaceSnapshot,
) -> Option<BTreeSet<String>> {
    let old = stored_hash.and_then(SurfaceDigests::parse)?;
    let now = SurfaceDigests::parse(&new.hash)?;
    if old.rest != now.rest {
        return None;
    }
    let mut names = new.names.clone();
    names.extend(stored_names.iter().cloned());
    names
        .retain(|name| !old.names.contains_key(name) || old.names.get(name) != now.names.get(name));
    Some(names)
}

fn changed_symbol_names(stored: &SymbolDigests, new: &SurfaceSnapshot) -> Option<BTreeSet<String>> {
    let file_level = |symbols: &SymbolDigests| symbols.get("").map(|(_, digest)| digest.clone());
    if file_level(stored) != file_level(&new.symbols) {
        return None;
    }
    let keys: BTreeSet<&String> = stored.keys().chain(new.symbols.keys()).collect();
    let mut names = BTreeSet::new();
    for key in keys.into_iter().filter(|key| !key.is_empty()) {
        let old = stored.get(key);
        let fresh = new.symbols.get(key);
        if old.map(|(_, digest)| digest) != fresh.map(|(_, digest)| digest) {
            // A changed symbol without a name cannot be looked up, so the whole file is named.
            if old.or(fresh).is_some_and(|(name, _)| name.is_empty()) {
                return None;
            }
            names.extend(old.map(|(name, _)| name.clone()));
            names.extend(fresh.map(|(name, _)| name.clone()));
        }
    }
    Some(names)
}

/// Files to re-resolve after a change (rule 2 of the incremental design): the changed files, the
/// files with edges into removed ids, and the files whose raw references name a changed name.
/// Raw references come from `refs`, so no other file is re-parsed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvePlan {
    pub files: BTreeSet<String>,
    /// Names looked up in `refs`; empty when every surface was unchanged.
    pub names: BTreeSet<String>,
}

/// Build the resolve set. `refs_naming` answers which files' raw references name any of the given
/// names (see [`crate::ref_rows::files_naming`]).
pub fn plan_resolve_set<F>(
    changed_files: &[String],
    diffs: &[SurfaceDiff],
    referrers_of_removed: &[String],
    refs_naming: F,
) -> ResolvePlan
where
    F: FnOnce(&BTreeSet<String>) -> BTreeSet<String>,
{
    let mut plan = ResolvePlan::default();
    plan.files.extend(changed_files.iter().cloned());
    plan.files.extend(referrers_of_removed.iter().cloned());
    for diff in diffs.iter().filter(|diff| !diff.unchanged) {
        plan.names.extend(diff.names.iter().cloned());
    }
    if !plan.names.is_empty() {
        plan.files.extend(refs_naming(&plan.names));
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_dot_in_a_directory_name_is_not_an_extension() {
        assert_eq!(extension("lib.v2/mod"), "");
        assert_eq!(extension("lib.v2/mod.rs"), "rs");
    }

    fn node(name: &str, line: u64, end: u64, labels: &[&str]) -> GraphNode {
        GraphNode {
            id: format!("symbol:a.rs:{name}"),
            kind: "symbol".into(),
            path: Some("a.rs".into()),
            name: Some(name.into()),
            generation_id: String::new(),
            evidence: vec![json!({"startLine": line, "endLine": end, "labels": labels,
                "qualifiedName": name})],
        }
    }

    #[test]
    fn body_edit_keeps_surface() {
        let before = "pub fn add(a: i32) -> i32 {\n    a + 1\n}\n";
        let after = "pub fn add(a: i32) -> i32 {\n    a + 2\n}\n";
        let nodes = [node("add", 1, 3, &["Function"])];
        let one = compute("a.rs", &nodes, Some(before));
        let two = compute("a.rs", &nodes, Some(after));
        assert_eq!(one.hash, two.hash);
        assert!(diff(Some(&one.hash), None, &[], &two).unchanged);
    }

    #[test]
    fn signature_change_moves_surface() {
        let before = "pub fn add(a: i32) -> i32 {\n    a\n}\n";
        let after = "pub fn add(a: i64) -> i64 {\n    a\n}\n";
        let nodes = [node("add", 1, 3, &["Function"])];
        let one = compute("a.rs", &nodes, Some(before));
        let two = compute("a.rs", &nodes, Some(after));
        assert_ne!(one.hash, two.hash);
        let changed = diff(Some(&one.hash), None, &["add".to_owned()], &two);
        assert!(!changed.unchanged);
        assert!(changed.names.contains("add"));
    }

    #[test]
    fn only_the_changed_definitions_name_is_looked_up() {
        let before = "pub fn add(a: i32) {}\npub fn sub(a: i32) {}\npub use inner::Thing;\n";
        let after = "pub fn add(a: i64) {}\npub fn sub(a: i32) {}\npub use inner::Thing;\n";
        let nodes = [
            node("add", 1, 1, &["Function"]),
            node("sub", 2, 2, &["Function"]),
        ];
        let stored = ["add".to_owned(), "sub".to_owned()];
        let one = compute("a.rs", &nodes, Some(before));
        let two = compute("a.rs", &nodes, Some(after));
        let changed = diff(Some(&one.hash), None, &stored, &two);
        assert_eq!(changed.names, ["add".to_owned()].into());

        let reexport = before.replace("inner::Thing", "inner::Other");
        let three = compute("a.rs", &nodes, Some(&reexport));
        let widened = diff(Some(&one.hash), None, &stored, &three);
        assert_eq!(widened.names, stored.into());
    }

    #[test]
    fn inferred_return_type_body_is_part_of_surface() {
        let before = "export function pick(a: number) {\n  return a;\n}\n";
        let after = "export function pick(a: number) {\n  return String(a);\n}\n";
        let nodes = [node("pick", 1, 3, &["Function"])];
        let one = compute("a.ts", &nodes, Some(before));
        let two = compute("a.ts", &nodes, Some(after));
        assert_ne!(one.hash, two.hash);
    }

    #[test]
    fn macro_and_reexport_edits_move_surface() {
        let before = "macro_rules! m {\n    () => { 1 };\n}\npub use inner::Thing;\n";
        let after = "macro_rules! m {\n    () => { 2 };\n}\npub use inner::Thing;\n";
        let one = compute("a.rs", &[], Some(before));
        let two = compute("a.rs", &[], Some(after));
        assert_ne!(one.hash, two.hash);
        let reexport = "macro_rules! m {\n    () => { 1 };\n}\npub use inner::Other;\n";
        assert_ne!(one.hash, compute("a.rs", &[], Some(reexport)).hash);
    }

    #[test]
    fn missing_text_counts_as_changed() {
        let unknown = compute("a.rs", &[], None);
        assert!(unknown.unknown);
        assert!(!diff(Some(&unknown.hash), None, &[], &unknown).unchanged);
    }

    #[test]
    fn resolve_set_reads_refs_only_for_changed_names() {
        let plan = plan_resolve_set(
            &["a.rs".to_owned()],
            &[SurfaceDiff {
                unchanged: true,
                names: BTreeSet::new(),
            }],
            &[],
            |_| panic!("refs must not be read when every surface is unchanged"),
        );
        assert_eq!(plan.files.len(), 1);
        let names: BTreeSet<String> = ["add".to_owned()].into();
        let plan = plan_resolve_set(
            &["a.rs".to_owned()],
            &[SurfaceDiff {
                unchanged: false,
                names,
            }],
            &["c.rs".to_owned()],
            |_| ["b.rs".to_owned()].into(),
        );
        assert_eq!(plan.files.len(), 3);
    }
}
