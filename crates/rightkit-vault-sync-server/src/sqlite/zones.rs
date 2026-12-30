use super::*;

impl SqliteSyncStore {
    pub(super) async fn prepare_zone_impl(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        max_zones: u64,
        now_ms: i64,
    ) -> Result<PrepareZoneResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if let Some(reason) = check_caller_guard_tx(&tx, scope, caller)? {
            return Ok(match reason {
                CallerGuardRefusal::TokenRevoked => PrepareZoneResult::TokenRevoked,
                CallerGuardRefusal::EraseInProgress => PrepareZoneResult::EraseInProgress,
                CallerGuardRefusal::DeviceRevoked => PrepareZoneResult::DeviceRevoked,
                CallerGuardRefusal::DeviceTokenNeeded => PrepareZoneResult::DeviceTokenNeeded,
            });
        }

        let changed = tx
            .execute(
                "INSERT OR IGNORE INTO zones (app, account_id, zone, last_seq, floor_seq, created_at)
                 SELECT ?1, ?2, ?3, 0, 0, ?4
                 WHERE (SELECT COUNT(*) FROM zones WHERE app = ?1 AND account_id = ?2) < ?5",
                params![
                    scope.app(),
                    scope.account(),
                    zone,
                    now_ms,
                    to_sql_i64(max_zones)?,
                ],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let present: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
                params![scope.app(), scope.account(), zone],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if present.is_none() {
            Ok(PrepareZoneResult::ZoneLimit)
        } else if changed > 0 {
            Ok(PrepareZoneResult::Created)
        } else {
            Ok(PrepareZoneResult::AlreadyExists)
        }
    }

    pub(super) async fn fetch_zone_changes_impl(
        &self,
        scope: &Scope,
        zone: &str,
        since: u64,
        limit: usize,
    ) -> Result<Option<(ZoneInfo, Vec<StoredV1Record>)>> {
        let conn = self.lock_conn()?;
        let Some(info) = load_zone_info_conn(&conn, scope, zone)? else {
            return Ok(None);
        };
        let limit_i64 = to_sql_i64(u64::try_from(limit).map_err(|_| ServerError::Corrupt)?)?;
        let mut stmt = conn
            .prepare(
                "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
                 FROM records
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3 AND seq > ?4
                 ORDER BY seq ASC LIMIT ?5",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mapped = stmt
            .query_map(
                params![
                    scope.app(),
                    scope.account(),
                    zone,
                    to_sql_i64(since)?,
                    limit_i64,
                ],
                decode_v1_record_row,
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut out = Vec::new();
        for item in mapped {
            out.push(item.map_err(|e| ServerError::Storage(e.to_string()))??);
        }
        Ok(Some((info, out)))
    }

    pub(super) async fn fetch_zone_record_impl(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<Option<(ZoneInfo, Option<StoredV1Record>)>> {
        let conn = self.lock_conn()?;
        let Some(info) = load_zone_info_conn(&conn, scope, zone)? else {
            return Ok(None);
        };
        let row = conn
            .query_row(
                "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
                 FROM records
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3 AND name = ?4",
                params![scope.app(), scope.account(), zone, name],
                decode_v1_record_row,
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let record = match row {
            Some(r) => Some(r?),
            None => None,
        };
        Ok(Some((info, record)))
    }

    pub(super) async fn load_zone_save_prefetch_impl(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<ZoneSavePrefetch> {
        let conn = self.lock_conn()?;
        let info = load_zone_info_conn(&conn, scope, zone)?;
        let used_raw: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(size_bytes), 0) FROM records WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let used_bytes = from_sql_u64(used_raw)?;
        let existing = load_v1_records_by_names_conn(&conn, scope, zone, names)?;
        Ok(ZoneSavePrefetch {
            zone: info,
            used_bytes,
            existing,
        })
    }

    pub(super) async fn commit_zone_writes_impl(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        writes: &[PendingZoneWrite],
        now_ms: i64,
    ) -> Result<ZoneCommitResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if let Some(reason) = check_caller_guard_tx(&tx, scope, caller)? {
            return Ok(match reason {
                CallerGuardRefusal::TokenRevoked => ZoneCommitResult::TokenRevoked,
                CallerGuardRefusal::EraseInProgress => ZoneCommitResult::EraseInProgress,
                CallerGuardRefusal::DeviceRevoked => ZoneCommitResult::DeviceRevoked,
                CallerGuardRefusal::DeviceTokenNeeded => ZoneCommitResult::DeviceTokenNeeded,
            });
        }

        let zone_exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
                params![scope.app(), scope.account(), zone],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if zone_exists.is_none() {
            return Ok(ZoneCommitResult::ZoneMissing);
        }

        let mut outcomes = Vec::with_capacity(writes.len());
        for (idx, w) in writes.iter().enumerate() {
            let offset = to_sql_i64(
                u64::try_from(idx.saturating_add(1)).map_err(|_| ServerError::Corrupt)?,
            )?;
            let size_i64 = to_sql_i64(w.size_bytes)?;
            let enc_slice = w.enc.as_deref();
            let r2_ref = w.r2_key.as_deref();

            let row_opt: Option<(i64, i64)> = match w.policy {
                ZoneSavePolicy::Overwrite => tx
                    .query_row(
                        "INSERT INTO records (app, account_id, zone, name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, (SELECT last_seq FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3) + ?12, 1, ?6, ?7, ?8, ?9, ?10, ?11)
                         ON CONFLICT (app, account_id, zone, name) DO UPDATE SET
                           type = excluded.type, seq = excluded.seq, version = records.version + 1,
                           updated_at = excluded.updated_at, deleted_at = excluded.deleted_at, enc = excluded.enc,
                           r2_key = excluded.r2_key, size_bytes = excluded.size_bytes, compacted_at = NULL
                         RETURNING version, seq",
                        params![
                            scope.app(),
                            scope.account(),
                            zone,
                            w.name,
                            w.record_type,
                            w.updated_at,
                            w.deleted_at,
                            enc_slice,
                            r2_ref,
                            size_i64,
                            now_ms,
                            offset,
                        ],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
                ZoneSavePolicy::IfServerUnchanged => match w.expected_version {
                    None => tx
                        .query_row(
                            "INSERT INTO records (app, account_id, zone, name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, (SELECT last_seq FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3) + ?12, 1, ?6, ?7, ?8, ?9, ?10, ?11)
                             ON CONFLICT (app, account_id, zone, name) DO NOTHING
                             RETURNING version, seq",
                            params![
                                scope.app(),
                                scope.account(),
                                zone,
                                w.name,
                                w.record_type,
                                w.updated_at,
                                w.deleted_at,
                                enc_slice,
                                r2_ref,
                                size_i64,
                                now_ms,
                                offset,
                            ],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()
                        .map_err(|e| ServerError::Storage(e.to_string()))?,
                    Some(exp) => tx
                        .query_row(
                            "UPDATE records SET type = ?5,
                               seq = (SELECT last_seq FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3) + ?12,
                               version = version + 1, updated_at = ?6, deleted_at = ?7,
                               enc = ?8, r2_key = ?9, size_bytes = ?10, compacted_at = NULL
                             WHERE app = ?1 AND account_id = ?2 AND zone = ?3 AND name = ?4 AND version = ?11
                             RETURNING version, seq",
                            params![
                                scope.app(),
                                scope.account(),
                                zone,
                                w.name,
                                w.record_type,
                                w.updated_at,
                                w.deleted_at,
                                enc_slice,
                                r2_ref,
                                size_i64,
                                to_sql_i64(exp)?,
                                offset,
                            ],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()
                        .map_err(|e| ServerError::Storage(e.to_string()))?,
                },
            };

            match row_opt {
                Some((ver, seq)) => outcomes.push(ZoneWriteOutcome::Saved {
                    version: from_sql_u64(ver)?,
                    seq: from_sql_u64(seq)?,
                }),
                None => outcomes.push(ZoneWriteOutcome::Lost),
            }
        }

        if !writes.is_empty() {
            let bump = to_sql_i64(u64::try_from(writes.len()).map_err(|_| ServerError::Corrupt)?)?;
            tx.execute(
                "UPDATE zones SET last_seq = last_seq + ?4 WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
                params![scope.app(), scope.account(), zone, bump],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        }

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(ZoneCommitResult::Committed(outcomes))
    }

    pub(super) async fn load_zone_records_by_names_impl(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<BTreeMap<String, StoredV1Record>> {
        let conn = self.lock_conn()?;
        load_v1_records_by_names_conn(&conn, scope, zone, names)
    }
}
