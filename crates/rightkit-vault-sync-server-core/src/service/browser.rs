//! `POST /v2/auth/challenge`, `/prove` and `/rotate`: how a browser with no enrolled device reads a
//! single-owner vault (contract C2). A ticket gets the salt and a challenge and nothing else; the
//! signature the master password makes over that challenge gets a short read-only session.

use data_encoding::HEXLOWER;
use serde::Serialize;

use super::*;
use crate::auth::{mint_proof_token, DEVICE_SESSION_TTL_S};
use crate::worker_auth::{
    proof_transcript_in, rotate_transcript_in, DecodedTicket, KdfCost, Ticket, WorkerAuthRecord,
    ACTION_PROVE, PROOF_CHALLENGE_TTL_S, TICKET_CLOCK_SKEW_S,
};

/// Who is asking for a challenge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChallengeCaller {
    /// An access ticket, verified when the request is executed (it names the origin).
    Ticket(String),
    Device(Scope),
}

/// Who sent a rotate. A proof with the old key and a recovery ticket travel in the body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RotateCaller {
    Anyone,
    Device(Scope),
}

#[derive(Debug, Serialize)]
pub struct AuthChallengeResponse {
    pub salt: String,
    pub kdf: serde_json::Value,
    pub nonce: String,
    /// Unix seconds, the value the proof signs.
    pub expires_at: u64,
}

/// The answer `parse_session` in `rightkit-vault-sync` reads.
#[derive(Debug, Serialize)]
pub struct AuthProveResponse {
    pub session: String,
    /// Unix seconds.
    pub expires_at: u64,
}

#[derive(Debug, Serialize)]
pub struct AuthRotateResponse {
    pub rotated: bool,
}

fn bad_request() -> ServerError {
    ServerError::refused(400, "bad_request", "the request body is malformed")
}

fn proof_refused() -> ServerError {
    ServerError::refused(401, "proof_refused", "the proof does not verify")
}

fn ticket_refused() -> ServerError {
    ServerError::refused(401, "ticket_refused", "the ticket is not valid here")
}

fn text_field<'a>(
    obj: &'a serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<&'a str> {
    obj.get(name).and_then(serde_json::Value::as_str)
}

fn json_object(body: &[u8]) -> Result<serde_json::Map<String, serde_json::Value>> {
    match serde_json::from_slice(body) {
        Ok(serde_json::Value::Object(map)) => Ok(map),
        _ => Err(bad_request()),
    }
}

/// `{"public_key": hex32, "salt": hex16, "kdf": {memory_kib, iterations, lanes}}`, as
/// `registration` in `rightkit-vault-sync` writes it.
pub(super) fn parse_registration(
    obj: &serde_json::Map<String, serde_json::Value>,
) -> Result<WorkerAuthRecord> {
    let public_key = text_field(obj, "public_key")
        .and_then(decode_fixed_hex::<32>)
        .filter(check_strict_ed25519_pubkey)
        .ok_or_else(bad_request)?;
    let salt_hex = text_field(obj, "salt")
        .filter(|s| decode_fixed_hex::<16>(s).is_some())
        .ok_or_else(bad_request)?
        .to_owned();
    let kdf: KdfCost = obj
        .get("kdf")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .filter(KdfCost::in_bounds)
        .ok_or_else(bad_request)?;
    let kdf_json = serde_json::to_string(&kdf).map_err(|_| bad_request())?;
    Ok(WorkerAuthRecord {
        public_key,
        salt_hex,
        kdf_json,
    })
}

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    pub(super) async fn admit_auth_route(
        &self,
        method: &str,
        path: &str,
        authorization: Option<&str>,
        client_ip: Option<&str>,
        now_ms: i64,
    ) -> Result<AdmittedRoute> {
        let unknown = || ServerError::refused(404, "not_found", "unknown route");
        if !self.config.single_owner
            || !matches!(
                path,
                "challenge" | "prove" | "rotate" | "header" | "enroll" | "recover"
            )
        {
            return Err(unknown());
        }
        let header_route = matches!(path, "header" | "enroll" | "recover");
        if method != "POST" && !header_route {
            return Err(ServerError::refused(405, "method_not_allowed", "use POST"));
        }
        if self.config.jwt_secret.is_empty() {
            return Err(ServerError::refused(
                503,
                "auth_not_configured",
                "SYNC_JWT_SECRET is not configured on this deployment",
            ));
        }
        let key = address_key(client_ip);
        let count = self
            .store
            .bump_throttle("ip_auth", &key, rate_window_start(now_ms))
            .await?;
        if count > DEVICE_IP_PER_MIN {
            return Err(ServerError::rate_limited(retry_after_seconds(now_ms)));
        }
        if header_route {
            return self
                .admit_header_route(method, path, authorization, now_ms)
                .await;
        }
        let bearer = authorization.and_then(|h| h.strip_prefix("Bearer "));
        match path {
            "prove" => Ok(AdmittedRoute::AuthProve { address: key }),
            "challenge" => {
                let token = bearer.ok_or_else(|| {
                    ServerError::refused(
                        401,
                        "missing_token",
                        "a ticket or device session is required",
                    )
                })?;
                let caller = if token.contains('.') {
                    ChallengeCaller::Device(self.device_scope(authorization, now_ms).await?)
                } else {
                    ChallengeCaller::Ticket(token.to_owned())
                };
                Ok(AdmittedRoute::AuthChallenge { caller })
            }
            _ => {
                // A browser may send its proof session along; it is the body that authorises then.
                let device = self
                    .authenticate_header(authorization, now_ms)
                    .is_ok_and(|p| p.device.is_some());
                let caller = if device {
                    RotateCaller::Device(self.device_scope(authorization, now_ms).await?)
                } else {
                    RotateCaller::Anyone
                };
                Ok(AdmittedRoute::AuthRotate {
                    caller,
                    address: key,
                })
            }
        }
    }

    /// The scope of an enrolled device's session.
    async fn device_scope(&self, authorization: Option<&str>, now_ms: i64) -> Result<Scope> {
        let principal = self.authenticate_header(authorization, now_ms)?;
        let scope = principal.scope()?;
        self.admit_principal(&principal, &scope, 1, now_ms).await?;
        if principal.device.is_none() {
            return Err(ServerError::refused(
                401,
                "device_token_needed",
                "sign in with the device key",
            ));
        }
        Ok(scope)
    }

    pub(super) async fn owner_scope(&self) -> Result<Scope> {
        let Some((app, account)) = self.store.load_deployment_owner().await? else {
            return Err(ServerError::refused(
                403,
                "deployment_unclaimed",
                "this single-owner deployment must be claimed before use",
            ));
        };
        Scope::for_authenticated_principal(&app, &account)
    }

    /// Verify a ticket of `domain` for this owner and origin, and spend its id.
    async fn spend_ticket(
        &self,
        domain: &str,
        raw: &str,
        owner: &Scope,
        origin: &str,
        now_ms: i64,
    ) -> Result<()> {
        let ticket = self
            .verify_ticket(domain, raw, owner, origin, now_ms)
            .await?;
        let kept_until = i64::try_from(ticket.expires_at.saturating_add(TICKET_CLOCK_SKEW_S))
            .unwrap_or(i64::MAX)
            .saturating_mul(1000);
        let id = format!("t:{}", HEXLOWER.encode(&ticket.ticket_id));
        if !self.store.insert_once(&id, kept_until).await? {
            return Err(ticket_refused());
        }
        Ok(())
    }

    /// A current ticket of `domain` for this owner and origin, not yet spent.
    pub(super) async fn verify_ticket(
        &self,
        domain: &str,
        raw: &str,
        owner: &Scope,
        origin: &str,
        now_ms: i64,
    ) -> Result<Ticket> {
        let Some(key) = self.config.ticket_public_key else {
            return Err(ServerError::refused(
                503,
                "auth_not_configured",
                "ACCESS_TICKET_PUBLIC_KEY is not configured on this deployment",
            ));
        };
        let DecodedTicket {
            ticket,
            signed,
            signature,
        } = Ticket::decode(domain, raw).ok_or_else(ticket_refused)?;
        if !self
            .verifier
            .verify_strict(&key, &signed, &signature)
            .await?
        {
            return Err(ticket_refused());
        }
        let now_s = u64::try_from(now_ms.div_euclid(1000)).unwrap_or(0);
        if !ticket.is_current(now_s)
            || ticket.account_id != owner.account()
            || ticket.worker_origin != origin
        {
            return Err(ticket_refused());
        }
        Ok(ticket)
    }

    /// A one-use nonce for a recovery signature, and its expiry in unix seconds.
    pub(super) async fn recovery_nonce(&self, now_ms: i64) -> Result<(String, u64)> {
        let random = random_hex_32()?;
        let nonce = random.get(..32).ok_or(ServerError::Corrupt)?.to_owned();
        let expires_at = u64::try_from(now_ms.div_euclid(1000))
            .unwrap_or(0)
            .saturating_add(PROOF_CHALLENGE_TTL_S);
        let expires_ms = i64::try_from(expires_at)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000);
        if !self
            .store
            .insert_once(&format!("r:{nonce}"), expires_ms)
            .await?
        {
            return Err(ServerError::Storage("nonce collision".to_owned()));
        }
        Ok((nonce, expires_at))
    }

    /// Spend a recovery nonce and require a signature over `message` by a key the user holds: the
    /// active sign-in device or an enrolled device of the roster (contracts 1.2).
    pub(super) async fn check_held_key(
        &self,
        owner: &Scope,
        nonce_hex: &str,
        signature_hex: &str,
        now_ms: i64,
        message: impl FnOnce(&[u8; 16], u64) -> Vec<u8>,
    ) -> Result<()> {
        let nonce = decode_fixed_hex::<16>(nonce_hex).ok_or_else(bad_request)?;
        let signature = decode_fixed_hex::<64>(signature_hex).ok_or_else(bad_request)?;
        let Some(expires_ms) = self
            .store
            .take_once(&format!("r:{nonce_hex}"), now_ms)
            .await?
        else {
            return Err(proof_refused());
        };
        let message = message(&nonce, u64::try_from(expires_ms / 1000).unwrap_or(0));
        let roster = self
            .store
            .load_roster(owner)
            .await?
            .ok_or_else(proof_refused)?;
        for id in roster.active_ids() {
            // A recovery device is what a printed code makes; it is not one of the keys named.
            if roster.is_recovery(&id) {
                continue;
            }
            let Some(device) = roster.device(&id) else {
                continue;
            };
            if self
                .verifier
                .verify_strict(&device.sign_key, &message, &signature)
                .await?
            {
                return Ok(());
            }
        }
        Err(proof_refused())
    }

    pub(super) async fn auth_challenge(
        &self,
        origin: &str,
        caller: &ChallengeCaller,
        now_ms: i64,
    ) -> Result<AuthChallengeResponse> {
        let owner = self.owner_scope().await?;
        match caller {
            ChallengeCaller::Ticket(raw) => {
                self.spend_ticket(
                    self.config.app.access_ticket_domain,
                    raw,
                    &owner,
                    origin,
                    now_ms,
                )
                .await?;
            }
            ChallengeCaller::Device(scope) if *scope == owner => {}
            ChallengeCaller::Device(_) => return Err(proof_refused()),
        }
        let Some(record) = self.store.load_worker_auth(&owner).await? else {
            return Err(ServerError::refused(
                409,
                "proof_not_configured",
                "no sign-in key is registered; open the vault on an enrolled device",
            ));
        };
        let random = random_hex_32()?;
        let nonce = random.get(..32).ok_or(ServerError::Corrupt)?.to_owned();
        let expires_at = u64::try_from(now_ms.div_euclid(1000))
            .unwrap_or(0)
            .saturating_add(PROOF_CHALLENGE_TTL_S);
        let expires_ms = i64::try_from(expires_at)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000);
        if !self
            .store
            .insert_once(&format!("n:{nonce}"), expires_ms)
            .await?
        {
            return Err(ServerError::Storage("challenge collision".to_owned()));
        }
        Ok(AuthChallengeResponse {
            salt: record.salt_hex,
            kdf: serde_json::from_str(&record.kdf_json).map_err(|_| ServerError::Corrupt)?,
            nonce,
            expires_at,
        })
    }

    /// Count an attempt against `key`, and refuse while it is blocked.
    async fn count_attempt(&self, key: &str, now_ms: i64) -> Result<()> {
        let until = self.store.count_proof_attempt(key, now_ms).await?;
        if until > now_ms {
            let wait = until.saturating_sub(now_ms).saturating_add(999) / 1000;
            return Err(ServerError::rate_limited(u64::try_from(wait).unwrap_or(1)));
        }
        Ok(())
    }

    /// Spend the body's nonce and check its signature over what `message` builds from it. Returns
    /// the key that verified.
    async fn check_proof(
        &self,
        owner: &Scope,
        address: &str,
        obj: &serde_json::Map<String, serde_json::Value>,
        now_ms: i64,
        message: impl FnOnce(&[u8; 16], u64) -> Vec<u8>,
    ) -> Result<[u8; 32]> {
        // The address is counted for any request. The account is counted only for an attempt on a
        // challenge that was issued, which took a ticket or a device: this route asks for no
        // credential, and a stranger must not be able to lock the owner out.
        let address_key = format!("ip|{address}");
        let account_key = format!("acct|{}|{}", owner.app(), owner.account());
        self.count_attempt(&address_key, now_ms).await?;

        let nonce_hex = text_field(obj, "nonce").ok_or_else(bad_request)?;
        let nonce = decode_fixed_hex::<16>(nonce_hex).ok_or_else(bad_request)?;
        let signature = text_field(obj, "signature")
            .and_then(decode_fixed_hex::<64>)
            .ok_or_else(bad_request)?;
        let expires_ms = self
            .store
            .take_once(&format!("n:{nonce_hex}"), now_ms)
            .await?;
        if expires_ms.is_some() {
            // Before verifying, so guesses sent together cannot all pass the limit.
            self.count_attempt(&account_key, now_ms).await?;
        }
        let record = self.store.load_worker_auth(owner).await?;
        let (Some(expires_ms), Some(record)) = (expires_ms, record) else {
            return Err(proof_refused());
        };
        let message = message(&nonce, u64::try_from(expires_ms / 1000).unwrap_or(0));
        if !self
            .verifier
            .verify_strict(&record.public_key, &message, &signature)
            .await?
        {
            return Err(proof_refused());
        }
        for key in [&address_key, &account_key] {
            self.store.clear_proof_attempts(key).await?;
        }
        Ok(record.public_key)
    }

    pub(super) async fn auth_prove(
        &self,
        origin: &str,
        address: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<AuthProveResponse> {
        let owner = self.owner_scope().await?;
        let obj = json_object(body)?;
        self.check_proof(&owner, address, &obj, now_ms, |nonce, expires_at| {
            proof_transcript_in(
                self.config.app.proof_domain,
                owner.account(),
                origin,
                ACTION_PROVE,
                nonce,
                expires_at,
            )
        })
        .await?;
        let now_s = now_ms.div_euclid(1000);
        let session =
            mint_proof_token(&self.config.jwt_secret, owner.app(), owner.account(), now_s)?;
        Ok(AuthProveResponse {
            session,
            expires_at: u64::try_from(now_s.saturating_add(DEVICE_SESSION_TTL_S)).unwrap_or(0),
        })
    }

    pub(super) async fn auth_rotate(
        &self,
        origin: &str,
        caller: &RotateCaller,
        address: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<AuthRotateResponse> {
        let owner = self.owner_scope().await?;
        let obj = json_object(body)?;
        // Checked before anything is spent, so a malformed new key does not cost the caller a nonce.
        let record = parse_registration(&obj)?;
        let ticket = text_field(&obj, "recovery_ticket");
        let expected = if let Some(raw) = ticket {
            // The ticket is Orthic's word; the signature is the user's (contracts 1.2).
            self.verify_ticket(
                self.config.app.recovery_ticket_domain,
                raw,
                &owner,
                origin,
                now_ms,
            )
            .await?;
            let (Some(nonce), Some(signature)) =
                (text_field(&obj, "nonce"), text_field(&obj, "signature"))
            else {
                return Err(ServerError::refused(
                    401,
                    "proof_required",
                    "a recovery rotate needs a signature by a key you hold",
                ));
            };
            let salt = decode_fixed_hex::<16>(&record.salt_hex).ok_or_else(bad_request)?;
            let kdf: KdfCost = serde_json::from_str(&record.kdf_json).map_err(|_| bad_request())?;
            self.check_held_key(&owner, nonce, signature, now_ms, |nonce, expires_at| {
                rotate_transcript_in(
                    self.config.app.proof_domain,
                    [owner.account(), origin],
                    nonce,
                    expires_at,
                    &record.public_key,
                    &salt,
                    kdf,
                )
            })
            .await?;
            self.spend_ticket(
                self.config.app.recovery_ticket_domain,
                raw,
                &owner,
                origin,
                now_ms,
            )
            .await?;
            self.store
                .load_worker_auth(&owner)
                .await?
                .map(|r| r.public_key)
        } else if obj.contains_key("nonce") {
            let salt = decode_fixed_hex::<16>(&record.salt_hex).ok_or_else(bad_request)?;
            let kdf: KdfCost = serde_json::from_str(&record.kdf_json).map_err(|_| bad_request())?;
            let old = self
                .check_proof(&owner, address, &obj, now_ms, |nonce, expires_at| {
                    rotate_transcript_in(
                        self.config.app.proof_domain,
                        [owner.account(), origin],
                        nonce,
                        expires_at,
                        &record.public_key,
                        &salt,
                        kdf,
                    )
                })
                .await?;
            Some(old)
        } else {
            // A device may register the first key (a vault claimed before this route existed). It
            // may not replace one.
            let RotateCaller::Device(scope) = caller else {
                return Err(bad_request());
            };
            if *scope != owner || self.store.load_worker_auth(&owner).await?.is_some() {
                return Err(ServerError::refused(
                    401,
                    "proof_required",
                    "replacing the sign-in key needs a proof with the old one",
                ));
            }
            None
        };
        if !self
            .store
            .put_worker_auth(&owner, &record, expected.as_ref(), now_ms)
            .await?
        {
            return Err(ServerError::refused(
                409,
                "proof_key_changed",
                "the sign-in key changed; start again",
            ));
        }
        Ok(AuthRotateResponse { rotated: true })
    }
}
