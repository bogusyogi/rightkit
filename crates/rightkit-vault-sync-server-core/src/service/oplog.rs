use super::*;

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    /// `POST /v2/sync/log/push` from already-typed [`PushItem`] entries.
    pub async fn push_log(
        &self,
        scope: &Scope,
        batch: &[PushItem],
        now_ms: i64,
    ) -> Result<LogWrite> {
        let parsed: Vec<ParsedPushItem> = batch
            .iter()
            .cloned()
            .map(Box::new)
            .map(ParsedPushItem::Valid)
            .collect();
        self.push_parsed_batch(
            PushCtx {
                scope,
                erase_cutoff_ms: i64::MIN,
                now_ms,
            },
            &parsed,
        )
        .await
    }

    /// `POST /v2/sync/log/push` from raw JSON operation entries, rejecting individual
    /// malformed entries as permanent `invalid_op` outcomes rather than failing the batch.
    pub async fn push_raw_ops(
        &self,
        scope: &Scope,
        raw_ops: &[serde_json::Value],
        now_ms: i64,
    ) -> Result<LogWrite> {
        self.push_raw_ops_with_cutoff(scope, raw_ops, i64::MIN, now_ms)
            .await
    }

    pub(super) async fn push_raw_ops_with_cutoff(
        &self,
        scope: &Scope,
        raw_ops: &[serde_json::Value],
        erase_cutoff_ms: i64,
        now_ms: i64,
    ) -> Result<LogWrite> {
        let max_ops = self.config.effective_max_push_ops();
        if raw_ops.is_empty() || raw_ops.len() > max_ops {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "ops must be a non-empty array within max_push_ops",
            ));
        }
        let mut parsed = Vec::with_capacity(raw_ops.len());
        for raw in raw_ops {
            match serde_json::from_value::<PushItem>(raw.clone()) {
                Ok(item) => parsed.push(ParsedPushItem::Valid(Box::new(item))),
                Err(_) => parsed.push(ParsedPushItem::Invalid(
                    "invalid_op",
                    "invalid operation envelope",
                )),
            }
        }
        self.push_parsed_batch(
            PushCtx {
                scope,
                erase_cutoff_ms,
                now_ms,
            },
            &parsed,
        )
        .await
    }

    pub(super) async fn push_parsed_batch(
        &self,
        ctx: PushCtx<'_>,
        parsed: &[ParsedPushItem],
    ) -> Result<LogWrite> {
        let max_ops = self.config.effective_max_push_ops();
        if parsed.is_empty() || parsed.len() > max_ops {
            return Err(ServerError::refused(
                400,
                "bad_batch",
                "ops must be a non-empty array within max_push_ops",
            ));
        }
        let total_ciphertext = parsed.iter().fold(0usize, |acc, entry| match entry {
            ParsedPushItem::Valid(item) => acc.saturating_add(item.op.ciphertext.len()),
            ParsedPushItem::Invalid(_, _) => acc,
        });
        if total_ciphertext > MAX_PUSH_CIPHERTEXT_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "ciphertext batch exceeds max_push_ciphertext_bytes",
            ));
        }

        let candidate_op_ids: Vec<String> = parsed
            .iter()
            .filter_map(|entry| match entry {
                ParsedPushItem::Valid(item) => Some(item.op.op_id.clone()),
                ParsedPushItem::Invalid(_, _) => None,
            })
            .collect();

        // Single batched snapshot: `v2_log` head + materialized `v2_devices` + existing `op_id`s.
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let mut snapshot = self
            .store
            .load_log_snapshot(ctx.scope, &candidate_op_ids)
            .await?;
        let account_floor = snapshot
            .devices
            .values()
            .map(|d| d.ck_seq)
            .max()
            .unwrap_or(0);
        if snapshot.head.seq < account_floor {
            return Err(ServerError::refused(
                409,
                "log_behind_checkpoint",
                "log head is below an acknowledged checkpoint",
            ));
        }

        let mut outcomes = Vec::with_capacity(parsed.len());
        let mut seen_ids: BTreeSet<String> = BTreeSet::new();

        for entry in parsed {
            let outcome = match entry {
                ParsedPushItem::Valid(item) => {
                    self.push_one(ctx, &mut snapshot, &mut seen_ids, item)
                        .await?
                }
                ParsedPushItem::Invalid(code, message) => rejected(true, code, message),
            };
            outcomes.push(outcome);
        }

        Ok(LogWrite {
            outcomes,
            head_seq: snapshot.head.seq,
            head_link: snapshot.head.link,
        })
    }

    pub(super) async fn push_one(
        &self,
        ctx: PushCtx<'_>,
        snapshot: &mut LogSnapshot,
        seen_ids: &mut BTreeSet<String>,
        item: &PushItem,
    ) -> Result<LogOutcome> {
        let scope = ctx.scope;
        let now_ms = ctx.now_ms;
        let op = &item.op;
        if op.kind == OpKind::Put
            && (op.ciphertext.is_empty() || op.ciphertext.len() > MAX_OP_CIPHERTEXT_BYTES)
        {
            return Ok(rejected(
                true,
                "op_too_large",
                "ciphertext exceeds operation size limit",
            ));
        }
        if op.counter > MAX_SEQUENCE
            || op.roster_seq > MAX_SEQUENCE
            || op.key_epoch > MAX_SEQUENCE
            || op.check_shape().is_err()
        {
            return Ok(rejected(true, "invalid_op", "invalid operation envelope"));
        }
        if op.compute_id() != op.op_id {
            return Ok(rejected(
                true,
                "op_id_mismatch",
                "op_id is not the hash of the signed bytes",
            ));
        }
        if seen_ids.contains(&op.op_id) {
            return Ok(rejected(true, "invalid_op", "op repeated within one push"));
        }
        if let Some(&(server_seq, link)) = snapshot.existing_ops.get(&op.op_id) {
            return Ok(LogOutcome::Duplicate { server_seq, link });
        }
        seen_ids.insert(op.op_id.clone());
        if snapshot.defer_rest && snapshot.appended {
            return Ok(rejected(
                false,
                "chain_mismatch",
                "the log was compacted; push the rest again",
            ));
        }

        if op.account != scope.account() {
            return Ok(rejected(
                true,
                "account_mismatch",
                "op is for another account",
            ));
        }
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let Some(device) = snapshot.devices.get(&op.device) else {
            return Ok(rejected(
                false,
                "device_unknown",
                "device is not in the roster",
            ));
        };
        if device.revoked {
            return Ok(rejected(true, "device_revoked", "device was revoked"));
        }
        let Ok(sig_bytes): core::result::Result<[u8; 64], _> = op.signature.as_slice().try_into()
        else {
            return Ok(rejected(true, "bad_signature", "signature does not verify"));
        };
        let verified = self
            .verifier
            .verify_strict(&device.sign_key, &op.signing_bytes(), &sig_bytes)
            .await?;
        if !verified {
            return Ok(rejected(true, "bad_signature", "signature does not verify"));
        }
        if item.seq == 0 || item.seq > MAX_SEQUENCE {
            return Ok(rejected(true, "invalid_op", "seq is out of range"));
        }
        if item.seq != snapshot.head.seq.saturating_add(1) || item.prev_link != snapshot.head.link {
            return Ok(rejected(
                false,
                "chain_mismatch",
                "pull, then push with seq and prev from the head",
            ));
        }

        let size_bytes = u64::try_from(op.ciphertext.len()).map_err(|_| ServerError::Corrupt)?;
        let used = snapshot
            .head
            .bytes_cum
            .checked_add(size_bytes)
            .ok_or(ServerError::Corrupt)?;
        let over = |freed: u64| {
            self.config.storage_cap_bytes > 0
                && size_bytes > 0
                && used.saturating_sub(freed) > self.config.storage_cap_bytes
        };
        // Compaction runs only before a request has appended anything, so the statements of a full
        // batch and of compaction never add up in one request (D1 allows 50 on the free plan). Over
        // the cap later in a batch, the operation is refused as retryable and leads the next push.
        if over(snapshot.freed_bytes) && !snapshot.compaction_tried && !snapshot.appended {
            snapshot.compaction_tried = true;
            snapshot.defer_rest = self.compact_log(scope).await?;
            snapshot.freed_bytes = self.store.load_freed_bytes(scope).await?;
        }
        if over(snapshot.freed_bytes) {
            return Ok(rejected(
                false,
                "quota_exceeded",
                "account storage cap reached",
            ));
        }

        let link = chain_link(&snapshot.head.link, item.seq, &op.envelope_hash());
        let new_row = NewLogRow {
            seq: item.seq,
            op_id: op.op_id.clone(),
            link,
            prev_link: snapshot.head.link,
            device: op.device.clone(),
            size_bytes,
            bytes_cum: used,
            op_meta_json: encode_stored_op_meta(op)?,
            ciphertext: op.ciphertext.clone(),
            created_at: now_ms,
            erase_cutoff_ms: ctx.erase_cutoff_ms,
        };

        match self.store.append_log_row(scope, &new_row).await? {
            AppendRowResult::Accepted => {
                snapshot.appended = true;
                snapshot.head = LogHead {
                    seq: item.seq,
                    link,
                    bytes_cum: used,
                };
                snapshot
                    .existing_ops
                    .insert(op.op_id.clone(), (item.seq, link));
                Ok(LogOutcome::Accepted {
                    server_seq: item.seq,
                    link,
                })
            }
            AppendRowResult::Duplicate { server_seq, link } => {
                snapshot.head = self.store.load_log_head(scope).await?;
                snapshot
                    .existing_ops
                    .insert(op.op_id.clone(), (server_seq, link));
                Ok(LogOutcome::Duplicate { server_seq, link })
            }
            AppendRowResult::DeviceRevoked => {
                Ok(rejected(true, "device_revoked", "device was revoked"))
            }
            AppendRowResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            AppendRowResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            AppendRowResult::ChainMismatch { head: fresh } => {
                snapshot.head = fresh;
                Ok(rejected(
                    false,
                    "chain_mismatch",
                    "pull, then push with seq and prev from the head",
                ))
            }
        }
    }

    /// `GET /v2/sync/log?after=&limit=&device=`.
    pub async fn pull_log(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
        device: Option<&DeviceId>,
    ) -> Result<OpPage> {
        if after > MAX_SEQUENCE {
            return Err(ServerError::refused(
                400,
                "bad_cursor",
                "after must be a non-negative integer",
            ));
        }
        if limit == 0 {
            return Err(ServerError::refused(
                400,
                "bad_limit",
                "limit must be a positive integer",
            ));
        }
        let capped_limit = limit.min(MAX_LOG_PAGE);

        // Single batched snapshot: `v2_log` head + materialized `v2_devices` keys/floors.
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let snapshot = self.store.load_log_snapshot(scope, &[]).await?;
        let head = snapshot.head;
        let account_floor = snapshot
            .devices
            .values()
            .map(|d| d.ck_seq)
            .max()
            .unwrap_or(0);
        if head.seq < account_floor {
            return Err(ServerError::refused(
                409,
                "log_behind_checkpoint",
                "log head is below an acknowledged checkpoint",
            ));
        }

        if let Some(dev) = device {
            if snapshot.devices.get(dev).is_some_and(|rec| rec.revoked) {
                return Err(ServerError::refused(
                    409,
                    "device_revoked",
                    "device was revoked",
                ));
            }
        }

        if after > head.seq {
            return Err(ServerError::refused(
                409,
                "cursor_ahead",
                "cursor is beyond the log head",
            ));
        }

        let prev_link = if after == 0 {
            ZERO_HASH
        } else {
            self.store
                .load_link_at(scope, after)
                .await?
                .ok_or(ServerError::Corrupt)?
        };

        let rows = self
            .store
            .read_log_page(scope, after, capped_limit.saturating_add(1))
            .await?;

        let mut more = rows.len() > capped_limit;
        let mut ops: Vec<ServerOp> = Vec::with_capacity(rows.len().min(capped_limit));
        let mut wire_bytes = 0usize;

        for row in rows.into_iter().take(capped_limit) {
            let expected_seq = ops.last().map_or(after.saturating_add(1), |last| {
                last.server_seq.saturating_add(1)
            });
            if row.seq != expected_seq || row.op.account != scope.account() {
                return Err(ServerError::Corrupt);
            }
            let hex_len = row.op.ciphertext.len().saturating_mul(2);
            if !ops.is_empty() && wire_bytes.saturating_add(hex_len) > PAGE_BYTE_BUDGET {
                more = true;
                break;
            }
            wire_bytes = wire_bytes.saturating_add(hex_len);
            ops.push(ServerOp {
                server_seq: row.seq,
                op: row.op,
            });
        }

        let last_seq = ops.last().map_or(after, |o| o.server_seq);
        if ops.is_empty() && last_seq < head.seq {
            return Err(ServerError::Corrupt);
        }

        let floor = device
            .and_then(|d| snapshot.devices.get(d).map(|rec| rec.ck_seq))
            .unwrap_or(0);

        Ok(OpPage {
            ops,
            head_seq: head.seq,
            head_link: head.link,
            prev_link,
            more,
            floor,
            account_floor,
        })
    }
}
