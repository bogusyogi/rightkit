use super::*;

#[async_trait(?Send)]
impl SyncStore for SqliteSyncStore {
    fn file_ledger(&self) -> &dyn FileLedger {
        self
    }

    async fn load_roster(&self, scope: &Scope) -> Result<Option<Roster>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT seq, entry FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq ASC LIMIT ?3",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let limit = i64::try_from(MAX_ROSTER_ENTRIES)
            .map_err(|_| ServerError::Corrupt)?
            .saturating_add(1);
        let mut rows = stmt
            .query(params![scope.app(), scope.account(), limit])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut roster: Option<Roster> = None;
        let mut count = 0usize;
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            count = count.saturating_add(1);
            if count > MAX_ROSTER_ENTRIES {
                return Err(ServerError::Corrupt);
            }
            let seq = from_sql_u64(
                row.get::<_, i64>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let raw = row
                .get::<_, String>(1)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let entry: RosterEntry =
                serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
            if entry.seq != seq {
                return Err(ServerError::Corrupt);
            }
            let current =
                roster.get_or_insert_with(|| Roster::new(scope.account(), entry.device.clone()));
            current.apply(&entry).map_err(|_| ServerError::Corrupt)?;
        }
        Ok(roster)
    }

    async fn load_admission_snapshot(
        &self,
        scope: &Scope,
        caller_device: Option<&DeviceId>,
        check_owner: bool,
        rate_window_start: i64,
        rate_cost: u64,
    ) -> Result<AdmissionSnapshot> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let erased_at: Option<i64> = tx
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let erase_pending_count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                params![acct_key],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let erase_pending = erase_pending_count > 0;

        let rate_count_i64: i64 = tx
            .query_row(
                "INSERT INTO rate_limits (app, account_id, window_start, count)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (app, account_id, window_start) DO UPDATE SET count = count + excluded.count
                 RETURNING count",
                params![scope.app(), scope.account(), rate_window_start, to_sql_i64(rate_cost)?],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let rate_count = from_sql_u64(rate_count_i64)?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let dev_param = caller_device.map_or("", DeviceId::as_str);
        let (known, active): (i64, i64) = tx
            .query_row(
                "SELECT COUNT(*) AS known,
                        COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0) AS active
                 FROM v2_devices WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account(), dev_param],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let owner = if check_owner {
            tx.query_row(
                "SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        } else {
            None
        };

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let caller_device_state = caller_device.map(|_| {
            if active > 0 {
                CallerDeviceState::Active
            } else {
                CallerDeviceState::RevokedOrUnknown
            }
        });

        Ok(AdmissionSnapshot {
            owner,
            erased_at,
            erase_pending,
            has_any_device: known > 0,
            caller_device_state,
            rate_count,
        })
    }

    async fn bump_throttle(&self, scope_name: &str, key: &str, window_start: i64) -> Result<u64> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "INSERT INTO v2_throttle (scope, key, window_start, count) VALUES (?1, ?2, ?3, 1)
                 ON CONFLICT (scope, key, window_start) DO UPDATE SET count = count + 1
                 RETURNING count",
                params![scope_name, key, window_start],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        from_sql_u64(count)
    }

    async fn claim_owner(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
        hash: &Hash,
        entry_json: &str,
        now_ms: i64,
    ) -> Result<ClaimOwnerResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let hash_hex = encode_hash_hex(hash);
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let sign_key_hex = encode_hash_hex(&entry.sign_key);

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let owner_inserted: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_deployment_owner (singleton, app, account_id, root_device, claimed_at)
                 SELECT 1, ?1, ?2, ?3, ?4
                 WHERE NOT EXISTS (SELECT 1 FROM v2_deployment_owner WHERE singleton = 1)
                   AND NOT EXISTS (SELECT 1 FROM v2_roster)
                   AND NOT EXISTS (SELECT 1 FROM v2_devices)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?5 AND window_start = 0)
                 ON CONFLICT (singleton) DO NOTHING
                 RETURNING singleton",
                params![scope.app(), scope.account(), entry.device.as_str(), now_ms, acct_key],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if owner_inserted.is_none() {
            return Ok(ClaimOwnerResult::AlreadyClaimed);
        }

        let roster_inserted: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                 VALUES (?1, ?2, 1, ?3, ?4, 'Enroll', ?5, ?5, 0, ?6, ?7)
                 ON CONFLICT DO NOTHING
                 RETURNING seq",
                params![
                    scope.app(),
                    scope.account(),
                    hash_hex,
                    zero_hex,
                    entry.device.as_str(),
                    entry_json,
                    now_ms,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let device_inserted: Option<String> = tx
            .query_row(
                "INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq)
                 VALUES (?1, ?2, ?3, ?4, 1)
                 ON CONFLICT (app, account_id, device) DO NOTHING
                 RETURNING device",
                params![
                    scope.app(),
                    scope.account(),
                    entry.device.as_str(),
                    sign_key_hex
                ],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if roster_inserted.is_none() || device_inserted.is_none() {
            return Ok(ClaimOwnerResult::AlreadyClaimed);
        }

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(ClaimOwnerResult::Claimed)
    }

    async fn list_roster_page(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<RosterPage> {
        let conn = self.lock_conn()?;
        let head_row: Option<(i64, String)> = conn
            .query_row(
                "SELECT seq, hash FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1",
                params![scope.app(), scope.account()],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let (head_seq, head_hash) = match head_row {
            Some((seq, hash_hex)) => {
                let s = from_sql_u64(seq)?;
                if s > u64::try_from(MAX_ROSTER_ENTRIES).map_err(|_| ServerError::Corrupt)? {
                    return Err(ServerError::Corrupt);
                }
                (s, decode_hash_hex(&hash_hex)?)
            }
            None => (0, ZERO_HASH),
        };

        let fetch_limit =
            i64::try_from(limit.saturating_add(1)).map_err(|_| ServerError::Corrupt)?;
        let mut stmt = conn
            .prepare(
                "SELECT entry FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 AND seq > ?3 ORDER BY seq ASC LIMIT ?4",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![
                scope.app(),
                scope.account(),
                to_sql_i64(after)?,
                fetch_limit,
            ])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut raw_entries = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            raw_entries.push(
                row.get::<_, String>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            );
        }
        let more = raw_entries.len() > limit;
        let mut entries = Vec::with_capacity(raw_entries.len().min(limit));
        for raw in raw_entries.into_iter().take(limit) {
            let val: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
            entries.push(val);
        }
        Ok(RosterPage {
            entries,
            head_seq,
            head_hash,
            more,
        })
    }

    async fn load_roster_append_snapshot(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
    ) -> Result<RosterAppendSnapshot> {
        let conn = self.lock_conn()?;
        let head = match conn
            .query_row(
                "SELECT seq, hash, log_seq FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1",
                params![scope.app(), scope.account()],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            Some((seq, hash_hex, log_seq)) => RosterHead {
                seq: from_sql_u64(seq)?,
                hash: decode_hash_hex(&hash_hex)?,
                log_seq: from_sql_u64(log_seq)?,
            },
            None => RosterHead::default(),
        };

        let hash_at_seq = conn
            .query_row(
                "SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(entry.seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
            .as_deref()
            .map(decode_hash_hex)
            .transpose()?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let mut devices = BTreeMap::new();
        {
            let mut dev_stmt = conn
                .prepare(
                    "SELECT device, sign_key, revoked_seq, ck_seq FROM v2_devices
                     WHERE app = ?1 AND account_id = ?2 AND (device = ?3 OR device = ?4)",
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let mut rows = dev_stmt
                .query(params![
                    scope.app(),
                    scope.account(),
                    entry.signer.as_str(),
                    entry.device.as_str(),
                ])
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            while let Some(row) = rows
                .next()
                .map_err(|e| ServerError::Storage(e.to_string()))?
            {
                let dev_str = row
                    .get::<_, String>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let sign_key_hex = row
                    .get::<_, String>(1)
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let revoked_seq = row
                    .get::<_, Option<i64>>(2)
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let ck_seq = from_sql_u64(
                    row.get::<_, i64>(3)
                        .map_err(|e| ServerError::Storage(e.to_string()))?,
                )?;
                let dev = DeviceId::parse(&dev_str).map_err(|_| ServerError::Corrupt)?;
                devices.insert(
                    dev,
                    DeviceRecord {
                        sign_key: decode_hash_hex(&sign_key_hex)?,
                        revoked: revoked_seq.is_some(),
                        ck_seq,
                    },
                );
            }
        }

        let log_link_at_seq = if entry.log_seq == 0 {
            Some(ZERO_HASH)
        } else {
            conn.query_row(
                "SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(entry.log_seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
            .as_deref()
            .map(decode_hash_hex)
            .transpose()?
        };

        let active_i64: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND revoked_seq IS NULL",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let active_device_count = from_sql_u64(active_i64)?;

        let mut key_reused = false;
        if entry.action == Action::Enroll {
            let mut enroll_stmt = conn
                .prepare(
                    "SELECT entry FROM v2_roster
                     WHERE app = ?1 AND account_id = ?2 AND action = 'Enroll'",
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let mut enroll_rows = enroll_stmt
                .query(params![scope.app(), scope.account()])
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            while let Some(row) = enroll_rows
                .next()
                .map_err(|e| ServerError::Storage(e.to_string()))?
            {
                let raw = row
                    .get::<_, String>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let existing: RosterEntry =
                    serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
                // A signing key and an encryption key are different types now, so only like can match.
                if existing.sign_key == entry.sign_key || existing.enc_key == entry.enc_key {
                    key_reused = true;
                    break;
                }
            }
        }

        Ok(RosterAppendSnapshot {
            head,
            hash_at_seq,
            devices,
            log_link_at_seq,
            active_device_count,
            key_reused,
        })
    }

    async fn append_roster_entry(
        &self,
        scope: &Scope,
        write_guard: RosterWriteGuard<'_>,
        entry: &RosterEntry,
        hash: &Hash,
        entry_json: &str,
        now_ms: i64,
    ) -> Result<AppendRosterResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let hash_hex = encode_hash_hex(hash);
        let prev_hex = encode_hash_hex(&entry.prev_hash);
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let action_str = match entry.action {
            Action::Enroll => "Enroll",
            Action::Revoke => "Revoke",
        };
        let seq_i64 = to_sql_i64(entry.seq)?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let inserted: Option<i64> = match write_guard {
            RosterWriteGuard::Caller(caller) => {
                let dev_opt = caller.device.map(DeviceId::as_str);
                tx.query_row(
                    "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
                     WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2)
                       AND ?5 = COALESCE((SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
                       AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?13)
                       AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?14 AND window_start = 0)
                       AND ((?15 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?15 AND revoked_seq IS NULL))
                         OR (?15 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2)))
                     ON CONFLICT DO NOTHING
                     RETURNING seq",
                    params![
                        scope.app(),
                        scope.account(),
                        seq_i64,
                        hash_hex,
                        prev_hex,
                        action_str,
                        entry.device.as_str(),
                        entry.signer.as_str(),
                        to_sql_i64(entry.log_seq)?,
                        entry_json,
                        now_ms,
                        zero_hex,
                        caller.erase_cutoff_ms,
                        acct_key,
                        dev_opt,
                    ],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?
            }
            RosterWriteGuard::Recovery { generation } => tx
                .query_row(
                    "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
                     WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2)
                       AND ?5 = COALESCE((SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
                       AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?13 AND window_start = 0)
                       AND EXISTS (SELECT 1 FROM v2_recovery WHERE app = ?1 AND account_id = ?2 AND generation = ?14 AND state = 'claimed')
                     ON CONFLICT DO NOTHING
                     RETURNING seq",
                    params![
                        scope.app(),
                        scope.account(),
                        seq_i64,
                        hash_hex,
                        prev_hex,
                        action_str,
                        entry.device.as_str(),
                        entry.signer.as_str(),
                        to_sql_i64(entry.log_seq)?,
                        entry_json,
                        now_ms,
                        zero_hex,
                        acct_key,
                        to_sql_i64(generation)?,
                    ],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?,
        };

        if inserted.is_none() {
            match write_guard {
                RosterWriteGuard::Caller(caller) => {
                    let erased_at: Option<i64> = tx
                        .query_row(
                            "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                            params![scope.app(), scope.account()],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if erased_at.is_some_and(|t| t >= caller.erase_cutoff_ms) {
                        return Ok(AppendRosterResult::TokenRevoked);
                    }
                    let pending: i64 = tx
                        .query_row(
                            "SELECT COUNT(*) FROM v2_throttle
                             WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                            params![acct_key],
                            |r| r.get::<_, i64>(0),
                        )
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if pending > 0 {
                        return Ok(AppendRosterResult::EraseInProgress);
                    }
                    let dev_param = caller.device.map_or("", DeviceId::as_str);
                    let (known, active): (i64, i64) = tx
                        .query_row(
                            "SELECT COUNT(*),
                                    COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0)
                             FROM v2_devices WHERE app = ?1 AND account_id = ?2",
                            params![scope.app(), scope.account(), dev_param],
                            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                        )
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if caller.device.is_some() && active == 0 {
                        return Ok(AppendRosterResult::DeviceRevoked);
                    }
                    if caller.device.is_none() && known > 0 {
                        return Ok(AppendRosterResult::DeviceTokenNeeded);
                    }
                }
                RosterWriteGuard::Recovery { generation } => {
                    let pending: i64 = tx
                        .query_row(
                            "SELECT COUNT(*) FROM v2_throttle
                             WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                            params![acct_key],
                            |r| r.get::<_, i64>(0),
                        )
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if pending > 0 {
                        return Ok(AppendRosterResult::EraseInProgress);
                    }
                    let claimed: i64 = tx
                        .query_row(
                            "SELECT COUNT(*) FROM v2_recovery
                             WHERE app = ?1 AND account_id = ?2 AND generation = ?3 AND state = 'claimed'",
                            params![scope.app(), scope.account(), to_sql_i64(generation)?],
                            |r| r.get::<_, i64>(0),
                        )
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if claimed == 0 {
                        return Ok(AppendRosterResult::RecoveryNotClaimed);
                    }
                }
            }
            let existing: Option<String> = tx
                .query_row(
                    "SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                    params![scope.app(), scope.account(), seq_i64],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if existing.as_deref() == Some(hash_hex.as_str()) {
                return Ok(AppendRosterResult::AlreadyPresent {
                    head_seq: entry.seq,
                    head_hash: *hash,
                });
            }
            return Ok(AppendRosterResult::SeqTaken);
        }

        match entry.action {
            Action::Enroll => {
                let sign_key_hex = encode_hash_hex(&entry.sign_key);
                tx.execute(
                    "INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (app, account_id, device) DO NOTHING",
                    params![
                        scope.app(),
                        scope.account(),
                        entry.device.as_str(),
                        sign_key_hex,
                        seq_i64,
                    ],
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            }
            Action::Revoke => {
                tx.execute(
                    "UPDATE v2_devices SET revoked_seq = ?4, revoked_at = ?5
                     WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NULL",
                    params![
                        scope.app(),
                        scope.account(),
                        entry.device.as_str(),
                        seq_i64,
                        now_ms,
                    ],
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            }
        }

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(AppendRosterResult::Appended)
    }

    async fn store_device_challenge(
        &self,
        scope: &Scope,
        challenge_hex: &str,
        device: &DeviceId,
        created_at: i64,
        expires_at: i64,
    ) -> Result<()> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE kind = 'device' AND expires_at <= ?1",
            params![created_at],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        tx.execute(
            "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
             SELECT ?1, 'device', ?2, ?3, ?4, 0, ?5, ?6
             WHERE NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)",
            params![
                challenge_hex,
                scope.app(),
                scope.account(),
                device.as_str(),
                created_at,
                expires_at,
                acct_key,
            ],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn consume_device_challenge(
        &self,
        scope: &Scope,
        challenge_hex: &str,
        device: &DeviceId,
        now_ms: i64,
        check_owner: bool,
    ) -> Result<DeviceSessionLookup> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let expires_at: Option<i64> = tx
            .query_row(
                "DELETE FROM v2_recovery_tokens
                 WHERE id = ?1 AND kind = 'device' AND app = ?2 AND account_id = ?3
                   AND lookup = ?4 AND expires_at > ?5
                 RETURNING expires_at",
                params![
                    challenge_hex,
                    scope.app(),
                    scope.account(),
                    device.as_str(),
                    now_ms,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let sign_key_hex: Option<String> = tx
            .query_row(
                "SELECT sign_key FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NULL",
                params![scope.app(), scope.account(), device.as_str()],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let active_sign_key = sign_key_hex.as_deref().map(decode_hash_hex).transpose()?;

        let owner = if check_owner {
            tx.query_row(
                "SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        } else {
            None
        };

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(DeviceSessionLookup {
            expires_at,
            active_sign_key,
            owner,
        })
    }

    async fn load_log_snapshot(
        &self,
        scope: &Scope,
        candidate_op_ids: &[String],
    ) -> Result<LogSnapshot> {
        let conn = self.lock_conn()?;
        let head = Self::read_head_locked(&conn, scope)?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let limit = i64::try_from(MAX_ROSTER_ENTRIES)
            .map_err(|_| ServerError::Corrupt)?
            .saturating_add(1);
        let mut dev_stmt = conn
            .prepare(
                "SELECT device, sign_key, revoked_seq, ck_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 LIMIT ?3",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut dev_rows = dev_stmt
            .query(params![scope.app(), scope.account(), limit])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut devices = BTreeMap::new();
        let mut count = 0usize;
        while let Some(row) = dev_rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            count = count.saturating_add(1);
            if count > MAX_ROSTER_ENTRIES {
                return Err(ServerError::Corrupt);
            }
            let dev_str = row
                .get::<_, String>(0)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let sign_key_hex = row
                .get::<_, String>(1)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let revoked_seq = row
                .get::<_, Option<i64>>(2)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ck_seq = from_sql_u64(
                row.get::<_, i64>(3)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let dev = DeviceId::parse(&dev_str).map_err(|_| ServerError::Corrupt)?;
            let sign_key = decode_hash_hex(&sign_key_hex)?;
            devices.insert(
                dev,
                DeviceRecord {
                    sign_key,
                    revoked: revoked_seq.is_some(),
                    ck_seq,
                },
            );
        }

        let mut existing_ops = BTreeMap::new();
        if !candidate_op_ids.is_empty() {
            let mut op_stmt = conn
                .prepare(
                    "SELECT seq, link FROM v2_log
                     WHERE app = ?1 AND account_id = ?2 AND op_id = ?3",
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            for op_id in candidate_op_ids {
                if let Some((seq, link_hex)) = op_stmt
                    .query_row(params![scope.app(), scope.account(), op_id], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                    })
                    .optional()
                    .map_err(|e| ServerError::Storage(e.to_string()))?
                {
                    existing_ops.insert(
                        op_id.clone(),
                        (from_sql_u64(seq)?, decode_hash_hex(&link_hex)?),
                    );
                }
            }
        }

        drop(dev_rows);
        drop(dev_stmt);
        let freed_bytes = from_sql_u64(
            conn.query_row(
                compaction_sql::FREED_BYTES,
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?,
        )?;

        Ok(LogSnapshot {
            freed_bytes,
            compaction_tried: false,
            appended: false,
            defer_rest: false,
            head,
            devices,
            existing_ops,
        })
    }

    async fn load_log_head(&self, scope: &Scope) -> Result<LogHead> {
        let conn = self.lock_conn()?;
        Self::read_head_locked(&conn, scope)
    }

    async fn load_floors(&self, scope: &Scope) -> Result<BTreeMap<DeviceId, u64>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT device, ck_seq FROM v2_devices WHERE app = ?1 AND account_id = ?2")
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![scope.app(), scope.account()])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut floors = BTreeMap::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            let dev_str = row
                .get::<_, String>(0)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ck_seq = from_sql_u64(
                row.get::<_, i64>(1)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let dev = DeviceId::parse(&dev_str).map_err(|_| ServerError::Corrupt)?;
            floors.insert(dev, ck_seq);
        }
        Ok(floors)
    }

    async fn load_link_at(&self, scope: &Scope, seq: u64) -> Result<Option<Hash>> {
        if seq == 0 {
            return Ok(Some(ZERO_HASH));
        }
        let conn = self.lock_conn()?;
        let hex = conn
            .query_row(
                "SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        hex.as_deref().map(decode_hash_hex).transpose()
    }

    async fn find_op_by_id(&self, scope: &Scope, op_id: &str) -> Result<Option<(u64, Hash)>> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT seq, link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND op_id = ?3",
                params![scope.app(), scope.account(), op_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match row {
            Some((seq, link_hex)) => Ok(Some((from_sql_u64(seq)?, decode_hash_hex(&link_hex)?))),
            None => Ok(None),
        }
    }

    async fn append_log_row(&self, scope: &Scope, row: &NewLogRow) -> Result<AppendRowResult> {
        let conn = self.lock_conn()?;
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let link_hex = encode_hash_hex(&row.link);
        let prev_hex = encode_hash_hex(&row.prev_link);
        let ct: Option<&[u8]> = if row.ciphertext.is_empty() {
            None
        } else {
            Some(row.ciphertext.as_slice())
        };

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let inserted = conn
            .query_row(
                "INSERT INTO v2_log (app, account_id, seq, op_id, link, prev_link, device, size_bytes, bytes_cum, op, ciphertext, created_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                        COALESCE((SELECT bytes_cum FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), 0) + ?8,
                        ?9, ?10, ?11
                 WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_log WHERE app = ?1 AND account_id = ?2)
                   AND ?6 = COALESCE((SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
                   AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?7 AND revoked_seq IS NULL)
                   AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?13)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?14 AND window_start = 0)
                 ON CONFLICT DO NOTHING
                 RETURNING seq",
                params![
                    scope.app(),
                    scope.account(),
                    to_sql_i64(row.seq)?,
                    row.op_id,
                    link_hex,
                    prev_hex,
                    row.device.as_str(),
                    to_sql_i64(row.size_bytes)?,
                    row.op_meta_json,
                    ct,
                    row.created_at,
                    zero_hex,
                    row.erase_cutoff_ms,
                    acct_key,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if inserted.is_some() {
            return Ok(AppendRowResult::Accepted);
        }

        // Resolve why the conditional insert did not land: erase, duplicate op_id, revoked device, or concurrent writer.
        let erased_at: Option<i64> = conn
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if erased_at.is_some_and(|t| t >= row.erase_cutoff_ms) {
            return Ok(AppendRowResult::TokenRevoked);
        }
        let pending: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                params![acct_key],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if pending > 0 {
            return Ok(AppendRowResult::EraseInProgress);
        }
        let dup = conn
            .query_row(
                "SELECT seq, link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND op_id = ?3",
                params![scope.app(), scope.account(), row.op_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if let Some((seq, link_str)) = dup {
            return Ok(AppendRowResult::Duplicate {
                server_seq: from_sql_u64(seq)?,
                link: decode_hash_hex(&link_str)?,
            });
        }

        let revoked: Option<i64> = conn
            .query_row(
                "SELECT revoked_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NOT NULL",
                params![scope.app(), scope.account(), row.device.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if revoked.is_some() {
            return Ok(AppendRowResult::DeviceRevoked);
        }

        let head = Self::read_head_locked(&conn, scope)?;
        Ok(AppendRowResult::ChainMismatch { head })
    }

    async fn read_log_page(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<Vec<StoredLogRow>> {
        let conn = self.lock_conn()?;
        let limit_i64 = i64::try_from(limit).map_err(|_| ServerError::Corrupt)?;
        let mut stmt = conn
            .prepare(
                "SELECT seq, op, ciphertext FROM v2_log
                 WHERE app = ?1 AND account_id = ?2 AND seq > ?3 ORDER BY seq ASC LIMIT ?4",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![
                scope.app(),
                scope.account(),
                to_sql_i64(after)?,
                limit_i64,
            ])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut out = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            let seq = from_sql_u64(
                row.get::<_, i64>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let op_json = row
                .get::<_, String>(1)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ct = row
                .get::<_, Option<Vec<u8>>>(2)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let op = decode_stored_op(&op_json, ct)?;
            out.push(StoredLogRow { seq, op });
        }
        Ok(out)
    }

    async fn load_erased_at(&self, scope: &Scope) -> Result<Option<i64>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))
    }

    async fn has_any_device(&self, scope: &Scope) -> Result<bool> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_devices WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(count > 0)
    }

    async fn load_deployment_owner(&self) -> Result<Option<(String, String)>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))
    }

    async fn load_or_create_jwt_secret(&self, candidate: &str, now_ms: i64) -> Result<String> {
        if candidate.len() < 32 {
            return Err(ServerError::Encoding(
                "candidate SYNC_JWT_SECRET must be at least 32 characters".to_owned(),
            ));
        }
        let conn = self.lock_conn()?;
        if let Some(existing) = conn
            .query_row(
                "SELECT jwt_secret FROM v2_deployment_secrets WHERE singleton = 1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            return Ok(existing);
        }
        conn.execute(
            "INSERT INTO v2_deployment_secrets (singleton, jwt_secret, created_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT (singleton) DO NOTHING",
            params![candidate, now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        conn.query_row(
            "SELECT jwt_secret FROM v2_deployment_secrets WHERE singleton = 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .map_err(|e| ServerError::Storage(e.to_string()))
    }

    async fn load_checkpoint_prefetch(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
    ) -> Result<CheckpointPrefetch> {
        self.load_checkpoint_prefetch_impl(scope, cp).await
    }

    async fn put_checkpoint(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
        body_json: &str,
        erase_cutoff_ms: i64,
        now_ms: i64,
    ) -> Result<PutCheckpointResult> {
        self.put_checkpoint_impl(scope, cp, body_json, erase_cutoff_ms, now_ms)
            .await
    }

    async fn list_checkpoints(&self, scope: &Scope) -> Result<Vec<StoredCheckpointRow>> {
        self.list_checkpoints_impl(scope).await
    }

    async fn open_pair_slot(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        slot: &str,
        secret_hash: &Hash,
        now_ms: i64,
        expires_at: i64,
    ) -> Result<OpenPairSlotResult> {
        self.open_pair_slot_impl(scope, caller, slot, secret_hash, now_ms, expires_at)
            .await
    }

    async fn get_pair_slot(&self, slot: &str) -> Result<Option<PairSlotRow>> {
        let conn = self.lock_conn()?;
        Self::read_pair_slot_locked(&conn, slot)
    }

    async fn post_pair_message(
        &self,
        input: PostPairMessageInput<'_>,
    ) -> Result<PostPairMessageResult> {
        self.post_pair_message_impl(input).await
    }

    async fn get_pair_slot_and_messages(
        &self,
        slot: &str,
        after: u64,
        limit: u64,
    ) -> Result<(Option<PairSlotRow>, Vec<PairMessageRow>)> {
        self.get_pair_slot_and_messages_impl(slot, after, limit)
            .await
    }

    async fn shorten_pair_slot_expiry(&self, slot: &str, new_expires_at: i64) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE v2_pair_slots SET expires_at = ?2 WHERE slot = ?1 AND expires_at > ?2",
            params![slot, new_expires_at],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn delete_pair_slot(&self, slot: &str) -> Result<()> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_messages WHERE slot = ?1",
            params![slot],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute("DELETE FROM v2_pair_slots WHERE slot = ?1", params![slot])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        let conn = self.lock_conn()?;
        let key = format!("{}|{}", scope.app(), scope.account());
        let strikes: i64 = conn
            .query_row(
                "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
                 VALUES ('rec_lock', ?1, 0, ?2, 1, 0)
                 ON CONFLICT (scope, key, window_start)
                 DO UPDATE SET count = excluded.count, strikes = v2_throttle.strikes + 1, until = 0
                 RETURNING strikes",
                params![key, now_ms],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        from_sql_u64(strikes)
    }

    async fn store_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        created_at: i64,
        expires_at: i64,
    ) -> Result<Option<String>> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE kind = ?1 AND expires_at <= ?2",
            params![kind, created_at],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        tx.execute(
            "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
             SELECT ?1, ?2, ?3, ?4, ?5, 0, ?6, ?7
             WHERE NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?8 AND window_start = 0)",
            params![
                challenge_hex,
                kind,
                scope.app(),
                scope.account(),
                lookup,
                created_at,
                expires_at,
                acct_key,
            ],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let webauthn: Option<String> = tx
            .query_row(
                "SELECT webauthn FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(webauthn)
    }

    async fn consume_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        now_ms: i64,
    ) -> Result<Option<RecoveryChallengeConsumed>> {
        self.consume_recovery_challenge_impl(scope, kind, challenge_hex, lookup, now_ms)
            .await
    }

    async fn update_recovery_webauthn(&self, scope: &Scope, webauthn_json: &str) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE v2_recovery SET webauthn = ?3 WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account(), webauthn_json],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn store_recovery_session(
        &self,
        scope: &Scope,
        token_hash_hex: &str,
        generation: u64,
        now_ms: i64,
        expires_at: i64,
    ) -> Result<bool> {
        self.store_recovery_session_impl(scope, token_hash_hex, generation, now_ms, expires_at)
            .await
    }

    async fn lookup_recovery_session(
        &self,
        app: &str,
        token_hash_hex: &str,
        now_ms: i64,
    ) -> Result<Option<RecoverySessionRow>> {
        let conn = self.lock_conn()?;
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT account_id, generation FROM v2_recovery_tokens
                 WHERE id = ?1 AND kind = 'session' AND app = ?2 AND expires_at > ?3",
                params![token_hash_hex, app, now_ms],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match row {
            Some((account_id, generation)) => Ok(Some(RecoverySessionRow {
                account_id,
                generation: from_sql_u64(generation)?,
            })),
            None => Ok(None),
        }
    }

    async fn load_recovery_bundle(&self, scope: &Scope) -> Result<RecoveryBundleData> {
        let conn = self.lock_conn()?;
        let row = Self::read_recovery_row_locked(&conn, scope)?;
        let limit = i64::try_from(MAX_ROSTER_ENTRIES).map_err(|_| ServerError::Corrupt)?;
        let mut stmt = conn
            .prepare(
                "SELECT entry FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq ASC LIMIT ?3",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![scope.app(), scope.account(), limit])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut roster_entries = Vec::new();
        while let Some(r) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            roster_entries.push(
                r.get::<_, String>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            );
        }
        Ok(RecoveryBundleData {
            row,
            roster_entries,
        })
    }

    async fn load_recovery_row(&self, scope: &Scope) -> Result<Option<RecoveryRow>> {
        let conn = self.lock_conn()?;
        Self::read_recovery_row_locked(&conn, scope)
    }

    async fn claim_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        now_ms: i64,
    ) -> Result<bool> {
        let conn = self.lock_conn()?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let claimed: Option<i64> = conn
            .query_row(
                "UPDATE v2_recovery SET state = 'claimed', claimed_at = ?3
                 WHERE app = ?1 AND account_id = ?2 AND generation = ?4 AND state = 'active'
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?5 AND window_start = 0)
                 RETURNING generation",
                params![
                    scope.app(),
                    scope.account(),
                    now_ms,
                    to_sql_i64(generation)?,
                    acct_key,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(claimed.is_some())
    }

    async fn release_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        claimed_at: i64,
    ) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE v2_recovery SET state = 'active', claimed_at = NULL
             WHERE app = ?1 AND account_id = ?2 AND generation = ?3
               AND state = 'claimed' AND claimed_at = ?4",
            params![
                scope.app(),
                scope.account(),
                to_sql_i64(generation)?,
                claimed_at,
            ],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn complete_recovery_enroll(
        &self,
        scope: &Scope,
        input: CompleteRecoveryEnrollInput<'_>,
    ) -> Result<u64> {
        self.complete_recovery_enroll_impl(scope, input).await
    }

    async fn register_recovery(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        input: RegisterRecoveryInput<'_>,
    ) -> Result<RegisterRecoveryResult> {
        self.register_recovery_impl(scope, caller, input).await
    }

    async fn load_erase_state(&self, scope: &Scope) -> Result<EraseState> {
        let conn = self.lock_conn()?;
        let erased_at: Option<i64> = conn
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let pending: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                params![acct_key],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(EraseState {
            erased_at,
            erase_pending: pending > 0,
        })
    }

    async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "INSERT INTO erased_accounts (app, account_id, erased_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (app, account_id) DO UPDATE SET erased_at = MAX(erased_at, excluded.erased_at)",
            params![scope.app(), scope.account(), now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let erase_gen_i64: i64 = tx
            .query_row(
                "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
                 VALUES ('erase_pending', ?1, 0, ?2, 1, 0)
                 ON CONFLICT (scope, key, window_start)
                 DO UPDATE SET count = MAX(count, excluded.count), strikes = v2_throttle.strikes + 1
                 RETURNING strikes",
                params![acct_key, now_ms],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        from_sql_u64(erase_gen_i64)
    }

    async fn delete_account_rows(&self, scope: &Scope) -> Result<EraseDbCounts> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let records = tx
            .execute(
                "DELETE FROM records WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let zones = tx
            .execute(
                "DELETE FROM zones WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM rate_limits WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        for sql in [
            "DELETE FROM v2_files WHERE app = ?1 AND account_id = ?2",
            "DELETE FROM v2_file_usage WHERE app = ?1 AND account_id = ?2",
            "DELETE FROM v2_file_tombstones WHERE app = ?1 AND account_id = ?2",
        ] {
            tx.execute(sql, params![scope.app(), scope.account()])
                .map_err(|e| ServerError::Storage(e.to_string()))?;
        }
        let log_ops = tx
            .execute(
                "DELETE FROM v2_log WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_roster WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_devices WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_messages
             WHERE slot IN (SELECT slot FROM v2_pair_slots WHERE app = ?1 AND account_id = ?2)",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_slots WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        for statement in [
            auth_sql::ERASE_AUTH,
            auth_sql::ERASE_HEADER,
            compaction_sql::ERASE_READERS,
        ] {
            tx.execute(statement, params![scope.app(), scope.account()])
                .map_err(|e| ServerError::Storage(e.to_string()))?;
        }
        tx.execute(
            "DELETE FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let acct_prefix = format!("{acct_key}|");
        tx.execute(
            "DELETE FROM v2_throttle
             WHERE scope <> 'erase_pending'
               AND (key = ?1 OR substr(key, 1, length(?2)) = ?2)",
            params![acct_key, acct_prefix],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;

        // Policy invariant: `v2_deployment_owner` is intentionally NOT deleted on API erase,
        // and `erase_pending` is cleared only after the post-DB blob sweep succeeds.
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(EraseDbCounts {
            records: u64::try_from(records).unwrap_or(0),
            zones: u64::try_from(zones).unwrap_or(0),
            log_ops: u64::try_from(log_ops).unwrap_or(0),
        })
    }

    async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> Result<()> {
        let conn = self.lock_conn()?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        conn.execute(
            "DELETE FROM v2_throttle
             WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0 AND strikes = ?2",
            params![acct_key, to_sql_i64(erase_gen)?],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn prune_housekeeping(
        &self,
        now_ms: i64,
        erase_marker_ttl_ms: i64,
    ) -> Result<PruneReport> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let hour_cutoff = now_ms.saturating_sub(3_600_000);
        let day_cutoff = now_ms.saturating_sub(86_400_000);
        let erase_cutoff = now_ms.saturating_sub(erase_marker_ttl_ms);

        let rate_windows = tx
            .execute(
                "DELETE FROM rate_limits WHERE window_start < ?1",
                params![hour_cutoff],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let erase_markers = tx
            .execute(
                "DELETE FROM erased_accounts WHERE erased_at < ?1",
                params![erase_cutoff],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_messages
             WHERE slot IN (SELECT slot FROM v2_pair_slots WHERE expires_at < ?1)",
            params![now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let pair_slots = tx
            .execute(
                "DELETE FROM v2_pair_slots WHERE expires_at < ?1",
                params![now_ms],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let recovery_tokens = tx
            .execute(
                "DELETE FROM v2_recovery_tokens WHERE expires_at < ?1",
                params![now_ms],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(auth_sql::PRUNE_ONCE, params![now_ms])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            auth_sql::PRUNE_ATTEMPTS,
            params![now_ms.saturating_sub(PROOF_LEVEL_MEMORY_MS)],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let throttle_rows = tx
            .execute(
                "DELETE FROM v2_throttle
                 WHERE (scope NOT IN ('rec_lock', 'erase_pending') AND window_start < ?1)
                    OR (scope = 'rec_lock' AND count < ?2 AND until < ?1)",
                params![hour_cutoff, day_cutoff],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(PruneReport {
            rate_windows: u64::try_from(rate_windows).unwrap_or(0),
            erase_markers: u64::try_from(erase_markers).unwrap_or(0),
            pair_slots: u64::try_from(pair_slots).unwrap_or(0),
            recovery_tokens: u64::try_from(recovery_tokens).unwrap_or(0),
            throttle_rows: u64::try_from(throttle_rows).unwrap_or(0),
        })
    }

    async fn charge_rate_limit(&self, scope: &Scope, window_start: i64, cost: u64) -> Result<u64> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "INSERT INTO rate_limits (app, account_id, window_start, count)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (app, account_id, window_start) DO UPDATE SET count = count + excluded.count
                 RETURNING count",
                params![scope.app(), scope.account(), window_start, to_sql_i64(cost)?],
                |r| r.get(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        from_sql_u64(count)
    }

    async fn prepare_zone(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        max_zones: u64,
        now_ms: i64,
    ) -> Result<PrepareZoneResult> {
        self.prepare_zone_impl(scope, caller, zone, max_zones, now_ms)
            .await
    }

    async fn fetch_zone_changes(
        &self,
        scope: &Scope,
        zone: &str,
        since: u64,
        limit: usize,
    ) -> Result<Option<(ZoneInfo, Vec<StoredV1Record>)>> {
        self.fetch_zone_changes_impl(scope, zone, since, limit)
            .await
    }

    async fn fetch_zone_record(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<Option<(ZoneInfo, Option<StoredV1Record>)>> {
        self.fetch_zone_record_impl(scope, zone, name).await
    }

    async fn load_zone_save_prefetch(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<ZoneSavePrefetch> {
        self.load_zone_save_prefetch_impl(scope, zone, names).await
    }

    async fn commit_zone_writes(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        writes: &[PendingZoneWrite],
        now_ms: i64,
    ) -> Result<ZoneCommitResult> {
        self.commit_zone_writes_impl(scope, caller, zone, writes, now_ms)
            .await
    }

    async fn load_zone_records_by_names(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<BTreeMap<String, StoredV1Record>> {
        self.load_zone_records_by_names_impl(scope, zone, names)
            .await
    }
}
