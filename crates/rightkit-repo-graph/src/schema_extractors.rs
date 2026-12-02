//! Port of `blueprint/src/graph/schema-extractors.mjs`: symbols for GraphQL schema files
//! (`type`, `input`, `enum`, `interface`, `scalar`, `union`) and SQL files (`CREATE TABLE`,
//! `VIEW`, `FUNCTION`, `PROCEDURE`, `TRIGGER`), and REFERENCES edges between the symbols of one
//! family (a GraphQL type naming another; a SQL `REFERENCES` clause naming a table).
//!
//! Divergence: the legacy edge pass compiled one regular expression per pair of symbols. This
//! port reads each source symbol once, collects the names it mentions and looks them up, which
//! finds the same edges for names made of letters, digits and underscores (every GraphQL name,
//! and every SQL name that is not quoted with other punctuation).

use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use crate::confidence_tiers::tier_confidence;
use crate::graph::FileRecord;
use crate::model::{GraphEdge, GraphNode};

pub const SCHEMA_EXTENSIONS: [&str; 3] = ["graphql", "gql", "sql"];

static GRAPHQL_DEFINITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*(?:extend\s+)?(type|input|enum|interface|scalar|union)\s+([A-Za-z_][A-Za-z0-9_]*)\b",
    )
    .expect("graphql definition pattern")
});
static SQL_DEFINITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*CREATE\s+(?:OR\s+REPLACE\s+)?(TABLE|VIEW|FUNCTION|PROCEDURE|TRIGGER)\s+(?:IF\s+NOT\s+EXISTS\s+)?([^\s(]+)",
    )
    .expect("sql definition pattern")
});
static GRAPHQL_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:extend\s+)?[A-Za-z0-9_]+\s+([A-Za-z0-9_]+)\b")
        .expect("graphql prefix pattern")
});
static SQL_REFERENCES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\bREFERENCES\s+(?:[A-Za-z_][A-Za-z0-9_]*\.)?["\[]?([A-Za-z0-9_]+)"#)
        .expect("sql references pattern")
});
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9_]+").expect("word pattern"));

/// One schema symbol: its name, its 1-based line range and its label (`GraphQLType`, `SqlTable`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaSymbol {
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
    pub label: String,
}

fn extension_of(path: &str) -> String {
    path.rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Whether a path is a GraphQL or SQL schema file.
pub fn is_schema_path(path: &str) -> bool {
    SCHEMA_EXTENSIONS.contains(&extension_of(path).as_str())
}

/// The language name a schema path reports: `graphql` or `sql`.
pub fn schema_language(path: &str) -> &'static str {
    if extension_of(path) == "sql" {
        "sql"
    } else {
        "graphql"
    }
}

fn title_case(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn find_brace_end(lines: &[&str], start: usize) -> usize {
    let mut depth = 0i64;
    let mut seen = false;
    for (index, line) in lines.iter().enumerate().skip(start) {
        for character in line.chars() {
            if character == '{' {
                depth += 1;
                seen = true;
            } else if character == '}' {
                depth -= 1;
                if seen && depth <= 0 {
                    return index + 1;
                }
            }
        }
    }
    start + 1
}

fn find_sql_end(lines: &[&str], start: usize) -> usize {
    for (index, line) in lines.iter().enumerate().skip(start) {
        if line.contains(';') {
            return index + 1;
        }
    }
    start + 1
}

fn normalize_sql_name(value: &str) -> String {
    let last = value.rsplit('.').next().unwrap_or(value);
    let trimmed = last.strip_prefix(['"', '`', '[']).unwrap_or(last);
    trimmed
        .strip_suffix(['"', '`', ']'])
        .unwrap_or(trimmed)
        .to_owned()
}

/// Port of `extractSchemaSymbols`: the symbols of a `.graphql`, `.gql` or `.sql` file, in line
/// order. Any other path has none.
pub fn extract_schema_symbols(path: &str, text: &str) -> Vec<SchemaSymbol> {
    let lines: Vec<&str> = text.lines().collect();
    let mut symbols = Vec::new();
    match extension_of(path).as_str() {
        "graphql" | "gql" => {
            for (index, line) in lines.iter().enumerate() {
                let Some(captures) = GRAPHQL_DEFINITION.captures(line) else {
                    continue;
                };
                let kind = &captures[1];
                let end_line = if kind == "scalar" || kind == "union" {
                    index + 1
                } else {
                    find_brace_end(&lines, index)
                };
                symbols.push(SchemaSymbol {
                    name: captures[2].to_owned(),
                    start_line: index + 1,
                    end_line,
                    label: format!("GraphQL{}", title_case(kind)),
                });
            }
        }
        "sql" => {
            for (index, line) in lines.iter().enumerate() {
                let Some(captures) = SQL_DEFINITION.captures(line) else {
                    continue;
                };
                symbols.push(SchemaSymbol {
                    name: normalize_sql_name(&captures[2]),
                    start_line: index + 1,
                    end_line: find_sql_end(&lines, index),
                    label: format!("Sql{}", title_case(&captures[1].to_lowercase())),
                });
            }
        }
        _ => {}
    }
    symbols
}

fn first_label(node: &GraphNode) -> Option<&str> {
    node.evidence
        .first()
        .and_then(|evidence| evidence.get("labels"))
        .and_then(Value::as_array)
        .and_then(|labels| labels.first())
        .and_then(Value::as_str)
}

fn reference_edge(source: &GraphNode, target: &GraphNode) -> Option<GraphEdge> {
    let first = source.evidence.first()?;
    let tier = "CROSS_FILE_HEURISTIC";
    let evidence = json!({
        "path": first.get("path"),
        "startLine": first.get("startLine"),
        "endLine": first.get("endLine"),
        "contentHash": first.get("contentHash"),
        "provider": "native-rust",
        "confidenceTier": tier,
        "confidence": tier_confidence(tier).unwrap_or(0.5),
        "resolved": true,
    });
    Some(GraphEdge {
        id: format!("edge:REFERENCES:{}->{}", source.id, target.id),
        kind: "REFERENCES".to_owned(),
        source: source.id.clone(),
        target: Some(target.id.clone()),
        generation_id: String::new(),
        evidence: vec![evidence],
    })
}

/// Port of `addSchemaReferenceEdges`: REFERENCES edges between schema symbols of the same family,
/// at the `CROSS_FILE_HEURISTIC` tier, in source and target order.
pub fn reference_edges(
    nodes: &[GraphNode],
    files: &BTreeMap<String, &FileRecord>,
) -> Vec<GraphEdge> {
    let mut schema: Vec<(&GraphNode, bool)> = Vec::new();
    for node in nodes {
        if node.kind != "symbol" {
            continue;
        }
        match first_label(node) {
            Some(label) if label.starts_with("GraphQL") => schema.push((node, true)),
            Some(label) if label.starts_with("Sql") => schema.push((node, false)),
            _ => {}
        }
    }
    let mut graphql_by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut sql_by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (position, (node, graphql)) in schema.iter().enumerate() {
        let Some(name) = node.name.as_deref() else {
            continue;
        };
        if *graphql {
            graphql_by_name.entry(name).or_default().push(position);
        } else {
            sql_by_name
                .entry(name.to_lowercase())
                .or_default()
                .push(position);
        }
    }
    let mut edges = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (position, (source, graphql)) in schema.iter().enumerate() {
        let Some(path) = source.path.as_deref() else {
            continue;
        };
        let Some(text) = files.get(path).and_then(|file| file.text.as_deref()) else {
            continue;
        };
        let Some(evidence) = source.evidence.first() else {
            continue;
        };
        let start = evidence
            .get("startLine")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1) as usize;
        let end = evidence
            .get("endLine")
            .and_then(Value::as_u64)
            .unwrap_or(start as u64) as usize;
        let lines: Vec<&str> = text.lines().collect();
        let from = (start - 1).min(lines.len());
        let to = end.min(lines.len()).max(from);
        let body = lines[from..to].join("\n");
        let mut found: Vec<usize> = Vec::new();
        if *graphql {
            let own = source.name.as_deref().unwrap_or("");
            let stripped = match GRAPHQL_PREFIX.captures(&body) {
                Some(captures) if &captures[1] == own => {
                    let whole = captures.get(0).map_or(0, |matched| matched.end());
                    &body[whole..]
                }
                _ => body.as_str(),
            };
            let mut words: HashSet<&str> = HashSet::new();
            for word in WORD.find_iter(stripped) {
                if words.insert(word.as_str()) {
                    if let Some(targets) = graphql_by_name.get(word.as_str()) {
                        found.extend(targets.iter().copied());
                    }
                }
            }
        } else {
            for captures in SQL_REFERENCES.captures_iter(&body) {
                if let Some(targets) = sql_by_name.get(&captures[1].to_lowercase()) {
                    found.extend(targets.iter().copied());
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        for target_position in found {
            if target_position == position {
                continue;
            }
            let (target, target_graphql) = schema[target_position];
            if target_graphql != *graphql || target.id == source.id {
                continue;
            }
            if let Some(edge) = reference_edge(source, target) {
                if seen.insert(edge.id.clone()) {
                    edges.push(edge);
                }
            }
        }
    }
    edges
}
