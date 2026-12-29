use super::*;

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    /// `GET /v2/sync/roster?after=&limit=`.
    pub async fn list_roster(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<RosterListResponse> {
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
        let page = self
            .store
            .list_roster_page(scope, after, limit.min(MAX_ROSTER_PAGE))
            .await?;
        Ok(RosterListResponse {
            entries: page.entries,
            head_seq: page.head_seq,
            head_hash: page.head_hash,
            more: page.more,
        })
    }

    /// `POST /v2/sync/roster` `{ entry }`.
    pub(super) async fn append_roster_body(
        &self,
        scope: &Scope,
        guard: RosterWriteGuard<'_>,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RosterAppendResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(entry_val) = raw_body
            .as_object()
            .and_then(|obj| obj.get("entry"))
            .filter(|v| v.is_object())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\": {...}}",
            ));
        };
        self.append_roster_value(scope, guard, entry_val, now_ms)
            .await
    }

    pub(super) async fn append_roster_value(
        &self,
        scope: &Scope,
        guard: RosterWriteGuard<'_>,
        entry_val: &serde_json::Value,
        now_ms: i64,
    ) -> Result<RosterAppendResponse> {
        let (entry, entry_json) = parse_roster_entry_value(entry_val)?;
        if entry.account != scope.account() {
            return Err(ServerError::refused(
                422,
                "account_mismatch",
                "entry is for another account",
            ));
        }

        let hash = entry.hash();
        let snap = self
            .store
            .load_roster_append_snapshot(scope, &entry)
            .await?;

        if let Some(existing_hash) = snap.hash_at_seq {
            if existing_hash == hash {
                return Ok(RosterAppendResponse {
                    outcome: "already_present",
                    head_seq: snap.head.seq,
                    head_hash: snap.head.hash,
                });
            }
            return Err(ServerError::refused(
                409,
                "seq_taken",
                "a different roster entry holds that sequence",
            ));
        }

        if entry.seq != snap.head.seq.saturating_add(1) {
            return Err(ServerError::refused(
                422,
                "seq_gap",
                "roster sequence does not follow head",
            ));
        }
        if entry.prev_hash != snap.head.hash {
            return Err(ServerError::refused(
                422,
                "prev_hash_mismatch",
                "prev_hash is not the roster head",
            ));
        }
        let max_entries = u64::try_from(MAX_ROSTER_ENTRIES).map_err(|_| ServerError::Corrupt)?;
        if entry.seq > max_entries {
            return Err(ServerError::refused(
                422,
                "roster_full",
                "roster entry limit reached for this account",
            ));
        }
        if DeviceId::derive(&entry.sign_key, &entry.enc_key) != entry.device {
            return Err(ServerError::refused(
                422,
                "device_id_mismatch",
                "device id does not match its keys",
            ));
        }
        if snap.log_link_at_seq != Some(entry.log_link) {
            return Err(ServerError::refused(
                422,
                "log_position_mismatch",
                "log_seq and log_link are not on this account's chain",
            ));
        }

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let signer_key = if entry.seq == 1 {
            if entry.action != Action::Enroll
                || entry.signer != entry.device
                || entry.pairing.is_some()
                || !entry.subject_signature.is_empty()
            {
                return Err(ServerError::refused(
                    422,
                    "bad_root",
                    "the first entry must be a self-enrolment",
                ));
            }
            if !check_strict_ed25519_pubkey(&entry.sign_key) {
                return Err(ServerError::refused(
                    422,
                    "bad_signature",
                    "signer signature does not verify",
                ));
            }
            entry.sign_key
        } else {
            let Some(signer) = snap.devices.get(&entry.signer) else {
                return Err(ServerError::refused(
                    422,
                    "signer_unknown",
                    "signer is not in the roster",
                ));
            };
            if signer.revoked {
                return Err(ServerError::refused(
                    422,
                    "signer_revoked",
                    "signer was revoked",
                ));
            }
            if entry.log_seq < snap.head.log_seq {
                return Err(ServerError::refused(
                    422,
                    "log_position_regressed",
                    "log_seq is below the previous entry's",
                ));
            }
            let subject = snap.devices.get(&entry.device);
            match entry.action {
                Action::Enroll => {
                    if subject.is_some() {
                        return Err(ServerError::refused(
                            422,
                            "device_present",
                            "device is already in the roster; a revoked device returns only with new keys",
                        ));
                    }
                    if snap.key_reused || entry.sign_key == entry.enc_key {
                        return Err(ServerError::refused(
                            422,
                            "key_reuse",
                            "a key of this device already belongs to a device of the roster",
                        ));
                    }
                    if snap.active_device_count >= MAX_ACTIVE_DEVICES {
                        return Err(ServerError::refused(
                            422,
                            "too_many_devices",
                            "maximum active devices reached for this account",
                        ));
                    }
                    if entry.pairing.is_none() || entry.subject_signature.len() != 64 {
                        return Err(ServerError::refused(
                            422,
                            "pairing_required",
                            "an enrolment needs its pairing proof and the new device's signature",
                        ));
                    }
                    // Reject non-canonical y >= p and small-order keys at enrolment so no device
                    // can enrol with a key that push verification will refuse.
                    if !check_strict_ed25519_pubkey(&entry.sign_key) {
                        return Err(ServerError::refused(
                            422,
                            "bad_subject_signature",
                            "the new device's signature does not verify",
                        ));
                    }
                }
                Action::Revoke => {
                    if entry.pairing.is_some() || !entry.subject_signature.is_empty() {
                        return Err(ServerError::refused(
                            422,
                            "revocation_fields",
                            "a revocation carries no pairing proof and no countersignature",
                        ));
                    }
                    let Some(sub) = subject else {
                        return Err(ServerError::refused(
                            422,
                            "device_unknown",
                            "revoking a device that is not in the roster",
                        ));
                    };
                    if sub.revoked {
                        return Err(ServerError::refused(
                            422,
                            "already_revoked",
                            "device is already revoked",
                        ));
                    }
                    if sub.sign_key != entry.sign_key {
                        return Err(ServerError::refused(
                            422,
                            "key_mismatch",
                            "revocation names other keys than the device holds",
                        ));
                    }
                    if snap.active_device_count <= 1 {
                        return Err(ServerError::refused(
                            422,
                            "last_device",
                            "cannot revoke the last active device",
                        ));
                    }
                }
            }
            signer.sign_key
        };

        let signed = entry.signing_bytes();
        let Ok(sig_bytes): core::result::Result<[u8; 64], _> =
            entry.signature.as_slice().try_into()
        else {
            return Err(ServerError::refused(
                400,
                "bad_entry",
                "signature must be 64 bytes of lower-case hex",
            ));
        };
        if !self
            .verifier
            .verify_strict(&signer_key, &signed, &sig_bytes)
            .await?
        {
            return Err(ServerError::refused(
                422,
                "bad_signature",
                "signer signature does not verify",
            ));
        }

        if entry.action == Action::Enroll && entry.subject_signature.len() == 64 {
            let Ok(sub_sig): core::result::Result<[u8; 64], _> =
                entry.subject_signature.as_slice().try_into()
            else {
                return Err(ServerError::refused(
                    422,
                    "bad_subject_signature",
                    "the new device's signature does not verify",
                ));
            };
            if !self
                .verifier
                .verify_strict(&entry.sign_key, &signed, &sub_sig)
                .await?
            {
                return Err(ServerError::refused(
                    422,
                    "bad_subject_signature",
                    "the new device's signature does not verify",
                ));
            }
        }

        match self
            .store
            .append_roster_entry(scope, guard, &entry, &hash, &entry_json, now_ms)
            .await?
        {
            AppendRosterResult::Appended => Ok(RosterAppendResponse {
                outcome: "appended",
                head_seq: entry.seq,
                head_hash: hash,
            }),
            AppendRosterResult::AlreadyPresent {
                head_seq,
                head_hash,
            } => Ok(RosterAppendResponse {
                outcome: "already_present",
                head_seq,
                head_hash,
            }),
            AppendRosterResult::SeqTaken => Err(ServerError::refused(
                409,
                "seq_taken",
                "a different roster entry holds that sequence",
            )),
            AppendRosterResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            AppendRosterResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            AppendRosterResult::DeviceRevoked => Err(ServerError::refused(
                401,
                "device_revoked",
                "this device is not on the account",
            )),
            AppendRosterResult::DeviceTokenNeeded => Err(ServerError::refused(
                401,
                "device_token_needed",
                "sign in with the device key",
            )),
            AppendRosterResult::RecoveryNotClaimed => Err(ServerError::refused(
                403,
                "recovery_consumed",
                "this recovery code was already used",
            )),
        }
    }

    pub(super) fn recovery_app(&self) -> Result<&str> {
        let Some(app) = self
            .config
            .recovery_app
            .as_deref()
            .filter(|s| !s.is_empty())
        else {
            return Err(ServerError::refused(
                403,
                "app_not_allowed",
                "RECOVERY_APP is not configured on this worker",
            ));
        };
        if !self.config.allowed_apps.contains(app) {
            return Err(ServerError::refused(
                403,
                "app_not_allowed",
                "recovery is not enabled on this worker",
            ));
        }
        Ok(app)
    }

    /// `POST /v2/device/challenge` `{ account, device }`.
    pub(super) async fn device_challenge_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<DeviceChallengeResponse> {
        let (account, device, _) = self.parse_device_named_body(body, now_ms).await?;
        let app = self.recovery_app()?;
        let scope = Scope::for_authenticated_principal(app, &account)?;

        let p1 = random_id("").map_err(|_| ServerError::Storage("random source failed".into()))?;
        let p2 = random_id("").map_err(|_| ServerError::Storage("random source failed".into()))?;
        let challenge = format!("{p1}{p2}");
        let expires_at = now_ms.saturating_add(DEVICE_CHALLENGE_TTL_MS);

        self.store
            .store_device_challenge(&scope, &challenge, &device, now_ms, expires_at)
            .await?;

        Ok(DeviceChallengeResponse {
            challenge,
            audience: origin.to_owned(),
            expires_at,
        })
    }

    /// `POST /v2/device/session` `{ account, device, challenge, signature }`.
    pub(super) async fn device_session_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<DeviceSessionResponse> {
        let (account, device, raw_obj) = self.parse_device_named_body(body, now_ms).await?;
        let Some(challenge_hex) = raw_obj.get("challenge").and_then(serde_json::Value::as_str)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "challenge and signature must be lower-case hex",
            ));
        };
        let Some(sig_hex) = raw_obj.get("signature").and_then(serde_json::Value::as_str) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "challenge and signature must be lower-case hex",
            ));
        };

        let challenge_bytes = decode_fixed_hex::<32>(challenge_hex).ok_or_else(|| {
            ServerError::refused(
                400,
                "bad_request",
                "challenge and signature must be lower-case hex",
            )
        })?;
        let sig_bytes = decode_fixed_hex::<64>(sig_hex).ok_or_else(|| {
            ServerError::refused(
                400,
                "bad_request",
                "challenge and signature must be lower-case hex",
            )
        })?;

        let app = self.recovery_app()?;
        let scope = Scope::for_authenticated_principal(app, &account)?;
        let lookup = self
            .store
            .consume_device_challenge(
                &scope,
                challenge_hex,
                &device,
                now_ms,
                self.config.single_owner,
            )
            .await?;

        let owner_ok = if !self.config.single_owner {
            true
        } else {
            let env_owner_ok = self
                .config
                .owner_account_id
                .as_deref()
                .is_none_or(|expected| expected == account);
            let db_owner_ok = lookup
                .owner
                .as_ref()
                .is_some_and(|(o_app, o_acct)| o_app == app && o_acct == &account);
            env_owner_ok && db_owner_ok
        };

        let valid_exp = lookup.expires_at.and_then(|exp| u64::try_from(exp).ok());
        let effective_key = if owner_ok {
            lookup.active_sign_key
        } else {
            None
        };

        let signed = session_bytes(
            &account,
            &device,
            &SessionChallenge {
                challenge: challenge_bytes,
                audience: origin.to_owned(),
                expires_at: valid_exp.unwrap_or(0),
            },
        );
        // Always run a full Ed25519 verification (against a canonical dummy key/signature when
        // the device is unknown/revoked or the challenge is missing/expired) to avoid timing leaks.
        let (verify_key, verify_sig) = match effective_key.as_ref() {
            Some(key) if valid_exp.is_some() => (key, &sig_bytes),
            _ => (&DUMMY_VERIFY_KEY, &DUMMY_SIGNATURE),
        };
        let ok = self
            .verifier
            .verify_strict(verify_key, &signed, verify_sig)
            .await?;
        if valid_exp.is_none() || effective_key.is_none() || !ok {
            return Err(ServerError::refused(
                401,
                "device_refused",
                "device sign-in failed",
            ));
        }
        if self.store.load_erase_state(&scope).await?.erase_pending {
            return Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            ));
        }

        let now_s = now_ms.div_euclid(1000);
        let token = mint_device_token(&self.config.jwt_secret, app, &account, &device, now_s)?;
        Ok(DeviceSessionResponse {
            token,
            expires_in: DEVICE_SESSION_TTL_S,
        })
    }

    pub(super) async fn parse_device_named_body(
        &self,
        body: &[u8],
        now_ms: i64,
    ) -> Result<(String, DeviceId, serde_json::Map<String, serde_json::Value>)> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object().cloned() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "account is required",
            ));
        };
        let Some(account) = obj
            .get("account")
            .and_then(serde_json::Value::as_str)
            .filter(|s| valid_name(s))
            .map(str::to_owned)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "account is required",
            ));
        };
        let Some(device_raw) = obj.get("device").and_then(serde_json::Value::as_str) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "device must be 32 lower-case hex characters",
            ));
        };
        let device = DeviceId::parse(device_raw).map_err(|_| {
            ServerError::refused(
                400,
                "bad_request",
                "device must be 32 lower-case hex characters",
            )
        })?;

        let app = self.recovery_app()?;
        let scope = Scope::for_authenticated_principal(app, &account)?;
        self.throttle_account(
            &scope,
            "device",
            DEVICE_ACCOUNT_PER_MIN,
            now_ms,
            device.as_str(),
        )
        .await?;
        Ok((account, device, obj))
    }
}
