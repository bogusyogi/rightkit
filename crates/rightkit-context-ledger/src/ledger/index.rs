//! Generation-bound structural nodes, safe Unicode query processing, and Ledger-local FTS.

use super::{limits::WorkBudget, outline::build_outline_from_ast, LedgerDb};
use comrak::{nodes::NodeValue, parse_document, Arena, Options};
use rightkit_db::rusqlite::{self, Transaction};
use rightkit_fs::digest::sha256_bytes;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use unicode_normalization::UnicodeNormalization;

pub const PROJECTION_SCHEMA_VERSION: &str = "ledger.projection.v5";
pub const FTS_SCHEMA_VERSION: &str = "ledger.fts5.v1";
pub const TOKENIZER_ID: &str = "fts5-unicode61+identifier-cjk-ngrams-v1";
pub const QUERY_NORMALIZER_VERSION: &str = "nfkc-casefold-identifiers-v1";

#[derive(Clone, Debug)]
pub struct IndexDocumentInput<'a> {
    pub doc_id: &'a str,
    pub path: &'a str,
    pub title: &'a str,
    pub markdown: &'a str,
    pub content_hash: &'a str,
    pub source_revision: &'a str,
    pub generation: i64,
    pub parser_version: &'a str,
}

/// Exact `ledger_node_fts` rows of one document.
#[derive(Clone, Copy, Debug)]
struct FtsDocumentRows {
    count: i64,
    min_rowid: i64,
    max_rowid: i64,
}

/// Rows between budget checks while streaming `ledger_node_fts`.
const FTS_SCAN_CHECK_INTERVAL: usize = 1024;

/// Exact FTS row count and rowid bounds per document, aggregated in Rust from
/// one streaming scan. `doc_id` is UNINDEXED, so every per-document FTS lookup
/// is a full virtual-table scan; this pays that scan once. The scan checks the
/// work budget between rows, and memory is charged per distinct document, never
/// per node.
#[derive(Debug)]
pub struct FtsDocumentSummary {
    documents: HashMap<String, FtsDocumentRows>,
}

impl FtsDocumentSummary {
    fn load(tx: &Transaction<'_>, budget: &WorkBudget) -> Result<Self, String> {
        // Key, value, and a conservative allowance for hash table growth.
        let entry_overhead = 2 * std::mem::size_of::<(String, FtsDocumentRows)>() + 1;
        let mut statement = tx
            .prepare("SELECT doc_id, rowid FROM ledger_node_fts")
            .map_err(|error| error.to_string())?;
        let mut cursor = statement.query([]).map_err(|error| error.to_string())?;
        let mut documents = HashMap::<String, FtsDocumentRows>::new();
        let mut visited = 0usize;
        while let Some(row) = cursor.next().map_err(|error| error.to_string())? {
            if visited.is_multiple_of(FTS_SCAN_CHECK_INTERVAL) {
                budget.check()?;
            }
            visited = visited.saturating_add(1);
            // A NULL doc_id can never match `doc_id=?`, so it has no owner.
            let value = row.get_ref(0).map_err(|error| error.to_string())?;
            let Some(doc_id) = value.as_str_or_null().map_err(|error| error.to_string())? else {
                continue;
            };
            let rowid: i64 = row.get(1).map_err(|error| error.to_string())?;
            if let Some(rows) = documents.get_mut(doc_id) {
                rows.count = rows.count.saturating_add(1);
                rows.min_rowid = rows.min_rowid.min(rowid);
                rows.max_rowid = rows.max_rowid.max(rowid);
                continue;
            }
            budget.charge_bytes(doc_id.len().saturating_add(entry_overhead))?;
            let exhausted = || "ledger_source_byte_budget_exhausted".to_owned();
            documents.try_reserve(1).map_err(|_| exhausted())?;
            let mut owned = String::new();
            owned
                .try_reserve_exact(doc_id.len())
                .map_err(|_| exhausted())?;
            owned.push_str(doc_id);
            documents.insert(
                owned,
                FtsDocumentRows {
                    count: 1,
                    min_rowid: rowid,
                    max_rowid: rowid,
                },
            );
        }
        Ok(Self { documents })
    }
}

/// A summary kept on one writer connection between clean syncs. It is only
/// reusable while no other connection has committed (`data_version`) and this
/// connection has changed no row (`total_changes`) since it was published.
#[derive(Debug)]
pub struct FtsSummaryCache {
    data_version: i64,
    total_changes: i64,
    summary: FtsDocumentSummary,
}

fn connection_stamp(tx: &Transaction<'_>) -> rusqlite::Result<(i64, i64)> {
    let data_version = tx.query_row("PRAGMA main.data_version", [], |row| row.get(0))?;
    let total_changes = tx.query_row("SELECT total_changes()", [], |row| row.get(0))?;
    Ok((data_version, total_changes))
}

/// FTS knowledge of one sync transaction. The summary is loaded by
/// `ensure_summary` before the first FTS mutation, and a document replaced by
/// this sync is tracked as dirty: its summary row is stale, so later visits use
/// direct exact SQL, as does any visit while no summary is loaded.
#[derive(Debug)]
pub struct FtsSyncState {
    data_version: i64,
    summary: Option<FtsDocumentSummary>,
    dirty: BTreeSet<String>,
}

impl FtsSyncState {
    /// Call inside the sync transaction after its first read and before any
    /// write. A previous summary is kept only when both stamps still match.
    pub fn begin(
        tx: &Transaction<'_>,
        previous: Option<FtsSummaryCache>,
    ) -> rusqlite::Result<Self> {
        let (data_version, total_changes) = connection_stamp(tx)?;
        let summary = previous
            .filter(|cache| {
                cache.data_version == data_version && cache.total_changes == total_changes
            })
            .map(|cache| cache.summary);
        Ok(Self {
            data_version,
            summary,
            dirty: BTreeSet::new(),
        })
    }

    /// Call after the sync's last write, immediately before commit. Yields a
    /// cache to publish after a successful commit, only when this sync left
    /// every FTS row untouched and no other connection committed meanwhile.
    pub fn finish(self, tx: &Transaction<'_>) -> rusqlite::Result<Option<FtsSummaryCache>> {
        let Some(summary) = self.summary else {
            return Ok(None);
        };
        if !self.dirty.is_empty() {
            return Ok(None);
        }
        let (data_version, total_changes) = connection_stamp(tx)?;
        Ok(
            (data_version == self.data_version).then_some(FtsSummaryCache {
                data_version,
                total_changes,
                summary,
            }),
        )
    }

    /// Loads the summary unless a still-valid cached one is present. Call after
    /// `begin` and before any write, only when the sync visits documents.
    /// Budget errors (`ledger_*`) are returned unchanged.
    pub fn ensure_summary(
        &mut self,
        tx: &Transaction<'_>,
        budget: &WorkBudget,
    ) -> Result<(), String> {
        if self.summary.is_none() {
            self.summary = Some(FtsDocumentSummary::load(tx, budget)?);
        }
        Ok(())
    }

    fn document_row_count(&mut self, tx: &Transaction<'_>, doc_id: &str) -> rusqlite::Result<i64> {
        if !self.dirty.contains(doc_id) {
            if let Some(summary) = &self.summary {
                return Ok(summary.documents.get(doc_id).map_or(0, |rows| rows.count));
            }
        }
        tx.query_row(
            "SELECT COUNT(*) FROM ledger_node_fts WHERE doc_id=?1",
            [doc_id],
            |row| row.get(0),
        )
    }

    fn delete_document_rows(&mut self, tx: &Transaction<'_>, doc_id: &str) -> rusqlite::Result<()> {
        let summarized = match &self.summary {
            Some(summary) if !self.dirty.contains(doc_id) => {
                Some(summary.documents.get(doc_id).copied())
            }
            _ => None,
        };
        match summarized {
            // Rowids need not be contiguous; the doc_id predicate keeps any
            // neighbouring document's rows and the bounds cover stale extras.
            Some(Some(rows)) => {
                tx.execute(
                    "DELETE FROM ledger_node_fts WHERE rowid BETWEEN ?1 AND ?2 AND doc_id=?3",
                    rusqlite::params![rows.min_rowid, rows.max_rowid, doc_id],
                )?;
            }
            Some(None) => {}
            None => {
                tx.execute("DELETE FROM ledger_node_fts WHERE doc_id=?1", [doc_id])?;
            }
        }
        self.dirty.insert(doc_id.to_owned());
        Ok(())
    }
}

/// Returns whether the bounded manifest record was stored for this
/// publication — `Ok(false)` means the document's nodes exceeded the manifest
/// byte budget, so the index is published without manifest history.
pub fn replace_document_index_tx(
    tx: &Transaction<'_>,
    input: &IndexDocumentInput<'_>,
) -> rusqlite::Result<bool> {
    replace_document_index_inner(tx, input, None)
}

/// Sync-path replacement: FTS rows are found through the sync's exact summary.
pub fn replace_synced_document_index_tx(
    tx: &Transaction<'_>,
    input: &IndexDocumentInput<'_>,
    fts: &mut FtsSyncState,
) -> rusqlite::Result<bool> {
    replace_document_index_inner(tx, input, Some(fts))
}

fn replace_document_index_inner(
    tx: &Transaction<'_>,
    input: &IndexDocumentInput<'_>,
    fts: Option<&mut FtsSyncState>,
) -> rusqlite::Result<bool> {
    tx.execute(
        "DELETE FROM ledger_index_publications WHERE doc_id=?1",
        [input.doc_id],
    )?;
    match fts {
        Some(fts) => fts.delete_document_rows(tx, input.doc_id)?,
        None => {
            tx.execute(
                "DELETE FROM ledger_node_fts WHERE doc_id=?1",
                [input.doc_id],
            )?;
        }
    }
    tx.execute(
        "DELETE FROM ledger_query_alias_evidence WHERE doc_id=?1",
        [input.doc_id],
    )?;
    tx.execute(
        "DELETE FROM ledger_query_aliases WHERE doc_id=?1",
        [input.doc_id],
    )?;
    tx.execute("DELETE FROM ledger_nodes WHERE doc_id=?1", [input.doc_id])?;

    let arena = Arena::new();
    let mut options = Options::default();
    options.extension.front_matter_delimiter = Some("---".to_owned());
    options.extension.table = true;
    options.extension.strikethrough = true;
    options.extension.tasklist = true;
    options.extension.autolink = true;
    options.extension.footnotes = true;
    options.render.sourcepos = true;
    let root = parse_document(&arena, input.markdown, &options);
    // One AST supplies all section, block, and link projections.
    // Presentation pagination must never truncate the internal index.
    let outline = build_outline_from_ast(
        &format!("doc://repo/worktree/{}", input.path),
        input.markdown,
        root,
        usize::MAX,
        None,
    )
    .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    let mut anchor_to_node = BTreeMap::<String, String>::new();
    let mut identity_collisions = BTreeMap::<String, usize>::new();
    for (ordinal, section) in outline.sections.iter().enumerate() {
        let parent_id = section
            .parent_anchor_id
            .as_ref()
            .and_then(|anchor| anchor_to_node.get(anchor))
            .cloned();
        let node_kind = match section.heading.as_str() {
            "_frontmatter" => "frontmatter",
            "preamble" => "preamble",
            _ => "section",
        };
        let collision = next_collision_ordinal(
            &mut identity_collisions,
            parent_id.as_deref(),
            node_kind,
            &section.span_hash,
        );
        let node_id = stable_node_id(
            input.doc_id,
            parent_id.as_deref(),
            node_kind,
            &section.span_hash,
            collision,
        );
        anchor_to_node.insert(section.anchor_id.clone(), node_id.clone());
        let body = &input.markdown[section.start_byte..section.end_byte];
        let heading_path = section.breadcrumb.join(" > ");
        let aliases = identifier_aliases(&format!(
            "{} {} {} {} {}",
            input.path, input.title, section.heading, heading_path, body
        ))
        .join(" ");
        tx.execute(
            "INSERT INTO ledger_nodes (
                doc_id,node_id,anchor_id,parent_id,ordinal,node_kind,heading_path,heading,
                source_start_byte,source_end_byte,span_hash,searchable_text,parser_version,
                projection_schema_version,fts_schema_version,tokenizer_id,
                query_normalizer_version,source_revision,ledger_generation
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",
            rusqlite::params![
                input.doc_id,
                node_id,
                section.anchor_id,
                parent_id,
                ordinal as i64,
                node_kind,
                heading_path,
                section.heading,
                section.start_byte as i64,
                section.end_byte as i64,
                section.span_hash,
                body,
                input.parser_version,
                PROJECTION_SCHEMA_VERSION,
                FTS_SCHEMA_VERSION,
                TOKENIZER_ID,
                QUERY_NORMALIZER_VERSION,
                input.source_revision,
                input.generation,
            ],
        )?;
        tx.execute(
            "INSERT INTO ledger_node_fts(doc_id,node_id,path,title,heading,body,identifier_aliases)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            rusqlite::params![
                input.doc_id,
                node_id,
                input.path,
                input.title,
                section.heading,
                body,
                aliases,
            ],
        )?;
        super::query_alias::replace_node_aliases_tx(
            crate::ledger::query_alias::ReplaceNodeAliasesTxArgs {
                tx,
                doc_id: input.doc_id,
                node_id: &node_id,
                anchor_id: &section.anchor_id,
                body,
                section_start_byte: section.start_byte,
                source_revision: input.source_revision,
                span_hash: &section.span_hash,
                generation: input.generation,
            },
        )?;
    }
    let line_starts = source_line_starts(input.markdown);
    let mut block_ordinal = outline.sections.len();
    let mut block_parents = BTreeMap::<usize, String>::new();
    // Sections in start order, so each block finds its container by search, not by a scan.
    let mut sections_by_start: Vec<_> = outline.sections.iter().collect();
    sections_by_start.sort_by_key(|section| section.start_byte);
    for node in root.descendants() {
        let data = node.data();
        let Some(node_kind) = ast_node_kind(&data.value) else {
            continue;
        };
        let Some((start, end)) = source_range(
            input.markdown,
            &line_starts,
            data.sourcepos.start.line,
            data.sourcepos.start.column,
            data.sourcepos.end.line,
            data.sourcepos.end.column,
        ) else {
            continue;
        };
        let body = &input.markdown[start..end];
        if body.trim().is_empty() {
            continue;
        }
        let starts_before =
            sections_by_start.partition_point(|section| section.start_byte <= start);
        let containing_section = sections_by_start[..starts_before]
            .iter()
            .rev()
            .find(|section| end <= section.end_byte)
            .copied();
        // Every emitted navigation anchor must be accepted by the canonical section reader.
        // Blocks outside a reader-visible section are not safe candidates and stay unindexed.
        let Some(containing_section) = containing_section else {
            continue;
        };
        let parent_id = node
            .ancestors()
            .skip(1)
            .find_map(|ancestor| block_parents.get(&(ancestor as *const _ as usize)).cloned())
            .or_else(|| anchor_to_node.get(&containing_section.anchor_id).cloned());
        let heading_path = containing_section.breadcrumb.join(" > ");
        let span_hash = sha256_bytes(body.as_bytes());
        let collision = next_collision_ordinal(
            &mut identity_collisions,
            parent_id.as_deref(),
            node_kind,
            &span_hash,
        );
        let node_id = stable_node_id(
            input.doc_id,
            parent_id.as_deref(),
            node_kind,
            &span_hash,
            collision,
        );
        let aliases = identifier_aliases(body).join(" ");
        tx.execute(
            "INSERT INTO ledger_nodes (
                doc_id,node_id,anchor_id,parent_id,ordinal,node_kind,heading_path,heading,
                source_start_byte,source_end_byte,span_hash,searchable_text,parser_version,
                projection_schema_version,fts_schema_version,tokenizer_id,
                query_normalizer_version,source_revision,ledger_generation
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,'',?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            rusqlite::params![
                input.doc_id,
                node_id,
                containing_section.anchor_id,
                parent_id,
                block_ordinal as i64,
                node_kind,
                heading_path,
                start as i64,
                end as i64,
                span_hash,
                body,
                input.parser_version,
                PROJECTION_SCHEMA_VERSION,
                FTS_SCHEMA_VERSION,
                TOKENIZER_ID,
                QUERY_NORMALIZER_VERSION,
                input.source_revision,
                input.generation,
            ],
        )?;
        tx.execute(
            "INSERT INTO ledger_node_fts(doc_id,node_id,path,title,heading,body,identifier_aliases)
             VALUES (?1,?2,?3,?4,'',?5,?6)",
            rusqlite::params![
                input.doc_id,
                node_id,
                input.path,
                input.title,
                body,
                aliases
            ],
        )?;
        block_parents.insert(node as *const _ as usize, node_id.clone());
        block_ordinal += 1;
    }
    // Empty Markdown still receives a source-bound root node.
    if outline.sections.is_empty() {
        let span_hash = sha256_bytes(input.markdown.as_bytes());
        let node_id = stable_node_id(input.doc_id, None, "document", &span_hash, 0);
        let aliases = identifier_aliases(&format!("{} {}", input.path, input.title)).join(" ");
        tx.execute(
            "INSERT INTO ledger_nodes (doc_id,node_id,anchor_id,parent_id,ordinal,node_kind,heading_path,heading,source_start_byte,source_end_byte,span_hash,searchable_text,parser_version,projection_schema_version,fts_schema_version,tokenizer_id,query_normalizer_version,source_revision,ledger_generation)
             VALUES (?1,?2,'document',NULL,0,'document','',?3,0,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            rusqlite::params![input.doc_id,node_id,input.title,input.markdown.len() as i64,span_hash,input.markdown,input.parser_version,PROJECTION_SCHEMA_VERSION,FTS_SCHEMA_VERSION,TOKENIZER_ID,QUERY_NORMALIZER_VERSION,input.source_revision,input.generation],
        )?;
        tx.execute(
            "INSERT INTO ledger_node_fts(doc_id,node_id,path,title,heading,body,identifier_aliases) VALUES (?1,?2,?3,?4,?4,?5,?6)",
            rusqlite::params![input.doc_id,node_id,input.path,input.title,input.markdown,aliases],
        )?;
    }
    let node_count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM ledger_nodes WHERE doc_id=?1",
        [input.doc_id],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO ledger_index_publications (
            doc_id,content_hash,node_count,parser_version,projection_schema_version,
            fts_schema_version,tokenizer_id,query_normalizer_version,source_revision,
            ledger_generation
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        rusqlite::params![
            input.doc_id,
            input.content_hash,
            node_count,
            input.parser_version,
            PROJECTION_SCHEMA_VERSION,
            FTS_SCHEMA_VERSION,
            TOKENIZER_ID,
            QUERY_NORMALIZER_VERSION,
            input.source_revision,
            input.generation,
        ],
    )?;
    super::link_projection::replace_link_projection_from_ast_tx(
        tx,
        input.doc_id,
        input.path,
        input.markdown,
        input.source_revision,
        input.generation,
        root,
    )?;
    super::diagnostics::record_manifest_tx(tx, input.doc_id)
}

pub fn advance_unchanged_generation_tx(
    tx: &Transaction<'_>,
    doc_id: &str,
    source_revision: &str,
    generation: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "UPDATE ledger_nodes SET source_revision=?1, ledger_generation=?2 WHERE doc_id=?3",
        rusqlite::params![source_revision, generation, doc_id],
    )?;
    tx.execute(
        "UPDATE ledger_index_publications
         SET source_revision=?1, ledger_generation=?2 WHERE doc_id=?3",
        rusqlite::params![source_revision, generation, doc_id],
    )?;
    tx.execute(
        "UPDATE ledger_query_aliases SET source_revision=?1, ledger_generation=?2
         WHERE doc_id=?3",
        rusqlite::params![source_revision, generation, doc_id],
    )?;
    tx.execute(
        "UPDATE ledger_link_targets SET source_revision=?1, ledger_generation=?2
         WHERE source_doc_id=?3",
        rusqlite::params![source_revision, generation, doc_id],
    )?;
    Ok(())
}

pub fn document_index_is_current_tx(
    tx: &Transaction<'_>,
    doc_id: &str,
    parser_version: &str,
    content_hash: &str,
    fts: &mut FtsSyncState,
) -> rusqlite::Result<bool> {
    // Exact FTS rows of this document; the summary replaces a per-document scan
    // of the whole UNINDEXED-doc_id FTS table.
    let fts_rows = fts.document_row_count(tx, doc_id)?;
    tx.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM ledger_index_publications publication
             WHERE publication.doc_id=?1
               AND publication.node_count > 0
               AND publication.parser_version=?2
               AND publication.projection_schema_version=?3
               AND publication.fts_schema_version=?4
               AND publication.tokenizer_id=?5
               AND publication.query_normalizer_version=?6
               AND publication.content_hash=?7
               AND publication.node_count=(
                   SELECT COUNT(*) FROM ledger_nodes node WHERE node.doc_id=?1
               )
               AND publication.node_count=?8
         )",
        rusqlite::params![
            doc_id,
            parser_version,
            PROJECTION_SCHEMA_VERSION,
            FTS_SCHEMA_VERSION,
            TOKENIZER_ID,
            QUERY_NORMALIZER_VERSION,
            content_hash,
            fts_rows,
        ],
        |row| row.get(0),
    )
}

#[derive(Clone, Debug)]
pub struct FtsHitRow {
    pub doc_id: String,
    pub node_id: String,
    pub repository_root: String,
    pub path: String,
    pub expected_hash: String,
    pub anchor_id: String,
    pub generation: i64,
    pub score: f32,
}

pub fn recall_fts(
    db: &LedgerDb,
    query: &str,
    root: Option<&str>,
    k: usize,
) -> Result<(String, Vec<FtsHitRow>), String> {
    let normalized = normalize_query(query);
    let terms = query_terms(query);
    if terms.is_empty() || k == 0 {
        return Ok((normalized, Vec::new()));
    }
    let match_query = terms
        .iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    let conn = db.lock();
    let mut statement = conn
        .prepare(
            "SELECT artifact.doc_id, fts.node_id, artifact.repository_root, artifact.path,
                    artifact.content_hash, node.anchor_id, artifact.index_generation,
                    -bm25(ledger_node_fts, 0.0, 0.0, 8.0, 6.0, 5.0, 1.0, 4.0) AS score
             FROM ledger_node_fts fts
             JOIN ledger_nodes node ON node.doc_id=fts.doc_id AND node.node_id=fts.node_id
             JOIN ledger_doc_artifacts artifact ON artifact.doc_id=fts.doc_id
             WHERE ledger_node_fts MATCH ?1
               AND artifact.lifecycle_state='active'
               AND artifact.sensitivity='normal'
               AND node.ledger_generation=artifact.index_generation
               AND node.source_revision=artifact.revision
               AND (?3 IS NULL OR artifact.repository_root=?3)
             ORDER BY score DESC, artifact.doc_id, node.ordinal
             LIMIT ?2",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(
            rusqlite::params![match_query, (k.saturating_mul(8)).max(k) as i64, root],
            |row| {
                Ok(FtsHitRow {
                    doc_id: row.get(0)?,
                    node_id: row.get(1)?,
                    repository_root: row.get(2)?,
                    path: row.get(3)?,
                    expected_hash: row.get(4)?,
                    anchor_id: row.get(5)?,
                    generation: row.get(6)?,
                    score: row.get::<_, f64>(7)? as f32,
                })
            },
        )
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    Ok((normalized, rows))
}

pub fn normalize_query(query: &str) -> String {
    query
        .nfkc()
        .flat_map(char::to_lowercase)
        .collect::<String>()
}

pub fn query_terms(query: &str) -> Vec<String> {
    let compatibility_normalized = query.nfkc().collect::<String>();
    identifier_aliases(&compatibility_normalized)
}

fn identifier_aliases(value: &str) -> Vec<String> {
    let mut output = BTreeSet::new();
    for token in value.split_whitespace() {
        let trimmed = token.trim_matches(|character: char| {
            character.is_ascii_punctuation() && !matches!(character, '_' | '-' | '.' | '/' | ':')
        });
        if trimmed.is_empty() {
            continue;
        }
        output.insert(trimmed.to_owned());
        for component in trimmed.split(|character: char| !character.is_alphanumeric()) {
            add_component_aliases(component, &mut output);
        }
        add_component_aliases(trimmed, &mut output);
    }
    output.into_iter().collect()
}

fn add_component_aliases(component: &str, output: &mut BTreeSet<String>) {
    if component.is_empty() {
        return;
    }
    let folded = component
        .nfkc()
        .flat_map(char::to_lowercase)
        .collect::<String>();
    output.insert(folded.clone());
    let mut start = 0;
    let chars = component.char_indices().collect::<Vec<_>>();
    for index in 1..chars.len() {
        let (_, current) = chars[index];
        let (_, previous) = chars[index - 1];
        let next_is_lower = chars
            .get(index + 1)
            .is_some_and(|(_, next)| next.is_lowercase());
        if current.is_uppercase()
            && (previous.is_lowercase()
                || previous.is_numeric()
                || (previous.is_uppercase() && next_is_lower))
        {
            let end = chars[index].0;
            output.insert(
                component[start..end]
                    .nfkc()
                    .flat_map(char::to_lowercase)
                    .collect(),
            );
            start = end;
        }
    }
    if start > 0 {
        output.insert(
            component[start..]
                .nfkc()
                .flat_map(char::to_lowercase)
                .collect(),
        );
    }
    if !folded.is_ascii() {
        let chars = folded.chars().collect::<Vec<_>>();
        for width in 1..=3.min(chars.len()) {
            for window in chars.windows(width) {
                output.insert(window.iter().collect());
            }
        }
    }
}

fn next_collision_ordinal(
    collisions: &mut BTreeMap<String, usize>,
    parent_id: Option<&str>,
    kind: &str,
    span_hash: &str,
) -> usize {
    let key = format!("{}\0{kind}\0{span_hash}", parent_id.unwrap_or(""));
    let ordinal = collisions.get(&key).copied().unwrap_or(0);
    collisions.insert(key, ordinal + 1);
    ordinal
}

fn stable_node_id(
    doc_id: &str,
    parent_id: Option<&str>,
    kind: &str,
    span_hash: &str,
    collision_ordinal: usize,
) -> String {
    // Source order is not identity. An unrelated insertion before this node
    // leaves the ID unchanged. Only truly indistinguishable same-parent,
    // same-kind, same-span duplicates receive a local collision suffix;
    // inserting another identical duplicate is deliberately an ambiguous
    // relocation case rather than a false stable-identity claim.
    let evidence = if collision_ordinal == 0 {
        format!("{doc_id}\0{}\0{kind}\0{span_hash}", parent_id.unwrap_or(""))
    } else {
        format!(
            "{doc_id}\0{}\0{kind}\0{span_hash}\0duplicate:{collision_ordinal}",
            parent_id.unwrap_or("")
        )
    };
    format!("ledger.node:{}", sha256_bytes(evidence.as_bytes()))
}

/// §18 section-identity unification: the structural span-hash fingerprint is
/// a section's identity; slug/ordinal anchors are resolvable aliases, not
/// identity. The node registry stores that fingerprint as `span_hash` per
/// row; this helper is the one public extraction for callers that must name
/// a section structurally (the read-side anchor form lives in
/// [`crate::ledger::outline`], which resolves `span:<fingerprint>` and bare
/// fingerprints against live bytes).
pub fn section_fingerprint(span_hash: &str) -> &str {
    span_hash
}

fn ast_node_kind(value: &NodeValue) -> Option<&'static str> {
    match value {
        NodeValue::Paragraph => Some("paragraph"),
        NodeValue::CodeBlock(block) if block.fenced => Some("fenced_code"),
        NodeValue::CodeBlock(_) => Some("indented_code"),
        NodeValue::List(_) => Some("list"),
        NodeValue::Item(_) => Some("list_item"),
        NodeValue::BlockQuote | NodeValue::MultilineBlockQuote(_) => Some("blockquote"),
        NodeValue::Table(_) => Some("table"),
        NodeValue::TableRow(_) => Some("table_row"),
        NodeValue::TableCell => Some("table_cell"),
        NodeValue::HtmlBlock(_) => Some("html_block"),
        NodeValue::ThematicBreak => Some("thematic_break"),
        NodeValue::FootnoteDefinition(_) => Some("footnote_definition"),
        NodeValue::Link(_) => Some("link"),
        NodeValue::Image(_) => Some("image"),
        _ => None,
    }
}

fn source_line_starts(markdown: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(markdown.match_indices('\n').map(|(index, _)| index + 1))
        .collect()
}

fn source_range(
    markdown: &str,
    starts: &[usize],
    start_line: usize,
    start_column: usize,
    end_line: usize,
    end_column: usize,
) -> Option<(usize, usize)> {
    if start_line == 0 || end_line == 0 {
        return None;
    }
    let start = starts
        .get(start_line - 1)?
        .saturating_add(start_column.saturating_sub(1))
        .min(markdown.len());
    let line_end = starts.get(end_line).copied().unwrap_or(markdown.len());
    let mut end = starts
        .get(end_line - 1)?
        .saturating_add(end_column)
        .min(line_end)
        .min(markdown.len());
    if start < markdown.len() && !markdown.is_char_boundary(start) {
        return None;
    }
    while end > start && !markdown.is_char_boundary(end) {
        end -= 1;
    }
    (start < end).then_some((start, end))
}
