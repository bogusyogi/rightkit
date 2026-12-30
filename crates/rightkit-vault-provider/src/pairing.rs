//! A phone joins an account with another device's invitation, for every host: [`PhoneJoin`] is the order of the calls
//! and the relay, [`Joiner`] the new device's side of `rk-pair/1`. The keys, the code, the sealed bundle and the roster
//! are `rightkit-vault-sync`'s. The C ABI (`rkvp_pair_join_*`, `rkvp_join_*`) and Android are wrappers over these.
//!
//! The public helpers below are also used by the FFI's recovery and sync calls.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rightkit_vault_sync::wire::{base64_decode, base64_encode};
use rightkit_vault_sync::{
    open_bundle, Action, Config as SyncConfig, DeviceId, DeviceKeys, EnrollTranscript,
    Error as SyncError, KeyBookMeta, NewDeviceSession, PairingOffer, PairingProof, Roster,
    RosterEntry, Snapshot, SyncClient, MAX_WRONG_CODES, ZERO_HASH,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::error::Failure;
use crate::net::{host_of, Http};
use crate::status::Status;
use crate::{phone, signin};

const MAX_ROSTER_ENTRIES: usize = 256;
const MAX_BUNDLE_BYTES: usize = 256 * 1024;
const CODE_DIGITS: usize = 6;
const PASTE_SLOT: &str = "paste";
const INVITATION_TAG: &str = "RPI1";
/// How long a pairing lives from its begin. The invitation carries no expiry, so this is the lifetime the approving
/// side uses (`PAIRING_TTL` in `rightkit-vault-sync`'s driver).
const PAIRING_TTL: Duration = Duration::from_secs(600);

/// Pre-reserved initial capacity for secret-bearing JSON replies (pairing/recovery).
const SECRET_JSON_INITIAL_CAP: usize = 4096;

/// Writer that appends secret-bearing JSON bytes into a `Zeroizing<Vec<u8>>` without ever letting
/// raw `Vec` reallocation free an unzeroed heap block.
struct ZeroizingWriter(Zeroizing<Vec<u8>>);

impl ZeroizingWriter {
    fn with_capacity(capacity: usize) -> ZeroizingWriter {
        ZeroizingWriter(Zeroizing::new(Vec::with_capacity(capacity)))
    }

    fn into_inner(self) -> Zeroizing<Vec<u8>> {
        self.0
    }

    fn grow_zeroing(&mut self, needed: usize) {
        let target_cap = self
            .0
            .capacity()
            .checked_mul(2)
            .unwrap_or(needed)
            .max(needed);
        let mut next = Zeroizing::new(Vec::with_capacity(target_cap));
        next.extend_from_slice(self.0.as_slice());
        let mut old = std::mem::replace(&mut self.0, next);
        old.zeroize();
    }
}

impl std::io::Write for ZeroizingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let needed = self.0.len().checked_add(buf.len()).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "reply buffer overflow")
        })?;
        if needed > self.0.capacity() {
            self.grow_zeroing(needed);
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A secret string serialized directly to JSON without passing through `serde_json::Value`.
/// Its backing heap buffer is zeroed on drop via `Zeroizing<String>`.
pub struct SecretJsonString(Zeroizing<String>);

impl SecretJsonString {
    pub fn new(text: String) -> SecretJsonString {
        SecretJsonString(Zeroizing::new(text))
    }

    pub fn from_zeroizing(text: Zeroizing<String>) -> SecretJsonString {
        SecretJsonString(text)
    }
}

impl Serialize for SecretJsonString {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.as_str())
    }
}

impl Zeroize for SecretJsonString {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

/// Serializes a secret-bearing struct directly into a zeroizing JSON byte buffer via
/// `ZeroizingWriter`, so no intermediate heap reallocation leaves unzeroed secret bytes behind.
pub fn serialize_secret_json<T: Serialize>(value: &T) -> Result<Zeroizing<Vec<u8>>, Failure> {
    let mut writer = ZeroizingWriter::with_capacity(SECRET_JSON_INITIAL_CAP);
    serde_json::to_writer(&mut writer, value).map_err(|_| Failure::internal("reply json"))?;
    Ok(writer.into_inner())
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

pub fn hex_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().saturating_mul(2));
    for &byte in input {
        if let Some(&hi) = HEX_DIGITS.get(usize::from(byte >> 4)) {
            out.push(char::from(hi));
        }
        if let Some(&lo) = HEX_DIGITS.get(usize::from(byte & 0x0f)) {
            out.push(char::from(lo));
        }
    }
    out
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let raw = text.as_bytes();
    if !raw.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    for &[hi, lo] in raw.as_chunks::<2>().0 {
        out.push((hex_nibble(hi)? << 4) | hex_nibble(lo)?);
    }
    Some(out)
}

pub fn hex_array<const N: usize>(text: &str) -> Option<[u8; N]> {
    let decoded = hex_decode(text)?;
    <[u8; N]>::try_from(decoded).ok()
}

pub fn split_seeds(seeds: &[u8; 64]) -> Result<(&[u8; 32], &[u8; 32]), Failure> {
    let (sign, rest) = seeds
        .split_first_chunk::<32>()
        .ok_or_else(|| Failure::internal("device seeds"))?;
    let enc = <&[u8; 32]>::try_from(rest).map_err(|_| Failure::internal("device seeds"))?;
    Ok((sign, enc))
}

pub fn generate_device_seeds() -> Result<(Zeroizing<[u8; 64]>, DeviceKeys), Failure> {
    let mut seeds = Zeroizing::new([0u8; 64]);
    getrandom::fill(seeds.as_mut_slice()).map_err(|_| Failure::internal("random source"))?;
    let (sign, enc) = split_seeds(&seeds)?;
    let keys = DeviceKeys::from_seeds(sign, enc).map_err(|_| Failure::internal("device keys"))?;
    Ok((seeds, keys))
}

pub fn device_keys_from_seeds(seeds: &[u8; 64]) -> Result<DeviceKeys, Failure> {
    let (sign, enc) = split_seeds(seeds)?;
    DeviceKeys::from_seeds(sign, enc).map_err(|_| Failure::internal("device keys"))
}

fn valid_slot(slot: &str) -> bool {
    slot == PASTE_SLOT
        || (slot.len() == 32 && slot.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn parse_invitation(text: &str) -> Option<(String, String, String)> {
    let parts: Vec<&str> = text.trim().split('~').collect();
    match parts.as_slice() {
        [tag, account, slot, secret]
            if *tag == INVITATION_TAG
                && !account.is_empty()
                && hex_array::<16>(slot).is_some()
                && hex_array::<16>(secret).is_some() =>
        {
            Some((
                (*account).to_string(),
                (*slot).to_string(),
                (*secret).to_string(),
            ))
        }
        _ => None,
    }
}

fn parse_roster_entry(mut value: Value) -> Result<RosterEntry, Failure> {
    if let Some(Value::String(action)) = value.get_mut("action") {
        *action = action.to_ascii_lowercase();
    }
    serde_json::from_value::<RosterEntry>(value)
        .map_err(|_| Failure::with_status("vault_format", "roster entry", Status::VaultFormat))
}

pub fn parse_roster_entries(values: Vec<Value>) -> Result<Vec<RosterEntry>, Failure> {
    if values.len() > MAX_ROSTER_ENTRIES {
        return Err(Failure::with_status(
            "vault_format",
            "roster too large",
            Status::VaultFormat,
        ));
    }
    values.into_iter().map(parse_roster_entry).collect()
}

pub fn initial_snapshot(
    account: &str,
    keys: DeviceKeys,
    root: &DeviceId,
    roster: &Roster,
) -> Result<Snapshot, Failure> {
    let snap = Snapshot {
        root: root.clone(),
        roster: roster.entries().to_vec(),
        pending_roster: Vec::new(),
        ops: Vec::new(),
        pending_cps: Default::default(),
        purged: Vec::new(),
        links: Vec::new(),
        pin_seq: 0,
        pin_link: ZERO_HASH,
        pins: Vec::new(),
        acks: Vec::new(),
        next_counter: 1,
        cp_counter: 0,
        last_cp_seq: 0,
        keybook: KeyBookMeta::default(),
        revisions: Vec::new(),
    };
    let restored =
        SyncClient::restore(account, keys, SyncConfig::default(), &snap).map_err(|_| {
            Failure::with_status("vault_format", "initial sync snapshot", Status::VaultFormat)
        })?;
    Ok(restored.snapshot())
}

pub fn map_sync_error(error: &SyncError) -> Failure {
    match error {
        SyncError::Invalid { .. } => Failure::malformed("sync argument"),
        SyncError::Pairing(_)
        | SyncError::NotEnrolled
        | SyncError::SelfRevoked
        | SyncError::RotationRequired(_)
        | SyncError::Refused(_) => Failure::with_status("denied", "sync refused", Status::Denied),
        SyncError::BadSignature
        | SyncError::BadKey
        | SyncError::WrongAccount
        | SyncError::UntrustedRoot
        | SyncError::UnknownSigner
        | SyncError::RevokedSigner
        | SyncError::BrokenChain
        | SyncError::RosterReplay
        | SyncError::RosterReordered
        | SyncError::RosterFork
        | SyncError::DeviceIdMismatch
        | SyncError::DuplicateDevice
        | SyncError::KeyReuse
        | SyncError::UnknownDevice
        | SyncError::AlreadyRevoked
        | SyncError::LastDevice
        | SyncError::TooManyDevices
        | SyncError::LogPositionRegressed
        | SyncError::BadEntry(_)
        | SyncError::Rollback
        | SyncError::Fork
        | SyncError::NonContiguous
        | SyncError::CheckpointMismatch
        | SyncError::WrapInvalid(_)
        | SyncError::BadSnapshot(_) => Failure::with_status(
            "vault_format",
            "sync verification failed",
            Status::VaultFormat,
        ),
        SyncError::UnknownItem
        | SyncError::ItemConflict
        | SyncError::ItemTombstoned
        | SyncError::UnknownCollection
        | SyncError::TooLarge
        | SyncError::OutboxFull => Failure::malformed("sync write invalid"),
        SyncError::ServerContradictsRoster | SyncError::Transport(_) => {
            Failure::with_status("denied", "sync transport refused", Status::Denied)
        }
        SyncError::Random => Failure::internal("random source"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairBeginInput {
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    slot: Option<String>,
    #[serde(default)]
    invitation: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NonceInput {
    Hex(String),
    Bytes(Vec<u8>),
}

impl NonceInput {
    fn into_array(self) -> Option<[u8; 16]> {
        let raw = match self {
            NonceInput::Hex(text) => hex_decode(&text)?,
            NonceInput::Bytes(bytes) => bytes,
        };
        <[u8; 16]>::try_from(raw).ok()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairOfferInput {
    approver: String,
    root: String,
    #[serde(alias = "nonceApprover", alias = "nonce_approver")]
    nonce_approver: NonceInput,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairFinishInput {
    roster: Vec<Value>,
    #[serde(alias = "sealed", alias = "sealed_bundle")]
    sealed_hex: Option<String>,
    #[serde(default)]
    sealed_bundle_b64: Option<String>,
    #[serde(default)]
    slot: Option<String>,
}

#[derive(Serialize)]
struct RelayMessageWire<'a> {
    from: &'static str,
    kind: &'static str,
    body: &'a str,
}

#[derive(Serialize)]
struct PairBeginReply<'a> {
    account: &'a str,
    slot: &'a str,
    invitation_secret: Option<SecretJsonString>,
    device_id: &'a str,
    request: &'a Value,
    relay_message: RelayMessageWire<'a>,
}

#[derive(Serialize)]
struct PairFinishReply<'a> {
    account: &'a str,
    device_id: &'a str,
    root_device: &'a str,
    roster_seq: u64,
    roster_hash: String,
    generation: u64,
    root_key_b64: SecretJsonString,
    device_sign_seed_b64: SecretJsonString,
    device_enc_seed_b64: SecretJsonString,
    header_json: &'a Value,
    sync_snapshot_json: &'a str,
}

fn burned() -> Failure {
    Failure::with_status("denied", "pairing session burned", Status::Denied)
}

fn unconfirmed() -> Failure {
    Failure::with_status("denied", "pairing code not confirmed", Status::Denied)
}

/// The new device's side of one pairing. The text arguments arrive as a `Result` so that a caller's unreadable text is
/// refused after the session's own state, never before it.
pub struct Joiner {
    account: String,
    slot: String,
    seeds: Zeroizing<[u8; 64]>,
    keys: DeviceKeys,
    session: NewDeviceSession,
    offer: Option<PairingOffer>,
    nonce_new: Option<[u8; 16]>,
    wrong: u32,
    burned: bool,
    confirmed: bool,
    countersigned: Option<Vec<u8>>,
    /// SHA-256 digest of the `bundle_json` bytes that produced `finished_reply`, so retries are
    /// accepted only for the identical bundle and any different bundle is refused.
    finished_bundle_digest: Option<[u8; 32]>,
    /// Cached serialized finish reply so the host can retry after a transient Keychain/storage
    /// failure without losing the already-enrolled device; zeroed when the session is dropped.
    finished_reply: Option<Zeroizing<Vec<u8>>>,
}

impl Joiner {
    /// Generates this device's keys and answers the request for the relay.
    pub fn begin(request_json: &str) -> Result<(Joiner, Zeroizing<Vec<u8>>), Failure> {
        let input: PairBeginInput = serde_json::from_str(request_json)
            .map_err(|_| Failure::malformed("pair begin json"))?;

        let (account, slot, invitation_secret) = match (&input.invitation, &input.account) {
            (Some(inv), maybe_account) => {
                let (inv_acct, inv_slot, inv_secret) =
                    parse_invitation(inv).ok_or_else(|| Failure::malformed("invitation"))?;
                if let Some(acct) = maybe_account {
                    if acct.trim() != inv_acct {
                        return Err(Failure::malformed("invitation account mismatch"));
                    }
                }
                (inv_acct, inv_slot, Some(SecretJsonString::new(inv_secret)))
            }
            (None, Some(acct)) => {
                let slot = input
                    .slot
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(PASTE_SLOT)
                    .to_string();
                if !valid_slot(&slot) {
                    return Err(Failure::malformed("slot"));
                }
                (acct.trim().to_string(), slot, None)
            }
            (None, None) => return Err(Failure::malformed("account or invitation required")),
        };

        let (seeds, keys) = generate_device_seeds()?;
        let (session, request) =
            NewDeviceSession::start(&keys, &account).map_err(|e| map_sync_error(&e))?;
        let request_wire = json!({
            "account": request.account,
            "signKey": hex_encode(&request.sign_key),
            "encKey": hex_encode(request.enc_key.as_bytes()),
            "commit": request.commit,
        });
        let request_body =
            serde_json::to_string(&request_wire).map_err(|_| Failure::internal("request json"))?;
        let device_id = keys.id().as_str().to_string();
        let reply = PairBeginReply {
            account: &account,
            slot: &slot,
            invitation_secret,
            device_id: &device_id,
            request: &request_wire,
            relay_message: RelayMessageWire {
                from: "new",
                kind: "request",
                body: &request_body,
            },
        };
        let reply_bytes = serialize_secret_json(&reply)?;
        drop(reply);
        let state = Joiner {
            account,
            slot,
            seeds,
            keys,
            session,
            offer: None,
            nonce_new: None,
            wrong: 0,
            burned: false,
            confirmed: false,
            countersigned: None,
            finished_bundle_digest: None,
            finished_reply: None,
        };
        Ok((state, reply_bytes))
    }

    /// Takes the approver's offer and derives the code both screens show, with the `reveal` message.
    pub fn receive_offer(&mut self, offer_json: Result<&str, Failure>) -> Result<Value, Failure> {
        if self.burned {
            return Err(burned());
        }
        if self.offer.is_some() {
            return Err(Failure::malformed("offer already received"));
        }
        let wire: PairOfferInput =
            serde_json::from_str(offer_json?).map_err(|_| Failure::malformed("offer json"))?;
        let offer = PairingOffer {
            approver: DeviceId::parse(&wire.approver)
                .map_err(|_| Failure::malformed("approver id"))?,
            root: DeviceId::parse(&wire.root).map_err(|_| Failure::malformed("root id"))?,
            nonce_approver: wire
                .nonce_approver
                .into_array()
                .ok_or_else(|| Failure::malformed("nonce_approver"))?,
        };
        let (reveal, code) = self
            .session
            .receive_offer(&offer)
            .map_err(|e| map_sync_error(&e))?;
        let reveal_wire = json!({
            "nonceNew": hex_encode(&reveal.nonce_new),
        });
        let reveal_body =
            serde_json::to_string(&reveal_wire).map_err(|_| Failure::internal("reveal json"))?;
        self.nonce_new = Some(reveal.nonce_new);
        self.offer = Some(offer.clone());
        Ok(json!({
            "reveal": reveal_wire,
            "relay_message": {
                "from": "new",
                "kind": "reveal",
                "body": reveal_body,
            },
            "pairing_code": code,
            "approver": offer.approver.as_str(),
            "root_device": offer.root.as_str(),
        }))
    }

    /// Checks the code the person read off the other device. A mismatch is `NotVerified` while attempts remain;
    /// `MAX_WRONG_CODES` of them burn the session.
    pub fn confirm_code(&mut self, code: Result<&str, Failure>) -> Result<Value, Failure> {
        if self.burned {
            return Err(burned());
        }
        if self.offer.is_none() {
            return Err(Failure::malformed("no offer received"));
        }
        if self.confirmed {
            return Err(Failure::malformed("code already confirmed"));
        }
        let typed = code?.trim();
        let well_formed = typed.len() == CODE_DIGITS && typed.bytes().all(|b| b.is_ascii_digit());
        if well_formed && self.session.confirm_code(typed).is_ok() {
            self.confirmed = true;
            let root = self
                .session
                .root()
                .map_err(|_| Failure::internal("confirmed root"))?;
            return Ok(json!({
                "confirmed": true,
                "root_device": root.as_str(),
            }));
        }
        self.wrong = self.wrong.saturating_add(1);
        if self.wrong >= MAX_WRONG_CODES {
            self.burned = true;
            return Err(burned());
        }
        Err(Failure::with_status(
            "verification_required",
            "pairing code mismatch",
            Status::NotVerified,
        ))
    }

    /// Verifies the approver's draft enrollment entry against this session and signs it.
    pub fn countersign(&mut self, draft_json: Result<&str, Failure>) -> Result<Value, Failure> {
        if self.burned || !self.confirmed {
            return Err(unconfirmed());
        }
        if self.countersigned.is_some() {
            return Err(Failure::malformed("draft already countersigned"));
        }
        let draft_val: Value =
            serde_json::from_str(draft_json?).map_err(|_| Failure::malformed("draft json"))?;
        let draft = parse_roster_entry(draft_val)?;
        let signature = self
            .session
            .countersign(&self.keys, &draft)
            .map_err(|e| map_sync_error(&e))?;
        let signature_hex = hex_encode(&signature);
        self.countersigned = Some(draft.signing_bytes());
        Ok(json!({
            "signature_hex": &signature_hex,
            "relay_message": {
                "from": "new",
                "kind": "countersignature",
                "body": &signature_hex,
            },
        }))
    }

    /// Verifies the signed roster from the confirmed root, opens the sealed bundle and answers the keys, the header and
    /// the first sync snapshot.
    pub fn finish(
        &mut self,
        bundle_json: Result<&str, Failure>,
    ) -> Result<Zeroizing<Vec<u8>>, Failure> {
        if self.burned || !self.confirmed {
            return Err(unconfirmed());
        }
        let raw = bundle_json?;
        let bundle_digest: [u8; 32] = Sha256::digest(raw.as_bytes()).into();
        if let (Some(cached), Some(expected_digest)) =
            (&self.finished_reply, &self.finished_bundle_digest)
        {
            if !ct_eq(&bundle_digest, expected_digest) {
                return Err(Failure::malformed(
                    "pairing already finished with a different bundle",
                ));
            }
            return Ok(Zeroizing::new(cached.as_slice().to_vec()));
        }
        let countersigned = self.countersigned.as_ref().ok_or_else(|| {
            Failure::with_status("denied", "draft not countersigned", Status::Denied)
        })?;
        let (offer, nonce_new) = match (&self.offer, self.nonce_new) {
            (Some(offer), Some(nonce_new)) => (offer, nonce_new),
            _ => return Err(Failure::malformed("pairing state incomplete")),
        };
        let root = self
            .session
            .root()
            .map_err(|_| Failure::with_status("denied", "root not confirmed", Status::Denied))?
            .clone();

        let input: PairFinishInput =
            serde_json::from_str(raw).map_err(|_| Failure::malformed("bundle json"))?;
        let slot = input
            .slot
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(self.slot.as_str());
        if !valid_slot(slot) {
            return Err(Failure::malformed("slot"));
        }
        let sealed_bytes = match (&input.sealed_hex, &input.sealed_bundle_b64) {
            (Some(hex_str), _) => hex_decode(hex_str).ok_or_else(|| {
                Failure::with_status("vault_format", "sealed bundle hex", Status::VaultFormat)
            })?,
            (None, Some(b64_str)) => base64_decode(b64_str).ok_or_else(|| {
                Failure::with_status("vault_format", "sealed bundle b64", Status::VaultFormat)
            })?,
            (None, None) => {
                return Err(Failure::malformed("sealed bundle required"));
            }
        };
        if sealed_bytes.len() > MAX_BUNDLE_BYTES {
            return Err(Failure::with_status(
                "vault_format",
                "sealed bundle too large",
                Status::VaultFormat,
            ));
        }

        let entries = parse_roster_entries(input.roster)?;
        if entries.is_empty() {
            return Err(Failure::with_status(
                "vault_format",
                "empty roster",
                Status::VaultFormat,
            ));
        }
        let mut roster = Roster::new(&self.account, root.clone());
        for entry in &entries {
            roster.apply(entry).map_err(|e| map_sync_error(&e))?;
        }
        let me = self.keys.id();
        let record = roster
            .device(me)
            .filter(|record| record.revoked.is_none())
            .ok_or_else(|| {
                Failure::with_status(
                    "vault_format",
                    "device missing from roster",
                    Status::VaultFormat,
                )
            })?;
        let entry = roster.entry(record.enrolled_seq).ok_or_else(|| {
            Failure::with_status(
                "vault_format",
                "enrollment entry missing",
                Status::VaultFormat,
            )
        })?;
        let proof = PairingProof {
            nonce_new,
            nonce_approver: offer.nonce_approver,
        };
        let enrolled_as_paired = entry.action == Action::Enroll
            && entry.device == *me
            && entry.signer == offer.approver
            && entry.pairing == Some(proof)
            && entry.sign_key == self.keys.sign_public()
            && entry.enc_key == self.keys.enc_public()
            && ct_eq(&entry.signing_bytes(), countersigned)
            && roster.is_active(&offer.approver);
        if !enrolled_as_paired {
            return Err(Failure::with_status(
                "vault_format",
                "enrollment entry does not match pairing",
                Status::VaultFormat,
            ));
        }

        let transcript = EnrollTranscript {
            slot,
            account: &self.account,
            approver: offer.approver.as_str(),
            new_device: me.as_str(),
            root_device: root.as_str(),
            nonce_new,
            nonce_approver: offer.nonce_approver,
            roster_seq: roster.head_seq(),
            roster_head: roster.head_hash(),
        };
        let opened = open_bundle(&self.keys, &transcript, &sealed_bytes).map_err(|_| {
            Failure::with_status(
                "vault_format",
                "enrollment bundle failed authentication",
                Status::VaultFormat,
            )
        })?;
        let header_value: Value = serde_json::from_slice(&opened.header_json).map_err(|_| {
            Failure::with_status(
                "vault_format",
                "enrollment bundle header json",
                Status::VaultFormat,
            )
        })?;

        let (sign_seed, enc_seed) = split_seeds(&self.seeds)?;
        let sync_keys = device_keys_from_seeds(&self.seeds)?;
        let snapshot = initial_snapshot(&self.account, sync_keys, &root, &roster)?;
        let snapshot_json =
            serde_json::to_string(&snapshot).map_err(|_| Failure::internal("snapshot json"))?;

        let reply = PairFinishReply {
            account: &self.account,
            device_id: me.as_str(),
            root_device: root.as_str(),
            roster_seq: roster.head_seq(),
            roster_hash: hex_encode(&roster.head_hash()),
            generation: opened.generation,
            root_key_b64: SecretJsonString::new(base64_encode(opened.root.as_slice())),
            device_sign_seed_b64: SecretJsonString::new(base64_encode(sign_seed)),
            device_enc_seed_b64: SecretJsonString::new(base64_encode(enc_seed)),
            header_json: &header_value,
            sync_snapshot_json: &snapshot_json,
        };
        let reply_bytes = serialize_secret_json(&reply)?;
        drop(reply);
        self.finished_bundle_digest = Some(bundle_digest);
        self.finished_reply = Some(Zeroizing::new(reply_bytes.as_slice().to_vec()));
        Ok(reply_bytes)
    }
}

// ---- the order of the calls ---------------------------------------------------------------------------------------

/// How far a [`PhoneJoin`] has got.
pub enum JoinScreen {
    WaitingOffer,
    /// Show `code`, and take the one the other device shows.
    ConfirmCode {
        code: String,
        approver: String,
    },
    WaitingBundle,
    /// The vault and its sync state are written; these keys are the host's to keep.
    Done(Box<signin::Enrolled>),
}

/// What [`PhoneJoin::reach`] came to.
pub enum Reached {
    Screen(JoinScreen),
    /// The approver's sealed bundle: [`PhoneJoin::complete`] installs it.
    Bundle(String),
}

/// A pairing from the invitation to an installed vault. Dropping it ends it.
pub struct PhoneJoin {
    pairing: Joiner,
    origin: String,
    account: String,
    slot: String,
    secret: Zeroizing<String>,
    seen: u64,
    vault_path: PathBuf,
    state_path: PathBuf,
    confirmed: bool,
    countersigned: bool,
    /// The code and approver on screen, once the offer is answered.
    offered: Option<(String, String)>,
    /// A message to the relay was lost. The session has moved past it, so nothing can send it again.
    unsent: bool,
    over: bool,
    /// On the monotonic clock; no step starts after it.
    deadline: Instant,
}

/// A pairing step's refusal as a host reads it: only a wrong code is told apart.
fn refused(failure: Failure) -> Failure {
    if failure.status == Status::NotVerified {
        Failure::new(
            "verification_required",
            "that is not the code shown on the other device",
        )
    } else {
        Failure::new("caller_refused", "pairing was refused")
    }
}

fn parsed(reply: &[u8]) -> Result<Value, Failure> {
    serde_json::from_slice(reply).map_err(|_| Failure::internal("pairing reply"))
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str, Failure> {
    value.get(name).and_then(Value::as_str).ok_or(Failure::new(
        "vault_format",
        "the pairing answer is not understood",
    ))
}

fn no_vault_at(path: &Path) -> Result<(), Failure> {
    if path.exists() {
        return Err(Failure::new(
            "vault_exists",
            "this device already holds a vault",
        ));
    }
    Ok(())
}

impl PhoneJoin {
    /// Signs in at level 1 with an email, then goes on as [`PhoneJoin::begin_as`].
    pub fn begin(
        http: &dyn Http,
        login: &signin::Login<'_>,
        invitation: &str,
        vault_path: &Path,
        state_path: &Path,
    ) -> Result<PhoneJoin, Failure> {
        no_vault_at(vault_path)?;
        let account = signin::log_in(http, login, None)?;
        Self::begin_as(http, &account, invitation, vault_path, state_path)
    }

    /// Reads the invitation and sends this device's request, for an account that is signed in at level 1.
    pub fn begin_as(
        http: &dyn Http,
        account: &signin::Account,
        invitation: &str,
        vault_path: &Path,
        state_path: &Path,
    ) -> Result<PhoneJoin, Failure> {
        let deadline = Instant::now() + PAIRING_TTL;
        no_vault_at(vault_path)?;
        let origin = signin::worker(account)?.to_string();
        let asked = Zeroizing::new(json!({ "invitation": invitation }).to_string());
        let (pairing, reply) = Joiner::begin(&asked).map_err(refused)?;
        let begun = parsed(&reply)?;
        let mut join = PhoneJoin {
            pairing,
            origin,
            account: account.account_id.clone(),
            slot: field(&begun, "slot")?.to_string(),
            secret: Zeroizing::new(field(&begun, "invitation_secret")?.to_string()),
            seen: 0,
            vault_path: vault_path.to_path_buf(),
            state_path: state_path.to_path_buf(),
            confirmed: false,
            countersigned: false,
            offered: None,
            unsent: false,
            over: false,
            deadline,
        };
        if field(&begun, "account")? != join.account {
            return Err(Failure::new(
                "caller_refused",
                "that invitation is for another account",
            ));
        }
        join.post(http, begun.get("relay_message"))?;
        Ok(join)
    }

    fn relay(&self) -> String {
        format!("{}/v2/pair/{}/messages", self.origin, self.slot)
    }

    fn authorization(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("Pair {}", self.secret.as_str()))
    }

    fn post(&mut self, http: &dyn Http, message: Option<&Value>) -> Result<(), Failure> {
        let sent = self.send(http, message);
        self.unsent |= sent.is_err();
        sent
    }

    fn send(&self, http: &dyn Http, message: Option<&Value>) -> Result<(), Failure> {
        let message = message.ok_or(Failure::internal("no message to send"))?;
        let (status, _) = http.send(
            "POST",
            &self.relay(),
            Some(&self.authorization()),
            Some(message),
        )?;
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(Failure::new(
                "unreachable",
                "the pairing message was not taken",
            ))
        }
    }

    /// The body of the approver's next message of `kind`, if it has arrived.
    fn next(&mut self, http: &dyn Http, kind: &str) -> Result<Option<String>, Failure> {
        let url = format!("{}?after={}", self.relay(), self.seen);
        let (status, value) = http.send("GET", &url, Some(&self.authorization()), None)?;
        if !(200..300).contains(&status) {
            return Err(Failure::new(
                "unreachable",
                "the server could not be reached",
            ));
        }
        let found = value
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|m| {
                m.get("from").and_then(Value::as_str) == Some("approver")
                    && m.get("kind").and_then(Value::as_str) == Some(kind)
            });
        let Some(message) = found else {
            return Ok(None);
        };
        self.seen = self
            .seen
            .max(message.get("n").and_then(Value::as_u64).unwrap_or(0));
        Ok(Some(field(message, "body")?.to_string()))
    }

    /// What to go on drawing after a refused [`PhoneJoin::step`], or `None` when the pairing is over.
    pub fn still_open(&self) -> Option<JoinScreen> {
        if self.over {
            return None;
        }
        Some(match &self.offered {
            _ if self.confirmed => JoinScreen::WaitingBundle,
            Some((code, approver)) => JoinScreen::ConfirmCode {
                code: code.clone(),
                approver: approver.clone(),
            },
            None => JoinScreen::WaitingOffer,
        })
    }

    /// Goes as far as it can. `typed` is the code the person read off the other device. After a refusal the pairing
    /// stays open only for a wrong code or a relay that could not be read, and ends for good at its deadline.
    pub fn step(&mut self, http: &dyn Http, typed: Option<&str>) -> Result<JoinScreen, Failure> {
        match self.reach(http, typed)? {
            Reached::Screen(screen) => Ok(screen),
            Reached::Bundle(bundle) => self.complete(&bundle),
        }
    }

    /// [`PhoneJoin::step`] up to the install, for a host that may end the pairing while the requests run: it writes no
    /// file, so the host can ask whether the pairing is still wanted before [`PhoneJoin::complete`].
    pub fn reach(&mut self, http: &dyn Http, typed: Option<&str>) -> Result<Reached, Failure> {
        if self.over {
            return Err(Failure::new("caller_refused", "pairing was refused"));
        }
        if Instant::now() >= self.deadline {
            self.over = true;
            return Err(Failure::new(
                "expired",
                "the pairing took too long: start again",
            ));
        }
        let reached = self.advance(http, typed);
        self.settle(reached)
    }

    /// Writes the vault and its sync state from a [`Reached::Bundle`]. Sends nothing.
    pub fn complete(&mut self, bundle: &str) -> Result<JoinScreen, Failure> {
        if self.over {
            return Err(Failure::new("caller_refused", "pairing was refused"));
        }
        let installed = self.install(bundle);
        self.settle(installed)
    }

    fn settle<T>(&mut self, stepped: Result<T, Failure>) -> Result<T, Failure> {
        if let Err(failure) = &stepped {
            self.over =
                self.unsent || !matches!(failure.code, "verification_required" | "unreachable");
        }
        stepped
    }

    fn advance(&mut self, http: &dyn Http, typed: Option<&str>) -> Result<Reached, Failure> {
        if !self.confirmed {
            if let Some(code) = typed {
                self.pairing.confirm_code(Ok(code)).map_err(refused)?;
                self.confirmed = true;
            } else if let Some((code, approver)) = &self.offered {
                return Ok(Reached::Screen(JoinScreen::ConfirmCode {
                    code: code.clone(),
                    approver: approver.clone(),
                }));
            } else {
                let Some(offer) = self.next(http, "offer")? else {
                    return Ok(Reached::Screen(JoinScreen::WaitingOffer));
                };
                let answered = self.pairing.receive_offer(Ok(&offer)).map_err(refused)?;
                self.post(http, answered.get("relay_message"))?;
                let code = field(&answered, "pairing_code")?.to_string();
                let approver = field(&answered, "approver")?.to_string();
                self.offered = Some((code.clone(), approver.clone()));
                return Ok(Reached::Screen(JoinScreen::ConfirmCode { code, approver }));
            }
        }
        if !self.countersigned {
            let Some(draft) = self.next(http, "draft")? else {
                return Ok(Reached::Screen(JoinScreen::WaitingBundle));
            };
            let signed = self.pairing.countersign(Ok(&draft)).map_err(refused)?;
            self.post(http, signed.get("relay_message"))?;
            self.countersigned = true;
        }
        Ok(match self.next(http, "bundle")? {
            Some(bundle) => Reached::Bundle(bundle),
            None => Reached::Screen(JoinScreen::WaitingBundle),
        })
    }

    fn install(&mut self, bundle: &str) -> Result<JoinScreen, Failure> {
        let reply = self.pairing.finish(Ok(bundle)).map_err(refused)?;
        let finished = parsed(&reply)?;
        let seed = |name: &str| -> Result<Zeroizing<Vec<u8>>, Failure> {
            base64_decode(field(&finished, name)?)
                .map(Zeroizing::new)
                .ok_or(Failure::internal("pairing keys"))
        };
        let (sign, enc, root) = (
            seed("device_sign_seed_b64")?,
            seed("device_enc_seed_b64")?,
            seed("root_key_b64")?,
        );
        let mut seeds = Zeroizing::new([0u8; 64]);
        if sign.len() != 32 || enc.len() != 32 {
            return Err(Failure::internal("pairing keys"));
        }
        let (first, second) = seeds.split_at_mut(32);
        first.copy_from_slice(&sign);
        second.copy_from_slice(&enc);
        let header = finished
            .get("header_json")
            .ok_or(Failure::internal("no vault header"))?
            .to_string();
        phone::install(
            &self.vault_path,
            &self.state_path,
            &phone::Enrolment {
                account: &self.account,
                header_json: &header,
                device_seeds: &seeds,
                snapshot_json: field(&finished, "sync_snapshot_json")?,
            },
            &root,
        )?;
        Ok(JoinScreen::Done(Box::new(signin::Enrolled {
            account_id: self.account.clone(),
            worker_origin: self.origin.clone(),
            root_key: root,
            device_seeds: seeds,
            new_recovery_code: None,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeroizing_writer_matches_serde_json_across_capacity_growth() -> Result<(), Failure> {
        #[derive(Serialize)]
        struct Sample {
            secret: SecretJsonString,
            padding: String,
        }
        let sample = Sample {
            secret: SecretJsonString::new("synthetic-secret-material".to_string()),
            padding: "x".repeat(SECRET_JSON_INITIAL_CAP * 2 + 123),
        };
        let mut small_writer = ZeroizingWriter::with_capacity(16);
        serde_json::to_writer(&mut small_writer, &sample)
            .map_err(|_| Failure::internal("sample json"))?;
        let grown = small_writer.into_inner();
        let serialized = serialize_secret_json(&sample)?;
        assert_eq!(grown.as_slice(), serialized.as_slice());
        assert!(serialized.len() > SECRET_JSON_INITIAL_CAP * 2);
        Ok(())
    }

    /// The account service and a relay that holds nothing yet.
    struct Quiet;

    impl Http for Quiet {
        fn send(
            &self,
            _: &str,
            url: &str,
            _: Option<&str>,
            _: Option<&Value>,
        ) -> Result<(u16, Value), Failure> {
            let reply = if url.ends_with("/login/email") {
                json!({
                    "account_id": "acct_made_up",
                    "sync_worker_url": "https://ward-sync.example.test",
                    "access_ticket": "made-up-ticket",
                    "ticket_expires_at": 1,
                    "level1_session": "made-up-session",
                    "session_expires_at": 1,
                })
            } else {
                json!({ "messages": [] })
            };
            Ok((200, reply))
        }
    }

    #[test]
    fn a_pairing_past_its_deadline_is_expired_and_closed() -> Result<(), Failure> {
        let vault = std::env::temp_dir().join("rk-pairing-deadline-unused.rkpv");
        let password = ["a", "made", "up", "account", "password"].join(" ");
        let mut join = PhoneJoin::begin(
            &Quiet,
            &signin::Login {
                email: "pat@example.com",
                account_password: &password,
                totp: None,
            },
            "RPI1~acct_made_up~00112233445566778899aabbccddeeff~ffeeddccbbaa99887766554433221100",
            &vault,
            &vault.with_extension("sync"),
        )?;
        assert!(matches!(join.step(&Quiet, None)?, JoinScreen::WaitingOffer));
        join.deadline = Instant::now();
        let failed = join.step(&Quiet, None).err().map(|f| f.code);
        assert_eq!(failed, Some("expired"));
        assert!(join.still_open().is_none());
        Ok(())
    }
}
