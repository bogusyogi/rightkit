// Ported from blueprint/src/graph/framework-intelligence.mjs (JS legacy
// source). Detects framework-level bindings (config reads, ORM/SQL access,
// dependency injection, RPC/tool contracts, UI routing) from raw file text
// and augments a generation's node/edge set with domain nodes + edges.
//
// This port operates on a minimal, self-contained generation shape
// (`FiGeneration`) rather than the crate's full `Generation`/store types,
// since the legacy module itself only depends on a plain `{ nodes, edges }`
// bag plus exact-symbol resolution. Symbol binding goes through `ScopeIndex`, a
// port of `resolveScopedSymbol` (same file, then imported files, then a globally
// unique name; a tie stops at a frontier).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::graph::ConfidenceTier;

pub const FRAMEWORK_INTELLIGENCE_PROVIDER_ID: &str = "blueprint-framework-intelligence";
pub const FRAMEWORK_INTELLIGENCE_PROVIDER_VERSION: &str = "bindings-contracts-ui-v1";

#[derive(Debug, Clone, Default, Serialize)]
pub struct FiEvidence {
    pub path: String,
    #[serde(rename = "startLine")]
    pub start_line: i64,
    #[serde(rename = "endLine")]
    pub end_line: i64,
    #[serde(rename = "contentHash")]
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct FiNode {
    pub id: String,
    pub kind: String,
    pub labels: Vec<String>,
    pub name: String,
    #[serde(rename = "qualifiedName")]
    pub qualified_name: String,
    pub path: Option<String>,
    pub evidence: Vec<FiEvidence>,
    #[serde(rename = "entryPoint", skip_serializing_if = "Option::is_none")]
    pub entry_point: Option<bool>,
    #[serde(rename = "contractKind", skip_serializing_if = "Option::is_none")]
    pub contract_kind: Option<String>,
    #[serde(rename = "contractRoles", skip_serializing_if = "Vec::is_empty")]
    pub contract_roles: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct FiEdge {
    pub id: String,
    pub kind: String,
    pub source: String,
    pub target: String,
    pub confidence: f64,
    #[serde(rename = "confidenceTier")]
    pub confidence_tier: String,
    pub resolved: bool,
    pub evidence: Vec<FiEvidence>,
}

/// Most evidence entries one framework node keeps. A config key or table read from tens of
/// thousands of files would otherwise grow one node's evidence without bound; the first entries
/// in file order are kept and later identical or surplus ones are dropped.
pub const MAX_NODE_EVIDENCE: usize = 64;

#[derive(Debug, Clone, Default)]
pub struct FiGeneration {
    pub nodes: Vec<FiNode>,
    pub edges: Vec<FiEdge>,
    /// Importing file path -> paths of the files its resolved IMPORTS edges reach. The scope
    /// resolver reads it for the import tier (`structural-intelligence.mjs` `importedPaths`).
    pub imported_paths: HashMap<String, BTreeSet<String>>,
    // Lookup tables kept beside `nodes` and `edges` (both are only ever appended to here), so a
    // node or edge is found without a scan of every node: id -> first index, and the edge ids.
    node_index: HashMap<String, usize>,
    edge_ids: HashSet<String>,
    indexed_nodes: usize,
    indexed_edges: usize,
}

impl FiGeneration {
    /// Indexes the nodes and edges appended since the last call. The first node with an id wins,
    /// as the linear lookup it replaces did.
    fn sync_index(&mut self) {
        for (index, node) in self.nodes.iter().enumerate().skip(self.indexed_nodes) {
            self.node_index.entry(node.id.clone()).or_insert(index);
        }
        self.indexed_nodes = self.nodes.len();
        for edge in self.edges.iter().skip(self.indexed_edges) {
            self.edge_ids.insert(edge.id.clone());
        }
        self.indexed_edges = self.edges.len();
    }

    fn node_mut(&mut self, id: &str) -> Option<&mut FiNode> {
        self.sync_index();
        let index = *self.node_index.get(id)?;
        self.nodes.get_mut(index)
    }

    fn has_edge(&mut self, id: &str) -> bool {
        self.sync_index();
        self.edge_ids.contains(id)
    }
}

/// A file to scan. The text is borrowed from the caller's file records, never copied.
#[derive(Debug, Clone)]
pub struct FiFile<'a> {
    pub path: String,
    pub content_hash: Option<String>,
    pub text: &'a str,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Frontier {
    pub id: String,
    #[serde(rename = "sourcePath")]
    pub source_path: String,
    pub line: i64,
    pub relation: String,
    #[serde(rename = "targetName")]
    pub target_name: String,
    pub state: String,
    pub reason: String,
    #[serde(default)]
    pub candidates: Vec<String>,
    pub evidence: Vec<FiEvidence>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct FrameworkIntelligenceSummary {
    pub provider: String,
    pub di: u64,
    pub orm: u64,
    pub config: u64,
    pub rpc: u64,
    pub ui: u64,
    /// Tauri `#[tauri::command]` definitions and `invoke("name")` calls.
    pub tauri: u64,
    /// Next.js file-system routes (app router `page`/`route`, pages router).
    pub routes: u64,
    /// JSX uses of a component defined in an imported file.
    pub react: u64,
    pub frontiers: Vec<Frontier>,
}

fn normalize_path(value: &str) -> String {
    let replaced = value.replace('\\', "/");
    replaced.strip_prefix("./").unwrap_or(&replaced).to_string()
}

fn sha_hex(value: &str) -> String {
    rightkit_fs::digest::sha256_bytes(value.as_bytes())
}

fn domain_id(kind: &str, address: &str) -> String {
    format!(
        "domain:{kind}:sha256:{}",
        sha_hex(&format!("{kind}\0{address}"))
    )
}

fn evidence(file: &FiFile<'_>, line: i64) -> Vec<FiEvidence> {
    vec![FiEvidence {
        path: file.path.clone(),
        start_line: line,
        end_line: line,
        content_hash: file.content_hash.clone(),
    }]
}

struct EnsureDomainOpts<'a> {
    contract_kind: Option<&'a str>,
    contract_role: Option<&'a str>,
    entry_point: bool,
}

fn ensure_domain(
    generation: &mut FiGeneration,
    kind: &str,
    address: &str,
    file: &FiFile<'_>,
    line: i64,
    opts: EnsureDomainOpts,
) -> String {
    let id = domain_id(kind, address);
    if let Some(node) = generation.node_mut(&id) {
        let found = FiEvidence {
            path: file.path.clone(),
            start_line: line,
            end_line: line,
            content_hash: file.content_hash.clone(),
        };
        if node.evidence.len() < MAX_NODE_EVIDENCE
            && !node.evidence.iter().any(|seen| {
                seen.path == found.path
                    && seen.start_line == found.start_line
                    && seen.end_line == found.end_line
                    && seen.content_hash == found.content_hash
            })
        {
            node.evidence.push(found);
        }
        if opts.entry_point {
            node.entry_point = Some(true);
        }
        if let Some(role) = opts.contract_role {
            let mut roles: BTreeSet<String> = node.contract_roles.iter().cloned().collect();
            roles.insert(role.to_string());
            node.contract_roles = roles.into_iter().collect();
        }
        return id;
    }
    let mut contract_roles = Vec::new();
    if let Some(role) = opts.contract_role {
        contract_roles.push(role.to_string());
    }
    let node = FiNode {
        id: id.clone(),
        kind: "domain".to_string(),
        labels: vec![kind.to_string()],
        name: address.to_string(),
        qualified_name: format!("{kind}:{address}"),
        path: None,
        evidence: evidence(file, line),
        entry_point: if opts.entry_point { Some(true) } else { None },
        contract_kind: opts.contract_kind.map(|s| s.to_string()),
        contract_roles,
    };
    generation.nodes.push(node);
    id
}

fn add_edge(
    generation: &mut FiGeneration,
    kind: &str,
    source: &str,
    target: &str,
    file: &FiFile<'_>,
    line: i64,
) -> bool {
    add_edge_tiered(
        generation,
        kind,
        source,
        target,
        file,
        line,
        ConfidenceTier::ExactResolution,
    )
}

/// `add_edge` with an explicit tier: the cross-file rules below bind by name or by a string
/// literal, which the legacy framework providers rated `CROSS_FILE_HEURISTIC`.
fn add_edge_tiered(
    generation: &mut FiGeneration,
    kind: &str,
    source: &str,
    target: &str,
    file: &FiFile<'_>,
    line: i64,
    tier: ConfidenceTier,
) -> bool {
    let id = format!("edge:{kind}:{source}->{target}:{FRAMEWORK_INTELLIGENCE_PROVIDER_ID}:{line}");
    if generation.has_edge(&id) {
        return false;
    }
    generation.edges.push(FiEdge {
        id,
        kind: kind.to_string(),
        source: source.to_string(),
        target: target.to_string(),
        confidence: tier.score(),
        confidence_tier: tier.as_str().to_string(),
        resolved: true,
        evidence: evidence(file, line),
    });
    true
}

fn unsafe_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[^A-Za-z0-9_.-]+").unwrap())
}

fn frontier(
    file: &FiFile<'_>,
    line: i64,
    relation: &str,
    target_name: &str,
    outcome: &ScopeOutcome,
    reason: &str,
) -> Frontier {
    fn safe(value: &str) -> String {
        let re = unsafe_id_re();
        let cleaned = re.replace_all(value, "-");
        let trimmed = cleaned.trim_matches('-');
        let truncated: String = trimmed.chars().take(120).collect();
        if truncated.is_empty() {
            "unknown".to_string()
        } else {
            truncated
        }
    }
    Frontier {
        id: format!(
            "frontier:{FRAMEWORK_INTELLIGENCE_PROVIDER_ID}:{}:{line}:{relation}:{}",
            safe(&file.path),
            safe(target_name)
        ),
        source_path: file.path.clone(),
        line,
        relation: relation.to_string(),
        target_name: target_name.to_string(),
        state: outcome.state.to_string(),
        reason: reason.to_string(),
        candidates: outcome.candidates.clone(),
        evidence: evidence(file, line),
    }
}

/// One symbol the scope resolver can bind to.
#[derive(Debug)]
struct ScopeRow {
    id: String,
    name: String,
    qualified_name: String,
}

/// Where `ScopeIndex::resolve` stopped: `state` is `resolved`, `ambiguous` or `unresolved`;
/// `tier` is `same_file`, `import`, `global_unique`, `global` or `none`.
#[derive(Debug)]
struct ScopeOutcome {
    state: &'static str,
    tier: &'static str,
    symbol: Option<String>,
    candidates: Vec<String>,
}

impl ScopeOutcome {
    fn resolved(tier: &'static str, id: &str) -> Self {
        Self {
            state: "resolved",
            tier,
            symbol: Some(id.to_string()),
            candidates: vec![id.to_string()],
        }
    }
    fn ambiguous(tier: &'static str, ids: &BTreeSet<&str>) -> Self {
        Self {
            state: "ambiguous",
            tier,
            symbol: None,
            candidates: ids.iter().map(|id| (*id).to_string()).collect(),
        }
    }
    fn unresolved() -> Self {
        Self {
            state: "unresolved",
            tier: "none",
            symbol: None,
            candidates: Vec::new(),
        }
    }
}

/// The only id of a set, when it has exactly one.
fn only_id<'a>(ids: &BTreeSet<&'a str>) -> Option<&'a str> {
    if ids.len() == 1 {
        ids.iter().next().copied()
    } else {
        None
    }
}

/// Port of `resolveScopedSymbol` of `structural-intelligence.mjs` (`indexes` and
/// `resolveScopedSymbolFromIndexes`): exact-first lexical resolution. A unique same-file name
/// wins, then a unique exact name in a file the source file imports, then a repository-wide name
/// only when it is globally unique; a tie at a tier stops with its candidates, and nothing found
/// is `unresolved`. The earlier port of this module stopped at the same-file tier.
#[derive(Debug, Default)]
struct ScopeIndex {
    by_path: HashMap<String, Vec<ScopeRow>>,
    by_name: HashMap<String, BTreeSet<String>>,
    imported: HashMap<String, BTreeSet<String>>,
}

impl ScopeIndex {
    fn new(generation: &FiGeneration) -> Self {
        let mut index = Self::default();
        for node in &generation.nodes {
            let Some(path) = node.path.as_deref() else {
                continue;
            };
            let symbol_like = node.kind == "symbol"
                || node.kind == "class"
                || node.labels.iter().any(|label| {
                    matches!(
                        label.as_str(),
                        "Class" | "Interface" | "Trait" | "Struct" | "Method" | "Function" | "Test"
                    )
                });
            if !symbol_like {
                continue;
            }
            let row = ScopeRow {
                id: node.id.clone(),
                name: node.name.clone(),
                qualified_name: node.qualified_name.clone(),
            };
            index
                .by_path
                .entry(normalize_path(path))
                .or_default()
                .push(row);
            index
                .by_name
                .entry(node.name.clone())
                .or_default()
                .insert(node.id.clone());
        }
        for (from, targets) in &generation.imported_paths {
            let targets = targets.iter().map(|t| normalize_path(t)).collect();
            index.imported.insert(normalize_path(from), targets);
        }
        index
    }

    fn resolve(&self, from_path: &str, name: &str) -> ScopeOutcome {
        let path = normalize_path(from_path);
        let local: BTreeSet<&str> = self
            .by_path
            .get(&path)
            .into_iter()
            .flatten()
            .filter(|row| row.name == name || row.qualified_name == name)
            .map(|row| row.id.as_str())
            .collect();
        if let Some(id) = only_id(&local) {
            return ScopeOutcome::resolved("same_file", id);
        }
        if local.len() > 1 {
            return ScopeOutcome::ambiguous("same_file", &local);
        }
        let mut imported: BTreeSet<&str> = BTreeSet::new();
        for target in self.imported.get(&path).into_iter().flatten() {
            for row in self.by_path.get(target).into_iter().flatten() {
                if row.name == name {
                    imported.insert(row.id.as_str());
                }
            }
        }
        if let Some(id) = only_id(&imported) {
            return ScopeOutcome::resolved("import", id);
        }
        if imported.len() > 1 {
            return ScopeOutcome::ambiguous("import", &imported);
        }
        let global: BTreeSet<&str> = self
            .by_name
            .get(name)
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        if let Some(id) = only_id(&global) {
            return ScopeOutcome::resolved("global_unique", id);
        }
        if global.len() > 1 {
            return ScopeOutcome::ambiguous("global", &global);
        }
        ScopeOutcome::unresolved()
    }
}

const CONFIG_PATTERNS: [&str; 4] = [
    r"(?:process\.env|import\.meta\.env)\.([A-Z][A-Z0-9_]*)",
    r#"(?:os\.getenv|os\.environ\.get)\(\s*["']([A-Z][A-Z0-9_]*)["']"#,
    r#"env::var\(\s*["']([A-Z][A-Z0-9_]*)["']"#,
    r#"\b(?:option_env|env)!\(\s*"([A-Z][A-Z0-9_]*)""#,
];

fn config_patterns() -> &'static [Regex] {
    static RES: OnceLock<Vec<Regex>> = OnceLock::new();
    RES.get_or_init(|| {
        CONFIG_PATTERNS
            .iter()
            .map(|pattern| Regex::new(pattern).unwrap())
            .collect()
    })
}

fn parse_config(
    generation: &mut FiGeneration,
    file: &FiFile<'_>,
    summary: &mut FrameworkIntelligenceSummary,
) {
    let patterns = config_patterns();
    for (i, line) in file.text.lines().enumerate() {
        let line_no = (i + 1) as i64;
        for pattern in patterns {
            for cap in pattern.captures_iter(line) {
                let key = cap.get(1).unwrap().as_str().to_string();
                let node_id = ensure_domain(
                    generation,
                    "ConfigKey",
                    &key,
                    file,
                    line_no,
                    EnsureDomainOpts {
                        contract_kind: None,
                        contract_role: None,
                        entry_point: false,
                    },
                );
                add_edge(
                    generation,
                    "READS",
                    &format!("file:{}", file.path),
                    &node_id,
                    file,
                    line_no,
                );
                summary.config += 1;
            }
        }
    }
}

fn orm_prisma_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bprisma\.([A-Za-z_]\w*)\.([A-Za-z_]\w*)\s*\(").unwrap())
}

fn orm_from_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\bFROM\s+([A-Za-z_][\w.]*)").unwrap())
}

fn orm_write_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+([A-Za-z_][\w.]*)").unwrap()
    })
}

fn parse_orm(
    generation: &mut FiGeneration,
    file: &FiFile<'_>,
    summary: &mut FrameworkIntelligenceSummary,
) {
    if matches!(
        crate::providers::sql::profile_for_path(&file.path),
        Some("terraform" | "dockerfile")
    ) {
        return;
    }
    let prisma_re = orm_prisma_re();
    let from_re = orm_from_re();
    let write_re = orm_write_re();
    let read_methods: BTreeSet<&str> = [
        "find",
        "findFirst",
        "findMany",
        "findUnique",
        "count",
        "aggregate",
    ]
    .into_iter()
    .collect();
    let write_methods: BTreeSet<&str> = [
        "create",
        "createMany",
        "update",
        "updateMany",
        "delete",
        "deleteMany",
        "upsert",
    ]
    .into_iter()
    .collect();

    for (i, line) in file.text.lines().enumerate() {
        let line_no = (i + 1) as i64;
        for cap in prisma_re.captures_iter(line) {
            let model = cap.get(1).unwrap().as_str();
            let method = cap.get(2).unwrap().as_str();
            if !read_methods.contains(method) && !write_methods.contains(method) {
                continue;
            }
            let node_id = ensure_domain(
                generation,
                "DatabaseModel",
                model,
                file,
                line_no,
                EnsureDomainOpts {
                    contract_kind: None,
                    contract_role: None,
                    entry_point: false,
                },
            );
            let kind = if read_methods.contains(method) {
                "READS"
            } else {
                "WRITES"
            };
            add_edge(
                generation,
                kind,
                &format!("file:{}", file.path),
                &node_id,
                file,
                line_no,
            );
            summary.orm += 1;
        }
        for cap in from_re.captures_iter(line) {
            let table = cap.get(1).unwrap().as_str();
            let node_id = ensure_domain(
                generation,
                "DatabaseTable",
                table,
                file,
                line_no,
                EnsureDomainOpts {
                    contract_kind: None,
                    contract_role: None,
                    entry_point: false,
                },
            );
            add_edge(
                generation,
                "READS",
                &format!("file:{}", file.path),
                &node_id,
                file,
                line_no,
            );
            summary.orm += 1;
        }
        for cap in write_re.captures_iter(line) {
            let table = cap.get(1).unwrap().as_str();
            let node_id = ensure_domain(
                generation,
                "DatabaseTable",
                table,
                file,
                line_no,
                EnsureDomainOpts {
                    contract_kind: None,
                    contract_role: None,
                    entry_point: false,
                },
            );
            add_edge(
                generation,
                "WRITES",
                &format!("file:{}", file.path),
                &node_id,
                file,
                line_no,
            );
            summary.orm += 1;
        }
    }
}

fn di_inject_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"@Inject\(\s*["']([^"']+)["']\s*\)"#).unwrap())
}

fn di_depends_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bDepends\(\s*([A-Za-z_]\w*)\s*\)").unwrap())
}

fn parse_di(
    generation: &mut FiGeneration,
    scope: &ScopeIndex,
    file: &FiFile<'_>,
    summary: &mut FrameworkIntelligenceSummary,
    frontiers: &mut Vec<Frontier>,
) {
    let inject_re = di_inject_re();
    let depends_re = di_depends_re();

    for (i, line) in file.text.lines().enumerate() {
        let line_no = (i + 1) as i64;
        for cap in inject_re.captures_iter(line) {
            let token = cap.get(1).unwrap().as_str();
            let node_id = ensure_domain(
                generation,
                "DependencyToken",
                token,
                file,
                line_no,
                EnsureDomainOpts {
                    contract_kind: None,
                    contract_role: None,
                    entry_point: false,
                },
            );
            add_edge(
                generation,
                "USES",
                &format!("file:{}", file.path),
                &node_id,
                file,
                line_no,
            );
            summary.di += 1;
        }
        for cap in depends_re.captures_iter(line) {
            let target_name = cap.get(1).unwrap().as_str();
            let outcome = scope.resolve(&file.path, target_name);
            match outcome.symbol.as_deref() {
                Some(symbol_id) => {
                    add_edge(
                        generation,
                        "USES",
                        &format!("file:{}", file.path),
                        symbol_id,
                        file,
                        line_no,
                    );
                    summary.di += 1;
                }
                None => frontiers.push(frontier(
                    file,
                    line_no,
                    "USES",
                    target_name,
                    &outcome,
                    "dependency_binding_unresolved",
                )),
            }
        }
    }
}

fn rpc_tool_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r#"\b(?:server|mcp|router)\.(?:tool|registerTool|register_tool)\(\s*"#,
            r#"["']([^"']+)["']\s*,\s*([A-Za-z_$][\w$]*)"#,
        ))
        .unwrap()
    })
}

fn rpc_call_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"\b(?:callTool|call_tool|invokeTool)\(\s*["']([^"']+)["']"#).unwrap()
    })
}

fn parse_rpc(
    generation: &mut FiGeneration,
    scope: &ScopeIndex,
    file: &FiFile<'_>,
    summary: &mut FrameworkIntelligenceSummary,
    frontiers: &mut Vec<Frontier>,
) {
    let tool_re = rpc_tool_re();
    let call_re = rpc_call_re();

    for (i, line) in file.text.lines().enumerate() {
        let line_no = (i + 1) as i64;
        for cap in tool_re.captures_iter(line) {
            let tool_name = cap.get(1).unwrap().as_str();
            let handler_name = cap.get(2).unwrap().as_str();
            let contract_id = ensure_domain(
                generation,
                "ToolContract",
                tool_name,
                file,
                line_no,
                EnsureDomainOpts {
                    contract_kind: Some("tool"),
                    contract_role: Some("provider"),
                    entry_point: false,
                },
            );
            let outcome = scope.resolve(&file.path, handler_name);
            match outcome.symbol.as_deref() {
                Some(handler_id) => {
                    add_edge(
                        generation,
                        "HANDLES",
                        &contract_id,
                        handler_id,
                        file,
                        line_no,
                    );
                }
                None => frontiers.push(frontier(
                    file,
                    line_no,
                    "HANDLES",
                    handler_name,
                    &outcome,
                    "tool_handler_unresolved",
                )),
            }
            summary.rpc += 1;
        }
        for cap in call_re.captures_iter(line) {
            let tool_name = cap.get(1).unwrap().as_str();
            let contract_id = ensure_domain(
                generation,
                "ToolContract",
                tool_name,
                file,
                line_no,
                EnsureDomainOpts {
                    contract_kind: Some("tool"),
                    contract_role: Some("consumer"),
                    entry_point: false,
                },
            );
            add_edge(
                generation,
                "USES",
                &format!("file:{}", file.path),
                &contract_id,
                file,
                line_no,
            );
            summary.rpc += 1;
        }
    }
}

fn ui_route_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r#"<Route\b[^>]*\bpath=["']([^"']+)["'][^>]*"#,
            r#"\belement=\{<([A-Za-z_$][\w$]*)"#,
        ))
        .unwrap()
    })
}

fn ui_navigate_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\bnavigate\(\s*["']([^"']+)["']"#).unwrap())
}

fn parse_ui(
    generation: &mut FiGeneration,
    scope: &ScopeIndex,
    file: &FiFile<'_>,
    summary: &mut FrameworkIntelligenceSummary,
    frontiers: &mut Vec<Frontier>,
) {
    let route_re = ui_route_re();
    let navigate_re = ui_navigate_re();

    let text = file.text;
    let line_of = |offset: usize| -> i64 { (text[..offset].matches('\n').count() + 1) as i64 };

    for cap in route_re.captures_iter(text) {
        let m = cap.get(0).unwrap();
        let route_path = cap.get(1).unwrap().as_str();
        let screen_name = cap.get(2).unwrap().as_str();
        let line = line_of(m.start());
        let route_id = ensure_domain(
            generation,
            "UiRoute",
            route_path,
            file,
            line,
            EnsureDomainOpts {
                contract_kind: Some("ui_route"),
                contract_role: Some("provider"),
                entry_point: true,
            },
        );
        let outcome = scope.resolve(&file.path, screen_name);
        match outcome.symbol.as_deref() {
            Some(screen_id) => {
                if let Some(node) = generation.node_mut(screen_id) {
                    if !node.labels.iter().any(|l| l == "Screen") {
                        node.labels.push("Screen".to_string());
                    }
                    node.entry_point = Some(true);
                }
                add_edge(generation, "ROUTES_TO", &route_id, screen_id, file, line);
            }
            None => frontiers.push(frontier(
                file,
                line,
                "ROUTES_TO",
                screen_name,
                &outcome,
                "ui_screen_unresolved",
            )),
        }
        summary.ui += 1;
    }
    for cap in navigate_re.captures_iter(text) {
        let m = cap.get(0).unwrap();
        let route_path = cap.get(1).unwrap().as_str();
        let line = line_of(m.start());
        let route_id = ensure_domain(
            generation,
            "UiRoute",
            route_path,
            file,
            line,
            EnsureDomainOpts {
                contract_kind: Some("ui_route"),
                contract_role: Some("consumer"),
                entry_point: false,
            },
        );
        add_edge(
            generation,
            "USES",
            &format!("file:{}", file.path),
            &route_id,
            file,
            line,
        );
        summary.ui += 1;
    }
}

// Cross-file framework links: Tauri commands, Next.js routes and React components.
//
// The three rules below have no shipped legacy implementation. The old Blueprint named them in
// its target architecture (Cortex `plans/cortex/02-cortex-target-product-and-architecture.md`
// section 8: "React/Next.js ... components, routes", "Tauri/Axum/Actix ... command/route -> Rust
// handler; front-end invoke edges") and its own audit recorded them as absent
// (`2026-07-15-blueprint-rightcontext-spec-vs-shipped.md` rows B3 and B3.5: "No Tauri
// command<->invoke() pairing"). They are new, built to that table, and follow the legacy
// discipline: gated on proof that the framework is present, exact only where the source proves
// the binding, and a frontier (never a guessed edge) where a name does not bind to one symbol.

/// Byte offset -> 1-based line, for the scans that match across lines.
struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    fn new(text: &str) -> Self {
        let mut starts = vec![0];
        for (offset, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                starts.push(offset + 1);
            }
        }
        Self { starts }
    }

    fn line(&self, offset: usize) -> i64 {
        self.starts.partition_point(|start| *start <= offset) as i64
    }
}

fn file_ext(path: &str) -> String {
    path.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_js_family(ext: &str) -> bool {
    matches!(
        ext,
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts"
    )
}

fn add_label(generation: &mut FiGeneration, id: &str, label: &str) {
    if let Some(node) = generation.node_mut(id) {
        if !node.labels.iter().any(|existing| existing == label) {
            node.labels.push(label.to_string());
        }
    }
}

fn tauri_command_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"#\[(?:tauri::)?command(?:\([^\]]*\))?\]",
            r"(?:\s*(?:#\[[^\]]*\]|//[^\n]*))*\s*",
            r"(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+([A-Za-z_]\w*)",
        ))
        .unwrap()
    })
}

fn tauri_invoke_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r#"\binvoke\s*(?:<[^>()]*>)?\s*\(\s*"#,
            r#"["'`]([A-Za-z_][A-Za-z0-9_]*)["'`]"#,
        ))
        .unwrap()
    })
}

/// Tauri IPC: a Rust `#[tauri::command]` function is a `TauriCommand` contract (provider) that
/// HANDLES to the function; a front-end `invoke("name")` is the same contract (consumer) that
/// the calling file USES. Both sides share one domain node, so a path exists from the call site
/// to the Rust handler. The Rust side needs `tauri` in the file, the front-end side an
/// `@tauri-apps/` import or `__TAURI` global, so an unrelated `invoke(` is never read.
fn parse_tauri(
    generation: &mut FiGeneration,
    scope: &ScopeIndex,
    file: &FiFile<'_>,
    summary: &mut FrameworkIntelligenceSummary,
    frontiers: &mut Vec<Frontier>,
) {
    let text = file.text;
    let ext = file_ext(&file.path);
    if ext == "rs" {
        if !text.contains("tauri") {
            return;
        }
        let lines = LineIndex::new(text);
        for cap in tauri_command_re().captures_iter(text) {
            let (Some(whole), Some(name)) = (cap.get(0), cap.get(1)) else {
                continue;
            };
            let name = name.as_str();
            let line = lines.line(whole.start());
            let contract_id = ensure_domain(
                generation,
                "TauriCommand",
                name,
                file,
                line,
                EnsureDomainOpts {
                    contract_kind: Some("tauri_command"),
                    contract_role: Some("provider"),
                    entry_point: true,
                },
            );
            let outcome = scope.resolve(&file.path, name);
            match outcome.symbol.as_deref() {
                Some(handler_id) if outcome.tier == "same_file" => {
                    add_edge_tiered(
                        generation,
                        "HANDLES",
                        &contract_id,
                        handler_id,
                        file,
                        line,
                        ConfidenceTier::SameFileLexical,
                    );
                }
                _ => frontiers.push(frontier(
                    file,
                    line,
                    "HANDLES",
                    name,
                    &outcome,
                    "tauri_command_handler_unresolved",
                )),
            }
            summary.tauri += 1;
        }
    } else if is_js_family(&ext) || ext == "vue" || ext == "svelte" {
        if !(text.contains("@tauri-apps/") || text.contains("__TAURI")) {
            return;
        }
        let lines = LineIndex::new(text);
        for cap in tauri_invoke_re().captures_iter(text) {
            let (Some(whole), Some(name)) = (cap.get(0), cap.get(1)) else {
                continue;
            };
            let line = lines.line(whole.start());
            let contract_id = ensure_domain(
                generation,
                "TauriCommand",
                name.as_str(),
                file,
                line,
                EnsureDomainOpts {
                    contract_kind: Some("tauri_command"),
                    contract_role: Some("consumer"),
                    entry_point: false,
                },
            );
            add_edge_tiered(
                generation,
                "USES",
                &format!("file:{}", file.path),
                &contract_id,
                file,
                line,
                ConfidenceTier::CrossFileHeuristic,
            );
            summary.tauri += 1;
        }
    }
}

/// A route Next.js derives from where a file sits under `app/` or `pages/`.
struct NextRoute {
    /// The URL path as the file tree spells it: `/blog/[slug]`, `/docs/[...slug]`.
    path: String,
    /// An API handler (`route.ts`, `pages/api/**`) rather than a page.
    api: bool,
    /// App router (`app/`) rather than pages router (`pages/`).
    app_router: bool,
}

/// True when a `package.json` lists `next` as a dependency.
fn declares_next(manifest: &str) -> bool {
    if !manifest.contains("\"next\"") {
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(manifest) else {
        return false;
    };
    ["dependencies", "devDependencies", "peerDependencies"]
        .iter()
        .any(|key| value[*key].get("next").is_some())
}

/// Directories (`""` is the root) of the `package.json` files that declare `next`: file-system
/// routing is read only under those.
fn next_project_roots(files: &[FiFile<'_>]) -> Vec<String> {
    let mut roots = Vec::new();
    for file in files {
        let path = normalize_path(&file.path);
        if path != "package.json" && !path.ends_with("/package.json") {
            continue;
        }
        if declares_next(file.text) {
            let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
            roots.push(dir.to_string());
        }
    }
    roots
}

/// App router: `page.*` is a page and `route.{ts,js}` an API handler. Route groups `(group)` do
/// not appear in the URL; parallel slots (`@slot`), private folders (`_folder`) and intercepting
/// segments (`(.)x`) are not routes of their own.
fn next_app_route(rest: &str) -> Option<NextRoute> {
    let (dirs, file) = rest.rsplit_once('/').unwrap_or(("", rest));
    let (stem, ext) = file.rsplit_once('.')?;
    let api = match (stem, ext) {
        ("page", "tsx" | "ts" | "jsx" | "js" | "mdx") => false,
        ("route", "ts" | "js") => true,
        _ => return None,
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in dirs.split('/').filter(|segment| !segment.is_empty()) {
        if segment.starts_with('@') || segment.starts_with('_') || segment.starts_with("(.") {
            return None;
        }
        if segment.starts_with('(') && segment.ends_with(')') {
            continue;
        }
        segments.push(segment);
    }
    Some(NextRoute {
        path: format!("/{}", segments.join("/")),
        api,
        app_router: true,
    })
}

/// Pages router: every `pages/**` module is a page, `index` is its directory, `pages/api/**` is
/// an API handler, and `_app`, `_document`, `_error` and test files are not routes.
fn next_pages_route(rest: &str) -> Option<NextRoute> {
    let (without_ext, ext) = rest.rsplit_once('.')?;
    if !matches!(ext, "tsx" | "ts" | "jsx" | "js") || without_ext.ends_with(".d") {
        return None;
    }
    let mut segments: Vec<&str> = without_ext.split('/').collect();
    let stem = segments.pop().unwrap_or("");
    let special = matches!(stem, "_app" | "_document" | "_error" | "_middleware");
    if special || stem.ends_with(".test") || stem.ends_with(".spec") {
        return None;
    }
    if stem != "index" {
        segments.push(stem);
    }
    let api = segments.first() == Some(&"api");
    Some(NextRoute {
        path: format!("/{}", segments.join("/")),
        api,
        app_router: false,
    })
}

/// The Next.js route of a repository path, under the nearest project root that declares `next`.
fn next_route_for(path: &str, roots: &[String]) -> Option<NextRoute> {
    let root = roots
        .iter()
        .filter(|root| {
            root.is_empty()
                || path
                    .strip_prefix(root.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|root| root.len())?;
    let relative = if root.is_empty() {
        path
    } else {
        &path[root.len() + 1..]
    };
    let relative = relative.strip_prefix("src/").unwrap_or(relative);
    if let Some(rest) = relative.strip_prefix("app/") {
        return next_app_route(rest);
    }
    relative.strip_prefix("pages/").and_then(next_pages_route)
}

fn next_method_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"export\s+(?:async\s+function|function|const|let|var)\s+",
            r"(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)\b",
        ))
        .unwrap()
    })
}

/// The name a module default-exports (`export default function Page`, `export default Page;`)
/// and the byte offset of that statement.
fn default_export_name(text: &str) -> Option<(&str, usize)> {
    static NAMED: OnceLock<Regex> = OnceLock::new();
    static BARE: OnceLock<Regex> = OnceLock::new();
    let named = NAMED.get_or_init(|| {
        Regex::new(concat!(
            r"export\s+default\s+(?:async\s+)?(?:function\s*\*?\s*|class\s+)",
            r"([A-Za-z_$][\w$]*)",
        ))
        .unwrap()
    });
    if let Some(cap) = named.captures(text) {
        if let (Some(whole), Some(name)) = (cap.get(0), cap.get(1)) {
            return Some((name.as_str(), whole.start()));
        }
    }
    let bare = BARE.get_or_init(|| {
        Regex::new(r"(?m)^\s*export\s+default\s+([A-Za-z_$][\w$]*)\s*;?\s*$").unwrap()
    });
    for cap in bare.captures_iter(text) {
        if let (Some(whole), Some(name)) = (cap.get(0), cap.get(1)) {
            if !matches!(name.as_str(), "function" | "class" | "async") {
                return Some((name.as_str(), whole.start()));
            }
        }
    }
    None
}

/// ROUTES_TO from a route contract to its handler: the same-file symbol the module exports
/// under that name, else the file itself (a file-system route is exact by path convention, so
/// the file is always a correct target). A page component is also marked a `Screen`.
fn bind_route_handler(
    generation: &mut FiGeneration,
    scope: &ScopeIndex,
    file: &FiFile<'_>,
    route_id: &str,
    handler: Option<&str>,
    screen: bool,
    line: i64,
) {
    let symbol = handler
        .map(|name| scope.resolve(&file.path, name))
        .filter(|outcome| outcome.tier == "same_file")
        .and_then(|outcome| outcome.symbol);
    match symbol {
        Some(symbol_id) => {
            if screen {
                add_label(generation, &symbol_id, "Screen");
                if let Some(node) = generation.node_mut(&symbol_id) {
                    node.entry_point = Some(true);
                }
            }
            add_edge(generation, "ROUTES_TO", route_id, &symbol_id, file, line);
        }
        None => {
            let file_id = format!("file:{}", file.path);
            add_edge(generation, "ROUTES_TO", route_id, &file_id, file, line);
        }
    }
}

/// Next.js file-system routes. A page is a `UiRoute` (the kind react-router `<Route>` already
/// uses) and an API handler an `HttpRoute` named `METHOD /path` (`ANY` for a pages-router
/// handler, which serves every method); each ROUTES_TO its handler. Old source for the
/// `export default` handler and the `METHOD /path` naming: `frameworks/http/index.mjs`
/// (`next-express`); the file-system rules are new.
fn parse_next_routes(
    generation: &mut FiGeneration,
    scope: &ScopeIndex,
    file: &FiFile<'_>,
    roots: &[String],
    summary: &mut FrameworkIntelligenceSummary,
) {
    let Some(route) = next_route_for(&file.path, roots) else {
        return;
    };
    let text = file.text;
    let lines = LineIndex::new(text);
    let label = if route.app_router {
        "NextAppRoute"
    } else {
        "NextPagesRoute"
    };
    if route.api && route.app_router {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for cap in next_method_re().captures_iter(text) {
            let (Some(whole), Some(method)) = (cap.get(0), cap.get(1)) else {
                continue;
            };
            let method = method.as_str();
            if !seen.insert(method) {
                continue;
            }
            let line = lines.line(whole.start());
            let route_id = ensure_domain(
                generation,
                "HttpRoute",
                &format!("{method} {}", route.path),
                file,
                line,
                EnsureDomainOpts {
                    contract_kind: Some("http_route"),
                    contract_role: Some("provider"),
                    entry_point: true,
                },
            );
            add_label(generation, &route_id, label);
            bind_route_handler(
                generation,
                scope,
                file,
                &route_id,
                Some(method),
                false,
                line,
            );
            summary.routes += 1;
        }
        return;
    }
    let exported = default_export_name(text);
    let line = lines.line(exported.map_or(0, |(_, offset)| offset));
    let (kind, address, contract_kind) = if route.api {
        ("HttpRoute", format!("ANY {}", route.path), "http_route")
    } else {
        ("UiRoute", route.path.clone(), "ui_route")
    };
    let route_id = ensure_domain(
        generation,
        kind,
        &address,
        file,
        line,
        EnsureDomainOpts {
            contract_kind: Some(contract_kind),
            contract_role: Some("provider"),
            entry_point: true,
        },
    );
    add_label(generation, &route_id, label);
    let handler = exported.map(|(name, _)| name);
    bind_route_handler(
        generation, scope, file, &route_id, handler, !route.api, line,
    );
    summary.routes += 1;
}

fn jsx_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:^|[^\w$.)\]])<([A-Z][A-Za-z0-9_$]*)").unwrap())
}

/// React component use across files: `<Name` in a JSX file REFERENCES the component symbol the
/// file imports under that name (the `import` tier of the scope resolver, exact because it goes
/// through the file's own resolved IMPORTS edge). A name that is defined in the same file, found
/// in no imported file, or only globally is not linked: the first is not a cross-file use and
/// the others would be guesses (a library component shares its name with repository symbols).
/// Two imported files defining the name stop at a frontier.
fn parse_react(
    generation: &mut FiGeneration,
    scope: &ScopeIndex,
    file: &FiFile<'_>,
    summary: &mut FrameworkIntelligenceSummary,
    frontiers: &mut Vec<Frontier>,
) {
    let ext = file_ext(&file.path);
    if !matches!(ext.as_str(), "jsx" | "tsx" | "js" | "mjs" | "cjs") {
        return;
    }
    let text = file.text;
    if ext != "jsx" && ext != "tsx" && !text.contains("react") {
        return;
    }
    let lines = LineIndex::new(text);
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for cap in jsx_tag_re().captures_iter(text) {
        let Some(name) = cap.get(1) else {
            continue;
        };
        let opens_tag = matches!(
            text.as_bytes().get(name.end()),
            Some(b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>' | b'.')
        );
        if !opens_tag || !seen.insert(name.as_str()) {
            continue;
        }
        let line = lines.line(name.start());
        let outcome = scope.resolve(&file.path, name.as_str());
        if outcome.tier != "import" {
            continue;
        }
        match outcome.symbol.as_deref() {
            Some(component_id) => {
                add_edge(
                    generation,
                    "REFERENCES",
                    &format!("file:{}", file.path),
                    component_id,
                    file,
                    line,
                );
                summary.react += 1;
            }
            None => frontiers.push(frontier(
                file,
                line,
                "REFERENCES",
                name.as_str(),
                &outcome,
                "react_component_ambiguous",
            )),
        }
    }
}

fn file_name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn directory_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

fn plain_domain() -> EnsureDomainOpts<'static> {
    EnsureDomainOpts {
        contract_kind: None,
        contract_role: None,
        entry_point: false,
    }
}

fn package_pin_domain(role: &'static str) -> EnsureDomainOpts<'static> {
    EnsureDomainOpts {
        contract_kind: Some("package_pin"),
        contract_role: Some(role),
        entry_point: false,
    }
}

/// A notice or legal-manifest file that a lock file change must be followed by: `NOTICE`,
/// `THIRD_PARTY_NOTICES*` and a `legal-manifest.json` or any `.json` inside a `legal` folder.
/// Vendored third-party trees are not the repository's own notices.
fn is_notice_file(path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    if lowered.split('/').any(|part| {
        matches!(
            part,
            "third-party" | "third_party" | "node_modules" | "vendor" | "target"
        )
    }) {
        return false;
    }
    let name = file_name_of(&lowered);
    let stem = name.split('.').next().unwrap_or("");
    if matches!(
        stem,
        "notice" | "notices" | "third_party_notices" | "third-party-notices" | "thirdpartynotices"
    ) {
        return true;
    }
    name == "legal-manifest.json"
        || (name.ends_with(".json") && directory_of(&lowered).rsplit('/').next() == Some("legal"))
}

/// The crate directory of a `src/lib.rs` or `src/main.rs` (empty for a crate at the root).
fn crate_directory_of_root_file(path: &str) -> Option<&str> {
    for suffix in ["src/lib.rs", "src/main.rs"] {
        if path == suffix {
            return Some("");
        }
        if let Some(directory) = path.strip_suffix(&format!("/{suffix}")) {
            return Some(directory);
        }
    }
    None
}

fn rustc_env_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"cargo::?rustc-env=([A-Za-z_][A-Za-z0-9_]*)=").unwrap())
}

fn cargo_env_entry_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z_][A-Za-z0-9_]*)\s*=").unwrap())
}

fn inline_version_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\bversion\s*=\s*""#).unwrap())
}

fn inline_local_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(?:path|git)\s*=").unwrap())
}

fn inline_package_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\bpackage\s*=\s*"([^"]+)""#).unwrap())
}

fn unquote(value: &str) -> Option<String> {
    value
        .trim()
        .strip_prefix('"')
        .and_then(|rest| rest.split('"').next())
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

enum SectionKind {
    Package,
    Dependencies,
    DependencyTable(String),
    Other,
}

fn classify_section(section: &str) -> SectionKind {
    if section == "package" {
        return SectionKind::Package;
    }
    for marker in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if section == marker || section.ends_with(&format!(".{marker}")) {
            return SectionKind::Dependencies;
        }
        let infix = format!("{marker}.");
        let named = match section.strip_prefix(infix.as_str()) {
            Some(rest) => Some(rest),
            None => section
                .find(&format!(".{infix}"))
                .map(|at| &section[at + 1 + infix.len()..]),
        };
        if let Some(name) = named {
            return SectionKind::DependencyTable(name.trim_matches('"').to_owned());
        }
    }
    SectionKind::Other
}

struct PendingTable {
    name: String,
    line: i64,
    versioned: bool,
    local: bool,
    package: Option<String>,
}

#[derive(Default)]
struct CargoFacts {
    package: Option<(String, i64)>,
    pins: Vec<(String, i64)>,
}

fn flush_table(table: &mut Option<PendingTable>, facts: &mut CargoFacts) {
    if let Some(done) = table.take() {
        if done.versioned && !done.local {
            facts
                .pins
                .push((done.package.unwrap_or(done.name), done.line));
        }
    }
}

/// The package name and every registry pin (a dependency with a version and no `path` or `git`)
/// of a `Cargo.toml`, each with its line. A renamed dependency counts under its real package.
fn scan_cargo_toml(text: &str) -> CargoFacts {
    let mut facts = CargoFacts::default();
    let mut kind = SectionKind::Other;
    let mut table: Option<PendingTable> = None;
    for (index, raw) in text.lines().enumerate() {
        let line_no = (index + 1) as i64;
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            flush_table(&mut table, &mut facts);
            let section = header.trim_matches(|c: char| c == '[' || c == ']').trim();
            kind = classify_section(section);
            if let SectionKind::DependencyTable(name) = &kind {
                table = Some(PendingTable {
                    name: name.clone(),
                    line: line_no,
                    versioned: false,
                    local: false,
                    package: None,
                });
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        let value = value.trim();
        match &kind {
            SectionKind::Package => {
                if key == "name" {
                    facts.package = unquote(value).map(|name| (name, line_no));
                }
            }
            SectionKind::Dependencies => {
                if value.starts_with('"') {
                    facts.pins.push((key.to_owned(), line_no));
                } else if value.starts_with('{')
                    && inline_version_re().is_match(value)
                    && !inline_local_re().is_match(value)
                {
                    let name = inline_package_re()
                        .captures(value)
                        .map(|found| found[1].to_owned())
                        .unwrap_or_else(|| key.to_owned());
                    facts.pins.push((name, line_no));
                }
            }
            SectionKind::DependencyTable(_) => {
                if let Some(pending) = table.as_mut() {
                    match key {
                        "version" => pending.versioned = true,
                        "path" | "git" => pending.local = true,
                        "package" => pending.package = unquote(value),
                        _ => {}
                    }
                }
            }
            SectionKind::Other => {}
        }
    }
    flush_table(&mut table, &mut facts);
    facts
}

type PackageJsonScan = (Option<(String, i64)>, Vec<(String, i64)>);

/// The package name and every registry pin (a version, range or tag, not a `file:`, `link:`,
/// `workspace:` or URL specifier) of a `package.json`, each with its line.
fn scan_package_json(text: &str) -> PackageJsonScan {
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(text) else {
        return (None, Vec::new());
    };
    let line_of = |needle: &str| -> i64 {
        text.lines()
            .position(|line| line.contains(needle))
            .map_or(1, |index| (index + 1) as i64)
    };
    let package = manifest
        .get("name")
        .and_then(serde_json::Value::as_str)
        .filter(|name| !name.is_empty())
        .map(|name| (name.to_owned(), line_of(&format!("\"{name}\""))));
    let mut pins = Vec::new();
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        let Some(table) = manifest.get(section).and_then(serde_json::Value::as_object) else {
            continue;
        };
        for (name, spec) in table {
            let Some(spec) = spec.as_str() else {
                continue;
            };
            let pinned = spec.starts_with(|c: char| {
                c.is_ascii_digit() || matches!(c, '=' | '^' | '~' | '>' | '<' | '*')
            });
            if pinned {
                pins.push((name.clone(), line_of(&format!("\"{name}\""))));
            }
        }
    }
    (package, pins)
}

/// The sources a key's value comes from: a `build.rs` `cargo:rustc-env=KEY=` line or a `KEY`
/// of a `.cargo/config.toml` `[env]` table. The key node reads the source file, so `impact` on
/// the source lists the files that read the key with `env!`, `option_env!` or `env::var`.
fn parse_env_sources(generation: &mut FiGeneration, file: &FiFile<'_>) -> u64 {
    let name = file_name_of(&file.path);
    let cargo_config =
        file.path.ends_with(".cargo/config.toml") || file.path.ends_with(".cargo/config");
    if name != "build.rs" && !cargo_config {
        return 0;
    }
    let mut count = 0;
    let mut in_env = false;
    for (index, line) in file.text.lines().enumerate() {
        let line_no = (index + 1) as i64;
        let mut keys: Vec<String> = Vec::new();
        if name == "build.rs" {
            keys.extend(
                rustc_env_re()
                    .captures_iter(line)
                    .map(|found| found[1].to_owned()),
            );
        } else {
            let trimmed = line.trim();
            if let Some(header) = trimmed.strip_prefix('[') {
                let header = header.trim_end_matches(']').trim();
                in_env = header == "env";
                if let Some(key) = header.strip_prefix("env.") {
                    keys.push(key.trim().trim_matches('"').to_owned());
                }
            } else if in_env {
                if let Some(found) = cargo_env_entry_re().captures(trimmed) {
                    keys.push(found[1].to_owned());
                }
            }
        }
        for key in keys {
            let id = ensure_domain(generation, "ConfigKey", &key, file, line_no, plain_domain());
            add_edge(
                generation,
                "READS",
                &id,
                &format!("file:{}", file.path),
                file,
                line_no,
            );
            count += 1;
        }
    }
    count
}

/// Edges the import graph cannot see (pulse#785, pulse#786), all from one file's own text or path
/// so a refresh of that file re-derives exactly what a full build does:
/// - a `Cargo.lock` is read by the repository's notice and legal-manifest files: `impact
///   Cargo.lock` lists them;
/// - a registry pin in a `Cargo.toml` or `package.json` uses the `PackagePin` contract
///   `cargo:<name>` or `npm:<name>`, and the package's own manifest and crate root files are
///   configured by that contract, so a RightKit source file reaches every consumer pin through
///   `impact`, and the federated bridge joins the two repositories on the exact name.
fn parse_supply_chain(generation: &mut FiGeneration, file: &FiFile<'_>) -> u64 {
    let name = file_name_of(&file.path);
    let node = format!("file:{}", file.path);
    let mut count = parse_env_sources(generation, file);
    if name == "Cargo.lock" {
        let notices = ensure_domain(
            generation,
            "LegalNotices",
            "repository",
            file,
            1,
            plain_domain(),
        );
        add_edge(generation, "READS", &notices, &node, file, 1);
        count += 1;
    }
    if is_notice_file(&file.path) {
        let notices = ensure_domain(
            generation,
            "LegalNotices",
            "repository",
            file,
            1,
            plain_domain(),
        );
        add_edge(generation, "USES", &node, &notices, file, 1);
        count += 1;
    }
    if let Some(directory) = crate_directory_of_root_file(&file.path) {
        let address = if directory.is_empty() { "." } else { directory };
        let root = ensure_domain(generation, "CrateRoot", address, file, 1, plain_domain());
        add_edge(generation, "CONFIGURES", &root, &node, file, 1);
        count += 1;
    }
    if name == "Cargo.toml" {
        let facts = scan_cargo_toml(file.text);
        if let Some((package, line)) = &facts.package {
            let pin = ensure_domain(
                generation,
                "PackagePin",
                &format!("cargo:{package}"),
                file,
                *line,
                package_pin_domain("provider"),
            );
            add_edge(generation, "CONFIGURES", &pin, &node, file, *line);
            let directory = directory_of(&file.path);
            let address = if directory.is_empty() { "." } else { directory };
            let root = ensure_domain(
                generation,
                "CrateRoot",
                address,
                file,
                *line,
                plain_domain(),
            );
            add_edge(generation, "CONFIGURES", &pin, &root, file, *line);
            count += 1;
        }
        for (package, line) in &facts.pins {
            let pin = ensure_domain(
                generation,
                "PackagePin",
                &format!("cargo:{package}"),
                file,
                *line,
                package_pin_domain("consumer"),
            );
            add_edge(generation, "USES", &node, &pin, file, *line);
            count += 1;
        }
    }
    if name == "package.json" {
        let (package, pins) = scan_package_json(file.text);
        if let Some((package, line)) = package {
            let pin = ensure_domain(
                generation,
                "PackagePin",
                &format!("npm:{package}"),
                file,
                line,
                package_pin_domain("provider"),
            );
            add_edge(generation, "CONFIGURES", &pin, &node, file, line);
            count += 1;
        }
        for (package, line) in pins {
            let pin = ensure_domain(
                generation,
                "PackagePin",
                &format!("npm:{package}"),
                file,
                line,
                package_pin_domain("consumer"),
            );
            add_edge(generation, "USES", &node, &pin, file, line);
            count += 1;
        }
    }
    count
}

/// `parse_supply_chain` over every scanned file, including those the text scan keeps no text for
/// (a `Cargo.lock`, a `NOTICE`), which are read by path alone.
fn augment_inputs_and_pins(
    generation: &mut FiGeneration,
    files: &[crate::graph::FileRecord],
) -> u64 {
    let mut count = 0;
    for record in files {
        let file = FiFile {
            path: normalize_path(&record.path),
            content_hash: Some(record.content_hash.clone()),
            text: record.text.as_deref().unwrap_or(""),
        };
        count += parse_supply_chain(generation, &file);
    }
    count
}

/// Faithful port of `augmentFrameworkIntelligence`, plus the cross-file scope resolution
/// (`FiGeneration::imported_paths`) and the Tauri, Next.js and React links above.
pub fn augment_framework_intelligence(
    generation: &mut FiGeneration,
    files: &[FiFile<'_>],
) -> FrameworkIntelligenceSummary {
    let mut summary = FrameworkIntelligenceSummary {
        provider: FRAMEWORK_INTELLIGENCE_PROVIDER_ID.to_string(),
        ..Default::default()
    };
    let mut frontiers = Vec::new();
    let scope = ScopeIndex::new(generation);
    let next_roots = next_project_roots(files);
    for file in files {
        let normalized = FiFile {
            path: normalize_path(&file.path),
            content_hash: file.content_hash.clone(),
            text: file.text,
        };
        parse_config(generation, &normalized, &mut summary);
        parse_orm(generation, &normalized, &mut summary);
        parse_di(
            generation,
            &scope,
            &normalized,
            &mut summary,
            &mut frontiers,
        );
        parse_rpc(
            generation,
            &scope,
            &normalized,
            &mut summary,
            &mut frontiers,
        );
        parse_ui(
            generation,
            &scope,
            &normalized,
            &mut summary,
            &mut frontiers,
        );
        parse_tauri(
            generation,
            &scope,
            &normalized,
            &mut summary,
            &mut frontiers,
        );
        parse_next_routes(generation, &scope, &normalized, &next_roots, &mut summary);
        parse_react(
            generation,
            &scope,
            &normalized,
            &mut summary,
            &mut frontiers,
        );
    }
    frontiers.sort_by(|a, b| a.id.cmp(&b.id));
    summary.frontiers = frontiers;
    summary
}

/// Production adapter for the crate's graph shape. The detector intentionally
/// stays on the small `FiGeneration` model above, while this helper owns the
/// lossless conversion at the graph boundary: generated domain nodes and all
/// binding edges are retained, and labels/entry-point marks applied to an
/// existing symbol are reflected back into its evidence.
pub fn augment_graph_generation(
    generation: &mut crate::graph::GraphGeneration,
    files: &[crate::graph::FileRecord],
) -> FrameworkIntelligenceSummary {
    let mut imported_paths: HashMap<String, BTreeSet<String>> = HashMap::new();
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
            imported_paths
                .entry(from.to_string())
                .or_default()
                .insert(to.to_string());
        }
    }
    let mut fi = FiGeneration {
        nodes: generation
            .nodes
            .iter()
            .map(|node| {
                let evidence = node.evidence.first();
                FiNode {
                    id: node.id.clone(),
                    kind: node.kind.clone(),
                    labels: evidence
                        .and_then(|value| value.get("labels"))
                        .and_then(serde_json::Value::as_array)
                        .map(|values| {
                            values
                                .iter()
                                .filter_map(serde_json::Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default(),
                    name: node.name.clone().unwrap_or_default(),
                    qualified_name: evidence
                        .and_then(|value| value.get("qualifiedName"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_else(|| node.name.as_deref().unwrap_or(""))
                        .to_owned(),
                    path: node.path.clone(),
                    evidence: Vec::new(),
                    entry_point: None,
                    contract_kind: None,
                    contract_roles: Vec::new(),
                }
            })
            .collect(),
        edges: Vec::new(),
        imported_paths,
        ..Default::default()
    };
    let fi_files = files
        .iter()
        .filter_map(|file| {
            file.text.as_ref().map(|text| FiFile {
                path: file.path.clone(),
                content_hash: Some(file.content_hash.clone()),
                text: text.as_str(),
            })
        })
        .collect::<Vec<_>>();
    let mut summary = augment_framework_intelligence(&mut fi, &fi_files);
    summary.config += augment_inputs_and_pins(&mut fi, files);
    // id -> index of the first graph node with it (nodes are only appended below, so indices hold
    // until the final sort); one map serves "already present" and the merge lookup.
    let mut index: HashMap<String, usize> = HashMap::with_capacity(generation.nodes.len());
    for (position, node) in generation.nodes.iter().enumerate() {
        index.entry(node.id.clone()).or_insert(position);
    }
    for node in &fi.nodes {
        if let Some(&position) = index.get(node.id.as_str()) {
            // UI routing marks the existing screen symbol as an entry point;
            // retain that first-party fact when converting back to GraphNode.
            if node.entry_point == Some(true) || node.labels.iter().any(|label| label == "Screen") {
                if let Some(existing) = generation.nodes.get_mut(position) {
                    if let Some(evidence) = existing
                        .evidence
                        .first_mut()
                        .and_then(serde_json::Value::as_object_mut)
                    {
                        if node.entry_point == Some(true) {
                            evidence.insert("entryPoint".into(), serde_json::json!(true));
                        }
                        if node.labels.iter().any(|label| label == "Screen") {
                            let labels = evidence
                                .entry("labels")
                                .or_insert_with(|| serde_json::json!([]));
                            if let Some(labels) = labels.as_array_mut() {
                                if !labels.iter().any(|label| label.as_str() == Some("Screen")) {
                                    labels.push(serde_json::json!("Screen"));
                                }
                            }
                        }
                    }
                }
            }
            continue;
        }
        index.insert(node.id.clone(), generation.nodes.len());
        let mut node_evidence = serde_json::json!({
            "path": node.path.clone(),
            "startLine": node.evidence.first().map(|e| e.start_line).unwrap_or(1),
            "endLine": node.evidence.first().map(|e| e.end_line).unwrap_or(1),
            "contentHash": node.evidence.first().and_then(|e| e.content_hash.clone()),
            "provider": FRAMEWORK_INTELLIGENCE_PROVIDER_ID,
            "precisionTier": "EVIDENCE_BOUND",
            "labels": node.labels.clone(),
            "qualifiedName": node.qualified_name.clone(),
            "frameworkEvidence": node.evidence.clone(),
        });
        if let Some(object) = node_evidence.as_object_mut() {
            if node.kind == "domain" {
                object.insert(
                    "domainIdentity".into(),
                    serde_json::json!({"kind": node.labels.first(), "address": node.name.clone()}),
                );
            }
            if let Some(kind) = &node.contract_kind {
                object.insert("contractKind".into(), serde_json::json!(kind));
            }
            if !node.contract_roles.is_empty() {
                object.insert(
                    "contractRoles".into(),
                    serde_json::json!(node.contract_roles.clone()),
                );
            }
            if node.entry_point == Some(true) {
                object.insert("entryPoint".into(), serde_json::json!(true));
            }
        }
        generation.nodes.push(crate::model::GraphNode {
            id: node.id.clone(),
            kind: node.kind.clone(),
            path: node.path.clone(),
            name: Some(node.name.clone()),
            generation_id: generation.generation_id.clone(),
            evidence: vec![node_evidence],
        });
    }
    let mut edge_ids = generation
        .edges
        .iter()
        .map(|edge| edge.id.clone())
        .collect::<HashSet<_>>();
    for edge in fi.edges {
        if !edge_ids.insert(edge.id.clone()) {
            continue;
        }
        let edge_evidence = serde_json::json!({
            "path": edge.evidence.first().map(|e| e.path.clone()).unwrap_or_default(),
            "startLine": edge.evidence.first().map(|e| e.start_line).unwrap_or(1),
            "endLine": edge.evidence.first().map(|e| e.end_line).unwrap_or(1),
            "contentHash": edge.evidence.first().and_then(|e| e.content_hash.clone()),
            "provider": FRAMEWORK_INTELLIGENCE_PROVIDER_ID,
            "precisionTier": "EVIDENCE_BOUND",
            "confidenceTier": edge.confidence_tier,
            "confidence": edge.confidence,
            "resolved": edge.resolved,
            "frameworkEvidence": edge.evidence,
        });
        generation.edges.push(crate::model::GraphEdge {
            id: edge.id,
            kind: edge.kind,
            source: edge.source,
            target: Some(edge.target),
            generation_id: generation.generation_id.clone(),
            evidence: vec![edge_evidence],
        });
    }
    generation
        .nodes
        .sort_by(|left, right| left.id.cmp(&right.id));
    generation
        .edges
        .sort_by(|left, right| left.id.cmp(&right.id));
    summary
}
