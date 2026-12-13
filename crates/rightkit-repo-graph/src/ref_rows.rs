//! Raw reference rows (`refs`) for Rust, TypeScript and Python (Blueprint work order 02.6, and the
//! lookup half of 02.1).
//!
//! One row per reference a file makes by name: a call, a path segment, a type position or an
//! import. The rows let a change re-resolve only the files whose references name a changed name,
//! without re-parsing any other file. Extraction is lexical and bounded; it never decides a target,
//! only records the name, qualifier, kind and position. A reference that stays unbound is kept
//! with `resolved = 0` and listed as a gap.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use rightkit_db::rusqlite::{self, params, Connection};

/// Rows kept per file, so one generated file cannot dominate the table.
pub const MAX_REFS_PER_FILE: usize = 20_000;

/// The `generation_id` every `refs` row carries. A refresh stamps rewritten rows with the new
/// revision of the generation, so a per-revision stamp would leave a file's older rows and its
/// lookups under different ids; the table holds one live set instead, replaced per file.
pub const LIVE_GENERATION: &str = "live";

/// What one file's delta writes to `refs`: its raw rows, and the names of the calls and paths the
/// resolver bound to a target (those rows are stored `resolved = 1`).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RefUpdate {
    pub rows: Vec<RefRow>,
    pub resolved_names: BTreeSet<String>,
}

/// One raw reference. `kind` is `call`, `path`, `type` or `import`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefRow {
    pub file_path: String,
    pub name: String,
    pub qualifier: Option<String>,
    pub kind: &'static str,
    pub start_byte: usize,
    pub line: usize,
}

/// `RefRow` as stored in a refresh's saved progress: `kind` is one of the four names it takes.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredRefRow {
    file_path: String,
    name: String,
    qualifier: Option<String>,
    kind: String,
    start_byte: usize,
    line: usize,
}

impl serde::Serialize for RefRow {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        StoredRefRow::from(self.clone()).serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for RefRow {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = StoredRefRow::deserialize(deserializer)?;
        RefRow::try_from(stored).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<StoredRefRow> for RefRow {
    type Error = String;

    fn try_from(row: StoredRefRow) -> Result<Self, String> {
        let kind = ["call", "path", "type", "import"]
            .into_iter()
            .find(|kind| *kind == row.kind)
            .ok_or_else(|| format!("unknown reference kind {}", row.kind))?;
        Ok(RefRow {
            file_path: row.file_path,
            name: row.name,
            qualifier: row.qualifier,
            kind,
            start_byte: row.start_byte,
            line: row.line,
        })
    }
}

impl From<RefRow> for StoredRefRow {
    fn from(row: RefRow) -> Self {
        StoredRefRow {
            file_path: row.file_path,
            name: row.name,
            qualifier: row.qualifier,
            kind: row.kind.to_owned(),
            start_byte: row.start_byte,
            line: row.line,
        }
    }
}

static CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:([A-Za-z_][\w]*(?:(?:::|\.)[A-Za-z_][\w]*)*)(?:::|\.))?([A-Za-z_][\w]*)\s*(?:::<[^>]*>)?\(")
        .expect("call reference pattern")
});
static TYPE_POSITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?::|->|\bas\b|\bimpl\b|\bfor\b|\bextends\b|\bimplements\b)\s*&?\s*(?:mut\s+)?([A-Z][\w]*)")
        .expect("type reference pattern")
});
static RUST_USE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:pub(?:\s*\([^)]*\))?\s+)?use\s+([^;]+);").expect("use pattern")
});
static TS_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^\s*(?:import|export)\s+(?:type\s+)?(?:(.+?)\s+from\s+)?['"]([^'"]+)['"]"#)
        .expect("import pattern")
});
static PY_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:from\s+([\w.]+)\s+import\s+(.+)|import\s+([\w.]+))")
        .expect("python import pattern")
});
static IDENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z_][\w]*").expect("identifier pattern"));

const KEYWORDS: &[&str] = &[
    "if", "else", "for", "while", "loop", "match", "return", "fn", "function", "def", "class",
    "in", "let", "const", "var", "use", "pub", "mod", "impl", "struct", "enum", "trait", "type",
    "new", "await", "async", "yield", "lambda", "not", "and", "or", "is", "with", "as", "catch",
    "switch", "case", "throw", "typeof", "self", "Self", "super", "crate", "None", "True", "False",
    "print",
];

fn language_of(path: &str) -> Option<&'static str> {
    match path.rsplit('.').next()? {
        "rs" => Some("rust"),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Some("typescript"),
        "py" => Some("python"),
        _ => None,
    }
}

/// Extract the raw references of one file. Other languages yield no rows (they keep the heuristic
/// ranks of the language tables).
pub fn extract_refs(path: &str, text: &str) -> Vec<RefRow> {
    let Some(language) = language_of(path) else {
        return Vec::new();
    };
    let mut rows: Vec<RefRow> = Vec::new();
    let mut offset = 0usize;
    'lines: for (index, line) in text.lines().enumerate() {
        let line_start = offset;
        offset += line.len() + 1;
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") || trimmed.starts_with('#') && language != "rust" {
            continue;
        }
        let mut push = |name: &str, qualifier: Option<String>, kind: &'static str, at: usize| {
            if name.len() > 1 && !KEYWORDS.contains(&name) {
                rows.push(RefRow {
                    file_path: path.to_owned(),
                    name: name.to_owned(),
                    qualifier,
                    kind,
                    start_byte: line_start + at,
                    line: index + 1,
                });
            }
        };
        match language {
            "rust" => {
                if let Some(captures) = RUST_USE.captures(line) {
                    for found in IDENT.find_iter(captures.get(1).map_or("", |m| m.as_str())) {
                        push(found.as_str(), None, "import", found.start());
                    }
                    continue;
                }
            }
            "typescript" => {
                if let Some(captures) = TS_IMPORT.captures(line) {
                    let clause = captures.get(1).map_or("", |m| m.as_str());
                    let specifier = captures.get(2).map(|m| m.as_str().to_owned());
                    for found in IDENT.find_iter(clause) {
                        push(found.as_str(), specifier.clone(), "import", found.start());
                    }
                    continue;
                }
            }
            _ => {
                if let Some(captures) = PY_IMPORT.captures(line) {
                    if let Some(names) = captures.get(2) {
                        let module = captures.get(1).map(|m| m.as_str().to_owned());
                        for found in IDENT.find_iter(names.as_str()) {
                            push(found.as_str(), module.clone(), "import", found.start());
                        }
                    }
                    continue;
                }
            }
        }
        for captures in CALL.captures_iter(line) {
            let Some(name) = captures.get(2) else {
                continue;
            };
            let qualifier = captures.get(1).map(|m| m.as_str().to_owned());
            let kind = if qualifier.is_some() { "path" } else { "call" };
            push(name.as_str(), qualifier, kind, name.start());
        }
        for captures in TYPE_POSITION.captures_iter(line) {
            if let Some(name) = captures.get(1) {
                push(name.as_str(), None, "type", name.start());
            }
        }
        if rows.len() >= MAX_REFS_PER_FILE {
            break 'lines;
        }
    }
    rows.truncate(MAX_REFS_PER_FILE);
    rows
}

/// Replace the rows of one file in the generation, inside the caller's transaction.
pub fn replace_refs(
    connection: &Connection,
    generation_id: &str,
    path: &str,
    rows: &[RefRow],
) -> rusqlite::Result<usize> {
    connection.execute(
        "DELETE FROM refs WHERE generation_id = ?1 AND file_path = ?2",
        params![generation_id, path],
    )?;
    let mut insert = connection.prepare_cached(
        "INSERT INTO refs(file_path,name,qualifier,kind,start_byte,line,resolved,generation_id) \
         VALUES (?1,?2,?3,?4,?5,?6,0,?7)",
    )?;
    for row in rows {
        insert.execute(params![
            row.file_path,
            row.name,
            row.qualifier,
            row.kind,
            row.start_byte as i64,
            row.line as i64,
            generation_id
        ])?;
    }
    Ok(rows.len())
}

/// Replace a file's `refs` rows with `update` inside the caller's transaction, marking the rows
/// whose name the resolver bound.
pub fn apply_ref_update(
    connection: &Connection,
    path: &str,
    update: &RefUpdate,
) -> rusqlite::Result<()> {
    replace_refs(connection, LIVE_GENERATION, path, &update.rows)?;
    let mut mark = connection.prepare_cached(
        "UPDATE refs SET resolved = 1 WHERE generation_id = ?1 AND file_path = ?2          AND name = ?3 AND kind IN ('call','path')",
    )?;
    for name in &update.resolved_names {
        mark.execute(params![LIVE_GENERATION, path, name])?;
    }
    Ok(())
}

/// Drop a deleted or renamed-away file's `refs` rows.
pub fn delete_file_refs(connection: &Connection, path: &str) -> rusqlite::Result<()> {
    connection.execute(
        "DELETE FROM refs WHERE generation_id = ?1 AND file_path = ?2",
        params![LIVE_GENERATION, path],
    )?;
    Ok(())
}

/// Files whose raw references name any of `names`. Read-only; uses `idx_refs_name`.
pub fn files_naming(
    connection: &Connection,
    generation_id: &str,
    names: &BTreeSet<String>,
) -> rusqlite::Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    let mut statement = connection.prepare_cached(
        "SELECT DISTINCT file_path FROM refs WHERE generation_id = ?1 AND name = ?2",
    )?;
    for name in names {
        let mut rows = statement.query(params![generation_id, name])?;
        while let Some(row) = rows.next()? {
            files.insert(row.get::<_, String>(0)?);
        }
    }
    Ok(files)
}

/// Count of references still unresolved by name, for the certificate's "unresolved references
/// that could name the symbol" field.
pub fn unresolved_named(
    connection: &Connection,
    generation_id: &str,
    name: &str,
) -> rusqlite::Result<u64> {
    connection.query_row(
        "SELECT COUNT(*) FROM refs WHERE generation_id = ?1 AND resolved = 0 AND name = ?2",
        params![generation_id, name],
        |row| row.get::<_, i64>(0).map(|count| count.max(0) as u64),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_refs_cover_calls_paths_types_and_imports() {
        let text = "use crate::store::open;\nfn run(x: Widget) -> Thing {\n    helper(x);\n    util::build(x)\n}\n";
        let rows = extract_refs("a.rs", text);
        let has = |name: &str, kind: &str| rows.iter().any(|r| r.name == name && r.kind == kind);
        assert!(has("open", "import"));
        assert!(has("helper", "call"));
        assert!(has("build", "path"));
        assert!(has("Widget", "type"));
        assert!(has("Thing", "type"));
    }

    #[test]
    fn python_and_typescript_imports_are_recorded() {
        let py = extract_refs("a.py", "from pkg.mod import alpha, beta\nalpha(1)\n");
        assert!(py.iter().any(|r| r.name == "beta" && r.kind == "import"));
        assert!(py.iter().any(|r| r.name == "alpha" && r.kind == "call"));
        let ts = extract_refs(
            "a.ts",
            "import { Foo } from './foo';\nnew Foo();\nrun(1);\n",
        );
        assert!(ts.iter().any(|r| r.name == "Foo" && r.kind == "import"));
        assert!(ts.iter().any(|r| r.name == "run" && r.kind == "call"));
    }

    #[test]
    fn other_languages_yield_no_rows() {
        assert!(extract_refs("a.go", "func main() { run() }").is_empty());
    }
}
