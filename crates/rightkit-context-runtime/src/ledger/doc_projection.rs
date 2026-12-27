//! Machine-local Markdown projections for lexical & structural retrieval.

use super::outline::build_outline;
use super::LedgerDb;
use rightkit_db::rusqlite::{self, Transaction};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProjectionConfig {
    pub max_tokens: usize,
    pub h2_replay_gate: H2ReplayGateReceiptV1,
}

/// Explicit replay evidence required before heading-child projection is enabled.
///
/// New installations remain document/H1-only until frozen replay closes this gate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct H2ReplayGateReceiptV1 {
    pub passed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectionKind {
    Lexical,
    WholeDocument,
    Section,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionProvenanceV1 {
    pub anchor_id: String,
    pub collapsed_to_parent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentProjectionV1 {
    pub kind: ProjectionKind,
    pub content: String,
    pub token_count: usize,
    pub provenance: ProjectionProvenanceV1,
}

/// Regenerable, machine-local projection set for one registered document.
///
/// Replacing this input removes every prior projection belonging to `parent_doc_id` in the same
/// transaction, so reconciliation cannot expose rows from an older source revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentProjectionStoreInputV1 {
    pub parent_doc_id: String,
    pub source_content_hash: String,
    pub source_revision: String,
    pub index_generation: i64,
    pub projections: Vec<DocumentProjectionV1>,
}

pub trait TokenCounter {
    fn count(&self, text: &str) -> usize;
}

impl ProjectionKind {
    fn storage_name(self) -> &'static str {
        match self {
            Self::Lexical => "lexical",
            Self::WholeDocument => "whole_document",
            Self::Section => "section",
        }
    }
}

/// Atomically replace machine-local projections for one document.
///
/// This table is deliberately outside mirrored memory tables: projections are derived from each
/// machine's checkout & are rebuilt by document reconciliation.
pub fn replace_doc_projections(
    db: &LedgerDb,
    input: &DocumentProjectionStoreInputV1,
) -> rusqlite::Result<()> {
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    replace_doc_projections_tx(&tx, input)?;
    tx.commit()
}

pub(crate) fn replace_doc_projections_tx(
    tx: &Transaction<'_>,
    input: &DocumentProjectionStoreInputV1,
) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM ledger_doc_projections WHERE parent_doc_id=?1",
        [&input.parent_doc_id],
    )?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO ledger_doc_projections (
                parent_doc_id, kind, content, token_count, anchor_id, collapsed_to_parent,
                source_content_hash, source_revision, index_generation
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?;
        for projection in &input.projections {
            insert.execute(rusqlite::params![
                input.parent_doc_id,
                projection.kind.storage_name(),
                projection.content,
                projection.token_count as i64,
                projection.provenance.anchor_id,
                projection.provenance.collapsed_to_parent,
                input.source_content_hash,
                input.source_revision,
                input.index_generation,
            ])?;
        }
    }
    Ok(())
}

#[cfg(feature = "llmlingua-onnx")]
impl TokenCounter for tokenizers::Tokenizer {
    fn count(&self, text: &str) -> usize {
        self.encode(text, false)
            .map(|encoding| encoding.len())
            .unwrap_or(usize::MAX)
    }
}

pub fn project_markdown(
    markdown: &str,
    tokenizer: &impl TokenCounter,
    config: ProjectionConfig,
) -> Vec<DocumentProjectionV1> {
    let whole_document_tokens = tokenizer.count(markdown);
    let mut projections = vec![DocumentProjectionV1 {
        kind: ProjectionKind::Lexical,
        content: markdown.to_owned(),
        token_count: whole_document_tokens,
        provenance: ProjectionProvenanceV1 {
            anchor_id: "document".to_owned(),
            collapsed_to_parent: None,
        },
    }];

    if config.max_tokens == 0 || whole_document_tokens <= config.max_tokens {
        projections.push(DocumentProjectionV1 {
            kind: ProjectionKind::WholeDocument,
            content: markdown.to_owned(),
            token_count: whole_document_tokens,
            provenance: ProjectionProvenanceV1 {
                anchor_id: "document".to_owned(),
                collapsed_to_parent: None,
            },
        });
        return projections;
    }

    let outline = build_outline("doc://projection", markdown, "ignored");
    for (index, section) in outline.sections.iter().enumerate() {
        if section.level == 1 {
            projections.extend(cascade_section(
                markdown,
                tokenizer,
                config,
                &outline.sections,
                index,
            ));
        }
    }
    projections
}

fn cascade_section(
    markdown: &str,
    tokenizer: &impl TokenCounter,
    config: ProjectionConfig,
    sections: &[super::outline::DocSectionV1],
    index: usize,
) -> Vec<DocumentProjectionV1> {
    let section = &sections[index];
    let content = &markdown[section.start_byte..section.end_byte];
    let content_tokens = tokenizer.count(content);
    if content_tokens <= config.max_tokens {
        return vec![DocumentProjectionV1 {
            kind: ProjectionKind::Section,
            token_count: content_tokens,
            content: content.to_owned(),
            provenance: ProjectionProvenanceV1 {
                anchor_id: section.anchor_id.clone(),
                collapsed_to_parent: section.parent_anchor_id.clone(),
            },
        }];
    }

    let children = sections
        .iter()
        .enumerate()
        .filter(|(_, candidate)| candidate.parent_anchor_id.as_deref() == Some(&section.anchor_id))
        .collect::<Vec<_>>();
    if config.h2_replay_gate.passed && !children.is_empty() {
        let mut projections = Vec::new();
        let first_child_start = children[0].1.start_byte;
        projections.extend(subdivide_content(
            tokenizer,
            config.max_tokens,
            &markdown[section.start_byte..first_child_start],
            &section.anchor_id,
            None,
        ));
        for (child_index, _) in children {
            projections.extend(cascade_section(
                markdown,
                tokenizer,
                config,
                sections,
                child_index,
            ));
        }
        return projections;
    }

    subdivide_content(
        tokenizer,
        config.max_tokens,
        content,
        &section.anchor_id,
        section.parent_anchor_id.clone(),
    )
}

fn subdivide_content(
    tokenizer: &impl TokenCounter,
    max_tokens: usize,
    content: &str,
    anchor_id: &str,
    collapsed_to_parent: Option<String>,
) -> Vec<DocumentProjectionV1> {
    let blocks = structural_blocks(content);
    let mut chunks = Vec::<String>::new();
    let mut current = String::new();
    for (block, is_fence) in blocks {
        if !current.is_empty() {
            let kept = current.len();
            current.push_str(&block);
            let overflows = tokenizer.count(&current) > max_tokens;
            current.truncate(kept);
            if overflows {
                chunks.push(std::mem::take(&mut current));
            }
        }
        if tokenizer.count(&block) > max_tokens && !is_fence {
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
            }
            chunks.extend(bounded_subdivide(tokenizer, max_tokens, &block));
        } else {
            current.push_str(&block);
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    let chunk_count = chunks.len();
    chunks
        .into_iter()
        .enumerate()
        .filter(|(_, content)| !content.trim().is_empty())
        .map(|(index, content)| DocumentProjectionV1 {
            kind: ProjectionKind::Section,
            token_count: tokenizer.count(&content),
            content,
            provenance: ProjectionProvenanceV1 {
                anchor_id: if chunk_count == 1 {
                    anchor_id.to_owned()
                } else {
                    format!("{anchor_id}:part:{}", index + 1)
                },
                collapsed_to_parent: collapsed_to_parent.clone(),
            },
        })
        .collect()
}

/// Paragraph/table blocks are retained together; fenced blocks remain indivisible.
fn structural_blocks(content: &str) -> Vec<(String, bool)> {
    let lines = content.split_inclusive('\n').collect::<Vec<_>>();
    let mut blocks = Vec::new();
    let mut current = String::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim_start();
        let fence = trimmed.starts_with("```") || trimmed.starts_with("~~~");
        if fence {
            if !current.is_empty() {
                blocks.push((std::mem::take(&mut current), false));
            }
            let marker = &trimmed[..3];
            let mut fenced = String::from(line);
            index += 1;
            while index < lines.len() {
                let candidate = lines[index];
                fenced.push_str(candidate);
                index += 1;
                if candidate.trim_start().starts_with(marker) {
                    break;
                }
            }
            blocks.push((fenced, true));
            continue;
        }
        current.push_str(line);
        index += 1;
        if line.trim().is_empty() && !current.trim().is_empty() {
            blocks.push((std::mem::take(&mut current), false));
        }
    }
    if !current.is_empty() {
        blocks.push((current, false));
    }
    blocks
}

fn bounded_subdivide(
    tokenizer: &impl TokenCounter,
    max_tokens: usize,
    content: &str,
) -> Vec<String> {
    if max_tokens == 0 || tokenizer.count(content) <= max_tokens {
        return vec![content.to_owned()];
    }
    let mut remaining = content;
    let mut chunks = Vec::new();
    while !remaining.is_empty() {
        let mut end = longest_fitting_prefix(tokenizer, max_tokens, remaining);
        if end == remaining.len() {
            break;
        }
        if end == 0 {
            end = remaining
                .char_indices()
                .nth(1)
                .map(|(offset, _)| offset)
                .unwrap_or(remaining.len());
        }
        let whitespace_end = remaining[..end]
            .char_indices()
            .filter_map(|(offset, character)| {
                character
                    .is_whitespace()
                    .then_some(offset + character.len_utf8())
            })
            .next_back()
            .unwrap_or(end);
        chunks.push(remaining[..whitespace_end].to_owned());
        remaining = &remaining[whitespace_end..];
    }
    if !remaining.is_empty() {
        chunks.push(remaining.to_owned());
    }
    chunks
}

/// Byte length of the longest character-aligned prefix that stays within `max_tokens`.
/// Gallops over character counts, then bisects, so a chunk costs O(size log size), not O(size^2).
fn longest_fitting_prefix(tokenizer: &impl TokenCounter, max_tokens: usize, text: &str) -> usize {
    let end_after = |chars: usize| {
        text.char_indices()
            .nth(chars)
            .map_or(text.len(), |(offset, _)| offset)
    };
    let fits = |chars: usize| tokenizer.count(&text[..end_after(chars)]) <= max_tokens;
    let mut fit = 0usize;
    let mut probe = 1usize;
    let mut overflow = loop {
        if !fits(probe) {
            break probe;
        }
        fit = probe;
        if end_after(probe) == text.len() {
            return text.len();
        }
        probe *= 2;
    };
    while overflow - fit > 1 {
        let middle = fit + (overflow - fit) / 2;
        if fits(middle) {
            fit = middle;
        } else {
            overflow = middle;
        }
    }
    end_after(fit)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CharCounter;

    impl TokenCounter for CharCounter {
        fn count(&self, text: &str) -> usize {
            text.chars().count()
        }
    }

    #[test]
    fn longest_prefix_is_character_aligned_and_within_budget() {
        assert_eq!(longest_fitting_prefix(&CharCounter, 3, "abcdefgh"), 3);
        assert_eq!(longest_fitting_prefix(&CharCounter, 3, "abc"), 3);
        assert_eq!(
            longest_fitting_prefix(&CharCounter, 2, "\u{e9}\u{e9}\u{e9}"),
            4
        );
        assert_eq!(longest_fitting_prefix(&CharCounter, 0, "abc"), 0);
    }

    #[test]
    fn oversized_block_splits_into_budgeted_chunks_that_rebuild_it() {
        let block = "abcdefghij".repeat(2_000);
        let chunks = bounded_subdivide(&CharCounter, 10, &block);
        assert!(chunks.iter().all(|chunk| chunk.chars().count() <= 10));
        assert_eq!(chunks.concat(), block);
    }
}
