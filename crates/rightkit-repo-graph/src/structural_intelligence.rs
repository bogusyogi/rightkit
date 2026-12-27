//! Port of `blueprint/src/graph/structural-intelligence.mjs` (CodeRight `727d3a115~1`): the
//! post-pass that adds the type hierarchy (INHERITS, IMPLEMENTS), OVERRIDES, TESTS and HANDLES
//! edges, canonical event topics, the method resolution order projection and the resolution
//! frontiers. Only facts provable from source syntax and already resolved graph identities are
//! added; anything that cannot be bound exactly stops at a frontier.
//!
//! The crate keeps node labels, qualified names and flags in `evidence[0]`, so every mark the
//! legacy pass set on a node (`Test` label, `entityKind`, `testFramework`, `entryPoint`,
//! `declaringType`, `parentSymbol`, `rawDeclaredType`) is written there.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};

use crate::confidence_tiers::tier_confidence;
use crate::graph::{FileRecord, GraphGeneration};
use crate::model::{GraphEdge, GraphNode};

pub const STRUCTURAL_INTELLIGENCE_PROVIDER_ID: &str = "blueprint-structural-intelligence";
pub const STRUCTURAL_INTELLIGENCE_PROVIDER_VERSION: &str = "scope-hierarchy-frontier-v1";

const PRECISION_TIER: &str = "EXACT_OR_TYPED_UNRESOLVED";
const EXACT: &str = "EXACT_RESOLUTION";
const SAME_FILE: &str = "SAME_FILE_LEXICAL";
const TOPIC_PREFIX: &str = "domain:event-topic:";
const MAX_TOPIC_EVIDENCE: usize = 64;
const MAX_EXISTING_FRONTIERS: usize = 10_000;

static CLASS_EXTENDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\bclass\s+([A-Za-z_$][A-Za-z0-9_$]*)\s+extends\s+([A-Za-z_$][A-Za-z0-9_$]*)(?:\s+implements\s+([^{]+))?",
    )
    .expect("class extends pattern")
});
static CLASS_IMPLEMENTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bclass\s+([A-Za-z_$][A-Za-z0-9_$]*)\s+implements\s+([^{]+)")
        .expect("class implements pattern")
});
static INTERFACE_EXTENDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\binterface\s+([A-Za-z_$][A-Za-z0-9_$]*)\s+extends\s+([^{]+)")
        .expect("interface extends pattern")
});
static PY_CLASS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*class\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(([^)]*)\)\s*:")
        .expect("python class pattern")
});
static RUST_IMPL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*impl(?:<[^>]+>)?\s+([A-Za-z_][A-Za-z0-9_]*)\s+for\s+([A-Za-z_][A-Za-z0-9_]*)")
        .expect("rust impl pattern")
});
static JS_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([A-Za-z_$][A-Za-z0-9_$]*)").expect("js name pattern"));
static PY_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([A-Za-z_][A-Za-z0-9_]*)").expect("python name pattern"));
static UNSAFE_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^A-Za-z0-9_.-]+").expect("id sanitizer pattern"));
static DYNAMIC_TOPIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$\{|\{\{|<[^>]+>").expect("dynamic topic pattern"));
static TEST_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|/)(?:test|tests|__tests__)(?:/|$)|(?:^|[._-])(?:test|spec)\.[^.]+$")
        .expect("test path pattern")
});
static TEST_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^test[_A-Z]").expect("test name pattern"));
static JS_EXTENSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.[cm]?[jt]sx?$").expect("js extension pattern"));

/// One place in a file: the evidence every edge and frontier of this pass carries.
#[derive(Debug, Clone)]
struct SourceSpan {
    path: String,
    start: u64,
    end: u64,
    hash: Option<String>,
}

impl SourceSpan {
    fn value(&self) -> Value {
        json!({
            "path": self.path,
            "startLine": self.start,
            "endLine": self.end,
            "contentHash": self.hash,
        })
    }
}

fn span_of(evidence: &[Value]) -> Option<SourceSpan> {
    let first = evidence.first()?;
    let path = first.get("path").and_then(Value::as_str)?.to_owned();
    let start = first.get("startLine").and_then(Value::as_u64).unwrap_or(1);
    Some(SourceSpan {
        path,
        start,
        end: first
            .get("endLine")
            .and_then(Value::as_u64)
            .unwrap_or(start),
        hash: first
            .get("contentHash")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// A relation the resolver could not bind exactly, kept inspectable instead of guessed.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuralFrontier {
    pub id: String,
    pub source: Option<String>,
    pub source_path: Option<String>,
    pub line: Option<u64>,
    pub relation: String,
    pub target_name: Option<String>,
    pub dispatch: String,
    pub state: String,
    pub reason: String,
    pub candidates: Vec<String>,
    pub evidence: Vec<Value>,
}

/// A symbol the pass classified as a test.
#[derive(Debug, Clone, Serialize)]
pub struct StructuralTest {
    pub id: String,
    pub path: Option<String>,
    pub framework: String,
}

/// The base types a type reaches through INHERITS, in depth-first order, and whether the walk met
/// a cycle. Legacy `mro` is this order, not a C3 linearisation.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MroRow {
    pub type_id: String,
    pub order: Vec<String>,
    pub cycle: bool,
}

/// What `augment_graph_generation` added, shaped as the legacy `summaries.structuralIntelligence`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StructuralIntelligenceSummary {
    pub provider: String,
    pub version: String,
    pub hierarchy_edges: usize,
    pub override_edges: usize,
    pub dynamic_dispatch_edges: usize,
    pub tests: Vec<StructuralTest>,
    pub mro: Vec<MroRow>,
    pub frontiers: Vec<StructuralFrontier>,
    /// Unresolved edges past the existing-frontier cap; zero when every one is listed.
    #[serde(skip_serializing_if = "is_zero")]
    pub frontiers_omitted: usize,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn normalize_path(value: &str) -> String {
    let replaced = value.replace('\\', "/");
    replaced.strip_prefix("./").unwrap_or(&replaced).to_owned()
}

fn safe(value: &str) -> String {
    let replaced = UNSAFE_ID.replace_all(value, "-");
    let trimmed: String = replaced.trim_matches('-').chars().take(120).collect();
    if trimmed.is_empty() {
        "unknown".to_owned()
    } else {
        trimmed
    }
}

fn node_labels(node: &GraphNode) -> Vec<&str> {
    node.evidence
        .first()
        .and_then(|evidence| evidence.get("labels"))
        .and_then(Value::as_array)
        .map(|labels| labels.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn evidence_str<'a>(node: &'a GraphNode, key: &str) -> Option<&'a str> {
    node.evidence
        .first()
        .and_then(|evidence| evidence.get(key))
        .and_then(Value::as_str)
}

fn is_symbol_like(node: &GraphNode, labels: &[&str]) -> bool {
    node.kind == "symbol"
        || node.kind == "class"
        || labels.iter().any(|label| {
            matches!(
                *label,
                "Class" | "Interface" | "Trait" | "Struct" | "Method" | "Function" | "Test"
            )
        })
}

fn is_type_like(node: &GraphNode, labels: &[&str]) -> bool {
    node.kind == "class"
        || labels
            .iter()
            .any(|label| matches!(*label, "Class" | "Interface" | "Trait" | "Struct" | "Type"))
}

struct SymbolRow {
    id: String,
    path: String,
    name: String,
    type_like: bool,
    method_name: Option<String>,
    declaring_type: Option<String>,
    span: Option<SourceSpan>,
}

fn declaring_type_name(qualified: Option<&str>) -> Option<String> {
    let parts: Vec<&str> = qualified?.split('.').collect();
    if parts.len() > 1 {
        Some(parts[parts.len() - 2].to_owned())
    } else {
        None
    }
}

fn method_name_of(name: &str, qualified: Option<&str>, labels: &[&str]) -> Option<String> {
    let dotted = qualified.is_some_and(|value| value.contains('.'));
    if !(labels.contains(&"Method") || dotted) {
        return None;
    }
    if !name.is_empty() {
        return Some(name.to_owned());
    }
    qualified
        .and_then(|value| value.rsplit('.').next())
        .map(str::to_owned)
}

/// Where `SymbolIndex::resolve` stopped. `state` is `resolved`, `ambiguous` or `unresolved`;
/// `tier` is `same_file`, `import`, `global_unique`, `global` or `none`.
struct Outcome {
    state: &'static str,
    tier: &'static str,
    reason: Option<&'static str>,
    symbol: Option<usize>,
    candidates: Vec<String>,
}

struct SymbolIndex {
    rows: Vec<SymbolRow>,
    by_path: HashMap<String, Vec<usize>>,
    by_name: HashMap<String, Vec<usize>>,
    by_path_name: HashMap<(String, String), Vec<usize>>,
    imported: HashMap<String, BTreeSet<String>>,
}

impl SymbolIndex {
    fn new(generation: &GraphGeneration) -> Self {
        let mut index = Self {
            rows: Vec::new(),
            by_path: HashMap::new(),
            by_name: HashMap::new(),
            by_path_name: HashMap::new(),
            imported: HashMap::new(),
        };
        for node in &generation.nodes {
            let labels = node_labels(node);
            if !is_symbol_like(node, &labels) {
                continue;
            }
            let Some(path) = node.path.as_deref() else {
                continue;
            };
            let path = normalize_path(path);
            let name = node.name.clone().unwrap_or_default();
            let qualified = evidence_str(node, "qualifiedName");
            let position = index.rows.len();
            index.rows.push(SymbolRow {
                id: node.id.clone(),
                path: path.clone(),
                name: name.clone(),
                type_like: is_type_like(node, &labels),
                method_name: method_name_of(&name, qualified, &labels),
                declaring_type: declaring_type_name(qualified),
                span: span_of(&node.evidence),
            });
            index
                .by_path_name
                .entry((path.clone(), name.clone()))
                .or_default()
                .push(position);
            index.by_path.entry(path).or_default().push(position);
            index.by_name.entry(name).or_default().push(position);
        }
        for edge in &generation.edges {
            if edge.kind != "IMPORTS" {
                continue;
            }
            let Some(target) = edge.target.as_deref() else {
                continue;
            };
            if let (Some(from), Some(to)) = (
                edge.source.strip_prefix("file:"),
                target.strip_prefix("file:"),
            ) {
                index
                    .imported
                    .entry(normalize_path(from))
                    .or_default()
                    .insert(normalize_path(to));
            }
        }
        index
    }

    fn pick(&self, rows: Option<&Vec<usize>>, types_only: bool) -> Vec<usize> {
        rows.into_iter()
            .flatten()
            .copied()
            .filter(|position| !types_only || self.rows[*position].type_like)
            .collect()
    }

    fn sorted_ids(&self, positions: impl Iterator<Item = usize>) -> Vec<String> {
        let mut ids: Vec<String> = positions.map(|p| self.rows[p].id.clone()).collect();
        ids.sort();
        ids
    }

    fn resolve(&self, from_path: &str, name: &str, types_only: bool) -> Outcome {
        let path = normalize_path(from_path);
        let local = self.pick(
            self.by_path_name.get(&(path.clone(), name.to_owned())),
            types_only,
        );
        if local.len() == 1 {
            return Outcome {
                state: "resolved",
                tier: "same_file",
                reason: None,
                symbol: Some(local[0]),
                candidates: vec![self.rows[local[0]].id.clone()],
            };
        }
        if local.len() > 1 {
            return Outcome {
                state: "ambiguous",
                tier: "same_file",
                reason: Some("same_file_name_ambiguous"),
                symbol: None,
                candidates: self.sorted_ids(local.into_iter()),
            };
        }
        let mut imported: BTreeMap<&str, usize> = BTreeMap::new();
        for target in self.imported.get(&path).into_iter().flatten() {
            let rows = self.pick(
                self.by_path_name.get(&(target.clone(), name.to_owned())),
                types_only,
            );
            for position in rows {
                imported.insert(self.rows[position].id.as_str(), position);
            }
        }
        if imported.len() == 1 {
            let position = *imported.values().next().unwrap_or(&0);
            return Outcome {
                state: "resolved",
                tier: "import",
                reason: None,
                symbol: Some(position),
                candidates: vec![self.rows[position].id.clone()],
            };
        }
        if imported.len() > 1 {
            return Outcome {
                state: "ambiguous",
                tier: "import",
                reason: Some("imported_name_ambiguous"),
                symbol: None,
                candidates: imported.keys().map(|id| (*id).to_owned()).collect(),
            };
        }
        let global = self.pick(self.by_name.get(name), types_only);
        if global.len() == 1 {
            return Outcome {
                state: "resolved",
                tier: "global_unique",
                reason: None,
                symbol: Some(global[0]),
                candidates: vec![self.rows[global[0]].id.clone()],
            };
        }
        if global.len() > 1 {
            return Outcome {
                state: "ambiguous",
                tier: "global",
                reason: Some("global_name_ambiguous"),
                symbol: None,
                candidates: self.sorted_ids(global.into_iter()),
            };
        }
        Outcome {
            state: "unresolved",
            tier: "none",
            reason: Some("symbol_not_found"),
            symbol: None,
            candidates: Vec::new(),
        }
    }

    fn source_symbol(&self, path: &str, name: &str, types_only: bool) -> Option<usize> {
        let rows = self.pick(
            self.by_path_name
                .get(&(normalize_path(path), name.to_owned())),
            types_only,
        );
        if rows.len() == 1 {
            Some(rows[0])
        } else {
            None
        }
    }
}

struct Declaration {
    source_name: String,
    target_name: String,
    kind: &'static str,
    line: u64,
}

fn split_top_level(list: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (offset, character) in list.char_indices() {
        match character {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            ',' if depth <= 0 => {
                parts.push(&list[start..offset]);
                start = offset + 1;
            }
            _ => {}
        }
    }
    parts.push(&list[start..]);
    parts
}

fn list_names(list: &str, name: &Regex, skip_keyword_arguments: bool) -> Vec<String> {
    split_top_level(list)
        .into_iter()
        .filter_map(|item| {
            let item = item.trim();
            let found = name.captures(item)?.get(1)?;
            if skip_keyword_arguments && item[found.end()..].trim_start().starts_with('=') {
                return None;
            }
            Some(found.as_str().to_owned())
        })
        .collect()
}

fn declaration(source: &str, target: &str, kind: &'static str, line: u64) -> Declaration {
    Declaration {
        source_name: source.to_owned(),
        target_name: target.to_owned(),
        kind,
        line,
    }
}

fn relation_declarations(text: &str) -> Vec<Declaration> {
    let mut rows = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line_no = index as u64 + 1;
        if let Some(captures) = CLASS_EXTENDS.captures(line) {
            rows.push(declaration(&captures[1], &captures[2], "INHERITS", line_no));
            let implemented = captures.get(3).map_or("", |found| found.as_str());
            for name in list_names(implemented, &JS_NAME, false) {
                rows.push(declaration(&captures[1], &name, "IMPLEMENTS", line_no));
            }
            continue;
        }
        if let Some(captures) = CLASS_IMPLEMENTS.captures(line) {
            for name in list_names(&captures[2], &JS_NAME, false) {
                rows.push(declaration(&captures[1], &name, "IMPLEMENTS", line_no));
            }
            continue;
        }
        if let Some(captures) = INTERFACE_EXTENDS.captures(line) {
            for name in list_names(&captures[2], &JS_NAME, false) {
                rows.push(declaration(&captures[1], &name, "INHERITS", line_no));
            }
            continue;
        }
        if let Some(captures) = PY_CLASS.captures(line) {
            for name in list_names(&captures[2], &PY_NAME, true) {
                rows.push(declaration(&captures[1], &name, "INHERITS", line_no));
            }
            continue;
        }
        if let Some(captures) = RUST_IMPL.captures(line) {
            rows.push(declaration(
                &captures[2],
                &captures[1],
                "IMPLEMENTS",
                line_no,
            ));
        }
    }
    rows
}

fn fact_edge(
    generation_id: &str,
    kind: &str,
    source: &str,
    target: &str,
    span: &SourceSpan,
    tier: &str,
    extra: Value,
) -> GraphEdge {
    let mut evidence = json!({
        "path": span.path,
        "startLine": span.start,
        "endLine": span.end,
        "contentHash": span.hash,
        "provider": STRUCTURAL_INTELLIGENCE_PROVIDER_ID,
        "providerVersion": STRUCTURAL_INTELLIGENCE_PROVIDER_VERSION,
        "precisionTier": PRECISION_TIER,
        "confidenceTier": tier,
        "confidence": tier_confidence(tier).unwrap_or(0.0),
        "resolved": true,
    });
    if let (Some(base), Some(extra)) = (evidence.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    GraphEdge {
        id: format!("edge:{kind}:{source}->{target}:{STRUCTURAL_INTELLIGENCE_PROVIDER_ID}"),
        kind: kind.to_owned(),
        source: source.to_owned(),
        target: Some(target.to_owned()),
        generation_id: generation_id.to_owned(),
        evidence: vec![evidence],
    }
}

struct FrontierSite<'a> {
    path: &'a str,
    line: u64,
    relation: &'a str,
    hash: &'a str,
}

fn declaration_frontier(
    site: FrontierSite<'_>,
    source: Option<&str>,
    target_name: &str,
    outcome_state: &str,
    reason: &str,
    candidates: Vec<String>,
) -> StructuralFrontier {
    let FrontierSite {
        path,
        line,
        relation,
        hash,
    } = site;
    StructuralFrontier {
        id: format!(
            "frontier:{}:{line}:{relation}:{}",
            safe(path),
            safe(target_name)
        ),
        source: source.map(str::to_owned),
        source_path: Some(path.to_owned()),
        line: Some(line),
        relation: relation.to_owned(),
        target_name: Some(target_name.to_owned()),
        dispatch: "lexical_scope".to_owned(),
        state: outcome_state.to_owned(),
        reason: reason.to_owned(),
        candidates,
        evidence: vec![json!({
            "path": path,
            "startLine": line,
            "endLine": line,
            "contentHash": hash,
        })],
    }
}

fn existing_frontiers(generation: &GraphGeneration) -> (Vec<StructuralFrontier>, usize) {
    let mut rows = Vec::new();
    let mut omitted = 0usize;
    for edge in &generation.edges {
        if edge.target.is_some() {
            continue;
        }
        if edge
            .evidence
            .first()
            .and_then(|evidence| evidence.get("resolved"))
            .and_then(Value::as_bool)
            == Some(true)
        {
            continue;
        }
        if rows.len() >= MAX_EXISTING_FRONTIERS {
            omitted += 1;
            continue;
        }
        let first = edge.evidence.first();
        let reason = edge
            .evidence
            .iter()
            .find_map(|evidence| evidence.get("reason").and_then(Value::as_str))
            .unwrap_or("unresolved_relation");
        let candidates: Vec<String> = edge
            .evidence
            .iter()
            .find_map(|evidence| {
                evidence
                    .get("candidates")
                    .or_else(|| {
                        evidence
                            .get("moduleResolution")
                            .and_then(|claim| claim.get("candidates"))
                    })
                    .and_then(Value::as_array)
            })
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let target_name = first
            .and_then(|evidence| {
                evidence
                    .get("specifier")
                    .or_else(|| evidence.get("callName"))
            })
            .and_then(Value::as_str)
            .map(str::to_owned);
        rows.push(StructuralFrontier {
            id: frontier_id(&edge.id),
            source: Some(edge.source.clone()),
            source_path: first
                .and_then(|evidence| evidence.get("path"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            line: first
                .and_then(|evidence| evidence.get("startLine"))
                .and_then(Value::as_u64),
            relation: edge.kind.clone(),
            target_name,
            dispatch: match edge.kind.as_str() {
                "CALLS" => "call",
                "IMPORTS" => "module",
                _ => "reference",
            }
            .to_owned(),
            state: if reason.to_ascii_lowercase().contains("ambig") {
                "ambiguous"
            } else {
                "unresolved"
            }
            .to_owned(),
            reason: reason.to_owned(),
            candidates,
            evidence: first
                .and_then(|_| span_of(&edge.evidence))
                .map(|span| vec![span.value()])
                .unwrap_or_default(),
        });
    }
    (rows, omitted)
}

/// `frontier:` plus the sanitised edge id; a truncated id gets a hash of the full id, so two long
/// ids that share a prefix stay distinct.
fn frontier_id(edge_id: &str) -> String {
    let short = safe(edge_id);
    let full = UNSAFE_ID.replace_all(edge_id, "-");
    if full.trim_matches('-').chars().count() <= 120 {
        return format!("frontier:{short}");
    }
    let digest = rightkit_fs::digest::sha256_bytes(edge_id.as_bytes());
    format!("frontier:{short}-{}", &digest[..16])
}

struct Hierarchy {
    kind: &'static str,
    source: usize,
    target: usize,
    span: SourceSpan,
}

#[derive(Default)]
struct NodePatch {
    raw_declared_type: Option<String>,
    declaring_type: Option<String>,
    parent_symbol: Option<String>,
}

fn add_overrides(
    index: &SymbolIndex,
    hierarchy: &[Hierarchy],
    generation_id: &str,
    edges: &mut Vec<GraphEdge>,
    frontiers: &mut Vec<StructuralFrontier>,
    patches: &mut HashMap<String, NodePatch>,
) {
    let mut methods: HashMap<(&str, &str, &str), Vec<usize>> = HashMap::new();
    for (position, row) in index.rows.iter().enumerate() {
        let (Some(name), Some(type_name)) =
            (row.method_name.as_deref(), row.declaring_type.as_deref())
        else {
            continue;
        };
        methods
            .entry((row.path.as_str(), type_name, name))
            .or_default()
            .push(position);
        let patch = patches.entry(row.id.clone()).or_default();
        patch.declaring_type = Some(type_name.to_owned());
        patch.parent_symbol = index
            .source_symbol(&row.path, type_name, true)
            .map(|parent| index.rows[parent].id.clone());
    }
    for relation in hierarchy.iter().filter(|item| item.kind == "INHERITS") {
        let child_type = &index.rows[relation.source];
        let base_type = &index.rows[relation.target];
        let child_methods = index
            .by_path
            .get(&child_type.path)
            .into_iter()
            .flatten()
            .map(|position| &index.rows[*position])
            .filter(|row| {
                row.declaring_type.as_deref() == Some(child_type.name.as_str())
                    && row.method_name.is_some()
            });
        for child in child_methods {
            let Some(method) = child.method_name.as_deref() else {
                continue;
            };
            let bases = methods
                .get(&(base_type.path.as_str(), base_type.name.as_str(), method))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let span = child.span.clone().unwrap_or_else(|| relation.span.clone());
            if bases.len() == 1 {
                edges.push(fact_edge(
                    generation_id,
                    "OVERRIDES",
                    &child.id,
                    &index.rows[bases[0]].id,
                    &span,
                    EXACT,
                    json!({"declaringType": child_type.id, "baseType": base_type.id}),
                ));
            } else if bases.len() > 1 {
                frontiers.push(StructuralFrontier {
                    id: format!("frontier:override:{}", safe(&child.id)),
                    source: Some(child.id.clone()),
                    source_path: Some(child.path.clone()),
                    line: Some(span.start),
                    relation: "OVERRIDES".to_owned(),
                    target_name: Some(method.to_owned()),
                    dispatch: "inheritance_member_lookup".to_owned(),
                    state: "ambiguous".to_owned(),
                    reason: "base_member_ambiguous".to_owned(),
                    candidates: index.sorted_ids(bases.iter().copied()),
                    evidence: vec![span.value()],
                });
            }
        }
    }
}

fn mro_rows(type_ids: &[String], parents: &HashMap<String, Vec<String>>) -> Vec<MroRow> {
    let empty: &[String] = &[];
    let mut rows = Vec::new();
    for type_id in type_ids {
        let mut order: Vec<String> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        seen.insert(type_id.as_str());
        let mut cycle = false;
        let mut stack: Vec<(&[String], usize)> =
            vec![(parents.get(type_id).map(Vec::as_slice).unwrap_or(empty), 0)];
        while let Some(top) = stack.last_mut() {
            let list = top.0;
            if top.1 >= list.len() {
                stack.pop();
                continue;
            }
            let parent = &list[top.1];
            top.1 += 1;
            if seen.contains(parent.as_str()) {
                cycle = true;
                continue;
            }
            seen.insert(parent.as_str());
            order.push(parent.clone());
            stack.push((parents.get(parent).map(Vec::as_slice).unwrap_or(empty), 0));
        }
        if !order.is_empty() || cycle {
            rows.push(MroRow {
                type_id: type_id.clone(),
                order,
                cycle,
            });
        }
    }
    rows.sort_by(|left, right| left.type_id.cmp(&right.type_id));
    rows
}

fn parent_map(edges: impl Iterator<Item = (String, String)>) -> HashMap<String, Vec<String>> {
    let mut parents: HashMap<String, Vec<String>> = HashMap::new();
    for (source, target) in edges {
        parents.entry(source).or_default().push(target);
    }
    for list in parents.values_mut() {
        list.sort();
    }
    parents
}

/// The method resolution order of every type of a stored generation, from its INHERITS edges.
pub fn mro_projection(generation: &GraphGeneration) -> Vec<MroRow> {
    let index = SymbolIndex::new(generation);
    let type_ids: Vec<String> = index
        .rows
        .iter()
        .filter(|row| row.type_like)
        .map(|row| row.id.clone())
        .collect();
    let parents = parent_map(
        generation
            .edges
            .iter()
            .filter(|edge| edge.kind == "INHERITS")
            .filter_map(|edge| Some((edge.source.clone(), edge.target.clone()?))),
    );
    mro_rows(&type_ids, &parents)
}

fn canonical_event_topics(
    generation: &mut GraphGeneration,
    generation_id: &str,
    edges: &mut Vec<GraphEdge>,
) {
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (position, node) in generation.nodes.iter().enumerate() {
        if !node_labels(node).contains(&"EventTopic") {
            continue;
        }
        let Some(name) = node.name.as_deref() else {
            continue;
        };
        if DYNAMIC_TOPIC.is_match(name) {
            continue;
        }
        groups.entry(name.to_owned()).or_default().push(position);
    }
    let mut node_ids: HashSet<String> = generation
        .nodes
        .iter()
        .map(|node| node.id.clone())
        .collect();
    let mut aliases: HashMap<String, String> = HashMap::new();
    let mut created: Vec<GraphNode> = Vec::new();
    for (name, positions) in &groups {
        let canonical_id = format!(
            "{TOPIC_PREFIX}sha256:{}",
            rightkit_fs::digest::sha256_bytes(name.as_bytes())
        );
        if node_ids.insert(canonical_id.clone()) {
            let mut evidence = vec![json!({
                "path": Value::Null,
                "startLine": 1,
                "endLine": 1,
                "contentHash": Value::Null,
                "provider": STRUCTURAL_INTELLIGENCE_PROVIDER_ID,
                "providerVersion": STRUCTURAL_INTELLIGENCE_PROVIDER_VERSION,
                "precisionTier": PRECISION_TIER,
                "labels": ["EventTopic"],
                "qualifiedName": format!("event:{name}"),
                "domainIdentity": {"kind": "event_topic", "address": name},
            })];
            let mut seen: HashSet<String> = HashSet::new();
            for position in positions {
                if evidence.len() > MAX_TOPIC_EVIDENCE {
                    break;
                }
                if let Some(span) = span_of(&generation.nodes[*position].evidence) {
                    let value = span.value();
                    if seen.insert(value.to_string()) {
                        evidence.push(value);
                    }
                }
            }
            created.push(GraphNode {
                id: canonical_id.clone(),
                kind: "domain".to_owned(),
                path: None,
                name: Some(name.clone()),
                generation_id: generation_id.to_owned(),
                evidence,
            });
        }
        for position in positions {
            aliases.insert(generation.nodes[*position].id.clone(), canonical_id.clone());
        }
    }
    generation.nodes.extend(created);
    if aliases.is_empty() {
        return;
    }
    for edge in &mut generation.edges {
        let replacement = edge
            .target
            .as_deref()
            .and_then(|target| aliases.get(target))
            .cloned();
        if replacement.is_some() {
            edge.target = replacement;
        }
    }
    let edge_ids: HashSet<&str> = generation
        .edges
        .iter()
        .map(|edge| edge.id.as_str())
        .collect();
    let mut handled: Vec<GraphEdge> = Vec::new();
    for edge in &generation.edges {
        if edge.kind != "CONSUMES" || edge.source.is_empty() {
            continue;
        }
        let Some(target) = edge.target.as_deref() else {
            continue;
        };
        if !target.starts_with(TOPIC_PREFIX) {
            continue;
        }
        let id = format!(
            "edge:HANDLES:{target}->{}:{STRUCTURAL_INTELLIGENCE_PROVIDER_ID}",
            edge.source
        );
        if edge_ids.contains(id.as_str()) {
            continue;
        }
        let Some(span) = span_of(&edge.evidence) else {
            continue;
        };
        let handles = fact_edge(
            generation_id,
            "HANDLES",
            target,
            &edge.source,
            &span,
            EXACT,
            json!({"dispatch": "event_literal"}),
        );
        handled.push(handles);
    }
    edges.extend(handled);
}

fn classify_tests(
    generation: &mut GraphGeneration,
    generation_id: &str,
    edges: &mut Vec<GraphEdge>,
) -> Vec<StructuralTest> {
    let mut tests: Vec<(usize, String)> = Vec::new();
    for (position, node) in generation.nodes.iter().enumerate() {
        let labels = node_labels(node);
        if !is_symbol_like(node, &labels) {
            continue;
        }
        let path = normalize_path(node.path.as_deref().unwrap_or(""));
        let testish = labels.contains(&"Test")
            || TEST_PATH.is_match(&path)
            || TEST_NAME.is_match(node.name.as_deref().unwrap_or(""));
        if !testish {
            continue;
        }
        let framework = evidence_str(node, "testFramework")
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if path.ends_with(".py") {
                    "python"
                } else if JS_EXTENSION.is_match(&path) {
                    "javascript"
                } else {
                    "unknown"
                }
                .to_owned()
            });
        tests.push((position, framework));
    }
    for (position, framework) in &tests {
        let Some(object) = generation.nodes[*position]
            .evidence
            .first_mut()
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        let labels = object
            .entry("labels")
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(labels) = labels.as_array_mut() {
            if !labels.iter().any(|label| label.as_str() == Some("Test")) {
                labels.push(json!("Test"));
            }
        }
        object.insert("entityKind".to_owned(), json!("test"));
        object
            .entry("testFramework")
            .or_insert_with(|| json!(framework));
        object.insert("entryPoint".to_owned(), json!(true));
    }
    let test_ids: HashSet<&str> = tests
        .iter()
        .map(|(position, _)| generation.nodes[*position].id.as_str())
        .collect();
    let mut outgoing: HashMap<&str, Vec<&GraphEdge>> = HashMap::new();
    for edge in &generation.edges {
        if (edge.kind == "CALLS" || edge.kind == "REFERENCES") && edge.target.is_some() {
            outgoing.entry(edge.source.as_str()).or_default().push(edge);
        }
    }
    let mut known: HashSet<&str> = generation
        .edges
        .iter()
        .map(|edge| edge.id.as_str())
        .collect();
    known.extend(edges.iter().map(|edge| edge.id.as_str()));
    let mut added: Vec<GraphEdge> = Vec::new();
    let mut added_ids: HashSet<String> = HashSet::new();
    for (position, _) in &tests {
        let test = &generation.nodes[*position];
        for relation in outgoing.get(test.id.as_str()).into_iter().flatten() {
            let Some(target) = relation.target.as_deref() else {
                continue;
            };
            if test_ids.contains(target) {
                continue;
            }
            let id = format!(
                "edge:TESTS:{}->{target}:{STRUCTURAL_INTELLIGENCE_PROVIDER_ID}",
                test.id
            );
            if known.contains(id.as_str()) || added_ids.contains(&id) {
                continue;
            }
            let Some(span) = span_of(&relation.evidence).or_else(|| span_of(&test.evidence)) else {
                continue;
            };
            let tier = relation
                .evidence
                .first()
                .and_then(|evidence| evidence.get("confidenceTier"))
                .and_then(Value::as_str)
                .filter(|tier| tier_confidence(tier).is_ok())
                .unwrap_or(SAME_FILE);
            added_ids.insert(id);
            added.push(fact_edge(
                generation_id,
                "TESTS",
                &test.id,
                target,
                &span,
                tier,
                json!({"reachability": "direct_static", "viaRelationId": relation.id}),
            ));
        }
    }
    let mut summary: Vec<StructuralTest> = tests
        .iter()
        .map(|(position, framework)| {
            let node = &generation.nodes[*position];
            StructuralTest {
                id: node.id.clone(),
                path: node.path.clone(),
                framework: framework.clone(),
            }
        })
        .collect();
    summary.sort_by(|left, right| left.id.cmp(&right.id));
    edges.extend(added);
    summary
}

fn apply_patches(generation: &mut GraphGeneration, patches: &HashMap<String, NodePatch>) {
    if patches.is_empty() {
        return;
    }
    for node in &mut generation.nodes {
        let Some(patch) = patches.get(&node.id) else {
            continue;
        };
        let Some(object) = node.evidence.first_mut().and_then(Value::as_object_mut) else {
            continue;
        };
        if let Some(value) = &patch.raw_declared_type {
            object
                .entry("rawDeclaredType")
                .or_insert_with(|| json!(value));
        }
        if let Some(value) = &patch.declaring_type {
            object
                .entry("declaringType")
                .or_insert_with(|| json!(value));
        }
        if let Some(value) = &patch.parent_symbol {
            object.entry("parentSymbol").or_insert_with(|| json!(value));
        }
    }
}

/// Port of `augmentStructuralIntelligence`. Runs over a complete generation before its identity
/// is computed, after the provider registry and before framework intelligence, as the legacy
/// build did. Returns what it added; the generation is changed in place.
pub fn augment_graph_generation(
    generation: &mut GraphGeneration,
    files: &[FileRecord],
) -> StructuralIntelligenceSummary {
    let generation_id = generation.generation_id.clone();
    let index = SymbolIndex::new(generation);
    let mut edges: Vec<GraphEdge> = Vec::new();
    let (mut frontiers, frontiers_omitted) = existing_frontiers(generation);
    let mut hierarchy: Vec<Hierarchy> = Vec::new();
    let mut patches: HashMap<String, NodePatch> = HashMap::new();
    for file in files {
        if !file.is_code() {
            continue;
        }
        let Some(text) = file.text.as_deref() else {
            continue;
        };
        for found in relation_declarations(text) {
            let Some(source) = index.source_symbol(&file.path, &found.source_name, true) else {
                frontiers.push(declaration_frontier(
                    FrontierSite {
                        path: &file.path,
                        line: found.line,
                        relation: found.kind,
                        hash: &file.content_hash,
                    },
                    None,
                    &found.target_name,
                    "unresolved",
                    "declaring_type_not_found",
                    Vec::new(),
                ));
                continue;
            };
            let source_id = index.rows[source].id.as_str();
            let outcome = index.resolve(&file.path, &found.target_name, true);
            let target = match (outcome.state, outcome.symbol) {
                ("resolved", Some(target)) => target,
                _ => {
                    frontiers.push(declaration_frontier(
                        FrontierSite {
                            path: &file.path,
                            line: found.line,
                            relation: found.kind,
                            hash: &file.content_hash,
                        },
                        Some(source_id),
                        &found.target_name,
                        outcome.state,
                        outcome.reason.unwrap_or("resolution_stopped"),
                        outcome.candidates,
                    ));
                    continue;
                }
            };
            let tier = if outcome.tier == "same_file" {
                SAME_FILE
            } else {
                EXACT
            };
            let span = SourceSpan {
                path: file.path.clone(),
                start: found.line,
                end: found.line,
                hash: Some(file.content_hash.clone()),
            };
            edges.push(fact_edge(
                &generation_id,
                found.kind,
                source_id,
                &index.rows[target].id,
                &span,
                tier,
                json!({"resolutionTier": outcome.tier}),
            ));
            patches
                .entry(source_id.to_owned())
                .or_default()
                .raw_declared_type
                .get_or_insert_with(|| found.target_name.clone());
            hierarchy.push(Hierarchy {
                kind: found.kind,
                source,
                target,
                span,
            });
        }
    }
    add_overrides(
        &index,
        &hierarchy,
        &generation_id,
        &mut edges,
        &mut frontiers,
        &mut patches,
    );
    apply_patches(generation, &patches);
    canonical_event_topics(generation, &generation_id, &mut edges);
    let tests = classify_tests(generation, &generation_id, &mut edges);

    let existing: HashSet<String> = generation
        .edges
        .iter()
        .map(|edge| edge.id.clone())
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let new_edges: Vec<GraphEdge> = edges
        .into_iter()
        .filter(|edge| !existing.contains(&edge.id) && seen.insert(edge.id.clone()))
        .collect();
    let override_edges = new_edges
        .iter()
        .filter(|edge| edge.kind == "OVERRIDES")
        .count();
    let dynamic_dispatch_edges = new_edges
        .iter()
        .filter(|edge| edge.kind == "HANDLES")
        .count();
    generation.edges.extend(new_edges);

    let type_ids: Vec<String> = index
        .rows
        .iter()
        .filter(|row| row.type_like)
        .map(|row| row.id.clone())
        .collect();
    let parents = parent_map(
        hierarchy
            .iter()
            .filter(|item| item.kind == "INHERITS")
            .map(|item| {
                (
                    index.rows[item.source].id.clone(),
                    index.rows[item.target].id.clone(),
                )
            }),
    );
    let mro = mro_rows(&type_ids, &parents);
    frontiers.sort_by(|left, right| left.id.cmp(&right.id));
    generation
        .nodes
        .sort_by(|left, right| left.id.cmp(&right.id));
    generation
        .edges
        .sort_by(|left, right| left.id.cmp(&right.id));
    StructuralIntelligenceSummary {
        provider: STRUCTURAL_INTELLIGENCE_PROVIDER_ID.to_owned(),
        version: STRUCTURAL_INTELLIGENCE_PROVIDER_VERSION.to_owned(),
        hierarchy_edges: hierarchy.len(),
        override_edges,
        dynamic_dispatch_edges,
        tests,
        mro,
        frontiers,
        frontiers_omitted,
    }
}

#[cfg(test)]
mod frontier_id_tests {
    use super::*;

    #[test]
    fn long_edge_ids_with_one_prefix_keep_distinct_frontier_ids() {
        let prefix = "e".repeat(130);
        let left = frontier_id(&format!("{prefix}-a"));
        let right = frontier_id(&format!("{prefix}-b"));
        assert_ne!(left, right);
        assert_eq!(frontier_id("short.id"), "frontier:short.id");
    }
}
