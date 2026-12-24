//! Rank 5 edges from SCIP and from a warm language server, fenced by input hash (Blueprint work
//! order 07.1).
//!
//! A SCIP index or a language server's reference list confirms the target of a reference at a
//! call site. That confirmation is rank 5 (`AUTHORITATIVE_SEMANTIC`). It is evidence about the
//! files the producer analysed, so a result publishes only where the `input_hash` it was
//! produced from still equals the file's current hash, for the file holding the site and for the
//! file holding the definition. A result that fails the fence is reported, never published.
//!
//! The functions are pure. The caller supplies the current file hashes and the graph's node
//! spans, and applies the [`Reconciliation`] to the store: promote an existing edge to rank 5,
//! add an edge the heuristics missed, and remove an edge rank 5 contradicts.

use std::collections::{BTreeMap, BTreeSet};

use crate::evidence_authority::FACT_PROVENANCE_AUTHORITATIVE_SEMANTIC;
use crate::identity::content_digest;
use crate::scip_index::ScipIndex;

/// The rank a confirmed edge carries.
pub const RANK: u8 = 5;

/// Provenance stamped on a rank 5 edge.
pub const PROVENANCE: &str = FACT_PROVENANCE_AUTHORITATIVE_SEMANTIC;

/// Where a rank 5 confirmation came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Scip,
    LanguageServer,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Self::Scip => "scip",
            Self::LanguageServer => "language_server",
        }
    }
}

/// A source position, one-based line and zero-based column.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site {
    pub path: String,
    pub line: u32,
    pub column: u32,
}

/// A definition's position, one-based line of its name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DefSite {
    pub path: String,
    pub line: u32,
}

/// A reference confirmed to name a definition. It is not yet bound to graph nodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rank5Edge {
    pub site: Site,
    pub target: DefSite,
    pub origin: Origin,
    /// Hash of the site's file when the producer analysed it.
    pub site_input_hash: String,
    /// Hash of the definition's file when the producer analysed it.
    pub target_input_hash: String,
}

/// Why a result was kept out of the publish set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fenced {
    pub path: String,
    pub reason: FenceReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceReason {
    /// The file's hash changed since the producer read it.
    HashChanged,
    /// The graph has no hash for the file (it is not in scope, or was removed).
    FileUnknown,
    /// The producer recorded no hash for the file it analysed.
    NoInputHash,
}

impl FenceReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::HashChanged => "input_hash_changed",
            Self::FileUnknown => "file_unknown",
            Self::NoInputHash => "no_input_hash",
        }
    }
}

/// The edges that passed the fence and the results that did not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Batch {
    pub edges: Vec<Rank5Edge>,
    pub fenced: Vec<Fenced>,
    /// References whose symbol has no definition in the index (external code).
    pub external: usize,
}

/// A language server's answer for one definition: where it is and everywhere it is referenced,
/// zero-based as the protocol gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspReferences {
    pub definition_path: String,
    pub definition_line: u32,
    pub references: Vec<LspLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspLocation {
    pub path: String,
    pub line: u32,
    pub character: u32,
}

/// The file hashes the producer read, keyed by path. A SCIP document that embeds its text is
/// hashed from that text when the map has no entry.
pub type FileHashes = BTreeMap<String, String>;

fn fence(
    path: &str,
    analysed: &FileHashes,
    current: &FileHashes,
    fenced: &mut BTreeSet<(String, u8)>,
) -> Option<String> {
    let Some(now) = current.get(path) else {
        fenced.insert((path.to_owned(), 1));
        return None;
    };
    let Some(then) = analysed.get(path) else {
        fenced.insert((path.to_owned(), 2));
        return None;
    };
    if then != now {
        fenced.insert((path.to_owned(), 0));
        return None;
    }
    Some(then.clone())
}

fn fenced_list(set: BTreeSet<(String, u8)>) -> Vec<Fenced> {
    set.into_iter()
        .map(|(path, code)| Fenced {
            path,
            reason: match code {
                0 => FenceReason::HashChanged,
                1 => FenceReason::FileUnknown,
                _ => FenceReason::NoInputHash,
            },
        })
        .collect()
}

/// Rank 5 edges from a SCIP index. `analysed` holds the hash of each file as the indexer read
/// it; `current` the graph's present hash of each file.
pub fn edges_from_scip(index: &ScipIndex, analysed: &FileHashes, current: &FileHashes) -> Batch {
    let mut analysed = analysed.clone();
    for document in &index.documents {
        if let Some(text) = &document.text {
            analysed
                .entry(document.path.clone())
                .or_insert_with(|| content_digest(text.as_bytes()));
        }
    }
    let mut definitions: BTreeMap<&str, DefSite> = BTreeMap::new();
    for document in &index.documents {
        for occurrence in &document.occurrences {
            if occurrence.is_definition() && !occurrence.is_local() {
                definitions
                    .entry(occurrence.symbol.as_str())
                    .or_insert_with(|| DefSite {
                        path: document.path.clone(),
                        line: occurrence.span.start_line + 1,
                    });
            }
        }
    }
    let mut batch = Batch::default();
    let mut fenced = BTreeSet::new();
    for document in &index.documents {
        for occurrence in &document.occurrences {
            if occurrence.is_definition() || occurrence.is_local() || occurrence.symbol.is_empty() {
                continue;
            }
            let Some(target) = definitions.get(occurrence.symbol.as_str()) else {
                batch.external += 1;
                continue;
            };
            let site_hash = fence(&document.path, &analysed, current, &mut fenced);
            let target_hash = fence(&target.path, &analysed, current, &mut fenced);
            if let (Some(site_input_hash), Some(target_input_hash)) = (site_hash, target_hash) {
                batch.edges.push(Rank5Edge {
                    site: Site {
                        path: document.path.clone(),
                        line: occurrence.span.start_line + 1,
                        column: occurrence.span.start_col,
                    },
                    target: target.clone(),
                    origin: Origin::Scip,
                    site_input_hash,
                    target_input_hash,
                });
            }
        }
    }
    batch.fenced = fenced_list(fenced);
    batch
}

/// Rank 5 edges from a warm language server's reference lists. `analysed` holds the hash of each
/// file as the server had it synchronised.
pub fn edges_from_language_server(
    answers: &[LspReferences],
    analysed: &FileHashes,
    current: &FileHashes,
) -> Batch {
    let mut batch = Batch::default();
    let mut fenced = BTreeSet::new();
    for answer in answers {
        let target = DefSite {
            path: answer.definition_path.clone(),
            line: answer.definition_line + 1,
        };
        let target_hash = fence(&target.path, analysed, current, &mut fenced);
        for location in &answer.references {
            let site_hash = fence(&location.path, analysed, current, &mut fenced);
            let (Some(site_input_hash), Some(target_input_hash)) = (site_hash, target_hash.clone())
            else {
                continue;
            };
            if location.path == target.path && location.line + 1 == target.line {
                continue;
            }
            batch.edges.push(Rank5Edge {
                site: Site {
                    path: location.path.clone(),
                    line: location.line + 1,
                    column: location.character,
                },
                target: target.clone(),
                origin: Origin::LanguageServer,
                site_input_hash,
                target_input_hash,
            });
        }
    }
    batch.fenced = fenced_list(fenced);
    batch
}

/// A graph node's span, one-based inclusive lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSpan {
    pub id: String,
    /// The name the node is referred to by.
    pub name: String,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
}

/// A rank 5 edge bound to graph nodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundEdge {
    /// The innermost node containing the site, when the graph has one.
    pub source: Option<String>,
    pub target: String,
    /// The target node's name.
    pub target_name: String,
    pub site: Site,
    pub origin: Origin,
    pub site_input_hash: String,
    pub target_input_hash: String,
}

/// Edges bound to nodes, and those whose definition has no node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bound {
    pub edges: Vec<BoundEdge>,
    pub unbound: Vec<Rank5Edge>,
}

fn innermost<'a>(spans: &[&'a NodeSpan], line: u32) -> Option<&'a NodeSpan> {
    spans
        .iter()
        .copied()
        .filter(|span| span.start_line <= line && line <= span.end_line)
        .min_by(|a, b| {
            let width = |span: &NodeSpan| span.end_line.saturating_sub(span.start_line);
            (width(a), &a.id).cmp(&(width(b), &b.id))
        })
}

/// Bind edges to the graph's nodes: the target is the innermost node holding the definition's
/// line, the source the innermost node holding the site's line (other than the target).
pub fn bind_edges(edges: &[Rank5Edge], nodes: &[NodeSpan]) -> Bound {
    let mut by_path: BTreeMap<&str, Vec<&NodeSpan>> = BTreeMap::new();
    for node in nodes {
        by_path.entry(node.path.as_str()).or_default().push(node);
    }
    let mut bound = Bound::default();
    for edge in edges {
        let target = by_path
            .get(edge.target.path.as_str())
            .and_then(|spans| innermost(spans, edge.target.line));
        let Some(target) = target else {
            bound.unbound.push(edge.clone());
            continue;
        };
        let source = by_path.get(edge.site.path.as_str()).and_then(|spans| {
            let others: Vec<&NodeSpan> = spans
                .iter()
                .copied()
                .filter(|span| span.id != target.id)
                .collect();
            innermost(&others, edge.site.line)
        });
        bound.edges.push(BoundEdge {
            source: source.map(|span| span.id.clone()),
            target: target.id.clone(),
            target_name: target.name.clone(),
            site: edge.site.clone(),
            origin: edge.origin,
            site_input_hash: edge.site_input_hash.clone(),
            target_input_hash: edge.target_input_hash.clone(),
        });
    }
    bound
}

/// An edge the store already holds, with the site its evidence columns record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingEdge {
    pub id: String,
    pub source: String,
    pub target: Option<String>,
    /// The name the edge refers to at its site.
    pub name: String,
    pub site_path: String,
    pub site_line: u32,
    /// Zero-based column of the name, as [`Site::column`], when the store has it.
    pub site_column: Option<u32>,
    pub rank: u8,
}

/// What applying rank 5 evidence changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reconciliation {
    /// Existing edges rank 5 confirms; raise them to rank 5.
    pub promote: Vec<String>,
    /// Edges the heuristics missed.
    pub add: Vec<BoundEdge>,
    /// Existing edges, below rank 5, that send a confirmed name at that site elsewhere.
    pub remove: Vec<String>,
}

/// Reconcile bound rank 5 edges with the store's edges.
pub fn reconcile(bound: &[BoundEdge], existing: &[ExistingEdge]) -> Reconciliation {
    let mut by_site: BTreeMap<(&str, u32), Vec<&ExistingEdge>> = BTreeMap::new();
    for edge in existing {
        by_site
            .entry((edge.site_path.as_str(), edge.site_line))
            .or_default()
            .push(edge);
    }
    // One line holds several references, so every confirmation is collected
    // before any edge is judged.
    let confirmed_targets: BTreeSet<(&str, u32, &str)> = bound
        .iter()
        .map(|edge| {
            (
                edge.site.path.as_str(),
                edge.site.line,
                edge.target.as_str(),
            )
        })
        .collect();
    let mut result = Reconciliation::default();
    let mut promoted = BTreeSet::new();
    let mut removed = BTreeSet::new();
    for edge in bound {
        let here = by_site
            .get(&(edge.site.path.as_str(), edge.site.line))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut confirmed = false;
        for held in here {
            let same_source = edge
                .source
                .as_deref()
                .is_none_or(|source| source == held.source);
            if !same_source {
                continue;
            }
            if held.target.as_deref() == Some(edge.target.as_str()) {
                confirmed = true;
                if held.rank < RANK && promoted.insert(held.id.clone()) {
                    result.promote.push(held.id.clone());
                }
            } else if held.rank < RANK
                && edge.source.is_some()
                && held.name == edge.target_name
                && held
                    .site_column
                    .is_none_or(|column| column == edge.site.column)
                && !held.target.as_deref().is_some_and(|target| {
                    confirmed_targets.contains(&(edge.site.path.as_str(), edge.site.line, target))
                })
                && removed.insert(held.id.clone())
            {
                result.remove.push(held.id.clone());
            }
        }
        if !confirmed {
            result.add.push(edge.clone());
        }
    }
    result
}

/// True when every site in `required` is confirmed by `edges` to name `target`.
pub fn covers_sites(edges: &[BoundEdge], target: &str, required: &BTreeSet<(String, u32)>) -> bool {
    let confirmed: BTreeSet<(&str, u32)> = edges
        .iter()
        .filter(|edge| edge.target == target)
        .map(|edge| (edge.site.path.as_str(), edge.site.line))
        .collect();
    required
        .iter()
        .all(|(path, line)| confirmed.contains(&(path.as_str(), *line)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scip_index::{ScipDocument, ScipOccurrence, Span};

    fn occurrence(line: u32, symbol: &str, roles: u32) -> ScipOccurrence {
        ScipOccurrence {
            span: Span {
                start_line: line,
                start_col: 0,
                end_line: line,
                end_col: 3,
            },
            symbol: symbol.into(),
            roles,
        }
    }

    fn index() -> ScipIndex {
        ScipIndex {
            documents: vec![
                ScipDocument {
                    path: "a.py".into(),
                    occurrences: vec![occurrence(0, "py a#f().", 1)],
                    ..ScipDocument::default()
                },
                ScipDocument {
                    path: "b.py".into(),
                    occurrences: vec![
                        occurrence(4, "py a#f().", 0),
                        occurrence(5, "py ext#g().", 0),
                    ],
                    ..ScipDocument::default()
                },
            ],
            ..ScipIndex::default()
        }
    }

    fn hashes(value: &str) -> FileHashes {
        [("a.py", value), ("b.py", value)]
            .into_iter()
            .map(|(path, hash)| (path.to_owned(), hash.to_owned()))
            .collect()
    }

    #[test]
    fn a_matching_hash_publishes_and_a_changed_one_is_fenced() {
        let batch = edges_from_scip(&index(), &hashes("h1"), &hashes("h1"));
        assert_eq!(batch.edges.len(), 1);
        assert_eq!(batch.edges[0].site.line, 5);
        assert_eq!(batch.external, 1);
        assert!(batch.fenced.is_empty());

        let mut current = hashes("h1");
        current.insert("b.py".into(), "h2".into());
        let batch = edges_from_scip(&index(), &hashes("h1"), &current);
        assert!(batch.edges.is_empty());
        assert_eq!(batch.fenced[0].reason, FenceReason::HashChanged);
    }

    #[test]
    fn rank_5_promotes_adds_and_removes() {
        let nodes = vec![
            NodeSpan {
                id: "f".into(),
                name: "f".into(),
                path: "a.py".into(),
                start_line: 1,
                end_line: 3,
            },
            NodeSpan {
                id: "g".into(),
                name: "g".into(),
                path: "b.py".into(),
                start_line: 4,
                end_line: 9,
            },
        ];
        let batch = edges_from_scip(&index(), &hashes("h"), &hashes("h"));
        let bound = bind_edges(&batch.edges, &nodes);
        assert_eq!(bound.edges[0].source.as_deref(), Some("g"));
        assert_eq!(bound.edges[0].target, "f");

        let promote = [ExistingEdge {
            id: "e1".into(),
            source: "g".into(),
            target: Some("f".into()),
            name: "f".into(),
            site_path: "b.py".into(),
            site_line: 5,
            site_column: None,
            rank: 2,
        }];
        assert_eq!(reconcile(&bound.edges, &promote).promote, vec!["e1"]);

        let wrong = [ExistingEdge {
            target: Some("other".into()),
            ..promote[0].clone()
        }];
        let outcome = reconcile(&bound.edges, &wrong);
        assert_eq!(outcome.remove, vec!["e1"]);
        assert_eq!(outcome.add.len(), 1);
    }

    #[test]
    fn two_calls_on_one_line_keep_both_edges() {
        let bound = ["foo", "bar"].map(|name| BoundEdge {
            source: Some("caller".into()),
            target: name.into(),
            target_name: name.into(),
            site: Site {
                path: "a.py".into(),
                line: 1,
                column: 0,
            },
            origin: Origin::Scip,
            site_input_hash: "h".into(),
            target_input_hash: "h".into(),
        });
        let held = ["foo", "bar"].map(|name| ExistingEdge {
            id: name.into(),
            source: "caller".into(),
            target: Some(name.into()),
            name: name.into(),
            site_path: "a.py".into(),
            site_line: 1,
            site_column: None,
            rank: 2,
        });
        let outcome = reconcile(&bound, &held);
        assert_eq!(outcome.promote, vec!["foo", "bar"]);
        assert!(outcome.remove.is_empty());
        // One confirmation alone says nothing about the other name.
        assert!(reconcile(&bound[..1], &held).remove.is_empty());

        // `a.run(); b.run()` with only the first confirmed: the column tells
        // the second `run` from the first.
        let second = ExistingEdge {
            name: "foo".into(),
            site_column: Some(10),
            ..held[1].clone()
        };
        assert!(reconcile(&bound[..1], std::slice::from_ref(&second))
            .remove
            .is_empty());
        let first = ExistingEdge {
            site_column: Some(0),
            ..second
        };
        assert_eq!(reconcile(&bound[..1], &[first]).remove, vec!["bar"]);
    }
}
