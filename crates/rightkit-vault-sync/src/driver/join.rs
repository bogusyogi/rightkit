//! Joining an existing account as a NEW device (W3-03, W3-04): this device is the one being approved. The approver is
//! another desktop (`vault.sync.pair_begin` / `pair_confirm`) or any device that speaks the same messages.
//!
//! One [`Join`] lives in the host while a join is in progress. It needs no vault and no running sync actor: this device
//! has no vault yet. Nothing on disk or in the credential store changes until the very last step, so every earlier
//! failure leaves the device as it was.
//!
//! ```text
//!   join_begin      keys, request { account, signKey, encKey, commit }              (relay: posts "request")
//!   join_offer      offer in (or polled)  ->  reveal and the six-digit code          (relay: posts "reveal")
//!   join_confirm    the digits the person read off the approver; 3 wrong burn the session
//!   join_countersign draft in (or polled) ->  countersignature                       (relay: posts "countersignature")
//!   join_finish     roster + sealed bundle in (or polled): verify the roster from the root the confirmed offer named,
//!                   open the bundle; then, with the password and Secret Key, check the header opens to the same root
//!                   key, and only then write the device keys, the sync state, the Secret Key and the vault file.
//! ```
//!
//! With a relay (an invitation `RPI1~account~slot~secret`) a step without its message parameter polls the relay and
//! answers `{"pending": true}` until the approver's message is there. Without one the person carries each message. The
//! checks are the web vault's (`PairingSession` in `rightkit-vault-wasm`); see [`crate::enroll`] for the bytes.
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use crate::header_sync::SignedHeader;
use crate::http::base64_encode;
use crate::mirror::load_state;
use crate::{
    Action, Config as SyncConfig, DeviceId, DeviceKeys, NewDeviceSession, PairingOffer,
    PairingProof, Roster, RosterEntry, SyncClient, MAX_WRONG_CODES,
};
use rightkit_password_vault::engine::EngineUse;
use rightkit_password_vault::{Error as VaultError, RootKey, Vault};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use super::header::{
    ct_eq, hex_decode, hex_encode, nonce16, Header, MAX_BUNDLE_BYTES, MAX_OFFER_BYTES,
    MAX_ROSTER_ENTRIES,
};
use super::relay::{self, checked_host, Credential, Invitation, Relay, RelayError, Role};
use super::{
    device_keys, encode_state, refuse, sync_refusal, text, with_vault, Fail, JobError, JobResult,
    SyncHost, DEVICE_KEY_ACCOUNT, PAIRING_TTL,
};
use crate::{open_bundle, EnrollTranscript};

/// The slot both sides put in the transcript when no relay carries the messages. The nonces of the pairing still bind
/// the transcript to this one pairing.
pub const PASTE_SLOT: &str = "paste";
/// `MAX_PASSWORD_BYTES` of the web core.
const MAX_PASSWORD_BYTES: usize = 4096;
/// The digits of the short code.
const CODE_DIGITS: usize = 6;

/// Refusals after which the join cannot go on: the session is dropped.
const FATAL: [&str; 5] = [
    "pairing_burned",
    "pairing_order",
    "pairing_expired",
    "roster_invalid",
    "bundle_invalid",
];

struct RelayLink {
    relay: Relay,
    /// The number of the last message of the approver this device consumed.
    last_n: u64,
}

/// What `join_finish` verified before it asked for the password.
struct Accepted {
    root: Zeroizing<[u8; 32]>,
    root_device: DeviceId,
    header: Header,
}

/// One join in progress. Not `Clone`: the keys are in it.
pub struct Join {
    id: String,
    started: Instant,
    account: String,
    slot: String,
    relay_host: Option<String>,
    seeds: Zeroizing<[u8; 64]>,
    keys: DeviceKeys,
    session: NewDeviceSession,
    relay: Option<RelayLink>,
    /// A message that could not be posted yet; sent first by the next call.
    outbox: Option<(&'static str, String)>,
    offer: Option<PairingOffer>,
    nonce_new: Option<[u8; 16]>,
    reveal: Option<Value>,
    code: Option<String>,
    wrong: u32,
    confirmed: bool,
    signing_bytes: Option<Vec<u8>>,
    signature_hex: Option<String>,
    accepted: Option<Accepted>,
}

/// The two 32-byte seeds inside the 64 bytes: sign seed, then enc seed.
fn seeds_of(seeds: &[u8; 64]) -> JobResult<(&[u8; 32], &[u8; 32])> {
    let broken = || refuse("error", "the device key has the wrong length");
    let (sign, rest) = seeds.split_first_chunk::<32>().ok_or_else(broken)?;
    let enc = <&[u8; 32]>::try_from(rest).map_err(|_| broken())?;
    Ok((sign, enc))
}

fn optional<'a>(params: &'a Value, name: &str) -> Option<&'a str> {
    params
        .get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// A message parameter: a JSON object, or the text of one. `None` when absent.
fn message_param(params: &Value, name: &str) -> JobResult<Option<Value>> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => serde_json::from_str(s)
            .map(Some)
            .map_err(|_| refuse("invalid", format!("`{name}` is not valid JSON"))),
        Some(other) => Ok(Some(other.clone())),
    }
}

fn vault_refusal(error: VaultError) -> JobError {
    match error {
        VaultError::UnlockFailed => refuse(
            "unlock_failed",
            "the password or the Secret Key is not right",
        ),
        other => refuse("invalid", other.to_string()),
    }
}

/// The approver's offer. The nonce is hex (the web form) or an array of sixteen numbers (what the crate writes).
fn parse_offer(value: &Value) -> Option<PairingOffer> {
    let approver = DeviceId::parse(value.get("approver")?.as_str()?).ok()?;
    let root = DeviceId::parse(value.get("root")?.as_str()?).ok()?;
    let nonce_approver = nonce16(
        value
            .get("nonceApprover")
            .or_else(|| value.get("nonce_approver"))?,
    )?;
    Some(PairingOffer {
        approver,
        root,
        nonce_approver,
    })
}

/// A roster entry as the crate writes it (`snake_case`, hex keys). The worker spells the action `Enroll`; the crate
/// writes `enroll`: both are read.
fn parse_entry(mut value: Value) -> Option<RosterEntry> {
    if let Some(Value::String(action)) = value.get_mut("action") {
        *action = action.to_ascii_lowercase();
    }
    serde_json::from_value(value).ok()
}

// ---- the window methods ---------------------------------------------------------------------------------------

/// `vault.sync.join_begin {account?, host?, invitation?}` -> `{session, request, device_id, relay}`.
/// With an `invitation` the messages go through the sync worker's pairing relay at `host` (or the configured host);
/// without one the person carries them.
fn begin(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    if host.vault_path.exists() {
        return Err(refuse(
            "vault_exists",
            "this device already has a vault; remove it before joining another account",
        ));
    }
    host.reconcile_interrupted_install()?;
    let invitation = match optional(params, "invitation") {
        Some(text) => Some(
            Invitation::parse(text)
                .ok_or_else(|| refuse("invalid", "that is not a pairing invitation"))?,
        ),
        None => None,
    };
    let account = match (&invitation, optional(params, "account")) {
        (Some(invited), Some(named)) if invited.account != named => {
            return Err(refuse("invalid", "the invitation is for another account"))
        }
        (Some(invited), _) => invited.account.clone(),
        (None, Some(named)) => named.to_string(),
        (None, None) => return Err(refuse("invalid", "name the account to join")),
    };
    let relay_host = match optional(params, "host") {
        Some(named) => Some(checked_host(named).map_err(|m| refuse("invalid", m))?),
        None => host.server_host(),
    };
    let (slot, relay) = match &invitation {
        Some(invited) => {
            let name = relay_host.clone().ok_or_else(|| {
                refuse(
                    "not_configured",
                    "set the sync host before joining with an invitation",
                )
            })?;
            let relay = Relay::new(
                &name,
                &invited.slot,
                Role::New,
                Credential::Pair(invited.secret.clone()),
            )
            .map_err(|m| refuse("invalid", m))?;
            (invited.slot.clone(), Some(RelayLink { relay, last_n: 0 }))
        }
        None => (PASTE_SLOT.to_string(), None),
    };

    let mut seeds = Zeroizing::new([0u8; 64]);
    getrandom::fill(seeds.as_mut_slice())
        .map_err(|_| refuse("error", "the system random source failed"))?;
    let (sign_seed, enc_seed) = seeds_of(&seeds)?;
    let keys = DeviceKeys::from_seeds(sign_seed, enc_seed).map_err(sync_refusal)?;
    let (session, request) = NewDeviceSession::start(&keys, &account).map_err(sync_refusal)?;
    let request_json = json!({
        "account": request.account,
        "signKey": hex_encode(&request.sign_key),
        "encKey": hex_encode(request.enc_key.as_bytes()),
        "commit": request.commit,
    });
    if let Some(link) = &relay {
        link.relay
            .post(relay::REQUEST, &request_json.to_string())
            .map_err(RelayError::into_job)?;
    }
    let id = format!("join-{}", host.join_seq.fetch_add(1, Ordering::SeqCst) + 1);
    let device_id = keys.id().as_str().to_string();
    let relayed = relay.is_some();
    let join = Join {
        id: id.clone(),
        started: Instant::now(),
        account,
        slot,
        relay_host: relayed.then_some(relay_host).flatten(),
        seeds,
        keys,
        session,
        relay,
        outbox: None,
        offer: None,
        nonce_new: None,
        reveal: None,
        code: None,
        wrong: 0,
        confirmed: false,
        signing_bytes: None,
        signature_hex: None,
        accepted: None,
    };
    let mut slot_guard = host
        .join
        .lock()
        .map_err(|_| refuse("error", "the join state is unavailable"))?;
    *slot_guard = Some(join);
    Ok(json!({
        "session": id,
        "request": request_json,
        "device_id": device_id,
        "relay": relayed,
        "expires_in": PAIRING_TTL.as_secs(),
    }))
}

/// One of the `vault.sync.join_*` methods.
pub fn call(host: &Arc<SyncHost>, method: &str, params: &Value) -> JobResult<Value> {
    if method == "vault.sync.join_begin" {
        return begin(host, params);
    }
    if method == "vault.sync.sign_in" {
        return sign_in(host, params);
    }
    if method == "vault.sync.sign_in_begin" {
        return sign_in_begin(host, params);
    }
    if method == "vault.sync.sign_in_finish" {
        return sign_in_finish(host, params);
    }
    if method == "vault.sync.take_header" {
        return take_header(host, params);
    }
    let id = text(params, "session")?;
    let mut guard = host
        .join
        .lock()
        .map_err(|_| refuse("error", "the join state is unavailable"))?;
    let result = match guard.as_mut().filter(|join| join.id == id) {
        None => Err(refuse(
            "pairing_unknown",
            "no join is in progress with that id",
        )),
        Some(join) if join.started.elapsed() > PAIRING_TTL => Err(refuse(
            "pairing_expired",
            "the pairing took too long: start again",
        )),
        Some(join) => match method {
            "vault.sync.join_offer" => join.offer(params),
            "vault.sync.join_confirm" => join.confirm(params),
            "vault.sync.join_countersign" => join.countersign(params),
            "vault.sync.join_finish" => join.finish(host, params),
            other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
        },
    };
    let ended = match &result {
        Ok(value) => value.get("joined").and_then(Value::as_bool) == Some(true),
        Err(error) => FATAL.contains(&error.code.as_str()),
    };
    if ended {
        *guard = None;
    }
    result
}

impl Join {
    /// Whether it can still be finished.
    pub(super) fn open(&self) -> bool {
        self.started.elapsed() <= PAIRING_TTL
    }

    /// The next message of the approver after the last one consumed, if it has arrived and is the `expected` kind.
    /// The cursor moves only when the caller has used the message ([`Join::consumed`]).
    fn poll(&self, expected: &str) -> JobResult<Option<(u64, String)>> {
        let link = self.relay.as_ref().ok_or_else(|| {
            refuse(
                "invalid",
                "this join has no relay: send the approver's message with the call",
            )
        })?;
        let messages = link
            .relay
            .fetch(link.last_n)
            .map_err(RelayError::into_job)?;
        match messages.into_iter().next() {
            None => Ok(None),
            Some(message) if message.kind == expected => Ok(Some((message.n, message.body))),
            Some(_) => Err(refuse(
                "pairing_order",
                "the approver sent a message out of order",
            )),
        }
    }

    fn consumed(&mut self, n: u64) {
        if let Some(link) = self.relay.as_mut() {
            link.last_n = n;
        }
    }

    /// Post to the relay, keeping the message for a retry when that fails. Without a relay there is nothing to post.
    fn send(&mut self, kind: &'static str, body: String) -> JobResult<()> {
        let posted = match &self.relay {
            Some(link) => link.relay.post(kind, &body),
            None => return Ok(()),
        };
        match posted {
            Ok(()) => Ok(()),
            Err(error) => {
                self.outbox = Some((kind, body));
                Err(error.into_job())
            }
        }
    }

    fn flush(&mut self) -> JobResult<()> {
        match self.outbox.take() {
            Some((kind, body)) => self.send(kind, body),
            None => Ok(()),
        }
    }

    /// `join_offer {session, offer?}` -> `{reveal, code}`, or `{pending: true}` while the relay has no offer yet.
    /// Asked again once the offer is in, it answers the same reveal and code (after sending a reveal that did not go).
    fn offer(&mut self, params: &Value) -> JobResult<Value> {
        self.flush()?;
        if let (Some(reveal), Some(code)) = (&self.reveal, &self.code) {
            return Ok(json!({ "session": self.id, "reveal": reveal, "code": code }));
        }
        let (value, n) = match message_param(params, "offer")? {
            Some(value) => (value, None),
            None => match self.poll(relay::OFFER)? {
                Some((n, body)) => (
                    serde_json::from_str(&body)
                        .map_err(|_| refuse("invalid", "the offer is not readable"))?,
                    Some(n),
                ),
                None => return Ok(json!({ "session": self.id, "pending": true })),
            },
        };
        if value.to_string().len() > MAX_OFFER_BYTES {
            return Err(refuse("invalid", "the offer is too long"));
        }
        let offer =
            parse_offer(&value).ok_or_else(|| refuse("invalid", "the offer is not valid"))?;
        let (reveal, code) = self
            .session
            .receive_offer(&offer)
            .map_err(|_| refuse("invalid", "this device cannot be approved by itself"))?;
        if let Some(n) = n {
            self.consumed(n);
        }
        let reveal_json = json!({ "nonceNew": hex_encode(&reveal.nonce_new) });
        self.nonce_new = Some(reveal.nonce_new);
        self.offer = Some(offer);
        self.reveal = Some(reveal_json.clone());
        self.code = Some(code.clone());
        self.send(relay::REVEAL, reveal_json.to_string())?;
        Ok(json!({ "session": self.id, "reveal": reveal_json, "code": code }))
    }

    /// `join_confirm {session, code}`: the digits the person read off the approver's screen, constant time. A wrong or
    /// malformed entry counts; the third ends the session (`pairing_burned`).
    fn confirm(&mut self, params: &Value) -> JobResult<Value> {
        if self.offer.is_none() {
            return Err(refuse("pair_not_ready", "there is no code to confirm yet"));
        }
        if self.confirmed {
            return Ok(json!({ "session": self.id, "confirmed": true }));
        }
        let typed = text(params, "code")?.trim();
        let well_formed = typed.len() == CODE_DIGITS && typed.bytes().all(|b| b.is_ascii_digit());
        if well_formed && self.session.confirm_code(typed).is_ok() {
            self.confirmed = true;
            return Ok(json!({ "session": self.id, "confirmed": true }));
        }
        self.wrong += 1;
        if self.wrong >= MAX_WRONG_CODES {
            return Err(refuse(
                "pairing_burned",
                "too many wrong codes: start again",
            ));
        }
        Err(refuse("pair_mismatch", "that code does not match"))
    }

    /// `join_countersign {session, draft?}` -> `{countersignature}` (hex), or `{pending: true}` while the relay has no
    /// draft yet. The draft must be exactly this device enrolled by the approver it paired with.
    fn countersign(&mut self, params: &Value) -> JobResult<Value> {
        self.flush()?;
        if let Some(signature) = &self.signature_hex {
            return Ok(json!({ "session": self.id, "countersignature": signature }));
        }
        if !self.confirmed {
            return Err(refuse(
                "pair_not_ready",
                "the codes have not been confirmed",
            ));
        }
        let (value, n) = match message_param(params, "draft")? {
            Some(value) => (value, None),
            None => match self.poll(relay::DRAFT)? {
                Some((n, body)) => (
                    serde_json::from_str(&body)
                        .map_err(|_| refuse("invalid", "the draft is not readable"))?,
                    Some(n),
                ),
                None => return Ok(json!({ "session": self.id, "pending": true })),
            },
        };
        let draft = parse_entry(value)
            .ok_or_else(|| refuse("roster_invalid", "the draft is not readable"))?;
        let signature = self.session.countersign(&self.keys, &draft).map_err(|_| {
            refuse(
                "roster_invalid",
                "the draft is not the enrollment this device paired for",
            )
        })?;
        if let Some(n) = n {
            self.consumed(n);
        }
        let signature_hex = hex_encode(&signature);
        self.signing_bytes = Some(draft.signing_bytes());
        self.signature_hex = Some(signature_hex.clone());
        self.send(relay::COUNTERSIGNATURE, signature_hex.clone())?;
        Ok(json!({ "session": self.id, "countersignature": signature_hex }))
    }

    /// `join_finish {session, roster?, sealed_bundle?, password?}`.
    /// Without `roster` and `sealed_bundle` the relay is polled for the bundle (`{pending: true}` until it is there).
    /// Without `password` the answer is `{accepted: true}` once the roster and the bundle verified; with it the
    /// vault is written and unlocked (`{joined: true}`). A wrong password is `unlock_failed` and leaves
    /// everything as it was.
    fn finish(&mut self, host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
        if self.accepted.is_none() {
            let (roster, sealed, n) = match (
                message_param(params, "roster")?,
                optional(params, "sealed_bundle"),
            ) {
                (Some(roster), Some(sealed)) => (roster, sealed.to_string(), None),
                (None, None) => match self.poll(relay::BUNDLE)? {
                    Some((n, body)) => {
                        let bundle: Value = serde_json::from_str(&body)
                            .map_err(|_| refuse("bundle_invalid", "the bundle is not readable"))?;
                        let roster = bundle.get("roster").cloned().ok_or_else(|| {
                            refuse("bundle_invalid", "the bundle holds no device list")
                        })?;
                        let sealed = bundle
                            .get("sealed")
                            .and_then(Value::as_str)
                            .ok_or_else(|| refuse("bundle_invalid", "the bundle holds no keys"))?;
                        (roster, sealed.to_string(), Some(n))
                    }
                    None => return Ok(json!({ "session": self.id, "pending": true })),
                },
                _ => {
                    return Err(refuse(
                        "invalid",
                        "send both `roster` and `sealed_bundle`, or neither",
                    ))
                }
            };
            self.accept(&roster, &sealed)?;
            if let Some(n) = n {
                self.consumed(n);
            }
        }
        let Some(accepted) = &self.accepted else {
            return Err(refuse(
                "pair_not_ready",
                "the enrollment has not been accepted",
            ));
        };
        if params.get("password").is_none() {
            return Ok(json!({
                "session": self.id,
                "accepted": true,
                "account": self.account,
                "kdf": accepted.header.kdf_value(),
            }));
        }
        self.complete(host, params)
    }

    /// Verify what the approver finished with and open the sealed bundle.
    ///
    /// The roster is replayed from the root the confirmed offer named. This device must be enrolled in it by exactly the
    /// approver it paired with, with the pairing proof and the bytes it countersigned, and the approver must still be
    /// active. The bundle opens only for the transcript of this pairing and the head of that roster.
    fn accept(&mut self, roster_value: &Value, sealed_hex: &str) -> JobResult<()> {
        let order = |m: &'static str| refuse("pair_not_ready", m);
        let root = self
            .session
            .root()
            .map_err(|_| order("the codes have not been confirmed"))?
            .clone();
        let countersigned = self
            .signing_bytes
            .clone()
            .ok_or_else(|| order("the enrollment has not been countersigned"))?;
        let (offer, nonce_new) = match (&self.offer, self.nonce_new) {
            (Some(offer), Some(nonce_new)) => (offer.clone(), nonce_new),
            _ => return Err(order("there is no offer")),
        };
        let bad_bundle = |m: &'static str| refuse("bundle_invalid", m);
        let sealed = hex_decode(sealed_hex)
            .filter(|bytes| bytes.len() <= MAX_BUNDLE_BYTES)
            .ok_or_else(|| bad_bundle("the bundle is not valid"))?;

        let bad_roster = |m: &'static str| refuse("roster_invalid", m);
        let items = roster_value
            .as_array()
            .filter(|items| !items.is_empty() && items.len() <= MAX_ROSTER_ENTRIES)
            .ok_or_else(|| bad_roster("the device list is not readable"))?;
        let entries: Vec<RosterEntry> = items
            .iter()
            .map(|item| parse_entry(item.clone()))
            .collect::<Option<Vec<RosterEntry>>>()
            .ok_or_else(|| bad_roster("a device list entry is not readable"))?;
        let mut roster = Roster::new(&self.account, root.clone());
        for entry in &entries {
            roster
                .apply(entry)
                .map_err(|_| bad_roster("the device list does not verify from the trusted root"))?;
        }
        let me = self.keys.id();
        let record = roster
            .device(me)
            .filter(|record| record.revoked.is_none())
            .ok_or_else(|| bad_roster("this device is not in the device list"))?;
        let entry = roster
            .entry(record.enrolled_seq)
            .ok_or_else(|| bad_roster("this device's enrollment is not in the device list"))?;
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
            && ct_eq(&entry.signing_bytes(), &countersigned)
            && roster.is_active(&offer.approver);
        if !enrolled_as_paired {
            return Err(bad_roster(
                "this device was not enrolled by the device it paired with",
            ));
        }

        let transcript = EnrollTranscript {
            slot: &self.slot,
            account: &self.account,
            approver: offer.approver.as_str(),
            new_device: me.as_str(),
            root_device: root.as_str(),
            nonce_new,
            nonce_approver: offer.nonce_approver,
            roster_seq: roster.head_seq(),
            roster_head: roster.head_hash(),
        };
        let contents = open_bundle(&self.keys, &transcript, &sealed)
            .map_err(|_| bad_bundle("the sealed keys do not open for this device"))?;
        let header: Value = serde_json::from_slice(&contents.header_json)
            .map_err(|_| bad_bundle("the vault header in the bundle is not valid"))?;
        let header = Header::from_value(&header)
            .ok_or_else(|| bad_bundle("the vault header in the bundle is not valid"))?;
        let opened = Opened {
            root: contents.root,
            header,
        };
        if !opened.header.check(&self.account) {
            return Err(bad_bundle("the vault header in the bundle is not valid"));
        }
        // The vault validates the key derivation cost and the format when it reads the file.
        Vault::open_from_bytes(&opened.header.to_file())
            .map_err(|_| bad_bundle("the vault header in the bundle is not valid"))?;
        self.accepted = Some(Accepted {
            root: opened.root,
            root_device: root,
            header: opened.header,
        });
        Ok(())
    }

    /// Derive the opening key from the password over the bundle's header, unwrap the header's root key and require it
    /// to equal the root key the approver sealed. Then write, in this order: the device keys (credential store), the
    /// sync state, and last the vault file, which is what makes this device a member. Then unlock the vault from the
    /// root key and start sync.
    fn complete(&self, host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
        let Some(accepted) = &self.accepted else {
            return Err(refuse(
                "pair_not_ready",
                "the enrollment has not been accepted",
            ));
        };
        let password = Zeroizing::new(text(params, "password")?.to_string());
        if password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
            return Err(refuse("invalid", "the password is empty or too long"));
        }
        let mut vault =
            Vault::open_from_bytes(&accepted.header.to_file()).map_err(vault_refusal)?;
        vault.unlock(&password).map_err(vault_refusal)?;
        let derived = vault.export_root_key().map_err(vault_refusal)?;
        if !ct_eq(derived.expose(), accepted.root.as_slice()) {
            return Err(refuse(
                "bundle_invalid",
                "the vault header does not match the keys the approver sent",
            ));
        }
        drop(derived);

        if host.vault_path.exists() {
            return Err(refuse(
                "vault_exists",
                "a vault appeared on this device while joining",
            ));
        }
        host.reconcile_interrupted_install()?;

        let (sign_seed, enc_seed) = seeds_of(&self.seeds)?;
        let keys = DeviceKeys::from_seeds(sign_seed, enc_seed).map_err(sync_refusal)?;
        let client = SyncClient::join(
            &self.account,
            keys,
            accepted.root_device.clone(),
            SyncConfig::default(),
        )
        .map_err(sync_refusal)?;
        let file = vault.to_bytes().map_err(vault_refusal)?;
        install(host, &self.account, &file, self.seeds.as_slice(), &client)?;
        vault.lock();

        let unlocked = host.vault_handle().is_some_and(|handle| {
            with_vault(&handle, |v| {
                v.unlock_with_root_key(RootKey::from_bytes(&accepted.root))
                    .map_err(Fail::from)
            })
            .is_ok()
        });
        let host_saved = match (&self.relay_host, host.server_host()) {
            (Some(name), None) => host.apply_host(Some(name.clone())).is_ok(),
            _ => false,
        };
        SyncHost::ensure_started(host);
        Ok(json!({
            "session": self.id,
            "joined": true,
            "account": self.account,
            "device_id": self.keys.id().as_str(),
            "unlocked": unlocked,
            "host_saved": host_saved,
        }))
    }
}

/// Write what makes this device a member, in this order: the device keys (credential store), the sync state, and last
/// the vault file. A failure takes back what was written.
fn install(
    host: &Arc<SyncHost>,
    account: &str,
    file: &[u8],
    seeds: &[u8],
    client: &SyncClient,
) -> JobResult<()> {
    // Compute every in-memory artifact and stage the native vault before mutating keychain or sync state.
    let encoded = Zeroizing::new(base64_encode(seeds));
    let state = encode_state(
        &host.state_format(),
        account,
        None,
        &BTreeSet::new(),
        client.snapshot(),
    )
    .map_err(|m| refuse("state", m))?;
    let prepared = host.prepare_native_restore(file)?;

    let key_store = |e: String| refuse("key_store", e);
    let rollback = |wrote_keys: bool, wrote_state: bool| {
        if wrote_state {
            let _ = std::fs::remove_file(&host.snapshot_path);
        }
        if wrote_keys {
            let _ = host.store.delete(DEVICE_KEY_ACCOUNT);
        }
        host.clear_install_intent();
    };

    host.begin_install_intent("join", account)?;
    if let Err(e) = host.store.set_str(DEVICE_KEY_ACCOUNT, &encoded) {
        rollback(false, false);
        return Err(key_store(e.to_string()));
    }
    if let Err(e) = rightkit_fs::atomic::atomic_write_private(&host.snapshot_path, &state) {
        rollback(true, false);
        return Err(refuse(
            "state",
            format!("the sync state could not be written: {e}"),
        ));
    }
    if let Err(failure) = host.install_portable_vault(file, prepared) {
        if !failure.uncertain_publish {
            rollback(true, true);
        }
        return Err(failure.error);
    }
    host.clear_install_intent();
    Ok(())
}

/// A sign-in whose device the server does not know yet. Nothing of it is on this device.
pub(super) struct SigningIn {
    account: String,
    device: String,
    file: Vec<u8>,
    seeds: Zeroizing<[u8; 64]>,
    client: SyncClient,
}

/// `vault.sync.sign_in {account, password, state}`: [`sign_in_begin`] and [`sign_in_finish`] at once, for a host that
/// posts `enroll` afterwards.
fn sign_in(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let mut answer = sign_in_begin(host, params)?;
    sign_in_finish(host, &answer)?;
    answer["signed_in"] = json!(true);
    Ok(answer)
}

/// `vault.sync.sign_in_finish {device_id, write?}`: writes the vault of the `sign_in_begin` that answered `device_id` and
/// leaves it locked. Sync brings the items. Another sign-in that began since is not touched: its device is not the one
/// the caller enrolled. `write: false` forgets the sign-in and writes nothing.
fn sign_in_finish(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let device = text(params, "device_id")?;
    let signing_in = host
        .signing_in
        .lock()
        .map_err(|_| refuse("error", "the sign-in state is unavailable"))?
        .take_if(|s| s.device == device)
        .ok_or_else(|| refuse("invalid", "that sign-in is not the one that is open"))?;
    if params.get("write").and_then(Value::as_bool) == Some(false) {
        return Ok(json!({ "signed_in": false }));
    }
    if host.vault_path.exists() {
        return Err(refuse(
            "vault_exists",
            "a vault appeared on this device while signing in",
        ));
    }
    install(
        host,
        &signing_in.account,
        &signing_in.file,
        signing_in.seeds.as_slice(),
        &signing_in.client,
    )?;
    Ok(json!({ "signed_in": true, "account": signing_in.account }))
}

/// `vault.sync.sign_in_begin {account, password, state}`: a new device with the password and nothing else (P1.5).
/// `state` is the answer of `GET /v2/auth/header`, which the host fetched with its proved session. Writes nothing: the
/// host posts the answer's `enroll` to `/v2/auth/enroll` and then calls [`sign_in_finish`], so a connection that is
/// lost in between leaves this device as it was.
fn sign_in_begin(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    if host.vault_path.exists() {
        return Err(refuse(
            "vault_exists",
            "this device already has a vault; remove it before signing in",
        ));
    }
    host.reconcile_interrupted_install()?;
    let account = text(params, "account")?.to_string();
    let password = Zeroizing::new(text(params, "password")?.to_string());
    if password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
        return Err(refuse("invalid", "the password is empty or too long"));
    }
    let state: crate::SignInState = params
        .get("state")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .ok_or_else(|| refuse("invalid", "the server's answer is not readable"))?;
    let header = Header::from_value(&state.header)
        .filter(|h| h.check(&account))
        .ok_or_else(|| refuse("invalid", "the vault header is not this account's"))?;
    let mut vault = Vault::open_from_bytes(&header.to_file()).map_err(vault_refusal)?;
    vault.unlock(&password).map_err(vault_refusal)?;

    let mut seeds = Zeroizing::new([0u8; 64]);
    getrandom::fill(seeds.as_mut_slice())
        .map_err(|_| refuse("error", "the system random source failed"))?;
    let (sign_seed, enc_seed) = seeds_of(&seeds)?;
    let keys = DeviceKeys::from_seeds(sign_seed, enc_seed).map_err(sync_refusal)?;
    let device = keys.id().clone();
    let entry = crate::sign_in_browser(&state, &mut vault, &keys).map_err(sync_refusal)?;
    let root = state
        .roster
        .first()
        .map(|e| e.device.clone())
        .ok_or_else(|| refuse("invalid", "the device list is empty"))?;
    let client =
        SyncClient::join(&account, keys, root, SyncConfig::default()).map_err(sync_refusal)?;
    let file = vault.to_bytes().map_err(vault_refusal)?;
    vault.lock();
    *host
        .signing_in
        .lock()
        .map_err(|_| refuse("error", "the sign-in state is unavailable"))? = Some(SigningIn {
        account: account.clone(),
        device: device.as_str().to_string(),
        file,
        seeds,
        client,
    });
    Ok(json!({
        "account": account,
        "device_id": device.as_str(),
        "enroll": crate::enroll_body(&entry),
    }))
}

/// `vault.sync.take_header {account, password, state, lock_generation?}`: the master password was
/// reset elsewhere, and this vault still
/// has the forgotten one. `state` is the answer of `GET /v2/auth/header`, fetched with a session the new password proved.
/// The signed record in it is checked as a sync pass checks one, its header is opened with the password, and the vault
/// here takes it over when the root key inside opens this vault too. Items, unsent changes, device keys and sync state
/// stay as they are, and the vault is left locked for the window: the host unlocks it with `vault.unlock`.
///
/// `other_account`: not this vault's account. `not_synced`: this vault never synced, so it cannot check the server.
/// `header_old`: the server's header is not a newer one that the password opens. `header_untrusted`: no member device
/// signed it. `other_root`: it belongs to another root key. `locked_meanwhile`: there was a lock since the
/// `lock_generation` given, so nothing is taken.
fn take_header(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
    let account = text(params, "account")?;
    let password = Zeroizing::new(text(params, "password")?.to_string());
    if password.is_empty() || password.len() > MAX_PASSWORD_BYTES {
        return Err(refuse("invalid", "the password is empty or too long"));
    }
    let state: crate::SignInState = params
        .get("state")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .ok_or_else(|| refuse("invalid", "the server's answer is not readable"))?;
    let handle = host
        .vault_handle()
        .ok_or_else(|| refuse("error", "the vault is unavailable"))?;
    let other_account = || refuse("other_account", "that is not this vault's account");
    handle.as_engine(EngineUse::Sync, || {
        handle.access().with(|vault| {
            (vault.account() == account)
                .then_some(())
                .ok_or_else(other_account)
        })
    })?;

    let not_synced = || {
        refuse(
            "not_synced",
            "this vault has never synced, so the server's header cannot be checked",
        )
    };
    let stale = || {
        refuse(
            "header_old",
            "the sync server does not have the new password yet: open the website once, then try again",
        )
    };
    if !host
        .store
        .exists(DEVICE_KEY_ACCOUNT)
        .map_err(|e| refuse("key_store", e.to_string()))?
    {
        return Err(not_synced());
    }
    let snapshot = std::fs::read(&host.snapshot_path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => not_synced(),
        _ => refuse("state", format!("the sync state could not be read: {e}")),
    })?;
    let keys = device_keys(&host.store).map_err(|m| refuse("key_store", m))?;
    // A copy to check with: it is never saved.
    let (mut client, ..) = load_state(&snapshot, &host.state_format(), account, keys)
        .map_err(|_| refuse("state", "the sync state file is not readable"))?;
    let record: SignedHeader = serde_json::from_value(state.record.clone()).map_err(|_| stale())?;
    let untrusted = |_| {
        refuse(
            "header_untrusted",
            "no device of this account signed the server's header",
        )
    };
    client.follow_roster(&state.roster).map_err(untrusted)?;
    let header = client.check_record(&record).map_err(untrusted)?;
    if !header.check(account) {
        return Err(refuse("invalid", "the vault header is not this account's"));
    }
    let mut served = Vault::open_from_bytes(&header.to_file()).map_err(vault_refusal)?;
    served.unlock(&password).map_err(|_| stale())?;
    let root = served.export_root_key().map_err(vault_refusal)?;
    served.lock();

    let other_root = || {
        refuse(
            "other_root",
            "the server's header does not open the vault on this device",
        )
    };
    // As the engine: an open extension keeps the keys and stays open, and the window is not opened.
    handle.as_engine(EngineUse::Sync, || {
        handle.access().with(|vault| {
            if vault.account() != account {
                return Err(other_account());
            }
            // Under the vault lock, as every lock is: none can come between this and the write.
            if let Some(since) = params.get("lock_generation") {
                if since.as_u64() != Some(handle.lock_generation()) {
                    return Err(refuse(
                        "locked_meanwhile",
                        "the vault was locked while this was under way",
                    ));
                }
            }
            let held = vault.is_unlocked();
            if !held {
                vault
                    .unlock_with_root_key(RootKey::from_bytes(root.expose()))
                    .map_err(|_| other_root())?;
            }
            let taken = match vault.export_root_key() {
                Ok(mine) if mine.expose() == root.expose() => client
                    .take_checked_header(vault, &record, &header)
                    .map_err(sync_refusal)
                    .and_then(|taken| taken.then_some(()).ok_or_else(stale)),
                Ok(_) => Err(other_root()),
                Err(error) => Err(vault_refusal(error)),
            };
            if !held {
                vault.lock();
            }
            taken
        })
    })?;
    Ok(json!({ "account": account }))
}

/// What the approver's bundle held, as this device keeps it until the password confirms it.
struct Opened {
    root: Zeroizing<[u8; 32]>,
    header: Header,
}
