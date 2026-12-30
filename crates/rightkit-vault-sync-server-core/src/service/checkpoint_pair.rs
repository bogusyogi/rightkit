use super::*;

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    /// `GET /v2/sync/checkpoints`.
    pub async fn list_checkpoints(&self, scope: &Scope) -> Result<CheckpointListResponse> {
        let rows = self.store.list_checkpoints(scope).await?;
        let mut checkpoints = Vec::with_capacity(rows.len());
        let mut floors = BTreeMap::new();
        for row in rows {
            floors.insert(row.device, row.ck_seq);
            checkpoints.push(row.ck_body);
        }
        Ok(CheckpointListResponse {
            checkpoints,
            floors,
        })
    }

    /// `POST /v2/sync/checkpoints` `{ checkpoint }`.
    pub(super) async fn put_checkpoint_body(
        &self,
        scope: &Scope,
        erase_cutoff_ms: i64,
        body: &[u8],
        now_ms: i64,
    ) -> Result<CheckpointPutResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(cp_val) = raw_body
            .as_object()
            .and_then(|obj| obj.get("checkpoint"))
            .filter(|v| v.is_object())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"checkpoint\": {...}}",
            ));
        };
        let (cp, canonical_json) = parse_checkpoint_value(cp_val)?;
        if cp.account != scope.account() {
            return Err(ServerError::refused(
                422,
                "account_mismatch",
                "checkpoint is for another account",
            ));
        }

        let prefetch = self.store.load_checkpoint_prefetch(scope, &cp).await?;
        let Some(dev) = prefetch.device else {
            return Err(ServerError::refused(
                422,
                "device_unknown",
                "device is not in the roster",
            ));
        };
        if dev.revoked {
            return Err(ServerError::refused(
                422,
                "device_revoked",
                "device was revoked",
            ));
        }

        let Ok(sig_bytes): core::result::Result<[u8; 64], _> = cp.signature.as_slice().try_into()
        else {
            return Err(ServerError::refused(
                400,
                "bad_checkpoint",
                "signature must be 64 bytes of lower-case hex",
            ));
        };
        if !self
            .verifier
            .verify_strict(&dev.sign_key, &cp.signing_bytes(), &sig_bytes)
            .await?
        {
            return Err(ServerError::refused(
                422,
                "bad_signature",
                "checkpoint signature does not verify",
            ));
        }

        if cp.server_seq > prefetch.log_head_seq {
            return Err(ServerError::refused(
                409,
                "checkpoint_ahead_of_log",
                "checkpoint is ahead of the log head",
            ));
        }
        if prefetch.log_link_at_seq != Some(cp.chain_link) {
            return Err(ServerError::refused(
                409,
                "checkpoint_chain_mismatch",
                "chain_link is not the stored link at server_seq",
            ));
        }
        if prefetch.roster_hash_at_seq != Some(cp.roster_hash) {
            return Err(ServerError::refused(
                409,
                "checkpoint_roster_mismatch",
                "roster_hash is not the stored hash at roster_seq",
            ));
        }
        if cp.counter < dev.ck_counter {
            return Err(ServerError::refused(
                409,
                "checkpoint_stale",
                "a newer checkpoint of this device is already stored",
            ));
        }
        if cp.counter == dev.ck_counter {
            let same = dev.ck_body.as_deref().is_some_and(|stored_json| {
                serde_json::from_str::<SignedCheckpoint>(stored_json)
                    .ok()
                    .is_some_and(|stored| stored.signature == cp.signature)
            });
            if same {
                return Ok(CheckpointPutResponse {
                    accepted: true,
                    counter: cp.counter,
                    floor: dev.ck_seq,
                });
            }
            return Err(ServerError::refused(
                409,
                "checkpoint_fork",
                "a different checkpoint holds this counter",
            ));
        }
        if cp.server_seq < dev.ck_seq {
            return Err(ServerError::refused(
                409,
                "checkpoint_regression",
                "checkpoint position is below the one already acknowledged",
            ));
        }

        match self
            .store
            .put_checkpoint(scope, &cp, &canonical_json, erase_cutoff_ms, now_ms)
            .await?
        {
            PutCheckpointResult::Updated => Ok(CheckpointPutResponse {
                accepted: true,
                counter: cp.counter,
                floor: cp.server_seq,
            }),
            PutCheckpointResult::Idempotent { floor } => Ok(CheckpointPutResponse {
                accepted: true,
                counter: cp.counter,
                floor,
            }),
            PutCheckpointResult::Stale => Err(ServerError::refused(
                409,
                "checkpoint_stale",
                "a concurrent checkpoint or revocation took precedence",
            )),
            PutCheckpointResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            PutCheckpointResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
        }
    }

    /// `POST /v2/pair/{slot}` `{ secretHash }`.
    pub(super) async fn open_pair_slot_body(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        slot: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<(u16, PairOpenResponse)> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(secret_hash) = raw_body
            .as_object()
            .and_then(|obj| obj.get("secretHash"))
            .and_then(serde_json::Value::as_str)
            .and_then(decode_fixed_hex::<32>)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"secretHash\": 64 lower-case hex characters}",
            ));
        };
        let expires_at = now_ms.saturating_add(PAIR_TTL_MS);
        match self
            .store
            .open_pair_slot(scope, caller, slot, &secret_hash, now_ms, expires_at)
            .await?
        {
            OpenPairSlotResult::Opened { expires_at } => Ok((201, PairOpenResponse { expires_at })),
            OpenPairSlotResult::AlreadyOpenSame { expires_at } => {
                Ok((200, PairOpenResponse { expires_at }))
            }
            OpenPairSlotResult::Taken => Err(ServerError::refused(
                409,
                "slot_taken",
                "that slot id is in use",
            )),
            OpenPairSlotResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            OpenPairSlotResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            OpenPairSlotResult::DeviceRevoked => Err(ServerError::refused(
                401,
                "device_revoked",
                "this device is not on the account",
            )),
            OpenPairSlotResult::DeviceTokenNeeded => Err(ServerError::refused(
                401,
                "device_token_needed",
                "sign in with the device key",
            )),
        }
    }

    /// `POST /v2/pair/{slot}/messages` `{ from, kind, body }`.
    pub(super) async fn post_pair_message_body(
        &self,
        slot: &str,
        caller: &PairCaller,
        client_ip: Option<&str>,
        body: &[u8],
        now_ms: i64,
    ) -> Result<PairPostMessageResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"from\", \"kind\", \"body\"}",
            ));
        };
        let Some(from) = obj
            .get("from")
            .and_then(serde_json::Value::as_str)
            .filter(|&s| s == "new" || s == "approver")
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"from\", \"kind\", \"body\"}",
            ));
        };
        let Some(kind) = obj.get("kind").and_then(serde_json::Value::as_str) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"from\", \"kind\", \"body\"}",
            ));
        };
        let Some(msg_body) = obj.get("body").and_then(serde_json::Value::as_str) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"from\", \"kind\", \"body\"}",
            ));
        };
        if !matches!(
            kind,
            "request" | "offer" | "reveal" | "draft" | "countersignature" | "bundle"
        ) {
            return Err(ServerError::refused(
                400,
                "bad_kind",
                "unknown message kind",
            ));
        }
        if msg_body.len() > PAIR_MAX_BODY_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "message body too large",
            ));
        }
        if kind == "request" && from != "new" {
            return Err(ServerError::refused(
                400,
                "bad_kind",
                "only the new device sends a request",
            ));
        }

        let row = require_live_pair_slot(self.store.get_pair_slot(slot).await?, now_ms)?;
        let role = pair_role(caller, &row)?;
        if from != role {
            return Err(ServerError::refused(
                400,
                "bad_sender",
                "`from` does not match the credential",
            ));
        }
        if kind == "request" {
            self.throttle_ip("pair_request", client_ip, PAIR_REQUEST_PER_IP, now_ms)
                .await?;
            let slot_scope = Scope::for_authenticated_principal(&row.app, &row.account_id)?;
            self.throttle_account(
                &slot_scope,
                "pair_request",
                PAIR_REQUEST_PER_ACCOUNT,
                now_ms,
                "",
            )
            .await?;
        }

        let approver_erase_cutoff_ms = match caller {
            PairCaller::Approver {
                erase_cutoff_ms, ..
            } => Some(*erase_cutoff_ms),
            PairCaller::NewDevice { .. } => None,
        };
        match self
            .store
            .post_pair_message(PostPairMessageInput {
                slot,
                role,
                kind,
                body: msg_body,
                now_ms,
                max_messages: PAIR_MAX_MESSAGES,
                approver_erase_cutoff_ms,
            })
            .await?
        {
            PostPairMessageResult::Posted { n } => Ok(PairPostMessageResponse { n }),
            PostPairMessageResult::UnknownSlot => Err(ServerError::refused(
                404,
                "slot_unknown",
                "no such pairing slot",
            )),
            PostPairMessageResult::Expired => Err(ServerError::refused(
                410,
                "pair_expired",
                "the pairing slot expired",
            )),
            PostPairMessageResult::RequestExists => Err(ServerError::refused(
                409,
                "request_exists",
                "this slot already has a request",
            )),
            PostPairMessageResult::MailboxFull => Err(ServerError::refused(
                409,
                "mailbox_full",
                "mailbox message limit reached",
            )),
            PostPairMessageResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            PostPairMessageResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
        }
    }

    /// `GET /v2/pair/{slot}/messages?after=n`.
    pub(super) async fn get_pair_messages(
        &self,
        slot: &str,
        caller: &PairCaller,
        query: Option<&str>,
        now_ms: i64,
    ) -> Result<PairMessagesResponse> {
        let params = parse_query(query)?;
        let after = parse_pair_after(params.get("after").map(String::as_str))?;
        let (slot_opt, rows) = self
            .store
            .get_pair_slot_and_messages(slot, after, PAIR_MAX_MESSAGES)
            .await?;
        let row = require_live_pair_slot(slot_opt, now_ms)?;
        let role = pair_role(caller, &row)?;
        let filtered: Vec<PairMessageWire> = rows
            .into_iter()
            .filter(|r| r.sender != role)
            .map(|r| PairMessageWire {
                n: r.n,
                from: r.sender,
                kind: r.kind,
                body: r.body,
            })
            .collect();
        let mut expires_at = row.expires_at;
        if role == "new" && filtered.iter().any(|r| r.kind == "bundle") {
            expires_at = expires_at.min(now_ms.saturating_add(PAIR_LINGER_MS));
            if expires_at < row.expires_at {
                self.store
                    .shorten_pair_slot_expiry(slot, expires_at)
                    .await?;
            }
        }
        Ok(PairMessagesResponse {
            messages: filtered,
            expires_at,
        })
    }

    /// `DELETE /v2/pair/{slot}`.
    pub(super) async fn delete_pair_slot(
        &self,
        slot: &str,
        caller: &PairCaller,
        now_ms: i64,
    ) -> Result<PairDeleteResponse> {
        let row = require_live_pair_slot(self.store.get_pair_slot(slot).await?, now_ms)?;
        pair_role(caller, &row)?;
        self.store.delete_pair_slot(slot).await?;
        Ok(PairDeleteResponse { deleted: true })
    }
}
