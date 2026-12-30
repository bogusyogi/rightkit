use super::*;

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    pub(super) async fn fail_recovery(&self, scope: &Scope, now_ms: i64) -> Result<ServerError> {
        let _ = self.store.record_recovery_failure(scope, now_ms).await?;
        Ok(ServerError::refused(
            401,
            "recovery_failed",
            "recovery failed",
        ))
    }

    pub(super) async fn mint_recovery_session(
        &self,
        scope: &Scope,
        generation: u64,
        now_ms: i64,
    ) -> Result<RecoverySessionResponse> {
        let raw_hex = random_hex_32()?;
        let raw_bytes = HEXLOWER
            .decode(raw_hex.as_bytes())
            .map_err(|_| ServerError::Storage("random decode failed".to_owned()))?;
        let token = BASE64URL_NOPAD.encode(&raw_bytes);
        let token_hash_hex = sha256_hex_str(&format!("rightpass-recovery-session|{token}"));
        let expires_at = now_ms.saturating_add(RECOVERY_SESSION_TTL_MS);
        let stored = self
            .store
            .store_recovery_session(scope, &token_hash_hex, generation, now_ms, expires_at)
            .await?;
        if !stored {
            if self.store.load_erase_state(scope).await?.erase_pending {
                return Err(ServerError::refused(
                    409,
                    "erase_in_progress",
                    "account erase did not finish; retry DELETE /v1/sync/account",
                ));
            }
            return Err(ServerError::refused(
                401,
                "recovery_failed",
                "recovery failed",
            ));
        }
        Ok(RecoverySessionResponse {
            token,
            expires_at,
            scope: "recovery",
        })
    }

    pub(super) async fn authenticate_recovery_session(
        &self,
        auth_header: Option<&str>,
        now_ms: i64,
    ) -> Result<AdmittedRecoverySession> {
        let Some(token) = auth_header
            .and_then(|h| h.strip_prefix("Bearer "))
            .filter(|t| is_valid_recovery_bearer(t))
        else {
            return Err(ServerError::refused(
                401,
                "missing_token",
                "recovery token required",
            ));
        };
        let token_hash_hex = sha256_hex_str(&format!("rightpass-recovery-session|{token}"));
        let app = self.recovery_app()?;
        let Some(row) = self
            .store
            .lookup_recovery_session(app, &token_hash_hex, now_ms)
            .await?
        else {
            return Err(ServerError::refused(
                401,
                "invalid_token",
                "recovery session is not valid",
            ));
        };
        let scope = Scope::for_authenticated_principal(app, &row.account_id)?;
        Ok(AdmittedRecoverySession {
            token_hash_hex,
            scope,
            generation: row.generation,
        })
    }

    pub(super) fn decoy_webauthn_id(&self, account: &str) -> Result<String> {
        if self.config.jwt_secret.is_empty() {
            return Err(ServerError::refused(
                503,
                "auth_not_configured",
                "SYNC_JWT_SECRET is not configured on this deployment",
            ));
        }
        let mut mac = HmacSha256::new_from_slice(self.config.jwt_secret.as_bytes())
            .map_err(|_| ServerError::Storage("hmac init failed".to_owned()))?;
        mac.update(format!("rightpass-webauthn-decoy|{account}").as_bytes());
        Ok(BASE64URL_NOPAD.encode(&mac.finalize().into_bytes()))
    }

    /// `POST /v2/recovery/register` `{ verifier, meta, generation, webauthn? }`.
    pub(super) async fn recovery_register_body(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoveryRegisterResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"verifier\", \"meta\", \"generation\"}",
            ));
        };
        let Some(meta_val) = obj.get("meta").filter(|v| v.is_object()) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"verifier\", \"meta\", \"generation\"}",
            ));
        };
        let Some(verifier) = obj
            .get("verifier")
            .and_then(serde_json::Value::as_str)
            .and_then(decode_fixed_hex::<32>)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "verifier must be 32 bytes of lower-case hex",
            ));
        };
        // Reject non-canonical y >= p and small-order Ed25519 verifiers at registration.
        if !check_strict_ed25519_pubkey(&verifier) {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "verifier must be a valid canonical Ed25519 public key",
            ));
        }
        let Some(generation) = obj
            .get("generation")
            .and_then(serde_json::Value::as_u64)
            .filter(|&g| g <= MAX_SEQUENCE)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "generation must be a non-negative integer",
            ));
        };
        let meta_json =
            serde_json::to_string(meta_val).map_err(|e| ServerError::Encoding(e.to_string()))?;
        if meta_json.len() > RECOVERY_META_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "meta too large",
            ));
        }
        let replace_webauthn = obj.contains_key("webauthn");
        let creds = validate_webauthn_credentials(&self.verifier, obj.get("webauthn")).await?;
        let webauthn_json =
            serde_json::to_string(&creds).map_err(|e| ServerError::Encoding(e.to_string()))?;

        match self
            .store
            .register_recovery(
                scope,
                caller,
                RegisterRecoveryInput {
                    verifier: &verifier,
                    generation,
                    meta_json: &meta_json,
                    replace_webauthn,
                    webauthn_json: &webauthn_json,
                    now_ms,
                    max_step: RECOVERY_MAX_STEP,
                },
            )
            .await?
        {
            RegisterRecoveryResult::Registered { generation } => {
                Ok(RecoveryRegisterResponse { generation })
            }
            RegisterRecoveryResult::GenerationTooHigh => Err(ServerError::refused(
                422,
                "generation_too_high",
                "generation is too far above the stored one",
            )),
            RegisterRecoveryResult::GenerationRegressed => Err(ServerError::refused(
                409,
                "generation_regressed",
                "generation is below the stored one",
            )),
            RegisterRecoveryResult::TokenRevoked => Err(ServerError::refused(
                401,
                "token_revoked",
                "account was erased; sign in again",
            )),
            RegisterRecoveryResult::EraseInProgress => Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            )),
            RegisterRecoveryResult::DeviceRevoked => Err(ServerError::refused(
                401,
                "device_revoked",
                "this device is not on the account",
            )),
            RegisterRecoveryResult::DeviceTokenNeeded => Err(ServerError::refused(
                401,
                "device_token_needed",
                "sign in with the device key",
            )),
        }
    }

    /// `POST /v2/recovery/challenge` `{ account, lookup }`.
    pub(super) async fn recovery_challenge_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoveryChallengeResponse> {
        let (account, obj) = parse_recovery_account_body(body)?;
        let Some(lookup) = obj
            .get("lookup")
            .and_then(serde_json::Value::as_str)
            .filter(|s| decode_fixed_hex::<32>(s).is_some())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "lookup must be 32 bytes of lower-case hex",
            ));
        };
        let app = self.recovery_app()?;
        let scope = Scope::for_authenticated_principal(app, &account)?;

        let challenge = random_hex_32()?;
        let expires_at = now_ms.saturating_add(RECOVERY_CHALLENGE_TTL_MS);
        self.store
            .store_recovery_challenge(&scope, "challenge", &challenge, lookup, now_ms, expires_at)
            .await?;
        Ok(RecoveryChallengeResponse {
            challenge,
            audience: origin.to_owned(),
            expires_at,
        })
    }

    /// `POST /v2/recovery/webauthn/challenge` `{ account }`.
    pub(super) async fn recovery_webauthn_challenge_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoveryWebAuthnChallengeResponse> {
        let (account, _) = parse_recovery_account_body(body)?;
        let app = self.recovery_app()?;
        let scope = Scope::for_authenticated_principal(app, &account)?;

        let challenge = random_hex_32()?;
        let expires_at = now_ms.saturating_add(RECOVERY_CHALLENGE_TTL_MS);
        let stored_webauthn = self
            .store
            .store_recovery_challenge(&scope, "webauthn", &challenge, "", now_ms, expires_at)
            .await?;
        let mut credential_ids: Vec<String> = match stored_webauthn {
            Some(raw) => serde_json::from_str::<Vec<StoredCredential>>(&raw)
                .map_err(|e| ServerError::Encoding(e.to_string()))?
                .into_iter()
                .map(|c| c.id)
                .collect(),
            None => Vec::new(),
        };
        if credential_ids.is_empty() {
            credential_ids.push(self.decoy_webauthn_id(&account)?);
        }
        Ok(RecoveryWebAuthnChallengeResponse {
            challenge,
            audience: origin.to_owned(),
            expires_at,
            credential_ids,
        })
    }

    /// `POST /v2/recovery/session` `{ account, lookup, challenge, signature }`.
    pub(super) async fn recovery_session_body(
        &self,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoverySessionResponse> {
        let (account, obj) = parse_recovery_account_body(body)?;
        let Some(lookup) = obj
            .get("lookup")
            .and_then(serde_json::Value::as_str)
            .filter(|s| decode_fixed_hex::<32>(s).is_some())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "lookup must be 32 bytes of lower-case hex",
            ));
        };
        let Some(challenge) = obj
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .filter(|s| decode_fixed_hex::<32>(s).is_some())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "challenge must be 32 bytes of lower-case hex",
            ));
        };
        let Some(sig_bytes) = obj
            .get("signature")
            .and_then(serde_json::Value::as_str)
            .and_then(decode_fixed_hex::<64>)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "signature must be 64 bytes of lower-case hex",
            ));
        };

        let app = self.recovery_app()?;
        let scope = Scope::for_authenticated_principal(app, &account)?;

        let taken = self
            .store
            .consume_recovery_challenge(&scope, "challenge", challenge, lookup, now_ms)
            .await?;
        let exp = taken.as_ref().map_or(0, |t| t.expires_at);
        let msg =
            format!("rightpass-recovery/1\n{account}\n{lookup}\n{challenge}\n{origin}\n{exp}");
        // Always run a full Ed25519 verification (against a canonical dummy key/signature when
        // the challenge or account is absent) so timing does not leak account state.
        let (verify_key, verify_sig) = match taken.as_ref() {
            Some(t) => (&t.row.verifier, &sig_bytes),
            None => (&DUMMY_VERIFY_KEY, &DUMMY_SIGNATURE),
        };
        let ok = self
            .verifier
            .verify_strict(
                verify_key,
                &rightkit_vault_sync::recovery_proof_bytes(&msg),
                verify_sig,
            )
            .await?;
        let Some(t) = taken else {
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        if !ok {
            return Err(self.fail_recovery(&scope, now_ms).await?);
        }
        if self.store.load_erase_state(&scope).await?.erase_pending {
            return Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            ));
        }
        self.mint_recovery_session(&scope, t.row.generation, now_ms)
            .await
    }

    /// `POST /v2/recovery/webauthn/session` `{ account, challenge, assertion }`.
    pub(super) async fn recovery_webauthn_session_body(
        &self,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoverySessionResponse> {
        let (account, obj) = parse_recovery_account_body(body)?;
        let Some(challenge) = obj
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .filter(|s| decode_fixed_hex::<32>(s).is_some())
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "challenge must be 32 bytes of lower-case hex",
            ));
        };
        let assertion = parse_assertion(obj.get("assertion"))?;

        let app = self.recovery_app()?;
        let scope = Scope::for_authenticated_principal(app, &account)?;

        let Some(taken) = self
            .store
            .consume_recovery_challenge(&scope, "webauthn", challenge, "", now_ms)
            .await?
        else {
            let _ = self
                .verifier
                .verify_strict(&DUMMY_VERIFY_KEY, challenge.as_bytes(), &DUMMY_SIGNATURE)
                .await?;
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        let mut creds: Vec<StoredCredential> = serde_json::from_str(&taken.row.webauthn)
            .map_err(|e| ServerError::Encoding(e.to_string()))?;
        let Some(pos) = creds.iter().position(|c| c.id == assertion.id) else {
            let _ = self
                .verifier
                .verify_strict(&DUMMY_VERIFY_KEY, challenge.as_bytes(), &DUMMY_SIGNATURE)
                .await?;
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        let Some(cred) = creds.get(pos) else {
            let _ = self
                .verifier
                .verify_strict(&DUMMY_VERIFY_KEY, challenge.as_bytes(), &DUMMY_SIGNATURE)
                .await?;
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        let Some(new_counter) =
            verify_webauthn_assertion(&self.verifier, cred, challenge, &assertion).await?
        else {
            return Err(self.fail_recovery(&scope, now_ms).await?);
        };
        if self.store.load_erase_state(&scope).await?.erase_pending {
            return Err(ServerError::refused(
                409,
                "erase_in_progress",
                "account erase did not finish; retry DELETE /v1/sync/account",
            ));
        }
        if let Some(cred_mut) = creds.get_mut(pos) {
            cred_mut.sign_count = new_counter;
        }
        let updated_json =
            serde_json::to_string(&creds).map_err(|e| ServerError::Encoding(e.to_string()))?;
        self.store
            .update_recovery_webauthn(&scope, &updated_json)
            .await?;
        self.mint_recovery_session(&scope, taken.row.generation, now_ms)
            .await
    }

    /// `GET /v2/recovery/bundle`.
    pub(super) async fn recovery_bundle(
        &self,
        session: &AdmittedRecoverySession,
    ) -> Result<RecoveryBundleResponse> {
        let data = self.store.load_recovery_bundle(&session.scope).await?;
        let Some(row) = data.row else {
            return Err(ServerError::refused(
                401,
                "invalid_token",
                "recovery session is not valid",
            ));
        };
        if row.state != "active" || row.generation != session.generation {
            return Err(ServerError::refused(
                401,
                "invalid_token",
                "recovery session is not valid",
            ));
        }
        let roster_chars = data.roster_entries.iter().fold(0usize, |acc, e| {
            acc.saturating_add(e.len()).saturating_add(1)
        });
        if row
            .meta
            .len()
            .saturating_add(row.statements.len())
            .saturating_add(roster_chars)
            > RECOVERY_BUNDLE_MAX_CHARS
        {
            return Err(ServerError::refused(
                413,
                "bundle_too_large",
                "recovery bundle is too large",
            ));
        }
        let meta: serde_json::Value =
            serde_json::from_str(&row.meta).map_err(|e| ServerError::Encoding(e.to_string()))?;
        let statements: serde_json::Value = serde_json::from_str(&row.statements)
            .map_err(|e| ServerError::Encoding(e.to_string()))?;
        let mut roster = Vec::with_capacity(data.roster_entries.len());
        for raw in data.roster_entries {
            let val: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
            roster.push(val);
        }
        Ok(RecoveryBundleResponse {
            meta,
            roster,
            generation: row.generation,
            statements,
        })
    }

    /// `POST /v2/recovery/enroll` `{ entry, statement, newVerifier }`.
    pub(super) async fn recovery_enroll_body(
        &self,
        session: &AdmittedRecoverySession,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RecoveryEnrollResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\", \"statement\", \"newVerifier\"}",
            ));
        };
        let Some(entry_val) = obj.get("entry").filter(|v| v.is_object()) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\", \"statement\", \"newVerifier\"}",
            ));
        };
        let Some(statement_val) = obj.get("statement").filter(|v| v.is_object()) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\", \"statement\", \"newVerifier\"}",
            ));
        };
        let Some(new_verifier) = obj
            .get("newVerifier")
            .and_then(serde_json::Value::as_str)
            .and_then(decode_fixed_hex::<32>)
        else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "newVerifier must be 32 bytes of lower-case hex",
            ));
        };
        // Reject non-canonical y >= p and small-order Ed25519 verifiers on rotation.
        if !check_strict_ed25519_pubkey(&new_verifier) {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "newVerifier must be a valid canonical Ed25519 public key",
            ));
        }
        let statement_json = serde_json::to_string(statement_val)
            .map_err(|e| ServerError::Encoding(e.to_string()))?;
        if statement_json.len() > RECOVERY_STATEMENT_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "statement too large",
            ));
        }

        let Some(row) = self.store.load_recovery_row(&session.scope).await? else {
            return Err(ServerError::refused(
                403,
                "recovery_consumed",
                "this recovery code was already used",
            ));
        };
        if row.state != "active" || row.generation != session.generation {
            return Err(ServerError::refused(
                403,
                "recovery_consumed",
                "this recovery code was already used",
            ));
        }
        if new_verifier == row.verifier {
            return Err(ServerError::refused(
                422,
                "verifier_reused",
                "enrolling needs a new verifier",
            ));
        }
        let mut statements: Vec<serde_json::Value> = serde_json::from_str(&row.statements)
            .map_err(|e| ServerError::Encoding(e.to_string()))?;
        if statements.len() >= RECOVERY_MAX_STATEMENTS {
            return Err(ServerError::refused(
                409,
                "recovery_history_full",
                "too many recoveries on record; register again from a signed-in device",
            ));
        }

        if !self
            .store
            .claim_recovery_enroll(&session.scope, session.generation, now_ms)
            .await?
        {
            if self
                .store
                .load_erase_state(&session.scope)
                .await?
                .erase_pending
            {
                return Err(ServerError::refused(
                    409,
                    "erase_in_progress",
                    "account erase did not finish; retry DELETE /v1/sync/account",
                ));
            }
            return Err(ServerError::refused(
                403,
                "recovery_consumed",
                "this recovery code was already used",
            ));
        }

        let outcome = match self
            .append_roster_value(
                &session.scope,
                RosterWriteGuard::Recovery {
                    generation: session.generation,
                },
                entry_val,
                now_ms,
            )
            .await
        {
            Ok(res) => res.outcome,
            Err(err) => {
                let _ = self
                    .store
                    .release_recovery_enroll(&session.scope, session.generation, now_ms)
                    .await;
                return Err(err);
            }
        };

        statements.push(statement_val.clone());
        let statements_json =
            serde_json::to_string(&statements).map_err(|e| ServerError::Encoding(e.to_string()))?;
        let generation = self
            .store
            .complete_recovery_enroll(
                &session.scope,
                CompleteRecoveryEnrollInput {
                    generation: session.generation,
                    new_verifier: &new_verifier,
                    statements_json: &statements_json,
                    session_token_hash: &session.token_hash_hex,
                    now_ms,
                },
            )
            .await?;
        Ok(RecoveryEnrollResponse {
            outcome,
            generation,
        })
    }

    pub(super) async fn admit_pair_caller(
        &self,
        authorization: Option<&str>,
        client_ip: Option<&str>,
        now_ms: i64,
    ) -> Result<PairCaller> {
        let header = authorization.unwrap_or("");
        if let Some(secret_hex) = header.strip_prefix("Pair ") {
            if let Some(secret_bytes) = decode_fixed_hex::<16>(secret_hex) {
                self.throttle_ip("pair", client_ip, PAIR_IP_PER_MIN, now_ms)
                    .await?;
                let mut hasher = Sha256::new();
                hasher.update(secret_bytes);
                let digest = hasher.finalize();
                let secret_hash: Hash = digest.into();
                return Ok(PairCaller::NewDevice { secret_hash });
            }
        }
        if header.starts_with("Bearer ") {
            let principal = self.authenticate_header(authorization, now_ms)?;
            let scope = principal.scope()?;
            self.admit_principal(&principal, &scope, 1, now_ms).await?;
            return Ok(PairCaller::Approver {
                scope,
                erase_cutoff_ms: principal.erase_cutoff_ms(),
            });
        }
        Err(ServerError::refused(
            401,
            "missing_token",
            "a pairing secret or a bearer token is required",
        ))
    }
}
