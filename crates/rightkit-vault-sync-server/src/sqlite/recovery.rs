use super::*;

impl SqliteSyncStore {
    pub(super) async fn consume_recovery_challenge_impl(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        now_ms: i64,
    ) -> Result<Option<RecoveryChallengeConsumed>> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let expires_at: Option<i64> = tx
            .query_row(
                "DELETE FROM v2_recovery_tokens
                 WHERE id = ?1 AND kind = ?2 AND app = ?3 AND account_id = ?4
                   AND lookup = ?5 AND expires_at > ?6
                 RETURNING expires_at",
                params![
                    challenge_hex,
                    kind,
                    scope.app(),
                    scope.account(),
                    lookup,
                    now_ms,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let row = Self::read_recovery_row_locked(&tx, scope)?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match (expires_at, row) {
            (Some(exp), Some(r)) if r.state == "active" => Ok(Some(RecoveryChallengeConsumed {
                expires_at: exp,
                row: r,
            })),
            _ => Ok(None),
        }
    }

    pub(super) async fn store_recovery_session_impl(
        &self,
        scope: &Scope,
        token_hash_hex: &str,
        generation: u64,
        now_ms: i64,
        expires_at: i64,
    ) -> Result<bool> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let key = format!("{}|{}", scope.app(), scope.account());
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE kind = 'session' AND expires_at <= ?1",
            params![now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let inserted: Option<String> = tx
            .query_row(
                "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
                 SELECT ?1, 'session', ?2, ?3, '', ?4, ?5, ?6
                 WHERE NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)
                   AND EXISTS (SELECT 1 FROM v2_recovery WHERE app = ?2 AND account_id = ?3 AND generation = ?4 AND state = 'active')
                 RETURNING id",
                params![
                    token_hash_hex,
                    scope.app(),
                    scope.account(),
                    to_sql_i64(generation)?,
                    now_ms,
                    expires_at,
                    key,
                ],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if inserted.is_none() {
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM v2_throttle WHERE scope = 'rec_lock' AND key = ?1",
            params![key],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(true)
    }

    pub(super) async fn complete_recovery_enroll_impl(
        &self,
        scope: &Scope,
        input: CompleteRecoveryEnrollInput<'_>,
    ) -> Result<u64> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let verifier_hex = encode_hash_hex(input.new_verifier);
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let gen_i64: Option<i64> = tx
            .query_row(
                "UPDATE v2_recovery
                 SET verifier = ?3, generation = generation + 1, state = 'active',
                     claimed_at = NULL, statements = ?4, updated_at = ?5
                 WHERE app = ?1 AND account_id = ?2 AND generation = ?6 AND state = 'claimed'
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)
                 RETURNING generation",
                params![
                    scope.app(),
                    scope.account(),
                    verifier_hex,
                    input.statements_json,
                    input.now_ms,
                    to_sql_i64(input.generation)?,
                    acct_key,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE id = ?1",
            params![input.session_token_hash],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match gen_i64 {
            Some(g) => from_sql_u64(g),
            None => Ok(input.generation.saturating_add(1)),
        }
    }

    pub(super) async fn register_recovery_impl(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        input: RegisterRecoveryInput<'_>,
    ) -> Result<RegisterRecoveryResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let verifier_hex = encode_hash_hex(input.verifier);
        let replace_flag: i64 = if input.replace_webauthn { 1 } else { 0 };
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let dev_opt = caller.device.map(DeviceId::as_str);
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let gen_i64: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_recovery (app, account_id, verifier, generation, state, meta, webauthn, updated_at)
                 SELECT ?1, ?2, ?3, ?4, 'active', ?5, ?6, ?7
                 WHERE NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?9)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?10 AND window_start = 0)
                   AND ((?11 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?11 AND revoked_seq IS NULL))
                     OR (?11 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2)))
                   AND ?4 <= COALESCE((SELECT generation FROM v2_recovery WHERE app = ?1 AND account_id = ?2), 0) + ?12
                 ON CONFLICT (app, account_id) DO UPDATE SET
                   verifier = excluded.verifier,
                   generation = excluded.generation,
                   state = 'active',
                   claimed_at = NULL,
                   meta = excluded.meta,
                   webauthn = CASE WHEN ?8 = 1 THEN excluded.webauthn ELSE v2_recovery.webauthn END,
                   updated_at = excluded.updated_at
                 WHERE excluded.generation >= v2_recovery.generation
                 RETURNING generation",
                params![
                    scope.app(),
                    scope.account(),
                    verifier_hex,
                    to_sql_i64(input.generation)?,
                    input.meta_json,
                    input.webauthn_json,
                    input.now_ms,
                    replace_flag,
                    caller.erase_cutoff_ms,
                    acct_key,
                    dev_opt,
                    to_sql_i64(input.max_step)?,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if let Some(g) = gen_i64 {
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(RegisterRecoveryResult::Registered {
                generation: from_sql_u64(g)?,
            });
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
            return Ok(RegisterRecoveryResult::TokenRevoked);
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
            return Ok(RegisterRecoveryResult::EraseInProgress);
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
            return Ok(RegisterRecoveryResult::DeviceRevoked);
        }
        if caller.device.is_none() && known > 0 {
            return Ok(RegisterRecoveryResult::DeviceTokenNeeded);
        }
        let held: Option<i64> = tx
            .query_row(
                "SELECT generation FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let held_gen = match held {
            Some(g) => from_sql_u64(g)?,
            None => 0,
        };
        if input.generation > held_gen.saturating_add(input.max_step) {
            return Ok(RegisterRecoveryResult::GenerationTooHigh);
        }
        Ok(RegisterRecoveryResult::GenerationRegressed)
    }
}
