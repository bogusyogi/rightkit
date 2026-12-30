use super::*;

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    /// Match route + method and run authentication, throttling, and admission BEFORE reading any request body.
    pub async fn admit_route(
        &self,
        method: &str,
        path: &str,
        authorization: Option<&str>,
        client_ip: Option<&str>,
        now_ms: i64,
    ) -> Result<AdmittedRoute> {
        self.admit_route_with_headers(
            method,
            path,
            RouteHeaders {
                authorization,
                client_ip,
                ..RouteHeaders::default()
            },
            now_ms,
        )
        .await
    }

    /// Match route + method and run authentication, header validation, throttling, and admission
    /// BEFORE reading any request body.
    pub async fn admit_route_with_headers(
        &self,
        method: &str,
        path: &str,
        headers: RouteHeaders<'_>,
        now_ms: i64,
    ) -> Result<AdmittedRoute> {
        let authorization = headers.authorization;
        let client_ip = headers.client_ip;
        let trimmed = path.trim_end_matches('/');

        if trimmed == "/v1/sync/health" {
            if method != "GET" {
                return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
            }
            return Ok(AdmittedRoute::HealthV1);
        }

        if trimmed == "/v1/sync/account" {
            if method != "DELETE" {
                return Err(ServerError::refused(
                    405,
                    "method_not_allowed",
                    "use DELETE",
                ));
            }
            let principal = self.authenticate_header_raw(authorization, now_ms)?;
            if headers.x_rightkit_confirm != Some("erase-account") {
                return Err(ServerError::refused(
                    400,
                    "confirmation_required",
                    "send header x-rightkit-confirm: erase-account",
                ));
            }
            let scope = principal.scope()?;
            self.admit_principal_with_mode(&principal, &scope, 1, now_ms, true, false)
                .await?;
            return Ok(AdmittedRoute::EraseAccount { scope });
        }

        if let Some(rest) = trimmed.strip_prefix("/v1/sync/zones/") {
            let parts: Vec<&str> = rest.split('/').collect();
            enum V1ZoneAction<'a> {
                Prepare(&'a str),
                Changes(&'a str),
                Save(&'a str),
                GetRecord(&'a str, &'a str),
            }
            let action = match parts.as_slice() {
                [raw_zone] if !raw_zone.is_empty() => V1ZoneAction::Prepare(raw_zone),
                [raw_zone, "changes"] if !raw_zone.is_empty() => V1ZoneAction::Changes(raw_zone),
                [raw_zone, "save"] if !raw_zone.is_empty() => V1ZoneAction::Save(raw_zone),
                [raw_zone, "records", raw_name] if !raw_zone.is_empty() && !raw_name.is_empty() => {
                    V1ZoneAction::GetRecord(raw_zone, raw_name)
                }
                _ => return Err(ServerError::refused(404, "not_found", "unknown route")),
            };
            match action {
                V1ZoneAction::Prepare(_) | V1ZoneAction::Save(_) if method != "POST" => {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                V1ZoneAction::Changes(_) | V1ZoneAction::GetRecord(_, _) if method != "GET" => {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                _ => {}
            }
            let principal = self.authenticate_header(authorization, now_ms)?;
            let scope = principal.scope()?;
            self.admit_for(method, &principal, &scope, now_ms).await?;

            let decode_zone = |raw: &str| -> Result<String> {
                let decoded = percent_decode_path_segment(raw)
                    .filter(|z| is_valid_v1_zone(z))
                    .ok_or_else(|| ServerError::refused(400, "bad_zone", "invalid zone name"))?;
                Ok(decoded)
            };

            return match action {
                V1ZoneAction::Prepare(raw_zone) => Ok(AdmittedRoute::ZonePrepare {
                    scope,
                    erase_cutoff_ms: principal.erase_cutoff_ms(),
                    device: principal.device,
                    zone: decode_zone(raw_zone)?,
                }),
                V1ZoneAction::Changes(raw_zone) => Ok(AdmittedRoute::ZoneChanges {
                    scope,
                    zone: decode_zone(raw_zone)?,
                }),
                V1ZoneAction::Save(raw_zone) => Ok(AdmittedRoute::ZoneSave {
                    scope,
                    erase_cutoff_ms: principal.erase_cutoff_ms(),
                    device: principal.device,
                    zone: decode_zone(raw_zone)?,
                }),
                V1ZoneAction::GetRecord(raw_zone, raw_name) => {
                    let zone = decode_zone(raw_zone)?;
                    let name = percent_decode_path_segment(raw_name)
                        .filter(|n| is_valid_v1_name(n))
                        .ok_or_else(|| {
                            ServerError::refused(400, "bad_name", "invalid record name")
                        })?;
                    Ok(AdmittedRoute::ZoneGetRecord { scope, zone, name })
                }
            };
        }

        if let Some(rest) = trimmed.strip_prefix("/v2/auth/") {
            return self
                .admit_auth_route(method, rest, authorization, client_ip, now_ms)
                .await;
        }

        if trimmed == "/v2/files" || trimmed.starts_with("/v2/files/") {
            let principal = self.authenticate_header(authorization, now_ms)?;
            let scope = principal.scope()?;
            self.admit_for(method, &principal, &scope, now_ms).await?;

            if trimmed == "/v2/files" {
                if method != "GET" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                return Ok(AdmittedRoute::ListFiles { scope });
            }
            let name = trimmed.strip_prefix("/v2/files/").unwrap_or("");
            if name == "delete" {
                if method != "POST" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                return Ok(AdmittedRoute::DeleteFiles { scope });
            }
            if decode_fixed_hex::<16>(name).is_none() {
                return Err(ServerError::refused(404, "not_found", "unknown route"));
            }
            if method == "GET" {
                return Ok(AdmittedRoute::GetFile {
                    scope,
                    id: name.to_owned(),
                });
            }
            if method == "POST" {
                let declared_u64 = headers
                    .content_length
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .filter(|&n| (1..=MAX_SEQUENCE).contains(&n));
                let sha256 = headers
                    .x_rightkit_sha256
                    .and_then(|v| decode_fixed_hex::<32>(v.trim()));
                let (Some(declared_u64), Some(sha256)) = (declared_u64, sha256) else {
                    return Err(ServerError::refused(
                        400,
                        "bad_request",
                        "a file needs content-length and x-rightkit-sha256",
                    ));
                };
                let max_file_u64 =
                    u64::try_from(MAX_FILE_BYTES).map_err(|_| ServerError::Corrupt)?;
                if declared_u64 > max_file_u64 {
                    return Err(ServerError::refused(
                        413,
                        "body_too_large",
                        "the file is too large",
                    ));
                }
                let _ = self.require_blobs()?;
                return Ok(AdmittedRoute::PutFile {
                    scope,
                    erase_cutoff_ms: principal.erase_cutoff_ms(),
                    id: name.to_owned(),
                    declared_size: declared_u64,
                    sha256,
                });
            }
            return Err(ServerError::refused(
                405,
                "method_not_allowed",
                "use GET or POST",
            ));
        }
        if let Some(rest) = trimmed.strip_prefix("/v2/pair/") {
            let (slot_raw, is_messages) = match rest.strip_suffix("/messages") {
                Some(s) if !s.contains('/') => (s, true),
                None if !rest.contains('/') => (rest, false),
                _ => return Err(ServerError::refused(404, "not_found", "unknown route")),
            };
            if decode_fixed_hex::<16>(slot_raw).is_none() {
                return Err(ServerError::refused(
                    400,
                    "bad_slot",
                    "slot must be 32 lower-case hex characters",
                ));
            }
            let slot = slot_raw.to_owned();
            if !is_messages {
                if method == "POST" {
                    if !authorization.is_some_and(|h| h.starts_with("Bearer ")) {
                        return Err(ServerError::refused(
                            401,
                            "missing_token",
                            "the approver opens a slot with its sync token",
                        ));
                    }
                    let principal = self.authenticate_header(authorization, now_ms)?;
                    let scope = principal.scope()?;
                    self.admit_principal(&principal, &scope, 1, now_ms).await?;
                    self.throttle_ip("pair_open", client_ip, PAIR_OPEN_PER_IP, now_ms)
                        .await?;
                    self.throttle_account(&scope, "pair_open", PAIR_OPEN_PER_ACCOUNT, now_ms, "")
                        .await?;
                    return Ok(AdmittedRoute::PairOpen {
                        scope,
                        erase_cutoff_ms: principal.erase_cutoff_ms(),
                        device: principal.device,
                        slot,
                    });
                }
                if method == "DELETE" {
                    let caller = self
                        .admit_pair_caller(authorization, client_ip, now_ms)
                        .await?;
                    return Ok(AdmittedRoute::PairDelete { slot, caller });
                }
                return Err(ServerError::refused(
                    405,
                    "method_not_allowed",
                    "use POST or DELETE",
                ));
            }
            if method == "POST" {
                let caller = self
                    .admit_pair_caller(authorization, client_ip, now_ms)
                    .await?;
                return Ok(AdmittedRoute::PairPostMessage {
                    slot,
                    caller,
                    client_ip: client_ip.map(str::to_owned),
                });
            }
            if method == "GET" {
                let caller = self
                    .admit_pair_caller(authorization, client_ip, now_ms)
                    .await?;
                return Ok(AdmittedRoute::PairGetMessages { slot, caller });
            }
            return Err(ServerError::refused(
                405,
                "method_not_allowed",
                "use GET or POST",
            ));
        }

        if trimmed.starts_with("/v2/recovery/") {
            let recovery_app = self.recovery_app()?;
            // A vault with an account service (Ward, or any app named in `APP_PROFILE`) recovers only through `/v2/auth` (contracts
            // 1.2), so the code-only routes are not served there. Registration stays.
            let has_accounts = self.config.app.id != "ward"
                || self.config.allowed_apps.contains("ward")
                || self.config.recovery_app.as_deref() == Some("ward");
            if trimmed != "/v2/recovery/register" {
                if self.config.ticket_public_key.is_some() {
                    return Err(ServerError::refused(404, "not_found", "unknown route"));
                }
                if self.config.single_owner && has_accounts {
                    return Err(ServerError::refused(
                        503,
                        "auth_not_configured",
                        "ACCESS_TICKET_PUBLIC_KEY is not configured on this deployment",
                    ));
                }
            }
            return match trimmed {
                "/v2/recovery/register" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    let principal = self.authenticate_header(authorization, now_ms)?;
                    let scope = principal.scope()?;
                    self.admit_principal(&principal, &scope, 1, now_ms).await?;
                    if principal.app != recovery_app {
                        return Err(ServerError::refused(
                            403,
                            "app_not_allowed",
                            "recovery is not enabled for this app",
                        ));
                    }
                    Ok(AdmittedRoute::RecoveryRegister {
                        scope,
                        erase_cutoff_ms: principal.erase_cutoff_ms(),
                        device: principal.device,
                    })
                }
                "/v2/recovery/challenge" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryChallenge)
                }
                "/v2/recovery/webauthn/challenge" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryWebAuthnChallenge)
                }
                "/v2/recovery/session" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoverySession)
                }
                "/v2/recovery/webauthn/session" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryWebAuthnSession)
                }
                "/v2/recovery/bundle" => {
                    if method != "GET" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                    }
                    self.throttle_ip("recovery_bundle", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    let session = self
                        .authenticate_recovery_session(authorization, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryBundle { session })
                }
                "/v2/recovery/enroll" => {
                    if method != "POST" {
                        return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                    }
                    self.throttle_ip("recovery_enroll", client_ip, RECOVERY_IP_PER_MIN, now_ms)
                        .await?;
                    let session = self
                        .authenticate_recovery_session(authorization, now_ms)
                        .await?;
                    Ok(AdmittedRoute::RecoveryEnroll { session })
                }
                _ => Err(ServerError::refused(404, "not_found", "unknown route")),
            };
        }

        match trimmed {
            "/v2/sync/health" => {
                if method != "GET" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                Ok(AdmittedRoute::Health)
            }
            "/v2/owner/claim" => {
                if !self.config.single_owner {
                    return Err(ServerError::refused(404, "not_found", "unknown route"));
                }
                if method != "POST" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                if self.config.jwt_secret.is_empty() {
                    return Err(ServerError::refused(
                        503,
                        "auth_not_configured",
                        "SYNC_JWT_SECRET is not configured on this deployment",
                    ));
                }
                self.throttle_ip("owner_claim", client_ip, CLAIM_IP_PER_MIN, now_ms)
                    .await?;
                if self.config.enrolment_claim_secret.is_some() {
                    verify_claim_secret(
                        authorization,
                        self.config.enrolment_claim_secret.as_deref(),
                    )?;
                } else if self.config.owner_root_sign_key.is_none() {
                    verify_claim_secret(authorization, None)?;
                }
                Ok(AdmittedRoute::OwnerClaim)
            }
            "/v2/device/challenge" | "/v2/device/session" => {
                if !self
                    .config
                    .recovery_app
                    .as_deref()
                    .is_some_and(|app| self.config.allowed_apps.contains(app))
                {
                    return Err(ServerError::refused(
                        403,
                        "app_not_allowed",
                        "device sign-in is not enabled on this worker",
                    ));
                }
                if method != "POST" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                self.throttle_ip("device", client_ip, DEVICE_IP_PER_MIN, now_ms)
                    .await?;
                if trimmed == "/v2/device/challenge" {
                    Ok(AdmittedRoute::DeviceChallenge)
                } else {
                    Ok(AdmittedRoute::DeviceSession)
                }
            }
            "/v2/sync/roster" => {
                if method != "GET" && method != "POST" {
                    return Err(ServerError::refused(
                        405,
                        "method_not_allowed",
                        "use GET or POST",
                    ));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_for(method, &principal, &scope, now_ms).await?;
                if method == "GET" {
                    Ok(AdmittedRoute::ListRoster { scope })
                } else {
                    Ok(AdmittedRoute::AppendRoster {
                        scope,
                        erase_cutoff_ms: principal.erase_cutoff_ms(),
                        device: principal.device,
                    })
                }
            }
            "/v2/sync/checkpoints" => {
                if method != "GET" && method != "POST" {
                    return Err(ServerError::refused(
                        405,
                        "method_not_allowed",
                        "use GET or POST",
                    ));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_for(method, &principal, &scope, now_ms).await?;
                if method == "GET" {
                    Ok(AdmittedRoute::ListCheckpoints { scope })
                } else {
                    Ok(AdmittedRoute::PutCheckpoint {
                        scope,
                        erase_cutoff_ms: principal.erase_cutoff_ms(),
                    })
                }
            }
            "/v2/sync/log/push" => {
                if method != "POST" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_principal(&principal, &scope, 1, now_ms).await?;
                Ok(AdmittedRoute::PushLog {
                    scope,
                    erase_cutoff_ms: principal.erase_cutoff_ms(),
                })
            }
            "/v2/sync/log" => {
                if method != "GET" {
                    return Err(ServerError::refused(405, "method_not_allowed", "use GET"));
                }
                let principal = self.authenticate_header(authorization, now_ms)?;
                let scope = principal.scope()?;
                self.admit_for(method, &principal, &scope, now_ms).await?;
                Ok(AdmittedRoute::PullLog {
                    scope,
                    device: principal.device,
                })
            }
            _ => Err(ServerError::refused(404, "not_found", "unknown route")),
        }
    }

    /// Execute an already-admitted route against the bounded request body (or an explicit streaming
    /// [`BlobStore::PutSource`] for `POST /v2/files/{id}`), origin, and query string.
    pub async fn execute_route_with_blob_source(
        &self,
        admitted: AdmittedRoute,
        query: Option<&str>,
        origin: &str,
        body: &[u8],
        put_source: Option<B::PutSource>,
        now_ms: i64,
    ) -> Result<HttpResponse> {
        let cap = admitted.max_body_bytes();
        if cap > 0 && body.len() > cap {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "request body too large",
            ));
        }

        match admitted {
            AdmittedRoute::HealthV1 => Ok(HttpResponse::json(200, &self.health_v1(), &[])),
            AdmittedRoute::Health => Ok(HttpResponse::json(200, &self.health_v2().await?, &[])),
            AdmittedRoute::OwnerClaim => {
                let claimed = self.claim_owner_body(body, now_ms).await?;
                Ok(HttpResponse::json(201, &claimed, &[]))
            }
            AdmittedRoute::DeviceChallenge => {
                let res = self.device_challenge_body(origin, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::DeviceSession => {
                let res = self.device_session_body(origin, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::AuthChallenge { caller } => {
                let res = self.auth_challenge(origin, &caller, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::AuthProve { address } => {
                let res = self.auth_prove(origin, &address, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::AuthRotate { caller, address } => {
                let res = self
                    .auth_rotate(origin, &caller, &address, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::AuthHeader { reader } => {
                let res = self.auth_header(origin, &reader, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::AuthRecover { ticket } => {
                let res = self.auth_recover(origin, &ticket, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PutAuthHeader { scope } => {
                let res = self.put_auth_header(&scope, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::AuthEnroll {
                scope,
                erase_cutoff_ms,
            } => {
                let res = self
                    .auth_enroll(&scope, erase_cutoff_ms, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ListRoster { scope } => {
                let params = parse_query(query)?;
                let after = parse_after(params.get("after").map(String::as_str))?;
                let limit = parse_limit(params.get("limit").map(String::as_str))?;
                let page = self.list_roster(&scope, after, limit).await?;
                Ok(HttpResponse::json(200, &page, &[]))
            }
            AdmittedRoute::AppendRoster {
                scope,
                erase_cutoff_ms,
                device,
            } => {
                let guard = RosterWriteGuard::Caller(CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                });
                let res = self.append_roster_body(&scope, guard, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ListCheckpoints { scope } => {
                let res = self.list_checkpoints(&scope).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PutCheckpoint {
                scope,
                erase_cutoff_ms,
            } => {
                let res = self
                    .put_checkpoint_body(&scope, erase_cutoff_ms, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PairOpen {
                scope,
                erase_cutoff_ms,
                device,
                slot,
            } => {
                let caller = CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                };
                let (status, res) = self
                    .open_pair_slot_body(&scope, caller, &slot, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(status, &res, &[]))
            }
            AdmittedRoute::PairDelete { slot, caller } => {
                let res = self.delete_pair_slot(&slot, &caller, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PairPostMessage {
                slot,
                caller,
                client_ip,
            } => {
                let res = self
                    .post_pair_message_body(&slot, &caller, client_ip.as_deref(), body, now_ms)
                    .await?;
                Ok(HttpResponse::json(201, &res, &[]))
            }
            AdmittedRoute::PairGetMessages { slot, caller } => {
                let res = self
                    .get_pair_messages(&slot, &caller, query, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryRegister {
                scope,
                erase_cutoff_ms,
                device,
            } => {
                let caller = CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                };
                let res = self
                    .recovery_register_body(&scope, caller, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryChallenge => {
                let res = self.recovery_challenge_body(origin, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryWebAuthnChallenge => {
                let res = self
                    .recovery_webauthn_challenge_body(origin, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoverySession => {
                let res = self.recovery_session_body(origin, body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryWebAuthnSession => {
                let res = self.recovery_webauthn_session_body(body, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryBundle { session } => {
                let res = self.recovery_bundle(&session).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::RecoveryEnroll { session } => {
                let res = self.recovery_enroll_body(&session, body, now_ms).await?;
                Ok(HttpResponse::json(201, &res, &[]))
            }
            AdmittedRoute::ListFiles { scope } => {
                let res = self.list_files(&scope, query, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::GetFile { scope, id } => {
                self.check_file_live(&scope, &id, now_ms).await?;
                self.get_file(&scope, &id).await
            }
            AdmittedRoute::PutFile {
                scope,
                erase_cutoff_ms,
                id,
                declared_size,
                sha256,
            } => {
                let Some(source) = put_source else {
                    return Err(ServerError::refused(
                        400,
                        "bad_request",
                        "file upload requires a request body",
                    ));
                };
                let res = self
                    .put_file_stream(
                        &scope,
                        erase_cutoff_ms,
                        &id,
                        FileUpload {
                            declared_size,
                            sha256,
                            ttl_ms: parse_query(query)?
                                .get("class")
                                .and_then(|c| self.config.file_class_ttl_ms.get(c).copied()),
                            source,
                        },
                        now_ms,
                    )
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::DeleteFiles { scope } => {
                let res = self.delete_files_body(&scope, body).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::EraseAccount { scope } => {
                let res = self.erase_account(&scope, now_ms).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ZonePrepare {
                scope,
                erase_cutoff_ms,
                device,
                zone,
            } => {
                let caller = CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                };
                let res = self
                    .prepare_zone_route(&scope, caller, &zone, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ZoneChanges { scope, zone } => {
                let res = self.fetch_zone_changes(&scope, &zone, query).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ZoneGetRecord { scope, zone, name } => {
                let res = self.fetch_zone_record(&scope, &zone, &name).await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::ZoneSave {
                scope,
                erase_cutoff_ms,
                device,
                zone,
            } => {
                let caller = CallerGuard {
                    erase_cutoff_ms,
                    device: device.as_ref(),
                };
                let res = self
                    .save_zone_records(&scope, caller, &zone, body, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &res, &[]))
            }
            AdmittedRoute::PushLog {
                scope,
                erase_cutoff_ms,
            } => {
                let raw_body: serde_json::Value = serde_json::from_slice(body).map_err(|_| {
                    ServerError::refused(400, "bad_json", "request body is not valid JSON")
                })?;
                let Some(ops) = raw_body
                    .as_object()
                    .and_then(|obj| obj.get("ops"))
                    .and_then(serde_json::Value::as_array)
                else {
                    return Err(ServerError::refused(
                        400,
                        "bad_batch",
                        "body must be {\"ops\": [...]}",
                    ));
                };
                let write = self
                    .push_raw_ops_with_cutoff(&scope, ops, erase_cutoff_ms, now_ms)
                    .await?;
                Ok(HttpResponse::json(200, &write, &[]))
            }
            AdmittedRoute::PullLog {
                scope,
                device: caller_device,
            } => {
                let params = parse_query(query)?;
                let after = parse_after(params.get("after").map(String::as_str))?;
                let limit = parse_limit(params.get("limit").map(String::as_str))?;
                let device = parse_device(params.get("device").map(String::as_str))?;
                let accepts_compacted = params.get("compacted").is_some_and(|v| v == "1");
                if accepts_compacted {
                    if let Some(caller_device) = caller_device.as_ref() {
                        self.store.record_log_reader(&scope, caller_device).await?;
                    }
                }
                let page = self.pull_log(&scope, after, limit, device.as_ref()).await?;
                if !accepts_compacted
                    && page
                        .ops
                        .iter()
                        .any(|o| o.op.kind == OpKind::Put && o.op.ciphertext.is_empty())
                {
                    return Err(ServerError::refused(
                        409,
                        "client_too_old",
                        "this log has been compacted; update the app",
                    ));
                }
                Ok(HttpResponse::json(200, &page, &[]))
            }
        }
    }
}

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore<PutSource = Vec<u8>>> SyncService<S, V, B> {
    /// Execute an already-admitted route against a buffered byte slice (native hosts and tests).
    pub async fn execute_route(
        &self,
        admitted: AdmittedRoute,
        query: Option<&str>,
        origin: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<HttpResponse> {
        let put_source = if matches!(admitted, AdmittedRoute::PutFile { .. }) {
            Some(body.to_vec())
        } else {
            None
        };
        self.execute_route_with_blob_source(admitted, query, origin, body, put_source, now_ms)
            .await
    }

    /// Pure HTTP router for `rightkit-sync-v2/1` routes (including strict `/v2/` CORS).
    pub async fn handle_request(&self, req: HttpRequest) -> HttpResponse {
        let cors = self.cors_plan(&req.path, &req.origin, req.origin_header.as_deref());
        if let Some(early) = self.preflight_response(&req.method, &cors) {
            return early;
        }
        let mut resp = match self.route(req).await {
            Ok(resp) => resp,
            Err(err) => HttpResponse::from_error(&err),
        };
        self.apply_cors(&mut resp, &cors);
        resp
    }

    pub(super) async fn route(&self, req: HttpRequest) -> Result<HttpResponse> {
        let admitted = self
            .admit_route_with_headers(
                &req.method,
                &req.path,
                RouteHeaders {
                    authorization: req.authorization.as_deref(),
                    client_ip: req.client_ip.as_deref(),
                    x_rightkit_confirm: req.x_rightkit_confirm.as_deref(),
                    x_rightkit_sha256: req.x_rightkit_sha256.as_deref(),
                    content_length: req.content_length.as_deref(),
                },
                req.now_ms,
            )
            .await?;
        self.execute_route(
            admitted,
            req.query.as_deref(),
            &req.origin,
            &req.body,
            req.now_ms,
        )
        .await
    }
}
