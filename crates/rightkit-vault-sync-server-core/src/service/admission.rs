use super::*;

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    pub(super) async fn throttle_ip(
        &self,
        scope_name: &str,
        client_ip: Option<&str>,
        limit: u64,
        now_ms: i64,
    ) -> Result<()> {
        let key = address_key(client_ip);
        let window_start = rate_window_start(now_ms);
        let count = self
            .store
            .bump_throttle(&format!("ip_{scope_name}"), &key, window_start)
            .await?;
        if count > limit {
            return Err(ServerError::rate_limited(retry_after_seconds(now_ms)));
        }
        Ok(())
    }

    pub(super) async fn throttle_account(
        &self,
        scope: &Scope,
        scope_name: &str,
        limit: u64,
        now_ms: i64,
        part: &str,
    ) -> Result<()> {
        let key = if part.is_empty() {
            format!("{}|{}", scope.app(), scope.account())
        } else {
            format!("{}|{}|{part}", scope.app(), scope.account())
        };
        let window_start = rate_window_start(now_ms);
        let count = self
            .store
            .bump_throttle(&format!("acct_{scope_name}"), &key, window_start)
            .await?;
        if count > limit {
            return Err(ServerError::rate_limited(retry_after_seconds(now_ms)));
        }
        Ok(())
    }

    pub(super) async fn admit_principal(
        &self,
        principal: &Principal,
        scope: &Scope,
        rate_cost: u64,
        now_ms: i64,
    ) -> Result<()> {
        self.admit_principal_with_mode(principal, scope, rate_cost, now_ms, false, false)
            .await
    }

    /// Admission for a route that a proof session may use when it only reads (`GET`).
    pub(super) async fn admit_for(
        &self,
        method: &str,
        principal: &Principal,
        scope: &Scope,
        now_ms: i64,
    ) -> Result<()> {
        self.admit_principal_with_mode(principal, scope, 1, now_ms, false, method == "GET")
            .await
    }

    pub(super) async fn admit_principal_with_mode(
        &self,
        principal: &Principal,
        scope: &Scope,
        rate_cost: u64,
        now_ms: i64,
        allow_erase: bool,
        allow_proof: bool,
    ) -> Result<()> {
        if principal.proof && !allow_proof {
            return Err(ServerError::refused(
                403,
                "read_only",
                "a sign-in proof session may only read",
            ));
        }
        if self.config.single_owner {
            if let Some(expected_owner) = self.config.owner_account_id.as_deref() {
                if scope.account() != expected_owner {
                    return Err(ServerError::refused(
                        403,
                        "owner_mismatch",
                        "account is not the owner of this deployment",
                    ));
                }
            }
        }

        // Single batched admission read (`erased_accounts`, `rate_limits`, `v2_devices`, optional `v2_deployment_owner`).
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let snap = self
            .store
            .load_admission_snapshot(
                scope,
                principal.device.as_ref(),
                self.config.single_owner,
                rate_window_start(now_ms),
                rate_cost,
            )
            .await?;

        if self.config.single_owner {
            let Some((owner_app, owner_account)) = snap.owner else {
                return Err(ServerError::refused(
                    403,
                    "deployment_unclaimed",
                    "this single-owner deployment must be claimed before use",
                ));
            };
            if owner_app != scope.app() || owner_account != scope.account() {
                return Err(ServerError::refused(
                    403,
                    "owner_mismatch",
                    "account is not the owner of this deployment",
                ));
            }
        }

        if principal.erase && !allow_erase {
            return Err(ServerError::refused(
                403,
                "erase_only",
                "this token only deletes the account",
            ));
        }

        if !allow_erase {
            let erase_cutoff_ms = principal.erase_cutoff_ms();
            if let Some(erased_at) = snap.erased_at {
                if erased_at >= erase_cutoff_ms {
                    return Err(ServerError::refused(
                        401,
                        "token_revoked",
                        "account was erased; sign in again",
                    ));
                }
            }
            if snap.erase_pending {
                return Err(ServerError::refused(
                    409,
                    "erase_in_progress",
                    "account erase did not finish; retry DELETE /v1/sync/account",
                ));
            }
            match snap.caller_device_state {
                Some(CallerDeviceState::Active) => {}
                Some(CallerDeviceState::RevokedOrUnknown) => {
                    return Err(ServerError::refused(
                        401,
                        "device_revoked",
                        "this device is not on the account",
                    ));
                }
                None => {
                    if snap.has_any_device && !principal.proof {
                        return Err(ServerError::refused(
                            401,
                            "device_token_needed",
                            "sign in with the device key",
                        ));
                    }
                }
            }
        } else {
            // Erase admission (matching `guard.ts`): a retried erase may have removed the device
            // list already; while devices exist, require an active device token or `act: "erase"`.
            let allowed = if !snap.has_any_device {
                principal.device.is_none() || snap.erased_at.is_some()
            } else {
                principal.erase || snap.caller_device_state == Some(CallerDeviceState::Active)
            };
            if !allowed {
                let code = if principal.device.is_none() {
                    "erase_token_needed"
                } else {
                    "device_revoked"
                };
                return Err(ServerError::refused(
                    401,
                    code,
                    "this token may not delete the account",
                ));
            }
        }

        if snap.rate_count > self.config.rate_limit_per_minute {
            return Err(ServerError::rate_limited(retry_after_seconds(now_ms)));
        }
        Ok(())
    }

    /// `POST /v2/owner/claim` body processing after IP throttle and claim secret verification.
    pub(super) async fn claim_owner_body(
        &self,
        body: &[u8],
        now_ms: i64,
    ) -> Result<OwnerClaimResponse> {
        let raw_body: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ServerError::refused(400, "bad_json", "request body is not valid JSON"))?;
        let Some(obj) = raw_body.as_object() else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\": {...}}",
            ));
        };
        let Some(entry_val) = obj.get("entry").filter(|v| v.is_object()) else {
            return Err(ServerError::refused(
                400,
                "bad_request",
                "body must be {\"entry\": {...}}",
            ));
        };

        let app = match obj.get("app") {
            None => self.config.recovery_app.clone().unwrap_or_default(),
            Some(serde_json::Value::String(s)) => s.trim().to_owned(),
            Some(_) => String::new(),
        };
        if app.is_empty() || !self.config.allowed_apps.contains(&app) {
            return Err(ServerError::refused(
                403,
                "app_not_allowed",
                "app is not enabled on this deployment",
            ));
        }

        let worker_auth = match obj.get("worker_auth") {
            None => None,
            Some(serde_json::Value::Object(map)) => Some(browser::parse_registration(map)?),
            Some(_) => {
                return Err(ServerError::refused(
                    400,
                    "bad_request",
                    "worker_auth must be an object",
                ))
            }
        };

        let (entry, entry_json) = parse_roster_entry_value(entry_val)?;
        if !valid_name(&entry.account) {
            return Err(ServerError::refused(
                400,
                "bad_entry",
                "account must match [A-Za-z0-9._:@-]{1,128}",
            ));
        }
        if let Some(expected_owner) = self.config.owner_account_id.as_deref() {
            if entry.account != expected_owner {
                return Err(ServerError::refused(
                    403,
                    "owner_mismatch",
                    "account does not match configured deployment owner",
                ));
            }
        }
        if entry.seq != 1
            || entry.action != Action::Enroll
            || entry.signer != entry.device
            || entry.pairing.is_some()
            || !entry.subject_signature.is_empty()
            || entry.prev_hash != ZERO_HASH
            || entry.log_seq != 0
            || entry.log_link != ZERO_HASH
        {
            return Err(ServerError::refused(
                422,
                "bad_root",
                "the first entry must be a root self-enrolment at seq 1",
            ));
        }
        if DeviceId::derive(&entry.sign_key, &entry.enc_key) != entry.device {
            return Err(ServerError::refused(
                422,
                "device_id_mismatch",
                "device id does not match its keys",
            ));
        }
        // Reject non-canonical y >= p and small-order public keys at enrolment.
        if !check_strict_ed25519_pubkey(&entry.sign_key) {
            return Err(ServerError::refused(
                422,
                "bad_signature",
                "root device signature does not verify",
            ));
        }
        if let Some(expected_sign_key) = self.config.owner_root_sign_key {
            let mut diff = 0u8;
            for (&a, &b) in entry.sign_key.iter().zip(expected_sign_key.iter()) {
                diff |= a ^ b;
            }
            if diff != 0 {
                return Err(ServerError::refused(
                    403,
                    "owner_key_mismatch",
                    "root signing key does not match configured deployment owner",
                ));
            }
        }
        let Ok(sig_bytes): core::result::Result<[u8; 64], _> =
            entry.signature.as_slice().try_into()
        else {
            return Err(ServerError::refused(
                400,
                "bad_entry",
                "signature must be 64 bytes of lower-case hex",
            ));
        };
        let verified = self
            .verifier
            .verify_strict(&entry.sign_key, &entry.signing_bytes(), &sig_bytes)
            .await?;
        if !verified {
            return Err(ServerError::refused(
                422,
                "bad_signature",
                "root device signature does not verify",
            ));
        }

        let scope = Scope::for_authenticated_principal(&app, &entry.account)?;
        let hash = entry.hash();
        match self
            .store
            .claim_owner(&scope, &entry, &hash, &entry_json, now_ms)
            .await?
        {
            ClaimOwnerResult::Claimed => {}
            ClaimOwnerResult::AlreadyClaimed => {
                return Err(ServerError::refused(
                    409,
                    "deployment_already_claimed",
                    "deployment is already claimed; sign in with an enrolled device",
                ));
            }
        }

        // If this write fails the vault is claimed without a key; the root device registers it
        // through `POST /v2/auth/rotate`.
        if let Some(record) = worker_auth {
            self.store
                .put_worker_auth(&scope, &record, None, now_ms)
                .await?;
        }

        let now_s = now_ms.div_euclid(1000);
        let token = mint_device_token(
            &self.config.jwt_secret,
            &app,
            &entry.account,
            &entry.device,
            now_s,
        )?;
        Ok(OwnerClaimResponse {
            outcome: "claimed",
            app,
            account: entry.account,
            device: entry.device.as_str().to_owned(),
            head_seq: 1,
            head_hash: hash,
            token,
            expires_in: DEVICE_SESSION_TTL_S,
        })
    }
}
