use super::*;

impl MemoryStore {
    pub fn try_delete_observed(
        &self,
        id: &str,
        context: &MemoryEventContext,
    ) -> Result<bool, String> {
        let snapshot = self
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|e| (e.content.clone(), e.scope_id.clone()));
        let existed = snapshot.is_some();
        self.delete_entry(id, context)?;
        if let Some((content, scope_id)) = snapshot {
            self.record_observed_feedback(id, &content, Outcome::Contradicted, &scope_id, context);
        }
        Ok(existed)
    }

    /// Compatibility wrapper for older call sites. New service/CLI paths should use
    /// [`try_delete`](Self::try_delete) so write failures are visible to callers.
    pub fn delete(&self, id: &str) -> bool {
        // delete_entry removes from BOTH the DB and the registry — check existence first.
        self.try_delete(id).unwrap_or_else(|err| {
            stderr_line!("[memory] delete failed: {err}");
            false
        })
    }

    pub fn try_list(&self, scope: Option<&str>) -> Result<Vec<MemoryListRow>, String> {
        let conn = self.db.lock();
        let sql = "SELECT id, tier, length(content), access_count, inject_count FROM memories \
                   WHERE (?1 IS NULL OR scope_id = ?1) ORDER BY id";
        let mut statement = conn
            .prepare(sql)
            .map_err(|error| self.persist_error(format!("memory list prepare failed: {error}")))?;
        let rows = statement
            .query_map(rusqlite::params![scope], |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, String>(1)?.trim_matches('"').to_string(),
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(|error| self.persist_error(format!("memory list query failed: {error}")))?;
        let listed = rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!("memory list row decode failed: {error}"))
            })?;
        self.clear_last_persist_error();
        Ok(listed)
    }

    pub fn try_list_bounded(
        &self,
        scope: Option<&str>,
        caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
        limit: usize,
    ) -> Result<CortexResultPage<MemoryListRow>, String> {
        if limit == 0 {
            return Err("memory list limit must be greater than zero".to_owned());
        }
        let probe = i64::try_from(limit.saturating_add(1))
            .map_err(|_| "memory list limit exceeds SQLite integer range".to_owned())?;
        let mut bound = vec![
            rusqlite::types::Value::from(scope.map(str::to_owned)),
            rusqlite::types::Value::from(probe),
        ];
        let visible = caller.map_or_else(String::new, |caller| {
            let filter = caller.visibility_filter(3);
            bound.extend(filter.params.into_iter().map(rusqlite::types::Value::from));
            format!("AND {} ", filter.clause)
        });
        let conn = self.db.lock();
        let sql = format!(
            "SELECT id, tier, length(content), access_count, inject_count FROM memories \
             WHERE (?1 IS NULL OR scope_id = ?1) {visible}ORDER BY id LIMIT ?2"
        );
        let mut statement = conn.prepare(&sql).map_err(|error| {
            self.persist_error(format!("bounded memory list prepare failed: {error}"))
        })?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(bound), |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, String>(1)?.trim_matches('"').to_string(),
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(|error| {
                self.persist_error(format!("bounded memory list query failed: {error}"))
            })?;
        let mut items = rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!("bounded memory list decode failed: {error}"))
            })?;
        let truncated = items.len() > limit;
        if truncated {
            items.truncate(limit);
        }
        self.clear_last_persist_error();
        let completeness = if truncated {
            CortexCompletenessV1::lower_bound(
                "ceiling_truncated",
                items.len().saturating_add(1),
                items.len(),
                1,
            )
        } else {
            CortexCompletenessV1::exact(items.len(), items.len(), 0)
        };
        Ok(CortexResultPage {
            schema_version: 1,
            items,
            completeness,
        })
    }

    pub fn record_lifecycle_review_signal(
        &self,
        signal: &LifecycleReviewSignalV1,
    ) -> Result<bool, String> {
        let origin = signal.origin_subsystem.trim();
        if !LIFECYCLE_REVIEW_SIGNAL_ORIGINS.contains(&origin) {
            return Err(format!(
                "lifecycle review signal origin must be one of {LIFECYCLE_REVIEW_SIGNAL_ORIGINS:?}"
            ));
        }
        let supplied_key = signal.idempotency_key.trim();
        if supplied_key.len() > 256 {
            return Err("lifecycle review signal idempotency key must be 0..=256 bytes".to_owned());
        }
        let reason = signal.reason.trim();
        if reason.is_empty() || reason.len() > 512 {
            return Err("lifecycle review signal reason must be 1..=512 bytes".to_owned());
        }
        let memory_id = signal
            .memory_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let scope_id = signal
            .scope_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if memory_id.is_none() && scope_id.is_none() {
            return Err("lifecycle review signal must target a memory id or a scope".to_owned());
        }
        if signal.observed_at_ms < 0 {
            return Err("lifecycle review signal observed_at_ms must be non-negative".to_owned());
        }
        let key = derive_lifecycle_review_signal_key(
            origin,
            memory_id,
            scope_id,
            reason,
            signal.observed_at_ms,
        );
        if !supplied_key.is_empty() && supplied_key != key {
            return Err(format!(
                "lifecycle_review_signal_idempotency_conflict: supplied key {supplied_key} does not match the key derived from this signal ({key})"
            ));
        }
        let key = key.as_str();
        let recorded_at_ms = crate::time::now_millis() as i64;
        let inserted = self
            .db
            .lock()
            .execute(
                "INSERT INTO cortex_lifecycle_review_signals_v1
                    (idempotency_key, origin_subsystem, memory_id, scope_id, reason,
                     observed_at_ms, recorded_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(idempotency_key) DO NOTHING",
                rusqlite::params![
                    key,
                    origin,
                    memory_id,
                    scope_id,
                    reason,
                    signal.observed_at_ms,
                    recorded_at_ms,
                ],
            )
            .map_err(|error| {
                self.persist_error(format!("lifecycle review signal insert failed: {error}"))
            })?;
        self.clear_last_persist_error();
        Ok(inserted == 1)
    }

    pub fn lifecycle_reviews_due(
        &self,
        scope: Option<&str>,
        now_ms: i64,
        limit: usize,
    ) -> Result<CortexResultPage<LifecycleReviewDueV1>, String> {
        if limit == 0 {
            return Err("review-due limit must be greater than zero".to_owned());
        }
        let conn = self.db.lock();
        let probe = i64::try_from(limit.saturating_add(1))
            .map_err(|_| "review-due limit exceeds SQLite integer range".to_owned())?;
        let mut statement = conn.prepare(
            "SELECT id, scope_id, authority, lifecycle_state, review_after_ms, expires_at_ms FROM memories \
             WHERE (?1 IS NULL OR scope_id = ?1) AND lifecycle_state = 'active' \
             AND (review_after_ms IS NOT NULL AND review_after_ms <= ?2 \
               OR expires_at_ms IS NOT NULL AND expires_at_ms <= ?2) \
             ORDER BY review_after_ms, expires_at_ms, id COLLATE BINARY LIMIT ?3",
        ).map_err(|error| {
            self.persist_error(format!("review-due scan prepare failed: {error}"))
        })?;
        let rows = statement
            .query_map(rusqlite::params![scope, now_ms, probe], |row| {
                let review_after: Option<i64> = row.get(4)?;
                let expires_at: Option<i64> = row.get(5)?;
                let reason = if expires_at.is_some_and(|t| t <= now_ms) {
                    "expired"
                } else {
                    "review_after_elapsed"
                };
                Ok(LifecycleReviewDueV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    authority: row.get(2)?,
                    lifecycle_state: row.get(3)?,
                    review_after_ms: review_after,
                    expires_at_ms: expires_at,
                    reason: reason.into(),
                })
            })
            .map_err(|error| {
                self.persist_error(format!("review-due scan query failed: {error}"))
            })?;
        let mut items = rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!("review-due scan decode failed: {error}"))
            })?;
        drop(statement);
        let mut seen: HashSet<String> = items.iter().map(|item| item.memory_id.clone()).collect();

        let mut version_statement = conn.prepare(
            "SELECT m.id, m.scope_id, m.authority, m.lifecycle_state, m.review_after_ms, m.expires_at_ms \
             FROM memories m \
             WHERE (?1 IS NULL OR m.scope_id = ?1) AND m.lifecycle_state = 'active' \
             AND EXISTS ( \
               SELECT 1 FROM memory_event_log e \
               WHERE e.memory_id = m.id AND e.event_kind = 'update' \
             ) \
             ORDER BY m.id COLLATE BINARY LIMIT ?2",
        ).map_err(|error| {
            self.persist_error(format!("review-due version-change scan prepare failed: {error}"))
        })?;
        let version_rows = version_statement
            .query_map(rusqlite::params![scope, probe], |row| {
                Ok(LifecycleReviewDueV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    authority: row.get(2)?,
                    lifecycle_state: row.get(3)?,
                    review_after_ms: row.get(4)?,
                    expires_at_ms: row.get(5)?,
                    reason: "version_changed".into(),
                })
            })
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due version-change scan query failed: {error}"
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due version-change scan decode failed: {error}"
                ))
            })?;
        drop(version_statement);
        for row in version_rows {
            if seen.insert(row.memory_id.clone()) {
                items.push(row);
            }
        }

        let mut outcome_statement = conn.prepare(
            "SELECT m.id, m.scope_id, m.authority, m.lifecycle_state, m.review_after_ms, m.expires_at_ms \
             FROM memories m \
             WHERE (?1 IS NULL OR m.scope_id = ?1) AND m.lifecycle_state = 'active' \
             AND EXISTS ( \
               SELECT 1 FROM context_feedback f \
               WHERE f.candidate_id = m.id AND f.outcome = 'contradicted' AND f.verified = 1 \
             ) \
             ORDER BY m.id COLLATE BINARY LIMIT ?2",
        ).map_err(|error| {
            self.persist_error(format!("review-due outcome-change scan prepare failed: {error}"))
        })?;
        let outcome_rows = outcome_statement
            .query_map(rusqlite::params![scope, probe], |row| {
                Ok(LifecycleReviewDueV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    authority: row.get(2)?,
                    lifecycle_state: row.get(3)?,
                    review_after_ms: row.get(4)?,
                    expires_at_ms: row.get(5)?,
                    reason: "outcome_contradicted".into(),
                })
            })
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due outcome-change scan query failed: {error}"
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due outcome-change scan decode failed: {error}"
                ))
            })?;
        drop(outcome_statement);
        for row in outcome_rows {
            if seen.insert(row.memory_id.clone()) {
                items.push(row);
            }
        }

        let mut external_statement = conn.prepare(
            "SELECT m.id, m.scope_id, m.authority, m.lifecycle_state, m.review_after_ms, m.expires_at_ms, \
                    (SELECT s.origin_subsystem FROM cortex_lifecycle_review_signals_v1 s \
                      WHERE s.memory_id = m.id \
                         OR (s.memory_id IS NULL AND s.scope_id = m.scope_id) \
                      ORDER BY s.observed_at_ms DESC, s.idempotency_key LIMIT 1) \
             FROM memories m \
             WHERE (?1 IS NULL OR m.scope_id = ?1) AND m.lifecycle_state = 'active' \
             AND EXISTS ( \
               SELECT 1 FROM cortex_lifecycle_review_signals_v1 s \
               WHERE s.memory_id = m.id \
                  OR (s.memory_id IS NULL AND s.scope_id = m.scope_id) \
             ) \
             ORDER BY m.id COLLATE BINARY LIMIT ?2",
        ).map_err(|error| {
            self.persist_error(format!("review-due external-signal scan prepare failed: {error}"))
        })?;
        let external_rows = external_statement
            .query_map(rusqlite::params![scope, probe], |row| {
                let origin: Option<String> = row.get(6)?;
                Ok(LifecycleReviewDueV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    authority: row.get(2)?,
                    lifecycle_state: row.get(3)?,
                    review_after_ms: row.get(4)?,
                    expires_at_ms: row.get(5)?,
                    reason: format!(
                        "external_signal_{}",
                        origin.unwrap_or_else(|| "unknown".to_owned())
                    ),
                })
            })
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due external-signal scan query failed: {error}"
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due external-signal scan decode failed: {error}"
                ))
            })?;
        drop(external_statement);
        for row in external_rows {
            if seen.insert(row.memory_id.clone()) {
                items.push(row);
            }
        }

        items.sort_by(|a, b| {
            a.review_after_ms
                .cmp(&b.review_after_ms)
                .then(a.expires_at_ms.cmp(&b.expires_at_ms))
                .then(a.memory_id.cmp(&b.memory_id))
        });
        let truncated = items.len() > limit;
        if truncated {
            items.truncate(limit);
        }
        self.clear_last_persist_error();
        let completeness = if truncated {
            CortexCompletenessV1::lower_bound(
                "ceiling_truncated",
                items.len().saturating_add(1),
                items.len(),
                1,
            )
        } else {
            CortexCompletenessV1::exact(items.len(), items.len(), 0)
        };
        Ok(CortexResultPage {
            schema_version: 1,
            items,
            completeness,
        })
    }

    /// Compatibility wrapper for internal diagnostics. External HTTP/CLI paths use
    /// [`try_list`](Self::try_list) so provider failures cannot become false empty results.
    pub fn list(&self, scope: Option<&str>) -> Vec<(String, String, i64, i64, i64)> {
        self.try_list(scope).unwrap_or_else(|error| {
            stderr_line!("[memory] list failed: {error}");
            Vec::new()
        })
    }

    /// Re-embed EVERY row from the DB's own content — no files involved. This is how an embedder
    /// swap (or a corpus that silently degraded to hash vectors) is repaired in place.
    /// Rows whose stored vector came from a model other than the active one.
    /// They serve lexically until `reindex` re-embeds them.
    pub fn foreign_model_row_count(&self) -> Result<usize, String> {
        let conn = self.db.lock();
        conn.query_row(
            "SELECT COUNT(*) FROM memories WHERE embed_model IS NOT NULL AND embed_model <> ?1",
            rusqlite::params![self.embedder.model_id()],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count as usize)
        .map_err(|e| format!("foreign model row count failed: {e}"))
    }

    pub fn reindex(&self) -> Result<(usize, usize), String> {
        if !self.writes_enabled {
            return Err(
                self.persist_error(self.embedder_issue.clone().unwrap_or_else(|| {
                    "reindex refused because memory writes are disabled".to_string()
                })),
            );
        }
        type ReindexRow = (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<Vec<u8>>,
        );
        let rows: Vec<ReindexRow> = {
            let conn = self.db.lock();
            conn.prepare(
                "SELECT id, content, content_hash, embed_model, embedding_q FROM memories
                 WHERE NOT EXISTS (SELECT 1 FROM cortex_recall_suppression_v1 s
                   WHERE s.memory_id=memories.id AND s.suppressed=1)",
            )
            .and_then(|mut st| {
                st.query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .and_then(|rows| rows.collect())
            })
            .map_err(|e| self.persist_error(format!("reindex row load failed: {e}")))?
        };
        let model = self.embedder.model_id();
        let mut vectors: HashMap<String, Vec<f32>> = HashMap::new();
        let mut updates = Vec::new();
        for (id, content, hash, emb_model, stored) in rows {
            let want = content_hash(&content);
            if hash.as_deref() == Some(want.as_str()) && emb_model.as_deref() == Some(model) {
                if let Some(vector) = stored.as_deref().and_then(quantized_blob_to_embedding) {
                    vectors.insert(id, vector);
                    continue;
                }
            }
            let emb = self.embed_for_write(&content)?;
            let blob = embedding_to_quantized_blob(&emb);
            updates.push((id, emb, blob, want, content));
        }
        let skipped = vectors.len();
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("reindex transaction failed: {e}")))?;
        for (id, emb, blob, want, content) in updates {
            let changed = tx
                .execute(
                    "UPDATE memories SET embedding_q = ?1, content_hash = ?2, embed_model = ?3 WHERE id = ?4 AND content = ?5",
                    rusqlite::params![blob, want, model, id, content],
                )
                .map_err(|e| self.persist_error(format!("reindex update failed for {id}: {e}")))?;
            if changed == 1 {
                vectors.insert(id, emb);
            }
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("reindex commit failed: {e}")))?;
        drop(conn);
        let n = vectors.len() - skipped;
        let dim = self.embedder.dim();
        let mut reg = self.registry.write().unwrap_or_else(|e| e.into_inner());
        let mut rebuilt = MemoryRegistry::new_indexed();
        for entry in reg.all() {
            let embedding = vectors
                .remove(&entry.id)
                .or_else(|| entry.embedding.clone().filter(|held| held.len() == dim));
            rebuilt.insert(MemoryEntry {
                embedding,
                ..entry.clone()
            });
        }
        *reg = rebuilt;
        drop(reg);
        self.try_rebuild_fts5_from_canonical()?;
        self.clear_last_persist_error();
        Ok((n, skipped))
    }

    pub fn export_vault_review(
        &self,
        path: &Path,
        format: &str,
        include_content: bool,
    ) -> Result<usize, String> {
        let conn = self.db.lock();
        let mut statement = conn
            .prepare(
                "SELECT id,tier,scope_id,content_hash,lifecycle_state,effective_from_ms,\
                 effective_until_ms,expires_at_ms,review_after_ms,superseded_by,priority_class,\
                 confidence,confidence_basis,source_ids,artifact_family,producer,record_type,\
                 authority,influence_class,content FROM memories ORDER BY \
                 CASE WHEN review_after_ms IS NULL THEN 1 ELSE 0 END,review_after_ms,\
                 CASE priority_class WHEN 'protected' THEN 0 ELSE 1 END,id COLLATE BINARY",
            )
            .map_err(|error| error.to_string())?;
        let mut memories: Vec<serde_json::Value> = statement
            .query_map([], |row| {
                let sources: String = row.get(13)?;
                let mut item = serde_json::json!({
                    "id":row.get::<_,String>(0)?, "tier":row.get::<_,String>(1)?,
                    "scope":row.get::<_,String>(2)?, "contentHash":row.get::<_,Option<String>>(3)?,
                    "lifecycle":{"state":row.get::<_,String>(4)?,"effectiveFromMs":row.get::<_,Option<i64>>(5)?,"effectiveUntilMs":row.get::<_,Option<i64>>(6)?,"expiresAtMs":row.get::<_,Option<i64>>(7)?,"reviewAfterMs":row.get::<_,Option<i64>>(8)?,"supersededBy":row.get::<_,Option<String>>(9)?},
                    "priority":row.get::<_,String>(10)?, "confidence":row.get::<_,Option<f64>>(11)?,
                    "confidenceBasis":row.get::<_,Option<String>>(12)?,
                    "sourceRefs":serde_json::from_str::<serde_json::Value>(&sources).unwrap_or(serde_json::Value::Null),
                    "artifactFamily":row.get::<_,String>(14)?, "producer":row.get::<_,String>(15)?,
                    "recordType":row.get::<_,String>(16)?, "authority":row.get::<_,String>(17)?,
                    "influenceClass":row.get::<_,String>(18)?,
                });
                if include_content {
                    item["content"] = serde_json::Value::String(row.get(19)?);
                }
                Ok(item)
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|error: rusqlite::Error| error.to_string())?;
        drop(statement);
        let links: Vec<(String, String)> = memories
            .iter()
            .filter_map(|item| {
                Some((
                    item["id"].as_str()?.into(),
                    item["lifecycle"]["supersededBy"].as_str()?.into(),
                ))
            })
            .collect();
        for (rank, item) in memories.iter_mut().enumerate() {
            let id = item["id"].as_str().unwrap_or_default().to_string();
            item["queueRank"] = serde_json::json!(rank + 1);
            item["supersedes"] = serde_json::json!(links
                .iter()
                .filter_map(|(old, new)| (new == &id).then_some(old))
                .collect::<Vec<_>>());
            let mut events = conn.prepare("SELECT ts,event_kind,surface,session_id,trace_id,event_uid,installation_id,client,turn_id,artifact_id,identity_status,meta FROM memory_event_log WHERE memory_id=?1 ORDER BY event_id").map_err(|e| e.to_string())?;
            item["events"] = serde_json::Value::Array(events.query_map([&id], |row| {
                let meta: String = row.get(11)?;
                let meta = serde_json::from_str::<serde_json::Value>(&meta).unwrap_or_default();
                Ok(serde_json::json!({"ts":row.get::<_,String>(0)?,"kind":row.get::<_,String>(1)?,"surface":row.get::<_,String>(2)?,"sessionId":row.get::<_,Option<String>>(3)?,"traceId":row.get::<_,Option<String>>(4)?,"eventUid":row.get::<_,Option<String>>(5)?,"installationId":row.get::<_,Option<String>>(6)?,"client":row.get::<_,Option<String>>(7)?,"turnId":row.get::<_,Option<String>>(8)?,"artifactId":row.get::<_,Option<String>>(9)?,"identityStatus":row.get::<_,String>(10)?,"authority":meta.get("authority"),"actor":meta.get("actor"),"reasonRef":meta.get("reason_ref"),"originEventUid":meta.get("origin_event_uid")}))
            }).map_err(|e| e.to_string())?.collect::<Result<_,_>>().map_err(|e: rusqlite::Error| e.to_string())?);
            let mut evidence = conn.prepare("SELECT trace_id,outcome,verified,verdict_ref,ts FROM context_feedback WHERE candidate_id=?1 ORDER BY ts,trace_id").map_err(|e| e.to_string())?;
            item["reviewEvidence"] = serde_json::Value::Array(evidence.query_map([&id], |row| Ok(serde_json::json!({"traceId":row.get::<_,String>(0)?,"outcome":row.get::<_,String>(1)?,"verified":row.get::<_,i64>(2)? != 0,"verdictRef":row.get::<_,Option<String>>(3)?,"ts":row.get::<_,String>(4)?}))).map_err(|e| e.to_string())?.collect::<Result<_,_>>().map_err(|e: rusqlite::Error| e.to_string())?);
        }
        drop(conn);
        let report = serde_json::json!({
            "schemaVersion":1, "kind":"cortex.vault-review", "contentIncluded":include_content,
            "ordering":"reviewAfterMs asc nulls-last, protected first, id bytewise",
            "sections":{"memories":{"status":"available","source":"memories"},"events":{"status":"available","source":"memory_event_log"},"reviewEvidence":{"status":"available","source":"context_feedback"},"approvals":{"status":"unavailable","reason":"authoritative_table_absent"},"contextPackRefs":{"status":"unavailable","reason":"authoritative_table_absent"}},
            "memories":memories
        });
        let bytes = match format {
            "json" => serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
            "markdown" | "md" => vault_review_markdown(&report).into_bytes(),
            _ => return Err("vault review format must be json or markdown".into()),
        };
        atomic_review_write(path, &bytes)?;
        Ok(report["memories"].as_array().map_or(0, Vec::len))
    }

    pub fn export_md(&self, dir: &std::path::Path) -> usize {
        let ws_slug = crate::paths::resident_workspace()
            .or_else(crate::scope::workspace_root)
            .map(|root| crate::scope::path_to_scope(&root.to_string_lossy()));
        let rows: Vec<MarkdownExportRow> = {
            let conn = self.db.lock();
            conn.prepare(
                "SELECT id, scope_id, content, created_at, score, lifecycle_state, \
                 effective_from_ms, effective_until_ms, expires_at_ms, review_after_ms, \
                 superseded_by, priority_class, confidence, confidence_basis \
                 FROM memories WHERE COALESCE(artifact_family, '') != 'session'",
            )
            .and_then(|mut st| {
                st.query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                        r.get(13)?,
                    ))
                })
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
        };
        let mut n = 0;
        for (
            id,
            scope,
            content,
            created_at,
            score,
            lifecycle_state,
            effective_from_ms,
            effective_until_ms,
            expires_at_ms,
            review_after_ms,
            superseded_by,
            priority_class,
            confidence,
            confidence_basis,
        ) in rows
        {
            let s_norm = scope.trim_start_matches('-');
            let canon = if ws_slug.as_deref() == Some(s_norm) {
                "WS".to_string()
            } else if let Some(rest) = ws_slug
                .as_deref()
                .and_then(|slug| s_norm.strip_prefix(&format!("{slug}-")))
            {
                format!("WS-{rest}")
            } else {
                scope.clone()
            };
            let name = id.rsplit('/').next().unwrap_or(&id);
            let safe: String = name
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || "-_.".contains(c) {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let sub = dir.join(&canon);
            if std::fs::create_dir_all(&sub).is_err() {
                continue;
            }
            let integer = |value: Option<i64>| {
                value
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "null".to_string())
            };
            let decimal = |value: Option<f64>| {
                value
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "null".to_string())
            };
            let text = |value: Option<String>| value.unwrap_or_else(|| "null".to_string());
            let body = format!(
                "---\nid: {id}\nscope: {scope}\nscore: {score}\ncreated_at: {created_at}\nlifecycle_state: {lifecycle_state}\neffective_from_ms: {}\neffective_until_ms: {}\nexpires_at_ms: {}\nreview_after_ms: {}\nsuperseded_by: {}\npriority_class: {priority_class}\nconfidence: {}\nconfidence_basis: {}\nexported_by: cortex export-md\n---\n\n{content}\n",
                integer(effective_from_ms),
                integer(effective_until_ms),
                integer(expires_at_ms),
                integer(review_after_ms),
                text(superseded_by),
                decimal(confidence),
                text(confidence_basis),
            );
            if std::fs::write(sub.join(format!("{safe}.md")), body).is_ok() {
                n += 1;
            }
        }
        n
    }

    pub fn record_injections(&self, ids: &[String]) -> Result<(), String> {
        self.record_injections_observed(ids, &MemoryEventContext::default())
    }

    pub fn record_injections_observed(
        &self,
        ids: &[String],
        context: &MemoryEventContext,
    ) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("injection transaction failed: {e}")))?;
        for id in ids {
            let changed = tx
                .execute(
                    "UPDATE memories SET inject_count = inject_count + 1 WHERE id = ?1",
                    rusqlite::params![id],
                )
                .map_err(|e| {
                    self.persist_error(format!("memory injection update failed for {id}: {e}"))
                })?;
            if changed != 1 {
                return Err(self.persist_error(format!("memory injection target not found: {id}")));
            }
            let scope_id = tx
                .query_row(
                    "SELECT scope_id FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|e| {
                    self.persist_error(format!("memory injection scope load failed for {id}: {e}"))
                })?;
            log_memory_event(
                &self.operation_attribution,
                &tx,
                MemoryEvent {
                    kind: "inject",
                    memory_id: Some(id),
                    scope_id: Some(&scope_id),
                    context,
                    quantity: 1,
                    metadata: None,
                },
            )
            .map_err(|e| {
                self.persist_error(format!("memory injection event failed for {id}: {e}"))
            })?;
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("injection commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    pub fn inject_count(&self, id: &str) -> u32 {
        self.db
            .lock()
            .query_row(
                "SELECT inject_count FROM memories WHERE id = ?1",
                rusqlite::params![id],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as u32)
            .unwrap_or(0)
    }

    /// Full content fetch for `id`. This records retrieval/access only; downstream value requires
    /// explicit receipt-linked feedback and is never inferred from the read itself.
    pub fn get_full(&self, id: &str) -> Result<(String, u32), String> {
        self.get_full_observed(id, &MemoryEventContext::default())
    }

    pub fn get_full_observed(
        &self,
        id: &str,
        context: &MemoryEventContext,
    ) -> Result<(String, u32), String> {
        let content = {
            let reg = self
                .registry
                .read()
                .map_err(|_| "registry lock poisoned".to_string())?;
            reg.get(id)
                .map(|e| e.content.clone())
                .ok_or_else(|| format!("no memory with id {id:?}"))?
        };
        let access_count = self.record_use_observed(id, context)?;
        Ok((content, access_count))
    }
}

pub(super) fn vault_review_markdown(report: &serde_json::Value) -> String {
    let mut out = format!(
        "# Cortex vault review\n\nSchema: 1\n\nContent included: {}\n\n## Section availability\n\n",
        report["contentIncluded"]
    );
    for name in [
        "memories",
        "events",
        "reviewEvidence",
        "approvals",
        "contextPackRefs",
    ] {
        out.push_str(&format!(
            "- `{name}`: {}\n",
            serde_json::to_string(&report["sections"][name]).unwrap_or_default()
        ));
    }
    for (index, memory) in report["memories"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let mut metadata = memory.clone();
        let content = metadata
            .as_object_mut()
            .and_then(|item| item.remove("content"));
        out.push_str(&format!("\n## Review item {}\n\nMetadata:\n\n", index + 1));
        for line in serde_json::to_string_pretty(&metadata)
            .unwrap_or_default()
            .lines()
        {
            out.push_str(&format!("    {line}\n"));
        }
        if let Some(content) = content.and_then(|value| value.as_str().map(str::to_string)) {
            out.push_str("\nContent:\n\n");
            for line in content.lines() {
                out.push_str(&format!("    {line}\n"));
            }
        }
    }
    out
}

pub(super) fn atomic_review_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut payload = bytes.to_vec();
    if !payload.ends_with(b"\n") {
        payload.push(b'\n');
    }
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut cursor = PathBuf::new();
    for component in parent.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err("vault export path is unsafe".into());
        }
        cursor.push(component);
        if std::fs::symlink_metadata(&cursor).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err("vault export path is unsafe".into());
        }
    }
    let parent_meta = std::fs::symlink_metadata(parent)
        .map_err(|e| format!("vault export parent unavailable: {e}"))?;
    if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() || path.file_name().is_none() {
        return Err("vault export path is unsafe".into());
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err("vault export target must be a regular file".into());
        }
        if std::fs::read(path).map_err(|e| e.to_string())? == payload {
            return Ok(());
        }
    }
    static TEMP_ID: AtomicU64 = AtomicU64::new(0);
    let Some(name) = path.file_name() else {
        return Err("vault export path is unsafe".into());
    };
    let name = name.to_string_lossy();
    let temp = parent.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| format!("vault export temp create failed: {e}"))?;
        file.write_all(&payload)
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("vault export write failed: {e}"))?;
        rightkit_fs::publish_file(&temp, path)
            .map_err(|e| format!("vault export atomic replace failed: {e}"))
    })();
    if result.is_err() {
        crate::paths::remove_file_reporting(&temp, "vault export temp file");
    }
    result
}

pub(crate) fn refuse_secret_material(content: &str, keywords: &[String]) -> Result<(), String> {
    let found = crate::pull::secret_check::detect(content).or_else(|| {
        keywords.iter().find_map(|keyword| {
            crate::pull::secret_check::detect(keyword)
                .or_else(|| crate::pull::secret_check::detect(&keyword.to_uppercase()))
        })
    });
    match found {
        Some(class) => Err(format!(
            "memory_secret_refused: the text carries secret material ({class}); nothing was stored"
        )),
        None => Ok(()),
    }
}

pub(super) fn keywords_of(goal: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "and", "with", "that", "this", "from", "into", "your", "create", "make", "file",
        "then", "have", "should", "would", "could", "about",
    ];
    let mut seen = std::collections::HashSet::new();
    goal.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 4 && !STOP.contains(w))
        .filter(|w| seen.insert(w.to_string()))
        .map(|w| w.to_string())
        .collect()
}

pub(super) fn backup_row_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CortexBackupRowV1> {
    Ok(CortexBackupRowV1 {
        id: row.get(0)?,
        tier: row.get(1)?,
        content: row.get(2)?,
        keywords: row.get(3)?,
        score: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
        access_count: row.get(7)?,
        embedding_q: row.get(8)?,
        scope_id: row.get(9)?,
        inject_count: row.get(10)?,
        content_hash: row.get(11)?,
        embed_model: row.get(12)?,
        source_ids: row.get(13)?,
        artifact_family: row.get(14)?,
        producer: row.get(15)?,
        record_type: row.get(16)?,
        authority: row.get(17)?,
        influence_class: row.get(18)?,
        lifecycle_state: row.get(19)?,
        effective_from_ms: row.get(20)?,
        effective_until_ms: row.get(21)?,
        expires_at_ms: row.get(22)?,
        review_after_ms: row.get(23)?,
        superseded_by: row.get(24)?,
        priority_class: row.get(25)?,
        confidence: row.get(26)?,
        confidence_basis: row.get(27)?,
        sensitivity: row.get(28)?,
        derivation: row.get(29)?,
        quarantined_at: None,
        reason: None,
    })
}

pub(super) fn backup_quarantine_row_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<CortexBackupRowV1> {
    let mut backup_row = backup_row_from_row(row)?;
    backup_row.quarantined_at = row.get(30)?;
    backup_row.reason = row.get(31)?;
    Ok(backup_row)
}

pub(super) fn hash_len_prefixed(hasher: &mut Sha256Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

pub(super) fn hash_opt_len_prefixed(hasher: &mut Sha256Hasher, bytes: Option<&[u8]>) {
    match bytes {
        Some(bytes) => {
            hasher.update(&[1u8]);
            hash_len_prefixed(hasher, bytes);
        }
        None => hasher.update(&[0u8]),
    }
}

pub(super) fn cortex_backup_digest(
    memories: &[CortexBackupRowV1],
    quarantined: &[CortexBackupRowV1],
    links: &[CortexBackupLinkV1],
    suppression: &[CortexBackupSuppressionV1],
    relations: &[CortexBackupRelationV1],
    agent_sources: &[crate::cortex_lifecycle::AgentMemorySourceRowV1],
) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(b"membrane.cortex-backup-digest.v2");
    for section in [memories, quarantined] {
        for row in section {
            for field in [
                row.id.as_str(),
                row.tier.as_str(),
                row.content.as_str(),
                row.keywords.as_str(),
                row.created_at.as_str(),
                row.updated_at.as_str(),
                row.scope_id.as_str(),
                row.source_ids.as_str(),
                row.artifact_family.as_str(),
                row.producer.as_str(),
                row.record_type.as_str(),
                row.authority.as_str(),
                row.influence_class.as_str(),
                row.lifecycle_state.as_str(),
                row.priority_class.as_str(),
            ] {
                hash_len_prefixed(&mut hasher, field.as_bytes());
            }
            hash_len_prefixed(&mut hasher, row.score.to_bits().to_le_bytes().as_slice());
            hash_len_prefixed(&mut hasher, row.access_count.to_le_bytes().as_slice());
            hash_len_prefixed(&mut hasher, row.inject_count.to_le_bytes().as_slice());
            hash_opt_len_prefixed(&mut hasher, row.embedding_q.as_deref());
            for field in [
                row.content_hash.as_deref(),
                row.embed_model.as_deref(),
                row.superseded_by.as_deref(),
                row.confidence_basis.as_deref(),
                row.quarantined_at.as_deref(),
                row.reason.as_deref(),
            ] {
                hash_opt_len_prefixed(&mut hasher, field.map(|s| s.as_bytes()));
            }
            for field in [
                row.effective_from_ms,
                row.effective_until_ms,
                row.expires_at_ms,
                row.review_after_ms,
            ] {
                hash_opt_len_prefixed(
                    &mut hasher,
                    field
                        .map(|v| v.to_le_bytes())
                        .as_ref()
                        .map(|b| b.as_slice()),
                );
            }
            hash_opt_len_prefixed(
                &mut hasher,
                row.confidence
                    .map(|v| v.to_bits().to_le_bytes())
                    .as_ref()
                    .map(|b| b.as_slice()),
            );
            hash_len_prefixed(&mut hasher, row.sensitivity.as_bytes());
            hash_len_prefixed(&mut hasher, row.derivation.as_bytes());
        }
        hash_len_prefixed(&mut hasher, b"\x01section-end");
    }
    for link in links {
        hash_len_prefixed(&mut hasher, link.src_id.as_bytes());
        hash_len_prefixed(&mut hasher, link.dst_slug.as_bytes());
    }
    hash_len_prefixed(&mut hasher, b"\x01links-end");
    if !suppression.is_empty() {
        hash_len_prefixed(&mut hasher, b"suppression");
        for row in suppression {
            for field in [
                row.memory_id.as_str(),
                row.scope_id.as_str(),
                row.content_hash.as_str(),
                row.decision_hash.as_str(),
            ] {
                hash_len_prefixed(&mut hasher, field.as_bytes());
            }
            hash_len_prefixed(&mut hasher, &[u8::from(row.suppressed)]);
        }
    }
    {
        hash_len_prefixed(&mut hasher, b"\x01relations");
        for relation in relations {
            for field in [
                relation.relation_id.as_str(),
                relation.source_id.as_str(),
                relation.target_id.as_str(),
                relation.relation.as_str(),
                relation.provenance_producer.as_str(),
                relation.provenance_ref.as_str(),
                relation.created_at.as_str(),
            ] {
                hash_len_prefixed(&mut hasher, field.as_bytes());
            }
        }
        hash_len_prefixed(&mut hasher, b"\x01relations-end");
    }
    {
        hash_len_prefixed(&mut hasher, b"\x01agent-sources");
        for row in agent_sources {
            for field in [
                row.memory_id.as_str(),
                row.request_id.as_str(),
                row.repository_id.as_str(),
                row.scope_id.as_str(),
                row.caller_id.as_str(),
                row.raw_sha256.as_str(),
                row.caller_input_json.as_str(),
            ] {
                hash_len_prefixed(&mut hasher, field.as_bytes());
            }
            hash_len_prefixed(&mut hasher, &row.raw_body);
            hash_len_prefixed(&mut hasher, row.recorded_at_ms.to_le_bytes().as_slice());
        }
        hash_len_prefixed(&mut hasher, b"\x01agent-sources-end");
    }
    format!("sha256:{}", hasher.finalize())
}

pub(super) fn restore_backup_row(
    tx: &rusqlite::Transaction<'_>,
    row: &CortexBackupRowV1,
    quarantined: bool,
) -> Result<(), String> {
    if quarantined {
        let quarantined_at = row.quarantined_at.as_ref().ok_or_else(|| {
            format!(
                "backup restore of {} failed: quarantine row missing quarantined_at",
                row.id
            )
        })?;
        let reason = row.reason.as_ref().ok_or_else(|| {
            format!(
                "backup restore of {} failed: quarantine row missing reason",
                row.id
            )
        })?;
        // The default triple is also what a backup of a row without a record
        // carries, so it is not written back as one.
        let recorded = MemoryRecordMetadata {
            artifact_family: row.artifact_family.clone(),
            producer: row.producer.clone(),
            record_type: row.record_type.clone(),
        };
        let recorded =
            Some(recorded).filter(|recorded| *recorded != MemoryRecordMetadata::default());
        tx.execute(
            "INSERT INTO memory_quarantine
             (id, tier, content, keywords, score, created_at, updated_at, access_count,
              embedding_q, scope_id, inject_count, content_hash, embed_model,
              source_ids, authority, influence_class,
              lifecycle_state, effective_from_ms, effective_until_ms, expires_at_ms,
              review_after_ms, superseded_by, priority_class, confidence, confidence_basis,
              sensitivity, derivation, quarantined_at, reason,
              artifact_family, producer, record_type)
             VALUES
              (:id, :tier, :content, :keywords, :score, :created_at, :updated_at, :access_count,
               :embedding_q, :scope_id, :inject_count, :content_hash, :embed_model,
               :source_ids, :authority, :influence_class,
               :lifecycle_state, :effective_from_ms, :effective_until_ms, :expires_at_ms,
               :review_after_ms, :superseded_by, :priority_class, :confidence, :confidence_basis,
               :sensitivity, :derivation, :quarantined_at, :reason,
               :artifact_family, :producer, :record_type)",
            rusqlite::named_params! {
                ":id": row.id,
                ":tier": row.tier,
                ":content": row.content,
                ":keywords": row.keywords,
                ":score": row.score,
                ":created_at": row.created_at,
                ":updated_at": row.updated_at,
                ":access_count": row.access_count,
                ":embedding_q": row.embedding_q,
                ":scope_id": row.scope_id,
                ":inject_count": row.inject_count,
                ":content_hash": row.content_hash,
                ":embed_model": row.embed_model,
                ":source_ids": row.source_ids,
                ":authority": row.authority,
                ":influence_class": row.influence_class,
                ":lifecycle_state": row.lifecycle_state,
                ":effective_from_ms": row.effective_from_ms,
                ":effective_until_ms": row.effective_until_ms,
                ":expires_at_ms": row.expires_at_ms,
                ":review_after_ms": row.review_after_ms,
                ":superseded_by": row.superseded_by,
                ":priority_class": row.priority_class,
                ":confidence": row.confidence,
                ":confidence_basis": row.confidence_basis,
                ":sensitivity": row.sensitivity,
                ":derivation": row.derivation,
                ":quarantined_at": quarantined_at,
                ":reason": reason,
                ":artifact_family": recorded.as_ref().map(|r| r.artifact_family.as_str()),
                ":producer": recorded.as_ref().map(|r| r.producer.as_str()),
                ":record_type": recorded.as_ref().map(|r| r.record_type.as_str()),
            },
        )
        .map_err(|error| format!("backup restore of {} failed: {error}", row.id))?;
    } else {
        tx.execute(
            "INSERT INTO memories
             (id, tier, content, keywords, score, created_at, updated_at, access_count,
              embedding_q, scope_id, inject_count, content_hash, embed_model,
              source_ids, artifact_family, producer, record_type, authority, influence_class,
              lifecycle_state, effective_from_ms, effective_until_ms, expires_at_ms,
              review_after_ms, superseded_by, priority_class, confidence, confidence_basis,
              sensitivity, derivation)
             VALUES
              (:id, :tier, :content, :keywords, :score, :created_at, :updated_at, :access_count,
               :embedding_q, :scope_id, :inject_count, :content_hash, :embed_model,
               :source_ids, :artifact_family, :producer, :record_type, :authority, :influence_class,
               :lifecycle_state, :effective_from_ms, :effective_until_ms, :expires_at_ms,
               :review_after_ms, :superseded_by, :priority_class, :confidence, :confidence_basis,
               :sensitivity, :derivation)",
            rusqlite::named_params! {
                ":id": row.id,
                ":tier": row.tier,
                ":content": row.content,
                ":keywords": row.keywords,
                ":score": row.score,
                ":created_at": row.created_at,
                ":updated_at": row.updated_at,
                ":access_count": row.access_count,
                ":embedding_q": row.embedding_q,
                ":scope_id": row.scope_id,
                ":inject_count": row.inject_count,
                ":content_hash": row.content_hash,
                ":embed_model": row.embed_model,
                ":source_ids": row.source_ids,
                ":artifact_family": row.artifact_family,
                ":producer": row.producer,
                ":record_type": row.record_type,
                ":authority": row.authority,
                ":influence_class": row.influence_class,
                ":lifecycle_state": row.lifecycle_state,
                ":effective_from_ms": row.effective_from_ms,
                ":effective_until_ms": row.effective_until_ms,
                ":expires_at_ms": row.expires_at_ms,
                ":review_after_ms": row.review_after_ms,
                ":superseded_by": row.superseded_by,
                ":priority_class": row.priority_class,
                ":confidence": row.confidence,
                ":confidence_basis": row.confidence_basis,
                ":sensitivity": row.sensitivity,
                ":derivation": row.derivation,
            },
        )
        .map_err(|error| format!("backup restore of {} failed: {error}", row.id))?;
    }
    Ok(())
}

pub(super) fn sanitize_memory_id(value: &str) -> String {
    value
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':') {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(160)
        .collect()
}
