//! `/v2/auth/header` and `/v2/auth/enroll`: what a new browser needs once it has proved the master
//! password. `rightkit_vault_sync::account_device` is the reference for their bodies (contracts 1.1).
//!
//! | Route | Behind | Body or answer |
//! | --- | --- | --- |
//! | `POST /v2/auth/header` | device session | `{header, recovery_wraps, record}` |
//! | `GET /v2/auth/header` | proof session or device session | `{header, roster, wraps, recovery_wraps, record}` |
//! | `GET /v2/auth/header` | recovery ticket | `{recovery_wraps, nonce, expires_at}` |
//! | `POST /v2/auth/recover` `{nonce, signature}` | recovery ticket and a held key | the full state, and a second `nonce`, `expires_at` |
//! | `POST /v2/auth/enroll` | proof session | `{entry}` |
//!
//! Contracts 1.2: a recovery ticket alone opens nothing. The signature is by the sign-in device (or an
//! enrolled one) over the C2 transcript with action `recover`; the ticket is spent only by `rotate`.

use serde_json::{json, Value};

use super::*;
use crate::worker_auth::{proof_transcript_in, ACTION_RECOVER, VAULT_HEADER_MAX_BYTES};

/// The zone `rightkit-vault-sync` keeps key wraps in.
const WRAP_ZONE: &str = "wraps";
const WRAP_PAGE: usize = 500;
/// Bounds the reads of one request: this many pages of wraps.
const MAX_WRAP_PAGES: usize = 20;

/// Who is reading the header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderReader {
    Session(Scope),
    /// Verified when the request is executed (it names the origin).
    RecoveryTicket(String),
}

fn bad_request() -> ServerError {
    ServerError::refused(400, "bad_request", "the request body is malformed")
}

impl<S: SyncStore, V: Ed25519Verifier, B: BlobStore> SyncService<S, V, B> {
    pub(super) async fn admit_header_route(
        &self,
        method: &str,
        path: &str,
        authorization: Option<&str>,
        now_ms: i64,
    ) -> Result<AdmittedRoute> {
        if !matches!(
            (path, method),
            ("header", "GET" | "POST") | ("enroll" | "recover", "POST")
        ) {
            return Err(ServerError::refused(
                405,
                "method_not_allowed",
                "method not allowed",
            ));
        }
        if path == "header" && method == "GET" {
            // A ticket has no dot; a session token does.
            if let Some(ticket) = authorization
                .and_then(|h| h.strip_prefix("Bearer "))
                .filter(|t| !t.contains('.'))
            {
                return Ok(AdmittedRoute::AuthHeader {
                    reader: HeaderReader::RecoveryTicket(ticket.to_owned()),
                });
            }
        }
        if path == "recover" {
            let ticket = authorization
                .and_then(|h| h.strip_prefix("Bearer "))
                .ok_or_else(|| {
                    ServerError::refused(401, "missing_token", "a recovery ticket is required")
                })?;
            return Ok(AdmittedRoute::AuthRecover {
                ticket: ticket.to_owned(),
            });
        }
        let principal = self.authenticate_header(authorization, now_ms)?;
        let scope = principal.scope()?;
        // Enrolling is the one thing a proof session writes; the sign-in device's signature, which
        // only the opened vault can make, is what authorises it.
        let proof_allowed = method == "GET" || path == "enroll";
        self.admit_principal_with_mode(&principal, &scope, 1, now_ms, false, proof_allowed)
            .await?;
        match (path, method) {
            ("header", "GET") => Ok(AdmittedRoute::AuthHeader {
                reader: HeaderReader::Session(scope),
            }),
            ("header", _) => {
                if principal.device.is_none() {
                    return Err(ServerError::refused(
                        401,
                        "device_token_needed",
                        "sign in with the device key",
                    ));
                }
                Ok(AdmittedRoute::PutAuthHeader { scope })
            }
            _ => {
                if !principal.proof {
                    return Err(ServerError::refused(
                        401,
                        "proof_required",
                        "enrolling a browser needs a proof session",
                    ));
                }
                Ok(AdmittedRoute::AuthEnroll {
                    scope,
                    erase_cutoff_ms: principal.erase_cutoff_ms(),
                })
            }
        }
    }

    pub(super) async fn auth_header(
        &self,
        origin: &str,
        reader: &HeaderReader,
        now_ms: i64,
    ) -> Result<Value> {
        match reader {
            HeaderReader::Session(scope) => self.header_state(scope).await,
            // The ticket alone: the wraps, which only the printed code or the passkey opens.
            HeaderReader::RecoveryTicket(raw) => {
                let owner = self.owner_scope().await?;
                self.verify_ticket(
                    self.config.app.recovery_ticket_domain,
                    raw,
                    &owner,
                    origin,
                    now_ms,
                )
                .await?;
                let kept: Value = self
                    .store
                    .load_vault_header(&owner)
                    .await?
                    .and_then(|raw| serde_json::from_str(&raw).ok())
                    .unwrap_or(Value::Null);
                let (nonce, expires_at) = self.recovery_nonce(now_ms).await?;
                Ok(json!({
                    "recovery_wraps": kept.get("recovery_wraps").cloned().unwrap_or(json!([])),
                    "nonce": nonce,
                    "expires_at": expires_at,
                }))
            }
        }
    }

    /// `POST /v2/auth/recover`: the full state for a ticket and a signature by a held key.
    pub(super) async fn auth_recover(
        &self,
        origin: &str,
        ticket: &str,
        body: &[u8],
        now_ms: i64,
    ) -> Result<Value> {
        let owner = self.owner_scope().await?;
        self.verify_ticket(
            self.config.app.recovery_ticket_domain,
            ticket,
            &owner,
            origin,
            now_ms,
        )
        .await?;
        let value: Value = serde_json::from_slice(body).map_err(|_| bad_request())?;
        let field = |name: &str| value.get(name).and_then(Value::as_str);
        let (Some(nonce), Some(signature)) = (field("nonce"), field("signature")) else {
            return Err(bad_request());
        };
        self.check_held_key(&owner, nonce, signature, now_ms, |nonce, expires_at| {
            proof_transcript_in(
                self.config.app.proof_domain,
                owner.account(),
                origin,
                ACTION_RECOVER,
                nonce,
                expires_at,
            )
        })
        .await?;
        let mut answer = self.header_state(&owner).await?;
        let (nonce, expires_at) = self.recovery_nonce(now_ms).await?;
        let map = answer.as_object_mut().ok_or(ServerError::Corrupt)?;
        map.insert("nonce".to_owned(), json!(nonce));
        map.insert("expires_at".to_owned(), json!(expires_at));
        Ok(answer)
    }

    pub(super) async fn header_state(&self, scope: &Scope) -> Result<Value> {
        let Some(stored) = self.store.load_vault_header(scope).await? else {
            return Err(ServerError::refused(
                404,
                "no_header",
                "no vault header is stored; open the vault on an enrolled device",
            ));
        };
        let mut answer: Value = serde_json::from_str(&stored).map_err(|_| ServerError::Corrupt)?;
        let roster = self.store.load_roster(scope).await?;
        let entries: &[RosterEntry] = roster.as_ref().map_or(&[], Roster::entries);
        let wraps = match &roster {
            Some(roster) => self.sign_in_wraps(scope, roster).await?,
            None => Vec::new(),
        };
        let map = answer.as_object_mut().ok_or(ServerError::Corrupt)?;
        map.insert(
            "roster".to_owned(),
            serde_json::to_value(entries).map_err(|e| ServerError::Encoding(e.to_string()))?,
        );
        map.insert("wraps".to_owned(), Value::Array(wraps));
        Ok(answer)
    }

    /// The key wraps addressed to an active sign-in device.
    async fn sign_in_wraps(&self, scope: &Scope, roster: &Roster) -> Result<Vec<Value>> {
        let recipients = roster.sign_in_devices();
        let mut wraps = Vec::new();
        if recipients.is_empty() {
            return Ok(wraps);
        }
        let mut since = 0u64;
        for _ in 0..MAX_WRAP_PAGES {
            let Some((_, records)) = self
                .store
                .fetch_zone_changes(scope, WRAP_ZONE, since, WRAP_PAGE)
                .await?
            else {
                break;
            };
            let Some(last) = records.last() else {
                break;
            };
            since = last.seq;
            let full = records.len() == WRAP_PAGE;
            for record in records {
                // A record that is not a wrap is passed over; the client verifies what it gets.
                let Some(wrap) = record
                    .enc
                    .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
                else {
                    continue;
                };
                let for_sign_in = wrap
                    .get("recipient")
                    .and_then(Value::as_str)
                    .is_some_and(|to| recipients.iter().any(|id| id.as_str() == to));
                if for_sign_in {
                    wraps.push(wrap);
                }
            }
            if !full {
                break;
            }
        }
        Ok(wraps)
    }

    pub(super) async fn put_auth_header(
        &self,
        scope: &Scope,
        body: &[u8],
        now_ms: i64,
    ) -> Result<Value> {
        let value: Value = serde_json::from_slice(body).map_err(|_| bad_request())?;
        let header = value
            .get("header")
            .filter(|h| h.is_object())
            .ok_or_else(bad_request)?;
        let recovery_wraps = value
            .get("recovery_wraps")
            .filter(|w| w.is_array())
            .ok_or_else(bad_request)?;
        let record = value.get("record").unwrap_or(&Value::Null);
        let kept = json!({"header": header, "recovery_wraps": recovery_wraps, "record": record})
            .to_string();
        if kept.len() > VAULT_HEADER_MAX_BYTES {
            return Err(ServerError::refused(
                413,
                "body_too_large",
                "the vault header is too large",
            ));
        }
        self.store.put_vault_header(scope, &kept, now_ms).await?;
        Ok(json!({"saved": true}))
    }

    pub(super) async fn auth_enroll(
        &self,
        scope: &Scope,
        erase_cutoff_ms: i64,
        body: &[u8],
        now_ms: i64,
    ) -> Result<RosterAppendResponse> {
        let value: Value = serde_json::from_slice(body).map_err(|_| bad_request())?;
        let entry_value = value
            .get("entry")
            .filter(|e| e.is_object())
            .ok_or_else(bad_request)?;
        let (entry, _) = parse_roster_entry_value(entry_value)?;
        let refused = || {
            ServerError::refused(
                403,
                "sign_in_only",
                "only an enrolment signed by the sign-in device is taken here",
            )
        };
        let roster = self.store.load_roster(scope).await?.ok_or_else(refused)?;
        if entry.action != Action::Enroll
            || !roster.is_active(&entry.signer)
            || !roster.is_sign_in(&entry.signer)
            // It may enrol a browser, not another key that never syncs.
            || entry.pairing == Some(PairingProof::SIGN_IN)
            || entry.pairing == Some(PairingProof::RECOVERY)
        {
            return Err(refused());
        }
        // Naming the signer as the caller makes the append atomically require it to be active.
        let guard = RosterWriteGuard::Caller(CallerGuard {
            erase_cutoff_ms,
            device: Some(&entry.signer),
        });
        self.append_roster_value(scope, guard, entry_value, now_ms)
            .await
    }
}
