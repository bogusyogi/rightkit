use super::*;

impl MemoryStore {
    pub fn skills_snapshot(&self) -> Result<SkillsSnapshot, String> {
        let conn = self.db.lock();
        let mut statement = conn
            .prepare("SELECT name, description, body_sha256, resources FROM skills ORDER BY name")
            .map_err(|error| format!("prepare skills snapshot: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|error| format!("read skills snapshot: {error}"))?;
        let mut hasher = Sha256Hasher::new();
        let mut skills = Vec::new();
        for row in rows {
            let (name, description, body_sha256, resources) =
                row.map_err(|error| format!("read skills snapshot row: {error}"))?;
            for field in [&name, &body_sha256, &resources] {
                hasher.update(&(field.len() as u64).to_be_bytes());
                hasher.update(field.as_bytes());
            }
            skills.push(SkillIndexEntry {
                name,
                description,
                body_hash: body_sha256,
            });
        }
        Ok(SkillsSnapshot {
            schema_version: 1,
            generation: format!("sha256:{}", hasher.finalize()),
            skills,
        })
    }

    pub fn skills_generation(&self) -> Result<String, String> {
        self.skills_snapshot().map(|snapshot| snapshot.generation)
    }

    pub fn search_skills(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<CortexResultPage<SkillIndexEntry>, String> {
        let terms = query
            .split(|character: char| !character.is_alphanumeric())
            .filter(|term| !term.is_empty())
            .map(str::to_ascii_lowercase)
            .collect::<Vec<_>>();
        let conn = self.db.lock();
        let mut statement = conn
            .prepare("SELECT name, description, body, body_sha256 FROM skills ORDER BY name")
            .map_err(|error| format!("prepare skill search: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|error| format!("search skill index: {error}"))?;
        let mut ranked = Vec::new();
        for row in rows {
            let (name, description, body, body_hash) =
                row.map_err(|error| format!("decode skill search row: {error}"))?;
            let name_lower = name.to_ascii_lowercase();
            let description_lower = description.to_ascii_lowercase();
            let body_lower = body.to_ascii_lowercase();
            let score = if terms.is_empty() {
                1usize
            } else {
                terms
                    .iter()
                    .map(|term| {
                        usize::from(name_lower.contains(term)) * 8
                            + usize::from(description_lower.contains(term)) * 4
                            + usize::from(body_lower.contains(term))
                    })
                    .sum()
            };
            if score > 0 {
                ranked.push((
                    score,
                    SkillIndexEntry {
                        name,
                        description,
                        body_hash,
                    },
                ));
            }
        }
        ranked.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| left.1.name.cmp(&right.1.name))
        });
        let considered = ranked.len();
        let take = limit.min(considered);
        let items = ranked
            .into_iter()
            .take(take)
            .map(|(_, entry)| entry)
            .collect::<Vec<_>>();
        let dropped = considered.saturating_sub(items.len());
        let completeness = if dropped == 0 {
            CortexCompletenessV1::exact(considered, items.len(), 0)
        } else {
            CortexCompletenessV1::lower_bound(
                "ceiling_truncated",
                items.len().saturating_add(1),
                items.len(),
                1,
            )
        };
        Ok(CortexResultPage {
            schema_version: 1,
            items,
            completeness,
        })
    }

    pub fn skill_read_bounded(
        &self,
        name: &str,
        max_chars: usize,
        privacy_values: &BTreeMap<String, String>,
    ) -> Result<SkillResolvedRead, String> {
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(format!("invalid skill name: {name:?}"));
        }
        if max_chars == 0 {
            return Err("skill read max_chars must be greater than zero".to_owned());
        }
        let (stored, stored_body_hash) = self
            .skill_from_db(name)
            .ok_or_else(|| format!("skill not found: {name}"))?;
        let (resolved, restored_privacy_values, unresolved_privacy_values) =
            restore_skill_privacy_placeholders(&stored, privacy_values);
        let resolved_chars = resolved.chars().count();
        let body = resolved.chars().take(max_chars).collect::<String>();
        let truncated = resolved_chars > max_chars;
        let mut completeness = if truncated {
            CortexCompletenessV1::lower_bound(
                "content_truncated",
                max_chars.saturating_add(1),
                max_chars,
                1,
            )
        } else {
            CortexCompletenessV1::exact(resolved_chars, resolved_chars, 0)
        };
        if unresolved_privacy_values > 0 {
            completeness.state = CortexCompletenessState::LowerBound;
            completeness.counts_exact = false;
            completeness
                .causes
                .push("privacy_value_unavailable".to_owned());
        }
        Ok(SkillResolvedRead {
            schema_version: 1,
            name: name.to_owned(),
            resolved_body_hash: content_hash(&body),
            body,
            stored_body_hash,
            restored_privacy_values,
            unresolved_privacy_values,
            completeness,
        })
    }

    pub fn content_sha256(&self, id: &str) -> Option<String> {
        let reg = self.registry.read().unwrap_or_else(|e| e.into_inner());
        reg.get(id).map(|e| content_hash(&e.content))
    }

    pub(super) fn record_observed_feedback(
        &self,
        id: &str,
        content: &str,
        outcome: Outcome,
        scope_id: &str,
        context: &MemoryEventContext,
    ) {
        let Some(trace_id) = context
            .trace_id
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        let rec = FeedbackRecord {
            trace_id: trace_id.to_string(),
            candidate_id: id.to_string(),
            content_sha256: content_hash(content),
            outcome,
            source: FeedbackSource::ObservedAction,
            verdict_ref: None,
            scope_id: scope_id.to_string(),
        };
        if let Err(e) = self.record_feedback_observed(&rec, context) {
            stderr_line!("[memory] observed feedback capture failed for {id}: {e}");
        }
    }

    pub fn gate_history_for(&self, candidates: &[&MemoryEntry]) -> Vec<MemoryUsageRecord> {
        if candidates.is_empty() {
            return Vec::new();
        }
        let current_sha: std::collections::HashMap<&str, String> = candidates
            .iter()
            .map(|c| (c.id.as_str(), content_hash(&c.content)))
            .collect();
        let ids: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
        let conn = self.db.lock();
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT candidate_id, outcome, verified, content_sha256 FROM context_feedback \
             WHERE qualified_experiment_id IS NOT NULL AND EXISTS (\
                 SELECT 1 FROM learning_promotion_receipt r \
                  WHERE r.experiment_id = context_feedback.qualified_experiment_id \
                    AND r.disposition = 'qualified'\
             ) AND candidate_id IN ({placeholders})"
        );
        let mut stmt = match conn.prepare(&sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
                row.get::<_, String>(3)?,
            ))
        });
        rows.into_iter()
            .flatten()
            .flatten()
            .filter_map(|(id, outcome, verified, sha)| {
                let outcome = parse_outcome(&outcome).ok()?;
                if verified
                    && outcome == Outcome::Contradicted
                    && current_sha
                        .get(id.as_str())
                        .map(|s| *s != sha)
                        .unwrap_or(true)
                {
                    return None;
                }
                Some(MemoryUsageRecord {
                    entry_id: id,
                    injected: true,
                    task_succeeded: matches!(outcome, Outcome::Used),
                    outcome: Some(outcome),
                    verified,
                })
            })
            .collect()
    }

    /// Load persisted feedback ONLY for the candidate ids under consideration this recall. Bounded
    /// by the candidate slate (≈ `limit * 3`), not the table size — the `idx_context_feedback_candidate`
    /// index serves the `IN (...)` lookup. This is what the `EffectivenessGate` reads on the hot path
    /// so it sees verified vetoes across restarts without an O(table) scan per recall.
    pub fn feedback_rows_for(&self, candidate_ids: &[String]) -> Vec<MemoryUsageRecord> {
        if candidate_ids.is_empty() {
            return Vec::new();
        }
        let conn = self.db.lock();
        let placeholders = std::iter::repeat_n("?", candidate_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT candidate_id, outcome, verified FROM context_feedback \
             WHERE candidate_id IN ({placeholders})"
        );
        let mut stmt = match conn.prepare(&sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = stmt.query_map(rusqlite::params_from_iter(candidate_ids.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
            ))
        });
        rows.into_iter()
            .flatten()
            .flatten()
            .filter_map(|(id, outcome, verified)| {
                Self::feedback_row_to_record(id, &outcome, verified)
            })
            .collect()
    }

    /// Add a manually curated durable memory entry.
    pub fn remember(&self, content: &str, keywords: Vec<String>) -> MemoryEntry {
        let trimmed = content.trim();
        let keywords = if keywords.is_empty() {
            keywords_of(trimmed)
        } else {
            keywords
                .into_iter()
                .map(|k| k.trim().to_lowercase())
                .filter(|k| !k.is_empty())
                .collect()
        };
        let entry = MemoryEntry {
            id: format!(
                "mem-manual-{}-{}",
                crate::time::now_millis(),
                MEM_SEQ.fetch_add(1, Ordering::Relaxed)
            ),
            tier: MemoryTier::Semantic,
            embedding: Some(self.embedder.embed(trimmed)),
            content: trimmed.to_string(),
            keywords,
            score: 1.0,
            created_at: crate::time::now_iso(),
            access_count: 0,
            // P2 will thread the active project; default 'global' until then.
            scope_id: rightkit_memory_core::default_scope(),
        };
        if self.persist_entry(&entry).is_ok() {
            self.registry
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(entry.clone());
        }
        entry
    }

    pub fn remember_with(
        &self,
        content: &str,
        keywords: Vec<String>,
        name: Option<&str>,
        scope: Option<&str>,
        tier: Option<MemoryTier>,
    ) -> Result<MemoryEntry, String> {
        self.remember_placed(
            content,
            keywords,
            name,
            scope,
            tier,
            MemoryRecordMetadata::default(),
        )
    }

    pub fn remember_with_provenance(
        &self,
        content: &str,
        keywords: Vec<String>,
        name: Option<&str>,
        scope: Option<&str>,
        tier: Option<MemoryTier>,
        provenance: crate::memory_provenance::Provenance,
    ) -> Result<MemoryEntry, String> {
        self.remember_placed(
            content,
            keywords,
            name,
            scope,
            tier,
            MemoryRecordMetadata {
                producer: provenance.producer().into(),
                ..MemoryRecordMetadata::default()
            },
        )
    }

    pub fn provenance_labels(
        &self,
        ids: &[&str],
    ) -> std::collections::HashMap<String, &'static str> {
        let conn = self.db.lock();
        let mut labels = std::collections::HashMap::new();
        for id in ids {
            let producer = conn
                .query_row(
                    "SELECT producer FROM memories WHERE id = ?1",
                    rusqlite::params![*id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten();
            if let Some(producer) = producer {
                labels.insert(
                    (*id).to_owned(),
                    crate::memory_provenance::label_of(&producer),
                );
            }
        }
        labels
    }

    pub(super) fn remember_placed(
        &self,
        content: &str,
        keywords: Vec<String>,
        name: Option<&str>,
        scope: Option<&str>,
        tier: Option<MemoryTier>,
        metadata: MemoryRecordMetadata,
    ) -> Result<MemoryEntry, String> {
        let trimmed = content.trim();
        refuse_secret_material(trimmed, &keywords)?;
        let keywords = if keywords.is_empty() {
            keywords_of(trimmed)
        } else {
            keywords
                .into_iter()
                .map(|k| k.trim().to_lowercase())
                .filter(|k| !k.is_empty())
                .collect()
        };
        let scope_id = scope
            .map(str::trim)
            .filter(|scope| !scope.is_empty())
            .map(crate::scope::normalize_scope)
            .unwrap_or_else(rightkit_memory_core::default_scope);
        let id = match name.map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => format!("{scope_id}/{name}"),
            None => format!(
                "mem-manual-{}-{}",
                crate::time::now_millis(),
                MEM_SEQ.fetch_add(1, Ordering::Relaxed)
            ),
        };
        let entry = MemoryEntry {
            id,
            tier: tier.unwrap_or(MemoryTier::Semantic),
            embedding: Some(self.embed_for_write(trimmed)?),
            content: content.to_string(),
            keywords,
            score: 1.0,
            created_at: crate::time::now_iso(),
            access_count: 0,
            scope_id,
        };
        self.persist_entry_with_metadata(&entry, &metadata)?;
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(entry.clone());
        Ok(entry)
    }

    pub fn remember_consolidated(
        &self,
        id: &str,
        content: &str,
        keywords: Vec<String>,
        score: f64,
        scope: Option<&str>,
    ) -> Option<MemoryEntry> {
        let id = sanitize_memory_id(id);
        let trimmed = content.trim();
        if id.is_empty() || trimmed.is_empty() {
            return None;
        }
        let keywords = if keywords.is_empty() {
            keywords_of(trimmed)
        } else {
            keywords
                .into_iter()
                .map(|k| k.trim().to_lowercase())
                .filter(|k| !k.is_empty())
                .collect()
        };
        let entry = MemoryEntry {
            id,
            tier: MemoryTier::Semantic,
            embedding: Some(self.embed_for_write(trimmed).ok()?),
            content: trimmed.to_string(),
            keywords,
            score: score.clamp(0.0, 1.0),
            created_at: crate::time::now_iso(),
            access_count: 0,
            scope_id: scope
                .map(str::trim)
                .filter(|scope| !scope.is_empty())
                .map(crate::scope::normalize_scope)
                .unwrap_or_else(rightkit_memory_core::default_scope),
        };
        if self.persist_entry(&entry).is_err() {
            return None;
        }
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(entry.clone());
        Some(entry)
    }

    pub fn entries(&self, limit: usize) -> Vec<MemoryEntry> {
        let mut entries = self
            .registry
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .all()
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        entries.truncate(limit);
        entries
    }

    /// Content-free artifact dimensions for a bounded candidate slate. One prepared statement
    /// and one DB lock keep this additive provider lookup local and cheap.
    pub fn artifact_dimensions(&self, memory_ids: &[String]) -> HashMap<String, (String, String)> {
        if memory_ids.is_empty() {
            return HashMap::new();
        }
        let conn = self.db.lock();
        let Ok(mut statement) =
            conn.prepare("SELECT artifact_family, producer FROM memories WHERE id=?1")
        else {
            return HashMap::new();
        };
        memory_ids
            .iter()
            .filter_map(|memory_id| {
                statement
                    .query_row(rusqlite::params![memory_id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .optional()
                    .ok()
                    .flatten()
                    .map(|dimensions| (memory_id.clone(), dimensions))
            })
            .collect()
    }

    /// BM07: durable traversal of every canonical evidence relation
    /// (`supports`/`contradicts`/`supersedes`/`derived_from`) sourced at
    /// `id`, classified by `rightkit_memory_core::relation_category` into
    /// `Replacement`/`Enrichment`/`Derivation`/`Observation`. Returns only
    /// relations traversable as live evidence — a resolved target that is
    /// lifecycle-eligible at read time — so a `derived_from` edge is never
    /// handed back mixed in with direct `supports`/`contradicts`
    /// observations, and a stale/dangling edge never leaks in as live
    /// evidence. Reads through the durable store directly, so this survives
    /// process restart and reflects exactly what is on disk.
    pub fn evidence_relations_from(
        &self,
        id: &str,
    ) -> Result<
        Vec<(
            rightkit_memory_core::RelationCategory,
            rightkit_memory_store::memdb::StoredRelation,
        )>,
        String,
    > {
        Ok(self
            .db
            .traversable_relations_from(id)?
            .into_iter()
            .filter_map(|stored| {
                rightkit_memory_core::relation_category(&stored.edge.relation)
                    .map(|category| (category, stored))
            })
            .collect())
    }

    pub(super) fn canonical_supersedes_edges(
        &self,
        ids: &HashSet<String>,
    ) -> Vec<(String, String)> {
        if ids.is_empty() {
            return Vec::new();
        }
        let rows: Vec<(String, String)> = {
            let conn = self.db.lock();
            let mut rows: Vec<(String, String)> = conn
                .prepare(
                    "SELECT target_id, source_id FROM memory_relation WHERE relation='supersedes'",
                )
                .and_then(|mut statement| {
                    statement
                        .query_map([], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                        })
                        .map(|it| it.flatten().collect::<Vec<_>>())
                })
                .unwrap_or_default();
            let legacy: Vec<(String, String)> = match conn
                .prepare("SELECT id, superseded_by FROM memories WHERE superseded_by IS NOT NULL")
            {
                Ok(mut statement) => statement
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map(|it| it.flatten().collect())
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            rows.extend(legacy);
            rows
        };
        let mut graph = MemoryGraph::new();
        for id in ids {
            graph.add_node(diagnostic_node(id));
        }
        rows.into_iter()
            .filter(|(old, new)| ids.contains(old) && ids.contains(new))
            .filter(|(old, new)| {
                graph
                    .add_canonical_edge(MemoryEdge {
                        from: old.clone(),
                        to: new.clone(),
                        relation: "supersedes".to_string(),
                        created_at: String::new(),
                    })
                    .is_ok()
            })
            .collect()
    }

    pub fn relationship_graph(&self, neighbors: usize, min_cosine: f32) -> RelationshipGraph {
        const MAX_GRAPH_NODES: usize = 512;
        let mut entries = self
            .registry
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .all()
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| left.id.cmp(&right.id));
        let total_entries = entries.len();
        entries.truncate(MAX_GRAPH_NODES);
        let (counters, counter_read_failed) = match self.try_list(None) {
            Ok(rows) => (
                rows.into_iter()
                    .map(|(id, _tier, _chars, access, inject)| (id, (access, inject)))
                    .collect::<std::collections::HashMap<_, _>>(),
                false,
            ),
            Err(_) => (std::collections::HashMap::new(), true),
        };
        let nodes = entries
            .iter()
            .map(|entry| {
                let (access, inject) = counters.get(&entry.id).copied().unwrap_or((0, 0));
                let activity = access.max(0) as u32 + inject.max(0) as u32;
                RelationshipGraphNode {
                    id: entry.id.clone(),
                    tier: format!("{:?}", entry.tier),
                    scope: entry.scope_id.clone(),
                    state: if access > 0 {
                        "fetched"
                    } else if inject > 0 {
                        "preview-only"
                    } else {
                        "dormant"
                    }
                    .to_string(),
                    weight: (1 + (u32::BITS - (1 + activity).leading_zeros() - 1)).min(9),
                }
            })
            .collect();
        let mut pairs = std::collections::BTreeMap::<(String, String), f32>::new();
        for (index, entry) in entries.iter().enumerate() {
            let Some(embedding) = entry.embedding.as_deref() else {
                continue;
            };
            let mut ranked = entries
                .iter()
                .enumerate()
                .filter_map(|(other_index, other)| {
                    if index == other_index {
                        return None;
                    }
                    other.embedding.as_deref().map(|other_embedding| {
                        (
                            rightkit_embed::cosine_similarity(embedding, other_embedding),
                            other_index,
                        )
                    })
                })
                .filter(|(score, _)| score.is_finite() && *score >= min_cosine)
                .collect::<Vec<_>>();
            ranked.sort_by(|left, right| {
                right
                    .0
                    .partial_cmp(&left.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| entries[left.1].id.cmp(&entries[right.1].id))
            });
            for (score, other_index) in ranked.into_iter().take(neighbors) {
                let (source, target) = if entry.id < entries[other_index].id {
                    (entry.id.clone(), entries[other_index].id.clone())
                } else {
                    (entries[other_index].id.clone(), entry.id.clone())
                };
                pairs
                    .entry((source, target))
                    .and_modify(|existing| *existing = existing.max(score))
                    .or_insert(score);
            }
        }
        let mut completeness = if total_entries > entries.len() {
            CortexCompletenessV1::lower_bound(
                "node_ceiling_truncated",
                entries.len().saturating_add(1),
                entries.len(),
                1,
            )
        } else {
            CortexCompletenessV1::exact(total_entries, entries.len(), 0)
        };
        if counter_read_failed {
            completeness.state = CortexCompletenessState::LowerBound;
            completeness.counts_exact = false;
            completeness.causes.push("counter_read_failed".to_owned());
        }
        if entries.len() > neighbors.saturating_add(1) {
            completeness.state = CortexCompletenessState::LowerBound;
            completeness.counts_exact = false;
            completeness
                .causes
                .push("neighbor_ceiling_applied".to_owned());
        }
        let ids_in_graph: HashSet<String> = entries.iter().map(|entry| entry.id.clone()).collect();
        let supersedes_edges = self.canonical_supersedes_edges(&ids_in_graph);
        RelationshipGraph {
            schema_version: 2,
            nodes,
            edges: pairs
                .into_iter()
                .map(|((source, target), score)| RelationshipGraphEdge {
                    source,
                    target,
                    kind: "semantic".to_string(),
                    score,
                })
                .chain(
                    supersedes_edges
                        .into_iter()
                        .map(|(source, target)| RelationshipGraphEdge {
                            source,
                            target,
                            kind: "supersedes".to_string(),
                            score: 1.0,
                        }),
                )
                .collect(),
            completeness,
        }
    }

    pub fn relationship_graph_json(
        &self,
        neighbors: usize,
        min_cosine: f32,
        anonymous: bool,
    ) -> serde_json::Value {
        let graph = self.relationship_graph(neighbors, min_cosine);
        if !anonymous {
            return serde_json::to_value(graph).unwrap_or_else(|_| {
                serde_json::json!({
                    "schema_version": 2,
                    "error": "relationship_graph_serialization_failed",
                    "completeness": CortexCompletenessV1::lower_bound(
                        "serialization_failed", 0, 0, 0
                    )
                })
            });
        }
        let mut nodes = graph.nodes;
        nodes.sort_by_key(|node| {
            let mut hasher = Sha256Hasher::new();
            hasher.update(node.id.as_bytes());
            hasher.finalize_bytes()
        });
        let indices = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id.clone(), index))
            .collect::<std::collections::HashMap<_, _>>();
        let mut scope_hashes = nodes
            .iter()
            .map(|node| sha256_bytes(node.scope.as_bytes()))
            .collect::<Vec<_>>();
        scope_hashes.sort();
        scope_hashes.dedup();
        let clusters = scope_hashes
            .iter()
            .enumerate()
            .map(|(index, digest)| (digest.clone(), index))
            .collect::<std::collections::HashMap<_, _>>();
        let anonymous_nodes = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let digest = sha256_bytes(node.scope.as_bytes());
                serde_json::json!({
                    "i": index,
                    "tier": node.tier.to_lowercase(),
                    "state": node.state,
                    "weight": node.weight,
                    "cluster": clusters[&digest],
                })
            })
            .collect::<Vec<_>>();
        let mut anonymous_edges = graph
            .edges
            .iter()
            .filter_map(|edge| {
                let source = *indices.get(&edge.source)?;
                let target = *indices.get(&edge.target)?;
                Some(serde_json::json!({
                    "s": source.min(target),
                    "t": source.max(target),
                    "kind": edge.kind,
                }))
            })
            .collect::<Vec<_>>();
        anonymous_edges.sort_by_key(|edge| {
            (
                edge.get("s").and_then(|value| value.as_u64()).unwrap_or(0),
                edge.get("t").and_then(|value| value.as_u64()).unwrap_or(0),
            )
        });
        serde_json::json!({
            "schema_version": 2,
            "nodes": anonymous_nodes,
            "edges": anonymous_edges,
            "completeness": graph.completeness,
        })
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<MemoryEntry> {
        let qvec = self.embed_query_cached(query);
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        MemoryRetriever::retrieve_hybrid(&registry, query, Some(&qvec), limit)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Explicit retrieval arm for native qualification/replay.  This is a
    /// read-only projection through the production Cortex retriever.
    pub fn search_with_arm(
        &self,
        query: &str,
        limit: usize,
        arm: rightkit_memory_core::retriever::RetrievalArm,
    ) -> Vec<MemoryEntry> {
        let qvec = self.embed_query_cached(query);
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        rightkit_memory_core::MemoryRetriever::retrieve_with_arm(
            &registry,
            arm,
            query,
            Some(&qvec),
            limit,
        )
        .into_iter()
        .cloned()
        .collect()
    }

    pub fn recall_scored_with_arm(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        arm: rightkit_memory_core::retriever::RetrievalArm,
    ) -> Vec<(MemoryEntry, f32)> {
        self.recall_scored_with_arm_at(
            query,
            limit,
            scopes,
            arm,
            crate::time::now_millis() as i64,
            false,
        )
    }

    pub fn recall_scored_with_arm_at(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        arm: rightkit_memory_core::retriever::RetrievalArm,
        as_of_ms: i64,
        include_expired: bool,
    ) -> Vec<(MemoryEntry, f32)> {
        let qvec = self.embed_query_cached(query);
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let eligible =
            (!scopes.is_empty()).then_some(scopes.iter().map(String::as_str).collect::<Vec<_>>());
        let fetch = limit.saturating_mul(4).max(limit.saturating_add(16));
        let candidates: Vec<&MemoryEntry> =
            rightkit_memory_core::MemoryRetriever::retrieve_with_arm(
                &registry,
                arm,
                query,
                Some(&qvec),
                fetch,
            );
        let candidate_ids: Vec<String> = candidates.iter().map(|entry| entry.id.clone()).collect();
        let lifecycle_ok = {
            let conn = self.db.lock();
            lifecycle_visible_ids_among(&conn, as_of_ms, include_expired, &candidate_ids, "")
                .unwrap_or_default()
        };
        candidates
            .into_iter()
            .filter(|entry| lifecycle_ok.contains(&entry.id))
            .filter(|entry| {
                eligible
                    .as_ref()
                    .is_none_or(|scopes| scopes.contains(&entry.scope_id.as_str()))
            })
            .take(limit)
            .map(|entry| {
                let score = entry
                    .embedding
                    .as_deref()
                    .map(|v| rightkit_embed::cosine_similarity(v, &qvec))
                    .unwrap_or(0.0);
                (entry.clone(), score)
            })
            .collect()
    }

    /// Deterministic tombstone qualification against isolated in-memory state.
    pub fn qualification_tombstone() -> serde_json::Value {
        let store = Self::new();
        let id = store.put(
            "qualification-tombstone",
            "tombstone probe",
            "global",
            MemoryTier::Semantic,
        );
        let deleted = store.delete(&id);
        let eligible = store.recall_eligible_ids_at(crate::time::now_millis() as i64, false);
        serde_json::json!({
            "probe": "tombstone",
            "status": if deleted && !eligible.contains(&id) { "pass" } else { "fail" },
            "deleted": deleted,
            "eligible_after_delete": eligible.contains(&id),
        })
    }

    pub fn qualification_lc03(name: &str) -> serde_json::Value {
        let store = Self::new();
        match name {
            "deadline-cancellation" => {
                let token = CancellationToken::new();
                token.cancel();
                let (hits, _, completeness) = store.recall_scored_detailed_timed_cancellable(
                    "qualification",
                    5,
                    &[],
                    false,
                    &token,
                );
                serde_json::json!({"probe":name,"status":if hits.is_empty() && completeness.causes.iter().any(|cause|cause=="cancelled") {"pass"} else {"fail"},"cancelled":hits.is_empty(),"causes":completeness.causes})
            }
            "scope-isolation" => {
                let left = store
                    .try_put(
                        "left",
                        "scope-isolation token",
                        "scope-left",
                        MemoryTier::Semantic,
                    )
                    .is_ok();
                let right = store
                    .try_put(
                        "right",
                        "scope-isolation token",
                        "scope-right",
                        MemoryTier::Semantic,
                    )
                    .is_ok();
                let hits = store.recall_scored_with_arm(
                    "scope-isolation token",
                    10,
                    &["scope-left".into()],
                    rightkit_memory_core::retriever::RetrievalArm::LexicalOnly,
                );
                serde_json::json!({"probe":name,"status":if left&&right&&hits.iter().all(|(entry,_)|entry.scope_id=="scope-left")&&hits.iter().any(|(entry,_)|entry.id=="scope-left/left") {"pass"} else {"fail"},"visibleScopes":hits.iter().map(|(entry,_)|entry.scope_id.clone()).collect::<Vec<_>>()})
            }
            "deduplicated-work" => {
                let first = store
                    .try_put(
                        "dedup",
                        "same production work",
                        "dedup-scope",
                        MemoryTier::Semantic,
                    )
                    .ok();
                let second = store
                    .try_put(
                        "dedup-copy",
                        "same production work",
                        "dedup-scope",
                        MemoryTier::Semantic,
                    )
                    .ok();
                serde_json::json!({"probe":name,"status":if first.is_some()&&second.as_ref()==first.as_ref(){"pass"}else{"fail"},"firstId":first,"secondId":second,"deduplicated":first.is_some()&&second.as_ref()==first.as_ref()})
            }
            _ => {
                serde_json::json!({"probe":name,"status":"unsupported","reason":"not an LC03 store scenario"})
            }
        }
    }

    pub fn last_recall_status(&self) -> Option<String> {
        self.last_recall_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn last_recall_lexical_mode(&self) -> Option<String> {
        self.last_recall_lexical_mode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn recall_eligible_ids_at(&self, as_of_ms: i64, include_expired: bool) -> HashSet<String> {
        let conn = self.db.lock();
        recall_eligible_ids_on(&conn, as_of_ms, include_expired).unwrap_or_default()
    }

    pub(super) fn recall_eligible_ids_among_at(
        &self,
        candidate_ids: &[String],
        as_of_ms: i64,
        include_expired: bool,
    ) -> HashSet<String> {
        let conn = self.db.lock();
        recall_eligible_ids_among(&conn, as_of_ms, include_expired, candidate_ids)
            .unwrap_or_default()
    }

    pub fn lifecycle_json_for(&self, id: &str) -> Result<serde_json::Value, String> {
        let conn = self.db.lock();
        conn.query_row(
            "SELECT effective_from_ms, effective_until_ms, expires_at_ms, review_after_ms,
                    priority_class, confidence, confidence_basis, lifecycle_state, superseded_by
             FROM memories WHERE id=?1",
            rusqlite::params![id],
            |row| {
                Ok(serde_json::json!({
                    "effectiveFromMs": row.get::<_, Option<i64>>(0)?,
                    "effectiveUntilMs": row.get::<_, Option<i64>>(1)?,
                    "expiresAtMs": row.get::<_, Option<i64>>(2)?,
                    "reviewAfterMs": row.get::<_, Option<i64>>(3)?,
                    "priorityClass": row.get::<_, String>(4)?,
                    "confidence": row.get::<_, Option<f64>>(5)?,
                    "confidenceBasis": row.get::<_, Option<String>>(6)?,
                    "state": row.get::<_, String>(7)?,
                    "supersededBy": row.get::<_, Option<String>>(8)?,
                }))
            },
        )
        .map_err(|error| format!("lifecycle lookup failed for {id}: {error}"))
    }

    pub(super) fn fts5_table_present(&self, conn: &rusqlite::Connection) -> Result<bool, String> {
        let sql: Option<String> = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name=?1",
                rusqlite::params![rightkit_memory_store::FTS5_TABLE],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("cortex_fts5 probe failed: {e}"))?;
        match sql {
            None => Ok(false),
            Some(sql) if sql.to_ascii_lowercase().contains("using fts5") => Ok(true),
            Some(_) => Err("cortex_fts5 exists but is not an FTS5 virtual table".into()),
        }
    }

    pub(super) fn fts5_lexical_hits(&self, query: &str, limit: usize) -> Option<Vec<LexicalHit>> {
        let conn = self.db.lock();
        match self.fts5_table_present(&conn) {
            Ok(false) => {
                *self
                    .last_recall_lexical_mode
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some("degraded:missing_table".to_string());
                None
            }
            Err(error) => {
                self.persist_error(format!("cortex_fts5 degraded: {error}"));
                *self
                    .last_recall_lexical_mode
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(format!("degraded:corrupt:{error}"));
                None
            }
            Ok(true) => {
                match rightkit_memory_store::Fts5Projection::new(&conn)
                    .search(query, None, None, None, limit, 0)
                {
                    Ok(hits) => {
                        *self
                            .last_recall_lexical_mode
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            Some("fts5".to_string());
                        Some(
                            hits.into_iter()
                                .map(|hit| LexicalHit::new(hit.record_id, hit.score))
                                .collect(),
                        )
                    }
                    Err(error) => {
                        self.persist_error(format!("cortex_fts5 search failed: {error}"));
                        *self
                            .last_recall_lexical_mode
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            Some(format!("degraded:search_error:{error}"));
                        None
                    }
                }
            }
        }
    }

    pub fn recall_lexical_bounded(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> (Vec<(MemoryEntry, f32)>, CortexCompletenessV1) {
        if limit == 0 {
            return (Vec::new(), CortexCompletenessV1::exact(0, 0, 0));
        }
        let registry = self
            .registry
            .read()
            .unwrap_or_else(|error| error.into_inner());
        let mut ranked = self
            .fts5_lexical_hits(query, limit.saturating_mul(4).max(64))
            .map(|hits| {
                hits.into_iter()
                    .filter_map(|hit| {
                        let entry = registry.get(&hit.record_id)?;
                        if !scopes.is_empty()
                            && !scopes.iter().any(|scope| scope == &entry.scope_id)
                        {
                            return None;
                        }
                        Some((entry.clone(), hit.score as f32))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| {
                let terms = rightkit_memory_core::MemoryRetriever::query_terms(query);
                registry
                    .all()
                    .into_iter()
                    .filter_map(|entry| {
                        if !scopes.is_empty()
                            && !scopes.iter().any(|scope| scope == &entry.scope_id)
                        {
                            return None;
                        }
                        let score =
                            rightkit_memory_core::MemoryRetriever::score_entry(entry, &terms)
                                as f32;
                        (score > 0.0).then(|| (entry.clone(), score))
                    })
                    .collect()
            });
        let eligible = self.lexical_eligible_ids(&ranked);
        ranked.retain(|(entry, _)| eligible.contains(&entry.id));
        ranked.sort_by(|left, right| {
            right
                .1
                .partial_cmp(&left.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        finish_lexical_recall(ranked, limit, None)
    }

    pub(super) fn lexical_eligible_ids(&self, ranked: &[(MemoryEntry, f32)]) -> HashSet<String> {
        let candidate_ids = ranked
            .iter()
            .map(|(entry, _)| entry.id.clone())
            .collect::<Vec<_>>();
        recall_eligible_ids_among(
            &self.db.lock(),
            crate::time::now_millis() as i64,
            false,
            &candidate_ids,
        )
        .unwrap_or_default()
    }

    pub fn recall_lexical_bounded_explicit(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> (Vec<(MemoryEntry, f32)>, CortexCompletenessV1) {
        if limit == 0 {
            return (Vec::new(), CortexCompletenessV1::exact(0, 0, 0));
        }
        let in_scope = |entry: &MemoryEntry| {
            scopes.is_empty() || scopes.iter().any(|scope| scope == &entry.scope_id)
        };
        let registry = self
            .registry
            .read()
            .unwrap_or_else(|error| error.into_inner());
        let fts = self.fts5_lexical_hits(query, limit.saturating_mul(4).max(64));
        let fts_unavailable = fts.is_none();
        let mut ranked: Vec<(MemoryEntry, f32)> = fts
            .unwrap_or_default()
            .into_iter()
            .filter_map(|hit| {
                let entry = registry.get(&hit.record_id)?;
                in_scope(entry).then(|| (entry.clone(), hit.score as f32))
            })
            .collect();
        let eligible = self.lexical_eligible_ids(&ranked);
        ranked.retain(|(entry, _)| eligible.contains(&entry.id));
        let mut fallback = false;
        if ranked.is_empty() {
            fallback = true;
            let terms = rightkit_memory_core::MemoryRetriever::query_terms(query);
            let all = registry.len().max(1);
            ranked = rightkit_memory_core::retriever::MemoryRetriever::retrieve_with_arm(
                &registry,
                rightkit_memory_core::retriever::RetrievalArm::LexicalOnly,
                query,
                None,
                all,
            )
            .into_iter()
            .filter(|entry| in_scope(entry))
            .map(|entry| {
                let matched =
                    rightkit_memory_core::MemoryRetriever::score_entry(entry, &terms) - entry.score;
                (entry.clone(), matched.round().max(1.0) as f32)
            })
            .collect();
            let eligible = self.lexical_eligible_ids(&ranked);
            ranked.retain(|(entry, _)| eligible.contains(&entry.id));
            *self
                .last_recall_lexical_mode
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(if fts_unavailable {
                "scan_fallback:fts_unavailable".to_owned()
            } else {
                "scan_fallback:fts_empty".to_owned()
            });
        } else {
            ranked.sort_by(|left, right| {
                right
                    .1
                    .partial_cmp(&left.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| left.0.id.cmp(&right.0.id))
            });
        }
        finish_lexical_recall(
            ranked,
            limit,
            fallback.then_some(LEXICAL_SCAN_FALLBACK_CAUSE),
        )
    }

    pub fn recall_scored(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> Vec<(MemoryEntry, f32)> {
        self.recall_scored_at(
            query,
            limit,
            scopes,
            crate::time::now_millis() as i64,
            false,
        )
    }

    pub fn recall_scored_at(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        as_of_ms: i64,
        include_expired: bool,
    ) -> Vec<(MemoryEntry, f32)> {
        self.recall_scored_detailed_timed_at(
            query,
            limit,
            scopes,
            RecallWindow {
                as_of_ms,
                include_expired,
                graph_enabled: None,
            },
            None,
        )
        .0
        .into_iter()
        .map(|hit| (hit.entry, hit.score))
        .collect()
    }

    pub fn recall_scored_timed(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> (Vec<(MemoryEntry, f32)>, RecallStageElapsed) {
        let (hits, elapsed, _) = self.recall_scored_detailed_timed_at(
            query,
            limit,
            scopes,
            RecallWindow {
                as_of_ms: crate::time::now_millis() as i64,
                include_expired: false,
                graph_enabled: None,
            },
            None,
        );
        let hits = hits.into_iter().map(|hit| (hit.entry, hit.score)).collect();
        (hits, elapsed)
    }

    pub fn recall_scored_detailed(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> Vec<ScoredRecallHit> {
        self.recall_scored_detailed_timed_at(
            query,
            limit,
            scopes,
            RecallWindow {
                as_of_ms: crate::time::now_millis() as i64,
                include_expired: false,
                graph_enabled: None,
            },
            None,
        )
        .0
    }

    pub fn recall_scored_detailed_timed_cancellable(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        graph_enabled: bool,
        cancellation: &CancellationToken,
    ) -> (
        Vec<ScoredRecallHit>,
        RecallStageElapsed,
        CortexCompletenessV1,
    ) {
        self.recall_scored_detailed_timed_at(
            query,
            limit,
            scopes,
            RecallWindow {
                as_of_ms: crate::time::now_millis() as i64,
                include_expired: false,
                graph_enabled: Some(graph_enabled),
            },
            Some(cancellation),
        )
    }

    pub(super) fn recall_scored_detailed_timed_at(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        window: RecallWindow,
        cancellation: Option<&CancellationToken>,
    ) -> (
        Vec<ScoredRecallHit>,
        RecallStageElapsed,
        CortexCompletenessV1,
    ) {
        let RecallWindow {
            as_of_ms,
            include_expired,
            graph_enabled,
        } = window;
        *self
            .last_recall_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        *self
            .last_recall_lexical_mode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        let mut elapsed = RecallStageElapsed::default();
        if limit == 0 {
            return (Vec::new(), elapsed, CortexCompletenessV1::exact(0, 0, 0));
        }
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            return (
                Vec::new(),
                elapsed,
                CortexCompletenessV1::lower_bound("cancelled", 0, 0, 0),
            );
        }
        let link_enabled = !scopes.is_empty() && graph_enabled.unwrap_or(true);
        let link_slots = if link_enabled && limit > 1 {
            (limit / 5).clamp(1, 8).min(limit - 1)
        } else {
            0
        };
        let direct_limit = limit - link_slots;
        let candidate_limit = limit.saturating_mul(4).max(limit);
        let embed_started = Instant::now();
        let qvec = self.embed_query_cached(query);
        elapsed.embed_ms = embed_started.elapsed().as_secs_f64() * 1000.0;
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            return (
                Vec::new(),
                elapsed,
                CortexCompletenessV1::lower_bound("cancelled", 0, 0, 0),
            );
        }
        let lock_started = Instant::now();
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let lock_ms = lock_started.elapsed().as_secs_f64() * 1000.0;
        let recall_started = Instant::now();
        let fts5_lexical = self.fts5_lexical_hits(query, candidate_limit.saturating_mul(4).max(64));
        let mut direct_candidates: Vec<(MemoryEntry, f32)> = if scopes.is_empty() {
            let retrieved = if let Some(lexical_hits) = fts5_lexical.as_ref() {
                MemoryRetriever::retrieve_hybrid_with_lexical_hits(
                    &registry,
                    lexical_hits,
                    Some(&qvec),
                    candidate_limit,
                    None,
                )
            } else {
                MemoryRetriever::retrieve_hybrid_indexed(
                    &registry,
                    query,
                    Some(&qvec),
                    candidate_limit,
                    None,
                )
            };
            retrieved
                .into_iter()
                .map(|e| {
                    let cos = e
                        .embedding
                        .as_deref()
                        .map(|emb| rightkit_embed::cosine_similarity(&qvec, emb))
                        .unwrap_or(0.0);
                    (e.clone(), cos)
                })
                .collect()
        } else {
            let mut ranked = Vec::<(usize, MemoryEntry, f32)>::new();
            let mut seen = std::collections::HashSet::<String>::new();
            let per_scope_limit = candidate_limit.max(SCOPED_CANDIDATE_FLOOR);
            for (scope_rank, scope) in scopes.iter().enumerate() {
                if cancellation.is_some_and(CancellationToken::is_cancelled) {
                    break;
                }
                let scope_filter = [scope.as_str()];
                let retrieved = if let Some(lexical_hits) = fts5_lexical.as_ref() {
                    MemoryRetriever::retrieve_hybrid_with_lexical_hits(
                        &registry,
                        lexical_hits,
                        Some(&qvec),
                        per_scope_limit,
                        Some(&scope_filter),
                    )
                } else {
                    MemoryRetriever::retrieve_hybrid_indexed(
                        &registry,
                        query,
                        Some(&qvec),
                        per_scope_limit,
                        Some(&scope_filter),
                    )
                };
                for e in retrieved {
                    if !seen.insert(e.id.clone()) {
                        continue;
                    }
                    let cos = e
                        .embedding
                        .as_deref()
                        .map(|emb| rightkit_embed::cosine_similarity(&qvec, emb))
                        .unwrap_or(0.0);
                    ranked.push((scope_rank, e.clone(), cos));
                }
            }
            let chain_len = scopes.len();
            ranked.sort_by(|a, b| {
                let a_scope_bonus =
                    chain_len.saturating_sub(a.0 + 1) as f32 * SCOPE_CHAIN_SOFT_BONUS;
                let b_scope_bonus =
                    chain_len.saturating_sub(b.0 + 1) as f32 * SCOPE_CHAIN_SOFT_BONUS;
                let a_score = a.2 + a_scope_bonus;
                let b_score = b.2 + b_scope_bonus;
                b_score
                    .partial_cmp(&a_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            ranked
                .into_iter()
                .take(candidate_limit)
                .map(|(_, entry, cos)| (entry, cos))
                .collect()
        };
        elapsed.recall_ms = lock_ms + recall_started.elapsed().as_secs_f64() * 1000.0;
        let candidate_ids = direct_candidates
            .iter()
            .map(|(entry, _)| entry.id.clone())
            .collect::<Vec<_>>();
        let observed_considered = candidate_ids.len();
        let eligible_ids =
            self.recall_eligible_ids_among_at(&candidate_ids, as_of_ms, include_expired);
        let confidence_abstained =
            !candidate_ids.is_empty() && candidate_ids.iter().all(|id| !eligible_ids.contains(id));
        direct_candidates.retain(|(entry, _)| eligible_ids.contains(&entry.id));
        let rank_started = Instant::now();
        if scopes.is_empty() {
            direct_candidates
                .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            direct_candidates.truncate(candidate_limit);
        }
        drop(registry);

        for (entry, score) in &mut direct_candidates {
            *score = utility_recall_score(entry, *score);
        }
        direct_candidates
            .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        let direct_refs = direct_candidates
            .iter()
            .map(|(entry, _)| entry)
            .collect::<Vec<_>>();
        let mut history = self
            .effectiveness_history
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        history.extend(self.gate_history_for(&direct_refs));
        let gate = EffectivenessGate::default();
        direct_candidates.retain(|(entry, _)| gate.should_inject(&history, &entry.id));

        let mut hits = direct_candidates
            .iter()
            .take(direct_limit)
            .cloned()
            .collect::<Vec<_>>();
        let mut linked_ids = std::collections::HashSet::<String>::new();
        let cancelled_before_graph = cancellation.is_some_and(CancellationToken::is_cancelled);
        if link_slots > 0 && !cancelled_before_graph {
            let seed_ids = hits
                .iter()
                .map(|(entry, _)| entry.id.clone())
                .collect::<Vec<_>>();
            let mut seen = seed_ids
                .iter()
                .cloned()
                .collect::<std::collections::HashSet<_>>();
            let linked = self.linked_neighbors(&seed_ids, scopes, link_slots.saturating_mul(4));
            let linked_refs = linked.iter().map(|(entry, _)| entry).collect::<Vec<_>>();
            history.extend(self.gate_history_for(&linked_refs));
            let linked_candidate_ids = linked
                .iter()
                .map(|(entry, _)| entry.id.clone())
                .collect::<Vec<_>>();
            let linked_eligible_ids =
                self.recall_eligible_ids_among_at(&linked_candidate_ids, as_of_ms, include_expired);
            for (entry, score) in linked {
                if !linked_eligible_ids.contains(&entry.id) {
                    continue;
                }
                let score = utility_recall_score(&entry, score);
                if gate.should_inject(&history, &entry.id) && seen.insert(entry.id.clone()) {
                    linked_ids.insert(entry.id.clone());
                    hits.push((entry, score));
                }
                if hits.len() >= limit {
                    break;
                }
            }
        }
        let mut seen = hits
            .iter()
            .map(|(entry, _)| entry.id.clone())
            .collect::<std::collections::HashSet<_>>();
        for (entry, score) in direct_candidates.into_iter().skip(direct_limit) {
            if hits.len() >= limit {
                break;
            }
            if seen.insert(entry.id.clone()) {
                hits.push((entry, score));
            }
        }
        let hits: Vec<ScoredRecallHit> = hits
            .into_iter()
            .map(|(entry, score)| ScoredRecallHit {
                origin: if linked_ids.contains(&entry.id) {
                    "link"
                } else {
                    "semantic"
                },
                entry,
                score,
            })
            .collect();
        if confidence_abstained && hits.is_empty() {
            *self
                .last_recall_status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some("insufficient_confidence".to_string());
        }
        elapsed.rank_ms = rank_started.elapsed().as_secs_f64() * 1000.0;
        let completeness = if cancelled_before_graph
            || cancellation.is_some_and(CancellationToken::is_cancelled)
        {
            CortexCompletenessV1::lower_bound(
                "cancelled",
                observed_considered,
                hits.len(),
                observed_considered.saturating_sub(hits.len()),
            )
        } else if observed_considered > hits.len() {
            CortexCompletenessV1::lower_bound(
                if hits.len() >= limit {
                    "ceiling_truncated"
                } else {
                    "candidate_filtered_or_truncated"
                },
                observed_considered,
                hits.len(),
                observed_considered.saturating_sub(hits.len()),
            )
        } else {
            CortexCompletenessV1::exact(observed_considered, hits.len(), 0)
        };
        (hits, elapsed, completeness)
    }

    pub fn scopes(&self) -> Vec<String> {
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let mut s: Vec<String> = registry.all().iter().map(|e| e.scope_id.clone()).collect();
        s.sort();
        s.dedup();
        s
    }

    pub(super) fn retrieval_tier_for(&self, goal: &str) -> RetrievalTier {
        let features = RoutingPolicy::features(goal);
        self.routing_policy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .route(&features)
    }

    pub fn context_for(&self, goal: &str, limit: usize) -> Option<String> {
        *self
            .last_recall_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        let terms = keywords_of(goal);
        let eval_gate = MemoryRetrievalEvalGate::default();
        let effectiveness_gate = EffectivenessGate::default();
        let mut token_accounting = ContextTokenAccounting::new(MEMORY_TOKEN_BUDGET);
        let tier = self.retrieval_tier_for(goal);
        *self
            .last_route
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((RoutingPolicy::features(goal), tier));
        let qvec = self.embed_query_cached(goal);
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());

        let candidates = match tier {
            RetrievalTier::Low => MemoryRetriever::retrieve(&registry, goal, limit * 3),
            RetrievalTier::Mid => {
                MemoryRetriever::retrieve_hybrid(&registry, goal, Some(&qvec), limit * 2)
            }
            RetrievalTier::High => {
                MemoryRetriever::retrieve_hybrid(&registry, goal, Some(&qvec), limit * 3)
            }
        }
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
        drop(registry);

        let candidate_ids = candidates
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>();
        let eligible_ids = self.recall_eligible_ids_among_at(
            &candidate_ids,
            crate::time::now_millis() as i64,
            false,
        );
        let confidence_abstained =
            !candidate_ids.is_empty() && candidate_ids.iter().all(|id| !eligible_ids.contains(id));
        let filtered = eval_gate
            .filter(candidates.iter().collect())
            .into_iter()
            .filter(|entry| eligible_ids.contains(&entry.id))
            .cloned()
            .collect::<Vec<_>>();
        if confidence_abstained {
            *self
                .last_recall_status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some("insufficient_confidence".to_string());
        }
        let mut effectiveness_history = self
            .effectiveness_history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let filtered_refs = filtered.iter().collect::<Vec<_>>();
        effectiveness_history.extend(self.gate_history_for(&filtered_refs));

        let relevant: Vec<&MemoryEntry> = filtered
            .iter()
            .filter(|h| effectiveness_gate.should_inject(&effectiveness_history, &h.id))
            .filter(|h| {
                let content = h.content.to_lowercase();
                let lexical = terms.iter().any(|t| {
                    content.contains(t.as_str())
                        || h.keywords.iter().any(|k| k.eq_ignore_ascii_case(t))
                });
                let semantic = h
                    .embedding
                    .as_deref()
                    .map(|e| rightkit_embed::cosine_similarity(e, &qvec) >= SEMANTIC_THRESHOLD)
                    .unwrap_or(false);
                lexical || semantic
            })
            .collect();

        let mut block_entries = Vec::new();
        for entry in relevant.into_iter().take(limit) {
            if token_accounting.would_exceed(&entry.content) {
                break;
            }
            token_accounting.add(&entry.content);
            block_entries.push(entry);
        }

        if block_entries.is_empty() {
            None
        } else {
            let ids = block_entries
                .iter()
                .map(|entry| entry.id.clone())
                .collect::<Vec<_>>();
            *self
                .pending_injections
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = ids.clone();
            let block = block_entries
                .into_iter()
                .map(|h| format!("- {}\n", h.content))
                .collect::<String>();
            if let Err(error) =
                self.record_injections_observed(&ids, &MemoryEventContext::default())
            {
                stderr_line!("[memory] context injection event failed: {error}");
            }
            Some(block)
        }
    }

    pub fn context(&self, goal: &str) -> Option<String> {
        self.context_for(goal, RETRIEVE_LIMIT)
    }

    pub fn len(&self) -> usize {
        self.registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn log_recall_to(
        &self,
        sink: crate::memdb::RecallLogSink,
        row: &crate::memdb::RecallLog<'_>,
    ) -> Result<(), String> {
        let crate::memdb::RecallLog {
            ts,
            client,
            session_id,
            trace_id,
            ..
        } = *row;
        let client = client.unwrap_or("unknown");
        let session_id = session_id
            .map(|value| opaque_correlation_token(value, "session"))
            .unwrap_or_else(|| {
                opaque_correlation_token(&format!("recall:{client}:{ts}"), "session")
            });
        let trace_id = trace_id
            .map(|value| opaque_correlation_token(value, "trace"))
            .unwrap_or_else(|| opaque_correlation_token(&format!("recall:{client}:{ts}"), "trace"));
        let turn_id = opaque_correlation_token(&trace_id, "turn");
        self.db.log_recall_to(
            sink,
            &crate::memdb::RecallLog {
                client: Some(client),
                session_id: Some(&session_id),
                trace_id: Some(&trace_id),
                installation_id: Some(&self.operation_attribution.installation_id),
                service_instance_id: Some(&self.operation_attribution.service_instance_id),
                turn_id: Some(&turn_id),
                ..*row
            },
        )
    }

    pub fn client_recall_counts(&self) -> Vec<(String, u64)> {
        self.db.client_recall_counts()
    }

    pub fn assign_context_policy(
        &self,
        session_id: &str,
        surface: &str,
        policy_version: &str,
        control_pct: u8,
        task_class: &str,
    ) -> Result<String, String> {
        let session_id = session_id.trim();
        let surface = surface.trim();
        let policy_version = policy_version.trim();
        let task_class = task_class.trim();
        if session_id.is_empty() || surface.is_empty() || policy_version.is_empty() {
            return Err("session_id, surface, and policy_version are required".into());
        }
        if control_pct > 100 {
            return Err("control_pct must be between 0 and 100".into());
        }
        if session_id.chars().count() > 160
            || surface.chars().count() > 64
            || policy_version.chars().count() > 80
        {
            return Err("policy assignment identifier too long".into());
        }
        let mut hash = Sha256Hasher::new();
        hash.update(policy_version.as_bytes());
        hash.update(&[0]);
        hash.update(surface.as_bytes());
        hash.update(&[0]);
        hash.update(session_id.as_bytes());
        let digest = hash.finalize_bytes();
        let mut prefix = [0u8; 8];
        prefix.copy_from_slice(&digest[..8]);
        let bucket = u64::from_be_bytes(prefix) % 100;
        let cohort = if bucket < u64::from(control_pct) {
            "control"
        } else {
            "candidate"
        };
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| format!("policy assignment transaction failed: {e}"))?;
        tx.execute(
            "INSERT OR IGNORE INTO context_policy_assignment
             (session_id, surface, policy_version, cohort, assigned_at, task_class)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                session_id,
                surface,
                policy_version,
                cohort,
                crate::time::now_iso(),
                if task_class.is_empty() {
                    "unknown"
                } else {
                    task_class
                },
            ],
        )
        .map_err(|e| format!("policy assignment insert failed: {e}"))?;
        let persisted = tx
            .query_row(
                "SELECT cohort FROM context_policy_assignment
                 WHERE session_id=?1 AND surface=?2 AND policy_version=?3",
                rusqlite::params![session_id, surface, policy_version],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| format!("policy assignment load failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("policy assignment commit failed: {e}"))?;
        Ok(persisted)
    }
}
