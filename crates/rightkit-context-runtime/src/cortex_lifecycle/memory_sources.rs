use super::*;

pub(super) fn fail(code: &'static str, message: impl Into<String>) -> LifecycleError {
    LifecycleError {
        code,
        message: message.into(),
        retryable: false,
    }
}

pub(super) fn storage(error: impl std::fmt::Display) -> LifecycleError {
    LifecycleError {
        code: "cortex_storage_unavailable",
        message: error.to_string(),
        retryable: true,
    }
}

pub fn trust_path(store: &MemoryStore) -> Result<PathBuf> {
    store
        .db()
        .event_db_path()
        .map(|p| p.with_file_name("cortex-review-trust.v1.json"))
        .ok_or_else(|| {
            fail(
                "cortex_review_unavailable",
                "installation-backed review trust is unavailable",
            )
        })
}

pub(super) fn load_trust(store: &MemoryStore) -> Result<ReviewerTrustV1> {
    let path = trust_path(store)?;
    let meta = std::fs::symlink_metadata(&path).map_err(|_| {
        fail(
            "cortex_review_unavailable",
            "review trust has not been enrolled",
        )
    })?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_PAYLOAD_BYTES as u64 {
        return Err(fail(
            "cortex_review_unavailable",
            "invalid installation review trust file",
        ));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(storage)?
        .take((MAX_PAYLOAD_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(storage)?;
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(fail(
            "cortex_review_unavailable",
            "review trust exceeds limit",
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| fail("cortex_review_unavailable", "malformed review trust"))
}

pub(super) fn verify_review(
    store: &MemoryStore,
    review: &ReviewedEffectV1,
    repository: &str,
    scope: &str,
) -> Result<()> {
    verify_with_trust(
        store,
        review,
        repository,
        scope,
        &load_trust(store)?,
        crate::time::now_millis() as u64,
    )
}

pub(super) fn verify_with_trust(
    store: &MemoryStore,
    review: &ReviewedEffectV1,
    repository: &str,
    scope: &str,
    trust: &ReviewerTrustV1,
    now: u64,
) -> Result<()> {
    if review.schema_version != 1
        || review.policy_version != REVIEW_POLICY
        || trust.schema_version != 1
        || trust.cortex_store_id != store.cortex_store_id()
        || review.installation_id != trust.installation_id
        || review.cortex_store_id != trust.cortex_store_id
        || review.repository_id != repository
        || review.scope_id != scope
    {
        return Err(fail(
            "cortex_review_binding_denied",
            "review does not match policy, installation, store or caller",
        ));
    }
    if !matches!(
        review.operation.as_str(),
        "approve" | "reject" | "retry" | "suppress" | "resume"
    ) || review.target_id.trim().is_empty()
        || review.target_id.len() > 1024
        || review.nonce.trim().is_empty()
        || review.nonce.len() > 160
        || review.expected_content_hash.len() != 71
        || !review.expected_content_hash.starts_with("sha256:")
        || !review.expected_content_hash[7..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || review.issued_at_ms == 0
        || review.issued_at_ms > now
        || now >= review.expires_at_ms
        || review.expires_at_ms.saturating_sub(review.issued_at_ms) > MAX_REVIEW_LIFETIME_MS
    {
        return Err(fail(
            "cortex_review_invalid",
            "invalid or expired reviewed effect",
        ));
    }
    let mut ids = BTreeSet::new();
    if trust.reviewers.len() > 256 || trust.reviewers.iter().any(|k| !ids.insert(&k.key_id)) {
        return Err(fail(
            "cortex_review_unavailable",
            "ambiguous or oversized reviewer registry",
        ));
    }
    let key = trust
        .reviewers
        .iter()
        .find(|k| {
            !k.revoked
                && k.key_id == review.key_id
                && k.repository_id == repository
                && k.scope_id == scope
                && k.allowed_operations
                    .iter()
                    .any(|op| op == &review.operation)
        })
        .ok_or_else(|| {
            fail(
                "cortex_review_denied",
                "key is not authorized for this effect and scope",
            )
        })?;
    let key = rightkit_fs::digest::unhex(&key.public_key_hex)
        .ok_or_else(|| fail("cortex_review_denied", "invalid public key"))?;
    let signature = rightkit_fs::digest::unhex(&review.signature_hex)
        .ok_or_else(|| fail("cortex_review_denied", "invalid signature"))?;
    if ed25519_verify(&key, &review.signing_bytes()?, &signature) {
        Ok(())
    } else {
        Err(fail(
            "cortex_review_denied",
            "signature verification failed",
        ))
    }
}

/// What a quarantined row was, so that a restore gives it back. Nullable: rows
/// quarantined before these columns existed keep no record of it.
pub(crate) fn add_quarantine_record_columns(db: &Connection) -> rusqlite::Result<()> {
    for column in ["artifact_family", "producer", "record_type"] {
        let missing = || {
            db.query_row(
                "SELECT COUNT(*) > 0 AND SUM(name = ?1) = 0
                   FROM pragma_table_info('memory_quarantine')",
                [column],
                |row| row.get::<_, Option<bool>>(0),
            )
            .map(|missing| missing == Some(true))
        };
        if missing()? {
            let added = db.execute_batch(&format!(
                "ALTER TABLE memory_quarantine ADD COLUMN {column} TEXT"
            ));
            // Another process may have added it since the check.
            if added.is_err() && missing()? {
                return added;
            }
        }
    }
    Ok(())
}

pub(crate) fn ensure_memory_schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS cortex_admission_receipts_v1(
           request_id TEXT PRIMARY KEY, payload_hash TEXT NOT NULL, disposition_json TEXT NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS cortex_recall_suppression_v1(
           memory_id TEXT PRIMARY KEY, scope_id TEXT NOT NULL, content_hash TEXT NOT NULL,
           suppressed INTEGER NOT NULL CHECK(suppressed IN (0,1)), decision_hash TEXT NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS cortex_reviewed_controls_v1(
           nonce_key TEXT PRIMARY KEY, effect_hash TEXT NOT NULL, receipt_json TEXT NOT NULL) STRICT;
         -- CTX-010: Cortex-side intake for lifecycle review signals originated by
         -- another Membrane subsystem (Ledger document supersession, Blueprint
         -- re-anchoring, ...). Append-only and ENQUEUE-ONLY: rows here are read by
         -- `MemoryStore::lifecycle_reviews_due` and never rewrite `memories`,
         -- `lifecycle_state`, `superseded_by`, authority or content. The primary
         -- key is the caller's idempotency key, so a redelivered signal is a no-op.
         CREATE TABLE IF NOT EXISTS cortex_lifecycle_review_signals_v1(
           idempotency_key TEXT PRIMARY KEY,
           origin_subsystem TEXT NOT NULL,
           memory_id TEXT,
           scope_id TEXT,
           reason TEXT NOT NULL,
           observed_at_ms INTEGER NOT NULL,
           recorded_at_ms INTEGER NOT NULL,
           CHECK(memory_id IS NOT NULL OR scope_id IS NOT NULL)) STRICT;
         CREATE INDEX IF NOT EXISTS cortex_lifecycle_review_signals_v1_memory
           ON cortex_lifecycle_review_signals_v1(memory_id);
         CREATE INDEX IF NOT EXISTS cortex_lifecycle_review_signals_v1_scope
           ON cortex_lifecycle_review_signals_v1(scope_id);",
    )?;
    add_quarantine_record_columns(db)?;
    migrate_agent_sources(db)?;
    db.execute_batch(AGENT_SOURCE_TABLE)?;
    db.execute_batch(AGENT_SOURCE_GUARDS)
}

pub(crate) fn migrate_agent_sources(db: &Connection) -> rusqlite::Result<()> {
    let legacy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_list('cortex_agent_memory_source_v1')
          WHERE [table]='memories' AND [from]='memory_id' AND [to]='id')",
        [],
        |row| row.get(0),
    )?;
    if !legacy {
        return Ok(());
    }
    db.execute_batch("SAVEPOINT migrate_agent_sources")?;
    let result = (|| {
        db.execute_batch(
            "ALTER TABLE cortex_agent_memory_source_v1 RENAME TO cortex_agent_memory_source_legacy",
        )?;
        db.execute_batch(AGENT_SOURCE_TABLE)?;
        db.execute_batch(
            "INSERT INTO cortex_agent_memory_source_v1
               SELECT * FROM cortex_agent_memory_source_legacy;
             DROP TABLE cortex_agent_memory_source_legacy;",
        )?;
        db.execute_batch(AGENT_SOURCE_GUARDS)?;
        db.execute_batch("RELEASE migrate_agent_sources")
    })();
    if result.is_err() {
        db.execute_batch("ROLLBACK TO migrate_agent_sources; RELEASE migrate_agent_sources")?;
    }
    result
}

pub(super) fn agent_memory_source_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<AgentMemorySourceRowV1> {
    Ok(AgentMemorySourceRowV1 {
        memory_id: row.get(0)?,
        request_id: row.get(1)?,
        repository_id: row.get(2)?,
        scope_id: row.get(3)?,
        caller_id: row.get(4)?,
        raw_body: row.get(5)?,
        raw_sha256: row.get(6)?,
        caller_input_json: row.get(7)?,
        recorded_at_ms: row.get(8)?,
    })
}

pub(crate) fn agent_memory_sources_for_on(
    db: &Connection,
    memory_id: &str,
) -> rusqlite::Result<Vec<AgentMemorySourceRowV1>> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master
            WHERE type='table' AND name='cortex_agent_memory_source_v1')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(Vec::new());
    }
    db.prepare(&format!(
        "{AGENT_SOURCE_SELECT} WHERE memory_id = ?1 ORDER BY request_id"
    ))?
    .query_map([memory_id], agent_memory_source_row)?
    .collect()
}

pub(crate) fn agent_memory_sources_on(
    db: &Connection,
) -> rusqlite::Result<Vec<AgentMemorySourceRowV1>> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master
            WHERE type='table' AND name='cortex_agent_memory_source_v1')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(Vec::new());
    }
    db.prepare(&format!(
        "{AGENT_SOURCE_SELECT} ORDER BY scope_id, request_id"
    ))?
    .query_map([], agent_memory_source_row)?
    .collect()
}

pub(crate) fn insert_agent_memory_source_on(
    tx: &rusqlite::Transaction<'_>,
    row: &AgentMemorySourceRowV1,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO cortex_agent_memory_source_v1
         (memory_id,request_id,repository_id,scope_id,caller_id,raw_body,raw_sha256,caller_input_json,recorded_at_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            row.memory_id, row.request_id, row.repository_id, row.scope_id,
            row.caller_id, row.raw_body, row.raw_sha256, row.caller_input_json,
            row.recorded_at_ms
        ],
    )?;
    Ok(())
}

pub(crate) fn insert_agent_memory_source_pending_on(
    tx: &rusqlite::Transaction<'_>,
    memory_id: &str,
    pending: crate::store::PendingAgentSourceRow<'_>,
) -> rusqlite::Result<()> {
    insert_agent_memory_source_on(
        tx,
        &AgentMemorySourceRowV1 {
            memory_id: memory_id.to_owned(),
            request_id: pending.request_id.to_owned(),
            repository_id: pending.repository_id.to_owned(),
            scope_id: pending.scope_id.to_owned(),
            caller_id: pending.caller_id.to_owned(),
            raw_body: pending.raw_body.to_vec(),
            raw_sha256: pending.raw_sha256.to_owned(),
            caller_input_json: pending.caller_input_json.to_owned(),
            recorded_at_ms: crate::time::now_millis() as i64,
        },
    )
}

pub(crate) fn erase_agent_memory_sources_on(
    tx: &rusqlite::Transaction<'_>,
    memory_id: &str,
) -> rusqlite::Result<usize> {
    ensure_memory_schema(tx)?;
    tx.execute(
        "INSERT OR REPLACE INTO cortex_erasure_permit_v1(memory_id, granted_at_ms) VALUES(?1,?2)",
        params![memory_id, crate::time::now_millis() as i64],
    )?;
    let removed = tx.execute(
        "DELETE FROM cortex_agent_memory_source_v1 WHERE memory_id = ?1",
        params![memory_id],
    )?;
    tx.execute(
        "DELETE FROM cortex_erasure_permit_v1 WHERE memory_id = ?1",
        params![memory_id],
    )?;
    Ok(removed)
}

pub(crate) fn erase_agent_memory_source_on(
    tx: &rusqlite::Transaction<'_>,
    memory_id: &str,
    request_id: &str,
) -> rusqlite::Result<usize> {
    ensure_memory_schema(tx)?;
    tx.execute(
        "INSERT OR REPLACE INTO cortex_erasure_permit_v1(memory_id, granted_at_ms) VALUES(?1,?2)",
        params![memory_id, crate::time::now_millis() as i64],
    )?;
    let removed = tx.execute(
        "DELETE FROM cortex_agent_memory_source_v1 WHERE memory_id = ?1 AND request_id = ?2",
        params![memory_id, request_id],
    )?;
    tx.execute(
        "DELETE FROM cortex_erasure_permit_v1 WHERE memory_id = ?1",
        params![memory_id],
    )?;
    Ok(removed)
}

pub(crate) fn erase_all_agent_memory_sources_on(
    tx: &rusqlite::Transaction<'_>,
) -> rusqlite::Result<usize> {
    ensure_memory_schema(tx)?;
    tx.execute(
        "INSERT OR IGNORE INTO cortex_erasure_permit_v1(memory_id, granted_at_ms)
           SELECT DISTINCT memory_id, ?1 FROM cortex_agent_memory_source_v1",
        params![crate::time::now_millis() as i64],
    )?;
    let removed = tx.execute("DELETE FROM cortex_agent_memory_source_v1", [])?;
    tx.execute("DELETE FROM cortex_erasure_permit_v1", [])?;
    Ok(removed)
}

pub(super) fn purge_hashes(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
) -> rusqlite::Result<Vec<String>> {
    let mut hashes = BTreeSet::new();
    let mut statement =
        tx.prepare("SELECT raw_sha256 FROM cortex_agent_memory_source_v1 WHERE memory_id = ?1")?;
    for row in statement.query_map(params![id], |row| row.get::<_, String>(0))? {
        hashes.insert(row?);
    }
    drop(statement);
    for table in ["memories", "memory_quarantine"] {
        let sql = format!("SELECT content_hash, content FROM {table} WHERE id = ?1");
        let found = tx
            .query_row(&sql, params![id], |row| {
                Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?))
            })
            .optional()?;
        if let Some((hash, content)) = found {
            if let Some(hash) = hash.filter(|hash| !hash.is_empty()) {
                hashes.insert(hash);
            }
            hashes.insert(rightkit_fs::digest::sha256_bytes(content.as_bytes()));
        }
    }
    Ok(hashes.into_iter().collect())
}

pub(super) fn purge_one(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    root: &str,
    purged_at: &str,
    lineage_ids: &mut Vec<String>,
) -> rusqlite::Result<()> {
    let hashes = purge_hashes(tx, id)?;
    let id_digest = rightkit_fs::digest::sha256_bytes(id.as_bytes());
    for (ordinal, hash) in hashes.iter().enumerate() {
        let lineage = rightkit_memory_store::scope::PurgeLineageV1::new(
            format!(
                "purge-{}-{}-{ordinal}",
                &id_digest[..16],
                crate::time::now_millis()
            ),
            id,
            Some(root.to_owned()),
            hash.clone(),
            purged_at,
        );
        rightkit_memory_store::memdb::record_purge_lineage_on(tx, &lineage)?;
        lineage_ids.push(lineage.purge_id);
    }
    crate::store::purge_identified_vector(tx, id)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    erase_agent_memory_sources_on(tx, id)?;
    tx.execute("DELETE FROM memories WHERE id = ?1", params![id])?;
    tx.execute("DELETE FROM memory_quarantine WHERE id = ?1", params![id])?;
    rightkit_memory_store::memdb::purge_relations_on(tx, id)?;
    tx.execute("DELETE FROM links WHERE src_id = ?1", params![id])?;
    let leaf = id.rsplit('/').next().unwrap_or(id);
    tx.execute(
        "DELETE FROM links WHERE (dst_slug = ?1 OR dst_slug = ?2)
          AND NOT EXISTS (SELECT 1 FROM memories m
                          WHERE m.id = links.dst_slug OR m.id LIKE '%/' || links.dst_slug)",
        params![id, leaf],
    )?;
    tx.execute(
        "DELETE FROM cortex_recall_suppression_v1 WHERE memory_id = ?1",
        params![id],
    )?;
    tx.execute(
        "DELETE FROM learning_update_target WHERE memory_id = ?1",
        params![id],
    )?;
    tx.execute(
        "INSERT INTO deletions (id, deleted_at) VALUES (?1, ?2)
         ON CONFLICT(id) DO UPDATE SET deleted_at = excluded.deleted_at",
        params![id, purged_at],
    )?;
    let fts_present: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'cortex_fts5')",
        [],
        |row| row.get(0),
    )?;
    if fts_present {
        tx.execute("DELETE FROM cortex_fts5 WHERE record_id = ?1", params![id])?;
    }
    Ok(())
}

pub fn purge_memory(store: &MemoryStore, id: &str) -> Result<PurgeReceiptV1> {
    if id.trim().is_empty() {
        return Err(fail("purge_invalid", "purge requires a memory id"));
    }
    let mut conn = store.db().lock();
    conn.execute_batch("PRAGMA secure_delete=ON;")
        .map_err(storage)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    ensure_memory_schema(&tx).map_err(storage)?;
    let (mut done, lineage_ids) = purge_tree_on(&tx, id)?;
    if lineage_ids.is_empty() {
        tx.rollback().map_err(storage)?;
        done.clear();
    } else {
        tx.commit().map_err(storage)?;
    }
    for purged in &done {
        crate::freshness::forget_committed_write(purged);
    }
    Ok(PurgeReceiptV1 {
        memory_id: id.to_owned(),
        purged_ids: done.into_iter().collect(),
        lineage_ids,
        surfaces: rightkit_memory_store::scope::PURGE_SURFACES
            .iter()
            .map(|surface| (*surface).to_owned())
            .collect(),
    })
}

pub(crate) fn scrub_purged_pages(conn: &Connection) -> rusqlite::Result<()> {
    let fts_present: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'cortex_fts5')",
        [],
        |row| row.get(0),
    )?;
    if fts_present {
        conn.execute_batch("INSERT INTO cortex_fts5(cortex_fts5) VALUES('optimize');")?;
    }
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
}

pub(super) fn purge_tree_on(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
) -> Result<(BTreeSet<String>, Vec<String>)> {
    let purged_at = crate::time::now_iso();
    let mut queue = vec![id.to_owned()];
    let mut done: BTreeSet<String> = BTreeSet::new();
    let mut lineage_ids = Vec::new();
    while let Some(next) = queue.pop() {
        if !done.insert(next.clone()) {
            continue;
        }
        if done.len() > PURGE_MAX_MEMORIES {
            return Err(fail(
                "purge_too_wide",
                "derived copies exceed the purge bound; nothing was removed",
            ));
        }
        for derived in
            rightkit_memory_store::memdb::derived_memory_ids(tx, &next).map_err(storage)?
        {
            if !done.contains(&derived) {
                queue.push(derived);
            }
        }
        purge_one(tx, &next, id, &purged_at, &mut lineage_ids).map_err(storage)?;
    }
    Ok((done, lineage_ids))
}

pub(crate) fn replay_purges_on(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let ids: Vec<String> = {
        let mut statement = tx
            .prepare(
                "SELECT id FROM memories UNION SELECT id FROM memory_quarantine
                 UNION SELECT memory_id FROM cortex_agent_memory_source_v1",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map([], |row| row.get(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<String>>>()
            .map_err(storage)?;
        rows
    };
    for id in ids {
        for hash in purge_hashes(tx, &id).map_err(storage)? {
            if rightkit_memory_store::memdb::purge_lineage_blocks(tx, &hash).map_err(storage)? {
                purge_tree_on(tx, &id)?;
                break;
            }
        }
    }
    Ok(())
}

pub(super) fn refuse_purged_body(store: &MemoryStore, body: &str) -> Result<()> {
    let hash = rightkit_fs::digest::sha256_bytes(body.as_bytes());
    let conn = store.db().lock();
    let blocked =
        rightkit_memory_store::memdb::purge_lineage_blocks(&conn, &hash).map_err(storage)?;
    if blocked {
        return Err(fail(
            "purged_body_refused",
            "this body was purged earlier and is not stored again",
        ));
    }
    Ok(())
}

pub fn agent_memory_push(
    store: &MemoryStore,
    repository: &str,
    scope: &str,
    request_id: &str,
    caller_id: &str,
    body: &str,
) -> Result<Value> {
    agent_memory_push_with_input(
        store,
        repository,
        scope,
        request_id,
        caller_id,
        body,
        &AgentPushInputV1::default(),
    )
}

pub fn agent_memory_push_with_input(
    store: &MemoryStore,
    repository: &str,
    scope: &str,
    request_id: &str,
    caller_id: &str,
    body: &str,
    input: &AgentPushInputV1,
) -> Result<Value> {
    if repository.trim().is_empty()
        || scope.trim().is_empty()
        || request_id.trim().is_empty()
        || caller_id.trim().is_empty()
        || body.is_empty()
    {
        return Err(fail(
            "memory_envelope_invalid",
            "repository, scope, requestId, callerId, and body are required",
        ));
    }
    if body.len() > rightkit_context_protocol::explicit::EXPLICIT_MAX_BYTES {
        return Err(fail(
            "memory_payload_too_large",
            "body exceeds 8388608 UTF-8 bytes",
        ));
    }
    refuse_purged_body(store, body)?;
    let policy = pii_policy(scope)?;
    let mut pii = PiiEvidence::default();
    let mut sanitized_body = body.to_owned();
    let mut sanitized_input = input.clone();
    let input_scan = serde_json::to_string(&json!({
        "keywords":input.keywords,"lifecycle":input.lifecycle,
        "callerInput":input.caller_input_json,
    }))
    .map_err(storage)?;
    if let Some(class) = dlp_hit(body).or_else(|| dlp_hit(&input_scan)) {
        return Err(fail(
            "dlp_denied",
            format!("push carries denied secret material ({class})"),
        ));
    }
    if policy != PiiPolicy::Off {
        pii.scan(&mut sanitized_body, policy);
        for keyword in &mut sanitized_input.keywords {
            pii.scan(keyword, policy);
        }
        if let Some(lifecycle) = &mut sanitized_input.lifecycle {
            let mut value = serde_json::to_value(&*lifecycle).map_err(storage)?;
            pii.scan_value(&mut value, policy);
            *lifecycle = serde_json::from_value(value).map_err(storage)?;
        }
        if let Some(raw) = &mut sanitized_input.caller_input_json {
            if raw.len() > MAX_PAYLOAD_BYTES {
                return Err(fail(
                    "memory_payload_too_large",
                    "caller input record exceeds limit",
                ));
            }
            if !raw.is_empty() {
                let mut value: Value = serde_json::from_str(raw).map_err(|_| {
                    fail(
                        "memory_envelope_invalid",
                        "caller input record must be JSON for PII filtering",
                    )
                })?;
                pii.scan_value(&mut value, policy);
                *raw = serde_json::to_string(&value).map_err(storage)?;
            }
        }
        pii.enforce(policy)?;
    }
    let body = sanitized_body.as_str();
    let input = &sanitized_input;
    let pii_receipt = pii.receipt(policy);
    if input.keywords.len() > 64
        || input
            .keywords
            .iter()
            .any(|keyword| keyword.trim().is_empty() || keyword.len() > 256)
    {
        return Err(fail(
            "memory_envelope_invalid",
            "keywords must be at most 64 non-empty entries of at most 256 bytes",
        ));
    }
    let mut keywords: Vec<String> = Vec::new();
    for keyword in &input.keywords {
        let normalized = keyword.trim().to_lowercase();
        if !keywords.iter().any(|existing| existing == &normalized) {
            keywords.push(normalized);
        }
    }
    let mut lifecycle = input.lifecycle.clone().unwrap_or_default();
    let mut stripped: Vec<&str> = Vec::new();
    if lifecycle.authority.take().is_some() {
        stripped.push("authority");
    }
    if lifecycle.influence_class.take().is_some() {
        stripped.push("influenceClass");
    }
    if lifecycle.supersedes.take().is_some() {
        stripped.push("supersedes");
    }
    lifecycle
        .validate()
        .map_err(|message| fail("memory_envelope_invalid", message))?;
    let caller_input_json = input
        .caller_input_json
        .clone()
        .filter(|raw| !raw.is_empty())
        .unwrap_or_else(|| {
            serde_json::to_string(&json!({
                "keywords": input.keywords,
                "lifecycle": input.lifecycle,
            }))
            .unwrap_or_else(|_| "{}".into())
        });
    if caller_input_json.len() > MAX_PAYLOAD_BYTES {
        return Err(fail(
            "memory_payload_too_large",
            "caller input record exceeds limit",
        ));
    }
    let body_bytes = body.as_bytes();
    let body_hash = digest_bytes(body_bytes);
    let request_key = digest_str(&format!("agent-memory-push\0{scope}\0{request_id}"));
    let name_key = input
        .name
        .as_deref()
        .filter(|name| !name.is_empty())
        .map(|name| digest_str(&format!("agent-memory-push-name\0{scope}\0{name}")));
    let memory_name = format!(
        "agent_push_{}",
        &name_key.as_deref().unwrap_or(&request_key)[7..39]
    );
    {
        let db = store.db().lock();
        ensure_memory_schema(&db).map_err(storage)?;
        let existing: Option<(String, String, Vec<u8>, String, String)> = db
            .query_row(
                "SELECT memory_id,raw_sha256,raw_body,repository_id,caller_id
               FROM cortex_agent_memory_source_v1 WHERE scope_id=?1 AND request_id=?2",
                rusqlite::params![scope, request_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()
            .map_err(storage)?;
        if let Some((bound_id, hash, raw, stored_repository, stored_caller)) = existing {
            if hash != body_hash
                || raw != body_bytes
                || stored_repository != repository
                || stored_caller != caller_id
            {
                return Err(fail(
                    "memory_push_idempotency_conflict",
                    "requestId is already bound to different immutable source bytes or provenance",
                ));
            }
            let stored_content: Option<String> = db
                .query_row(
                    "SELECT content FROM memories WHERE id=?1",
                    [&bound_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            let stored_hash = stored_content.as_deref().map(digest_str);
            return Ok(
                json!({"schemaVersion":1,"memoryId":bound_id,"contentHash":hash,
                "storedContentHash":stored_hash,"rawBodyBytes":raw.len(),"authority":"A2",
                "status":"replayed","recordPresent":stored_content.is_some(),
                "dedup":{"merged":stored_hash.as_deref() != Some(hash.as_str())},
                "provenance":{"repositoryId":repository,"scopeId":scope,"callerId":caller_id,
                    "requestId":request_id,"source":"cortex_agent_memory_source_v1",
                    "callerFieldsStripped":stripped},
                "pregate":{"pii":pii_receipt},
                "lifecycle":{"managedBy":"cortex","callerAuthority":"untrusted"}}),
            );
        }
    }
    let context = MemoryEventContext::new("agent")
        .with_session(scope)
        .with_trace(request_id);
    let pending = crate::store::PendingAgentSourceRow {
        request_id,
        repository_id: repository,
        scope_id: scope,
        caller_id,
        raw_body: body_bytes,
        raw_sha256: body_hash.as_str(),
        caller_input_json: caller_input_json.as_str(),
    };
    let admitted = store.try_put_attributed_lifecycle_keywords_observed(
        crate::store::PutRecord {
            name: &memory_name,
            content: body,
            scope,
            tier: MemoryTier::Semantic,
        },
        crate::store::RecordOrigin {
            artifact_family: "memory",
            producer: input.producer.as_deref().unwrap_or("agent"),
            record_type: "agent_memory_push",
        },
        &context,
        &lifecycle,
        &keywords,
        Some(pending),
    );
    let (memory_id, replayed) = match admitted {
        Ok(id) => (id, false),
        Err(error)
            if error.contains("UNIQUE") && error.contains("cortex_agent_memory_source_v1") =>
        {
            let db = store.db().lock();
            ensure_memory_schema(&db).map_err(storage)?;
            let winner: Option<(String, String, Vec<u8>, String, String)> = db
                .query_row(
                    "SELECT memory_id,raw_sha256,raw_body,repository_id,caller_id
                   FROM cortex_agent_memory_source_v1 WHERE scope_id=?1 AND request_id=?2",
                    rusqlite::params![scope, request_id],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
                .optional()
                .map_err(storage)?;
            let Some((bound_id, hash, raw, stored_repository, stored_caller)) = winner else {
                return Err(storage("agent memory push raced with an identical request"));
            };
            if hash != body_hash
                || raw != body_bytes
                || stored_repository != repository
                || stored_caller != caller_id
            {
                return Err(fail(
                    "memory_push_idempotency_conflict",
                    "requestId is already bound to different immutable source bytes or provenance",
                ));
            }
            (bound_id, true)
        }
        Err(error) => return Err(storage(error)),
    };
    let stored_content: Option<String> = store
        .db()
        .lock()
        .query_row(
            "SELECT content FROM memories WHERE id=?1",
            [&memory_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let Some(stored_content) = stored_content else {
        return Err(storage("admitted memory row is missing after push"));
    };
    let stored_hash = digest_str(&stored_content);
    let overlay_revision = crate::freshness::record_committed_write(
        &memory_id,
        &stored_content,
        &input.keywords,
        input.row_scope.clone().unwrap_or_default(),
    );
    let merged = stored_hash != body_hash;
    let own_id = format!("{}/{memory_name}", crate::scope::normalize_scope(scope));
    let joined = !replayed && memory_id != own_id;
    let status = if replayed {
        "replayed"
    } else if merged {
        "deduplicated"
    } else if joined {
        "already-stored"
    } else {
        "stored"
    };
    Ok(
        json!({"schemaVersion":1,"memoryId":memory_id,"contentHash":body_hash,
        "storedContentHash":stored_hash,"rawBodyBytes":body_bytes.len(),"authority":"A2",
        "status":status,"recordPresent":true,"overlayRevision":overlay_revision,
        "dedup":{"merged":merged,"joinedTo":joined.then_some(&memory_id)},
        "provenance":{"repositoryId":repository,"scopeId":scope,"callerId":caller_id,
            "requestId":request_id,"source":"cortex_agent_memory_source_v1",
            "callerFieldsStripped":stripped},
        "pregate":{"pii":pii_receipt},
        "lifecycle":{"managedBy":"cortex","callerAuthority":"untrusted"}}),
    )
}

pub(super) fn ensure_proposal_schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS membrane_knowledge_proposal(
           proposal_id TEXT PRIMARY KEY,repository_id TEXT NOT NULL,scope_id TEXT NOT NULL,
           emission_json TEXT NOT NULL,emission_sha256 TEXT NOT NULL,
           state TEXT NOT NULL CHECK(state IN ('pending','approved','rejected')),
           created_at TEXT NOT NULL,decided_at TEXT,reviewer TEXT) STRICT;
         CREATE TABLE IF NOT EXISTS cortex_proposal_admission_v1(
           proposal_id TEXT PRIMARY KEY, effect_json TEXT NOT NULL, effect_hash TEXT NOT NULL,
           state TEXT NOT NULL CHECK(state IN ('pending','completed','blocked')),
           attempts INTEGER NOT NULL DEFAULT 0, next_attempt_ms INTEGER NOT NULL DEFAULT 0,
           last_error TEXT, receipt_json TEXT) STRICT;
         CREATE TABLE IF NOT EXISTS cortex_proposal_reviews_v1(
           nonce_key TEXT PRIMARY KEY, effect_hash TEXT NOT NULL, proposal_id TEXT NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS cortex_proposal_pii_receipts_v1(
           proposal_id TEXT PRIMARY KEY, receipt_json TEXT NOT NULL) STRICT;",
    )
}

pub(super) fn bound(value: &Value) -> Result<String> {
    let text = serde_json::to_string(value).map_err(storage)?;
    if text.len() > MAX_PAYLOAD_BYTES {
        return Err(fail(
            "proposal_payload_too_large",
            "payload exceeds 65536 bytes",
        ));
    }
    Ok(text)
}

pub(super) fn dlp_hit(text: &str) -> Option<&'static str> {
    crate::pull::secret_check::detect(text)
}

pub(super) fn pii_policy(scope: &str) -> Result<PiiPolicy> {
    let read = |name| match crate::paths::host_env(name) {
        Ok(value) if value.len() <= MAX_PAYLOAD_BYTES => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        _ => Err(fail(
            "dlp_policy_invalid",
            "invalid Cortex PII configuration",
        )),
    };
    let default = read("CORTEX_PII_POLICY")?
        .map(|value| serde_json::from_value::<PiiPolicy>(json!(value)))
        .transpose()
        .map_err(|_| {
            fail(
                "dlp_policy_invalid",
                "PII policy must be off, redact or deny",
            )
        })?
        .unwrap_or_default();
    let scopes = read("CORTEX_PII_SCOPES")?
        .map(|value| serde_json::from_str::<BTreeMap<String, PiiPolicy>>(&value))
        .transpose()
        .map_err(|_| {
            fail(
                "dlp_policy_invalid",
                "PII scope policies must be a JSON policy map",
            )
        })?
        .unwrap_or_default();
    Ok(scopes.get(scope).copied().unwrap_or(default))
}

pub(super) fn token_boundary(bytes: &[u8], start: usize, end: usize) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 128;
    (start == 0 || !word(bytes[start - 1])) && (end == bytes.len() || !word(bytes[end]))
}

pub(super) fn email_matches(text: &str) -> Vec<PiiMatch> {
    let bytes = text.as_bytes();
    let local = |b: u8| b.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&b);
    let mut matches = Vec::new();
    for (at, _) in text.match_indices('@') {
        let mut start = at;
        while start > 0 && local(bytes[start - 1]) {
            start -= 1;
        }
        let mut end = at + 1;
        while end < bytes.len()
            && (bytes[end].is_ascii_alphanumeric() || b".-".contains(&bytes[end]))
        {
            end += 1;
        }
        while end > at + 1 && bytes[end - 1] == b'.' {
            end -= 1;
        }
        let user = &text[start..at];
        let domain = &text[at + 1..end];
        let labels: Vec<_> = domain.split('.').collect();
        if !user.is_empty()
            && user.len() <= 64
            && !user.starts_with('.')
            && !user.ends_with('.')
            && !user.contains("..")
            && domain.len() <= 253
            && labels.len() >= 2
            && labels.iter().all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
            })
            && labels.last().is_some_and(|label| {
                label.len() >= 2 && label.bytes().all(|b| b.is_ascii_alphabetic())
            })
            && token_boundary(bytes, start, end)
        {
            matches.push(PiiMatch {
                start,
                end,
                class: "email",
            });
        }
    }
    matches
}

pub(super) fn luhn_valid(digits: &[u8]) -> bool {
    if !(13..=19).contains(&digits.len()) || digits.iter().all(|d| *d == digits[0]) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| {
            let value = (*d - b'0') as u32 * if i % 2 == 1 { 2 } else { 1 };
            if value > 9 {
                value - 9
            } else {
                value
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

pub(super) fn iban_valid(compact: &str) -> bool {
    let bytes = compact.as_bytes();
    if !(15..=34).contains(&bytes.len())
        || !bytes[..2].iter().all(u8::is_ascii_uppercase)
        || !bytes[2..4].iter().all(u8::is_ascii_digit)
        || !bytes[4..].iter().all(u8::is_ascii_alphanumeric)
    {
        return false;
    }
    let expected_length = match &compact[..2] {
        "GB" | "IE" | "DE" => 22,
        "FR" | "IT" | "GR" => 27,
        "ES" | "CZ" | "SE" | "SK" => 24,
        "NL" | "DK" | "FI" => 18,
        "BE" => 16,
        "NO" => 15,
        "AT" | "LT" | "LU" | "EE" => 20,
        "CH" | "LI" | "LV" | "HR" => 21,
        _ => bytes.len(),
    };
    if bytes.len() != expected_length {
        return false;
    }
    let mut remainder = 0u32;
    for &b in bytes[4..].iter().chain(&bytes[..4]) {
        if b.is_ascii_digit() {
            remainder = (remainder * 10 + (b - b'0') as u32) % 97;
        } else if b.is_ascii_uppercase() {
            remainder = (remainder * 100 + (b - b'A' + 10) as u32) % 97;
        } else {
            return false;
        }
    }
    remainder == 1
}

pub(super) fn government_id_matches(text: &str) -> Vec<PiiMatch> {
    let bytes = text.as_bytes();
    let mut matches = Vec::new();
    for start in 0..bytes.len() {
        if let Some(ssn) = bytes.get(start..start + 11) {
            if ssn[3] == b'-'
                && ssn[6] == b'-'
                && ssn
                    .iter()
                    .enumerate()
                    .all(|(i, b)| i == 3 || i == 6 || b.is_ascii_digit())
                && &ssn[..3] != b"000"
                && &ssn[..3] != b"666"
                && ssn[0] != b'9'
                && &ssn[4..6] != b"00"
                && &ssn[7..] != b"0000"
                && token_boundary(bytes, start, start + 11)
            {
                matches.push(PiiMatch {
                    start,
                    end: start + 11,
                    class: "government_id",
                });
            }
        }
        if let Some(prefix) = bytes.get(start..start + 2) {
            let prefix = [
                prefix[0].to_ascii_uppercase(),
                prefix[1].to_ascii_uppercase(),
            ];
            if prefix.iter().all(u8::is_ascii_uppercase)
                && !b"DFIQUV".contains(&prefix[0])
                && !b"DFIOQUV".contains(&prefix[1])
                && ![b"BG", b"GB", b"KN", b"NK", b"NT", b"TN", b"ZZ"].contains(&&prefix)
            {
                let mut end = start + 2;
                let mut digits = 0;
                while end < bytes.len() && digits < 6 {
                    if bytes[end] == b' ' && digits % 2 == 0 {
                        end += 1;
                    } else if bytes[end].is_ascii_digit() {
                        digits += 1;
                        end += 1;
                    } else {
                        break;
                    }
                }
                if bytes.get(end) == Some(&b' ') {
                    end += 1;
                }
                if digits == 6
                    && bytes
                        .get(end)
                        .is_some_and(|b| b"ABCD".contains(&b.to_ascii_uppercase()))
                    && token_boundary(bytes, start, end + 1)
                {
                    matches.push(PiiMatch {
                        start,
                        end: end + 1,
                        class: "government_id",
                    });
                }
            }
        }
        if bytes.get(start..start + 4).is_some_and(|head| {
            head[..2].iter().all(u8::is_ascii_alphabetic)
                && head[2..].iter().all(u8::is_ascii_digit)
        }) && (start == 0 || !bytes[start - 1].is_ascii_alphanumeric())
        {
            let mut compact = String::new();
            let mut end = start;
            while end < bytes.len() && compact.len() < 34 {
                let b = bytes[end];
                if b.is_ascii_alphanumeric() {
                    compact.push(char::from(b.to_ascii_uppercase()));
                    end += 1;
                    if compact.len() >= 15
                        && token_boundary(bytes, start, end)
                        && iban_valid(&compact)
                    {
                        matches.push(PiiMatch {
                            start,
                            end,
                            class: "government_id",
                        });
                        break;
                    }
                } else if b == b' ' && compact.len().is_multiple_of(4) {
                    end += 1;
                } else {
                    break;
                }
            }
        }
    }
    matches
}

pub(super) fn numeric_pii_matches(text: &str) -> Vec<PiiMatch> {
    let bytes = text.as_bytes();
    let mut matches = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        if !(bytes[start].is_ascii_digit() || bytes[start] == b'+' || bytes[start] == b'(') {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        let mut digit_run = usize::from(bytes[start].is_ascii_digit());
        while end < bytes.len() && (bytes[end].is_ascii_digit() || b" -().".contains(&bytes[end])) {
            if bytes[end] == b' ' && digit_run >= 10 {
                let next = bytes[end..].iter().take_while(|b| **b == b' ').count() + end;
                let next_run = bytes[next..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                if next_run >= 10 {
                    break;
                }
            }
            digit_run = if bytes[end].is_ascii_digit() {
                digit_run + 1
            } else {
                0
            };
            end += 1;
        }
        while end > start && b" -.".contains(&bytes[end - 1]) {
            end -= 1;
        }
        let candidate = &bytes[start..end];
        let digits: Vec<_> = candidate
            .iter()
            .copied()
            .filter(u8::is_ascii_digit)
            .collect();
        let groups: Vec<_> = candidate
            .split(|b| !b.is_ascii_digit())
            .filter(|g| !g.is_empty())
            .map(|g| g.len())
            .collect();
        let label = text[..start]
            .split_whitespace()
            .next_back()
            .unwrap_or("")
            .trim_end_matches([':', '='])
            .to_ascii_lowercase();
        let non_phone_label = matches!(
            label.as_str(),
            "version" | "ver" | "date" | "hash" | "sha256" | "sha1" | "md5"
        );
        let boundary = token_boundary(bytes, start, end)
            && (start == 0 || !b"./-".contains(&bytes[start - 1]))
            && (end == bytes.len() || !b"/_".contains(&bytes[end]));
        let card = boundary
            && candidate
                .iter()
                .all(|b| b.is_ascii_digit() || b" -".contains(b))
            && luhn_valid(&digits);
        let phone_shape = groups.len() == 1
            || matches!(
                groups.as_slice(),
                [3, 3, 4]
                    | [3, 7]
                    | [1, 3, 3, 4]
                    | [1, 3, 7]
                    | [5, 5]
                    | [5, 6]
                    | [4, 3, 3]
                    | [4, 3, 4]
                    | [2, 4, 4]
                    | [3, 4, 4]
            )
            || (candidate[0] == b'+'
                && groups.len() <= 5
                && groups.iter().skip(1).all(|n| (2..=6).contains(n)));
        let phone = boundary
            && !non_phone_label
            && (10..=15).contains(&digits.len())
            && phone_shape
            && digits.iter().any(|d| *d != b'0')
            && (candidate[0] != b'+' || digits[0] != b'0')
            && (digits.len() < 13 || candidate[0] == b'+' || candidate.contains(&b'('))
            && candidate.iter().filter(|b| **b == b'(').count()
                == candidate.iter().filter(|b| **b == b')').count();
        if card || phone {
            matches.push(PiiMatch {
                start,
                end,
                class: if card { "payment_card" } else { "phone" },
            });
        }
        start = end.max(start + 1);
    }
    matches
}

pub(super) fn pii_matches(text: &str) -> Vec<PiiMatch> {
    let mut matches = email_matches(text);
    matches.extend(government_id_matches(text));
    matches.extend(numeric_pii_matches(text));
    matches.sort_by_key(|m| {
        (
            m.start,
            match m.class {
                "email" => 0,
                "government_id" => 1,
                "payment_card" => 2,
                _ => 3,
            },
        )
    });
    let mut selected: Vec<PiiMatch> = Vec::new();
    for found in matches {
        if selected
            .last()
            .is_none_or(|previous| previous.end <= found.start)
        {
            selected.push(found);
        }
    }
    selected
}

pub(super) fn redact_pii(text: &str, matches: &[PiiMatch]) -> String {
    let mut redacted = String::new();
    let mut cursor = 0;
    for found in matches {
        redacted.push_str(&text[cursor..found.start]);
        redacted.push_str(&format!("[REDACTED:{}]", found.class));
        cursor = found.end;
    }
    redacted.push_str(&text[cursor..]);
    redacted
}

pub fn propose(
    store: &MemoryStore,
    repository: &str,
    scope: &str,
    emission: &Value,
) -> Result<Value> {
    let mut emission = emission.as_object().cloned().ok_or_else(|| {
        fail(
            "proposal_emission_text_required",
            "emission must be an object",
        )
    })?;
    if emission.get("kind").and_then(Value::as_str) == Some(MULTIWRITER_KIND) {
        validate_multiwriter_emission(repository, scope, &Value::Object(emission.clone()))
            .map_err(|code| fail("multiwriter_emission_invalid", code))?;
    }
    let text = emission
        .get("text")
        .or_else(|| emission.get("content"))
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            fail(
                "proposal_emission_text_required",
                "emission text is required",
            )
        })?;
    if text.len() > MAX_PAYLOAD_BYTES {
        return Err(fail("proposal_payload_too_large", "emission exceeds limit"));
    }
    if emission
        .get("scopeId")
        .is_some_and(|v| v.as_str() != Some(scope))
    {
        return Err(fail(
            "proposal_scope_denied",
            "emission scope does not match caller",
        ));
    }
    emission.insert("scopeId".into(), json!(scope));
    let producer = emission
        .get("producer")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !PREGATE_PRODUCERS.contains(&producer) {
        return Err(fail(
            "producer_denied",
            "emission producer is missing or not an admitted producer",
        ));
    }
    let full_emission_scan = serde_json::to_string(&emission).map_err(storage)?;
    if let Some(class) = dlp_hit(&text).or_else(|| dlp_hit(&full_emission_scan)) {
        return Err(fail(
            "dlp_denied",
            format!("emission carries denied secret material ({class})"),
        ));
    }
    let policy = pii_policy(scope)?;
    let mut pii = PiiEvidence::default();
    if policy != PiiPolicy::Off {
        let mut candidate = Value::Object(emission);
        pii.scan_value(&mut candidate, policy);
        pii.enforce(policy)?;
        emission = candidate.as_object().cloned().ok_or_else(|| {
            fail(
                "pii_scan_invalid",
                "the PII scan did not preserve the emission object",
            )
        })?;
        emission.insert("scopeId".into(), json!(scope));
        if policy == PiiPolicy::Redact
            && !pii.0.is_empty()
            && emission.get("kind").and_then(Value::as_str) == Some(MULTIWRITER_KIND)
        {
            let requests: Vec<WriterRequestV1> =
                serde_json::from_value(emission["records"].clone()).map_err(|_| {
                    fail(
                        "multiwriter_emission_invalid",
                        "invalid filtered writer records",
                    )
                })?;
            emission = multiwriter_proposal_emission(repository, scope, &requests)
                .map_err(|code| fail("multiwriter_emission_invalid", code))?
                .as_object()
                .cloned()
                .ok_or_else(|| {
                    fail(
                        "multiwriter_emission_invalid",
                        "multiwriter emission is not an object",
                    )
                })?;
        }
    }
    let epistemic = emission
        .get("epistemicClass")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !PREGATE_EPISTEMIC_CLASSES.contains(&epistemic) {
        return Err(fail(
            "epistemic_denied",
            "emission epistemicClass is missing or not admitted",
        ));
    }
    let claimed = emission
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    emission.remove("id");
    let emission_json = bound(&Value::Object(emission))?;
    let hash = digest_str(&emission_json);
    let id = digest_str(&serde_json::to_string(&(repository, scope, &hash)).map_err(storage)?);
    if claimed.as_deref().is_some_and(|value| value != id) {
        return Err(fail(
            "identity_conflict",
            "emission id claim does not match derived stable identity",
        ));
    }
    {
        let mut db = store.db().lock_events();
        ensure_proposal_schema(&db).map_err(storage)?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        tx.execute(
            "INSERT OR IGNORE INTO membrane_knowledge_proposal
            (proposal_id,repository_id,scope_id,emission_json,emission_sha256,state,created_at)
            VALUES(?1,?2,?3,?4,?5,'pending',?6)",
            params![
                id,
                repository,
                scope,
                emission_json,
                hash,
                crate::time::now_iso()
            ],
        )
        .map_err(storage)?;
        tx.execute(
            "INSERT OR IGNORE INTO cortex_proposal_pii_receipts_v1(proposal_id,receipt_json) VALUES(?1,?2)",
            params![id, serde_json::to_string(&pii.receipt(policy)).map_err(storage)?],
        ).map_err(storage)?;
        tx.commit().map_err(storage)?;
    }
    proposal_status(store, repository, scope, &id)
}

pub fn propose_multiwriter(
    store: &MemoryStore,
    repository: &str,
    scope: &str,
    requests: &[WriterRequestV1],
) -> Result<Value> {
    let emission = multiwriter_proposal_emission(repository, scope, requests)
        .map_err(|code| fail("multiwriter_request_invalid", code))?;
    let mut receipt = propose(store, repository, scope, &emission)?;
    receipt["multiwriter"] = json!({
        "schemaVersion": 1,
        "kind": MULTIWRITER_KIND,
        "requestCount": requests.len(),
        "convergence": emission["convergence"].clone(),
        "proposalOnly": true,
    });
    if pii_policy(scope)? == PiiPolicy::Redact {
        PiiEvidence::default().scan_value(&mut receipt, PiiPolicy::Redact);
    }
    Ok(receipt)
}

/// Temporal MCP record is proposal-only. Caller authority & veracity are
/// discarded before validation or persistence; predicate cardinality is an
/// explicit deterministic policy input carried into signed review.
pub fn propose_temporal(
    store: &MemoryStore,
    repository: &str,
    scope: &str,
    fact: &TemporalFact,
    single_valued_predicates: &[String],
) -> Result<Value> {
    if single_valued_predicates.len() > 64
        || single_valued_predicates
            .iter()
            .any(|value| value.trim().is_empty() || value.len() > 512)
    {
        return Err(fail(
            "temporal_fact_envelope_invalid",
            "singleValuedPredicates must be a bounded list of predicate names",
        ));
    }
    let unique = single_valued_predicates.iter().collect::<BTreeSet<_>>();
    if unique.len() != single_valued_predicates.len() {
        return Err(fail(
            "temporal_fact_envelope_invalid",
            "singleValuedPredicates must be unique",
        ));
    }
    let mut normalized = fact.clone();
    normalized.scope_id = scope.to_owned();
    normalized.authority = "A0".into();
    normalized.veracity = "unverified".into();
    normalized.supersedes = None;
    validate_fact_proposal(&normalized)
        .map_err(|message| fail("temporal_fact_invalid", message))?;
    let single_valued = unique.iter().any(|value| value.as_str() == fact.predicate);
    let text = serde_json::to_string(&json!({
        "subject": normalized.subject,
        "predicate": normalized.predicate,
        "object": normalized.object,
        "validFrom": normalized.valid_from,
        "validUntil": normalized.valid_until,
        "expiresAt": normalized.expires_at
    }))
    .map_err(storage)?;
    let mut receipt = propose(
        store,
        repository,
        scope,
        &json!({
            "kind":"temporal",
            "text":text,
            "producer":"agent",
            "epistemicClass":"observed",
            "temporalFact":normalized,
            "callerFieldsStripped":["authority","veracity","supersedes"],
            "cardinalityPolicy":{
                "policyVersion":"cortex.temporal-cardinality.v1",
                "predicate":fact.predicate,
                "cardinality":if single_valued {"single"} else {"multi"},
                "source":"explicit_single_valued_predicates"
            }
        }),
    )?;
    receipt["provenance"]["callerFieldsStripped"] = json!(["authority", "veracity", "supersedes"]);
    receipt["provenance"]["cardinalityPolicy"] = json!({
        "policyVersion":"cortex.temporal-cardinality.v1",
        "predicate":fact.predicate,
        "cardinality":if single_valued {"single"} else {"multi"},
        "source":"explicit_single_valued_predicates"
    });
    if pii_policy(scope)? == PiiPolicy::Redact {
        PiiEvidence::default().scan_value(&mut receipt, PiiPolicy::Redact);
    }
    Ok(receipt)
}

pub fn proposal_status(
    store: &MemoryStore,
    repository: &str,
    scope: &str,
    id: &str,
) -> Result<Value> {
    let db = store.db().lock_events();
    ensure_proposal_schema(&db).map_err(storage)?;
    let row = db
        .query_row(
            "SELECT emission_sha256,state,created_at,emission_json FROM membrane_knowledge_proposal
        WHERE proposal_id=?1 AND repository_id=?2 AND scope_id=?3",
            params![id, repository, scope],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(storage)?
        .ok_or_else(|| {
            fail(
                "proposal_review_unknown",
                "proposal unavailable in caller scope",
            )
        })?;
    let stored: Value = serde_json::from_str(&row.3).map_err(storage)?;
    let pii_receipt: Option<String> = db
        .query_row(
            "SELECT receipt_json FROM cortex_proposal_pii_receipts_v1 WHERE proposal_id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let pii_receipt = pii_receipt
        .as_deref()
        .map(serde_json::from_str::<Value>)
        .transpose()
        .map_err(storage)?
        .unwrap_or_else(|| PiiEvidence::default().receipt(PiiPolicy::Off));
    let pregate = json!({
        "producer": stored.get("producer"),
        "epistemicClass": stored.get("epistemicClass"),
        "dlp": "pass",
        "pii": pii_receipt,
        "stableIdentity": "derived",
    });
    let admission: Option<(String, Option<String>, Option<String>, String)> = db.query_row(
        "SELECT state,last_error,receipt_json,effect_hash FROM cortex_proposal_admission_v1 WHERE proposal_id=?1", [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional().map_err(storage)?;
    let admission_state = admission
        .as_ref()
        .map(|r| r.0.as_str())
        .unwrap_or("not_requested");
    let receipt = admission
        .as_ref()
        .and_then(|r| r.2.as_deref())
        .map(serde_json::from_str::<Value>)
        .transpose()
        .map_err(storage)?;
    Ok(
        json!({"status":if row.1 == "pending" { "needs_review" } else { "reviewed" },
        "durable":true,"proposalId":id,"durableId":id,"reviewState":row.1,
        "emissionHash":row.0,"admissionState":admission_state,"admission":receipt,
        "lastError":admission.as_ref().and_then(|r| r.1.clone()),
        "admissionRevision":admission.as_ref().map(|r|r.3.clone()).unwrap_or_default(),
        "pregate":pregate,
        "lifecycleReceipt":{"schema":"membrane.lifecycle-receipt.v1","operation":"knowledge_propose",
        "status":row.1,"durableId":id,"eventId":digest_str(&format!("proposal:{id}")),
        "readbackDigest":row.0,"recordedAt":row.2},
        "provenance":{"repositoryId":repository,"scopeId":scope,"authority":"proposal_only"}}),
    )
}

pub fn review(store: &MemoryStore, repository: &str, scope: &str, value: &Value) -> Result<Value> {
    bound(value)?;
    let effect: ReviewedEffectV1 = serde_json::from_value(value.clone())
        .map_err(|_| fail("cortex_review_invalid", "invalid reviewed-effect envelope"))?;
    verify_review(store, &effect, repository, scope)?;
    if matches!(effect.operation.as_str(), "suppress" | "resume") {
        return apply_suppression(store, &effect);
    }
    queue_review(store, &effect)?;
    if matches!(effect.operation.as_str(), "approve" | "retry") {
        recover_one(store, &effect.target_id).unwrap_or_default();
    }
    proposal_status(store, repository, scope, &effect.target_id)
}

pub(super) fn queue_review(store: &MemoryStore, effect: &ReviewedEffectV1) -> Result<()> {
    let effect_json = serde_json::to_string(effect).map_err(storage)?;
    let effect_hash = digest_str(&effect_json);
    let nonce_key = digest_str(
        &serde_json::to_string(&(
            &effect.key_id,
            &effect.repository_id,
            &effect.scope_id,
            &effect.nonce,
        ))
        .map_err(storage)?,
    );
    let mut db = store.db().lock_events();
    ensure_proposal_schema(&db).map_err(storage)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    let previous: Option<String> = tx
        .query_row(
            "SELECT effect_hash FROM cortex_proposal_reviews_v1 WHERE nonce_key=?1",
            [&nonce_key],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    if let Some(previous) = previous {
        if previous != effect_hash {
            return Err(fail(
                "cortex_review_replay_conflict",
                "nonce already binds another effect",
            ));
        }
        return Ok(());
    }
    let row: Option<(String, String, String)> = tx
        .query_row(
            "SELECT emission_sha256,emission_json,state FROM membrane_knowledge_proposal
         WHERE proposal_id=?1 AND repository_id=?2 AND scope_id=?3",
            params![effect.target_id, effect.repository_id, effect.scope_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((hash, payload, state)) = row else {
        return Err(fail(
            "proposal_review_unknown",
            "proposal unavailable in caller scope",
        ));
    };
    if hash != effect.expected_content_hash || digest_str(&payload) != hash {
        return Err(fail(
            "cortex_review_version_conflict",
            "proposal content changed",
        ));
    }
    let retry = effect.operation == "retry";
    if retry {
        let job: Option<(String, String)> = tx
            .query_row(
                "SELECT state,effect_hash FROM cortex_proposal_admission_v1 WHERE proposal_id=?1",
                [&effect.target_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(storage)?;
        let eligible =
            state == "approved" && job.as_ref().is_some_and(|(state, _)| state == "blocked");
        let revision = job.as_ref().map(|(_, hash)| hash.as_str());
        if !eligible || effect.expected_control_revision.as_deref() != revision {
            return Err(fail(
                "cortex_control_version_conflict",
                "retry must name the current blocked approval",
            ));
        }
    } else if state != "pending" {
        return Err(fail(
            "proposal_already_decided",
            "proposal has already been decided",
        ));
    }
    tx.execute(
        "INSERT INTO cortex_proposal_reviews_v1 VALUES(?1,?2,?3)",
        params![nonce_key, effect_hash, effect.target_id],
    )
    .map_err(storage)?;
    tx.execute(
        "UPDATE membrane_knowledge_proposal SET state=?2,decided_at=?3,reviewer=?4
        WHERE proposal_id=?1 AND state='pending'",
        params![
            effect.target_id,
            if effect.operation == "approve" {
                "approved"
            } else {
                "rejected"
            },
            crate::time::now_iso(),
            effect.key_id
        ],
    )
    .map_err(storage)?;
    if effect.operation == "approve" || retry {
        tx.execute(
            "INSERT INTO cortex_proposal_admission_v1(proposal_id,effect_json,effect_hash,state)
            VALUES(?1,?2,?3,'pending') ON CONFLICT(proposal_id) DO UPDATE SET
            effect_json=excluded.effect_json,effect_hash=excluded.effect_hash,state='pending',
            attempts=0,next_attempt_ms=0,last_error=NULL,receipt_json=NULL",
            params![effect.target_id, effect_json, effect_hash],
        )
        .map_err(storage)?;
    }
    tx.commit().map_err(storage)
}

pub fn recover_pending(store: &MemoryStore, limit: usize) -> Result<Value> {
    let ids = {
        let db = store.db().lock_events();
        ensure_proposal_schema(&db).map_err(storage)?;
        let mut stmt = db
            .prepare(
                "SELECT proposal_id FROM cortex_proposal_admission_v1
            WHERE state='pending' AND next_attempt_ms<=?1 ORDER BY proposal_id LIMIT ?2",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map(
                params![crate::time::now_millis() as i64, limit.min(32) as i64],
                |r| r.get::<_, String>(0),
            )
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        rows
    };
    let mut completed = 0;
    let mut failed = 0;
    for id in &ids {
        if recover_one(store, id).is_ok() {
            completed += 1;
        } else {
            failed += 1;
        }
    }
    Ok(
        json!({"schemaVersion":1,"operation":"cortex_admission_recovery","considered":ids.len(),
        "completed":completed,"deferredOrBlocked":failed,"complete":ids.len() < limit.min(32)}),
    )
}

pub(super) fn recover_one(store: &MemoryStore, id: &str) -> Result<()> {
    let row = {
        let db = store.db().lock_events();
        ensure_proposal_schema(&db).map_err(storage)?;
        db.query_row(
            "SELECT a.effect_json,a.effect_hash,p.emission_json,p.repository_id,p.scope_id,p.emission_sha256,a.attempts
             FROM cortex_proposal_admission_v1 a JOIN membrane_knowledge_proposal p USING(proposal_id)
             WHERE a.proposal_id=?1 AND a.state='pending' AND p.state='approved'", [id],
            |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
                r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,u32>(6)?)))
            .optional().map_err(storage)?
    };
    let Some((raw, effect_hash, payload, repository, scope, hash, attempts)) = row else {
        return Ok(());
    };
    let outcome = (|| {
        if digest_str(&raw) != effect_hash || digest_str(&payload) != hash {
            return Err(fail(
                "cortex_review_version_conflict",
                "persisted approval or proposal changed",
            ));
        }
        let effect: ReviewedEffectV1 = serde_json::from_str(&raw).map_err(|_| {
            fail(
                "cortex_review_invalid",
                "stored reviewed effect is malformed",
            )
        })?;
        if effect.target_id != id
            || effect.expected_content_hash != hash
            || !matches!(effect.operation.as_str(), "approve" | "retry")
            || effect.repository_id != repository
            || effect.scope_id != scope
        {
            return Err(fail(
                "cortex_review_binding_denied",
                "stored job does not match approved effect",
            ));
        }
        let mut payload: Value = serde_json::from_str(&payload).map_err(storage)?;
        if payload.get("kind").and_then(Value::as_str) == Some(MULTIWRITER_KIND) {
            validate_multiwriter_emission(&repository, &scope, &payload)
                .map_err(|code| fail("multiwriter_emission_invalid", code))?;
        }
        payload["scopeId"] = json!(scope);
        if payload.get("kind").and_then(Value::as_str) == Some("temporal") {
            if let Some(receipt) = temporal_admission_receipt(store, &scope, &payload)? {
                return Ok(receipt);
            }
        } else if let Some(receipt) = store
            .reviewed_admission_receipt(id, &hash, &payload)
            .map_err(storage)?
        {
            return Ok(receipt);
        }
        verify_review(store, &effect, &repository, &scope)?;
        if payload.get("kind").and_then(Value::as_str) == Some("temporal") {
            return admit_temporal(store, id, &scope, &payload);
        }
        store
            .admit_reviewed_proposal(id, &hash, &payload, &scope)
            .map_err(storage)
    })();
    let db = store.db().lock_events();
    match outcome {
        Ok(receipt) => {
            db.execute(
                "UPDATE cortex_proposal_admission_v1 SET state='completed',receipt_json=?2,
                last_error=NULL,attempts=attempts+1 WHERE proposal_id=?1 AND state='pending'",
                params![id, serde_json::to_string(&receipt).map_err(storage)?],
            )
            .map_err(storage)?;
            Ok(())
        }
        Err(error) => {
            let retry = error.retryable && attempts < 7;
            let delay = 30_000i64.saturating_mul(1i64 << attempts.min(5));
            db.execute(
                "UPDATE cortex_proposal_admission_v1 SET state=?2,attempts=attempts+1,
                next_attempt_ms=?3,last_error=?4 WHERE proposal_id=?1 AND state='pending'",
                params![
                    id,
                    if retry { "pending" } else { "blocked" },
                    (crate::time::now_millis() as i64).saturating_add(delay),
                    error.code
                ],
            )
            .map_err(storage)?;
            Err(error)
        }
    }
}

pub(super) fn bind_temporal_scope(fact: &TemporalFact, scope: &str) -> Result<()> {
    if !fact.scope_id.is_empty() && fact.scope_id != scope {
        return Err(fail(
            "cortex_review_binding_denied",
            "temporal fact scope does not match the verified caller scope",
        ));
    }
    Ok(())
}

pub(super) fn temporal_admission_receipt(
    store: &MemoryStore,
    scope: &str,
    payload: &Value,
) -> Result<Option<Value>> {
    let fact: TemporalFact =
        serde_json::from_value(payload["temporalFact"].clone()).map_err(|_| {
            fail(
                "temporal_fact_invalid",
                "stored temporal proposal is malformed",
            )
        })?;
    bind_temporal_scope(&fact, scope)?;
    let Some(receipt) = store
        .temporal_facts()
        .validity_receipt(&fact.fact_id)
        .map_err(storage)?
    else {
        return Ok(None);
    };
    Ok(Some(temporal_receipt_json(store, payload, &receipt)?))
}

pub(super) fn temporal_receipt_json(
    store: &MemoryStore,
    payload: &Value,
    receipt: &TemporalValidityReceiptV1,
) -> Result<Value> {
    let utility = MemoryStore::admission_utility_eligibility(payload);
    Ok(json!({
        "outcome":"temporal_admitted",
        "factId":receipt.record_id,
        "payloadHash":receipt.payload_sha256,
        "authority":"A4",
        "independentlyVerified":true,
        "callerFieldsStripped":payload["callerFieldsStripped"],
        "cardinalityPolicy":payload["cardinalityPolicy"],
        "transitions":receipt.transitions,
        "cortexStoreId":store.cortex_store_id(),
        "utilityEligibility":utility
    }))
}
