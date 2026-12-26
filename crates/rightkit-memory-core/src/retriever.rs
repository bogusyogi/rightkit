//! Ranks memory entries against a query.

use std::collections::HashMap;

use crate::registry::MemoryRegistry;
use crate::types::MemoryEntry;
use rightkit_embed::cosine_similarity;

#[path = "lexical.rs"]
mod lexical;
use crate::quant::QuantizedVector;
pub use lexical::LexicalHit;

/// Ranks entries in a [`MemoryRegistry`] against a textual query.
pub struct MemoryRetriever;

/// Explicit retrieval arm used by native qualification and replay controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetrievalArm {
    LexicalOnly,
    VectorOnly,
    Hybrid,
}

/// Semantic kind assigned to a bounded, query-independent projection row.
///
/// `Preference` is the only authoritative/standing kind: an unrelated query
/// must still surface an applicable `Preference` row (BM06). Classification
/// never infers `Preference` from free-form `content` text — only an explicit
/// `preference` (or `constraint`) marker set by the admitting authority at
/// write time can produce it. This guards the invariant that arbitrary memory
/// text cannot become an authoritative preference by merely being retrieved;
/// final admission into a context packet remains owned by Pull, not by this
/// crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectedKind {
    /// Long-lived, promoted (`Semantic`-tier) fact with no explicit marker.
    Stable,
    /// Everything else (`Working`/`Episodic`, or unmarked) — informational only.
    Current,
    /// Explicitly marked as a durable constraint (`Semantic` tier required).
    Constraint,
    /// Explicitly marked, `Semantic`-tier standing preference. The only kind
    /// eligible for query-independent surfacing regardless of relevance.
    Preference,
}

impl ProjectedKind {
    /// Whether this kind is eligible to be offered to Pull as an
    /// authoritative, query-independent admission candidate. Only an
    /// explicitly marked, promoted `Preference` qualifies; Pull still owns
    /// the final admission decision.
    pub fn eligible_for_admission(self) -> bool {
        matches!(self, ProjectedKind::Preference)
    }
}

/// One row of a [`CortexProjection`]: a projected entry plus the governance
/// metadata (`generation`/`source_id`/`freshness`) BM06 requires callers be
/// able to inspect and cite in receipts.
#[derive(Debug, Clone)]
pub struct ProjectedEntry<'a> {
    pub entry: &'a MemoryEntry,
    pub kind: ProjectedKind,
    /// Access-count-derived generation counter — increases monotonically as
    /// the entry is re-admitted/re-used, never decreases or resets silently.
    pub generation: u32,
    /// Stable identity of the originating record, for receipt linkage.
    pub source_id: &'a str,
    /// Creation timestamp used as the freshness signal for this projection.
    pub freshness: &'a str,
}

/// A bounded, query-independent projection over one scope's admitted Cortex
/// records (BM06): `stable`/`current`/`constraints`/`preferences` buckets,
/// each capped, plus `coverage`/`omitted` accounting so a caller (Pull) can
/// see what was left out rather than silently truncating.
#[derive(Debug, Clone)]
pub struct CortexProjection<'a> {
    pub scope_id: String,
    pub stable: Vec<ProjectedEntry<'a>>,
    pub current: Vec<ProjectedEntry<'a>>,
    pub constraints: Vec<ProjectedEntry<'a>>,
    pub preferences: Vec<ProjectedEntry<'a>>,
    /// Number of scope-eligible entries considered before bucket truncation.
    pub coverage: usize,
    /// Number of scope-eligible entries dropped by the per-bucket bound.
    pub omitted: usize,
}

impl<'a> CortexProjection<'a> {
    /// All admission-eligible standing preference rows across the projection.
    /// Used to guarantee an unrelated query still receives an applicable
    /// standing preference (BM06 negative control).
    pub fn applicable_preferences(&self) -> impl Iterator<Item = &ProjectedEntry<'a>> {
        self.preferences
            .iter()
            .filter(|row| row.kind.eligible_for_admission())
    }
}

/// Reciprocal-rank-fusion constant. Larger = flatter weighting across ranks.
const RRF_K: f64 = 60.0;

impl MemoryRetriever {
    /// Run one explicit production retrieval arm.  Qualification callers use
    /// this to make the selected signal visible without reimplementing rankers.
    pub fn retrieve_with_arm<'a>(
        registry: &'a MemoryRegistry,
        arm: RetrievalArm,
        query: &str,
        query_embedding: Option<&[f32]>,
        limit: usize,
    ) -> Vec<&'a MemoryEntry> {
        match arm {
            RetrievalArm::LexicalOnly => Self::retrieve_lexical_only(registry, query, limit),
            RetrievalArm::VectorOnly => {
                let Some(qvec) = query_embedding else {
                    return Vec::new();
                };
                let mut ranked = registry
                    .all()
                    .into_iter()
                    .filter_map(|entry| {
                        entry
                            .embedding
                            .as_deref()
                            .map(|v| (entry, cosine_similarity(v, qvec)))
                    })
                    .collect::<Vec<_>>();
                ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
                ranked
                    .into_iter()
                    .take(limit)
                    .map(|(entry, _)| entry)
                    .collect()
            }
            RetrievalArm::Hybrid => Self::retrieve_hybrid(registry, query, query_embedding, limit),
        }
    }
    /// Tokenize a query into lowercased whitespace-separated terms.
    pub fn query_terms(query: &str) -> Vec<String> {
        lexical::query_terms(query)
    }

    /// Classify one entry for the bounded projection. `Preference`/`Constraint`
    /// require BOTH the promoted `Semantic` tier AND an explicit marker
    /// keyword — content alone, however preference-shaped it reads, never
    /// qualifies. This is the enforcement point for "arbitrary memory text
    /// cannot become an authoritative preference".
    fn classify(entry: &MemoryEntry) -> ProjectedKind {
        use crate::types::MemoryTier;
        let has_marker = |marker: &str| {
            entry
                .keywords
                .iter()
                .any(|keyword| keyword.eq_ignore_ascii_case(marker))
        };
        match entry.tier {
            MemoryTier::Semantic if has_marker("preference") => ProjectedKind::Preference,
            MemoryTier::Semantic if has_marker("constraint") => ProjectedKind::Constraint,
            MemoryTier::Semantic => ProjectedKind::Stable,
            _ => ProjectedKind::Current,
        }
    }

    /// Build the bounded, query-independent projection for one scope (BM06).
    ///
    /// Selection is query-independent by construction — it reuses the same
    /// scope-membership test as `retrieve_hybrid_with_lexical_hits`'s
    /// `eligible_scopes` mask rather than any relevance ranking, so the
    /// projection reflects standing/scoped admission, not a search result.
    /// `global`-scoped entries are always included alongside the caller's
    /// scope so a scope-wide standing preference remains applicable.
    /// Each bucket is capped at `limit_per_bucket`; entries beyond the cap are
    /// counted in `omitted`, never silently dropped from the receipt.
    pub fn bounded_projection<'a>(
        registry: &'a MemoryRegistry,
        scope_id: &str,
        limit_per_bucket: usize,
    ) -> CortexProjection<'a> {
        let mut scoped: Vec<&MemoryEntry> = registry
            .all()
            .into_iter()
            .filter(|entry| entry.scope_id == scope_id || entry.scope_id == crate::default_scope())
            .collect();
        // Deterministic ordering: higher stored score first, then id, so
        // truncation/omission accounting is stable across calls.
        scoped.sort_by(|left, right| {
            right
                .score
                .total_cmp(&left.score)
                .then_with(|| left.id.cmp(&right.id))
        });

        let coverage = scoped.len();
        let mut projection = CortexProjection {
            scope_id: scope_id.to_string(),
            stable: Vec::new(),
            current: Vec::new(),
            constraints: Vec::new(),
            preferences: Vec::new(),
            coverage,
            omitted: 0,
        };

        for entry in scoped {
            let kind = Self::classify(entry);
            let row = ProjectedEntry {
                entry,
                kind,
                generation: entry.access_count,
                source_id: entry.id.as_str(),
                freshness: entry.created_at.as_str(),
            };
            let bucket = match kind {
                ProjectedKind::Stable => &mut projection.stable,
                ProjectedKind::Current => &mut projection.current,
                ProjectedKind::Constraint => &mut projection.constraints,
                ProjectedKind::Preference => &mut projection.preferences,
            };
            if bucket.len() < limit_per_bucket {
                bucket.push(row);
            } else {
                projection.omitted += 1;
            }
        }

        projection
    }

    /// Query-driven retrieval, extended so an unrelated query still surfaces
    /// applicable standing preferences (BM06). Query results and the scope's
    /// admission-eligible preference rows are unioned (deduped by id, query
    /// hits ranked first); this never promotes a non-preference row — the
    /// classification boundary lives in `Self::classify`, not here. Pull
    /// retains final admission over whatever this returns.
    pub fn retrieve_with_standing_preferences<'a>(
        registry: &'a MemoryRegistry,
        query: &str,
        limit: usize,
        scope_id: &str,
        preference_limit: usize,
    ) -> Vec<&'a MemoryEntry> {
        let mut results = Self::retrieve(registry, query, limit);
        let seen: std::collections::HashSet<&str> =
            results.iter().map(|entry| entry.id.as_str()).collect();
        let projection = Self::bounded_projection(registry, scope_id, preference_limit);
        for row in projection.applicable_preferences() {
            if !seen.contains(row.entry.id.as_str()) {
                results.push(row.entry);
            }
        }
        results
    }

    /// Compute the rank score for a single entry against pre-tokenized query terms.
    ///
    /// `rank = (keyword_matches * 2.0) + content_substring_hits + entry.score`.
    pub fn score_entry(entry: &MemoryEntry, query_terms: &[String]) -> f64 {
        lexical::fallback_score(entry, query_terms)
    }

    fn retrieve_lexical_only<'a>(
        registry: &'a MemoryRegistry,
        query: &str,
        limit: usize,
    ) -> Vec<&'a MemoryEntry> {
        let terms = Self::query_terms(query);
        let mut scored = registry
            .all()
            .into_iter()
            .filter_map(|entry| {
                let score = lexical::match_score(entry, &terms);
                (score > 0.0).then_some((entry, score))
            })
            .collect::<Vec<_>>();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
        scored
            .into_iter()
            .take(limit)
            .map(|(entry, _)| entry)
            .collect()
    }

    /// Fuse pre-ranked FTS5 lexical hits with the existing semantic lane.
    /// Qualification is applied before ranking; unknown or stale projection
    /// rows are ignored, allowing callers to rebuild or use the fallback lane.
    pub fn retrieve_hybrid_with_lexical_hits<'a>(
        registry: &'a MemoryRegistry,
        lexical_hits: &[LexicalHit],
        query_embedding: Option<&[f32]>,
        limit: usize,
        eligible_scopes: Option<&[&str]>,
    ) -> Vec<&'a MemoryEntry> {
        let entries = registry
            .all()
            .into_iter()
            .filter(|entry| {
                eligible_scopes.is_none_or(|scopes| scopes.contains(&entry.scope_id.as_str()))
            })
            .collect::<Vec<_>>();
        if entries.is_empty() || limit == 0 {
            return Vec::new();
        }
        let lexical_rank = lexical::rank_hits(&entries, lexical_hits);
        let mut semantic = query_embedding.map(|query| {
            let mut ranked = entries
                .iter()
                .map(|entry| {
                    let score = entry
                        .embedding
                        .as_deref()
                        .map(|embedding| cosine_similarity(embedding, query) as f64)
                        .unwrap_or(0.0);
                    (entry.id.as_str(), score)
                })
                .collect::<Vec<_>>();
            ranked.sort_by(|left, right| {
                right.1.total_cmp(&left.1).then_with(|| left.0.cmp(right.0))
            });
            ranked
                .into_iter()
                .enumerate()
                .map(|(rank, (entry_id, score))| (entry_id, (rank, score)))
                .collect::<HashMap<_, _>>()
        });
        let mut ranked = entries
            .into_iter()
            .filter_map(|entry| {
                let mut score = 0.05 * entry.score.clamp(0.0, 1.0);
                if let Some((rank, lexical_score)) = lexical_rank.get(entry.id.as_str()) {
                    if *lexical_score > 0.0 {
                        score += 1.0 / (RRF_K + *rank as f64);
                    }
                }
                if let Some(semantic_rank) = semantic.as_mut() {
                    if let Some((rank, semantic_score)) = semantic_rank.get(entry.id.as_str()) {
                        if *semantic_score > 0.0 {
                            score += 1.0 / (RRF_K + *rank as f64);
                        }
                    }
                }
                (score > 0.0).then_some((entry, score))
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|left, right| {
            right
                .1
                .total_cmp(&left.1)
                .then_with(|| left.0.id.cmp(&right.0.id))
        });
        ranked
            .into_iter()
            .take(limit)
            .map(|(entry, _)| entry)
            .collect()
    }

    /// Retrieve the top `limit` entries ranked by relevance to `query`.
    ///
    /// Entries with zero matches AND zero stored score are excluded.
    pub fn retrieve<'a>(
        registry: &'a MemoryRegistry,
        query: &str,
        limit: usize,
    ) -> Vec<&'a MemoryEntry> {
        let terms = Self::query_terms(query);

        let mut scored: Vec<(f64, &MemoryEntry)> = registry
            .all()
            .into_iter()
            .filter_map(|e| {
                let rank = Self::score_entry(e, &terms);
                // Exclude entries with zero matches and zero score. A non-zero rank
                // means there was at least one match or a positive stored score.
                if rank > 0.0 {
                    Some((rank, e))
                } else {
                    None
                }
            })
            .collect();

        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
        scored.into_iter().take(limit).map(|(_, e)| e).collect()
    }

    /// Hybrid retrieval: fuse semantic similarity (cosine vs `query_embedding`)
    /// with the lexical keyword score via Reciprocal Rank Fusion, then nudge by
    /// the entry's stored outcome score. This is strictly better than either
    /// signal alone — semantic finds meaning-similar memories that share no
    /// keywords, lexical anchors exact-term matches, and the outcome weight lets
    /// a memory from a *successful* run outrank a similar one from a failure.
    ///
    /// Falls back to pure lexical [`retrieve`](Self::retrieve) when no query
    /// embedding is supplied (e.g. the embedder is unavailable).
    pub fn retrieve_hybrid<'a>(
        registry: &'a MemoryRegistry,
        query: &str,
        query_embedding: Option<&[f32]>,
        limit: usize,
    ) -> Vec<&'a MemoryEntry> {
        let Some(qvec) = query_embedding else {
            return Self::retrieve(registry, query, limit);
        };
        let entries = registry.all();
        let lexical = lexical::fallback_hits(&entries, query);
        Self::retrieve_hybrid_with_lexical_hits(registry, &lexical, Some(qvec), limit, None)
    }

    /// Hybrid retrieval using the registry's resident contiguous vector index.
    /// Scope filtering is applied as an eligibility mask without cloning entries
    /// into temporary registries. Any index/query mismatch fails closed to the
    /// scalar reference path.
    pub fn retrieve_hybrid_indexed<'a>(
        registry: &'a MemoryRegistry,
        query: &str,
        query_embedding: Option<&[f32]>,
        limit: usize,
        eligible_scopes: Option<&[&str]>,
    ) -> Vec<&'a MemoryEntry> {
        let Some(qvec) = query_embedding else {
            return Self::retrieve_filtered(registry, query, limit, eligible_scopes);
        };
        let scope_matches = |entry: &&MemoryEntry| {
            eligible_scopes.is_none_or(|scopes| scopes.contains(&entry.scope_id.as_str()))
        };
        let entries = registry
            .all()
            .into_iter()
            .filter(scope_matches)
            .collect::<Vec<_>>();
        if entries.is_empty() || limit == 0 {
            return Vec::new();
        }

        let terms = Self::query_terms(query);
        let mut lexical = entries
            .iter()
            .map(|entry| (entry.id.as_str(), Self::score_entry(entry, &terms)))
            .collect::<Vec<_>>();
        lexical.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let lexical_rank = lexical
            .iter()
            .enumerate()
            .map(|(rank, (id, score))| (*id, (rank, *score)))
            .collect::<HashMap<_, _>>();

        let semantic_limit = limit.saturating_mul(32).max(128).min(entries.len());
        let Some(index) = registry.vector_index() else {
            return Self::retrieve_hybrid_filtered_scalar(
                registry,
                query,
                qvec,
                limit,
                eligible_scopes,
            );
        };
        let semantic = match index.top_k(qvec, eligible_scopes, semantic_limit) {
            Ok(candidates) => candidates,
            Err(_) => {
                return Self::retrieve_hybrid_filtered_scalar(
                    registry,
                    query,
                    qvec,
                    limit,
                    eligible_scopes,
                )
            }
        };
        let semantic_rank = semantic
            .iter()
            .enumerate()
            .map(|(rank, candidate)| (candidate.id.as_str(), (rank, candidate.score)))
            .collect::<HashMap<_, _>>();

        let mut fused = entries
            .into_iter()
            .filter_map(|entry| {
                let mut score = 0.05 * entry.score.clamp(0.0, 1.0);
                if let Some((rank, lexical_score)) = lexical_rank.get(entry.id.as_str()) {
                    if *lexical_score > 0.0 {
                        score += 1.0 / (RRF_K + *rank as f64);
                    }
                }
                if let Some((rank, semantic_score)) = semantic_rank.get(entry.id.as_str()) {
                    if *semantic_score > 0.0 {
                        score += 1.0 / (RRF_K + *rank as f64);
                    }
                }
                (score > 0.0).then_some((entry, score))
            })
            .collect::<Vec<_>>();
        fused.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
        fused
            .into_iter()
            .take(limit)
            .map(|(entry, _)| entry)
            .collect()
    }

    fn retrieve_filtered<'a>(
        registry: &'a MemoryRegistry,
        query: &str,
        limit: usize,
        eligible_scopes: Option<&[&str]>,
    ) -> Vec<&'a MemoryEntry> {
        let terms = Self::query_terms(query);
        let mut scored = registry
            .all()
            .into_iter()
            .filter(|entry| {
                eligible_scopes.is_none_or(|scopes| scopes.contains(&entry.scope_id.as_str()))
            })
            .filter_map(|entry| {
                let score = Self::score_entry(entry, &terms);
                (score > 0.0).then_some((entry, score))
            })
            .collect::<Vec<_>>();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
        scored
            .into_iter()
            .take(limit)
            .map(|(entry, _)| entry)
            .collect()
    }

    fn retrieve_hybrid_filtered_scalar<'a>(
        registry: &'a MemoryRegistry,
        query: &str,
        query_embedding: &[f32],
        limit: usize,
        eligible_scopes: Option<&[&str]>,
    ) -> Vec<&'a MemoryEntry> {
        let terms = Self::query_terms(query);
        let entries = registry
            .all()
            .into_iter()
            .filter(|entry| {
                eligible_scopes.is_none_or(|scopes| scopes.contains(&entry.scope_id.as_str()))
            })
            .collect::<Vec<_>>();
        let mut lexical = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (index, Self::score_entry(entry, &terms)))
            .collect::<Vec<_>>();
        lexical.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| entries[a.0].id.cmp(&entries[b.0].id))
        });
        let mut semantic = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let score = entry
                    .embedding
                    .as_deref()
                    .map(|embedding| cosine_similarity(embedding, query_embedding) as f64)
                    .unwrap_or(0.0);
                (index, score)
            })
            .collect::<Vec<_>>();
        semantic.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| entries[a.0].id.cmp(&entries[b.0].id))
        });
        let mut fused = vec![0.0_f64; entries.len()];
        for (rank, (index, score)) in lexical.into_iter().enumerate() {
            if score > 0.0 {
                fused[index] += 1.0 / (RRF_K + rank as f64);
            }
        }
        for (rank, (index, score)) in semantic.into_iter().enumerate() {
            if score > 0.0 {
                fused[index] += 1.0 / (RRF_K + rank as f64);
            }
        }
        let mut ranked = entries
            .into_iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let score = fused[index] + 0.05 * entry.score.clamp(0.0, 1.0);
                (score > 0.0).then_some((entry, score))
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
        ranked
            .into_iter()
            .take(limit)
            .map(|(entry, _)| entry)
            .collect()
    }

    /// Hybrid retrieval using i8-quantized stored embeddings for the semantic
    /// rank list. This keeps the same fusion behavior as
    /// [`retrieve_hybrid`](Self::retrieve_hybrid) while exercising the compact
    /// TurboQuant/turbovec scoring path.
    pub fn retrieve_hybrid_quantized<'a>(
        registry: &'a MemoryRegistry,
        query: &str,
        query_embedding: Option<&[f32]>,
        limit: usize,
    ) -> Vec<&'a MemoryEntry> {
        let Some(qvec) = query_embedding else {
            return Self::retrieve(registry, query, limit);
        };
        let terms = Self::query_terms(query);
        let entries = registry.all();

        let mut lexical: Vec<(usize, f64)> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (i, Self::score_entry(e, &terms)))
            .collect();
        lexical.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| entries[a.0].id.cmp(&entries[b.0].id))
        });

        let mut semantic: Vec<(usize, f64)> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let sim = e
                    .embedding
                    .as_deref()
                    .map(|emb| QuantizedVector::quantize(emb).cosine_with(qvec) as f64)
                    .unwrap_or(0.0);
                (i, sim)
            })
            .collect();
        semantic.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| entries[a.0].id.cmp(&entries[b.0].id))
        });

        let mut fused: Vec<(usize, f64)> = (0..entries.len()).map(|i| (i, 0.0)).collect();
        for (rank, (idx, score)) in lexical.iter().enumerate() {
            if *score > 0.0 {
                fused[*idx].1 += 1.0 / (RRF_K + rank as f64);
            }
        }
        for (rank, (idx, sim)) in semantic.iter().enumerate() {
            if *sim > 0.0 {
                fused[*idx].1 += 1.0 / (RRF_K + rank as f64);
            }
        }
        for (idx, fscore) in fused.iter_mut() {
            *fscore += 0.05 * entries[*idx].score.clamp(0.0, 1.0);
        }

        let mut ranked: Vec<(usize, f64)> = fused.into_iter().filter(|(_, s)| *s > 0.0).collect();
        ranked.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| entries[a.0].id.cmp(&entries[b.0].id))
        });
        ranked
            .into_iter()
            .take(limit)
            .map(|(i, _)| entries[i])
            .collect()
    }
}

#[cfg(test)]
mod tie_tests {
    use super::*;
    use crate::types::MemoryTier;

    fn entry(id: &str) -> MemoryEntry {
        MemoryEntry {
            id: id.into(),
            tier: MemoryTier::Semantic,
            content: "alpha note".into(),
            keywords: Vec::new(),
            score: 0.5,
            created_at: "2026-01-01T00:00:00Z".into(),
            access_count: 0,
            embedding: None,
            scope_id: "global".into(),
        }
    }

    #[test]
    fn equal_scores_come_back_in_id_order_at_the_cut_off() {
        let mut registry = MemoryRegistry::new();
        for id in ["c", "a", "b"] {
            registry.insert(entry(id));
        }
        let got: Vec<&str> = MemoryRetriever::retrieve(&registry, "alpha", 2)
            .iter()
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(got, vec!["a", "b"]);
    }
}
