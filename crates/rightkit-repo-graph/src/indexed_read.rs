//! Indexed readers for the routine agent-facing verbs (Blueprint 01.2).
//!
//! `resolve`, `search`, `expand`, `neighborhood`, `traverse`, `impact`, `path`, `recall` and
//! `architecture` no longer load a whole generation. Each opens one read connection, finds its
//! seed rows through the store's indexes, follows edges breadth-first through the source and
//! target indexes to the depth the request asks for, and hands the query layer a generation that
//! holds only those rows. The query layer is unchanged, so the answer's shape and tiers are the
//! frozen ones; memory follows the answer, not the repository.
//!
//! A slice that reaches a row cap marks its generation incomplete with the truncation reason
//! `indexed_slice_cap`, which the answer label reports; it is never presented as the whole graph.

use crate::api::{BlueprintError, BlueprintRequest, RequestContext};
use crate::engine::{graph_edge_from_store, graph_node_from_store, store_error};
use crate::graph::{self, GraphGeneration};
use crate::model::Operation;
use crate::store::{self, StoreError};
use rightkit_db::rusqlite::{self, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

const NODE_CAP: usize = 40_000;
const EDGE_CAP: usize = 120_000;
const PER_NODE_EDGE_CAP: i64 = 5_000;
const TIER_MATCH_CAP: usize = 200;
const SEARCH_AND_CAP: usize = NODE_CAP;
const SEARCH_TERM_CAP: usize = 200;
const OVERVIEW_FILE_CAP: usize = 5_000;
const PATH_CACHE_CAP: usize = 512;
const TERM_CAP: usize = 64;
const TERM_LENGTH_CAP: usize = 512;
const DEFAULT_DEPTH: usize = 3;
const MAX_SLICE_DEPTH: usize = 6;
const SLICE_CAP_REASON: &str = "indexed_slice_cap";
const OVERVIEW_REASON: &str = "indexed_overview_files_only";

const NON_SEED_KEYS: [&str; 22] = [
    "repoRoot",
    "view",
    "direction",
    "cursor",
    "diff",
    "stack",
    "receiptId",
    "sourceState",
    "kind",
    "format",
    "treeish",
    "head",
    "base",
    "generation",
    "snapshot",
    "sinceGeneration",
    "policy",
    "projection",
    "previousEvidence",
    "repoId",
    "allowStale",
    "overlay",
];

/// A generation holding only the rows one read needs, with what the engine needs beside it.
pub(crate) struct IndexedRead {
    pub generation: GraphGeneration,
    pub observation: Option<Value>,
    pub indexed_paths: HashSet<String>,
    pub files_indexed: usize,
}

fn sql<T>(result: Result<T, rusqlite::Error>) -> Result<T, BlueprintError> {
    result.map_err(|error| store_error(StoreError::Sqlite(error)))
}

fn column(
    conn: &Connection,
    statement: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<String>, BlueprintError> {
    let mut prepared = sql(conn.prepare(statement))?;
    let rows = sql(prepared.query_map(params, |row| row.get::<_, String>(0)))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(sql(row)?);
    }
    Ok(out)
}

fn norm(value: &str) -> String {
    value.replace('\\', "/").to_ascii_lowercase()
}

fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(character, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

const FUZZY_KEYS: [&str; 11] = [
    "target", "symbol", "seed", "nodeId", "query", "anchor", "anchors", "from", "to", "node",
    "file",
];

struct Term {
    text: String,
    key: String,
}

fn collect_terms(value: &Value, key: &str, out: &mut Vec<Term>) {
    if out.len() >= TERM_CAP {
        return;
    }
    match value {
        Value::String(text) => {
            let text = text.trim();
            if !text.is_empty()
                && text.len() <= TERM_LENGTH_CAP
                && !text.contains('\n')
                && !out.iter().any(|term| term.text == text)
            {
                out.push(Term {
                    text: text.to_owned(),
                    key: key.to_owned(),
                });
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_terms(item, key, out);
            }
        }
        Value::Object(map) => {
            for (name, item) in map {
                if !NON_SEED_KEYS.contains(&name.as_str()) {
                    collect_terms(item, name, out);
                }
            }
        }
        _ => {}
    }
}

fn input_depth(input: &Value) -> Option<usize> {
    ["maxDepth", "depth", "maxHops"]
        .iter()
        .find_map(|key| input.get(*key).and_then(Value::as_u64))
        .map(|value| value as usize)
}

fn slice_depth(method: Operation, input: &Value) -> usize {
    let requested = input_depth(input);
    let depth = match method {
        Operation::Resolve | Operation::Search => 0,
        Operation::Recall | Operation::Architecture => requested.unwrap_or(2),
        Operation::Path => requested.unwrap_or(DEFAULT_DEPTH).max(4),
        Operation::Expand | Operation::Impact => requested.unwrap_or(DEFAULT_DEPTH) + 1,
        _ => requested.unwrap_or(DEFAULT_DEPTH),
    };
    depth.min(MAX_SLICE_DEPTH)
}

struct Slice<'a> {
    conn: &'a Connection,
    nodes: BTreeMap<String, (i64, Value)>,
    edges: Vec<Value>,
    edge_ids: HashSet<String>,
    missing: HashSet<String>,
    path_rows: HashMap<String, Vec<(i64, Value)>>,
    capped: bool,
    overview: bool,
}

impl<'a> Slice<'a> {
    fn new(conn: &'a Connection) -> Self {
        Self {
            conn,
            nodes: BTreeMap::new(),
            edges: Vec::new(),
            edge_ids: HashSet::new(),
            missing: HashSet::new(),
            path_rows: HashMap::new(),
            capped: false,
            overview: false,
        }
    }

    fn node_path(&self, id: &str) -> Result<Option<String>, BlueprintError> {
        let symbol: Option<String> = sql(self
            .conn
            .query_row("SELECT path FROM symbols WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional())?;
        if symbol.is_some() {
            return Ok(symbol);
        }
        sql(self
            .conn
            .query_row(
                "SELECT path FROM files WHERE node_id = ?1 OR path = ?2",
                [id, id.strip_prefix("file:").unwrap_or(id)],
                |row| row.get::<_, String>(0),
            )
            .optional())
    }

    fn path_node(&mut self, path: &str, id: &str) -> Result<Option<(i64, Value)>, BlueprintError> {
        if !self.path_rows.contains_key(path) {
            if self.path_rows.len() >= PATH_CACHE_CAP {
                self.path_rows.clear();
            }
            let rows = store::load_path_nodes_ordered(self.conn, path).map_err(store_error)?;
            self.path_rows.insert(path.to_owned(), rows);
        }
        Ok(self.path_rows.get(path).and_then(|rows| {
            rows.iter()
                .find(|(_, value)| value.get("id").and_then(Value::as_str) == Some(id))
                .cloned()
        }))
    }

    fn ensure_node(&mut self, id: &str) -> Result<(), BlueprintError> {
        if self.nodes.contains_key(id) || self.missing.contains(id) {
            return Ok(());
        }
        if self.nodes.len() >= NODE_CAP {
            self.capped = true;
            return Ok(());
        }
        let found = match self.node_path(id)? {
            Some(path) => self.path_node(&path, id)?,
            None => store::load_node_by_id(self.conn, id)
                .map_err(store_error)?
                .map(|value| (i64::MAX, value)),
        };
        match found {
            Some(row) => {
                self.nodes.insert(id.to_owned(), row);
            }
            None => {
                self.missing.insert(id.to_owned());
            }
        }
        Ok(())
    }

    fn ensure_all(&mut self, ids: &[String]) -> Result<(), BlueprintError> {
        for id in ids {
            self.ensure_node(id)?;
        }
        Ok(())
    }

    fn exact_tier(&self, query: &str) -> Result<Vec<String>, BlueprintError> {
        let path_query = query.strip_prefix("./").unwrap_or(query).replace('\\', "/");
        let mut ids = column(
            self.conn,
            "SELECT id FROM symbols WHERE id = ?1 UNION SELECT id FROM annotation_nodes WHERE id = ?1",
            [query],
        )?;
        let file_ids = column(
            self.conn,
            "SELECT COALESCE(node_id, 'file:' || path) FROM files WHERE node_id = ?1 OR path = ?1 OR path = ?2",
            [query, path_query.as_str()],
        )?;
        let file_hit: i64 = sql(self.conn.query_row(
            "SELECT COUNT(*) FROM files WHERE path = ?1 OR path = ?2",
            [query, path_query.as_str()],
            |row| row.get(0),
        ))?;
        ids.extend(file_ids);
        if file_hit == 0 {
            ids.extend(column(
                self.conn,
                "SELECT id FROM symbols WHERE path = ?1 OR path = ?2 LIMIT 200",
                [query, path_query.as_str()],
            )?);
        }
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    fn case_folded_tier(&self, wanted: &str) -> Result<Vec<String>, BlueprintError> {
        let mut ids = column(
            self.conn,
            "SELECT id FROM symbols WHERE lower(name) = ?1 UNION SELECT id FROM symbols WHERE lower(qualified_name) = ?1 LIMIT 200",
            [wanted],
        )?;
        let file_paths = column(
            self.conn,
            "SELECT path FROM files WHERE lower(replace(path, '\\', '/')) = ?1 LIMIT 50",
            [wanted],
        )?;
        ids.extend(column(
            self.conn,
            "SELECT COALESCE(node_id, 'file:' || path) FROM files WHERE lower(replace(path, '\\', '/')) = ?1 OR lower(name) = ?1 LIMIT 200",
            [wanted],
        )?);
        for path in &file_paths {
            ids.extend(column(
                self.conn,
                "SELECT id FROM symbols WHERE path = ?1 LIMIT 200",
                [path.as_str()],
            )?);
        }
        ids.sort();
        ids.dedup();
        ids.truncate(TIER_MATCH_CAP);
        Ok(ids)
    }

    fn fuzzy_tier(&self, wanted: &str) -> Result<Vec<String>, BlueprintError> {
        let pattern = format!("%{}%", escape_like(wanted));
        let mut ids = column(
            self.conn,
            "SELECT id FROM symbols WHERE lower(name) LIKE ?1 ESCAPE '\\' OR lower(qualified_name) LIKE ?1 ESCAPE '\\' OR lower(path) LIKE ?1 ESCAPE '\\' LIMIT 200",
            [pattern.as_str()],
        )?;
        ids.extend(column(
            self.conn,
            "SELECT COALESCE(node_id, 'file:' || path) FROM files WHERE lower(replace(path, '\\', '/')) LIKE ?1 ESCAPE '\\' OR lower(name) LIKE ?1 ESCAPE '\\' LIMIT 200",
            [pattern.as_str()],
        )?);
        ids.sort();
        ids.dedup();
        ids.truncate(TIER_MATCH_CAP);
        Ok(ids)
    }

    fn resolve_term(&mut self, term: &str, fuzzy: bool) -> Result<Vec<String>, BlueprintError> {
        let query = term.trim();
        let mut ids = self.exact_tier(query)?;
        if ids.is_empty() {
            let wanted = norm(query);
            ids = self.case_folded_tier(&wanted)?;
            if ids.is_empty() && fuzzy && !wanted.is_empty() {
                ids = self.fuzzy_tier(&wanted)?;
            }
        }
        self.ensure_all(&ids)?;
        Ok(ids)
    }

    fn resolve_words(&mut self, sentence: &str) -> Result<Vec<String>, BlueprintError> {
        let mut seen = HashSet::new();
        let words: Vec<String> = sentence
            .split(|character: char| {
                !(character.is_alphanumeric() || matches!(character, '_' | '-' | '.' | '/' | ':'))
            })
            .filter(|word| word.len() >= 3 && seen.insert((*word).to_owned()))
            .take(12)
            .map(str::to_owned)
            .collect();
        let mut ids = Vec::new();
        for word in words {
            ids.extend(self.resolve_term(&word, false)?);
        }
        Ok(ids)
    }

    fn search_ids(
        &self,
        patterns: &[String],
        limit: usize,
    ) -> Result<Vec<(i64, String)>, BlueprintError> {
        Ok(self.search_ids_bounded(patterns, limit)?.0)
    }

    fn search_ids_bounded(
        &self,
        patterns: &[String],
        limit: usize,
    ) -> Result<(Vec<(i64, String)>, bool), BlueprintError> {
        if patterns.is_empty() {
            return Ok((Vec::new(), false));
        }
        let symbol_clause = (1..=patterns.len())
            .map(|index| {
                format!("(lower(name) LIKE ?{index} ESCAPE '\\' OR lower(path) LIKE ?{index} ESCAPE '\\' OR lower(qualified_name) LIKE ?{index} ESCAPE '\\')")
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        let file_clause = (1..=patterns.len())
            .map(|index| {
                format!("(lower(replace(path, '\\', '/')) LIKE ?{index} ESCAPE '\\' OR lower(name) LIKE ?{index} ESCAPE '\\')")
            })
            .collect::<Vec<_>>()
            .join(" AND ");
        let mut out = Vec::new();
        let mut hit_limit = false;
        for statement in [
            format!("SELECT id, COALESCE(node_ordinal, rowid) FROM symbols WHERE {symbol_clause} ORDER BY COALESCE(node_ordinal, rowid) LIMIT {limit}"),
            format!("SELECT COALESCE(node_id, 'file:' || path), COALESCE(node_ordinal, rowid) FROM files WHERE {file_clause} ORDER BY COALESCE(node_ordinal, rowid) LIMIT {limit}"),
        ] {
            let mut prepared = sql(self.conn.prepare(&statement))?;
            let rows = sql(prepared.query_map(rusqlite::params_from_iter(patterns.iter()), |row| {
                Ok((row.get::<_, i64>(1)?, row.get::<_, String>(0)?))
            }))?;
            let before = out.len();
            for row in rows {
                out.push(sql(row)?);
            }
            if out.len() - before >= limit {
                hit_limit = true;
            }
        }
        out.sort();
        out.dedup();
        Ok((out, hit_limit))
    }

    /// Every node a lost target could be re-anchored to from `previous`: the
    /// ones naming its portable id or fingerprint, and those carrying text,
    /// which is compared after the load. A partial set could call one of
    /// several matches the only one.
    fn anchors(&mut self, previous: &Value) -> Result<(), BlueprintError> {
        let field = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| previous.get(*key).and_then(Value::as_str))
        };
        let fingerprint = field(&["fingerprint", "contentFingerprint"])
            .map(str::to_owned)
            .or_else(|| field(&["text"]).map(crate::reanchor::anchor_fingerprint));
        let mut needles: Vec<String> = [
            field(&["portableId", "entityPortableId"]),
            fingerprint.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(|value| Value::from(value).to_string())
        .collect();
        if needles.is_empty() {
            return Ok(());
        }
        needles.push("\"text\":".to_owned());
        for needle in needles {
            let ids = column(
                self.conn,
                &format!("SELECT id FROM symbols WHERE instr(evidence, ?1) > 0 OR instr(extra, ?1) > 0 UNION SELECT COALESCE(node_id, 'file:' || path) FROM files WHERE instr(evidence, ?1) > 0 OR instr(extra, ?1) > 0 UNION SELECT id FROM annotation_nodes WHERE instr(payload, ?1) > 0 LIMIT {}", NODE_CAP + 1),
                [needle],
            )?;
            if ids.len() > NODE_CAP {
                self.capped = true;
            }
            self.ensure_all(&ids)?;
        }
        Ok(())
    }

    fn search_slice(
        &mut self,
        query: &str,
        context: &RequestContext,
    ) -> Result<(), BlueprintError> {
        let patterns: Vec<String> = norm(query)
            .split_whitespace()
            .map(|term| format!("%{}%", escape_like(term)))
            .collect();
        let (found, hit_limit) = self.search_ids_bounded(&patterns, SEARCH_AND_CAP)?;
        let mut ids: Vec<String> = found.into_iter().map(|(_, id)| id).collect();
        if hit_limit {
            self.capped = true;
        }
        let matched = ids.clone();
        if patterns.len() > 1 {
            for pattern in &patterns {
                let single = std::slice::from_ref(pattern);
                ids.extend(
                    self.search_ids(single, SEARCH_TERM_CAP)?
                        .into_iter()
                        .map(|(_, id)| id),
                );
            }
        }
        self.ensure_all(&ids)?;
        let mut neighbours: Vec<String> = Vec::new();
        for (index, id) in matched.iter().enumerate() {
            if index % 256 == 0 {
                if let Err(error) = context.check() {
                    if error.code != BlueprintError::deadline().code {
                        return Err(error);
                    }
                    self.capped = true;
                    break;
                }
            }
            if self.edges.len() >= EDGE_CAP {
                self.capped = true;
                break;
            }
            neighbours.extend(self.expand(id)?);
        }
        neighbours.sort();
        neighbours.dedup();
        self.ensure_all(&neighbours)
    }

    fn overview(&mut self) -> Result<(), BlueprintError> {
        let ids = column(
            self.conn,
            &format!("SELECT COALESCE(node_id, 'file:' || path) FROM files ORDER BY COALESCE(node_ordinal, rowid) LIMIT {OVERVIEW_FILE_CAP}"),
            [],
        )?;
        self.overview = true;
        self.ensure_all(&ids)
    }

    fn expand(&mut self, id: &str) -> Result<Vec<String>, BlueprintError> {
        let outgoing: i64 = sql(self.conn.query_row(
            "SELECT COUNT(*) FROM edges WHERE source = ?1",
            [id],
            |row| row.get(0),
        ))?;
        let incoming: i64 = sql(self.conn.query_row(
            "SELECT COUNT(*) FROM edges WHERE target = ?1",
            [id],
            |row| row.get(0),
        ))?;
        let mut rows = Vec::new();
        if outgoing <= PER_NODE_EDGE_CAP {
            rows.extend(store::load_node_edges(self.conn, id).map_err(store_error)?);
        } else {
            self.capped = true;
        }
        if incoming <= PER_NODE_EDGE_CAP {
            rows.extend(store::load_edges_to_node(self.conn, id).map_err(store_error)?);
        } else {
            self.capped = true;
        }
        let mut neighbours = Vec::new();
        for edge in rows {
            let Some(edge_id) = edge.get("id").and_then(Value::as_str).map(str::to_owned) else {
                continue;
            };
            if self.edge_ids.contains(&edge_id) {
                continue;
            }
            if self.edges.len() >= EDGE_CAP {
                self.capped = true;
                break;
            }
            for end in ["source", "target"] {
                if let Some(other) = edge.get(end).and_then(Value::as_str) {
                    if other != id {
                        neighbours.push(other.to_owned());
                    }
                }
            }
            self.edge_ids.insert(edge_id);
            self.edges.push(edge);
        }
        Ok(neighbours)
    }

    fn walk(
        &mut self,
        seeds: &[String],
        depth: usize,
        context: &RequestContext,
    ) -> Result<(), BlueprintError> {
        let mut seen: HashSet<String> = seeds.iter().cloned().collect();
        let mut frontier: Vec<String> = seeds.to_vec();
        for _ in 0..depth {
            context.check()?;
            let mut next = Vec::new();
            for id in &frontier {
                for neighbour in self.expand(id)? {
                    if seen.insert(neighbour.clone()) {
                        self.ensure_node(&neighbour)?;
                        next.push(neighbour);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        Ok(())
    }
}

/// Read the rows `request` needs from the store at `db_path` and return them as a generation.
pub(crate) fn load(
    db_path: &Path,
    request: &BlueprintRequest,
    context: &RequestContext,
) -> Result<IndexedRead, BlueprintError> {
    if !db_path.exists() {
        return Err(BlueprintError::new(
            "blueprint_store_missing",
            "no persisted Blueprint generation exists",
        ));
    }
    let conn = store::open_store_read_only(db_path).map_err(store_error)?;
    let envelope = store::read_generation_envelope(&conn)
        .map_err(store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    let mut slice = Slice::new(&conn);
    let mut terms = Vec::new();
    collect_terms(&request.input, "", &mut terms);
    let mut seeds: Vec<String> = Vec::new();
    if request.method == Operation::Search {
        let query = request
            .input
            .get("query")
            .or_else(|| request.input.get("task"))
            .and_then(Value::as_str)
            .unwrap_or("");
        slice.search_slice(query, context)?;
    } else {
        for term in &terms {
            context.check()?;
            let sentence = term.text.contains(char::is_whitespace);
            let fuzzy = !sentence && FUZZY_KEYS.contains(&term.key.as_str());
            seeds.extend(slice.resolve_term(&term.text, fuzzy)?);
            if sentence && matches!(term.key.as_str(), "query" | "task") {
                seeds.extend(slice.resolve_words(&term.text)?);
                let patterns: Vec<String> = norm(&term.text)
                    .split_whitespace()
                    .map(|word| format!("%{}%", escape_like(word)))
                    .collect();
                let matched: Vec<String> = slice
                    .search_ids(&patterns, SEARCH_TERM_CAP)?
                    .into_iter()
                    .map(|(_, id)| id)
                    .collect();
                slice.ensure_all(&matched)?;
                seeds.extend(matched);
            }
        }
        if request.method == Operation::Resolve {
            if let Some(previous) = request.input.get("previousEvidence") {
                slice.anchors(previous)?;
            }
        }
        if seeds.is_empty() && matches!(request.method, Operation::Architecture | Operation::Recall)
        {
            slice.overview()?;
        }
        seeds.sort();
        seeds.dedup();
        let depth = slice_depth(request.method, &request.input);
        if depth > 0 {
            slice.walk(&seeds, depth, context)?;
        }
    }
    let files_indexed: i64 =
        sql(conn.query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0)))?;
    let indexed_paths: HashSet<String> = column(&conn, "SELECT path FROM files", [])?
        .into_iter()
        .collect();
    let Slice {
        nodes,
        edges,
        capped,
        overview,
        ..
    } = slice;
    let mut ordered: Vec<(i64, String, Value)> = nodes
        .into_iter()
        .map(|(id, (ordinal, value))| (ordinal, id, value))
        .collect();
    ordered.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let generation = assemble(&envelope, ordered, edges, capped, overview)?;
    Ok(IndexedRead {
        observation: envelope.source_observation.clone(),
        generation,
        indexed_paths,
        files_indexed: files_indexed.max(0) as usize,
    })
}

fn assemble(
    envelope: &store::GenerationEnvelope,
    ordered: Vec<(i64, String, Value)>,
    edges: Vec<Value>,
    capped: bool,
    overview: bool,
) -> Result<GraphGeneration, BlueprintError> {
    let manifest = envelope.manifest.as_ref().ok_or_else(|| {
        BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted generation manifest is missing",
        )
    })?;
    let generation_id = manifest
        .get("generationId")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_corrupt",
                "persisted generation identity is missing",
            )
        })?
        .to_owned();
    let provider_field = |key: &str, fallback: &str| {
        envelope
            .provider
            .as_ref()
            .and_then(|provider| provider.get(key))
            .and_then(Value::as_str)
            .unwrap_or(fallback)
            .to_owned()
    };
    let mut truncation_reasons: Vec<String> = manifest
        .get("truncationReasons")
        .and_then(Value::as_array)
        .map(|reasons| {
            reasons
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if capped {
        truncation_reasons.push(SLICE_CAP_REASON.to_owned());
    }
    if overview {
        truncation_reasons.push(OVERVIEW_REASON.to_owned());
    }
    let complete = manifest
        .get("complete")
        .and_then(Value::as_bool)
        .unwrap_or(true)
        && !capped
        && !overview;
    Ok(GraphGeneration {
        schema_version: envelope
            .schema_version
            .unwrap_or(graph::GRAPH_SCHEMA_VERSION),
        provider: provider_field("id", "native-rust"),
        provider_version: provider_field("version", "native-rust-1"),
        generation_id,
        source_hash: manifest
            .get("sourceHash")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        repo_root: envelope
            .repo_root
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        complete,
        nodes: ordered
            .into_iter()
            .map(|(_, _, value)| graph_node_from_store(value))
            .collect::<Result<_, _>>()?,
        edges: edges
            .into_iter()
            .map(graph_edge_from_store)
            .collect::<Result<_, _>>()?,
        files: Vec::new(),
        truncation_reasons,
        scope_skips: crate::analysis_scope::ScopeSkips::default(),
    })
}

/// The slice's size and caps, for an answer's `indexedRead` note.
pub(crate) fn note(read: &IndexedRead) -> Value {
    json!({
        "mode": "indexed_slice",
        "nodes": read.generation.nodes.len(),
        "edges": read.generation.edges.len(),
        "complete": read.generation.complete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Bounds, CancellationToken, Deadline};

    #[test]
    fn a_resolve_with_previous_evidence_loads_what_it_can_be_re_anchored_to() {
        let root = tempfile::tempdir().expect("tempdir");
        let db = root.path().join("graph.db");
        let mut conn = store::open_store(Some(&db)).expect("store");
        let stored = store::Generation {
            schema_version: Some(graph::GRAPH_SCHEMA_VERSION),
            provider: Some(json!({"id": "native-rust"})),
            manifest: Some(json!({"generationId": "g"})),
            nodes: vec![
                json!({"id": "renamed", "kind": "function", "name": "renamed",
                "path": "src/a.rs", "generationId": "g",
                "evidence": [{"portableId": "bp:symbol:1"}]}),
            ],
            ..Default::default()
        };
        store::save_generation(&mut conn, &stored).expect("saved");
        drop(conn);
        let mut request = BlueprintRequest::new("q", Operation::Resolve, "repo");
        request.input["target"] = json!("gone");
        request.input["previousEvidence"] = json!({"portableId": "bp:symbol:1"});
        let context = RequestContext {
            scope: request.scope().expect("scope"),
            deadline: Deadline::from_millis(20_000, request.method).expect("deadline"),
            cancellation: CancellationToken::new(),
            bounds: Bounds::default(),
        };
        let read = load(&db, &request, &context).expect("load");
        assert!(read
            .generation
            .nodes
            .iter()
            .any(|node| node.id == "renamed"));
    }
}
