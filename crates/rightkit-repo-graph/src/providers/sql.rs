//! Native Rust port of `blueprint/src/providers/schemas/sql.mjs` (D29) and of the
//! `blueprint-sql` pass of `providers/build.mjs` (`addSchemaAndIacEvidence`): SQL schema and
//! migration facts (`CREATE TABLE`, `CREATE INDEX`, `-- Migration:` markers) and Dockerfile facts
//! (`FROM`, `EXPOSE`, `ENTRYPOINT`). Like the legacy source this is a line and regex scan, not a
//! SQL or Dockerfile parser, and it emits domain nodes and CONFIGURES edges only.

use regex::{Regex, RegexBuilder};
use serde_json::json;
use std::sync::OnceLock;

use super::{safe_id, ProviderContext, ProviderOutput};
use crate::model::{GraphEdge, GraphNode};

pub const PROVIDER_ID: &str = "blueprint-sql";
pub const PROVIDER_VERSION: &str = "schema-facts-v1";

/// Every profile kind the legacy `PROFILE_KINDS` lists.
pub const PROFILE_KINDS: [&str; 10] = [
    "terraform",
    "dockerfile",
    "kubernetes",
    "github-actions",
    "openapi",
    "protobuf",
    "graphql",
    "prisma",
    "sql",
    "migration",
];

/// One extracted SQL or Dockerfile fact. `kind` is `table`, `index`, `migration`, `base_image`,
/// `port` or `entrypoint`; `table` is set for an index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlFact {
    pub kind: String,
    pub name: String,
    pub table: Option<String>,
    pub line: usize,
}

fn build(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .multi_line(true)
        .build()
        .expect("sql provider pattern")
}

fn table_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        build(r#"CREATE\s+TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?["`]?([A-Za-z0-9_.-]+)["`]?\s*\("#)
    })
}

fn index_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        build(
            r#"CREATE\s+(?:UNIQUE\s+)?INDEX\s+(?:IF\s+NOT\s+EXISTS\s+)?["`]?([A-Za-z0-9_.-]+)["`]?\s+ON\s+["`]?([A-Za-z0-9_.-]+)["`]?"#,
        )
    })
}

fn migration_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| build(r"^[ \t]*--[ \t]*Migration:[ \t]*(.+)$"))
}

fn from_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| build(r"^FROM\s+(.+)$"))
}

fn expose_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| build(r"^EXPOSE\s+(\d+)"))
}

fn entrypoint_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| build(r"^ENTRYPOINT\s+(.+)$"))
}

fn line_of(text: &str, byte_index: usize) -> usize {
    text.as_bytes()[..byte_index]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

/// Port of `profileForPath`: the schema, configuration or infrastructure profile a path belongs
/// to, or `None`. The path is matched in lower case. The YAML branch returns `yaml` for a file no
/// hint names, and the later `openapi` branch is reachable only for `.json`, as in the legacy
/// source.
pub fn profile_for_path(path: &str) -> Option<&'static str> {
    let lower = path.to_lowercase();
    if lower.ends_with(".tf") || lower.ends_with(".tfvars") {
        return Some("terraform");
    }
    if lower.ends_with("dockerfile") || lower.ends_with(".dockerfile") {
        return Some("dockerfile");
    }
    if lower.ends_with(".yaml") || lower.ends_with(".yml") {
        if lower.contains("k8s")
            || lower.contains("kubernetes")
            || lower.contains("deployment")
            || lower.contains("service")
        {
            return Some("kubernetes");
        }
        if lower.contains("workflow") || lower.contains("action") {
            return Some("github-actions");
        }
        return Some("yaml");
    }
    if (lower.ends_with(".json") || lower.ends_with(".yaml") || lower.ends_with(".yml"))
        && (lower.contains("openapi") || lower.contains("swagger"))
    {
        return Some("openapi");
    }
    if lower.ends_with(".proto") {
        return Some("protobuf");
    }
    if lower.ends_with(".graphql") || lower.ends_with(".gql") {
        return Some("graphql");
    }
    if lower.ends_with(".prisma") {
        return Some("prisma");
    }
    if lower.ends_with(".sql") {
        return Some(if lower.contains("migration") {
            "migration"
        } else {
            "sql"
        });
    }
    None
}

/// Port of `extractSqlFacts`: tables, indexes and migration markers, in that order.
pub fn extract_sql_facts(text: &str) -> Vec<SqlFact> {
    let mut facts = Vec::new();
    for captures in table_re().captures_iter(text) {
        let start = captures.get(0).map_or(0, |found| found.start());
        facts.push(SqlFact {
            kind: "table".into(),
            name: captures[1].to_owned(),
            table: None,
            line: line_of(text, start),
        });
    }
    for captures in index_re().captures_iter(text) {
        let start = captures.get(0).map_or(0, |found| found.start());
        facts.push(SqlFact {
            kind: "index".into(),
            name: captures[1].to_owned(),
            table: Some(captures[2].to_owned()),
            line: line_of(text, start),
        });
    }
    for captures in migration_re().captures_iter(text) {
        let start = captures.get(0).map_or(0, |found| found.start());
        facts.push(SqlFact {
            kind: "migration".into(),
            name: captures[1].trim().to_owned(),
            table: None,
            line: line_of(text, start),
        });
    }
    facts
}

fn program_name(command: &str) -> String {
    let command = command.trim();
    let first = match command.strip_prefix('[') {
        Some(array) => array.split(['"', '\'']).nth(1).unwrap_or(""),
        None => command,
    };
    let word = first.split_whitespace().next().unwrap_or("");
    let word = word.trim_matches(['"', '\'']);
    if word.contains('=') {
        return String::new();
    }
    let base = word.rsplit(['/', '\\']).next().unwrap_or("");
    base.chars().take(80).collect()
}

/// Port of `extractDockerfileFacts`: base images, exposed ports and entrypoints, line by line.
pub fn extract_dockerfile_facts(text: &str) -> Vec<SqlFact> {
    let mut facts = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let number = index + 1;
        if let Some(captures) = from_re().captures(line) {
            facts.push(SqlFact {
                kind: "base_image".into(),
                name: captures[1].trim().to_owned(),
                table: None,
                line: number,
            });
        }
        if let Some(captures) = expose_re().captures(line) {
            facts.push(SqlFact {
                kind: "port".into(),
                name: captures[1].to_owned(),
                table: None,
                line: number,
            });
        }
        if let Some(captures) = entrypoint_re().captures(line) {
            let name = program_name(&captures[1]);
            facts.push(SqlFact {
                kind: "entrypoint".into(),
                name,
                table: None,
                line: number,
            });
        }
    }
    facts
}

fn category_for(kind: &str) -> String {
    let mut chars = kind.chars();
    match chars.next() {
        Some(first) => format!("Sql{}{}", first.to_uppercase(), chars.as_str()),
        None => "Sql".to_owned(),
    }
}

/// Registry entry for `blueprint-sql`: one domain node and one CONFIGURES edge per fact of a
/// `sql`, `migration` or `dockerfile` profile file.
pub fn run(ctx: &ProviderContext<'_>) -> ProviderOutput {
    let mut output = ProviderOutput::default();
    for file in ctx.files {
        let Some(profile) = profile_for_path(&file.path) else {
            continue;
        };
        let text = file.text.as_deref().unwrap_or("");
        let facts = match profile {
            "sql" | "migration" => extract_sql_facts(text),
            "dockerfile" => extract_dockerfile_facts(text),
            _ => continue,
        };
        for fact in facts {
            let name = if fact.name.is_empty() {
                format!("{}:{}", fact.kind, fact.line)
            } else {
                fact.name.clone()
            };
            let category = category_for(&fact.kind);
            let id = format!(
                "domain:{PROVIDER_ID}:{}:{category}:{}:{}",
                file.path,
                safe_id(&name),
                fact.line
            );
            let evidence = json!({
                "path": file.path,
                "startLine": fact.line,
                "endLine": fact.line,
                "contentHash": file.content_hash,
                "provider": PROVIDER_ID,
                "providerVersion": PROVIDER_VERSION,
                "precisionTier": "EXACT_SYNTAX",
                "confidenceTier": "EXACT_RESOLUTION",
                "confidence": 1.0,
                "labels": [category],
                "qualifiedName": format!("{}:{category}:{name}", file.path),
                "profile": profile,
                "table": fact.table,
            });
            output.nodes.push(GraphNode {
                id: id.clone(),
                kind: "domain".into(),
                path: Some(file.path.clone()),
                name: Some(name),
                generation_id: String::new(),
                evidence: vec![evidence.clone()],
            });
            output.edges.push(GraphEdge {
                id: format!(
                    "edge:CONFIGURES:file:{}->{id}:{PROVIDER_ID}:{}",
                    file.path, fact.line
                ),
                kind: "CONFIGURES".into(),
                source: format!("file:{}", file.path),
                target: Some(id),
                generation_id: String::new(),
                evidence: vec![evidence],
            });
        }
    }
    output
}
