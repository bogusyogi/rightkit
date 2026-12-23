//! `ledger register|search|outline|read` over the document index.

use crate::cli::{
    LedgerCommand, LedgerOutlineArgs, LedgerReadArgs, LedgerRegisterArgs, LedgerSearchArgs,
};
use crate::modes::{absolute_path, current_dir, print_document, DispatchOutcome};

/// The roots of the repositories the host has enrolled.
pub type EnrolledRoots<'a> = &'a dyn Fn() -> Result<Vec<String>, String>;
use rightkit_context_runtime::ledger::resolve::{self, ResolveError, ResolveRequest};
use rightkit_context_runtime::ledger::{doc_spine, outline, service, LedgerDb};
use rightkit_fs::contain::{open_confined, ConfinedOptions};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

const SCHEMA_LEDGER_REGISTER: &str = "membrane.ledger.register.v1";
const SCHEMA_LEDGER_SEARCH: &str = "membrane.ledger.search.v1";
const SCHEMA_LEDGER_OUTLINE: &str = "membrane.ledger.outline.v1";
const SCHEMA_LEDGER_READ: &str = "membrane.ledger.read.v1";
const MAX_HITS: usize = 100;
const CANDIDATE_POOL: usize = 100;
const POOL_MULTIPLIER: usize = 8;

pub fn run(command: &LedgerCommand, roots: EnrolledRoots<'_>) -> DispatchOutcome {
    match command {
        LedgerCommand::Register(args) => register(args),
        LedgerCommand::Search(args) => search(args, roots),
        LedgerCommand::Outline(args) => outline_document(args, roots),
        LedgerCommand::Read(args) => read(args, roots),
    }
}

fn refusal(schema: &str, status: &str, detail: &str) -> DispatchOutcome {
    let mut fields = Map::new();
    fields.insert("status".into(), json!(status));
    fields.insert("detail".into(), json!(detail));
    match print_document(schema, fields) {
        DispatchOutcome::Ok => DispatchOutcome::Exit(crate::EXIT_USER_ERROR),
        other => other,
    }
}

fn is_busy_text(error: &str) -> bool {
    let lowered = error.to_ascii_lowercase();
    lowered.starts_with("ledger_busy") || lowered.contains("database is locked")
}

fn open_index(schema: &str) -> Result<LedgerDb, DispatchOutcome> {
    service::open_cli_reader().map_err(|error| {
        if is_busy_text(&error) {
            refusal(schema, "busy", &error)
        } else {
            DispatchOutcome::NotAvailable(format!(
                "ledger: the document index is not available ({error}); register a repository with `membrane ledger register <root>`"
            ))
        }
    })
}

fn enrolled_root(
    cwd: Option<&Path>,
    verb: &str,
    roots: EnrolledRoots<'_>,
) -> Result<PathBuf, DispatchOutcome> {
    let base = match cwd {
        Some(path) => absolute_path(path),
        None => current_dir(),
    }
    .and_then(|path| {
        path.canonicalize()
            .map_err(|error| format!("resolve {}: {error}", path.display()))
    })
    .map_err(|error| DispatchOutcome::UserError(format!("ledger {verb}: {error}")))?;
    let enrolled =
        roots().map_err(|error| DispatchOutcome::UserError(format!("ledger {verb}: {error}")))?;
    enrolled
        .iter()
        .filter_map(|root| Path::new(root).canonicalize().ok())
        .filter(|root| base.starts_with(root))
        .max_by_key(|root| root.components().count())
        .ok_or_else(|| {
            DispatchOutcome::UserError(format!(
                "ledger {verb}: {} is not inside an enrolled repository; run `membrane init` first",
                base.display()
            ))
        })
}

fn root_text(root: &Path, verb: &str) -> Result<String, DispatchOutcome> {
    root.to_str()
        .map(|text| text.replace('\\', "/"))
        .ok_or_else(|| DispatchOutcome::UserError(format!("ledger {verb}: the root is not UTF-8")))
}

fn register(args: &LedgerRegisterArgs) -> DispatchOutcome {
    let base = match args.cwd.as_deref() {
        Some(path) => absolute_path(path),
        None => current_dir(),
    };
    let root = match base.map(|base| base.join(&args.path)) {
        Ok(root) => root,
        Err(error) => return DispatchOutcome::UserError(format!("ledger register: {error}")),
    };
    let report = match service::register_source(&root) {
        Ok(report) => report,
        Err(error) if is_busy_text(&error) => {
            return refusal(SCHEMA_LEDGER_REGISTER, "busy", &error)
        }
        Err(error) => return DispatchOutcome::UserError(format!("ledger register: {error}")),
    };
    let report = match serde_json::to_value(&report) {
        Ok(report) => report,
        Err(error) => {
            return DispatchOutcome::InternalError(format!("ledger register: {error}"));
        }
    };
    let mut fields = Map::new();
    fields.insert("root".into(), json!(root));
    fields.insert("report".into(), report);
    print_document(SCHEMA_LEDGER_REGISTER, fields)
}

fn in_root(db: &LedgerDb, root: &str, doc_id: &str) -> bool {
    db.lock()
        .query_row(
            "SELECT 1 FROM ledger_doc_artifacts WHERE repository_root=?1 AND doc_id=?2 AND lifecycle_state='active'",
            [root, doc_id],
            |row| row.get::<_, i64>(0),
        )
        .is_ok()
}

fn search(args: &LedgerSearchArgs, roots: EnrolledRoots<'_>) -> DispatchOutcome {
    if args.query.trim().is_empty() {
        return DispatchOutcome::UserError("ledger search: the query is empty".into());
    }
    if args.limit == 0 || args.limit > MAX_HITS {
        return DispatchOutcome::UserError(format!(
            "ledger search: --limit must be 1 to {MAX_HITS}"
        ));
    }
    let root = match enrolled_root(args.cwd.as_deref(), "search", roots) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let root_key = match root_text(&root, "search") {
        Ok(text) => text,
        Err(outcome) => return outcome,
    };
    let db = match open_index(SCHEMA_LEDGER_SEARCH) {
        Ok(db) => db,
        Err(outcome) => return outcome,
    };
    let max_pool = args.limit * POOL_MULTIPLIER;
    let mut pool = if args.literal {
        CANDIDATE_POOL
    } else {
        args.limit
    };
    let candidates = loop {
        let candidates = match doc_spine::recall(&db, &args.query, pool) {
            Ok(hits) => hits,
            Err(error) if is_busy_text(&error) => {
                return refusal(SCHEMA_LEDGER_SEARCH, "busy", &error)
            }
            Err(error) => return DispatchOutcome::UserError(format!("ledger search: {error}")),
        };
        if args.literal
            || candidates.len() < pool
            || pool >= max_pool
            || candidates
                .iter()
                .filter(|hit| in_root(&db, &root_key, &hit.doc_id))
                .count()
                >= args.limit
        {
            break candidates;
        }
        pool = (pool * 2).min(max_pool);
    };
    let mut hits = Vec::new();
    for hit in candidates
        .iter()
        .filter(|hit| in_root(&db, &root_key, &hit.doc_id))
    {
        let mut value = match serde_json::to_value(hit) {
            Ok(value) => value,
            Err(error) => {
                return DispatchOutcome::InternalError(format!("ledger search: {error}"));
            }
        };
        if args.literal {
            let request = ResolveRequest {
                doc_id: Some(hit.doc_id.clone()),
                node_id: hit.node_id.clone(),
                source_ref: hit.source_ref.clone(),
                anchor_id: hit.anchor_id.clone(),
                expected_content_hash: hit.expected_hash.clone(),
                expected_revision: None,
                expected_span_hash: None,
                ledger_generation: hit.ledger_generation,
                continuation_cursor: None,
                max_bytes: resolve::MAX_READ_BYTES,
            };
            let Ok(resolved) = resolve::resolve(&db, &root, &request) else {
                continue;
            };
            let Some(start) = resolved.read.content.find(&args.query) else {
                continue;
            };
            value["lane"] = json!("literal");
            value["literal_range"] = json!([start, start + args.query.len()]);
        }
        hits.push(value);
        if hits.len() == args.limit {
            break;
        }
    }
    let mut fields = Map::new();
    fields.insert("query".into(), json!(args.query));
    fields.insert("literal".into(), json!(args.literal));
    fields.insert("root".into(), json!(root_key));
    fields.insert("hits".into(), Value::Array(hits));
    print_document(SCHEMA_LEDGER_SEARCH, fields)
}

fn confined_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn read_confined(root: &Path, relative: &str) -> Result<String, String> {
    let file = open_confined(root, relative, &ConfinedOptions::read_only())
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take((resolve::MAX_SOURCE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > resolve::MAX_SOURCE_BYTES {
        return Err(format!(
            "the document is larger than {} bytes",
            resolve::MAX_SOURCE_BYTES
        ));
    }
    String::from_utf8(bytes).map_err(|_| "the document is not UTF-8".to_owned())
}

fn outline_document(args: &LedgerOutlineArgs, roots: EnrolledRoots<'_>) -> DispatchOutcome {
    if !confined_relative(&args.path) {
        return DispatchOutcome::UserError(
            "ledger outline: the path must be relative to the root, with no `..`".into(),
        );
    }
    let is_markdown = Path::new(&args.path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
        });
    if !is_markdown {
        return DispatchOutcome::UserError("ledger outline: only Markdown documents".into());
    }
    let root = match enrolled_root(args.cwd.as_deref(), "outline", roots) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let root_key = match root_text(&root, "outline") {
        Ok(text) => text,
        Err(outcome) => return outcome,
    };
    let db = match open_index(SCHEMA_LEDGER_OUTLINE) {
        Ok(db) => db,
        Err(outcome) => return outcome,
    };
    let registered: Result<(String, String), _> = db.lock().query_row(
        "SELECT doc_id, content_hash FROM ledger_doc_artifacts WHERE repository_root=?1 AND path=?2 AND lifecycle_state='active'",
        [root_key.as_str(), args.path.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    );
    let Ok((doc_id, expected_hash)) = registered else {
        return DispatchOutcome::UserError(format!(
            "ledger outline: {} is not a registered document of {}",
            args.path, root_key
        ));
    };
    let markdown = match read_confined(&root, &args.path) {
        Ok(markdown) => markdown,
        Err(error) => {
            return DispatchOutcome::UserError(format!(
                "ledger outline: read {}: {error}",
                args.path
            ));
        }
    };
    let source_ref = format!("ledger://doc/{doc_id}");
    let document = outline::build_outline(&source_ref, &markdown, "comrak");
    let document = match serde_json::to_value(&document) {
        Ok(document) => document,
        Err(error) => return DispatchOutcome::InternalError(format!("ledger outline: {error}")),
    };
    let mut fields = Map::new();
    fields.insert("docId".into(), json!(doc_id));
    fields.insert("path".into(), json!(args.path));
    fields.insert("sourceRef".into(), json!(source_ref));
    fields.insert("expectedHash".into(), json!(expected_hash));
    fields.insert("outline".into(), document);
    print_document(SCHEMA_LEDGER_OUTLINE, fields)
}

fn read(args: &LedgerReadArgs, roots: EnrolledRoots<'_>) -> DispatchOutcome {
    if args.source_ref.trim().is_empty()
        || args.anchor.trim().is_empty()
        || args.expected_hash.trim().is_empty()
    {
        return DispatchOutcome::UserError(
            "ledger read: --source-ref, --anchor and --expected-hash must not be empty".into(),
        );
    }
    if args.max_bytes == 0 || args.max_bytes > resolve::MAX_READ_BYTES {
        return DispatchOutcome::UserError(format!(
            "ledger read: --max-bytes must be 1 to {}",
            resolve::MAX_READ_BYTES
        ));
    }
    let root = match enrolled_root(args.cwd.as_deref(), "read", roots) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let db = match open_index(SCHEMA_LEDGER_READ) {
        Ok(db) => db,
        Err(outcome) => return outcome,
    };
    let request = ResolveRequest {
        doc_id: None,
        node_id: None,
        source_ref: args.source_ref.clone(),
        anchor_id: args.anchor.clone(),
        expected_content_hash: args.expected_hash.clone(),
        expected_revision: None,
        expected_span_hash: None,
        ledger_generation: None,
        continuation_cursor: None,
        max_bytes: args.max_bytes,
    };
    match resolve::resolve(&db, &root, &request) {
        Ok(resolved) => {
            let resolved = match serde_json::to_value(&resolved) {
                Ok(resolved) => resolved,
                Err(error) => {
                    return DispatchOutcome::InternalError(format!("ledger read: {error}"));
                }
            };
            let mut fields = Map::new();
            fields.insert("status".into(), json!("read"));
            fields.insert("sourceRef".into(), json!(args.source_ref));
            fields.insert("result".into(), resolved);
            print_document(SCHEMA_LEDGER_READ, fields)
        }
        Err(ResolveError::Stale) => refusal(
            SCHEMA_LEDGER_READ,
            "stale",
            "the document changed since the pointer was issued; search again",
        ),
        Err(ResolveError::Unavailable) => refusal(
            SCHEMA_LEDGER_READ,
            "busy",
            "the index stayed locked past the 5 second wait; try again",
        ),
        Err(ResolveError::Missing) => refusal(
            SCHEMA_LEDGER_READ,
            "missing",
            "no registered document matches the pointer",
        ),
        Err(ResolveError::Denied) => refusal(
            SCHEMA_LEDGER_READ,
            "denied",
            "the pointer is not for this repository",
        ),
        Err(other) => refusal(SCHEMA_LEDGER_READ, "error", &other.to_string()),
    }
}
