//! Pairing with the browser as the NEW device (W3-07). `PairingSession` mirrors `rightkit-vault-sync`'s
//! `NewDeviceSession` and adds what the browser needs on top of it: the device keys generated inside the core, the
//! short-code attempt budget as the web worker reads it, the roster check, and the sealed enrollment bundle.
//!
//! ```text
//!   start            keys, request { account, signKey, encKey, commit }
//!   receive_offer    offer { approver, root, nonceApprover }  ->  reveal { nonceNew } and the six-digit code (once)
//!   confirm_code     the typed digits, constant time; three wrong and the session is burned
//!   countersign      the approver's draft Enroll entry, checked against this session's own request and offer
//!   accept_enrollment  the roster (replayed from the root the confirmed offer named) and the sealed bundle
//!   finish_join      password + Secret Key, over the bundle's header: the same root key, or nothing
//! ```
//!
//! # The sealed bundle (the approver seals it, this device opens it)
//!
//! ```text
//! transcript = SHA-256(Enc("rightpass-web/enroll-transcript/1", str slot, str account, str approver id, str new device
//!              id, str root device id, bytes nonce_new (16), bytes nonce_approver (16), u64 roster head seq,
//!              bytes roster head hash (32)))
//! sealed     = ephemeral X25519 public key (32) | nonce (24) | XChaCha20-Poly1305 ciphertext and tag
//! key        = HKDF-SHA256(salt = transcript, ikm = X25519(ephemeral secret, new device enc key),
//!                          info = "rightpass-web/enroll-bundle/1 key")
//! aad        = transcript
//! plaintext  = Account Root Key (32) | recovery generation (u64 big-endian) | the public vault header as JSON
//!              (`HeaderWire`: format, vaultId, kdf, saltHex, rootKey)
//! ```
//!
//! The roster head in the transcript is the head of the roster the approver sends with the bundle, so a bundle opens only
//! against the roster it was sealed for.
#![deny(unsafe_code)]

use rightkit_password_vault::KdfParams;
use rightkit_vault_sync::{
    Action, DeviceId, DeviceKeys, NewDeviceSession, PairingOffer, PairingProof, MAX_WRONG_CODES,
};
use serde::{Deserialize, Serialize};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use crate::crypt::{
    aead_open, aead_seal, ct_eq, hex_decode, hex_encode, hkdf32, random_key, seal_device_keys,
    sha256, unlock_root, Enc, Key32, SealedRoot, NONCE_LEN,
};
use crate::error::{Code, CoreError, Result};
use crate::roster::{parse_entries, parse_entry, replay, PinWire};
use crate::session::{check_capacity, check_password, take_kit, to_params, valid_id};
use crate::wire::{EnvelopeWire, HeaderWire, KdfWire, MetaWire};
use crate::{MAX_BUNDLE_BYTES, MAX_OFFER_BYTES, VAULT_FORMAT};

const TRANSCRIPT_DOMAIN: &str = "rightpass-web/enroll-transcript/1";
const BUNDLE_INFO: &[u8] = b"rightpass-web/enroll-bundle/1 key";
/// The digits of the short code (`LIMITS.codeDigits` in `web/src/enroll/types.ts`).
const CODE_DIGITS: usize = 6;
/// A wrapped 32-byte key: the key and the 16-byte tag.
const WRAPPED_KEY_BYTES: usize = 48;

/// What the two devices agreed in the pairing and the roster head the approver signed. Both sides hash it.
#[derive(Debug, Clone, Copy)]
pub struct Transcript<'a> {
    pub slot: &'a str,
    pub account: &'a str,
    pub approver: &'a str,
    pub new_device: &'a str,
    pub root_device: &'a str,
    pub nonce_new: [u8; 16],
    pub nonce_approver: [u8; 16],
    pub roster_seq: u64,
    pub roster_head: [u8; 32],
}

impl Transcript<'_> {
    /// The hash that salts the bundle key and is its associated data.
    pub fn hash(&self) -> [u8; 32] {
        let mut e = Enc::new(TRANSCRIPT_DOMAIN);
        e.str(self.slot);
        e.str(self.account);
        e.str(self.approver);
        e.str(self.new_device);
        e.str(self.root_device);
        e.bytes(&self.nonce_new);
        e.bytes(&self.nonce_approver);
        e.u64(self.roster_seq);
        e.bytes(&self.roster_head);
        sha256(&e.finish())
    }
}

/// What the approver seals the bundle for: the transcript, the new device's encryption key and the recovery generation.
#[derive(Debug, Clone, Copy)]
pub struct BundleSeal<'a> {
    pub transcript: Transcript<'a>,
    pub new_enc_key: [u8; 32],
    pub generation: u64,
}

fn bundle_key(shared: &[u8; 32], transcript: &[u8; 32]) -> Result<Key32> {
    hkdf32(Some(transcript.as_slice()), shared.as_slice(), BUNDLE_INFO)
}

/// The approver's side: seal the root key, the generation and the public header to the new device.
pub(crate) fn seal_bundle(
    params: &BundleSeal<'_>,
    root: &[u8; 32],
    header: &HeaderWire,
) -> Result<Vec<u8>> {
    let transcript = params.transcript.hash();
    let seed = random_key()?;
    let ephemeral = StaticSecret::from(*seed);
    let ephemeral_public = PublicKey::from(&ephemeral).to_bytes();
    let shared = ephemeral.diffie_hellman(&PublicKey::from(params.new_enc_key));
    if !shared.was_contributory() {
        return Err(CoreError::bundle_invalid(
            "The new device's key is not usable.",
        ));
    }
    let key = bundle_key(shared.as_bytes(), &transcript)?;
    let header_json = serde_json::to_vec(header).map_err(|_| CoreError::internal())?;
    let mut plain: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(40 + header_json.len()));
    plain.extend_from_slice(root.as_slice());
    plain.extend_from_slice(&params.generation.to_be_bytes());
    plain.extend_from_slice(&header_json);
    let (nonce, sealed) = aead_seal(&key, &transcript, &plain)?;
    let mut out = Vec::with_capacity(32 + NONCE_LEN + sealed.len());
    out.extend_from_slice(&ephemeral_public);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// What the bundle held.
struct Opened {
    root: Key32,
    generation: u64,
    header: HeaderWire,
}

fn open_bundle(enc_seed: &[u8; 32], transcript: &[u8; 32], sealed: &[u8]) -> Result<Opened> {
    let bad = || CoreError::bundle_invalid("The sealed keys do not open for this device.");
    let (ephemeral, rest) = sealed.split_at_checked(32).ok_or_else(bad)?;
    let (nonce, ciphertext) = rest.split_at_checked(NONCE_LEN).ok_or_else(bad)?;
    let ephemeral = <[u8; 32]>::try_from(ephemeral).map_err(|_| bad())?;
    let nonce = <[u8; NONCE_LEN]>::try_from(nonce).map_err(|_| bad())?;
    let secret = StaticSecret::from(*enc_seed);
    let shared = secret.diffie_hellman(&PublicKey::from(ephemeral));
    if !shared.was_contributory() {
        return Err(bad());
    }
    let key = bundle_key(shared.as_bytes(), transcript)?;
    let plain = aead_open(&key, transcript, &nonce, ciphertext).ok_or_else(bad)?;
    let (root, rest) = plain.split_at_checked(32).ok_or_else(bad)?;
    let (generation, header) = rest.split_at_checked(8).ok_or_else(bad)?;
    let root = Zeroizing::new(<[u8; 32]>::try_from(root).map_err(|_| bad())?);
    let generation = u64::from_be_bytes(<[u8; 8]>::try_from(generation).map_err(|_| bad())?);
    let header: HeaderWire = serde_json::from_slice(header).map_err(|_| bad())?;
    Ok(Opened {
        root,
        generation,
        header,
    })
}

/// The bundle's header must be this account's, in the format this build reads, at a cost the vault accepts, with a
/// wrapped root key of the right shape.
fn check_header(header: &HeaderWire, account: &str) -> Result<()> {
    to_params(header.kdf)?;
    let shaped = header.format == VAULT_FORMAT
        && header.vault_id == account
        && hex_decode(&header.salt_hex).is_some_and(|s| s.len() == 16)
        && hex_decode(&header.root_key.n).is_some_and(|n| n.len() == NONCE_LEN)
        && hex_decode(&header.root_key.c).is_some_and(|c| c.len() == WRAPPED_KEY_BYTES);
    if shaped {
        Ok(())
    } else {
        Err(CoreError::bundle_invalid(
            "The vault header in the bundle is not valid.",
        ))
    }
}

// ---- the JSON shapes ----------------------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestWire<'a> {
    account: &'a str,
    sign_key: String,
    enc_key: String,
    commit: &'a str,
}

/// The approver's nonce as hex (the boundary's byte form), or as an array of sixteen numbers (what the crate's own serde
/// writes).
#[derive(Deserialize)]
#[serde(untagged)]
enum NonceIn {
    Hex(String),
    Bytes(Vec<u8>),
}

impl NonceIn {
    fn into_array(self) -> Option<[u8; 16]> {
        let bytes = match self {
            NonceIn::Hex(text) => hex_decode(&text)?,
            NonceIn::Bytes(bytes) => bytes,
        };
        <[u8; 16]>::try_from(bytes).ok()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OfferWire {
    approver: String,
    root: String,
    nonce_approver: NonceIn,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevealWire {
    nonce_new: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OfferReply {
    reveal_json: String,
    code: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EnrollmentWire<'a> {
    roster_seq: u64,
    roster_hash: &'a str,
    root_device: &'a str,
    generation: u64,
    kdf: KdfWire,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JoinWire<'a> {
    meta: MetaWire,
    device_keys: EnvelopeWire,
    pin: &'a PinWire,
}

fn to_json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| CoreError::internal())
}

fn order(message: &'static str) -> CoreError {
    CoreError::pair_order(message)
}

/// The two 32-byte seeds inside the 64 bytes the session keeps: sign seed, then enc seed.
fn seeds_of(seeds: &[u8; 64]) -> Result<(&[u8; 32], &[u8; 32])> {
    let (sign, rest) = seeds
        .split_first_chunk::<32>()
        .ok_or_else(CoreError::internal)?;
    let enc = <&[u8; 32]>::try_from(rest).map_err(|_| CoreError::internal())?;
    Ok((sign, enc))
}

/// What `accept_enrollment` verified and `finish_join` needs.
struct Accepted {
    root: Key32,
    header: HeaderWire,
    pin: PinWire,
}

/// The new device's side of one pairing. Not `Clone`: the keys are in it.
pub struct PairingSession {
    account: String,
    keys: DeviceKeys,
    seeds: Zeroizing<[u8; 64]>,
    session: NewDeviceSession,
    offer: Option<PairingOffer>,
    nonce_new: Option<[u8; 16]>,
    wrong: u32,
    burned: bool,
    confirmed: bool,
    countersigned: Option<Vec<u8>>,
    accepted: Option<Accepted>,
}

impl PairingSession {
    /// Generate the device keys and the pairing request. Returns the session and the request as JSON
    /// `{ account, signKey, encKey, commit }`. An account that is not a valid name is `invalid`.
    pub fn start(account: &str) -> Result<(PairingSession, String)> {
        if !valid_id(account) {
            return Err(CoreError::invalid("The account id is not valid."));
        }
        let mut seeds = Zeroizing::new([0u8; 64]);
        getrandom::fill(seeds.as_mut_slice()).map_err(|_| CoreError::internal())?;
        let (sign_seed, enc_seed) = seeds_of(&seeds)?;
        let keys =
            DeviceKeys::from_seeds(sign_seed, enc_seed).map_err(|_| CoreError::internal())?;
        let (session, request) = NewDeviceSession::start(&keys, account)
            .map_err(|_| CoreError::invalid("The pairing could not be started."))?;
        let json = to_json(&RequestWire {
            account: &request.account,
            sign_key: hex_encode(&request.sign_key),
            enc_key: hex_encode(&request.enc_key),
            commit: &request.commit,
        })?;
        Ok((
            PairingSession {
                account: account.to_string(),
                keys,
                seeds,
                session,
                offer: None,
                nonce_new: None,
                wrong: 0,
                burned: false,
                confirmed: false,
                countersigned: None,
                accepted: None,
            },
            json,
        ))
    }

    /// This device's id, derived from both public keys.
    pub fn device_id(&self) -> String {
        self.keys.id().as_str().to_string()
    }

    /// Take the approver's offer, once. Returns `{ revealJson, code }` as JSON: the reveal to send back and the six
    /// digits to show.
    pub fn receive_offer(&mut self, offer_json: &str) -> Result<String> {
        if self.offer.is_some() {
            return Err(order("An offer was already received."));
        }
        if offer_json.len() > MAX_OFFER_BYTES {
            return Err(CoreError::invalid("The offer is too long."));
        }
        let wire: OfferWire = serde_json::from_str(offer_json)
            .map_err(|_| CoreError::invalid("The offer is not readable."))?;
        let bad = || CoreError::invalid("The offer is not valid.");
        let offer = PairingOffer {
            approver: DeviceId::parse(&wire.approver).map_err(|_| bad())?,
            root: DeviceId::parse(&wire.root).map_err(|_| bad())?,
            nonce_approver: wire.nonce_approver.into_array().ok_or_else(bad)?,
        };
        let (reveal, code) = self
            .session
            .receive_offer(&offer)
            .map_err(|_| CoreError::invalid("This device cannot be approved by itself."))?;
        self.nonce_new = Some(reveal.nonce_new);
        self.offer = Some(offer);
        to_json(&OfferReply {
            reveal_json: to_json(&RevealWire {
                nonce_new: hex_encode(&reveal.nonce_new),
            })?,
            code,
        })
    }

    /// The digits the person typed from the approver's screen. Digits only, constant time. A wrong or malformed entry
    /// counts; the third ends the session (`pair_burned`), and so does every later call.
    pub fn confirm_code(&mut self, typed: &str) -> Result<()> {
        if self.burned {
            return Err(Self::burned_error());
        }
        if self.offer.is_none() || self.confirmed {
            return Err(order("There is no code to confirm."));
        }
        let digits = typed.trim();
        let well_formed = digits.len() == CODE_DIGITS && digits.bytes().all(|b| b.is_ascii_digit());
        if well_formed && self.session.confirm_code(digits).is_ok() {
            self.confirmed = true;
            return Ok(());
        }
        self.wrong += 1;
        if self.wrong >= MAX_WRONG_CODES {
            self.burned = true;
            return Err(Self::burned_error());
        }
        Err(CoreError::new(
            Code::PairMismatch,
            "That code does not match.",
        ))
    }

    fn burned_error() -> CoreError {
        CoreError::new(
            Code::PairBurned,
            "Too many wrong codes: start pairing again.",
        )
    }

    /// Check the approver's draft Enroll entry against this session's own request and offer and countersign it. Before
    /// the code was confirmed: `pair_order`. A draft that is not exactly this device enrolled by the approver it paired
    /// with, with the nonces of this pairing: `roster_invalid`.
    pub fn countersign(&mut self, draft_json: &str) -> Result<Vec<u8>> {
        if !self.confirmed || self.countersigned.is_some() {
            return Err(order("The codes have not been confirmed."));
        }
        let draft = parse_entry(draft_json)?;
        let signature = self.session.countersign(&self.keys, &draft).map_err(|_| {
            CoreError::roster_invalid("The draft is not the enrollment this device paired for.")
        })?;
        self.countersigned = Some(draft.signing_bytes());
        Ok(signature)
    }

    /// Verify what the approver finished with and open the sealed bundle.
    ///
    /// The roster is replayed from the root the confirmed offer named. This device must be enrolled in it by exactly
    /// the approver it paired with, with the pairing proof and the bytes it countersigned, and the approver must still be
    /// active. The bundle opens only for the transcript of this pairing and the head of that roster. Returns
    /// `{ rosterSeq, rosterHash, rootDevice, generation, kdf }` as JSON. `pair_order` before the code was confirmed and
    /// the draft countersigned, `roster_invalid`, `bundle_invalid`.
    pub fn accept_enrollment(
        &mut self,
        roster_json: &str,
        sealed_bundle: &[u8],
        slot: &str,
    ) -> Result<String> {
        let root = self
            .session
            .root()
            .map_err(|_| order("The codes have not been confirmed."))?
            .clone();
        let countersigned = self
            .countersigned
            .as_ref()
            .ok_or_else(|| order("The enrollment has not been countersigned."))?;
        let (offer, nonce_new) = match (&self.offer, self.nonce_new) {
            (Some(offer), Some(nonce_new)) => (offer, nonce_new),
            _ => return Err(order("There is no offer.")),
        };
        if self.accepted.is_some() {
            return Err(order("The enrollment was already accepted."));
        }
        if !valid_id(slot) || sealed_bundle.len() > MAX_BUNDLE_BYTES {
            return Err(CoreError::bundle_invalid("The bundle is not valid."));
        }

        let entries = parse_entries(roster_json)?;
        let roster = replay(&self.account, &root, &entries)?;
        let me = self.keys.id();
        let record = roster
            .device(me)
            .filter(|record| record.revoked.is_none())
            .ok_or_else(|| CoreError::roster_invalid("This device is not in the device list."))?;
        let entry = roster.entry(record.enrolled_seq).ok_or_else(|| {
            CoreError::roster_invalid("This device's enrollment is not in the device list.")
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
            return Err(CoreError::roster_invalid(
                "This device was not enrolled by the device it paired with.",
            ));
        }

        let transcript = Transcript {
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
        let (_sign_seed, enc_seed) = seeds_of(&self.seeds)?;
        let opened = open_bundle(enc_seed, &transcript.hash(), sealed_bundle)?;
        check_header(&opened.header, &self.account)?;

        let pin = PinWire {
            root_device: root.as_str().to_string(),
            roster_seq: roster.head_seq(),
            roster_hash: hex_encode(&roster.head_hash()),
            generation: opened.generation,
        };
        let reply = to_json(&EnrollmentWire {
            roster_seq: pin.roster_seq,
            roster_hash: &pin.roster_hash,
            root_device: &pin.root_device,
            generation: pin.generation,
            kdf: opened.header.kdf,
        })?;
        self.accepted = Some(Accepted {
            root: opened.root,
            header: opened.header,
            pin,
        });
        Ok(reply)
    }

    /// Derive the Account Unlock Key from the password and the Secret Key over the bundle's header, unwrap the header's
    /// root key and require it to equal the root key the approver sealed, in constant time. Returns
    /// `{ meta, deviceKeys, pin }` as JSON: the header with this device's id, the device key set sealed under the root
    /// key, and the roster position to pin. A wrong password or Secret Key is `unlock_failed` and leaves the session as
    /// it was; a root key that differs is `bundle_invalid`. `pair_order` before `accept_enrollment`.
    pub fn finish_join(
        &self,
        password: Zeroizing<String>,
        secret_key_kit: Zeroizing<String>,
    ) -> Result<String> {
        let accepted = self
            .accepted
            .as_ref()
            .ok_or_else(|| order("The enrollment has not been accepted."))?;
        check_password(&password)?;
        let kit = take_kit(Some(secret_key_kit))?;
        let header = &accepted.header;
        let kdf: KdfParams = to_params(header.kdf)?;
        check_capacity(&kdf, 0)?;
        let from_header = unlock_root(
            password,
            kit,
            &SealedRoot {
                account: &header.vault_id,
                salt_hex: &header.salt_hex,
                kdf,
                root_key: &header.root_key,
            },
        )?;
        if !ct_eq(from_header.as_slice(), accepted.root.as_slice()) {
            return Err(CoreError::bundle_invalid(
                "The vault header does not match the keys the approver sent.",
            ));
        }
        drop(from_header);

        let device_id = self.keys.id().as_str();
        let device_keys = seal_device_keys(&accepted.root, &self.account, device_id, &self.seeds)?;
        to_json(&JoinWire {
            meta: MetaWire {
                format: header.format.clone(),
                vault_id: header.vault_id.clone(),
                kdf: header.kdf,
                salt_hex: header.salt_hex.clone(),
                root_key: header.root_key.clone(),
                device_id: device_id.to_string(),
            },
            device_keys,
            pin: &accepted.pin,
        })
    }
}

impl core::fmt::Debug for PairingSession {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "PairingSession({})", self.keys.id())
    }
}
