use super::*;

impl MemoryStore {
    pub fn linked_neighbors(
        &self,
        seed_ids: &[String],
        scopes: &[String],
        limit: usize,
    ) -> Vec<(MemoryEntry, f32)> {
        const NEIGHBOR_SCORE: f32 = 0.3;
        if seed_ids.is_empty() || limit == 0 {
            return Vec::new();
        }
        let slugs: Vec<(String, String)> = {
            let conn = self.db.lock();
            let mut stmt = match conn.prepare("SELECT dst_slug FROM links WHERE src_id = ?1") {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
            let mut out = Vec::new();
            for sid in seed_ids {
                if let Ok(rows) = stmt.query_map(rusqlite::params![sid], |r| r.get::<_, String>(0))
                {
                    out.extend(rows.flatten().map(|slug| (sid.clone(), slug)));
                }
            }
            out
        };
        if slugs.is_empty() {
            return Vec::new();
        }
        let reg = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let seed_set: std::collections::HashSet<&String> = seed_ids.iter().collect();
        let mut graph = MemoryGraph::new();
        for sid in seed_ids {
            graph.add_node(diagnostic_node(sid));
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for (seed_id, slug) in &slugs {
            for scope in scopes {
                let cand_id = format!("{scope}/{slug}");
                if seed_set.contains(&cand_id) || !seen.insert(cand_id.clone()) {
                    continue;
                }
                if let Some(entry) = reg.get(&cand_id) {
                    graph.add_node(diagnostic_node(&cand_id));
                    graph.add_edge(MemoryEdge {
                        from: seed_id.clone(),
                        to: cand_id.clone(),
                        relation: "wikilink".to_string(),
                        created_at: String::new(),
                    });
                    out.push((entry.clone(), NEIGHBOR_SCORE));
                    break;
                }
            }
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    pub(super) fn persist_entry(&self, entry: &MemoryEntry) -> Result<(), String> {
        self.persist_entry_with_metadata(entry, &MemoryRecordMetadata::default())
    }

    pub(super) fn persist_entry_with_metadata(
        &self,
        entry: &MemoryEntry,
        metadata: &MemoryRecordMetadata,
    ) -> Result<(), String> {
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("memory transaction failed: {e}")))?;
        let existed = tx
            .query_row(
                "SELECT 1 FROM memories WHERE id = ?1",
                rusqlite::params![entry.id],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| self.persist_error(format!("memory event lookup failed: {e}")))?
            .is_some();
        self.persist_entry_with_record_on(&tx, entry, &crate::time::now_iso(), &[], metadata)?;
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: if existed { "update" } else { "put" },
                memory_id: Some(&entry.id),
                scope_id: Some(&entry.scope_id),
                context: &MemoryEventContext::default(),
                quantity: 1,
                metadata: None,
            },
        )
        .map_err(|e| self.persist_error(format!("memory lifecycle event failed: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("memory commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    pub(super) fn delete_entry(
        &self,
        id: &str,
        context: &MemoryEventContext,
    ) -> Result<(), String> {
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("memory delete transaction failed: {e}")))?;
        crate::cortex_lifecycle::migrate_agent_sources(&tx)
            .map_err(|e| self.persist_error(format!("memory delete schema upgrade failed: {e}")))?;
        let snapshot = tx
            .query_row(
                "SELECT scope_id, artifact_family, producer, record_type
                   FROM memories WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        MemoryRecordMetadata {
                            artifact_family: row.get(1)?,
                            producer: row.get(2)?,
                            record_type: row.get(3)?,
                        },
                    ))
                },
            )
            .optional()
            .map_err(|e| {
                self.persist_error(format!("memory delete lookup failed for {id}: {e}"))
            })?;
        purge_identified_vector(&tx, id).map_err(|e| self.persist_error(e))?;
        tx.execute("DELETE FROM memories WHERE id = ?1", rusqlite::params![id])
            .map_err(|e| self.persist_error(format!("memory delete failed for {id}: {e}")))?;
        self.sync_fts5_projection_on(&tx, id)?;
        // Link targets are words out of the deleted text.
        tx.execute("DELETE FROM links WHERE src_id = ?1", rusqlite::params![id])
            .map_err(|e| self.persist_error(format!("link cleanup failed for {id}: {e}")))?;
        tx.execute(
            "INSERT INTO deletions (id, deleted_at) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET deleted_at=excluded.deleted_at",
            rusqlite::params![id, crate::time::now_iso()],
        )
        .map_err(|e| {
            self.persist_error(format!("memory deletion tombstone failed for {id}: {e}"))
        })?;
        if let Some((scope_id, metadata)) = snapshot.as_ref() {
            log_memory_event(
                &self.operation_attribution,
                &tx,
                MemoryEvent {
                    kind: "delete",
                    memory_id: Some(id),
                    scope_id: Some(scope_id),
                    context,
                    quantity: 1,
                    metadata: Some(metadata),
                },
            )
            .map_err(|e| self.persist_error(format!("memory delete event failed for {id}: {e}")))?;
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("memory delete commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        let _ = self
            .registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        self.clear_last_persist_error();
        Ok(())
    }

    pub fn dream_now(&self, today: &str) -> Result<DreamStatus, String> {
        self.dream_now_observed(today, &MemoryEventContext::new("curate"))
    }

    pub fn dream_now_observed(
        &self,
        today: &str,
        context: &MemoryEventContext,
    ) -> Result<DreamStatus, String> {
        self.dream_now_inner(today, context, None)
            .map(|(status, _)| status)
    }

    pub fn dream_now_guarded(
        &self,
        today: &str,
        guard: &crate::background_review::CurateGuard,
    ) -> Result<
        (
            DreamStatus,
            Vec<crate::background_review::ReviewGuardRefusal>,
        ),
        String,
    > {
        self.dream_now_inner(today, &MemoryEventContext::new("curate"), Some(guard))
    }

    pub(super) fn dream_now_inner(
        &self,
        today: &str,
        context: &MemoryEventContext,
        guard: Option<&crate::background_review::CurateGuard>,
    ) -> Result<
        (
            DreamStatus,
            Vec<crate::background_review::ReviewGuardRefusal>,
        ),
        String,
    > {
        let policy = DreamAgentPolicy::restricted();
        let as_of_ms = crate::time::now_millis() as i64;
        let eligible_ids = self.recall_eligible_ids_at(as_of_ms, false);
        let entries = self
            .registry
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .all()
            .into_iter()
            .filter(|entry| eligible_ids.contains(&entry.id))
            .cloned()
            .collect::<Vec<_>>();
        let expected_corpus = dream_registry_digest(&entries)?;
        // Adapt records are sealed: consolidating one would rewrite its text.
        let sealed: HashSet<String> = {
            let conn = self.db.lock();
            let mut statement = conn
                .prepare("SELECT id FROM memories WHERE artifact_family='adapt'")
                .map_err(|e| self.persist_error(format!("dream adapt lookup failed: {e}")))?;
            let ids: HashSet<String> = statement
                .query_map([], |row| row.get(0))
                .and_then(Iterator::collect)
                .map_err(|e| self.persist_error(format!("dream adapt lookup failed: {e}")))?;
            ids
        };
        *self
            .dream_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = DreamStatus {
            agent_id: "dream-memory".into(),
            status: "running".into(),
            model: policy.model.clone(),
            shell_allowed: policy.shell_allowed,
            read_count: entries.len(),
            consolidated_count: 0,
            pruned_count: 0,
            quarantined_count: 0,
            duplicate_quarantined_count: 0,
        };

        if policy.shell_allowed {
            return Err("dream agent policy unexpectedly allows shell".into());
        }
        let mut refusals: Vec<crate::background_review::ReviewGuardRefusal> = Vec::new();
        let planned: Vec<MemoryEntry> = match guard {
            Some(guard) => {
                let unguarded = consolidate_dream_memories(&entries, today);
                for id in unguarded
                    .consolidated
                    .iter()
                    .flat_map(|item| item.source_ids.iter())
                    .chain(unguarded.duplicate_quarantine_ids.iter())
                    .chain(unguarded.quarantined_ids.iter())
                {
                    if guard.protected.contains(id)
                        && !refusals.iter().any(|refusal| {
                            matches!(refusal, crate::background_review::ReviewGuardRefusal::ProtectedTarget { memory_id, .. } if memory_id == id)
                        })
                    {
                        refusals.push(
                            crate::background_review::ReviewGuardRefusal::ProtectedTarget {
                                proposal_id: "curate".to_owned(),
                                memory_id: id.clone(),
                            },
                        );
                    }
                }
                entries
                    .iter()
                    .filter(|entry| !guard.protected.contains(&entry.id))
                    .cloned()
                    .collect()
            }
            None => entries.clone(),
        };
        let planned: Vec<MemoryEntry> = planned
            .into_iter()
            .filter(|entry| !sealed.contains(&entry.id))
            .collect();
        let mut plan = consolidate_dream_memories(&planned, today);
        let prepared_embeddings = plan
            .consolidated
            .iter()
            .map(|consolidated| {
                let content = consolidated.content.trim();
                if consolidated.id.is_empty() || content.is_empty() {
                    return Err("dream consolidation produced an empty id or content".into());
                }
                self.embed_for_write(content)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut consolidated_entries = Vec::with_capacity(plan.consolidated.len());
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("dream transaction failed: {e}")))?;
        let current_eligible = recall_eligible_ids_on(&tx, as_of_ms, false).map_err(|error| {
            self.persist_error(format!("dream eligibility lookup failed: {error}"))
        })?;
        let current_corpus = dream_database_digest(&tx, &current_eligible)?;
        if current_corpus != expected_corpus {
            let error = "memory DB changed while dream consolidation was preparing writes";
            self.dream_status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .status = format!("failed: {error}");
            return Err(error.into());
        }
        let expired_ids = expired_curation_ids_on(&tx, as_of_ms)
            .map_err(|error| self.persist_error(format!("dream expired lookup failed: {error}")))?;
        plan.quarantined_ids.extend(expired_ids.iter().cloned());
        plan.quarantined_ids.sort();
        plan.quarantined_ids.dedup();
        if let Some(guard) = guard {
            plan.quarantined_ids.retain(|id| {
                let keep = !guard.protected.contains(id);
                if !keep {
                    refusals.push(
                        crate::background_review::ReviewGuardRefusal::ProtectedTarget {
                            proposal_id: "curate".to_owned(),
                            memory_id: id.clone(),
                        },
                    );
                }
                keep
            });
        }
        let mut never_exposed = Vec::with_capacity(plan.quarantined_ids.len());
        for id in &plan.quarantined_ids {
            if expired_ids.contains(id) {
                never_exposed.push(id.clone());
                continue;
            }
            let exposure = tx
                .query_row(
                    "SELECT m.inject_count,
                            EXISTS(
                                SELECT 1 FROM memory_event_log e
                                WHERE e.memory_id = m.id
                                  AND e.event_kind IN ('put', 'update', 'curate_consolidate')
                            )
                     FROM memories m WHERE m.id = ?1",
                    rusqlite::params![id],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("dream exposure lookup failed for {id}: {e}"))
                })?
                .unwrap_or((0, false));
            if exposure.0 == 0 && exposure.1 {
                never_exposed.push(id.clone());
            }
        }
        plan.quarantined_ids = never_exposed;
        if let Some(guard) = guard {
            let touched: std::collections::BTreeSet<&str> = plan
                .consolidated
                .iter()
                .map(|item| item.id.as_str())
                .chain(plan.duplicate_quarantine_ids.iter().map(String::as_str))
                .chain(plan.quarantined_ids.iter().map(String::as_str))
                .collect();
            if !guard
                .ledger
                .is_cleared(crate::background_review::CURATE_ROUTE)
            {
                let mut lines: Vec<String> = Vec::new();
                for item in &plan.consolidated {
                    lines.push(
                        serde_json::json!({
                            "route": crate::background_review::CURATE_ROUTE,
                            "kind": "consolidate",
                            "id": item.id,
                            "sources": item.source_ids,
                        })
                        .to_string(),
                    );
                }
                for (kind, ids) in [
                    ("quarantine_duplicate", &plan.duplicate_quarantine_ids),
                    ("quarantine_low_effectiveness", &plan.quarantined_ids),
                ] {
                    for id in ids {
                        lines.push(
                            serde_json::json!({
                                "route": crate::background_review::CURATE_ROUTE,
                                "kind": kind,
                                "id": id,
                            })
                            .to_string(),
                        );
                    }
                }
                guard
                    .record_dry_run(&lines)
                    .map_err(|error| self.persist_error(format!("curate dry run: {error}")))?;
                refusals.push(crate::background_review::ReviewGuardRefusal::DryRunOnly {
                    route: crate::background_review::CURATE_ROUTE.to_owned(),
                });
                let status = DreamStatus {
                    agent_id: "dream-memory".into(),
                    status: "dry_run".into(),
                    model: policy.model,
                    shell_allowed: policy.shell_allowed,
                    read_count: entries.len(),
                    consolidated_count: 0,
                    pruned_count: 0,
                    quarantined_count: 0,
                    duplicate_quarantined_count: 0,
                };
                *self
                    .dream_status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = status.clone();
                return Ok((status, refusals));
            }
            if let Err(refusal) = crate::background_review::check_touched_breaker(
                touched.len(),
                entries.len(),
                guard.percent,
            ) {
                let reason = format!("{}: {refusal:?}", refusal.code());
                self.dream_status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .status = format!("failed: {reason}");
                return Err(reason);
            }
        }
        for (consolidated, embedding) in plan.consolidated.iter().zip(prepared_embeddings) {
            let content = consolidated.content.trim();
            let (access, created_at, mut metadata) = tx
                .query_row(
                    "SELECT access_count, created_at, artifact_family, producer, record_type
                       FROM memories WHERE id = ?1",
                    rusqlite::params![consolidated.id],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            MemoryRecordMetadata {
                                artifact_family: r.get(2)?,
                                producer: r.get(3)?,
                                record_type: r.get(4)?,
                            },
                        ))
                    },
                )
                .map_err(|e| {
                    self.persist_error(format!(
                        "dream counter load failed for {}: {e}",
                        consolidated.id
                    ))
                })?;
            let entry = MemoryEntry {
                id: consolidated.id.clone(),
                tier: MemoryTier::Semantic,
                embedding: Some(embedding),
                content: content.to_string(),
                keywords: consolidated.keywords.clone(),
                score: 0.9,
                created_at,
                access_count: access as u32,
                scope_id: consolidated.scope_id.clone(),
            };
            let updated_at = crate::time::now_iso();
            // A pushed row keeps its producer: only a push may replace it.
            if !crate::memory_provenance::is_reserved_producer(&metadata.producer) {
                metadata.producer = "dream_memory".to_string();
            }
            self.persist_entry_with_record_on(
                &tx,
                &entry,
                &updated_at,
                &consolidated.source_ids,
                &metadata,
            )?;
            log_memory_event(
                &self.operation_attribution,
                &tx,
                MemoryEvent {
                    kind: "curate_consolidate",
                    memory_id: Some(&entry.id),
                    scope_id: Some(&entry.scope_id),
                    context,
                    quantity: 1,
                    metadata: Some(&metadata),
                },
            )
            .map_err(|e| {
                self.persist_error(format!(
                    "dream consolidate event failed for {}: {e}",
                    entry.id
                ))
            })?;
            consolidated_entries.push(entry);
        }
        if !plan.duplicate_quarantine_ids.is_empty() || !plan.quarantined_ids.is_empty() {
            crate::cortex_lifecycle::migrate_agent_sources(&tx).map_err(|e| {
                self.persist_error(format!("quarantine schema upgrade failed: {e}"))
            })?;
        }
        for (id, reason, event_kind, fail_prefix) in plan
            .duplicate_quarantine_ids
            .iter()
            .map(|id| {
                (
                    id,
                    "duplicate_consolidated",
                    "curate_quarantine_duplicate",
                    "dream duplicate quarantine",
                )
            })
            .chain(plan.quarantined_ids.iter().map(|id| {
                (
                    id,
                    "low_effectiveness",
                    "curate_quarantine",
                    "dream quarantine",
                )
            }))
        {
            let snapshot = tx
                .query_row(
                    "SELECT scope_id, artifact_family, producer, record_type
                       FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            MemoryRecordMetadata {
                                artifact_family: row.get(1)?,
                                producer: row.get(2)?,
                                record_type: row.get(3)?,
                            },
                        ))
                    },
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("{fail_prefix} lookup failed for {id}: {e}"))
                })?;
            let quarantined_at = crate::time::now_iso();
            tx.execute(
                "INSERT INTO memory_quarantine
                    (id, tier, content, keywords, score, created_at, updated_at, access_count,
                     embedding_q, scope_id, inject_count, content_hash, embed_model,
                     source_ids, authority, influence_class, lifecycle_state, effective_from_ms,
                     effective_until_ms, expires_at_ms, review_after_ms, superseded_by,
                     priority_class, confidence, confidence_basis, quarantined_at, reason,
                     sensitivity, derivation, artifact_family, producer, record_type)
                 SELECT id, tier, content, keywords, score, created_at, updated_at, access_count,
                        embedding_q, scope_id, inject_count, content_hash, embed_model,
                        source_ids, authority, influence_class, lifecycle_state, effective_from_ms,
                        effective_until_ms, expires_at_ms, review_after_ms, superseded_by,
                        priority_class, confidence, confidence_basis, ?2, ?3,
                        -- CTX-004: quarantining is a disposition change, not a
                        -- lineage change. Sensitivity is re-bound conservatively
                        -- to `restricted` (the row is now withheld from recall);
                        -- `derivation` carries the row's existing lineage
                        -- forward verbatim rather than being re-guessed.
                        ?4, derivation, artifact_family, producer, record_type
                   FROM memories WHERE id = ?1
                 ON CONFLICT(id) DO UPDATE SET
                    tier=excluded.tier, content=excluded.content, keywords=excluded.keywords,
                    score=excluded.score, created_at=excluded.created_at,
                    updated_at=excluded.updated_at, access_count=excluded.access_count,
                    embedding_q=excluded.embedding_q,
                    scope_id=excluded.scope_id, inject_count=excluded.inject_count,
                    content_hash=excluded.content_hash, embed_model=excluded.embed_model,
                    source_ids=excluded.source_ids, authority=excluded.authority,
                    influence_class=excluded.influence_class, lifecycle_state=excluded.lifecycle_state,
                    effective_from_ms=excluded.effective_from_ms, effective_until_ms=excluded.effective_until_ms,
                    expires_at_ms=excluded.expires_at_ms, review_after_ms=excluded.review_after_ms,
                    superseded_by=excluded.superseded_by, priority_class=excluded.priority_class,
                    confidence=excluded.confidence, confidence_basis=excluded.confidence_basis,
                    quarantined_at=excluded.quarantined_at,
                    reason=excluded.reason,
                    sensitivity=excluded.sensitivity, derivation=excluded.derivation,
                    artifact_family=excluded.artifact_family, producer=excluded.producer,
                    record_type=excluded.record_type",
                rusqlite::params![id, quarantined_at, reason, classify_sensitivity(true)],
            )
            .map_err(|e| {
                self.persist_error(format!("{fail_prefix} persist failed for {id}: {e}"))
            })?;
            purge_identified_vector(&tx, id).map_err(|e| self.persist_error(e))?;
            tx.execute("DELETE FROM memories WHERE id = ?1", rusqlite::params![id])
                .map_err(|e| {
                    self.persist_error(format!("{fail_prefix} removal failed for {id}: {e}"))
                })?;
            self.sync_fts5_projection_on(&tx, id)?;
            if let Some((scope_id, metadata)) = snapshot.as_ref() {
                log_memory_event(
                    &self.operation_attribution,
                    &tx,
                    MemoryEvent {
                        kind: event_kind,
                        memory_id: Some(id.as_str()),
                        scope_id: Some(scope_id),
                        context,
                        quantity: 1,
                        metadata: Some(metadata),
                    },
                )
                .map_err(|e| {
                    self.persist_error(format!("{fail_prefix} event failed for {id}: {e}"))
                })?;
            }
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("dream commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        {
            let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
            for id in &plan.duplicate_quarantine_ids {
                registry.remove(id);
            }
            for id in &plan.quarantined_ids {
                registry.remove(id);
            }
            for entry in consolidated_entries {
                registry.insert(entry);
            }
        }

        let status = DreamStatus {
            agent_id: "dream-memory".into(),
            status: "completed".into(),
            model: policy.model,
            shell_allowed: policy.shell_allowed,
            read_count: entries.len(),
            consolidated_count: plan.consolidated.len(),
            pruned_count: 0,
            quarantined_count: plan.quarantined_ids.len(),
            duplicate_quarantined_count: plan.duplicate_quarantine_ids.len(),
        };
        *self
            .dream_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = status.clone();
        Ok((status, refusals))
    }

    /// Latest DreamStatus for the agent roster surface.
    #[allow(dead_code)]
    pub fn dream_status(&self) -> DreamStatus {
        self.dream_status.lock().unwrap().clone()
    }

    pub fn quarantined_ids(&self) -> Vec<String> {
        let conn = self.db.lock();
        let mut ids = conn
            .prepare("SELECT id FROM memory_quarantine ORDER BY id")
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default();
        ids.sort();
        ids
    }

    pub fn restore_quarantined(&self, id: &str) -> Result<bool, String> {
        let lock = MtimeLock::acquire(self.db_path.clone());
        lock.verify()?;
        let recorded_metadata = self
            .db
            .lock()
            .query_row(
                "SELECT artifact_family, producer, record_type
                   FROM memory_quarantine WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| {
                self.persist_error(format!(
                    "quarantine restore metadata lookup failed: {error}"
                ))
            })?
            .and_then(|recorded| match recorded {
                (Some(artifact_family), Some(producer), Some(record_type)) => {
                    Some(MemoryRecordMetadata {
                        artifact_family,
                        producer,
                        record_type,
                    })
                }
                _ => None,
            });
        // A row quarantined without them has only the event log to go by.
        let logged_metadata = self
            .db
            .lock_events()
            .query_row(
                "SELECT artifact_family, producer FROM context_event_log
                  WHERE artifact_id=?1 ORDER BY seq DESC LIMIT 1",
                rusqlite::params![stable_artifact_id(id)],
                |row| {
                    Ok(MemoryRecordMetadata {
                        artifact_family: row.get(0)?,
                        producer: row.get(1)?,
                        record_type: "memory".to_string(),
                    })
                },
            )
            .optional()
            .map_err(|error| {
                self.persist_error(format!(
                    "quarantine restore metadata lookup failed: {error}"
                ))
            })?
            .unwrap_or_default();
        let restored_metadata = recorded_metadata.unwrap_or(logged_metadata);

        let quarantine_origin: Option<(String, String, String, String, String)> = self
            .db
            .lock()
            .query_row(
                "SELECT content, scope_id, tier, source_ids, reason
                   FROM memory_quarantine WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    ))
                },
            )
            .optional()
            .map_err(|error| {
                self.persist_error(format!(
                    "quarantine restore lookup failed for {id}: {error}"
                ))
            })?;
        let Some((content, scope_id, tier_json, source_ids_json, reason)) = quarantine_origin
        else {
            return Ok(false);
        };
        if reason.starts_with("admission_conflict:") {
            let name = id
                .strip_prefix(&format!("{scope_id}/"))
                .unwrap_or(id)
                .to_string();
            let taken: Option<String> = self
                .db
                .lock()
                .query_row(
                    "SELECT content FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("quarantine restore lookup failed for {id}: {e}"))
                })?;
            if taken.is_some_and(|taken| taken != content) {
                return Err(format!(
                    "{id} was not restored: another text is stored under that id and would be \
                     replaced; both are unchanged"
                ));
            }
            let tier: MemoryTier = serde_json::from_str(&tier_json).map_err(|e| {
                self.persist_error(format!("quarantine restore tier invalid for {id}: {e}"))
            })?;
            let source_ids: Vec<String> = serde_json::from_str(&source_ids_json).map_err(|e| {
                self.persist_error(format!(
                    "quarantine restore source_ids invalid for {id}: {e}"
                ))
            })?;
            let context = MemoryEventContext::new("quarantine_restore");
            let now = crate::time::now_iso();
            let disposition = self.try_admit_idempotent_observed(
                PutRecord {
                    name: &name,
                    content: &content,
                    scope: &scope_id,
                    tier,
                },
                &now,
                &source_ids,
                &context,
                &MemoryLifecycleInputV1::default(),
                AdmitOptions {
                    supplied_metadata: Some(&restored_metadata),
                    reviewed: true,
                    ..AdmitOptions::default()
                },
            )?;
            if !matches!(
                disposition,
                AdmissionDispositionV1::ConflictQuarantined { .. }
            ) {
                self.db
                    .lock()
                    .execute(
                        "DELETE FROM memory_quarantine WHERE id = ?1",
                        rusqlite::params![id],
                    )
                    .map_err(|e| {
                        self.persist_error(format!("quarantine cleanup failed for {id}: {e}"))
                    })?;
            }
            self.db
                .lock()
                .execute("DELETE FROM deletions WHERE id = ?1", rusqlite::params![id])
                .map_err(|e| {
                    self.persist_error(format!("quarantine tombstone cleanup failed for {id}: {e}"))
                })?;
            return Ok(true);
        }

        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|e| {
            self.persist_error(format!("quarantine restore transaction failed: {e}"))
        })?;
        let restored = tx
            .execute(
                "INSERT INTO memories
                    (id, tier, content, keywords, score, created_at, updated_at, access_count,
                     embedding_q, scope_id, inject_count, content_hash, embed_model,
                     source_ids, authority, influence_class, lifecycle_state, effective_from_ms,
                     effective_until_ms, expires_at_ms, review_after_ms, superseded_by,
                     priority_class, confidence, confidence_basis, sensitivity, derivation)
                 SELECT id, tier, content, keywords, score, created_at, updated_at, access_count,
                        embedding_q, scope_id, inject_count, content_hash, embed_model,
                        source_ids, authority, influence_class, lifecycle_state, effective_from_ms,
                        effective_until_ms, expires_at_ms, review_after_ms, superseded_by,
                        priority_class, confidence, confidence_basis,
                        -- CTX-004: leaving quarantine lifts the disposition-based
                        -- restriction, so sensitivity re-binds through the same
                        -- classifier (?2). Derivation is rewritten below to record
                        -- the promotion, keeping the row's prior lineage inside it.
                        ?2, derivation
                   FROM memory_quarantine WHERE id = ?1
                 ON CONFLICT(id) DO NOTHING",
                rusqlite::params![id, classify_sensitivity(false)],
            )
            .map_err(|e| self.persist_error(format!("quarantine restore failed for {id}: {e}")))?;
        if restored == 0 {
            return Ok(false);
        }
        let prior_derivation: String = tx
            .query_row(
                "SELECT derivation FROM memories WHERE id=?1",
                rusqlite::params![id],
                |row| row.get(0),
            )
            .map_err(|e| {
                self.persist_error(format!(
                    "quarantine restore derivation read failed for {id}: {e}"
                ))
            })?;
        let promoted_derivation = serde_json::json!({
            "kind": "promoted_from_quarantine",
            "prior": serde_json::from_str::<serde_json::Value>(&prior_derivation)
                .unwrap_or(serde_json::Value::String(prior_derivation.clone())),
        })
        .to_string();
        tx.execute(
            "UPDATE memories SET artifact_family=?2, producer=?3, record_type=?4, derivation=?5 WHERE id=?1",
            rusqlite::params![
                id,
                restored_metadata.artifact_family,
                restored_metadata.producer,
                restored_metadata.record_type,
                promoted_derivation,
            ],
        )
        .map_err(|error| {
            self.persist_error(format!(
                "quarantine restore metadata failed for {id}: {error}"
            ))
        })?;
        rightkit_memory_store::memdb::stamp_named_scopes_on(&tx).map_err(|error| {
            self.persist_error(format!("quarantine restore scope failed for {id}: {error}"))
        })?;
        tx.execute(
            "DELETE FROM memory_quarantine WHERE id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| self.persist_error(format!("quarantine cleanup failed for {id}: {e}")))?;
        tx.execute("DELETE FROM deletions WHERE id = ?1", rusqlite::params![id])
            .map_err(|e| {
                self.persist_error(format!("quarantine tombstone cleanup failed for {id}: {e}"))
            })?;
        self.sync_fts5_projection_on(&tx, id)?;
        let context = MemoryEventContext::new("quarantine_restore");
        let scope_id = tx
            .query_row(
                "SELECT scope_id FROM memories WHERE id = ?1",
                rusqlite::params![id],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| {
                self.persist_error(format!("restored scope lookup failed for {id}: {e}"))
            })?;
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: "quarantine_restore",
                memory_id: Some(id),
                scope_id: Some(&scope_id),
                context: &context,
                quantity: 1,
                metadata: Some(&restored_metadata),
            },
        )
        .map_err(|e| {
            self.persist_error(format!("quarantine restore event failed for {id}: {e}"))
        })?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("quarantine restore commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;

        let restored_entry = {
            let conn = self.db.lock();
            let row = conn
                .query_row(
                    "SELECT id, tier, content, keywords, score, created_at, access_count,
                            embedding_q, scope_id
                       FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, f64>(4)?,
                            row.get::<_, String>(5)?,
                            row.get::<_, i64>(6)?,
                            row.get::<_, Option<Vec<u8>>>(7)?,
                            row.get::<_, String>(8)?,
                        ))
                    },
                )
                .optional()
                .map_err(|e| format!("restored memory {id} reload failed: {e}"))?
                .ok_or_else(|| format!("restored memory {id} disappeared after commit"))?;
            let (
                id,
                tier,
                content,
                keywords,
                score,
                created_at,
                access_count,
                embedding_q,
                scope_id,
            ) = row;
            if access_count < 0 {
                return Err(format!("restored memory {id} has negative access_count"));
            }
            let embedding = match embedding_q {
                Some(blob) => Some(quantized_blob_to_embedding(&blob).ok_or_else(|| {
                    format!("restored memory {id} has invalid quantized embedding")
                })?),
                None => None,
            };
            MemoryEntry {
                id: id.clone(),
                tier: serde_json::from_str(&tier)
                    .map_err(|e| format!("restored memory {id} has invalid tier: {e}"))?,
                content,
                keywords: serde_json::from_str(&keywords)
                    .map_err(|e| format!("restored memory {id} has invalid keywords: {e}"))?,
                score,
                created_at,
                access_count: access_count as u32,
                embedding,
                scope_id,
            }
        };
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(restored_entry);
        self.clear_last_persist_error();
        Ok(true)
    }

    /// Record the experience of a finished run.
    pub fn record_run(&self, goal: &str, succeeded: bool, summary: &str) {
        let outcome = if succeeded {
            "succeeded"
        } else {
            "did not complete"
        };
        let content = format!("Goal \"{goal}\" {outcome}. {summary}");
        let entry = MemoryEntry {
            id: format!(
                "mem-{}-{}",
                crate::time::now_millis(),
                MEM_SEQ.fetch_add(1, Ordering::Relaxed)
            ),
            tier: MemoryTier::Episodic,
            embedding: Some(self.embedder.embed(&content)),
            content,
            keywords: keywords_of(goal),
            // Successful runs are more worth remembering than failed ones.
            score: if succeeded { 1.0 } else { 0.3 },
            created_at: crate::time::now_iso(),
            access_count: 0,
            // P2 will thread the active project; default 'global' until then.
            scope_id: rightkit_memory_core::default_scope(),
        };
        if self.persist_entry(&entry).is_ok() {
            self.registry
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(entry);
        }

        let injected = std::mem::take(&mut *self.pending_injections.lock().unwrap());
        if !injected.is_empty() {
            if let Err(error) = self.record_outcomes(&injected, succeeded) {
                stderr_line!("[memory] task outcome event failed: {error}");
            }
            let mut history = self.effectiveness_history.lock().unwrap();
            for entry_id in injected {
                history.push(MemoryUsageRecord::legacy(entry_id, true, succeeded));
            }
            evict_effectiveness_history(&mut history, EFFECTIVENESS_HISTORY_CAP);
        }

        if let Some((features, tier)) = self.last_route.lock().unwrap().take() {
            let cost = match tier {
                RetrievalTier::Low => 1.0,
                RetrievalTier::Mid => 2.0,
                RetrievalTier::High => 5.0,
            };
            self.routing_policy
                .lock()
                .unwrap()
                .reward(&features, tier, succeeded, cost);
        }
    }

    pub(super) fn record_outcomes(&self, ids: &[String], succeeded: bool) -> Result<(), String> {
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("outcome transaction failed: {e}")))?;
        let context = MemoryEventContext::default();
        for id in ids {
            let scope_id = tx
                .query_row(
                    "SELECT scope_id FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| self.persist_error(format!("outcome scope load failed: {e}")))?;
            if let Some(scope_id) = scope_id.as_deref() {
                log_memory_event(
                    &self.operation_attribution,
                    &tx,
                    MemoryEvent {
                        kind: if succeeded {
                            "outcome_success"
                        } else {
                            "outcome_failure"
                        },
                        memory_id: Some(id),
                        scope_id: Some(scope_id),
                        context: &context,
                        quantity: 1,
                        metadata: None,
                    },
                )
                .map_err(|e| self.persist_error(format!("outcome event failed: {e}")))?;
            }
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("outcome commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    pub fn record_feedback(&self, rec: &FeedbackRecord) -> Result<(), String> {
        self.record_feedback_observed(rec, &MemoryEventContext::default())
    }

    pub(super) fn resolve_cited_verdict(
        &self,
        rec: &FeedbackRecord,
        canonical_trace: &str,
        legacy_artifact_id: &str,
        memory_artifact_id: &str,
        provider_artifact_id: &str,
    ) -> Result<bool, String> {
        let verdict_ref = match rec.verdict_ref.as_deref().map(str::trim) {
            Some(r) if !r.is_empty() => r,
            _ => return Ok(false),
        };
        let resolves = self
            .db
            .lock_events()
            .query_row(
                "SELECT 1 FROM context_event_log
                   WHERE event_id = ?1 AND phase = 'verdict.recorded' AND status = 'success'
                     AND trace_id = ?2
                     AND (artifact_id IN (?3, ?4, ?5) OR artifact_sha256 = ?6)
                  LIMIT 1",
                rusqlite::params![
                    verdict_ref,
                    canonical_trace,
                    legacy_artifact_id,
                    memory_artifact_id,
                    provider_artifact_id,
                    rec.content_sha256,
                ],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| self.persist_error(format!("verdict resolution lookup failed: {e}")))?
            .is_some();
        if !resolves {
            return Ok(false);
        }
        let already_consumed_elsewhere = self
            .db
            .lock()
            .query_row(
                "SELECT 1 FROM context_feedback
                   WHERE verdict_ref = ?1 AND verified = 1 AND candidate_id != ?2
                  LIMIT 1",
                rusqlite::params![verdict_ref, rec.candidate_id],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| self.persist_error(format!("verdict reuse lookup failed: {e}")))?
            .is_some();
        Ok(!already_consumed_elsewhere)
    }

    pub(super) fn record_feedback_observed(
        &self,
        rec: &FeedbackRecord,
        context: &MemoryEventContext,
    ) -> Result<(), String> {
        rec.validate()?;
        let canonical_trace = opaque_correlation_token(&rec.trace_id, "trace");
        let legacy_artifact_id = stable_artifact_id(&rec.candidate_id);
        let full_digest = content_hash(&rec.candidate_id);
        let memory_artifact_id = format!("memory.{full_digest}");
        let provider_artifact_id = format!("artifact.{full_digest}");
        if rec.source == FeedbackSource::CitedVerdict
            && !self.resolve_cited_verdict(
                rec,
                &canonical_trace,
                &legacy_artifact_id,
                &memory_artifact_id,
                &provider_artifact_id,
            )?
        {
            return Err(format!(
                "feedback: cited-verdict row for candidate {:?} has an unresolvable verdict_ref {:?}; refusing to persist (MEM-024 fail-closed)",
                rec.candidate_id, rec.verdict_ref
            ));
        }
        let feedback_target = self
            .db
            .lock_events()
            .query_row(
                "SELECT event_id, artifact_id, artifact_family, producer
                   FROM context_event_log
                  WHERE trace_id=?1 AND artifact_id IN (?2, ?3, ?4)
                    AND phase IN ('block.delivered','candidate.admitted','candidate.retrieved')
                  ORDER BY CASE phase
                    WHEN 'block.delivered' THEN 0
                    WHEN 'candidate.admitted' THEN 1
                    ELSE 2 END, seq DESC LIMIT 1",
                rusqlite::params![
                    canonical_trace,
                    legacy_artifact_id,
                    memory_artifact_id,
                    provider_artifact_id
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| self.persist_error(format!("feedback link lookup failed: {error}")))?;
        let artifact_id = feedback_target
            .as_ref()
            .map(|target| target.1.clone())
            .unwrap_or(legacy_artifact_id);
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|error| self.persist_error(format!("feedback transaction failed: {error}")))?;
        let ts = crate::time::now_iso();
        tx.execute(
            "INSERT INTO context_feedback
                 (trace_id, candidate_id, content_sha256, outcome, verified, verdict_ref, scope_id, ts)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(trace_id, candidate_id) DO UPDATE SET
                 content_sha256=excluded.content_sha256, outcome=excluded.outcome,
                 verified=excluded.verified, verdict_ref=excluded.verdict_ref,
                 scope_id=excluded.scope_id, ts=excluded.ts",
            rusqlite::params![
                canonical_trace,
                rec.candidate_id,
                rec.content_sha256,
                outcome_str(rec.outcome),
                rec.verified() as i64,
                rec.verdict_ref,
                rec.scope_id,
                ts,
            ],
        )
        .map_err(|e| self.persist_error(format!("feedback upsert failed: {e}")))?;
        let metadata = if let Some(target) = feedback_target.as_ref() {
            MemoryRecordMetadata {
                artifact_family: target.2.clone(),
                producer: target.3.clone(),
                record_type: "memory".to_string(),
            }
        } else {
            metadata_for_on(&tx, &rec.candidate_id).map_err(|error| {
                self.persist_error(format!("feedback metadata load failed: {error}"))
            })?
        };
        let event_id = format!("feedback.{}", rightkit_logs::identity::random_uuid());
        let event = ContextEvent {
            schema_version: 1,
            event_id: event_id.clone(),
            ts,
            installation_id: self.operation_attribution.installation_id.clone(),
            service_instance_id: self.operation_attribution.service_instance_id.clone(),
            workspace_id: self.operation_attribution.workspace_id.clone(),
            client: registry_token(&context.surface, "unknown"),
            client_version: None,
            producer: registry_token(&metadata.producer, "manual"),
            producer_version: None,
            session_id: normalized_session(context),
            turn_id: None,
            trace_id: canonical_trace.clone(),
            span_id: opaque_correlation_token(&event_id, "span"),
            parent_span_id: None,
            artifact_family: registry_token(&metadata.artifact_family, "memory"),
            provider: "cortex".to_string(),
            provider_version: Some(crate::paths::HOST_BUILD.to_string()),
            release_generation: Some(crate::release_identity::release_generation()),
            phase: "feedback.recorded".to_string(),
            operation: "evaluate".to_string(),
            status: "success".to_string(),
            reason_code: Some(outcome_str(rec.outcome).to_string()),
            scope_id: Some(opaque_token(&rec.scope_id, "scope")),
            artifact_id: Some(artifact_id.clone()),
            artifact_sha256: (rec.content_sha256.len() == 64
                && rec
                    .content_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit()))
            .then(|| rec.content_sha256.to_ascii_lowercase()),
            traffic_class: "production".to_string(),
            policy_version: None,
            policy_activation_sha256: None,
            cohort: None,
            task_class: None,
            source_generation: None,
            duration_ms: None,
            quantity: Some(1),
            token_count: None,
            char_count: None,
            meta: None,
            measurements: vec![ContextEventMeasurement {
                name: "verified".to_string(),
                value: MeasurementValue::Boolean(rec.verified()),
                unit: "boolean".to_string(),
            }],
            links: feedback_target
                .as_ref()
                .map(|target| ContextEventLink {
                    relation: "feedback_for".to_string(),
                    target_event_id: target.0.clone(),
                })
                .into_iter()
                .collect(),
        };
        let mut events = vec![event];
        if rec.verified() {
            let value_event_id = format!("value.{}", rightkit_logs::identity::random_uuid());
            let (phase, status, reason_code) = match rec.outcome {
                Outcome::Used => ("candidate.used", "success", None),
                Outcome::Ignored => ("candidate.ignored", "success", None),
                Outcome::Contradicted => (
                    "candidate.contradicted",
                    "contradicted",
                    Some("verified_contradiction".to_string()),
                ),
            };
            events.push(ContextEvent {
                schema_version: 1,
                event_id: value_event_id.clone(),
                ts: crate::time::now_iso(),
                installation_id: self.operation_attribution.installation_id.clone(),
                service_instance_id: self.operation_attribution.service_instance_id.clone(),
                workspace_id: self.operation_attribution.workspace_id.clone(),
                client: registry_token(&context.surface, "unknown"),
                client_version: None,
                producer: registry_token(&metadata.producer, "manual"),
                producer_version: None,
                session_id: normalized_session(context),
                turn_id: None,
                trace_id: canonical_trace.clone(),
                span_id: opaque_correlation_token(&value_event_id, "span"),
                parent_span_id: Some(opaque_correlation_token(&event_id, "span")),
                artifact_family: registry_token(&metadata.artifact_family, "memory"),
                provider: "cortex".to_string(),
                provider_version: Some(crate::paths::HOST_BUILD.to_string()),
                release_generation: Some(crate::release_identity::release_generation()),
                phase: phase.to_string(),
                operation: "evaluate".to_string(),
                status: status.to_string(),
                reason_code,
                scope_id: Some(opaque_token(&rec.scope_id, "scope")),
                artifact_id: Some(artifact_id.clone()),
                artifact_sha256: (rec.content_sha256.len() == 64
                    && rec
                        .content_sha256
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit()))
                .then(|| rec.content_sha256.to_ascii_lowercase()),
                traffic_class: "production".to_string(),
                policy_version: None,
                policy_activation_sha256: None,
                cohort: None,
                task_class: None,
                source_generation: None,
                duration_ms: None,
                quantity: Some(1),
                token_count: None,
                char_count: None,
                meta: None,
                measurements: Vec::new(),
                links: feedback_target
                    .as_ref()
                    .map(|target| ContextEventLink {
                        relation: "outcome_for".to_string(),
                        target_event_id: target.0.clone(),
                    })
                    .into_iter()
                    .collect(),
            });
        }
        append_context_events_on(&tx, &ContextEventBatch { events })
            .map_err(|error| self.persist_error(format!("feedback telemetry failed: {error}")))?;
        tx.commit()
            .map_err(|error| self.persist_error(format!("feedback commit failed: {error}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    /// BM07: admit a durable `supports`/`contradicts`/`derived_from` edge
    /// between two already-persisted memories, in one transaction opened and
    /// committed here.
    ///
    /// This finishes the CTX-017 residual: `supersedes` already had a
    /// same-transaction durable path (`apply_lifecycle_input_on` below, which
    /// records the `supersedes` edge alongside the supersession it
    /// describes); `supports`/`contradicts`/`derived_from` were structurally
    /// admissible in `rightkit_memory_store::memdb` — the schema, admission gate and
    /// traversal filter all already existed — but no production caller ever
    /// durably ingested one, so they were convergence-ready but not durably
    /// traversable. `relation` must be one of those three (use
    /// `apply_lifecycle_input_on`'s `supersedes` path to retire a fact — this
    /// method never changes `memories.lifecycle_state`). Both endpoints must
    /// already exist in the same scope, so an edge to a target this write
    /// cannot see is refused rather than silently dropped, and self-reference
    /// is refused so an edge can never assert a relation to itself.
    pub fn record_evidence_relation(
        &self,
        source_id: &str,
        target_id: &str,
        relation: &str,
        provenance_producer: &str,
    ) -> Result<(), String> {
        if !matches!(relation, "supports" | "contradicts" | "derived_from") {
            return Err(format!(
                "record_evidence_relation only admits supports/contradicts/derived_from, not {relation}"
            ));
        }
        if source_id == target_id {
            return Err(format!("{relation} cannot reference self"));
        }
        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|error| {
            self.persist_error(format!("evidence relation transaction failed: {error}"))
        })?;
        let source_scope: Option<String> = tx
            .query_row(
                "SELECT scope_id FROM memories WHERE id=?1",
                rusqlite::params![source_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some(source_scope) = source_scope else {
            return Err(format!("{relation} source is missing"));
        };
        let target_scope: Option<String> = tx
            .query_row(
                "SELECT scope_id FROM memories WHERE id=?1",
                rusqlite::params![target_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some(target_scope) = target_scope else {
            return Err(format!("{relation} target is missing"));
        };
        if source_scope != target_scope {
            return Err(format!("{relation} must remain in one scope"));
        }
        let provenance_ref = format!(
            "evidence-relation-{}",
            &content_hash(&format!("{source_id}:{relation}:{target_id}"))[..32]
        );
        rightkit_memory_store::memdb::MemDb::record_canonical_relation_on(
            &tx,
            &rightkit_memory_store::memdb::CanonicalRelationEdge {
                source_id: source_id.to_string(),
                target_id: target_id.to_string(),
                relation: relation.to_string(),
                provenance_producer: provenance_producer.to_string(),
                provenance_ref,
                created_at: crate::time::now_iso(),
            },
        )
        .map_err(|rejection| format!("{relation} relation rejected: {}", rejection.code()))?;
        tx.commit().map_err(|error| {
            self.persist_error(format!("evidence relation commit failed: {error}"))
        })?;
        drop(conn);
        self.clear_last_persist_error();
        Ok(())
    }

    pub(super) fn apply_lifecycle_input_on(
        &self,
        tx: &rusqlite::Transaction<'_>,
        replacement: &MemoryEntry,
        lifecycle: &MemoryLifecycleInputV1,
        context: &MemoryEventContext,
    ) -> Result<(), String> {
        let Some(subject_id) = lifecycle.supersedes.as_deref() else {
            return Ok(());
        };
        if subject_id == replacement.id {
            return Err("lifecycle supersedes cannot reference self".into());
        }
        let subject: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT scope_id, lifecycle_state, superseded_by FROM memories WHERE id=?1",
                rusqlite::params![subject_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some((scope, state, successor)) = subject else {
            return Err("lifecycle supersedes target is missing".into());
        };
        if scope != replacement.scope_id {
            return Err("lifecycle supersedes must remain in one scope".into());
        }
        let effective_at = lifecycle
            .effective_from_ms
            .unwrap_or_else(|| crate::time::now_millis() as i64);
        let event_id = format!(
            "lifecycle-put-{}",
            &content_hash(&format!("{subject_id}:{}:{effective_at}", replacement.id))[..32]
        );
        let event = MemoryLifecycleEventV1::superseded(
            event_id.clone(),
            subject_id,
            &replacement.id,
            &replacement.scope_id,
            effective_at,
            &context.surface,
            "A1",
            "lifecycle_input",
            "lifecycle_input",
        );
        let meta = serde_json::to_string(&event).map_err(|error| error.to_string())?;
        if state == "superseded" && successor.as_deref() == Some(replacement.id.as_str()) {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT meta FROM memory_event_log WHERE event_uid=?1",
                    rusqlite::params![event_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| error.to_string())?;
            return if existing.as_deref() == Some(meta.as_str()) {
                Ok(())
            } else {
                Err("lifecycle supersession conflicts with existing event".into())
            };
        }
        if state != "active" || successor.is_some() {
            return Err("lifecycle supersedes subject is not active".into());
        }
        let mut cursor = replacement.id.clone();
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(cursor.clone()) || cursor == subject_id {
                return Err("lifecycle supersedes cycle".into());
            }
            let next: Option<Option<String>> = tx
                .query_row(
                    "SELECT superseded_by FROM memories WHERE id=?1",
                    rusqlite::params![cursor],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| error.to_string())?;
            match next {
                Some(Some(next)) => cursor = next,
                Some(None) => break,
                None => return Err("lifecycle replacement is missing".into()),
            }
        }
        let updated = tx.execute(
            "UPDATE memories SET lifecycle_state='superseded', superseded_by=?1, effective_until_ms=?2 WHERE id=?3 AND lifecycle_state='active' AND superseded_by IS NULL",
            rusqlite::params![replacement.id, effective_at, subject_id],
        ).map_err(|error| error.to_string())?;
        if updated != 1 {
            return Err("lifecycle supersedes subject is not active".into());
        }
        rightkit_memory_store::memdb::MemDb::record_canonical_relation_on(
            tx,
            &rightkit_memory_store::memdb::CanonicalRelationEdge {
                source_id: replacement.id.clone(),
                target_id: subject_id.to_string(),
                relation: "supersedes".into(),
                provenance_producer: "cortex.lifecycle".into(),
                provenance_ref: event_id.clone(),
                created_at: crate::time::now_iso(),
            },
        )
        .map_err(|rejection| {
            format!(
                "lifecycle supersedes relation rejected: {}",
                rejection.code()
            )
        })?;
        tx.execute(
            "INSERT INTO memory_event_log (ts, event_kind, memory_id, surface, scope_id, quantity, meta, event_uid, installation_id, client, artifact_id, identity_status) VALUES (?1, 'superseded', ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, 'observed')",
            rusqlite::params![crate::time::now_iso(), subject_id, context.surface, replacement.scope_id, meta, event_id, self.operation_attribution.installation_id, context.surface, stable_artifact_id(subject_id)],
        ).map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn close_unresolved_deliveries(
        &self,
        observed_since: &str,
        observed_through: &str,
        max_deliveries: usize,
    ) -> Result<usize, String> {
        let valid_cutoff = |value: &str| {
            value.len() >= 20
                && value.len() <= 40
                && value.ends_with('Z')
                && value.contains('T')
                && value.bytes().all(|byte| {
                    byte.is_ascii_digit() || matches!(byte, b'-' | b':' | b'.' | b'T' | b'Z')
                })
        };
        if !valid_cutoff(observed_since) || !valid_cutoff(observed_through) {
            return Err("closure requires RFC3339 UTC observation bounds".to_string());
        }
        if observed_since >= observed_through {
            return Err("closure observation bounds must be increasing".to_string());
        }
        if !(1..=10_000).contains(&max_deliveries) {
            return Err("closure max_deliveries must be within 1..=10000".to_string());
        }

        let mut conn = self.db.lock_events();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("unknown closure transaction failed: {e}")))?;
        let mut statement = tx
            .prepare(
                "SELECT d.event_id,d.installation_id,d.service_instance_id,d.workspace_id,
                        d.client,d.client_version,d.producer,d.producer_version,d.session_id,
                        d.turn_id,d.trace_id,d.span_id,d.artifact_family,d.provider,d.provider_version,
                        d.release_generation,d.scope_id,d.artifact_id,d.artifact_sha256,
                        d.traffic_class,d.policy_version,d.policy_activation_sha256,d.cohort,d.task_class,
                        d.source_generation
                   FROM context_event_log d
                  WHERE d.phase='block.delivered' AND d.status='success'
                    AND d.traffic_class='production'
                    AND d.ts>=?1 AND d.ts<=?2
                    AND NOT EXISTS (
                        SELECT 1 FROM context_event_link link
                         WHERE link.target_event_id=d.event_id
                           AND link.relation='outcome_for'
                    )
                  ORDER BY d.seq ASC LIMIT ?",
            )
            .map_err(|e| self.persist_error(format!("unknown closure query prepare failed: {e}")))?;
        let deliveries = statement
            .query_map(
                rusqlite::params![
                    observed_since,
                    observed_through,
                    (max_deliveries + 1) as i64
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, Option<String>>(9)?,
                        row.get::<_, String>(10)?,
                        row.get::<_, String>(11)?,
                        row.get::<_, String>(12)?,
                        row.get::<_, String>(13)?,
                        row.get::<_, Option<String>>(14)?,
                        row.get::<_, Option<String>>(15)?,
                        row.get::<_, Option<String>>(16)?,
                        row.get::<_, Option<String>>(17)?,
                        row.get::<_, Option<String>>(18)?,
                        row.get::<_, String>(19)?,
                        row.get::<_, Option<String>>(20)?,
                        row.get::<_, Option<String>>(21)?,
                        row.get::<_, Option<String>>(22)?,
                        row.get::<_, Option<String>>(23)?,
                        row.get::<_, Option<i64>>(24)?,
                    ))
                },
            )
            .map_err(|e| self.persist_error(format!("unknown closure query failed: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| self.persist_error(format!("unknown closure row read failed: {e}")))?;
        drop(statement);
        if deliveries.len() > max_deliveries {
            return Err(format!(
                "closure delivery cap {max_deliveries} reached; rerun with a larger explicit bound"
            ));
        }
        let mut events = Vec::with_capacity(deliveries.len());
        for (
            delivery_id,
            installation_id,
            service_instance_id,
            workspace_id,
            client,
            client_version,
            producer,
            producer_version,
            session_id,
            turn_id,
            trace_id,
            delivery_span_id,
            artifact_family,
            provider,
            provider_version,
            release_generation,
            scope_id,
            artifact_id,
            artifact_sha256,
            traffic_class,
            policy_version,
            policy_activation_sha256,
            cohort,
            task_class,
            source_generation,
        ) in deliveries
        {
            let event_id = format!("value.{}", rightkit_logs::identity::random_uuid());
            events.push(ContextEvent {
                schema_version: 1,
                event_id: event_id.clone(),
                ts: crate::time::now_iso(),
                installation_id,
                service_instance_id,
                workspace_id,
                client,
                client_version,
                producer,
                producer_version,
                session_id,
                turn_id,
                trace_id,
                span_id: opaque_correlation_token(&event_id, "span"),
                parent_span_id: Some(delivery_span_id),
                artifact_family,
                provider,
                provider_version,
                release_generation,
                phase: "candidate.unknown".to_string(),
                operation: "evaluate".to_string(),
                status: "unknown".to_string(),
                reason_code: Some("observation_window_elapsed".to_string()),
                scope_id,
                artifact_id,
                artifact_sha256,
                traffic_class,
                policy_version,
                policy_activation_sha256,
                cohort,
                task_class,
                source_generation,
                duration_ms: None,
                quantity: Some(1),
                token_count: None,
                char_count: None,
                meta: None,
                measurements: Vec::new(),
                links: vec![ContextEventLink {
                    relation: "outcome_for".to_string(),
                    target_event_id: delivery_id,
                }],
            });
        }
        if events.is_empty() {
            tx.commit().map_err(|e| {
                self.persist_error(format!("unknown closure empty commit failed: {e}"))
            })?;
            self.clear_last_persist_error();
            return Ok(0);
        }
        append_context_events_on(
            &tx,
            &ContextEventBatch {
                events: events.clone(),
            },
        )
        .map_err(|error| {
            self.persist_error(format!("unknown closure telemetry failed: {error}"))
        })?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("unknown closure commit failed: {e}")))?;
        self.clear_last_persist_error();
        Ok(events.len())
    }

    /// Map a `(candidate_id, outcome, verified)` DB triple into a gate record. Unverified rows
    /// carry `verified: false`, so the gate skips them from ranking automatically.
    pub(super) fn feedback_row_to_record(
        candidate_id: String,
        outcome: &str,
        verified: bool,
    ) -> Option<MemoryUsageRecord> {
        let outcome = parse_outcome(outcome).ok()?;
        Some(MemoryUsageRecord {
            entry_id: candidate_id,
            injected: true,
            task_succeeded: matches!(outcome, Outcome::Used),
            outcome: Some(outcome),
            verified,
        })
    }

    /// Load ALL persisted per-candidate feedback (metrics/tests). For the recall hot path use the
    /// bounded [`Self::feedback_rows_for`] instead — a full-table scan every recall does not scale.
    pub fn feedback_rows_from_db(&self) -> Vec<MemoryUsageRecord> {
        let conn = self.db.lock();
        let mut stmt =
            match conn.prepare("SELECT candidate_id, outcome, verified FROM context_feedback") {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
        let rows = stmt.query_map([], |row| {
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

    pub fn ingest_skills(&self, workspace: &Path) -> (usize, usize, usize) {
        let skills_dir = workspace.join("tools").join("skills");
        let args = ["ls-files", "--", "tools/skills/"];
        let options = rightkit_child_process::CaptureOptions::new()
            .timeout(std::time::Duration::from_secs(30))
            .stdout_cap(16 * 1024 * 1024)
            .stderr_cap(16 * 1024 * 1024);
        // The workspace's config may name a program; a read must start none.
        let Ok(out) = rightkit_child_process::run_git_read(workspace, args, &options) else {
            return (0, 0, 0);
        };
        if out.timed_out {
            return (0, 0, 0);
        }
        let listing = String::from_utf8_lossy(&out.stdout.bytes);
        let mut ingested = 0usize;
        let mut skipped = 0usize;
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let conn = self.db.lock();
        for rel in listing.lines() {
            let rel = rel.trim().replace('\\', "/");
            let Some(rest) = rel.strip_prefix("tools/skills/") else {
                continue;
            };
            let mut parts = rest.splitn(2, '/');
            let (Some(name), Some("SKILL.md")) = (parts.next(), parts.next()) else {
                continue;
            };
            let Ok(body) = std::fs::read_to_string(skills_dir.join(name).join("SKILL.md")) else {
                skipped += 1;
                continue;
            };
            let sha = content_hash(&body);
            let desc = skill_frontmatter_description(&body);
            let ok = conn
                .execute(
                    "INSERT INTO skills (name, description, body, body_sha256, resources, updated_at)
                     VALUES (?1, ?2, ?3, ?4, '[]', ?5)
                     ON CONFLICT(name) DO UPDATE SET description=excluded.description,
                         body=excluded.body, body_sha256=excluded.body_sha256,
                         updated_at=excluded.updated_at",
                    rusqlite::params![name, desc, body, sha, crate::time::now_iso()],
                )
                .is_ok();
            if ok {
                ingested += 1;
                seen.insert(name.to_string());
            } else {
                skipped += 1
            }
        }
        let mut pruned = 0usize;
        if ingested > 0 {
            let existing: Vec<String> = conn
                .prepare("SELECT name FROM skills")
                .and_then(|mut stmt| {
                    stmt.query_map([], |row| row.get::<_, String>(0))
                        .map(|rows| rows.filter_map(Result::ok).collect())
                })
                .unwrap_or_default();
            for name in existing {
                if !seen.contains(&name)
                    && conn
                        .execute("DELETE FROM skills WHERE name=?1", rusqlite::params![name])
                        .is_ok()
                {
                    pruned += 1;
                }
            }
        }
        (ingested, skipped, pruned)
    }

    pub fn ingest_skill_library(&self, library_root: &Path) -> Result<SkillLibraryIngest, String> {
        let entries = read_skill_library(library_root)?;
        let mut report = SkillLibraryIngest {
            library_version: entries.version.clone(),
            manifest_sha256: entries.manifest_sha256.clone(),
            ..SkillLibraryIngest::default()
        };
        let mut seen: HashSet<String> = HashSet::new();
        let conn = self.db.lock();
        for entry in &entries.skills {
            let Some(body) = entry.verified_body(library_root) else {
                report.refused.push(entry.id.clone());
                seen.insert(entry.id.clone());
                continue;
            };
            let resources = serde_json::json!([{
                "kind": "skill-library",
                "id": entry.id,
                "version": entry.version,
                "digest": entry.digest,
                "path": entry.path,
                "libraryVersion": entries.version,
            }])
            .to_string();
            let stored = conn
                .execute(
                    "INSERT INTO skills (name, description, body, body_sha256, resources, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(name) DO UPDATE SET description=excluded.description,
                         body=excluded.body, body_sha256=excluded.body_sha256,
                         resources=excluded.resources, updated_at=excluded.updated_at",
                    rusqlite::params![
                        entry.id,
                        entry.description,
                        body,
                        content_hash(&body),
                        resources,
                        crate::time::now_iso()
                    ],
                )
                .is_ok();
            if stored {
                report.ingested += 1;
                seen.insert(entry.id.clone());
            } else {
                report.refused.push(entry.id.clone());
            }
        }
        if report.ingested > 0 {
            let existing: Vec<String> = conn
                .prepare("SELECT name FROM skills")
                .and_then(|mut stmt| {
                    stmt.query_map([], |row| row.get::<_, String>(0))
                        .map(|rows| rows.filter_map(Result::ok).collect())
                })
                .unwrap_or_default();
            for name in existing {
                if !seen.contains(&name)
                    && conn
                        .execute("DELETE FROM skills WHERE name=?1", rusqlite::params![name])
                        .is_ok()
                {
                    report.pruned += 1;
                }
            }
        }
        Ok(report)
    }

    pub fn skill_from_db(&self, name: &str) -> Option<(String, String)> {
        self.db
            .lock()
            .query_row(
                "SELECT body, body_sha256 FROM skills WHERE name = ?1",
                rusqlite::params![name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .ok()
            .flatten()
    }
}
