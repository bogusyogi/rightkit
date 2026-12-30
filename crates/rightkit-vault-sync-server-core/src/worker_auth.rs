//! Browser sign-in to a single-owner Worker: the access and recovery tickets the account service
//! signs (contract C3) and the proof the master password makes over a one-use challenge (C2).
//!
//! This module owns both byte formats. The account service signs tickets with [`Ticket::signed_bytes`];
//! the Worker checks them with [`Ticket::decode`]. A client signs [`proof_transcript`].

use async_trait::async_trait;
use data_encoding::BASE64URL_NOPAD;
use rightkit_account_client::WARD;

use crate::auth::Scope;
use crate::error::Result;

pub const ACCESS_TICKET_DOMAIN: &str = WARD.access_ticket_domain;
/// Contract C3 names only the access ticket. A recovery ticket (C4) uses the same layout under its own
/// domain so one can never be presented as the other.
pub const RECOVERY_TICKET_DOMAIN: &str = WARD.recovery_ticket_domain;
/// Contracts v1.4: a recovery session token bound to [`ACCOUNT_SERVICE_ORIGIN`], accepted only at
/// `/login/bind`, never sent to or accepted by a user's sync Worker.
pub const RECOVERY_SESSION_DOMAIN: &str = WARD.recovery_session_domain;
/// Contracts v1.3: a level-1 account session token accepted only at the account service
/// (`/cf/provision`, `/login/bind`), never sent to or accepted by a user's sync Worker.
pub const LEVEL1_SESSION_DOMAIN: &str = WARD.level1_session_domain;
/// Origin bound into [`LEVEL1_SESSION_DOMAIN`] and [`RECOVERY_SESSION_DOMAIN`] tickets.
pub const ACCOUNT_SERVICE_ORIGIN: &str = WARD.account_origin;
pub const PROOF_DOMAIN: &str = WARD.proof_domain;
pub const ACTION_PROVE: &str = "prove";
pub const ACTION_ROTATE: &str = "rotate";
pub const ACTION_RECOVER: &str = "recover";

pub const TICKET_MAX_LIFETIME_S: u64 = 600;
pub const TICKET_CLOCK_SKEW_S: u64 = 60;
pub const PROOF_CHALLENGE_TTL_S: u64 = 60;
pub const PROOF_MAX_FAILURES: u64 = 5;
pub const PROOF_WINDOW_MS: i64 = 60_000;
pub const PROOF_MAX_BLOCK_MS: i64 = 3_600_000;
/// A block level is forgotten after this long without an attempt or a block.
pub const PROOF_LEVEL_MEMORY_MS: i64 = 86_400_000;
pub const AUTH_BODY_MAX_BYTES: usize = 4096;
/// Largest serialised KDF settings object a registration may carry.
/// The cost bounds clients accept (`KdfParams` in `rightkit-password-vault`); memory is never below
/// 64 MiB (C1).
pub const KDF_MEMORY_KIB: std::ops::RangeInclusive<u32> = 65_536..=1_048_576;
pub const KDF_ITERATIONS: std::ops::RangeInclusive<u32> = 2..=16;
pub const KDF_LANES: std::ops::RangeInclusive<u32> = 1..=16;
/// Largest vault header the Worker keeps and largest body that stores one.
pub const VAULT_HEADER_MAX_BYTES: usize = 256 * 1024;

const MAX_TICKET_CHARS: usize = 2048;

fn lp(out: &mut Vec<u8>, bytes: &[u8]) {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
}

fn take_lp<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (len, tail) = rest.split_first_chunk::<4>()?;
    let len = usize::try_from(u32::from_be_bytes(*len)).ok()?;
    if len > tail.len() {
        return None;
    }
    let (value, tail) = tail.split_at(len);
    *rest = tail;
    Some(value)
}

/// The signed fields of a ticket. `worker_origin` is empty before a vault has been set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub account_id: String,
    pub worker_origin: String,
    pub ticket_id: [u8; 16],
    pub expires_at: u64,
}

/// A parsed ticket whose signature the caller still has to verify.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTicket {
    pub ticket: Ticket,
    pub signed: Vec<u8>,
    pub signature: [u8; 64],
}

impl Ticket {
    pub fn signed_bytes(&self, domain: &str) -> Vec<u8> {
        let mut out = Vec::new();
        lp(&mut out, domain.as_bytes());
        lp(&mut out, self.account_id.as_bytes());
        lp(&mut out, self.worker_origin.as_bytes());
        lp(&mut out, &self.ticket_id);
        out.extend_from_slice(&self.expires_at.to_be_bytes());
        out
    }

    /// `base64url(signed bytes || signature)`, no padding.
    pub fn encode(&self, domain: &str, signature: &[u8; 64]) -> String {
        let mut out = self.signed_bytes(domain);
        out.extend_from_slice(signature);
        BASE64URL_NOPAD.encode(&out)
    }

    /// Parse a ticket of exactly `domain`. Does not verify the signature or the expiry.
    pub fn decode(domain: &str, raw: &str) -> Option<DecodedTicket> {
        if raw.len() > MAX_TICKET_CHARS {
            return None;
        }
        let bytes = BASE64URL_NOPAD.decode(raw.as_bytes()).ok()?;
        let (signed, signature) = bytes.split_last_chunk::<64>()?;
        let mut rest = signed;
        if take_lp(&mut rest)? != domain.as_bytes() {
            return None;
        }
        let account_id = std::str::from_utf8(take_lp(&mut rest)?).ok()?.to_owned();
        let worker_origin = std::str::from_utf8(take_lp(&mut rest)?).ok()?.to_owned();
        let ticket_id: [u8; 16] = take_lp(&mut rest)?.try_into().ok()?;
        let expires_at = u64::from_be_bytes(rest.try_into().ok()?);
        Some(DecodedTicket {
            ticket: Ticket {
                account_id,
                worker_origin,
                ticket_id,
                expires_at,
            },
            signed: signed.to_vec(),
            signature: *signature,
        })
    }

    /// Unexpired, and not minted for longer than a ticket may live.
    pub fn is_current(&self, now_s: u64) -> bool {
        self.expires_at > now_s
            && self.expires_at
                <= now_s
                    .saturating_add(TICKET_MAX_LIFETIME_S)
                    .saturating_add(TICKET_CLOCK_SKEW_S)
    }
}

/// The bytes a proof key signs (C2). `expires_at` is unix seconds, as the challenge response gives it.
pub fn proof_transcript(
    account_id: &str,
    worker_origin: &str,
    action: &str,
    nonce: &[u8; 16],
    expires_at: u64,
) -> Vec<u8> {
    proof_transcript_in(
        PROOF_DOMAIN,
        account_id,
        worker_origin,
        action,
        nonce,
        expires_at,
    )
}

/// [`proof_transcript`] under another app's proof domain.
pub fn proof_transcript_in(
    domain: &str,
    account_id: &str,
    worker_origin: &str,
    action: &str,
    nonce: &[u8; 16],
    expires_at: u64,
) -> Vec<u8> {
    let mut out = Vec::new();
    lp(&mut out, domain.as_bytes());
    lp(&mut out, account_id.as_bytes());
    lp(&mut out, worker_origin.as_bytes());
    lp(&mut out, action.as_bytes());
    lp(&mut out, nonce);
    out.extend_from_slice(&expires_at.to_be_bytes());
    out
}

/// The Argon2id cost a registration carries, in the field names of `KdfParams`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KdfCost {
    pub memory_kib: u32,
    pub iterations: u32,
    pub lanes: u32,
}

impl KdfCost {
    pub fn in_bounds(&self) -> bool {
        KDF_MEMORY_KIB.contains(&self.memory_kib)
            && KDF_ITERATIONS.contains(&self.iterations)
            && KDF_LANES.contains(&self.lanes)
    }
}

/// The bytes a rotate signs (contracts 1.1): the `rotate` transcript followed by the key and the
/// settings the Worker is asked to store, so neither can be swapped on the way.
pub fn rotate_transcript(
    account_id: &str,
    worker_origin: &str,
    nonce: &[u8; 16],
    expires_at: u64,
    new_public_key: &[u8; 32],
    new_salt: &[u8; 16],
    new_kdf: KdfCost,
) -> Vec<u8> {
    rotate_transcript_in(
        PROOF_DOMAIN,
        [account_id, worker_origin],
        nonce,
        expires_at,
        new_public_key,
        new_salt,
        new_kdf,
    )
}

/// [`rotate_transcript`] under another app's proof domain.
/// `vault` is the account id and the Worker origin.
pub fn rotate_transcript_in(
    domain: &str,
    vault: [&str; 2],
    nonce: &[u8; 16],
    expires_at: u64,
    new_public_key: &[u8; 32],
    new_salt: &[u8; 16],
    new_kdf: KdfCost,
) -> Vec<u8> {
    let mut out = proof_transcript_in(domain, vault[0], vault[1], ACTION_ROTATE, nonce, expires_at);
    lp(&mut out, new_public_key);
    lp(&mut out, new_salt);
    for value in [new_kdf.memory_kib, new_kdf.iterations, new_kdf.lanes] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    out
}

/// What the Worker keeps to check a proof. `salt` and `kdf` go back to a caller holding a ticket;
/// `public_key` never leaves the store on any route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerAuthRecord {
    pub public_key: [u8; 32],
    pub salt_hex: String,
    pub kdf_json: String,
}

/// Storage for proof keys, one-use ids and the failed-proof throttle.
#[async_trait(?Send)]
pub trait AuthStore {
    async fn load_worker_auth(&self, scope: &Scope) -> Result<Option<WorkerAuthRecord>>;
    /// Write `record` only if the stored key is still `expected` (`None`: no key stored yet).
    async fn put_worker_auth(
        &self,
        scope: &Scope,
        record: &WorkerAuthRecord,
        expected: Option<&[u8; 32]>,
        now_ms: i64,
    ) -> Result<bool>;
    /// Record a one-use id. `false` if it was already recorded.
    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool>;
    /// Remove an unexpired one-use id, returning its expiry. A second call returns `None`.
    async fn take_once(&self, id: &str, now_ms: i64) -> Result<Option<i64>>;
    /// Count one proof attempt against `key` before it is verified, in one atomic step, and return
    /// the time the key is blocked until (`0` or a past time: not blocked).
    async fn count_proof_attempt(&self, key: &str, now_ms: i64) -> Result<i64>;
    /// Forget the failures of `key` after a proof that verified.
    async fn clear_proof_attempts(&self, key: &str) -> Result<()>;
    /// The public vault header a member last stored, as JSON text.
    async fn load_vault_header(&self, scope: &Scope) -> Result<Option<String>>;
    async fn put_vault_header(&self, scope: &Scope, header: &str, now_ms: i64) -> Result<()>;
}

/// SQL shared by the SQLite and D1 backends.
pub mod sql {
    pub const SCHEMA: &str = include_str!("sql/worker_auth.sql");

    pub const LOAD_AUTH: &str = "SELECT public_key, salt, kdf FROM v2_worker_auth
         WHERE app = ?1 AND account_id = ?2";
    pub const INSERT_AUTH: &str =
        "INSERT INTO v2_worker_auth (app, account_id, public_key, salt, kdf, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (app, account_id) DO NOTHING RETURNING 1 AS n";
    pub const REPLACE_AUTH: &str =
        "UPDATE v2_worker_auth SET public_key = ?3, salt = ?4, kdf = ?5, updated_at = ?6
         WHERE app = ?1 AND account_id = ?2 AND public_key = ?7 RETURNING 1 AS n";
    pub const INSERT_ONCE: &str = "INSERT INTO v2_auth_once (id, expires_at) VALUES (?1, ?2)
         ON CONFLICT (id) DO NOTHING RETURNING expires_at";
    pub const TAKE_ONCE: &str =
        "DELETE FROM v2_auth_once WHERE id = ?1 AND expires_at >= ?2 RETURNING expires_at";
    /// `?1` key, `?2` now in ms. Every right-hand side reads the row as it was before the update.
    /// Five attempts in 60 s pass; the sixth blocks for 60 s, doubling each time up to an hour.
    pub const COUNT_ATTEMPT: &str =
        "INSERT INTO v2_proof_throttle (key, window_start, failures, level, blocked_until)
         VALUES (?1, ?2, 1, 0, 0)
         ON CONFLICT (key) DO UPDATE SET
           window_start = CASE
             WHEN blocked_until > ?2 THEN window_start
             WHEN ?2 - window_start >= 60000 OR failures >= 5 THEN ?2
             ELSE window_start END,
           failures = CASE
             WHEN blocked_until > ?2 THEN failures
             WHEN ?2 - window_start >= 60000 THEN 1
             WHEN failures >= 5 THEN 0
             ELSE failures + 1 END,
           level = CASE
             WHEN blocked_until > ?2 THEN level
             WHEN ?2 - window_start < 60000 AND failures >= 5 THEN MIN(level + 1, 6)
             WHEN ?2 - MAX(blocked_until, window_start) >= 86400000 THEN 0
             ELSE level END,
           blocked_until = CASE
             WHEN blocked_until > ?2 THEN blocked_until
             WHEN ?2 - window_start < 60000 AND failures >= 5 THEN ?2 + MIN(60000 << level, 3600000)
             ELSE blocked_until END
         RETURNING blocked_until";
    pub const CLEAR_ATTEMPTS: &str = "DELETE FROM v2_proof_throttle WHERE key = ?1";
    pub const PRUNE_ONCE: &str = "DELETE FROM v2_auth_once WHERE expires_at < ?1";
    /// `?1` is now minus [`super::PROOF_LEVEL_MEMORY_MS`].
    pub const PRUNE_ATTEMPTS: &str =
        "DELETE FROM v2_proof_throttle WHERE window_start < ?1 AND blocked_until < ?1";
    pub const ERASE_AUTH: &str = "DELETE FROM v2_worker_auth WHERE app = ?1 AND account_id = ?2";
    pub const HEADER_SCHEMA: &str = include_str!("sql/vault_header.sql");
    pub const LOAD_HEADER: &str =
        "SELECT header FROM v2_vault_header WHERE app = ?1 AND account_id = ?2";
    pub const PUT_HEADER: &str = "INSERT INTO v2_vault_header (app, account_id, header, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (app, account_id) DO UPDATE SET header = ?3, updated_at = ?4";
    pub const ERASE_HEADER: &str = "DELETE FROM v2_vault_header WHERE app = ?1 AND account_id = ?2";
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use crate::ServiceConfig;
    use rightkit_account_client::{PRANA, WARD};

    fn hex(bytes: &[u8]) -> String {
        data_encoding::HEXLOWER.encode(bytes)
    }

    /// Taken from 0.2.0 before profiles existed. A change here locks Ward's users out.
    #[test]
    fn ward_tickets_and_proofs_are_the_released_bytes() {
        let ticket = Ticket {
            account_id: "acct_made_up".to_owned(),
            worker_origin: "https://w.example.test".to_owned(),
            ticket_id: [7; 16],
            expires_at: 1_900_000_000,
        };
        let tail = "0000000c616363745f6d6164655f75700000001668747470733a2f2f772e6578616d706c652e74657374000000100707070707070707070707070707070700000000713fb300";
        for (domain, head) in [
            (
                ACCESS_TICKET_DOMAIN,
                "00000015574152442d4143434553532d5449434b45542d5631",
            ),
            (
                RECOVERY_TICKET_DOMAIN,
                "00000017574152442d5245434f564552592d5449434b45542d5631",
            ),
            (
                RECOVERY_SESSION_DOMAIN,
                "00000018574152442d5245434f564552592d53455353494f4e2d5631",
            ),
            (
                LEVEL1_SESSION_DOMAIN,
                "00000016574152442d4c4556454c312d53455353494f4e2d5631",
            ),
        ] {
            assert_eq!(hex(&ticket.signed_bytes(domain)), format!("{head}{tail}"));
        }
        let proof = proof_transcript(
            "acct_made_up",
            "https://w.example.test",
            ACTION_PROVE,
            &[7; 16],
            1_900_000_000,
        );
        assert_eq!(hex(&proof), "00000013574152442d574f524b45522d415554482d56310000000c616363745f6d6164655f75700000001668747470733a2f2f772e6578616d706c652e746573740000000570726f7665000000100707070707070707070707070707070700000000713fb300");
        assert_eq!(ACCOUNT_SERVICE_ORIGIN, "https://ward.orthiclabs.com");
    }

    #[test]
    fn the_worker_takes_its_app_from_app_profile_and_refuses_an_unknown_one() {
        let app = |value: Option<&'static str>| {
            ServiceConfig::from_env_lookup(move |name| match name {
                "APP_PROFILE" => value.map(str::to_owned),
                "SYNC_JWT_SECRET" => Some("made-up-jwt-secret-0123456789abcdef".to_owned()),
                "ALLOWED_APPS" => Some("ward".to_owned()),
                _ => None,
            })
            .map(|config| config.app)
        };
        assert!(app(None).is_ok_and(|a| a == &WARD));
        assert!(app(Some("prana")).is_ok_and(|a| a == &PRANA));
        assert!(app(Some("pranna")).is_err());
    }
}
