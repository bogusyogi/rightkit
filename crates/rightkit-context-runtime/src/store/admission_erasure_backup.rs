use super::*;

impl MemoryStore {
    pub(super) fn try_put_batch_inner(
        &self,
        request: &MemoryBatchRequest,
        taste_pool_guard: Option<&TasteCanonicalPoolGuard>,
    ) -> Result<MemoryBatchReceipt, MemoryBatchError> {
        if !self.writes_enabled {
            return Err(MemoryBatchError::Persist(
                self.embedder_issue.clone().unwrap_or_else(|| {
                    "memory writes disabled because the configured embedder is unavailable".into()
                }),
            ));
        }
        if !valid_opaque_id(&request.batch_id, 128) {
            return Err(MemoryBatchError::Invalid("invalid batch_id".into()));
        }
        if request.items.is_empty() || request.items.len() > MAX_MEMORY_BATCH_ITEMS {
            return Err(MemoryBatchError::Invalid(format!(
                "items must contain 1..={MAX_MEMORY_BATCH_ITEMS} entries"
            )));
        }
        let mut item_ids = HashSet::new();
        let mut memory_ids = HashSet::new();
        for item in &request.items {
            if !valid_opaque_id(&item.item_id, 160) || !item_ids.insert(item.item_id.clone()) {
                return Err(MemoryBatchError::Invalid(
                    "item_id is invalid or duplicated".into(),
                ));
            }
            if !valid_opaque_id(&item.name, 160)
                || item.content.trim().is_empty()
                || item.content.chars().count() > MAX_MEMORY_BATCH_CONTENT_CHARS
            {
                return Err(MemoryBatchError::Invalid(
                    "name or content is invalid".into(),
                ));
            }
            let scope = crate::scope::normalize_scope(&item.scope);
            crate::scope::validate_write_scope(&item.scope).map_err(MemoryBatchError::Invalid)?;
            if !valid_opaque_id(&scope, 160) || !memory_ids.insert(format!("{scope}/{}", item.name))
            {
                return Err(MemoryBatchError::Invalid(
                    "scope/name memory identity is invalid or duplicated".into(),
                ));
            }
            memory_batch_tier(&item.tier)?;
            if !crate::context_telemetry::registered_artifact_family(&item.artifact_family)
                || !valid_registry_token(&item.producer)
                || !valid_registry_token(&item.record_type)
                || !valid_registry_token(&item.client)
                || !valid_opaque_id(&item.session_id, 160)
                || !valid_opaque_id(&item.trace_id, 160)
            {
                return Err(MemoryBatchError::Invalid(
                    "item attribution is invalid or incomplete".into(),
                ));
            }
            if item.source_ids.len() > 256
                || item
                    .source_ids
                    .iter()
                    .any(|value| !valid_opaque_id(value, 240))
                || item.source_ids.iter().collect::<HashSet<_>>().len() != item.source_ids.len()
            {
                return Err(MemoryBatchError::Invalid(
                    "item source_ids are invalid or duplicated".into(),
                ));
            }
            item.lifecycle
                .validate()
                .map_err(MemoryBatchError::Invalid)?;
        }
        let request_sha256 = memory_batch_request_hash(request)?;
        {
            let conn = self.db.lock();
            if let Some(receipt) =
                Self::replay_memory_batch_on(&conn, &request.batch_id, &request_sha256)?
            {
                return Ok(receipt);
            }
        }

        let contents: Vec<&str> = request
            .items
            .iter()
            .map(|item| item.content.as_str())
            .collect();
        let embeddings = self
            .embed_for_write_batch(&contents)
            .map_err(MemoryBatchError::Persist)?;
        let updated_at = crate::time::now_iso();
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        if let Some(receipt) =
            Self::replay_memory_batch_on(&tx, &request.batch_id, &request_sha256)?
        {
            return Ok(receipt);
        }
        if let Some(guard) = taste_pool_guard {
            let current = self
                .taste_gate1_review_context_excluding_on(&tx, &guard.excluded_record_payloads)
                .map_err(MemoryBatchError::Persist)?;
            if current.canonical_pool_sha256() != guard.expected_sha256 {
                return Err(MemoryBatchError::Invalid(format!(
                    "Taste canonical pool changed since review: expected {}, current {}",
                    guard.expected_sha256,
                    current.canonical_pool_sha256()
                )));
            }
        }
        tx.execute(
            "INSERT INTO memory_batch_receipt (batch_id, request_sha256, item_count, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                request.batch_id,
                request_sha256,
                request.items.len() as i64,
                updated_at,
            ],
        )
        .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;

        let mut entries = Vec::with_capacity(request.items.len());
        let mut receipts = Vec::with_capacity(request.items.len());
        for (ordinal, (item, embedding)) in request.items.iter().zip(embeddings).enumerate() {
            let scope = crate::scope::normalize_scope(&item.scope);
            let memory_id = format!("{scope}/{}", item.name);
            let existing: Option<(i64, String)> = tx
                .query_row(
                    "SELECT access_count, created_at FROM memories WHERE id=?1",
                    rusqlite::params![memory_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            let disposition = if existing.is_some() {
                "updated"
            } else {
                "inserted"
            };
            let entry = MemoryEntry {
                id: memory_id.clone(),
                tier: memory_batch_tier(&item.tier)?,
                embedding: Some(embedding),
                content: item.content.clone(),
                keywords: keywords_of(&format!("{} {}", item.name, item.content)),
                score: 0.6,
                created_at: existing
                    .as_ref()
                    .map(|(_, created_at)| created_at.clone())
                    .unwrap_or_else(|| updated_at.clone()),
                access_count: existing.map(|(count, _)| count as u32).unwrap_or(0),
                scope_id: scope,
            };
            let metadata = MemoryRecordMetadata {
                artifact_family: item.artifact_family.clone(),
                producer: item.producer.clone(),
                record_type: item.record_type.clone(),
            };
            self.persist_entry_with_record_lifecycle_on(
                &tx,
                &entry,
                &updated_at,
                &item.source_ids,
                &metadata,
                &item.lifecycle,
            )
            .map_err(MemoryBatchError::Persist)?;
            let context = MemoryEventContext::new(&item.client)
                .with_session(&item.session_id)
                .with_trace(&item.trace_id);
            self.apply_lifecycle_input_on(&tx, &entry, &item.lifecycle, &context)
                .map_err(MemoryBatchError::Persist)?;
            log_memory_event(
                &self.operation_attribution,
                &tx,
                MemoryEvent {
                    kind: if disposition == "updated" {
                        "update"
                    } else {
                        "put"
                    },
                    memory_id: Some(&entry.id),
                    scope_id: Some(&entry.scope_id),
                    context: &context,
                    quantity: 1,
                    metadata: Some(&metadata),
                },
            )
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            let item_sha256 = memory_batch_item_hash(item)?;
            tx.execute(
                "INSERT INTO memory_batch_item_receipt
                     (batch_id, ordinal, item_id, memory_id, disposition, item_sha256,
                      artifact_family, producer, record_type)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    request.batch_id,
                    ordinal as i64,
                    item.item_id,
                    memory_id,
                    disposition,
                    item_sha256,
                    item.artifact_family,
                    item.producer,
                    item.record_type,
                ],
            )
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            receipts.push(MemoryBatchItemReceipt {
                item_id: item.item_id.clone(),
                memory_id,
                status: disposition.into(),
                artifact_family: item.artifact_family.clone(),
                producer: item.producer.clone(),
                record_type: item.record_type.clone(),
            });
            entries.push(entry);
        }
        tx.commit()
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        drop(conn);
        self.flush_event_outbox()
            .map_err(MemoryBatchError::Persist)?;
        let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
        for entry in entries {
            registry.insert(entry);
        }
        drop(registry);
        self.clear_last_persist_error();
        Ok(MemoryBatchReceipt {
            batch_id: request.batch_id.clone(),
            inserted: receipts.len(),
            duplicates: 0,
            complete: true,
            receipts,
        })
    }

    pub fn try_put(
        &self,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
    ) -> Result<String, String> {
        self.try_put_observed(name, content, scope, tier, &MemoryEventContext::default())
    }

    pub fn try_put_observed(
        &self,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
        context: &MemoryEventContext,
    ) -> Result<String, String> {
        self.try_put_with_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            &crate::time::now_iso(),
            &[],
            context,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn try_put_attributed_observed(
        &self,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
        artifact_family: &str,
        producer: &str,
        record_type: &str,
        context: &MemoryEventContext,
    ) -> Result<String, String> {
        self.try_put_attributed_lifecycle_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            artifact_family,
            producer,
            record_type,
            context,
            &MemoryLifecycleInputV1::default(),
        )
    }

    /// Admit one rebuildable Ledger document projection into Cortex. The
    /// projection is searchable through Cortex but remains explicitly typed
    /// and source-bound; it is never treated as authored durable memory.
    #[allow(clippy::too_many_arguments)]
    pub fn try_put_document_projection(
        &self,
        document_id: &str,
        content: &str,
        scope: &str,
        source_ref: &str,
        source_hash: &str,
        source_revision: &str,
        context: &MemoryEventContext,
    ) -> Result<String, String> {
        if document_id.trim().is_empty()
            || source_ref.trim().is_empty()
            || source_hash.trim().is_empty()
            || source_revision.trim().is_empty()
        {
            return Err("document projection provenance is incomplete".into());
        }
        let source_ids = vec![
            format!("document:{document_id}"),
            format!("source-ref:{source_ref}"),
            format!("source-hash:{source_hash}"),
            format!("source-revision:{source_revision}"),
        ];
        self.try_put_with_record_metadata_observed(
            PutRecord {
                name: &format!("document_projection:{document_id}"),
                content,
                scope,
                tier: MemoryTier::Semantic,
            },
            &crate::time::now_iso(),
            &source_ids,
            Some(MemoryRecordMetadata {
                artifact_family: "document_projection".into(),
                producer: "ledger".into(),
                record_type: "document_projection".into(),
            }),
            context,
            &MemoryLifecycleInputV1::default(),
        )
    }

    pub fn try_put_attributed_lifecycle_observed(
        &self,
        record: PutRecord<'_>,
        artifact_family: &str,
        producer: &str,
        record_type: &str,
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
    ) -> Result<String, String> {
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        if !crate::context_telemetry::registered_artifact_family(artifact_family)
            || !valid_registry_token(producer)
            || !valid_registry_token(record_type)
        {
            return Err("memory write attribution is invalid or unregistered".into());
        }
        if crate::memory_provenance::is_reserved_producer(producer) {
            return Err(
                "memory write attribution: the producer namespace `push:` is reserved for memory push"
                    .into(),
            );
        }
        self.try_put_with_record_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            &crate::time::now_iso(),
            &[],
            Some(MemoryRecordMetadata {
                artifact_family: artifact_family.into(),
                producer: producer.into(),
                record_type: record_type.into(),
            }),
            context,
            lifecycle,
        )
    }

    pub fn try_put_with_metadata(
        &self,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
        updated_at: &str,
        source_ids: &[String],
    ) -> Result<String, String> {
        self.try_put_with_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            updated_at,
            source_ids,
            &MemoryEventContext::default(),
        )
    }

    pub fn try_put_with_metadata_observed(
        &self,
        record: PutRecord<'_>,
        updated_at: &str,
        source_ids: &[String],
        context: &MemoryEventContext,
    ) -> Result<String, String> {
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        self.try_put_with_record_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            updated_at,
            source_ids,
            None,
            context,
            &MemoryLifecycleInputV1::default(),
        )
    }

    pub(super) fn try_put_with_record_metadata_observed(
        &self,
        record: PutRecord<'_>,
        updated_at: &str,
        source_ids: &[String],
        supplied_metadata: Option<MemoryRecordMetadata>,
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
    ) -> Result<String, String> {
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        legacy_put_result(self.try_admit_with_record_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            Provenance {
                updated_at,
                source_ids,
            },
            supplied_metadata,
            context,
            lifecycle,
            &[],
        )?)
    }

    pub(crate) fn try_put_attributed_lifecycle_keywords_observed(
        &self,
        record: PutRecord<'_>,
        origin: RecordOrigin<'_>,
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
        extra_keywords: &[String],
        pending_source: Option<PendingAgentSourceRow<'_>>,
    ) -> Result<String, String> {
        let RecordOrigin {
            artifact_family,
            producer,
            record_type,
        } = origin;
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        if !crate::context_telemetry::registered_artifact_family(artifact_family)
            || !valid_registry_token(producer)
            || !valid_registry_token(record_type)
        {
            return Err("memory write attribution is invalid or unregistered".into());
        }
        if crate::memory_provenance::is_reserved_producer(producer) && pending_source.is_none() {
            return Err(
                "memory write attribution: the producer namespace `push:` is reserved for memory push"
                    .into(),
            );
        }
        let admit_metadata = MemoryRecordMetadata {
            artifact_family: artifact_family.into(),
            producer: producer.into(),
            record_type: record_type.into(),
        };
        legacy_put_result(self.try_admit_idempotent_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            &crate::time::now_iso(),
            &[],
            context,
            lifecycle,
            AdmitOptions {
                supplied_metadata: Some(&admit_metadata),
                extra_keywords,
                pending_source,
                ..AdmitOptions::default()
            },
        )?)
    }

    pub(super) fn try_admit_with_record_metadata_observed(
        &self,
        record: PutRecord<'_>,
        provenance: Provenance<'_>,
        supplied_metadata: Option<MemoryRecordMetadata>,
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
        extra_keywords: &[String],
    ) -> Result<AdmissionDispositionV1, String> {
        let Provenance {
            updated_at,
            source_ids,
        } = provenance;
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        self.try_admit_idempotent_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            updated_at,
            source_ids,
            context,
            lifecycle,
            AdmitOptions {
                supplied_metadata: supplied_metadata.as_ref(),
                extra_keywords,
                ..AdmitOptions::default()
            },
        )
    }

    pub(super) fn try_admit_idempotent_observed(
        &self,
        record: PutRecord<'_>,
        updated_at: &str,
        source_ids: &[String],
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
        options: AdmitOptions<'_>,
    ) -> Result<AdmissionDispositionV1, String> {
        let AdmitOptions {
            supplied_metadata,
            admission_receipt,
            extra_keywords,
            pending_source,
            reviewed,
        } = options;
        let supplied_metadata = supplied_metadata.cloned();
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        if updated_at.trim().is_empty() {
            return Err("updated_at is required".into());
        }
        if let Some((key, hash)) = admission_receipt {
            if let Some(disposition) = self.reviewed_admission_disposition(key, hash)? {
                return Ok(disposition);
            }
        }
        if !self.writes_enabled {
            return Err(self.persist_error(
                self.embedder_issue
                    .clone()
                    .unwrap_or_else(|| "memory writes disabled: embedder unavailable".into()),
            ));
        }
        let scope = crate::scope::normalize_scope(scope);
        let id = format!("{scope}/{name}");
        let mut entry_keywords = keywords_of(&format!("{name} {content}"));
        for keyword in extra_keywords {
            if !entry_keywords.iter().any(|existing| existing == keyword) {
                entry_keywords.push(keyword.clone());
            }
        }
        // Before any path that stores the text: a conflict goes to quarantine
        // without reaching the persist step.
        refuse_secret_material(content, &entry_keywords)?;
        let embedding = self.embed_for_write(content)?;
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("memory transaction failed: {e}")))?;
        if let Some((key, expected_hash)) = admission_receipt {
            let previous: Option<(String, String)> = tx
                .query_row(
                    "SELECT payload_hash,disposition_json FROM cortex_admission_receipts_v1 WHERE request_id=?1",
                    [key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|error| self.persist_error(error.to_string()))?;
            if let Some((hash, disposition)) = previous {
                if hash != expected_hash {
                    return Err("proposal admission identity conflict".into());
                }
                return serde_json::from_str(&disposition)
                    .map_err(|error| self.persist_error(error.to_string()));
            }
        }
        let persist_admission_receipt =
            |disposition: &AdmissionDispositionV1| -> Result<(), String> {
                if let Some((key, hash)) = admission_receipt {
                    let encoded =
                        serde_json::to_string(disposition).map_err(|error| error.to_string())?;
                    tx.execute(
                        "INSERT INTO cortex_admission_receipts_v1 VALUES(?1,?2,?3)",
                        rusqlite::params![key, hash, encoded],
                    )
                    .map_err(|error| self.persist_error(error.to_string()))?;
                }
                Ok(())
            };
        let existing = {
            tx.query_row(
                "SELECT access_count, created_at, artifact_family, producer, record_type
                   FROM memories WHERE id = ?1",
                rusqlite::params![id],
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
            .optional()
            .map_err(|e| self.persist_error(format!("memory counter load failed for {id}: {e}")))?
        };
        let event_kind = if existing.is_some() { "update" } else { "put" };
        let access = existing.as_ref().map(|(count, _, _)| *count).unwrap_or(0);
        let created_at = existing
            .as_ref()
            .map(|(_, created_at, _)| created_at.clone())
            .unwrap_or_else(crate::time::now_iso);
        let metadata = supplied_metadata.unwrap_or_else(|| {
            existing
                .clone()
                .map(|(_, _, metadata)| metadata)
                .unwrap_or_default()
        });
        if existing.is_none() {
            // The memory this one replaces is no reason to hold it back.
            let replaced = lifecycle.supersedes.as_deref();
            let near_duplicate =
                Self::admission_near_duplicate_scan(&tx, &scope, &id, replaced, content)
                    .and_then(|lexical| {
                        if lexical.is_some() {
                            Ok(lexical)
                        } else {
                            self.admission_semantic_duplicate_scan(
                                &tx,
                                &scope,
                                &id,
                                replaced,
                                content,
                                Some(&embedding),
                            )
                        }
                    })
                    .map_err(|error| self.persist_error(error))?;
            if let Some(hit) = near_duplicate.filter(|_| !reviewed) {
                if hit.is_duplicate() {
                    let existing_projection: Option<(String, String)> = tx
                        .query_row(
                            "SELECT source_ids, keywords FROM memories WHERE id = ?1",
                            rusqlite::params![hit.existing_id],
                            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                        )
                        .optional()
                        .map_err(|e| {
                            self.persist_error(format!(
                                "admission dedup source lookup failed for {}: {e}",
                                hit.existing_id
                            ))
                        })?;
                    let existing_source_ids: Vec<String> = existing_projection
                        .as_ref()
                        .and_then(|(raw, _)| serde_json::from_str::<Vec<String>>(raw).ok())
                        .unwrap_or_default();
                    let mut union_keywords: Vec<String> = existing_projection
                        .as_ref()
                        .and_then(|(_, raw)| serde_json::from_str::<Vec<String>>(raw).ok())
                        .unwrap_or_default();
                    let mut union = existing_source_ids;
                    let mut added_new = false;
                    for source_id in source_ids {
                        if !union.iter().any(|existing_id| existing_id == source_id) {
                            union.push(source_id.clone());
                            added_new = true;
                        }
                    }
                    for keyword in extra_keywords {
                        if !union_keywords.iter().any(|existing| existing == keyword) {
                            union_keywords.push(keyword.clone());
                            added_new = true;
                        }
                    }
                    if added_new {
                        let union_json = serde_json::to_string(&union).map_err(|e| {
                            self.persist_error(format!("source_ids serialize failed: {e}"))
                        })?;
                        let union_keywords_json =
                            serde_json::to_string(&union_keywords).map_err(|e| {
                                self.persist_error(format!("keywords serialize failed: {e}"))
                            })?;
                        let now = crate::time::now_iso();
                        tx.execute(
                            "UPDATE memories SET source_ids = ?2, keywords = ?3, updated_at = ?4 WHERE id = ?1",
                            rusqlite::params![hit.existing_id, union_json, union_keywords_json, now],
                        )
                        .map_err(|e| {
                            self.persist_error(format!("admission metadata union failed: {e}"))
                        })?;
                        log_memory_event_with_meta(
                            &self.operation_attribution,
                            &tx,
                            MemoryEvent {
                                kind: "admission_update_metadata_only",
                                memory_id: Some(&hit.existing_id),
                                scope_id: Some(&scope),
                                context,
                                quantity: 1,
                                metadata: Some(&metadata),
                            },
                            Some(serde_json::json!({
                                "disposition": "update_metadata_only",
                                "existing_id": hit.existing_id,
                                "similarity": hit.similarity,
                                "exact": hit.exact,
                                "added_source_ids": source_ids,
                                "added_keywords": extra_keywords,
                            })),
                        )
                        .map_err(|e| {
                            self.persist_error(format!("memory admission event failed: {e}"))
                        })?;
                        if let Some(pending) = pending_source {
                            crate::cortex_lifecycle::insert_agent_memory_source_pending_on(
                                &tx,
                                &hit.existing_id,
                                pending,
                            )
                            .map_err(|e| {
                                self.persist_error(format!(
                                    "agent source admission failed for {}: {e}",
                                    hit.existing_id
                                ))
                            })?;
                        }
                        persist_admission_receipt(&AdmissionDispositionV1::UpdateMetadataOnly {
                            existing_id: hit.existing_id.clone(),
                        })?;
                        tx.commit().map_err(|e| {
                            self.persist_error(format!("memory commit failed: {e}"))
                        })?;
                        drop(conn);
                        self.flush_event_outbox()?;
                        self.clear_last_persist_error();
                        return Ok(AdmissionDispositionV1::UpdateMetadataOnly {
                            existing_id: hit.existing_id,
                        });
                    }
                    log_memory_event_with_meta(
                        &self.operation_attribution,
                        &tx,
                        MemoryEvent {
                            kind: "admission_no_op",
                            memory_id: Some(&hit.existing_id),
                            scope_id: Some(&scope),
                            context,
                            quantity: 1,
                            metadata: Some(&metadata),
                        },
                        Some(serde_json::json!({
                            "disposition": "no_op",
                            "existing_id": hit.existing_id,
                            "similarity": hit.similarity,
                            "exact": hit.exact,
                        })),
                    )
                    .map_err(|e| {
                        self.persist_error(format!("memory admission event failed: {e}"))
                    })?;
                    if let Some(pending) = pending_source {
                        crate::cortex_lifecycle::insert_agent_memory_source_pending_on(
                            &tx,
                            &hit.existing_id,
                            pending,
                        )
                        .map_err(|e| {
                            self.persist_error(format!(
                                "agent source admission failed for {}: {e}",
                                hit.existing_id
                            ))
                        })?;
                    }
                    persist_admission_receipt(&AdmissionDispositionV1::NoOp {
                        existing_id: hit.existing_id.clone(),
                    })?;
                    tx.commit()
                        .map_err(|e| self.persist_error(format!("memory commit failed: {e}")))?;
                    drop(conn);
                    self.flush_event_outbox()?;
                    self.clear_last_persist_error();
                    return Ok(AdmissionDispositionV1::NoOp {
                        existing_id: hit.existing_id,
                    });
                }
                // Another text of the same name that waits there stays too.
                let waiting: Option<String> = tx
                    .query_row(
                        "SELECT content FROM memory_quarantine WHERE id = ?1",
                        rusqlite::params![id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|e| {
                        self.persist_error(format!("admission conflict lookup failed: {e}"))
                    })?;
                let id = match waiting {
                    Some(waiting) if waiting != content => {
                        format!("{id}-{}", &crate::digest::digest_str(content)[7..19])
                    }
                    _ => id,
                };
                let now = crate::time::now_iso();
                let tier_json =
                    serde_json::to_string(&tier).unwrap_or_else(|_| "\"Episodic\"".into());
                let keywords_json =
                    serde_json::to_string(&entry_keywords).unwrap_or_else(|_| "[]".into());
                let source_ids_json = serde_json::to_string(source_ids)
                    .map_err(|e| self.persist_error(format!("source_ids serialize failed: {e}")))?;
                let reason = format!(
                    "admission_conflict:existing={};similarity={:.3}",
                    hit.existing_id, hit.similarity
                );
                tx.execute(
                    "INSERT INTO memory_quarantine
                        (id, tier, content, keywords, score, created_at, updated_at, access_count,
                         embedding_q, scope_id, content_hash, source_ids, authority,
                         influence_class, quarantined_at, reason, sensitivity, derivation,
                         artifact_family, producer, record_type)
                     VALUES (?1, ?2, ?3, ?4, 0.5, ?5, ?5, 0, ?6, ?7, ?8, ?9, 'A0', 'unresolved', ?5, ?10, ?11, ?12,
                         ?13, ?14, ?15)
                     ON CONFLICT(id) DO UPDATE SET
                        content = excluded.content, keywords = excluded.keywords,
                        embedding_q = excluded.embedding_q, source_ids = excluded.source_ids,
                        quarantined_at = excluded.quarantined_at, reason = excluded.reason,
                        sensitivity = excluded.sensitivity, derivation = excluded.derivation,
                        artifact_family = excluded.artifact_family, producer = excluded.producer,
                        record_type = excluded.record_type",
                    rusqlite::params![
                        id,
                        tier_json,
                        content,
                        keywords_json,
                        now,
                        embedding_to_quantized_blob(&embedding),
                        scope,
                        content_hash(content),
                        source_ids_json,
                        reason,
                        classify_sensitivity(true),
                        serde_json::json!({
                            "kind": "admission_conflict",
                            "conflictsWith": hit.existing_id,
                        })
                        .to_string(),
                        metadata.artifact_family,
                        metadata.producer,
                        metadata.record_type,
                    ],
                )
                .map_err(|e| {
                    self.persist_error(format!("admission conflict quarantine failed: {e}"))
                })?;
                log_memory_event_with_meta(
                    &self.operation_attribution,
                    &tx,
                    MemoryEvent {
                        kind: "admission_conflict_quarantined",
                        memory_id: Some(&id),
                        scope_id: Some(&scope),
                        context,
                        quantity: 1,
                        metadata: Some(&metadata),
                    },
                    Some(serde_json::json!({
                        "disposition": "conflict_quarantined",
                        "candidate_id": id,
                        "conflicts_with": hit.existing_id,
                        "similarity": hit.similarity,
                    })),
                )
                .map_err(|e| self.persist_error(format!("memory admission event failed: {e}")))?;
                persist_admission_receipt(&AdmissionDispositionV1::ConflictQuarantined {
                    candidate_id: id.clone(),
                    conflicts_with: hit.existing_id.clone(),
                    similarity: hit.similarity,
                })?;
                tx.commit()
                    .map_err(|e| self.persist_error(format!("memory commit failed: {e}")))?;
                drop(conn);
                self.flush_event_outbox()?;
                self.clear_last_persist_error();
                return Ok(AdmissionDispositionV1::ConflictQuarantined {
                    candidate_id: id,
                    conflicts_with: hit.existing_id,
                    similarity: hit.similarity,
                });
            }
        }
        let entry = MemoryEntry {
            id: id.clone(),
            tier,
            embedding: Some(embedding),
            content: content.to_string(),
            keywords: entry_keywords,
            score: 0.6,
            created_at,
            access_count: access as u32,
            scope_id: scope,
        };
        self.persist_entry_with_record_lifecycle_on(
            &tx, &entry, updated_at, source_ids, &metadata, lifecycle,
        )?;
        self.apply_lifecycle_input_on(&tx, &entry, lifecycle, context)?;
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: event_kind,
                memory_id: Some(&entry.id),
                scope_id: Some(&entry.scope_id),
                context,
                quantity: 1,
                metadata: Some(&metadata),
            },
        )
        .map_err(|e| self.persist_error(format!("memory {event_kind} event failed: {e}")))?;
        if let Some(pending) = pending_source {
            crate::cortex_lifecycle::insert_agent_memory_source_pending_on(&tx, &id, pending)
                .map_err(|e| {
                    self.persist_error(format!("agent source admission failed for {id}: {e}"))
                })?;
        }
        persist_admission_receipt(&AdmissionDispositionV1::Inserted { id: id.clone() })?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("memory commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(entry);
        self.clear_last_persist_error();
        Ok(AdmissionDispositionV1::Inserted { id })
    }

    pub(super) fn normalized_admission_text(content: &str) -> String {
        content
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }

    pub(super) fn admission_shingles(normalized: &str) -> HashSet<String> {
        let words: Vec<&str> = normalized.split(' ').collect();
        let width = Self::ADMISSION_PREFILTER_SHINGLE_WIDTH;
        if words.is_empty() {
            return HashSet::new();
        }
        if words.len() <= width {
            return HashSet::from([normalized.to_owned()]);
        }
        words
            .windows(width)
            .map(|window| window.join(" "))
            .collect()
    }

    pub(super) fn jaccard(left: &HashSet<String>, right: &HashSet<String>) -> f64 {
        if left.is_empty() || right.is_empty() {
            return 0.0;
        }
        let intersection = left.intersection(right).count();
        let union = left.union(right).count();
        intersection as f64 / union.max(1) as f64
    }

    pub(super) fn admission_near_duplicate_scan(
        conn: &rusqlite::Connection,
        scope_id: &str,
        incoming_id: &str,
        replaced: Option<&str>,
        incoming: &str,
    ) -> Result<Option<AdmissionNearDuplicateHit>, String> {
        let incoming_normalized = Self::normalized_admission_text(incoming);
        let incoming_shingles = (incoming_normalized.chars().count()
            >= Self::ADMISSION_PREFILTER_MIN_SPECIFICITY_CHARS)
            .then(|| Self::admission_shingles(&incoming_normalized));
        let rows: Vec<(String, String)> = conn
            .prepare(
                "SELECT id, content FROM memories
                 WHERE scope_id = ?1 AND id <> ?2 AND lifecycle_state = 'active'
                 ORDER BY created_at DESC, id DESC LIMIT ?3",
            )
            .map_err(|e| format!("admission pre-filter scan failed: {e}"))?
            .query_map(
                rusqlite::params![
                    scope_id,
                    incoming_id,
                    Self::ADMISSION_PREFILTER_CANDIDATE_LIMIT as i64,
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .map_err(|e| format!("admission pre-filter scan failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("admission pre-filter scan failed: {e}"))?;
        let mut best: Option<AdmissionNearDuplicateHit> = None;
        for (id, content) in rows {
            if replaced == Some(id.as_str()) {
                continue;
            }
            let normalized = Self::normalized_admission_text(&content);
            let exact = normalized == incoming_normalized;
            let similarity = match &incoming_shingles {
                _ if exact => 1.0,
                Some(shingles) => Self::jaccard(shingles, &Self::admission_shingles(&normalized)),
                None => continue,
            };
            if similarity < Self::ADMISSION_PREFILTER_CONFLICT_THRESHOLD {
                continue;
            }
            let hit = AdmissionNearDuplicateHit {
                existing_id: id,
                similarity,
                exact,
                semantic: false,
                // The normalized texts have lost the case that tells `loadCache` from `loadcache`.
                material_difference: admission_material_difference(incoming, &content),
            };
            if exact && hit.is_duplicate() {
                return Ok(Some(hit));
            }
            let better = best.as_ref().is_none_or(|best| {
                (hit.is_duplicate(), hit.similarity) > (best.is_duplicate(), best.similarity)
            });
            if better {
                best = Some(hit);
            }
        }
        Ok(best)
    }

    pub(super) fn admission_identified_neighbor(
        &self,
        conn: &rusqlite::Connection,
        scope_id: &str,
        incoming_id: &str,
        replaced: Option<&str>,
        incoming_content: &str,
        incoming_embedding: &[f32],
    ) -> Option<AdmissionNearDuplicateHit> {
        let path = identified_vector_path(conn)?;
        if !path.is_file() {
            return None;
        }
        let store = rightkit_embed::VectorStore::open(&path, incoming_embedding.len()).ok()?;
        let nearest = store
            .nearest_identified(
                scope_id,
                self.embedder.model_id(),
                incoming_embedding,
                Self::ADMISSION_PREFILTER_CANDIDATE_LIMIT.saturating_add(1),
            )
            .ok()?;
        for hit in nearest {
            if hit.key == incoming_id || replaced == Some(hit.key.as_str()) {
                continue;
            }
            if !hit.score.is_finite() || hit.score < Self::ADMISSION_PARAPHRASE_COSINE_THRESHOLD {
                return None;
            }
            let content: Option<String> = conn
                .query_row(
                    "SELECT content FROM memories
                     WHERE id = ?1 AND scope_id = ?2 AND lifecycle_state = 'active'",
                    rusqlite::params![hit.key, scope_id],
                    |row| row.get(0),
                )
                .optional()
                .ok()?;
            let Some(content) = content else {
                continue;
            };
            return Some(AdmissionNearDuplicateHit {
                existing_id: hit.key,
                similarity: f64::from(hit.score),
                exact: false,
                semantic: true,
                material_difference: admission_material_difference(incoming_content, &content),
            });
        }
        None
    }

    pub(super) fn admission_semantic_duplicate_scan(
        &self,
        conn: &rusqlite::Connection,
        scope_id: &str,
        incoming_id: &str,
        replaced: Option<&str>,
        incoming_content: &str,
        incoming_embedding: Option<&[f32]>,
    ) -> Result<Option<AdmissionNearDuplicateHit>, String> {
        let Some(incoming_embedding) = incoming_embedding else {
            return Ok(None);
        };
        if self.embedder.model_id() == "hash-256" {
            return Ok(None);
        }
        if let Some(hit) = self.admission_identified_neighbor(
            conn,
            scope_id,
            incoming_id,
            replaced,
            incoming_content,
            incoming_embedding,
        ) {
            return Ok(Some(hit));
        }
        let mut statement = conn
            .prepare(
                "SELECT id, content, embedding_q, embed_model FROM memories
                 WHERE scope_id = ?1 AND id <> ?2 AND lifecycle_state = 'active'
                 ORDER BY created_at DESC, id DESC LIMIT ?3",
            )
            .map_err(|error| format!("admission semantic scan failed: {error}"))?;
        let mut rows = statement
            .query(rusqlite::params![
                scope_id,
                incoming_id,
                Self::ADMISSION_PREFILTER_CANDIDATE_LIMIT as i64,
            ])
            .map_err(|error| format!("admission semantic scan failed: {error}"))?;
        let mut best: Option<AdmissionNearDuplicateHit> = None;
        while let Some(row) = rows
            .next()
            .map_err(|error| format!("admission semantic scan failed: {error}"))?
        {
            let id: String = row
                .get(0)
                .map_err(|error| format!("admission semantic id load failed: {error}"))?;
            if replaced == Some(id.as_str()) {
                continue;
            }
            let model: Option<String> = row
                .get(3)
                .map_err(|error| format!("admission semantic model load failed: {error}"))?;
            if model
                .as_deref()
                .is_some_and(|model| model != self.embedder.model_id())
            {
                continue;
            }
            let quantized: Option<Vec<u8>> = row
                .get(2)
                .map_err(|error| format!("admission semantic vector load failed: {error}"))?;
            let embedding = quantized.as_deref().and_then(quantized_blob_to_embedding);
            let Some(embedding) = embedding else {
                continue;
            };
            let similarity = rightkit_embed::cosine_similarity(incoming_embedding, &embedding);
            if !similarity.is_finite()
                || similarity < Self::ADMISSION_PARAPHRASE_COSINE_THRESHOLD
                || best
                    .as_ref()
                    .is_some_and(|hit| f64::from(similarity) <= hit.similarity)
            {
                continue;
            }
            let content: String = row
                .get(1)
                .map_err(|error| format!("admission semantic content load failed: {error}"))?;
            best = Some(AdmissionNearDuplicateHit {
                existing_id: id,
                similarity: f64::from(similarity),
                exact: false,
                semantic: true,
                material_difference: admission_material_difference(incoming_content, &content),
            });
        }
        Ok(best)
    }

    pub(super) fn try_rebuild_fts5_from_canonical(&self) -> Result<usize, String> {
        let documents: Vec<rightkit_memory_store::Fts5Document> = {
            let conn = self.db.lock();
            conn.prepare(
                "SELECT id, record_type, scope_id, lifecycle_state, authority, content, keywords
                   FROM memories
                  WHERE NOT EXISTS (SELECT 1 FROM cortex_recall_suppression_v1 s
                                     WHERE s.memory_id = memories.id AND s.suppressed = 1)
                  ORDER BY id",
            )
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| {
                        Ok(rightkit_memory_store::Fts5Document {
                            record_id: row.get(0)?,
                            record_type: row.get(1)?,
                            session_id: None,
                            scope_id: row.get(2)?,
                            lifecycle: row.get(3)?,
                            authority: row.get(4)?,
                            content: row.get(5)?,
                            keywords: row.get(6)?,
                        })
                    })
                    .and_then(|rows| rows.collect())
            })
            .map_err(|e| self.persist_error(format!("fts5 rebuild source query failed: {e}")))?
        };
        let count = documents.len();
        let conn = self.db.lock();
        rightkit_memory_store::Fts5Projection::new(&conn)
            .rebuild(documents)
            .map_err(|e| self.persist_error(format!("fts5 rebuild failed: {e}")))?;
        Ok(count)
    }

    pub fn erase_source(&self, id: &str, request_id: &str) -> Result<bool, String> {
        if id.trim().is_empty() || request_id.trim().is_empty() {
            return Err("erasing a source requires a memory id and a source id".into());
        }
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("source erase transaction failed: {e}")))?;
        let removed = crate::cortex_lifecycle::erase_agent_memory_source_on(&tx, id, request_id)
            .map_err(|e| self.persist_error(format!("source erase failed for {id}: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("source erase commit failed: {e}")))?;
        Ok(removed > 0)
    }

    pub fn hard_erase(&self, id: &str) -> Result<bool, String> {
        if id.trim().is_empty() {
            return Err("hard erase requires a memory id".into());
        }
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("hard erase transaction failed: {e}")))?;
        crate::cortex_lifecycle::ensure_memory_schema(&tx)
            .map_err(|e| self.persist_error(format!("hard erase schema ensure failed: {e}")))?;
        let found = tx
            .query_row(
                "SELECT scope_id, artifact_family, producer, record_type FROM memories WHERE id = ?1",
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
            .map_err(|e| self.persist_error(format!("hard erase lookup failed for {id}: {e}")))?;
        let found = match found {
            Some(found) => Some(found),
            None => tx
                .query_row(
                    "SELECT scope_id FROM memory_quarantine WHERE id = ?1",
                    rusqlite::params![id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("hard erase quarantine lookup failed for {id}: {e}"))
                })?
                .map(|scope_id| (scope_id, MemoryRecordMetadata::default())),
        };
        let Some((scope_id, metadata)) = (match found {
            Some(found) => Some(found),
            None => tx
                .query_row(
                    "SELECT scope_id FROM cortex_agent_memory_source_v1 WHERE memory_id = ?1 LIMIT 1",
                    rusqlite::params![id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("hard erase source lookup failed for {id}: {e}"))
                })?
                .map(|scope_id| (scope_id, MemoryRecordMetadata::default())),
        }) else {
            return Ok(false);
        };
        crate::cortex_lifecycle::erase_agent_memory_sources_on(&tx, id).map_err(|e| {
            self.persist_error(format!("hard erase source rows failed for {id}: {e}"))
        })?;
        purge_identified_vector(&tx, id).map_err(|e| self.persist_error(e))?;
        tx.execute("DELETE FROM memories WHERE id = ?1", rusqlite::params![id])
            .map_err(|e| self.persist_error(format!("hard erase failed for {id}: {e}")))?;
        tx.execute(
            "DELETE FROM memory_quarantine WHERE id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| {
            self.persist_error(format!("hard erase quarantine copy failed for {id}: {e}"))
        })?;
        tx.execute("DELETE FROM links WHERE src_id = ?1", rusqlite::params![id])
            .map_err(|e| self.persist_error(format!("hard erase links failed for {id}: {e}")))?;
        let leaf_slug = id.rsplit('/').next().unwrap_or(id);
        tx.execute(
            "DELETE FROM links WHERE (dst_slug = ?1 OR dst_slug = ?2)
              AND NOT EXISTS (SELECT 1 FROM memories m
                              WHERE m.id = links.dst_slug OR m.id LIKE '%/' || links.dst_slug)",
            rusqlite::params![id, leaf_slug],
        )
        .map_err(|e| {
            self.persist_error(format!("hard erase inbound links failed for {id}: {e}"))
        })?;
        tx.execute(
            "INSERT INTO deletions (id, deleted_at) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET deleted_at=excluded.deleted_at",
            rusqlite::params![id, crate::time::now_iso()],
        )
        .map_err(|e| self.persist_error(format!("hard erase tombstone failed for {id}: {e}")))?;
        tx.execute(
            "DELETE FROM cortex_recall_suppression_v1 WHERE memory_id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| self.persist_error(format!("hard erase suppression failed for {id}: {e}")))?;
        let fts_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cortex_fts5')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| self.persist_error(format!("hard erase fts probe failed for {id}: {e}")))?;
        if fts_exists {
            tx.execute(
                "DELETE FROM cortex_fts5 WHERE record_id = ?1",
                rusqlite::params![id],
            )
            .map_err(|e| {
                self.persist_error(format!("hard erase fts projection failed for {id}: {e}"))
            })?;
        }
        let context = MemoryEventContext::new("hard_erase");
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: "hard_erase",
                memory_id: Some(id),
                scope_id: Some(&scope_id),
                context: &context,
                quantity: 1,
                metadata: Some(&metadata),
            },
        )
        .map_err(|e| self.persist_error(format!("hard erase event failed for {id}: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("hard erase commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        self.clear_last_persist_error();
        Ok(true)
    }

    pub fn purge(&self, id: &str) -> Result<crate::cortex_lifecycle::PurgeReceiptV1, String> {
        let receipt =
            crate::cortex_lifecycle::purge_memory(self, id).map_err(|error| error.to_string())?;
        {
            let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
            for purged in &receipt.purged_ids {
                registry.remove(purged);
            }
        }
        if !receipt.purged_ids.is_empty() {
            crate::cortex_lifecycle::scrub_purged_pages(&self.db.lock()).map_err(|error| {
                format!("memory {id} is removed, but its old pages could not be cleared: {error}")
            })?;
        }
        Ok(receipt)
    }

    pub fn backup_cortex(&self) -> Result<CortexBackupV1, String> {
        let conn = self.db.lock();
        crate::cortex_lifecycle::add_quarantine_record_columns(&conn)
            .map_err(|e| format!("backup quarantine schema failed: {e}"))?;
        let mut memories = Vec::new();
        let mut statement = conn
            .prepare(
                "SELECT id, tier, content, keywords, score, created_at, updated_at, access_count,
                        embedding_q, scope_id, inject_count, content_hash, embed_model,
                        source_ids, artifact_family, producer, record_type, authority,
                        influence_class, lifecycle_state, effective_from_ms, effective_until_ms,
                        expires_at_ms, review_after_ms, superseded_by, priority_class,
                        confidence, confidence_basis, sensitivity, derivation
                   FROM memories ORDER BY id",
            )
            .map_err(|e| format!("backup read failed: {e}"))?;
        let rows = statement
            .query_map([], backup_row_from_row)
            .map_err(|e| format!("backup read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup read failed: {e}"))?;
        memories.extend(rows);
        let mut quarantined = Vec::new();
        let mut statement = conn
            .prepare(
                "SELECT id, tier, content, keywords, score, created_at, updated_at, access_count,
                        embedding_q, scope_id, inject_count, content_hash, embed_model,
                        source_ids, COALESCE(artifact_family, 'memory'),
                        COALESCE(producer, 'manual'), COALESCE(record_type, 'memory'),
                        authority, influence_class, lifecycle_state,
                        effective_from_ms, effective_until_ms, expires_at_ms, review_after_ms,
                        superseded_by, priority_class, confidence, confidence_basis,
                        sensitivity, derivation, quarantined_at, reason
                   FROM memory_quarantine ORDER BY id",
            )
            .map_err(|e| format!("backup quarantine read failed: {e}"))?;
        let rows = statement
            .query_map([], backup_quarantine_row_from_row)
            .map_err(|e| format!("backup quarantine read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup quarantine read failed: {e}"))?;
        quarantined.extend(rows);
        let mut links = Vec::new();
        let mut statement = conn
            .prepare("SELECT src_id, dst_slug FROM links ORDER BY src_id, dst_slug")
            .map_err(|e| format!("backup links read failed: {e}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(CortexBackupLinkV1 {
                    src_id: row.get(0)?,
                    dst_slug: row.get(1)?,
                })
            })
            .map_err(|e| format!("backup links read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup links read failed: {e}"))?;
        links.extend(rows);
        drop(statement);
        let mut suppression = Vec::new();
        let mut statement = conn
            .prepare("SELECT memory_id, scope_id, content_hash, suppressed, decision_hash FROM cortex_recall_suppression_v1 ORDER BY memory_id")
            .map_err(|e| format!("backup suppression read failed: {e}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(CortexBackupSuppressionV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    content_hash: row.get(2)?,
                    suppressed: row.get::<_, i64>(3)? != 0,
                    decision_hash: row.get(4)?,
                })
            })
            .map_err(|e| format!("backup suppression read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup suppression read failed: {e}"))?;
        suppression.extend(rows);
        drop(statement);
        let mut relations = Vec::new();
        let mut statement = conn
            .prepare(
                "SELECT relation_id, source_id, target_id, relation, provenance_producer,
                        provenance_ref, created_at
                   FROM memory_relation ORDER BY relation_id",
            )
            .map_err(|e| format!("backup relations read failed: {e}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(CortexBackupRelationV1 {
                    relation_id: row.get(0)?,
                    source_id: row.get(1)?,
                    target_id: row.get(2)?,
                    relation: row.get(3)?,
                    provenance_producer: row.get(4)?,
                    provenance_ref: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })
            .map_err(|e| format!("backup relations read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup relations read failed: {e}"))?;
        relations.extend(rows);
        drop(statement);
        let agent_sources = crate::cortex_lifecycle::agent_memory_sources_on(&conn)
            .map_err(|e| format!("backup agent-source read failed: {e}"))?;
        let payload_sha256 = cortex_backup_digest(
            &memories,
            &quarantined,
            &links,
            &suppression,
            &relations,
            &agent_sources,
        );
        Ok(CortexBackupV1 {
            schema_version: CORTEX_BACKUP_SCHEMA_VERSION.to_owned(),
            created_at: crate::time::now_iso(),
            embed_model: self.embedder.model_id().to_owned(),
            memories,
            quarantined,
            links,
            suppression,
            relations,
            agent_sources,
            payload_sha256,
        })
    }

    pub fn restore_cortex(&self, backup: &CortexBackupV1) -> Result<usize, String> {
        if backup.schema_version != CORTEX_BACKUP_SCHEMA_VERSION {
            return Err(format!(
                "unsupported backup schema {}",
                backup.schema_version
            ));
        }
        let expected = cortex_backup_digest(
            &backup.memories,
            &backup.quarantined,
            &backup.links,
            &backup.suppression,
            &backup.relations,
            &backup.agent_sources,
        );
        if backup.payload_sha256 != expected {
            return Err("backup payload digest mismatch".into());
        }
        let mut conn = self.db.lock();
        conn.execute_batch("PRAGMA secure_delete=ON;")
            .map_err(|e| self.persist_error(format!("restore secure delete failed: {e}")))?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("restore transaction failed: {e}")))?;
        crate::cortex_lifecycle::ensure_memory_schema(&tx)
            .map_err(|e| self.persist_error(format!("restore schema ensure failed: {e}")))?;
        crate::cortex_lifecycle::erase_all_agent_memory_sources_on(&tx)
            .map_err(|e| self.persist_error(format!("restore source wipe failed: {e}")))?;
        purge_all_identified_vectors(&tx).map_err(|e| self.persist_error(e))?;
        tx.execute("DELETE FROM memories", [])
            .map_err(|e| self.persist_error(format!("restore wipe failed: {e}")))?;
        tx.execute("DELETE FROM memory_quarantine", [])
            .map_err(|e| self.persist_error(format!("restore wipe failed: {e}")))?;
        tx.execute("DELETE FROM links", [])
            .map_err(|e| self.persist_error(format!("restore wipe failed: {e}")))?;
        tx.execute("DELETE FROM cortex_recall_suppression_v1", [])
            .map_err(|e| self.persist_error(format!("restore suppression wipe failed: {e}")))?;
        tx.execute("DELETE FROM memory_relation", [])
            .map_err(|e| self.persist_error(format!("restore relations wipe failed: {e}")))?;
        for row in &backup.memories {
            restore_backup_row(&tx, row, false)?;
        }
        for row in &backup.quarantined {
            restore_backup_row(&tx, row, true)?;
        }
        for link in &backup.links {
            tx.execute(
                "INSERT OR IGNORE INTO links (src_id, dst_slug) VALUES (?1, ?2)",
                rusqlite::params![link.src_id, link.dst_slug],
            )
            .map_err(|e| self.persist_error(format!("restore links failed: {e}")))?;
        }
        for row in &backup.suppression {
            tx.execute(
                "INSERT INTO cortex_recall_suppression_v1(memory_id,scope_id,content_hash,suppressed,decision_hash) VALUES(?1,?2,?3,?4,?5)",
                rusqlite::params![row.memory_id, row.scope_id, row.content_hash, row.suppressed as i64, row.decision_hash],
            )
            .map_err(|e| self.persist_error(format!("restore suppression failed: {e}")))?;
        }
        for relation in &backup.relations {
            tx.execute(
                "INSERT INTO memory_relation
                    (relation_id, source_id, target_id, relation, provenance_producer,
                     provenance_ref, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    relation.relation_id,
                    relation.source_id,
                    relation.target_id,
                    relation.relation,
                    relation.provenance_producer,
                    relation.provenance_ref,
                    relation.created_at,
                ],
            )
            .map_err(|e| {
                self.persist_error(format!(
                    "restore relations failed for {}: {e}",
                    relation.relation_id
                ))
            })?;
        }
        for row in &backup.agent_sources {
            crate::cortex_lifecycle::insert_agent_memory_source_on(&tx, row).map_err(|e| {
                self.persist_error(format!(
                    "restore agent source failed for {}:{}: {e}",
                    row.scope_id, row.request_id
                ))
            })?;
        }
        rightkit_memory_store::memdb::stamp_named_scopes_on(&tx)
            .map_err(|e| self.persist_error(format!("restore scope stamp failed: {e}")))?;
        crate::cortex_lifecycle::replay_purges_on(&tx)
            .map_err(|e| self.persist_error(format!("restore purge replay failed: {e}")))?;
        let restored: i64 = tx
            .query_row(
                "SELECT (SELECT COUNT(*) FROM memories) + (SELECT COUNT(*) FROM memory_quarantine)",
                [],
                |row| row.get(0),
            )
            .map_err(|e| self.persist_error(format!("restore count failed: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("restore commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.reload_registry_from_db()?;
        self.try_rebuild_fts5_from_canonical()?;
        crate::cortex_lifecycle::scrub_purged_pages(&self.db.lock())
            .map_err(|e| self.persist_error(format!("restore page clearing failed: {e}")))?;
        self.clear_last_persist_error();
        usize::try_from(restored).map_err(|e| format!("restore count failed: {e}"))
    }

    pub(super) fn reload_registry_from_db(&self) -> Result<(), String> {
        let rows: Vec<MemoryEntry> = {
            let conn = self.db.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT id, tier, content, keywords, score, created_at, access_count,
                        embedding_q, scope_id, embed_model FROM memories ORDER BY id",
                )
                .map_err(|e| format!("registry reload read failed: {e}"))?;
            let collected = stmt
                .query_map([], |row| {
                    let embedding_q: Option<Vec<u8>> = row.get(7)?;
                    let embedding = match embedding_q {
                        Some(blob) => {
                            Some(quantized_blob_to_embedding(&blob).ok_or_else(|| {
                                rusqlite::Error::InvalidColumnType(
                                    7,
                                    "embedding_q".into(),
                                    rusqlite::types::Type::Blob,
                                )
                            })?)
                        }
                        None => None,
                    };
                    let stored: Option<String> = row.get(9)?;
                    let foreign = stored.is_some_and(|model| model != self.embedder.model_id());
                    Ok(MemoryEntry {
                        id: row.get(0)?,
                        tier: serde_json::from_str(&row.get::<_, String>(1)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        content: row.get(2)?,
                        keywords: serde_json::from_str(&row.get::<_, String>(3)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        score: row.get(4)?,
                        created_at: row.get(5)?,
                        access_count: row.get::<_, i64>(6)?.max(0) as u32,
                        embedding: embedding.filter(|_| !foreign),
                        scope_id: row.get(8)?,
                    })
                })
                .map_err(|e| format!("registry reload read failed: {e}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("registry reload read failed: {e}"))?;
            collected
        };
        let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
        let existing_ids: Vec<String> = registry
            .all()
            .into_iter()
            .map(|entry| entry.id.clone())
            .collect();
        for id in existing_ids {
            registry.remove(&id);
        }
        for entry in rows {
            registry.insert(entry);
        }
        Ok(())
    }

    pub(super) fn reviewed_admission_disposition(
        &self,
        request_id: &str,
        payload_hash: &str,
    ) -> Result<Option<AdmissionDispositionV1>, String> {
        let db = self.db.lock();
        let previous: Option<(String, String)> = db
            .query_row(
                "SELECT payload_hash,disposition_json FROM cortex_admission_receipts_v1 WHERE request_id=?1",
                [request_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        match previous {
            Some((hash, _)) if hash != payload_hash => {
                Err("proposal admission identity conflict".into())
            }
            Some((_, disposition)) => serde_json::from_str(&disposition)
                .map(Some)
                .map_err(|error| error.to_string()),
            None => Ok(None),
        }
    }

    pub(crate) fn admission_utility_eligibility(payload: &serde_json::Value) -> serde_json::Value {
        let explicit_user = payload
            .get("explicitUser")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let high_consequence = payload
            .get("highConsequence")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let protected = explicit_user || high_consequence;
        let explicitly_ephemeral = payload
            .get("utilityClass")
            .or_else(|| payload.get("retention"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| matches!(value, "ephemeral" | "transient"));
        let eligible = protected || !explicitly_ephemeral;
        let reason = if protected {
            "protected_explicit_user_or_high_consequence"
        } else if explicitly_ephemeral {
            "explicitly_ephemeral"
        } else {
            "durable_candidate"
        };
        serde_json::json!({
            "schemaVersion": 1,
            "policyVersion": "cortex.admission-utility.v1",
            "eligible": eligible,
            "protected": protected,
            "explicitUser": explicit_user,
            "highConsequence": high_consequence,
            "observedUsageCount": 0,
            "lowUsageDecisive": false,
            "reasonCodes": [reason]
        })
    }

    pub(crate) fn reviewed_admission_receipt(
        &self,
        request_id: &str,
        payload_hash: &str,
        payload: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, String> {
        let disposition = self.reviewed_admission_disposition(request_id, payload_hash)?;
        if disposition.is_some() {
            self.reload_registry_from_db()?;
        }
        let utility = Self::admission_utility_eligibility(payload);
        Ok(disposition.map(|value| Self::reviewed_disposition_json(value, utility)))
    }

    pub(super) fn reviewed_disposition_json(
        disposition: AdmissionDispositionV1,
        utility: serde_json::Value,
    ) -> serde_json::Value {
        let mut receipt = match disposition {
            AdmissionDispositionV1::Inserted { id } => {
                serde_json::json!({"outcome":"approved","memoryId":id})
            }
            AdmissionDispositionV1::NoOp { existing_id }
            | AdmissionDispositionV1::UpdateMetadataOnly { existing_id } => {
                serde_json::json!({"outcome":"duplicate","existingId":existing_id})
            }
            AdmissionDispositionV1::ConflictQuarantined {
                candidate_id,
                conflicts_with,
                ..
            } => serde_json::json!({
                "outcome":"conflict",
                "candidateId":candidate_id,
                "existingId":conflicts_with
            }),
        };
        receipt["utilityEligibility"] = utility;
        receipt
    }

    pub(crate) fn admit_reviewed_proposal(
        &self,
        proposal_id: &str,
        payload_hash: &str,
        payload: &serde_json::Value,
        scope: &str,
    ) -> Result<serde_json::Value, String> {
        let utility = Self::admission_utility_eligibility(payload);
        if utility["eligible"] != true {
            return Ok(serde_json::json!({
                "outcome":"utility_ineligible",
                "proposalId":proposal_id,
                "canonicalMutation":false,
                "utilityEligibility":utility
            }));
        }
        let text = payload
            .get("text")
            .or_else(|| payload.get("content"))
            .and_then(serde_json::Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| "proposal has no durable text".to_owned())?;
        let name = format!(
            "proposal-{}",
            &crate::digest::digest_str(proposal_id)[7..39]
        );
        let sources = vec![proposal_id.to_owned()];
        let lifecycle = MemoryLifecycleInputV1 {
            authority: Some("A4".into()),
            influence_class: Some("reference".into()),
            ..Default::default()
        };
        let tier = if payload.get("kind").and_then(serde_json::Value::as_str) == Some("episodic") {
            MemoryTier::Episodic
        } else {
            MemoryTier::Semantic
        };
        let disposition = self.try_admit_idempotent_observed(
            PutRecord {
                name: &name,
                content: text,
                scope,
                tier,
            },
            &crate::time::now_iso(),
            &sources,
            &MemoryEventContext::new("proposal_admission"),
            &lifecycle,
            AdmitOptions {
                admission_receipt: Some((proposal_id, payload_hash)),
                ..AdmitOptions::default()
            },
        )?;
        self.reload_registry_from_db()?;
        Ok(Self::reviewed_disposition_json(disposition, utility))
    }

    pub fn admit_approved_proposal(
        &self,
        proposal_id: &str,
        payload_json: &str,
    ) -> Result<ApprovedProposalAdmissionV1, StoreError> {
        if proposal_id.trim().is_empty() {
            return Err(StoreError::Admission("proposal_id is required".into()));
        }
        let payload: serde_json::Value = serde_json::from_str(payload_json).map_err(|error| {
            StoreError::Admission(format!("proposal payload is not valid JSON: {error}"))
        })?;
        let text = payload
            .get("text")
            .or_else(|| payload.get("content"))
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                StoreError::Admission("proposal payload carries no text or content field".into())
            })?;
        let scope = crate::scope::normalize_scope(
            payload
                .get("scopeId")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or("proposed"),
        );
        let name = format!(
            "proposal-{}",
            &crate::digest::digest_str(proposal_id)[7..39]
        );
        let own = format!("{scope}/{name}");
        let admitted: Option<String> = self
            .db
            .lock()
            .query_row("SELECT id FROM memories WHERE id = ?1", [&own], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|error| {
                StoreError::Admission(format!("proposal memory lookup failed: {error}"))
            })?;
        // Admitted before: writing it again would undo what was changed in it since.
        if let Some(existing_id) = admitted {
            return Ok(ApprovedProposalAdmissionV1::Duplicate { existing_id });
        }
        self.try_admit_with_record_metadata_observed(
            PutRecord {
                name: &name,
                content: text,
                scope: &scope,
                tier: MemoryTier::Semantic,
            },
            Provenance {
                updated_at: &crate::time::now_iso(),
                source_ids: &[],
            },
            None,
            &MemoryEventContext::new("proposal_admission"),
            &MemoryLifecycleInputV1::default(),
            &[],
        )
        .map(|disposition| match disposition {
            AdmissionDispositionV1::Inserted { id } => {
                ApprovedProposalAdmissionV1::Admitted { memory_id: id }
            }
            AdmissionDispositionV1::NoOp { existing_id }
            | AdmissionDispositionV1::UpdateMetadataOnly { existing_id } => {
                ApprovedProposalAdmissionV1::Duplicate { existing_id }
            }
            AdmissionDispositionV1::ConflictQuarantined { conflicts_with, .. } => {
                ApprovedProposalAdmissionV1::Conflict {
                    existing_id: conflicts_with,
                }
            }
        })
        .map_err(StoreError::Admission)
    }

    /// Compatibility wrapper for older call sites. New service/CLI paths should use
    /// [`try_put`](Self::try_put) so write failures are visible to callers.
    pub fn put(&self, name: &str, content: &str, scope: &str, tier: MemoryTier) -> String {
        self.try_put(name, content, scope, tier)
            .unwrap_or_else(|err| {
                stderr_line!("[memory] put failed: {err}");
                String::new()
            })
    }

    pub fn try_delete(&self, id: &str) -> Result<bool, String> {
        self.try_delete_observed(id, &MemoryEventContext::default())
    }
}
