use super::*;

/// `revoked_seq, sign_key, ck_counter, ck_seq, ck_body` of one `v2_devices` row.
type CheckpointDeviceRow = (Option<i64>, String, i64, i64, Option<String>);

impl SqliteSyncStore {
    pub(super) async fn load_checkpoint_prefetch_impl(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
    ) -> Result<CheckpointPrefetch> {
        let conn = self.lock_conn()?;
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let dev_row: Option<CheckpointDeviceRow> = conn
            .query_row(
                "SELECT revoked_seq, sign_key, ck_counter, ck_seq, ck_body FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3",
                params![scope.app(), scope.account(), cp.device.as_str()],
                |r| {
                    Ok((
                        r.get::<_, Option<i64>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let device = match dev_row {
            Some((rev, sk_hex, ck_counter, ck_seq, ck_body)) => Some(CheckpointDeviceState {
                revoked: rev.is_some(),
                sign_key: decode_hash_hex(&sk_hex)?,
                ck_counter: from_sql_u64(ck_counter)?,
                ck_seq: from_sql_u64(ck_seq)?,
                ck_body,
            }),
            None => None,
        };
        let head_seq_i64: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM v2_log WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let log_head_seq = from_sql_u64(head_seq_i64)?;
        let log_link_at_seq = if cp.server_seq == 0 {
            Some(ZERO_HASH)
        } else {
            conn.query_row(
                "SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(cp.server_seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
            .as_deref()
            .map(decode_hash_hex)
            .transpose()?
        };
        let roster_hash_at_seq = if cp.roster_seq == 0 {
            Some(ZERO_HASH)
        } else {
            conn.query_row(
                "SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(cp.roster_seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
            .as_deref()
            .map(decode_hash_hex)
            .transpose()?
        };
        Ok(CheckpointPrefetch {
            device,
            log_head_seq,
            log_link_at_seq,
            roster_hash_at_seq,
        })
    }

    pub(super) async fn put_checkpoint_impl(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
        body_json: &str,
        erase_cutoff_ms: i64,
        now_ms: i64,
    ) -> Result<PutCheckpointResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let counter_i64 = to_sql_i64(cp.counter)?;
        let seq_i64 = to_sql_i64(cp.server_seq)?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let changes = tx
            .execute(
                "UPDATE v2_devices SET ck_counter = ?4, ck_seq = ?5, ck_body = ?6, ck_at = ?7
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3
                   AND revoked_seq IS NULL AND ck_counter < ?4 AND ck_seq <= ?5
                   AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?8)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?9 AND window_start = 0)",
                params![
                    scope.app(),
                    scope.account(),
                    cp.device.as_str(),
                    counter_i64,
                    seq_i64,
                    body_json,
                    now_ms,
                    erase_cutoff_ms,
                    acct_key,
                ],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if changes > 0 {
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(PutCheckpointResult::Updated);
        }
        let erased_at: Option<i64> = tx
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if erased_at.is_some_and(|t| t >= erase_cutoff_ms) {
            return Ok(PutCheckpointResult::TokenRevoked);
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
            return Ok(PutCheckpointResult::EraseInProgress);
        }
        let now_row: Option<(i64, i64, Option<String>, Option<i64>)> = tx
            .query_row(
                "SELECT ck_counter, ck_seq, ck_body, revoked_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3",
                params![scope.app(), scope.account(), cp.device.as_str()],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let sig_hex = data_encoding::HEXLOWER.encode(&cp.signature);
        if let Some((ck_counter, ck_seq, Some(ck_body), None)) = now_row {
            if from_sql_u64(ck_counter)? == cp.counter
                && serde_json::from_str::<serde_json::Value>(&ck_body)
                    .ok()
                    .and_then(|v| {
                        v.get("signature")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    })
                    .as_deref()
                    == Some(sig_hex.as_str())
            {
                return Ok(PutCheckpointResult::Idempotent {
                    floor: from_sql_u64(ck_seq)?,
                });
            }
        }
        Ok(PutCheckpointResult::Stale)
    }

    pub(super) async fn list_checkpoints_impl(
        &self,
        scope: &Scope,
    ) -> Result<Vec<StoredCheckpointRow>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT device, ck_seq, ck_body FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND ck_counter > 0 AND ck_body IS NOT NULL
                 ORDER BY device",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![scope.app(), scope.account()])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut out = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            let device = row
                .get::<_, String>(0)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ck_seq = from_sql_u64(
                row.get::<_, i64>(1)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let raw = row
                .get::<_, String>(2)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ck_body: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
            out.push(StoredCheckpointRow {
                device,
                ck_seq,
                ck_body,
            });
        }
        Ok(out)
    }

    pub(super) async fn open_pair_slot_impl(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        slot: &str,
        secret_hash: &Hash,
        now_ms: i64,
        expires_at: i64,
    ) -> Result<OpenPairSlotResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let secret_hex = encode_hash_hex(secret_hash);
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let dev_opt = caller.device.map(DeviceId::as_str);
        tx.execute(
            "DELETE FROM v2_pair_messages
             WHERE slot IN (SELECT slot FROM v2_pair_slots WHERE expires_at <= ?1)",
            params![now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_slots WHERE expires_at <= ?1",
            params![now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let inserted: Option<String> = tx
            .query_row(
                "INSERT INTO v2_pair_slots (slot, app, account_id, secret_hash, created_at, expires_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6
                 WHERE NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?2 AND account_id = ?3 AND erased_at >= ?7)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?8 AND window_start = 0)
                   AND ((?9 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?2 AND account_id = ?3 AND device = ?9 AND revoked_seq IS NULL))
                     OR (?9 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?2 AND account_id = ?3)))
                 ON CONFLICT (slot) DO NOTHING RETURNING slot",
                params![
                    slot,
                    scope.app(),
                    scope.account(),
                    secret_hex,
                    now_ms,
                    expires_at,
                    caller.erase_cutoff_ms,
                    acct_key,
                    dev_opt,
                ],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if inserted.is_some() {
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(OpenPairSlotResult::Opened { expires_at });
        }
        let erased_at: Option<i64> = tx
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if erased_at.is_some_and(|t| t >= caller.erase_cutoff_ms) {
            return Ok(OpenPairSlotResult::TokenRevoked);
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
            return Ok(OpenPairSlotResult::EraseInProgress);
        }
        let dev_param = dev_opt.unwrap_or("");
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
            return Ok(OpenPairSlotResult::DeviceRevoked);
        }
        if caller.device.is_none() && known > 0 {
            return Ok(OpenPairSlotResult::DeviceTokenNeeded);
        }
        let existing: Option<(String, String, String, i64)> = tx
            .query_row(
                "SELECT app, account_id, secret_hash, expires_at FROM v2_pair_slots WHERE slot = ?1",
                params![slot],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if let Some((app, acct, sh, exp)) = existing {
            if app == scope.app() && acct == scope.account() && sh == secret_hex {
                return Ok(OpenPairSlotResult::AlreadyOpenSame { expires_at: exp });
            }
        }
        Ok(OpenPairSlotResult::Taken)
    }

    pub(super) async fn post_pair_message_impl(
        &self,
        input: PostPairMessageInput<'_>,
    ) -> Result<PostPairMessageResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let inserted: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_pair_messages (slot, n, sender, kind, body, created_at)
                 SELECT s.slot, s.next_n, ?2, ?3, ?4, ?5 FROM v2_pair_slots s
                 WHERE s.slot = ?1 AND s.expires_at > ?5 AND s.next_n <= ?6
                   AND (?3 <> 'request' OR s.has_request = 0)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = s.app || '|' || s.account_id AND window_start = 0)
                   AND (?7 IS NULL OR NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = s.app AND account_id = s.account_id AND erased_at >= ?7))
                 RETURNING n",
                params![
                    input.slot,
                    input.role,
                    input.kind,
                    input.body,
                    input.now_ms,
                    to_sql_i64(input.max_messages)?,
                    input.approver_erase_cutoff_ms,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if let Some(n_i64) = inserted {
            tx.execute(
                "UPDATE v2_pair_slots
                 SET next_n = next_n + 1,
                     has_request = CASE WHEN ?2 = 'request' THEN 1 ELSE has_request END
                 WHERE slot = ?1",
                params![input.slot, input.kind],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(PostPairMessageResult::Posted {
                n: from_sql_u64(n_i64)?,
            });
        }
        let slot_row = Self::read_pair_slot_locked(&tx, input.slot)?;
        if let Some(ref r) = slot_row {
            if let Some(cutoff) = input.approver_erase_cutoff_ms {
                let erased_at: Option<i64> = tx
                    .query_row(
                        "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                        params![r.app, r.account_id],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                if erased_at.is_some_and(|t| t >= cutoff) {
                    return Ok(PostPairMessageResult::TokenRevoked);
                }
            }
            let acct_key = format!("{}|{}", r.app, r.account_id);
            let pending: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM v2_throttle
                     WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                    params![acct_key],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if pending > 0 {
                return Ok(PostPairMessageResult::EraseInProgress);
            }
        }
        match slot_row {
            None => Ok(PostPairMessageResult::UnknownSlot),
            Some(r) if r.expires_at <= input.now_ms => Ok(PostPairMessageResult::Expired),
            Some(r) if input.kind == "request" && r.has_request => {
                Ok(PostPairMessageResult::RequestExists)
            }
            Some(_) => Ok(PostPairMessageResult::MailboxFull),
        }
    }

    pub(super) async fn get_pair_slot_and_messages_impl(
        &self,
        slot: &str,
        after: u64,
        limit: u64,
    ) -> Result<(Option<PairSlotRow>, Vec<PairMessageRow>)> {
        let conn = self.lock_conn()?;
        let slot_row = Self::read_pair_slot_locked(&conn, slot)?;
        let mut stmt = conn
            .prepare(
                "SELECT n, sender, kind, body FROM v2_pair_messages
                 WHERE slot = ?1 AND n > ?2 ORDER BY n ASC LIMIT ?3",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![slot, to_sql_i64(after)?, to_sql_i64(limit)?])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut msgs = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            msgs.push(PairMessageRow {
                n: from_sql_u64(
                    row.get::<_, i64>(0)
                        .map_err(|e| ServerError::Storage(e.to_string()))?,
                )?,
                sender: row
                    .get::<_, String>(1)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
                kind: row
                    .get::<_, String>(2)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
                body: row
                    .get::<_, String>(3)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            });
        }
        Ok((slot_row, msgs))
    }
}
