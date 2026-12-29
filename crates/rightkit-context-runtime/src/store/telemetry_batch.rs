use super::*;

impl MemoryStore {
    #[allow(clippy::too_many_arguments)]
    pub fn log_recall_with_replay_to(
        &self,
        sink: crate::memdb::RecallLogSink,
        ts: &str,
        scope: Option<&str>,
        query_chars: usize,
        hit_count: usize,
        full_chars: usize,
        injected_chars: usize,
        source: &str,
        query_preview: Option<&str>,
        client: Option<&str>,
        session_id: Option<&str>,
        cwd_scope: Option<&str>,
        hook_event: Option<&str>,
        trace_id: Option<&str>,
        client_visibility: Option<&str>,
        traffic_class: &str,
        candidate_hits: &str,
        admitted_hits: &str,
    ) -> Result<(), String> {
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
        self.db.log_recall_with_replay_to_identity(
            sink,
            ts,
            scope,
            query_chars,
            hit_count,
            full_chars,
            injected_chars,
            source,
            query_preview,
            Some(client),
            Some(&session_id),
            cwd_scope,
            hook_event,
            Some(&trace_id),
            client_visibility,
            traffic_class,
            candidate_hits,
            admitted_hits,
            Some(&self.operation_attribution.installation_id),
            Some(&self.operation_attribution.service_instance_id),
            Some(&turn_id),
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

    pub fn register_learning_experiment(
        &self,
        request: &LearningExperimentV1,
    ) -> Result<String, String> {
        let hash_ok = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        };
        if request.schema_version != 1
            || !valid_opaque_id(&request.experiment_id, 160)
            || !valid_opaque_id(&request.policy_version, 80)
            || !valid_registry_token(&request.task_class)
            || !hash_ok(&request.policy_activation_sha256)
            || request.observed_since >= request.observed_through
            || !request.observed_since.ends_with('Z')
            || !request.observed_through.ends_with('Z')
            || !(1..=5_000).contains(&request.min_per_cohort)
            || !(-10_000..=10_000).contains(&request.min_effect_bps)
            || request.targets.is_empty()
            || request.targets.len() > 64
        {
            return Err("learning experiment is invalid or unbounded".into());
        }
        let mut ids = HashSet::new();
        if request.targets.iter().any(|target| {
            target.memory_id.trim().is_empty()
                || target.memory_id.len() > 512
                || target.memory_id.chars().any(char::is_control)
                || !hash_ok(&target.content_sha256)
                || target.delta_micros == 0
                || !(-1_000_000..=1_000_000).contains(&target.delta_micros)
                || !ids.insert(target.memory_id.as_str())
        }) {
            return Err("learning update target is invalid or duplicated".into());
        }
        let canonical = serde_json::to_string(request).map_err(|e| e.to_string())?;
        let request_sha256 = content_hash(&canonical);
        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT request_sha256 FROM learning_experiment WHERE experiment_id=?1",
                [&request.experiment_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(existing) = existing {
            return if existing == request_sha256 {
                Ok(existing)
            } else {
                Err("learning experiment id conflicts with prior request".into())
            };
        }
        for target in &request.targets {
            let (content, stored): (String, Option<String>) = tx
                .query_row(
                    "SELECT content,content_hash FROM memories WHERE id=?1",
                    [&target.memory_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|_| format!("learning target missing: {}", target.memory_id))?;
            if stored.unwrap_or_else(|| content_hash(&content)) != target.content_sha256 {
                return Err(format!(
                    "learning target hash mismatch: {}",
                    target.memory_id
                ));
            }
        }
        tx.execute(
            "INSERT INTO learning_experiment VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            rusqlite::params![
                request.experiment_id,
                request_sha256,
                request.policy_version,
                request.policy_activation_sha256,
                request.task_class,
                request.observed_since,
                request.observed_through,
                request.min_per_cohort,
                request.min_effect_bps,
                crate::time::now_iso()
            ],
        )
        .map_err(|e| e.to_string())?;
        for (ordinal, target) in request.targets.iter().enumerate() {
            tx.execute(
                "INSERT INTO learning_update_target VALUES (?1,?2,?3,?4,?5)",
                rusqlite::params![
                    request.experiment_id,
                    ordinal as i64,
                    target.memory_id,
                    target.content_sha256,
                    target.delta_micros
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(request_sha256)
    }

    pub fn learning_promotion_receipt(
        &self,
        experiment_id: &str,
    ) -> Result<Option<LearningPromotionReceiptV1>, String> {
        self.db.lock().query_row(
            "SELECT evidence_sha256,control_count,control_success,candidate_count,candidate_success,effect_bps,disposition,reason_code,applied_count FROM learning_promotion_receipt WHERE experiment_id=?1",
            [experiment_id], |row| Ok(LearningPromotionReceiptV1 { schema_version:1, experiment_id:experiment_id.into(), evidence_sha256:row.get(0)?, control_count:row.get::<_,i64>(1)? as u32, control_success:row.get::<_,i64>(2)? as u32, candidate_count:row.get::<_,i64>(3)? as u32, candidate_success:row.get::<_,i64>(4)? as u32, effect_bps:row.get::<_,i64>(5)? as i32, disposition:row.get(6)?, reason_code:row.get(7)?, applied_count:row.get::<_,i64>(8)? as u32 })).optional().map_err(|e| e.to_string())
    }

    pub fn qualify_learning_experiment(
        &self,
        experiment_id: &str,
    ) -> Result<LearningPromotionReceiptV1, String> {
        if let Some(receipt) = self.learning_promotion_receipt(experiment_id)? {
            return Ok(receipt);
        }
        let (
            request_sha256,
            policy,
            activation,
            task,
            since,
            through,
            min_n,
            margin,
            created,
            targets,
        ) = {
            let conn = self.db.lock();
            let row = conn.query_row("SELECT request_sha256,policy_version,policy_activation_sha256,task_class,observed_since,observed_through,min_per_cohort,min_effect_bps,created_at FROM learning_experiment WHERE experiment_id=?1", [experiment_id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,i64>(6)?,r.get::<_,i64>(7)?,r.get::<_,String>(8)?))).map_err(|_| "learning experiment not found".to_string())?;
            let targets = conn.prepare("SELECT memory_id,content_sha256,delta_micros FROM learning_update_target WHERE experiment_id=?1 ORDER BY ordinal").and_then(|mut s| s.query_map([experiment_id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()).map_err(|e| e.to_string())?;
            (
                row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, row.8, targets,
            )
        };
        if through > crate::time::now_iso() {
            return Err("learning observation window is still open".into());
        }
        let artifact_ids = targets
            .iter()
            .flat_map(|(id, _, _)| {
                let digest = content_hash(id);
                [
                    stable_artifact_id(id),
                    format!("memory.{digest}"),
                    format!("artifact.{digest}"),
                ]
            })
            .collect::<HashSet<_>>();
        let mut evidence = vec![request_sha256];
        let mut candidate_traces = Vec::new();
        let mut counts = [0_i64; 4];
        if created <= since {
            let events = self.db.lock_events();
            let mut statement = events.prepare("SELECT v.event_id,v.canonical_sha256,v.trace_id,v.cohort,v.reason_code,o.event_id FROM context_event_log v JOIN context_event_link vl ON vl.event_id=v.event_id AND vl.relation='verdict_for' JOIN context_event_log o ON o.event_id=vl.target_event_id AND o.trace_id=v.trace_id AND o.phase='turn.outcome' AND o.status='success' AND o.provider IN ('live','audit') AND o.producer IN ('live','audit') AND o.traffic_class='production' AND o.ts>=?1 AND o.ts<=?2 AND o.policy_version=v.policy_version AND o.policy_activation_sha256=v.policy_activation_sha256 AND o.task_class=v.task_class AND o.cohort=v.cohort AND o.reason_code=v.reason_code WHERE v.phase='verdict.recorded' AND v.status='success' AND v.provider IN ('live','audit') AND v.producer IN ('live','audit') AND v.traffic_class='production' AND v.ts>=?1 AND v.ts<=?2 AND v.policy_version=?3 AND v.policy_activation_sha256=?4 AND v.task_class=?5 AND v.cohort IN ('control','candidate') AND EXISTS(SELECT 1 FROM context_event_log a WHERE a.trace_id=v.trace_id AND a.phase='policy.assigned' AND a.status='success' AND a.provider='policy' AND a.producer='policy' AND a.traffic_class='production' AND a.ts>=?1 AND a.ts<=?2 AND a.policy_version=v.policy_version AND a.policy_activation_sha256=v.policy_activation_sha256 AND a.cohort=v.cohort AND a.task_class=v.task_class) AND EXISTS(SELECT 1 FROM context_event_log x WHERE x.trace_id=v.trace_id AND x.phase='policy.exposed' AND x.status='success' AND x.provider='policy' AND x.producer='policy' AND x.traffic_class='production' AND x.ts>=?1 AND x.ts<=?2 AND x.policy_version=v.policy_version AND x.policy_activation_sha256=v.policy_activation_sha256 AND x.cohort=v.cohort AND x.task_class=v.task_class) ORDER BY v.event_id LIMIT 10001").map_err(|e| e.to_string())?;
            let rows = statement
                .query_map(
                    rusqlite::params![since, through, policy, activation, task],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                        ))
                    },
                )
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?;
            if rows.len() > 10_000 {
                return Err("learning evidence exceeds 10000 observations".into());
            }
            let mut seen = HashSet::new();
            for (event_id, canonical, trace, cohort, outcome, outcome_id) in rows {
                if !seen.insert(trace.clone()) {
                    return Err("learning evidence has duplicate verdict trace".into());
                }
                if cohort == "candidate" {
                    let mut chain = events.prepare("SELECT e.phase,e.event_id,e.canonical_sha256,e.artifact_id FROM context_event_log e WHERE e.trace_id=?1 AND e.phase IN ('candidate.retrieved','candidate.admitted','block.delivered','candidate.used') AND e.status='success' AND e.traffic_class='production' AND e.provider='live' AND e.producer='live' AND e.policy_version=?2 AND e.policy_activation_sha256=?3 AND e.task_class=?4 AND e.cohort=?5 AND e.ts>=?6 AND e.ts<=?7 ORDER BY e.event_id").map_err(|e| e.to_string())?;
                    let chain = chain
                        .query_map(
                            rusqlite::params![
                                &trace, policy, activation, task, cohort, since, through
                            ],
                            |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, Option<String>>(3)?,
                                ))
                            },
                        )
                        .map_err(|e| e.to_string())?
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(|e| e.to_string())?;
                    let complete = artifact_ids.iter().any(|artifact| {
                        let id = |phase| chain.iter().find(|row| row.0 == phase && row.3.as_deref() == Some(artifact)).map(|row| row.1.as_str());
                        let Some((retrieved,admitted,delivered,used)) = id("candidate.retrieved").zip(id("candidate.admitted")).zip(id("block.delivered").zip(id("candidate.used"))).map(|((a,b),(c,d))|(a,b,c,d)) else { return false; };
                        let linked = |source:&str, relation:&str, target:&str| events.query_row("SELECT EXISTS(SELECT 1 FROM context_event_link WHERE event_id=?1 AND relation=?2 AND target_event_id=?3)",rusqlite::params![source,relation,target],|r|r.get::<_,bool>(0)).unwrap_or(false);
                        linked(admitted,"candidate_of",retrieved) && linked(used,"observed_use_of",delivered) && linked(&outcome_id,"outcome_for",delivered)
                    });
                    if !complete {
                        continue;
                    }
                    candidate_traces.push(trace.clone());
                    counts[2] += 1;
                    counts[3] += (outcome == "task_succeeded") as i64;
                    for row in chain {
                        evidence.push(format!("{}:{}", row.1, row.2));
                    }
                } else {
                    counts[0] += 1;
                    counts[1] += (outcome == "task_succeeded") as i64;
                }
                evidence.push(format!("{event_id}:{canonical}"));
            }
        }
        evidence.sort();
        let evidence_sha256 = content_hash(&evidence.join("\n"));
        let effect = if counts[0] > 0 && counts[2] > 0 {
            (((counts[3] * counts[0] - counts[1] * counts[2]) * 10_000) / (counts[0] * counts[2]))
                as i32
        } else {
            0
        };
        let (disposition, reason) = if created > since {
            ("rejected", "experiment_not_preregistered")
        } else if counts[0] < min_n || counts[2] < min_n {
            ("rejected", "insufficient_cohort_evidence")
        } else if effect < margin as i32 {
            ("rejected", "controlled_margin_not_met")
        } else {
            ("qualified", "controlled_comparison_passed")
        };
        let applied = if disposition == "qualified" {
            targets.len() as u32
        } else {
            0
        };
        let receipt = LearningPromotionReceiptV1 {
            schema_version: 1,
            experiment_id: experiment_id.into(),
            evidence_sha256,
            control_count: counts[0] as u32,
            control_success: counts[1] as u32,
            candidate_count: counts[2] as u32,
            candidate_success: counts[3] as u32,
            effect_bps: effect,
            disposition: disposition.into(),
            reason_code: reason.into(),
            applied_count: applied,
        };
        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut new_scores = Vec::new();
        if disposition == "qualified" {
            for (id, expected, delta) in &targets {
                let (content, stored, score): (String, Option<String>, f64) = tx
                    .query_row(
                        "SELECT content,content_hash,score FROM memories WHERE id=?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .map_err(|_| format!("learning target missing: {id}"))?;
                if stored.unwrap_or_else(|| content_hash(&content)) != *expected {
                    return Err(format!("learning target hash changed: {id}"));
                }
                let score = (score + (*delta as f64 / 1_000_000.0)).clamp(0.0, 1.0);
                tx.execute(
                    "UPDATE memories SET score=?2,updated_at=?3 WHERE id=?1",
                    rusqlite::params![id, score, crate::time::now_iso()],
                )
                .map_err(|e| e.to_string())?;
                new_scores.push((id.clone(), score));
            }
            for trace in &candidate_traces {
                tx.execute("UPDATE context_feedback SET qualified_experiment_id=?2 WHERE trace_id=?1 AND verified=1",rusqlite::params![trace,experiment_id]).map_err(|e|e.to_string())?;
            }
        }
        tx.execute(
            "INSERT INTO learning_promotion_receipt VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            rusqlite::params![
                experiment_id,
                receipt.evidence_sha256,
                counts[0],
                counts[1],
                counts[2],
                counts[3],
                effect,
                disposition,
                reason,
                applied,
                crate::time::now_iso()
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        if !new_scores.is_empty() {
            let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
            for (id, score) in new_scores {
                if let Some(mut entry) = registry.remove(&id) {
                    entry.score = score;
                    registry.insert(entry);
                }
            }
        }
        Ok(receipt)
    }

    pub fn recall_metrics(&self) -> Option<crate::memdb::RecallMetrics> {
        self.db.recall_metrics()
    }

    pub fn record_use(&self, id: &str) -> Result<u32, String> {
        self.record_use_observed(id, &MemoryEventContext::default())
    }

    pub fn record_use_observed(
        &self,
        id: &str,
        context: &MemoryEventContext,
    ) -> Result<u32, String> {
        let scope_id = self
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|entry| entry.scope_id.clone())
            .ok_or_else(|| format!("memory {id:?} not found"))?;
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("memory use transaction failed: {e}")))?;
        let new_count = tx
            .query_row(
                "UPDATE memories SET access_count = access_count + 1 WHERE id = ?1
                 RETURNING access_count",
                rusqlite::params![id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| {
                self.persist_error(format!("memory access_count update failed for {id}: {e}"))
            })? as u32;
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: "get",
                memory_id: Some(id),
                scope_id: Some(&scope_id),
                context,
                quantity: 1,
                metadata: None,
            },
        )
        .map_err(|e| self.persist_error(format!("memory get event failed for {id}: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("memory use commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        {
            let mut reg = self.registry.write().unwrap_or_else(|e| e.into_inner());
            let mut entry = reg.remove(id).ok_or_else(|| {
                self.persist_error(format!("memory {id:?} missing from registry"))
            })?;
            entry.access_count = new_count;
            reg.insert(entry);
        }
        self.clear_last_persist_error();
        Ok(new_count)
    }

    pub fn activity_json(&self, n: usize) -> serde_json::Value {
        let recalls: Vec<serde_json::Value> = self
            .db
            .recent_recalls(n)
            .into_iter()
            .map(|recall| {
                let candidates = serde_json::from_str::<serde_json::Value>(&recall.candidate_hits)
                    .unwrap_or_else(|_| serde_json::json!([]));
                let admitted = serde_json::from_str::<serde_json::Value>(&recall.admitted_hits)
                    .unwrap_or_else(|_| serde_json::json!([]));
                serde_json::json!({"ts": recall.ts, "scope": recall.scope,
                                   "query_chars": recall.query_chars,
                                   "hits": recall.hit_count,
                                   "injected_chars": recall.injected_chars,
                                   "traffic_class": recall.traffic_class,
                                   "candidate_hits": candidates,
                                   "admitted_hits": admitted})
            })
            .collect();
        serde_json::json!({ "recalls": recalls })
    }

    pub fn embedder_dim(&self) -> usize {
        self.embedder.dim()
    }

    pub fn taste_delivery_inventory(&self) -> Result<TasteDeliveryInventoryV1, String> {
        use rightkit_adapt::record::{InfluenceClass, LifecycleState, RecordClass};

        let now = crate::time::now_millis() as i64;
        let conn = self.db.lock();
        let memory_ids = conn
            .prepare(
                "SELECT id FROM memories
                  WHERE artifact_family='adapt' AND record_type='taste_preference'",
            )
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<HashSet<_>>>()
            })
            .map_err(|error| self.persist_error(format!("Taste identity query failed: {error}")))?;
        let mut statement = conn
            .prepare(
                "SELECT id,content,scope_id,lifecycle_state,influence_class,authority
                   FROM memories
                  WHERE artifact_family='adapt' AND record_type='taste_preference'
                  ORDER BY CASE
                    WHEN lifecycle_state='active' AND influence_class='behavioral_directive' THEN 0
                    WHEN lifecycle_state='active' THEN 1
                    ELSE 2
                  END, id
                  LIMIT ?1",
            )
            .map_err(|error| self.persist_error(format!("Taste query prepare failed: {error}")))?;
        let mut rows = statement
            .query_map(
                rusqlite::params![(MAX_TASTE_DELIVERY_CANDIDATES + 1) as i64],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .map_err(|error| self.persist_error(format!("Taste query failed: {error}")))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| self.persist_error(format!("Taste row read failed: {error}")))?;
        if rows.len() > MAX_TASTE_DELIVERY_CANDIDATES {
            if rows
                .last()
                .is_some_and(|r| r.3 == "active" && r.4 == "behavioral_directive")
            {
                return Err(
                    "taste_inventory_limit_exceeded: scoped inventory paging required".into(),
                );
            }
            rows.truncate(MAX_TASTE_DELIVERY_CANDIDATES);
        }
        let candidate_ids = rows.iter().map(|row| row.0.clone()).collect::<Vec<_>>();
        let eligible_ids =
            recall_eligible_ids_among(&conn, now, false, &candidate_ids).map_err(|error| {
                self.persist_error(format!("Taste lifecycle query failed: {error}"))
            })?;
        let mut candidates = Vec::with_capacity(rows.len());
        let mut bindings = BTreeMap::new();
        let mut record_versions = BTreeMap::new();
        for (memory_id, content, scope_id, lifecycle, influence, authority) in rows {
            let parsed = serde_json::from_str::<rightkit_adapt::manifest::ManifestRecord>(&content);
            let fallback_id = memory_id
                .rsplit_once('/')
                .map(|(_, name)| name)
                .unwrap_or(memory_id.as_str())
                .to_string();
            let (
                record_id,
                rule,
                class,
                dimensions,
                machine_binding,
                authority_tier,
                semantic_verified,
                counterfactual,
            ) = match parsed {
                Ok(record) => {
                    record_versions.insert(record.id.clone(), record.payload_sha256.clone());
                    let counterfactual = record
                        .evidence_contexts
                        .iter()
                        .find_map(|context| context.counterfactual.clone());
                    let class = RecordClass::parse(&record.record_type);
                    let dimensions = rightkit_adapt::scope::ScopeDimensions::normalize(
                        &record.scope_dimensions.0,
                    );
                    let sealed = record.semantic_payload.as_ref().and_then(|payload| {
                        rightkit_adapt::manifest::verify_manifest_record_seal(
                            &record,
                            &payload.canonical_pool_sha256,
                        )
                        .ok()
                    });
                    let envelope_matches_seal = sealed.is_some_and(|payload| {
                        let expected_tier = if scope_id == "global" {
                            rightkit_adapt::authority::PrecedenceTier::ExplicitGlobalUserPreference
                        } else {
                            rightkit_adapt::authority::PrecedenceTier::ExplicitScopedUserPreference
                        };
                        payload.scope == record.scope
                            && payload.scope_dimensions == dimensions.clone().unwrap_or_default()
                            && payload.record_class == class
                            && payload.authority_tier == expected_tier
                            && payload.influence_class
                                == match influence.as_str() {
                                    "behavioral_directive" => InfluenceClass::BehavioralDirective,
                                    "provisional" => InfluenceClass::Provisional,
                                    _ => InfluenceClass::ReferenceOnly,
                                }
                    });
                    let machine_binding =
                        sealed.and_then(|payload| payload.machine_binding.clone());
                    let authority_tier = sealed
                        .map(|payload| payload.authority_tier)
                        .unwrap_or(rightkit_adapt::authority::PrecedenceTier::ProvisionalCandidate);
                    let verified = record.status == "accepted"
                        && record.id == fallback_id
                        && crate::scope::normalize_scope(&record.scope) == scope_id
                        && record.payload_sha256
                            == rightkit_adapt::manifest::payload_sha256(&record)
                        && class.is_some()
                        && dimensions.is_ok()
                        && authority == "A2"
                        && envelope_matches_seal;
                    (
                        record.id,
                        record.rule,
                        class.unwrap_or(RecordClass::StandingPreference),
                        dimensions.unwrap_or_default(),
                        machine_binding,
                        authority_tier,
                        verified,
                        counterfactual,
                    )
                }
                Err(_) => (
                    fallback_id,
                    String::new(),
                    RecordClass::StandingPreference,
                    rightkit_adapt::scope::ScopeDimensions::default(),
                    None,
                    rightkit_adapt::authority::PrecedenceTier::ProvisionalCandidate,
                    false,
                    None,
                ),
            };
            if bindings
                .insert(record_id.clone(), (memory_id.clone(), scope_id.clone()))
                .is_some()
            {
                return Err(format!(
                    "Taste delivery record id is duplicated: {record_id}"
                ));
            }
            let lifecycle_state =
                LifecycleState::parse(&lifecycle).unwrap_or(LifecycleState::Candidate);
            let influence_class = match influence.as_str() {
                "behavioral_directive" => InfluenceClass::BehavioralDirective,
                "provisional" => InfluenceClass::Provisional,
                _ => InfluenceClass::ReferenceOnly,
            };
            candidates.push(rightkit_adapt::delivery::PreferenceDeliveryCandidateV1 {
                record_id,
                rule,
                class,
                scope: scope_id,
                scope_dimensions: dimensions,
                machine_binding,
                authority_tier,
                lifecycle_state,
                lifecycle_eligible: eligible_ids.contains(&memory_id),
                influence_class,
                semantic_verified,
                counterfactual,
            });
        }
        Ok(TasteDeliveryInventoryV1 {
            candidates,
            memory_ids,
            bindings,
            record_versions,
        })
    }

    pub fn taste_gate1_review_context(
        &self,
    ) -> Result<rightkit_adapt::proposal::Gate1ReviewContextV1, String> {
        self.taste_gate1_review_context_excluding(&BTreeMap::new())
    }

    pub fn taste_gate1_review_context_excluding(
        &self,
        excluded_record_payloads: &BTreeMap<String, String>,
    ) -> Result<rightkit_adapt::proposal::Gate1ReviewContextV1, String> {
        let conn = self.db.lock();
        self.taste_gate1_review_context_excluding_on(&conn, excluded_record_payloads)
    }

    pub(super) fn taste_gate1_review_context_excluding_on(
        &self,
        conn: &rusqlite::Connection,
        excluded_record_payloads: &BTreeMap<String, String>,
    ) -> Result<rightkit_adapt::proposal::Gate1ReviewContextV1, String> {
        let mut statement = conn
            .prepare(
                "SELECT id,content,scope_id,lifecycle_state,authority,influence_class
                   FROM memories
                  WHERE artifact_family='adapt' AND record_type='taste_preference'
                    AND lifecycle_state NOT IN ('retired','deprecated','superseded')
                  ORDER BY id LIMIT ?1",
            )
            .map_err(|error| {
                self.persist_error(format!("Taste Gate 1 query prepare failed: {error}"))
            })?;
        let rows = statement
            .query_map(
                rusqlite::params![(MAX_TASTE_DELIVERY_CANDIDATES + 1) as i64],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .map_err(|error| self.persist_error(format!("Taste Gate 1 query failed: {error}")))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!("Taste Gate 1 row read failed: {error}"))
            })?;
        if rows.len() > MAX_TASTE_DELIVERY_CANDIDATES {
            return Err(format!(
                "Taste Gate 1 inventory cap {MAX_TASTE_DELIVERY_CANDIDATES} exceeded"
            ));
        }

        let mut canonical_records = Vec::with_capacity(rows.len());
        let mut canonical_record_ids = HashSet::with_capacity(rows.len());
        for (memory_id, content, scope_id, lifecycle, authority, influence_class) in rows {
            let record: rightkit_adapt::manifest::ManifestRecord = serde_json::from_str(&content)
                .map_err(|error| {
                self.persist_error(format!(
                    "Taste Gate 1 record {memory_id} is malformed: {error}"
                ))
            })?;
            let expected_id = memory_id
                .rsplit_once('/')
                .map(|(_, name)| name)
                .unwrap_or(memory_id.as_str());
            let dimensions =
                rightkit_adapt::scope::ScopeDimensions::normalize(&record.scope_dimensions.0)
                    .map_err(|error| {
                        self.persist_error(format!(
                            "Taste Gate 1 record {memory_id} has malformed scope: {error}"
                        ))
                    })?;
            let semantic = record.semantic_payload.as_ref().ok_or_else(|| {
                self.persist_error(format!(
                    "Taste Gate 1 record {memory_id} lacks a semantic seal"
                ))
            })?;
            let sealed = rightkit_adapt::manifest::verify_manifest_record_seal(
                &record,
                &semantic.canonical_pool_sha256,
            )
            .map_err(|error| {
                self.persist_error(format!(
                    "Taste Gate 1 record {memory_id} has an invalid seal: {error}"
                ))
            })?
            .clone();
            let expected_authority = match sealed.authority_tier {
                rightkit_adapt::authority::PrecedenceTier::CurrentExplicitUserInstruction
                | rightkit_adapt::authority::PrecedenceTier::SafetyOrganizationPolicy
                | rightkit_adapt::authority::PrecedenceTier::ExplicitRepositoryPolicy => "A1",
                rightkit_adapt::authority::PrecedenceTier::ExplicitScopedUserPreference
                | rightkit_adapt::authority::PrecedenceTier::ExplicitGlobalUserPreference => "A2",
                rightkit_adapt::authority::PrecedenceTier::InferredScopedUserPreference
                | rightkit_adapt::authority::PrecedenceTier::InferredGlobalUserPreference => "A3",
                rightkit_adapt::authority::PrecedenceTier::TrustedImportedPreference => "A4",
                rightkit_adapt::authority::PrecedenceTier::ProvisionalCandidate => "A5",
            };
            let expected_influence = match sealed.influence_class {
                rightkit_adapt::record::InfluenceClass::BehavioralDirective => {
                    "behavioral_directive"
                }
                rightkit_adapt::record::InfluenceClass::Provisional => "provisional",
                rightkit_adapt::record::InfluenceClass::ReferenceOnly => "reference",
            };
            if record.status != "accepted"
                || record.id != expected_id
                || crate::scope::normalize_scope(&record.scope) != scope_id
                || record.payload_sha256 != rightkit_adapt::manifest::payload_sha256(&record)
                || sealed.scope != record.scope
                || sealed.scope_dimensions != dimensions
                || authority != expected_authority
                || influence_class != expected_influence
            {
                return Err(self.persist_error(format!(
                    "Taste Gate 1 record {memory_id} failed canonical binding"
                )));
            }
            if !canonical_record_ids.insert(record.id.clone()) {
                return Err(self.persist_error(format!(
                    "Taste Gate 1 record id is duplicated: {}",
                    record.id
                )));
            }
            if excluded_record_payloads
                .get(&record.id)
                .is_some_and(|payload| payload == &record.payload_sha256)
            {
                continue;
            }
            canonical_records.push(rightkit_adapt::proposal::CanonicalTasteRecordV1 {
                stored_rule: rightkit_adapt::authority::StoredRule {
                    id: record.id,
                    rule: record.rule,
                    scope: record.scope,
                    lifecycle_state: lifecycle,
                },
                payload_sha256: record.payload_sha256,
                semantic_digest: record.semantic_digest,
                semantic_payload: sealed,
                authority_manifest_sha256: record.authority_manifest_sha256,
                validator_receipt_id: record.validator_receipt_id,
                validator_receipt_sha256: record.validator_receipt_sha256,
                current_authority: authority,
                current_influence_class: influence_class,
            });
        }
        Ok(
            rightkit_adapt::proposal::Gate1ReviewContextV1::from_verified_canonical_inventory(
                canonical_records,
            ),
        )
    }

    pub fn persist_taste_delivery_receipts(
        &self,
        inventory: &TasteDeliveryInventoryV1,
        receipts: &[rightkit_adapt::delivery::PreferenceDeliveryReceiptV1],
        attribution: &TasteDeliveryAttributionV1,
    ) -> Result<(), String> {
        let session = if attribution.session_id.trim().is_empty() {
            format!("system-session:{}", attribution.client)
        } else {
            attribution.session_id.clone()
        };
        let trace = if attribution.trace_id.trim().is_empty() {
            format!("taste-delivery:{}:{}", session, attribution.client)
        } else {
            attribution.trace_id.clone()
        };
        let mut events = Vec::with_capacity(receipts.len());
        for receipt in receipts {
            let Some((memory_id, scope_id)) = inventory.bindings.get(&receipt.record_id) else {
                return Err(format!(
                    "Taste receipt has no stored binding: {}",
                    receipt.record_id
                ));
            };
            events.push(ContextEvent {
                schema_version: 1,
                event_id: receipt.receipt_id.clone(),
                ts: receipt.timestamp.clone(),
                installation_id: self.operation_attribution.installation_id.clone(),
                service_instance_id: self.operation_attribution.service_instance_id.clone(),
                workspace_id: self.operation_attribution.workspace_id.clone(),
                client: registry_token(&attribution.client, "unknown"),
                client_version: None,
                producer: "adapt_native".into(),
                producer_version: Some(crate::paths::HOST_BUILD.into()),
                session_id: opaque_correlation_token(&session, "session"),
                turn_id: attribution
                    .turn_id
                    .as_deref()
                    .map(|turn| opaque_correlation_token(turn, "turn")),
                trace_id: opaque_correlation_token(&trace, "trace"),
                span_id: opaque_correlation_token(&receipt.receipt_id, "span"),
                parent_span_id: None,
                artifact_family: "adapt".into(),
                provider: "membrane".into(),
                provider_version: Some(crate::paths::HOST_BUILD.into()),
                release_generation: Some(crate::release_identity::release_generation()),
                phase: if receipt.selected {
                    "block.delivered".into()
                } else {
                    "candidate.filtered".into()
                },
                operation: "read".into(),
                status: if receipt.selected {
                    "success".into()
                } else {
                    "filtered".into()
                },
                reason_code: Some(receipt.applicability_reason.clone()),
                scope_id: Some(opaque_token(scope_id, "scope")),
                artifact_id: Some(stable_artifact_id(memory_id)),
                artifact_sha256: receipt.rendered_sha256.clone(),
                traffic_class: registry_token(&attribution.traffic_class, "production"),
                policy_version: None,
                policy_activation_sha256: None,
                cohort: None,
                task_class: None,
                source_generation: None,
                duration_ms: None,
                quantity: Some(i64::from(receipt.selected)),
                token_count: None,
                char_count: receipt
                    .rendered_chars
                    .and_then(|value| i64::try_from(value).ok()),
                meta: None,
                measurements: Vec::new(),
                links: Vec::new(),
            });
        }
        if events.is_empty() {
            return Ok(());
        }
        let mut conn = self.db.lock_events();
        let tx = conn.transaction().map_err(|error| {
            self.persist_error(format!("Taste receipt transaction failed: {error}"))
        })?;
        append_context_events_on(&tx, &ContextEventBatch { events }).map_err(|error| {
            self.persist_error(format!("Taste receipt persistence failed: {error}"))
        })?;
        tx.commit()
            .map_err(|error| self.persist_error(format!("Taste receipt commit failed: {error}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    pub fn db(&self) -> &crate::memdb::MemDb {
        &self.db
    }

    pub fn service_instance_id(&self) -> &str {
        &self.operation_attribution.service_instance_id
    }

    pub fn installation_id(&self) -> &str {
        &self.operation_attribution.installation_id
    }

    /// Opaque identity for the bound Cortex store. The path is only used to
    /// derive an identity; it is never exposed on a health response.
    pub fn cortex_store_id(&self) -> String {
        let binding = self
            .db_path
            .as_deref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                format!(
                    "memory:{}",
                    self.operation_attribution.workspace_id.as_str()
                )
            });
        crate::digest::digest_str(&binding)
    }

    pub fn apply_lifecycle_event(
        &self,
        event: &MemoryLifecycleEventV1,
    ) -> Result<(), MemoryLifecycleError> {
        let required = [
            ("event_id", event.event_id.as_str()),
            ("subject_id", event.subject_id.as_str()),
            ("replacement_id", event.replacement_id.as_str()),
            ("scope_id", event.scope_id.as_str()),
            ("actor", event.actor.as_str()),
            ("authority", event.authority.as_str()),
            ("reason_ref", event.reason_ref.as_str()),
            ("origin_event_uid", event.origin_event_uid.as_str()),
        ];
        if let Some((field, _)) = required.iter().find(|(_, value)| value.trim().is_empty()) {
            return Err(MemoryLifecycleError::Invalid(format!(
                "{field} is required"
            )));
        }
        if event.effective_at_ms < 0 {
            return Err(MemoryLifecycleError::Invalid(
                "effective_at_ms must be an integer Unix timestamp in milliseconds".into(),
            ));
        }
        if event.subject_id == event.replacement_id {
            return Err(MemoryLifecycleError::SelfSupersession);
        }

        let meta = serde_json::to_string(event)
            .map_err(|error| MemoryLifecycleError::Invalid(format!("serialize event: {error}")))?;
        let mut conn = self.db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing: Option<(String, Option<String>, Option<String>, String)> = tx
            .query_row(
                "SELECT event_kind, memory_id, scope_id, meta
                 FROM memory_event_log WHERE event_uid=?1",
                rusqlite::params![&event.event_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        if let Some((kind, memory_id, scope_id, existing_meta)) = existing {
            if kind == "superseded"
                && memory_id.as_deref() == Some(event.subject_id.as_str())
                && scope_id.as_deref() == Some(event.scope_id.as_str())
                && existing_meta == meta
            {
                return Ok(());
            }
            return Err(MemoryLifecycleError::EventConflict(event.event_id.clone()));
        }

        let subject: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT scope_id, lifecycle_state, superseded_by FROM memories WHERE id=?1",
                rusqlite::params![&event.subject_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((subject_scope, subject_state, subject_successor)) = subject else {
            return Err(MemoryLifecycleError::MissingSubject(
                event.subject_id.clone(),
            ));
        };
        let replacement_scope: Option<String> = tx
            .query_row(
                "SELECT scope_id FROM memories WHERE id=?1",
                rusqlite::params![&event.replacement_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(replacement_scope) = replacement_scope else {
            return Err(MemoryLifecycleError::MissingReplacement(
                event.replacement_id.clone(),
            ));
        };
        if subject_scope != event.scope_id || replacement_scope != event.scope_id {
            return Err(MemoryLifecycleError::CrossScope);
        }
        if subject_state != "active" || subject_successor.is_some() {
            return Err(MemoryLifecycleError::SubjectNotActive);
        }

        let mut cursor = event.replacement_id.clone();
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(cursor.clone()) || cursor == event.subject_id {
                return Err(MemoryLifecycleError::Cycle);
            }
            let next: Option<Option<String>> = tx
                .query_row(
                    "SELECT superseded_by FROM memories WHERE id=?1",
                    rusqlite::params![&cursor],
                    |row| row.get(0),
                )
                .optional()?;
            match next {
                Some(Some(next)) => cursor = next,
                Some(None) => break,
                None => {
                    return Err(MemoryLifecycleError::Invalid(
                        "replacement chain contains a missing memory".into(),
                    ));
                }
            }
        }

        let updated = tx.execute(
            "UPDATE memories
             SET lifecycle_state='superseded', superseded_by=?1, effective_until_ms=?2
             WHERE id=?3 AND lifecycle_state='active' AND superseded_by IS NULL",
            rusqlite::params![
                &event.replacement_id,
                event.effective_at_ms,
                &event.subject_id,
            ],
        )?;
        if updated != 1 {
            return Err(MemoryLifecycleError::SubjectNotActive);
        }
        tx.execute(
            "INSERT INTO memory_event_log
             (ts, event_kind, memory_id, surface, scope_id, quantity, meta, event_uid,
              installation_id, client, artifact_id, identity_status)
             VALUES (?1, 'superseded', ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, 'observed')",
            rusqlite::params![
                crate::time::now_iso(),
                &event.subject_id,
                &event.actor,
                &event.scope_id,
                meta,
                &event.event_id,
                &self.operation_attribution.installation_id,
                &event.actor,
                stable_artifact_id(&event.subject_id),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn execute_lifecycle_operation(
        &self,
        request: &MemoryLifecycleOperationV1,
        actor: &VerifiedMemoryActor,
    ) -> Result<MemoryLifecycleReceiptV1, String> {
        if request.memory_id.trim().is_empty() || request.reason_ref.trim().is_empty() {
            return Err("memory_id and reason_ref are required".into());
        }
        if request
            .scope_id
            .as_deref()
            .is_some_and(|scope| scope.trim().is_empty())
        {
            return Err("scope_id cannot be empty".into());
        }
        let mut context = MemoryEventContext::new(&actor.origin)
            .with_session(&actor.session_id)
            .with_trace(&actor.trace_id);
        context.turn_id = Some(actor.trace_id.clone());
        let scope = request.scope_id.as_deref().unwrap_or("global");
        let expected = request.expected_content_sha256.as_deref();
        if let Some(expected) = expected {
            let actual: Option<String> = self
                .db
                .lock()
                .query_row(
                    "SELECT content_hash FROM memories WHERE id=?1",
                    rusqlite::params![&request.memory_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if actual.as_deref() != Some(expected) {
                return Err("lifecycle hash guard failed".into());
            }
        }
        // Another one when the text of a create joins it.
        let mut memory_id = request.memory_id.clone();
        let (status, reversible) = match request.operation {
            MemoryLifecycleOperation::Supersede => {
                let replacement = request
                    .replacement_id
                    .as_deref()
                    .ok_or_else(|| "replacement_id is required for supersede".to_string())?;
                let event = MemoryLifecycleEventV1::superseded(
                    format!("lifecycle:{}:{}", actor.trace_id, request.memory_id),
                    &request.memory_id,
                    replacement,
                    scope,
                    crate::time::now_millis() as i64,
                    &actor.actor,
                    &actor.authority,
                    &request.reason_ref,
                    &actor.trace_id,
                );
                self.apply_lifecycle_event(&event)
                    .map_err(|e| e.to_string())?;
                ("superseded", true)
            }
            MemoryLifecycleOperation::Forget => {
                self.try_delete_observed(&request.memory_id, &context)?;
                ("forgotten", false)
            }
            MemoryLifecycleOperation::Restore => {
                if self.restore_quarantined(&request.memory_id)? {
                    ("restored", true)
                } else {
                    return Err("memory is not quarantined".into());
                }
            }
            MemoryLifecycleOperation::Review | MemoryLifecycleOperation::Explain => {
                if self
                    .db
                    .lock()
                    .query_row(
                        "SELECT 1 FROM memories WHERE id=?1 UNION ALL SELECT 1 FROM memory_quarantine WHERE id=?1 LIMIT 1",
                        rusqlite::params![&request.memory_id],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?
                    .is_none()
                {
                    return Err(format!("memory {:?} not found", request.memory_id));
                }
                (
                    if matches!(request.operation, MemoryLifecycleOperation::Explain) {
                        "explained"
                    } else {
                        "reviewed"
                    },
                    true,
                )
            }
            MemoryLifecycleOperation::Consolidate => {
                if !matches!(actor.authority.as_str(), "A1" | "A2") {
                    return Err("consolidation requires A1 or A2 authority".into());
                }
                ("consolidation_requested", true)
            }
            MemoryLifecycleOperation::Create | MemoryLifecycleOperation::Update => {
                let content = request
                    .content
                    .as_deref()
                    .ok_or_else(|| "content is required for create/update".to_string())?;
                let scope_id = request.scope_id.as_deref().unwrap_or("global");
                let tier = request.tier.unwrap_or(MemoryTier::Semantic);
                let id = request
                    .memory_id
                    .rsplit('/')
                    .next()
                    .unwrap_or(&request.memory_id);
                let own = format!("{}/{id}", crate::scope::normalize_scope(scope_id));
                memory_id = self.try_put_observed(id, content, scope_id, tier, &context)?;
                (
                    if memory_id != own {
                        "joined"
                    } else if matches!(request.operation, MemoryLifecycleOperation::Create) {
                        "created"
                    } else {
                        "updated"
                    },
                    true,
                )
            }
            MemoryLifecycleOperation::Quarantine => {
                let mut conn = self.db.lock();
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                crate::cortex_lifecycle::migrate_agent_sources(&tx).map_err(|e| e.to_string())?;
                let exists: Option<String> = tx
                    .query_row(
                        "SELECT id FROM memories WHERE id=?1",
                        rusqlite::params![&request.memory_id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                if exists.is_none() {
                    return Err(format!("memory {:?} not found", request.memory_id));
                }
                let now = crate::time::now_iso();
                tx.execute("INSERT INTO memory_quarantine (id,tier,content,keywords,score,created_at,updated_at,access_count,embedding_q,scope_id,inject_count,content_hash,embed_model,source_ids,authority,influence_class,lifecycle_state,effective_from_ms,effective_until_ms,expires_at_ms,review_after_ms,superseded_by,priority_class,confidence,confidence_basis,quarantined_at,reason,sensitivity,derivation,artifact_family,producer,record_type) SELECT id,tier,content,keywords,score,created_at,updated_at,access_count,embedding_q,scope_id,inject_count,content_hash,embed_model,source_ids,authority,influence_class,lifecycle_state,effective_from_ms,effective_until_ms,expires_at_ms,review_after_ms,superseded_by,priority_class,confidence,confidence_basis,?2,?3,?4,derivation,artifact_family,producer,record_type FROM memories WHERE id=?1 ON CONFLICT(id) DO UPDATE SET quarantined_at=excluded.quarantined_at,reason=excluded.reason,sensitivity=excluded.sensitivity,derivation=excluded.derivation", rusqlite::params![&request.memory_id, now, &request.reason_ref, classify_sensitivity(true)]).map_err(|e| e.to_string())?;
                purge_identified_vector(&tx, &request.memory_id)?;
                tx.execute(
                    "DELETE FROM memories WHERE id=?1",
                    rusqlite::params![&request.memory_id],
                )
                .map_err(|e| e.to_string())?;
                self.sync_fts5_projection_on(&tx, &request.memory_id)?;
                tx.commit().map_err(|e| e.to_string())?;
                self.registry
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&request.memory_id);
                ("quarantined", true)
            }
        };
        Ok(MemoryLifecycleReceiptV1 {
            schema: "membrane.memory-lifecycle-receipt.v1",
            operation: request.operation.clone(),
            memory_id,
            status: status.into(),
            reversible,
            actor: actor.actor.clone(),
            authority: actor.authority.clone(),
            origin: actor.origin.clone(),
            session_id: actor.session_id.clone(),
            trace_id: actor.trace_id.clone(),
            reason_ref: request.reason_ref.clone(),
        })
    }

    /// Protect retention for an approved memory. This never changes recall eligibility;
    /// optional rank treatment remains post-gate and policy-flagged.
    pub fn set_priority_class(
        &self,
        memory_id: &str,
        priority_class: &str,
        actor: &str,
        authority: &str,
        reason_ref: &str,
    ) -> Result<(), MemoryPriorityError> {
        if !matches!(priority_class, "normal" | "protected") {
            return Err(MemoryPriorityError::InvalidClass(priority_class.into()));
        }
        let authorized = actor == "human"
            || actor == "admin"
            || (actor == "adapt_manifest" && matches!(authority, "A1" | "A2"));
        if !authorized {
            return Err(MemoryPriorityError::Unauthorized(
                actor.into(),
                authority.into(),
            ));
        }
        if reason_ref.trim().is_empty() {
            return Err(MemoryPriorityError::MissingReason);
        }
        let mut conn = self.db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE memories SET priority_class=?1 WHERE id=?2",
            rusqlite::params![priority_class, memory_id],
        )?;
        if changed != 1 {
            return Err(MemoryPriorityError::Missing(memory_id.into()));
        }
        tx.execute(
            "INSERT INTO memory_event_log
             (ts, event_kind, memory_id, surface, scope_id, quantity, meta, installation_id, client, artifact_id, identity_status)
             SELECT ?1, ?2, id, ?3, scope_id, 1, ?4, ?5, ?3, ?6, 'observed'
             FROM memories WHERE id=?7",
            rusqlite::params![
                crate::time::now_iso(),
                format!("priority_{priority_class}"),
                actor,
                serde_json::json!({"authority": authority, "reason_ref": reason_ref}).to_string(),
                &self.operation_attribution.installation_id,
                stable_artifact_id(memory_id),
                memory_id,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn health(&self) -> MemoryHealth {
        let last_persist_error = self
            .last_persist_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        MemoryHealth {
            ok: self.writes_enabled && last_persist_error.is_none(),
            embedder_dim: self.embedder.dim(),
            embedder_model: self.embedder.model_id(),
            embedder_fingerprint: self.embedder.pipeline_fingerprint().label,
            embedder_issue: self.embedder_issue.clone(),
            embedder_provider: self.embedder.execution_provider(),
            model: crate::resident_model::status(),
            writes_enabled: self.writes_enabled,
            last_persist_error,
        }
    }

    pub fn health_json(&self) -> serde_json::Value {
        let h = self.health();
        let query_embedding_cache = self
            .query_embedding_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .snapshot();
        serde_json::json!({
            "ok": h.ok,
            "embedder_dim": h.embedder_dim,
            "embedder_model": h.embedder_model,
            "embedder_fingerprint": h.embedder_fingerprint,
            "embedder_issue": h.embedder_issue,
            "model": h.model.to_json(),
            "embedder_provider": h.embedder_provider.as_ref().map(|p| p.to_json()),
            "provider_requested": h.embedder_provider.as_ref().map(|p| p.requested.clone()),
            "provider_used": h.embedder_provider.as_ref().map(|p| p.used.clone()),
            "dml_probe_ms": h.embedder_provider.as_ref().and_then(|p| p.dml_probe_ms),
            "cpu_probe_ms": h.embedder_provider.as_ref().and_then(|p| p.cpu_probe_ms),
            "writes_enabled": h.writes_enabled,
            "last_persist_error": h.last_persist_error,
            "query_embedding_cache": query_embedding_cache,
        })
    }

    pub(super) fn persist_error(&self, err: String) -> String {
        self.set_last_persist_error(err.clone());
        err
    }

    pub(super) fn flush_event_outbox(&self) -> Result<(), String> {
        self.db
            .flush_context_event_outbox()
            .map(|_| ())
            .map_err(|error| self.persist_error(format!("membrane event replay failed: {error}")))
    }

    pub(super) fn set_last_persist_error(&self, err: String) {
        *self
            .last_persist_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(err);
    }

    pub(super) fn clear_last_persist_error(&self) {
        *self
            .last_persist_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn metrics_json(&self) -> serde_json::Value {
        let mut out = match self.recall_metrics() {
            None => serde_json::json!({"recalls": 0, "note": "no recalls logged yet"}),
            Some(m) => serde_json::json!({
                "recalls": m.recalls, "hits": m.hits, "full_chars": m.full_chars,
                "injected_chars": m.injected_chars,
                "potential_chars_saved": m.chars_saved(),
                "potential_tokens_saved_est": m.tokens_saved(),
                "chars_saved": m.chars_saved(),
                "tokens_saved_est": m.tokens_saved(),
                "since": m.first_ts, "through": m.last_ts,
            }),
        };
        let (corpus, injected_distinct, fetched) = self.db.effectiveness_metrics();
        out["effectiveness"] = serde_json::json!({
            "corpus": corpus,
            "injected_distinct": injected_distinct,
            "fetched_after_inject": fetched,
            "rate": if injected_distinct > 0 {
                (fetched as f64 / injected_distinct as f64 * 1000.0).round() / 1000.0
            } else { 0.0 },
            "note": "rate is a LOWER BOUND (advisory) — pair with the relevance spot-check",
        });
        {
            let as_of_ms = crate::time::now_millis() as i64;
            let conn = self.db.lock();
            let total: i64 = conn
                .query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))
                .unwrap_or(0);
            let state_count = |state: &str| -> i64 {
                conn.query_row(
                    "SELECT COUNT(*) FROM memories WHERE lifecycle_state=?1",
                    rusqlite::params![state],
                    |row| row.get(0),
                )
                .unwrap_or(0)
            };
            let future: i64 = conn.query_row("SELECT COUNT(*) FROM memories WHERE effective_from_ms IS NOT NULL AND effective_from_ms > ?1", rusqlite::params![as_of_ms], |row| row.get(0)).unwrap_or(0);
            let expired: i64 = conn.query_row("SELECT COUNT(*) FROM memories WHERE (effective_until_ms IS NOT NULL AND effective_until_ms <= ?1) OR (expires_at_ms IS NOT NULL AND expires_at_ms <= ?1)", rusqlite::params![as_of_ms], |row| row.get(0)).unwrap_or(0);
            let eligible = recall_eligible_ids_on(&conn, as_of_ms, false)
                .map(|rows| rows.len() as i64)
                .unwrap_or(0);
            out["lifecycle"] = serde_json::json!({
                "total": total, "eligible": eligible, "gated_out": total.saturating_sub(eligible),
                "active": state_count("active"), "future": future, "expired": expired,
                "superseded": state_count("superseded"), "retired": state_count("retired"),
                "invalidated": state_count("invalidated"), "draft": state_count("draft"),
            });
        }
        {
            let conn = self.db.lock();
            let (used, contradicted, advisory, distinct): (i64, i64, i64, i64) = conn
                .query_row(
                    "SELECT
                        COALESCE(SUM(CASE WHEN verified=1 AND outcome='used' THEN 1 ELSE 0 END),0),
                        COALESCE(SUM(CASE WHEN verified=1 AND outcome='contradicted' THEN 1 ELSE 0 END),0),
                        COALESCE(SUM(CASE WHEN verified=0 THEN 1 ELSE 0 END),0),
                        COUNT(DISTINCT candidate_id)
                     FROM context_feedback",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap_or((0, 0, 0, 0));
            let active_vetoes: i64 = conn
                .query_row(
                    "SELECT COUNT(DISTINCT f.candidate_id) \
                     FROM context_feedback f JOIN memories m ON m.id=f.candidate_id \
                     WHERE f.verified=1 AND f.outcome='contradicted' \
                       AND f.content_sha256=COALESCE(m.content_hash, '')",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            drop(conn);
            out["feedback"] = serde_json::json!({
                "verified_used": used,
                "verified_contradicted": contradicted,
                "advisory_total": advisory,
                "active_vetoes": active_vetoes,
                "distinct_candidates_with_feedback": distinct,
            });
        }
        {
            let conn = self.db.lock();
            let quarantine_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM memory_quarantine", [], |r| r.get(0))
                .unwrap_or(0);
            let link_edges: i64 = conn
                .query_row("SELECT COUNT(*) FROM links", [], |r| r.get(0))
                .unwrap_or(0);
            let dst_slugs = conn
                .prepare("SELECT DISTINCT dst_slug FROM links ORDER BY dst_slug LIMIT 10000")
                .and_then(|mut statement| {
                    statement
                        .query_map([], |row| row.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap_or_default();
            let recent_admitted = conn
                .prepare(
                    "SELECT admitted_hits FROM recall_log \
                     WHERE source='serve' AND query_chars>0 \
                       AND traffic_class='production' ORDER BY id DESC LIMIT 1000",
                )
                .and_then(|mut statement| {
                    statement
                        .query_map([], |row| row.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap_or_default();
            drop(conn);
            let active_ids = self
                .registry
                .read()
                .unwrap_or_else(|error| error.into_inner())
                .all()
                .iter()
                .map(|entry| entry.id.clone())
                .collect::<std::collections::HashSet<_>>();
            let active_leaf_slugs = active_ids
                .iter()
                .filter_map(|id| id.rsplit('/').next())
                .collect::<std::collections::HashSet<_>>();
            let resolvable_link_targets = dst_slugs
                .iter()
                .filter(|slug| {
                    active_ids.contains(*slug) || active_leaf_slugs.contains(slug.as_str())
                })
                .count() as i64;
            let mut link_inclusions = 0u64;
            let mut recalls_with_links = 0u64;
            for encoded in recent_admitted {
                let count = serde_json::from_str::<serde_json::Value>(&encoded)
                    .ok()
                    .and_then(|value| value.as_array().cloned())
                    .map(|hits| {
                        hits.iter()
                            .filter(|hit| {
                                hit.get("origin").and_then(|value| value.as_str()) == Some("link")
                            })
                            .count() as u64
                    })
                    .unwrap_or(0);
                if count > 0 {
                    recalls_with_links += 1;
                    link_inclusions += count;
                }
            }
            out["governance"] = serde_json::json!({
                "quarantined": quarantine_count,
                "contextual_enrichment": {
                    "status": "not_promoted",
                    "coverage": 0,
                    "reason": "production_corpus_eval_exceeded_runtime_bound"
                }
            });
            out["graph_recall"] = serde_json::json!({
                "edges": link_edges,
                "resolvable_targets": resolvable_link_targets,
                "link_inclusions": link_inclusions,
                "recalls_with_links": recalls_with_links,
                "delivery_window_recalls": 1000,
                "depth": 1,
                "lane_fraction_max": 0.2,
                "lane_slots_max": 8,
                "multi_hop": "not_promoted"
            });
        }
        let client_counts = self.db.client_recall_counts();
        let visibility_counts: std::collections::BTreeMap<String, u64> = {
            let conn = self.db.lock();
            conn.prepare(
                "SELECT client_visibility, COUNT(*) FROM recall_log \
                 WHERE source = 'serve' AND query_chars > 0 \
                   AND traffic_class = 'production' GROUP BY client_visibility",
            )
            .and_then(|mut st| {
                st.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
                })
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
        };
        let aq = self.db.attribution_quality();
        out["attribution"] = serde_json::json!({
            "client_counts": client_counts
                .into_iter()
                .map(|(c, n)| serde_json::json!({"client": c, "count": n}))
                .collect::<Vec<_>>(),
            "visibility_counts": visibility_counts
                .into_iter()
                .map(|(v, n)| serde_json::json!({"visibility": v, "count": n}))
                .collect::<Vec<_>>(),
            "quality": {
                "attributed_meaningful": aq.attributed_meaningful,
                "unknown_total_raw": aq.unknown_total_raw,
                "unknown_legacy_no_preview": aq.unknown_legacy_no_preview,
                "unknown_empty_query": aq.unknown_empty_query,
                "unknown_current_meaningful": aq.unknown_current_meaningful,
                "unknown_current_no_metadata": aq.unknown_current_no_metadata,
                "unknown_first_ts": aq.unknown_first_ts,
                "unknown_last_ts": aq.unknown_last_ts,
                "note": "primary recall/client metrics exclude source!=serve and query_chars=0; unknown_legacy_no_preview rows predate attribution/query_preview"
            }
        });
        out
    }

    pub(super) fn replay_memory_batch_on(
        conn: &rusqlite::Connection,
        batch_id: &str,
        request_sha256: &str,
    ) -> Result<Option<MemoryBatchReceipt>, MemoryBatchError> {
        let existing: Option<(String, i64)> = conn
            .query_row(
                "SELECT request_sha256, item_count FROM memory_batch_receipt WHERE batch_id=?1",
                rusqlite::params![batch_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        let Some((existing_sha256, item_count)) = existing else {
            return Ok(None);
        };
        if existing_sha256 != request_sha256 {
            return Err(MemoryBatchError::Conflict);
        }
        let mut statement = conn
            .prepare(
                "SELECT item_id, memory_id, artifact_family, producer, record_type
                   FROM memory_batch_item_receipt WHERE batch_id=?1 ORDER BY ordinal",
            )
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        let receipts: Vec<MemoryBatchItemReceipt> = statement
            .query_map(rusqlite::params![batch_id], |row| {
                Ok(MemoryBatchItemReceipt {
                    item_id: row.get(0)?,
                    memory_id: row.get(1)?,
                    status: "duplicate".into(),
                    artifact_family: row.get(2)?,
                    producer: row.get(3)?,
                    record_type: row.get(4)?,
                })
            })
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        if item_count < 0 || receipts.len() != item_count as usize {
            return Err(MemoryBatchError::Persist(
                "stored batch receipt is incomplete".into(),
            ));
        }
        Ok(Some(MemoryBatchReceipt {
            batch_id: batch_id.to_string(),
            inserted: 0,
            duplicates: receipts.len(),
            complete: true,
            receipts,
        }))
    }

    pub fn try_put_batch(
        &self,
        request: &MemoryBatchRequest,
    ) -> Result<MemoryBatchReceipt, MemoryBatchError> {
        if request.items.iter().any(claims_reserved_adapt_authority) {
            return Err(MemoryBatchError::Invalid(
                "reserved Adapt authority requires a verified native admission path".into(),
            ));
        }
        if request
            .items
            .iter()
            .any(|item| crate::memory_provenance::is_reserved_producer(&item.producer))
        {
            return Err(MemoryBatchError::Invalid(
                "the producer namespace `push:` is reserved for memory push".into(),
            ));
        }
        self.try_put_batch_inner(request, None)
    }

    pub(crate) fn try_put_verified_adapt_taste_manifest(
        &self,
        manifest: &rightkit_adapt::manifest::PreferenceManifestV1,
        trust: Option<&rightkit_adapt::proposal::SemanticAdjudicatorTrustStoreV1>,
    ) -> Result<MemoryBatchReceipt, MemoryBatchError> {
        if manifest.installation_id != self.installation_id() {
            return Err(MemoryBatchError::Invalid(format!(
                "verified Adapt Taste installation mismatch: expected {}, got {}",
                self.installation_id(),
                manifest.installation_id
            )));
        }
        rightkit_adapt::proposal::verify_final_manifest_adjudication_or_local(manifest, trust)
            .map_err(|error| {
                MemoryBatchError::Invalid(format!(
                    "verified Adapt Taste adjudication is invalid: {error}"
                ))
            })?;
        let accepted = rightkit_adapt::manifest::apply_plan(manifest)
            .map_err(|error| MemoryBatchError::Invalid(error.to_string()))?
            .into_iter()
            .collect::<HashSet<_>>();
        let items = manifest
            .records
            .iter()
            .filter(|record| accepted.contains(&record.id))
            .map(|record| {
                let sealed = rightkit_adapt::manifest::verify_manifest_record_seal(
                    record,
                    &manifest.canonical_pool_sha256,
                )
                .map_err(|error| {
                    MemoryBatchError::Invalid(format!(
                        "verified Adapt Taste record {} is invalid: {error}",
                        record.id
                    ))
                })?;
                Ok(MemoryBatchItem {
                    item_id: record.id.clone(),
                    name: record.id.clone(),
                    content: serde_json::to_string(record).map_err(|error| {
                        MemoryBatchError::Invalid(format!(
                            "verified Adapt Taste record {} cannot serialize: {error}",
                            record.id
                        ))
                    })?,
                    scope: record.scope.clone(),
                    tier: "Semantic".into(),
                    artifact_family: "adapt".into(),
                    producer: "adapt_native".into(),
                    record_type: "taste_preference".into(),
                    client: "membrane_adapt".into(),
                    session_id: manifest.batch_id.clone(),
                    turn_id: String::new(),
                    trace_id: manifest.manifest_sha256.clone(),
                    source_ids: record.source_ids.clone(),
                    lifecycle: MemoryLifecycleInputV1 {
                        authority: Some(taste_authority(sealed.authority_tier).into()),
                        influence_class: Some(taste_influence(sealed.influence_class).into()),
                        confidence: Some(record.confidence),
                        confidence_basis: Some("adapt_semantic_validation".into()),
                        ..Default::default()
                    },
                })
            })
            .collect::<Result<Vec<_>, MemoryBatchError>>()?;
        if items.is_empty() {
            if !self.writes_enabled {
                return Err(MemoryBatchError::Persist(
                    self.embedder_issue.clone().unwrap_or_else(|| {
                        "memory writes disabled because the configured embedder is unavailable"
                            .into()
                    }),
                ));
            }
            let request_sha256 = rightkit_adapt::canonical::sha256_canonical(&serde_json::json!({
                "batch_id": &manifest.batch_id,
                "manifest_sha256": &manifest.manifest_sha256,
                "canonical_pool_sha256": &manifest.canonical_pool_sha256,
            }));
            let updated_at = crate::time::now_iso();
            let mut conn = self.db.lock();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            if let Some(receipt) =
                Self::replay_memory_batch_on(&tx, &manifest.batch_id, &request_sha256)?
            {
                return Ok(receipt);
            }
            let current = self
                .taste_gate1_review_context_excluding_on(&tx, &BTreeMap::new())
                .map_err(MemoryBatchError::Persist)?;
            if current.canonical_pool_sha256() != manifest.canonical_pool_sha256 {
                return Err(MemoryBatchError::Invalid(format!(
                    "Taste canonical pool changed since review: expected {}, current {}",
                    manifest.canonical_pool_sha256,
                    current.canonical_pool_sha256()
                )));
            }
            tx.execute(
                "INSERT INTO memory_batch_receipt (batch_id, request_sha256, item_count, created_at)
                 VALUES (?1, ?2, 0, ?3)",
                rusqlite::params![&manifest.batch_id, request_sha256, updated_at],
            )
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            tx.commit()
                .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            return Ok(MemoryBatchReceipt {
                batch_id: manifest.batch_id.clone(),
                inserted: 0,
                duplicates: 0,
                complete: true,
                receipts: Vec::new(),
            });
        }
        let excluded_record_payloads = manifest
            .records
            .iter()
            .filter(|record| accepted.contains(&record.id))
            .map(|record| (record.id.clone(), record.payload_sha256.clone()))
            .collect();
        self.try_put_batch_inner(
            &MemoryBatchRequest {
                batch_id: manifest.batch_id.clone(),
                items,
            },
            Some(&TasteCanonicalPoolGuard {
                expected_sha256: manifest.canonical_pool_sha256.clone(),
                excluded_record_payloads,
            }),
        )
    }

    pub(crate) fn try_put_verified_adapt_insights(
        &self,
        issues: &[rightkit_adapt::insights::sealed_issue::SealedInsightIssueV1],
    ) -> Result<MemoryBatchReceipt, MemoryBatchError> {
        if issues.is_empty() {
            return Err(MemoryBatchError::Invalid(
                "verified Adapt Insights batch is empty".into(),
            ));
        }
        let mut ids = Vec::with_capacity(issues.len());
        for issue in issues {
            issue.verify().map_err(|error| {
                MemoryBatchError::Invalid(format!(
                    "verified Adapt Insight {} is invalid: {error:?}",
                    issue.issue_id
                ))
            })?;
            if issue.schema_version != rightkit_adapt::insights::sealed_issue::SEALED_ISSUE_SCHEMA
                || issue.contract != "InsightIssueV1"
                || issue.payload.record_kind != "insight_issue"
                || issue.payload.authority_class != "reference"
                || issue.payload.influence_class != "diagnostic_reference"
                || issue.state.receipts.is_empty()
            {
                return Err(MemoryBatchError::Invalid(format!(
                    "verified Adapt Insight {} claims non-reference authority",
                    issue.issue_id
                )));
            }
            ids.push(issue.issue_id.clone());
        }
        ids.sort();
        ids.dedup();
        if ids.len() != issues.len() {
            return Err(MemoryBatchError::Invalid(
                "duplicate verified Adapt Insight issue id".into(),
            ));
        }
        let batch_material = serde_json::to_value(&ids).map_err(|error| {
            MemoryBatchError::Invalid(format!("Insight ids serialize: {error}"))
        })?;
        let batch_id = format!(
            "{ADAPT_INSIGHTS_BATCH_PREFIX}{}",
            rightkit_adapt::canonical::sha256_canonical(&batch_material)
        );
        let items = issues
            .iter()
            .map(|issue| -> Result<MemoryBatchItem, MemoryBatchError> {
                let content = serde_json::to_string(issue).map_err(|error| {
                    MemoryBatchError::Invalid(format!("sealed Insight serializes: {error}"))
                })?;
                Ok(MemoryBatchItem {
                    item_id: issue.issue_id.clone(),
                    name: issue.issue_id.clone(),
                    content,
                    scope: issue
                        .payload
                        .applicability
                        .get("repos")
                        .and_then(|values| values.first())
                        .cloned()
                        .unwrap_or_else(|| "global".into()),
                    tier: "Semantic".into(),
                    artifact_family: "adapt".into(),
                    producer: "adapt_native".into(),
                    record_type: "insight_issue".into(),
                    client: "membrane_adapt".into(),
                    session_id: batch_id.clone(),
                    turn_id: String::new(),
                    trace_id: issue.payload_sha256.clone(),
                    source_ids: issue
                        .payload
                        .episode_refs
                        .iter()
                        .map(|reference| reference.episode_id.clone())
                        .collect(),
                    lifecycle: MemoryLifecycleInputV1 {
                        authority: Some("A5".into()),
                        influence_class: Some("reference".into()),
                        confidence: Some(issue.payload.confidence),
                        confidence_basis: Some(issue.payload.evidence_quality.as_str().into()),
                        ..Default::default()
                    },
                })
            })
            .collect::<Result<Vec<_>, MemoryBatchError>>()?;
        self.try_put_batch_inner(&MemoryBatchRequest { batch_id, items }, None)
    }
}
