//! Relay admission for a guest with no direct path (#492, review R04/R13/R20).
//!
//! The relay admits only endpoint ids it was told about, and a new guest's key exists only after
//! it installs. Two keys bridge that gap, and neither needs a secret on the wire:
//!
//! * The **bootstrap key**: an Ed25519 key whose seed is HKDF-SHA256 of the join token's secret
//!   (salt `pulse-relay-bootstrap-v1`, info the 16-byte pairing id). The minting computer derives
//!   its public half when it makes a guest link and tells the computer that decides relay
//!   admission (the hosted relay) to admit it until the link expires. The public key is the
//!   commitment to the token secret: only a holder of the secret can complete an iroh handshake
//!   as that endpoint. The guest uses it for one thing: dialling the minting computer on
//!   [`ALPN`] to enrol its real key.
//! * The guest's **device key**: on that stream the minting computer sends a fresh nonce and the
//!   guest signs [`enrol_signing_input`] (domain `pulse-relay-enrol-v1`, pairing id, nonce,
//!   bootstrap key, minting computer key, guest key) with its device key. The minting computer
//!   verifies it and forwards the proof; the deciding computer verifies it again before it admits
//!   the guest key, for the pairing only, until the approval window or the lease ends.
//!
//! Admission to the relay is never trust: every the host app endpoint still authenticates each peer by
//! its key and refuses an unpaired or unapproved one on everything but its open pairing ALPN.

use rightkit_crypto::Ed25519Signer;
use rightkit_device_link_types::registry::PairedDevice;
use rightkit_fs::digest::hex;

use super::LinkError;
use super::host_support::AdmitPairing;
use super::identity::{DeviceIdentity, verify};
use super::wire::{Enc, random, unhex};

/// The minting computer's enrolment protocol: dialled only by a bootstrap key it registered.
pub const ALPN: &[u8] = b"pulse/relay-enrol/1";
const BOOTSTRAP_SALT: &[u8] = b"pulse-relay-bootstrap-v1";
const ENROL_DOMAIN: &str = "pulse-relay-enrol-v1";
/// Longest relay admission file the engine writes (entries).
pub const ADMIT_FILE_MAX: usize = 4096;

/// The bootstrap key's seed for the token with `secret` and `pairing_id`. Treat it as the secret
/// it derives from: wipe it after use, never log it.
pub fn bootstrap_seed(secret: &[u8; 32], pairing_id: &[u8; 16]) -> Result<[u8; 32], LinkError> {
    let mut okm = rightkit_crypto::hkdf_sha256(secret, BOOTSTRAP_SALT, pairing_id, 32)
        .map_err(|_| LinkError::Malformed("bootstrap key"))?;
    let seed =
        <[u8; 32]>::try_from(okm.as_slice()).map_err(|_| LinkError::Malformed("bootstrap key"));
    rightkit_crypto::wipe(&mut okm);
    seed
}

/// The public half of the bootstrap key: the endpoint id the relay admits until the link expires.
pub fn bootstrap_key(secret: &[u8; 32], pairing_id: &[u8; 16]) -> Result<[u8; 32], LinkError> {
    let mut seed = bootstrap_seed(secret, pairing_id)?;
    let pair = Ed25519Signer::from_seed(&seed);
    rightkit_crypto::wipe(&mut seed);
    let pair = pair.map_err(|_| LinkError::Malformed("bootstrap key"))?;
    Ok(pair.public_key())
}

/// 64 lowercase hex characters (an endpoint id or device public key).
pub fn is_key_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 32 lowercase hex characters (a pairing id or an enrolment nonce).
pub fn is_id_hex(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A fresh enrolment nonce, 32 lowercase hex.
pub fn nonce() -> Result<String, LinkError> {
    Ok(hex(&random::<16>()?))
}

/// The bytes the guest's device key signs: domain, pairing id, nonce, bootstrap key, minting
/// computer key and guest key, each lowercase hex and length-prefixed.
pub fn enrol_signing_input(
    pairing_id: &str,
    nonce: &str,
    bootstrap: &str,
    host: &str,
    guest: &str,
) -> Vec<u8> {
    Enc::new(ENROL_DOMAIN)
        .str(pairing_id)
        .str(nonce)
        .str(bootstrap)
        .str(host)
        .str(guest)
        .finish()
}

/// The guest's proof, 128 hex, by its own device key.
pub fn sign_enrol(
    identity: &DeviceIdentity,
    pairing_id: &str,
    nonce: &str,
    bootstrap: &str,
    host: &str,
) -> String {
    identity.sign(&enrol_signing_input(
        pairing_id,
        nonce,
        bootstrap,
        host,
        &identity.public_key_hex(),
    ))
}

/// An owner device's signature, 128 hex, over changes to the access list a relay keeps itself:
/// `rightkit-relay-access-v1`, the relay's host and the SHA-256 of the request body in hex, joined
/// by line feeds.
pub fn sign_relay_access(identity: &DeviceIdentity, host: &str, body: &[u8]) -> String {
    let digest = rightkit_fs::digest::sha256_bytes(body);
    identity.sign(format!("rightkit-relay-access-v1\n{host}\n{digest}").as_bytes())
}

/// This computer's signature, 128 hex, over one request to the owner's signaling Worker:
/// `rightkit-signal-v1`, the address, `POST`, the path, the time and the body's SHA-256.
pub fn sign_signal_post(
    identity: &DeviceIdentity,
    address: &str,
    path: &str,
    at_ms: u64,
    body: &[u8],
) -> String {
    let digest = rightkit_fs::digest::sha256_bytes(body);
    identity
        .sign(format!("rightkit-signal-v1\n{address}\nPOST\n{path}\n{at_ms}\n{digest}").as_bytes())
}

/// Checks a guest's proof: every field well formed, the guest key distinct from the bootstrap and
/// minting keys, and the signature valid under the guest key.
pub fn verify_enrol(
    guest: &str,
    pairing_id: &str,
    nonce: &str,
    bootstrap: &str,
    host: &str,
    signature: &str,
) -> Result<(), LinkError> {
    if !is_key_hex(guest)
        || !is_key_hex(bootstrap)
        || !is_key_hex(host)
        || !is_id_hex(pairing_id)
        || !is_id_hex(nonce)
    {
        return Err(LinkError::Malformed("relay enrolment"));
    }
    if guest == bootstrap || guest == host {
        return Err(LinkError::Malformed("relay enrolment key"));
    }
    let key = unhex::<32>(guest)?;
    let signature = unhex::<64>(signature)?;
    verify(
        &key,
        &enrol_signing_input(pairing_id, nonce, bootstrap, host, guest),
        &signature,
    )
}

/// The relay admission file the deciding computer writes for `rightkit-mesh-admission
/// --grant-file`: a comment header, then one line per admitted endpoint id, sorted, each either
/// `<64 hex>` (no expiry: a circle member) or `<64 hex> <epoch ms>` (admitted until then). A key
/// listed twice keeps the later expiry, and no expiry wins. Malformed keys and anything past
/// [`ADMIT_FILE_MAX`] entries are left out.
pub fn render_admit_file(entries: &[(String, Option<u64>)]) -> String {
    let mut merged: std::collections::BTreeMap<&str, Option<u64>> =
        std::collections::BTreeMap::new();
    for (key, until) in entries {
        if !is_key_hex(key) {
            continue;
        }
        let slot = merged.entry(key.as_str()).or_insert(*until);
        *slot = match (*slot, *until) {
            (None, _) | (_, None) => None,
            (Some(a), Some(b)) => Some(a.max(b)),
        };
    }
    let mut out = String::from(
        "# Written by the device engine. Do not edit:\n\
         # it is rewritten from the circle registry and the live guest enrolments.\n",
    );
    for (key, until) in merged.into_iter().take(ADMIT_FILE_MAX) {
        match until {
            None => out.push_str(&format!("{key}\n")),
            Some(ms) => out.push_str(&format!("{key} {ms}\n")),
        }
    }
    out
}

/// A guest link the minting computer holds open for enrolment.
pub struct EnrolSlot {
    pub pairing_id: String,
    pub bootstrap: [u8; 32],
    pub expires_ms: u64,
    pub lease_until_ms: u64,
    pub guest: Option<String>,
}

/// The open link whose registered bootstrap key is `peer`, after ended ones are dropped.
pub fn slot_for<'a>(
    slots: &'a mut Vec<EnrolSlot>,
    peer: &[u8; 32],
    now: u64,
) -> Option<&'a EnrolSlot> {
    slots.retain(|s| s.expires_ms > now);
    slots.iter().find(|s| s.bootstrap == *peer)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindRefusal {
    Ended,
    OtherKey,
}

/// Bind the proven guest key to its link. A link takes one key.
pub fn bind_guest(
    slots: &mut [EnrolSlot],
    pairing_id: &str,
    guest: &str,
) -> Result<(), BindRefusal> {
    let slot = slots
        .iter_mut()
        .find(|s| s.pairing_id == pairing_id)
        .ok_or(BindRefusal::Ended)?;
    if slot.guest.as_deref().is_some_and(|bound| bound != guest) {
        return Err(BindRefusal::OtherKey);
    }
    slot.guest = Some(guest.to_string());
    Ok(())
}

/// How far into the future and how many registrations the deciding computer accepts.
pub struct AdmitBounds {
    pub link_ttl_ms: u64,
    pub skew_ms: u64,
    pub lease_max_ms: u64,
    pub guest_pending_ms: u64,
    pub per_minter: usize,
    pub total: usize,
}

/// One member's registration of a guest link, as received.
pub struct AdmitClaim<'a> {
    pub minted_by: &'a str,
    /// The minting computer's public key, which the guest's proof names.
    pub minter_key: &'a str,
    pub pairing_id: &'a str,
    pub bootstrap_key: &'a str,
    pub bootstrap_until_ms: u64,
    pub lease_expires_at_ms: u64,
    pub guest: Option<GuestClaim<'a>>,
}

pub struct GuestClaim<'a> {
    pub key: &'a str,
    pub until_ms: u64,
    pub nonce: &'a str,
    pub signature: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmitRefusal {
    OutOfRange,
    OtherBootstrapKey,
    BadProof,
    GuestWindow,
    OtherGuestKey,
    Revoked,
    Busy,
}

/// Keep a registration. A second one for the same link only narrows its windows. The caller has
/// checked who is asking and `pairing_id`, holds the lock, and saves `state` only on `Ok`.
pub fn register(
    state: &mut Vec<AdmitPairing>,
    claim: &AdmitClaim<'_>,
    now: u64,
    bounds: &AdmitBounds,
    revoked: impl Fn(&str) -> bool,
) -> Result<(), AdmitRefusal> {
    let (ttl, skew) = (bounds.link_ttl_ms, bounds.skew_ms);
    let bootstrap = claim.bootstrap_key;
    let lease = claim.lease_expires_at_ms;
    if !is_key_hex(bootstrap)
        || claim.bootstrap_until_ms > now.saturating_add(ttl + skew)
        || (claim.guest.is_none() && claim.bootstrap_until_ms <= now)
        || lease <= now
        || lease > now.saturating_add(ttl + bounds.lease_max_ms + skew)
    {
        return Err(AdmitRefusal::OutOfRange);
    }
    let at = state
        .iter()
        .position(|p| p.minted_by == claim.minted_by && p.pairing_id == claim.pairing_id);
    let mut entry = match at {
        Some(at) => state.remove(at),
        None => AdmitPairing {
            minted_by: claim.minted_by.to_string(),
            pairing_id: claim.pairing_id.to_string(),
            bootstrap_key: bootstrap.to_string(),
            bootstrap_until_ms: claim.bootstrap_until_ms,
            lease_expires_at_ms: lease,
            guest_key: None,
            guest_until_ms: 0,
        },
    };
    if entry.bootstrap_key != bootstrap {
        return Err(AdmitRefusal::OtherBootstrapKey);
    }
    entry.bootstrap_until_ms = entry.bootstrap_until_ms.min(claim.bootstrap_until_ms);
    entry.lease_expires_at_ms = entry.lease_expires_at_ms.min(lease);
    if let Some(guest) = &claim.guest {
        verify_enrol(
            guest.key,
            claim.pairing_id,
            guest.nonce,
            bootstrap,
            claim.minter_key,
            guest.signature,
        )
        .map_err(|_| AdmitRefusal::BadProof)?;
        if guest.until_ms <= now
            || guest.until_ms > now.saturating_add(ttl + bounds.guest_pending_ms + skew)
            || guest.until_ms > entry.lease_expires_at_ms
        {
            return Err(AdmitRefusal::GuestWindow);
        }
        if entry.guest_key.as_deref().is_some_and(|k| k != guest.key) {
            return Err(AdmitRefusal::OtherGuestKey);
        }
        if revoked(guest.key) {
            return Err(AdmitRefusal::Revoked);
        }
        entry.guest_key = Some(guest.key.to_string());
        entry.guest_until_ms = guest.until_ms;
    }
    let mine = state
        .iter()
        .filter(|p| p.minted_by == claim.minted_by)
        .count();
    if mine >= bounds.per_minter || state.len() >= bounds.total {
        return Err(AdmitRefusal::Busy);
    }
    state.push(entry);
    Ok(())
}

/// Drop registrations that ended or whose minter may no longer admit. `true` when any went.
pub fn prune_admitted(state: &mut Vec<AdmitPairing>, devices: &[PairedDevice], now: u64) -> bool {
    let before = state.len();
    state.retain(|p| {
        p.live(now)
            && devices.iter().any(|d| {
                d.device.device_id == p.minted_by && d.is_active() && !d.is_guest() && d.admit
            })
    });
    state.len() != before
}

/// The keys the relay admits, with when each ends: the host, its active devices and the open
/// registrations of keys that are not revoked.
pub fn admit_entries(
    own_key: String,
    devices: &[PairedDevice],
    state: &[AdmitPairing],
    now: u64,
) -> Vec<(String, Option<u64>)> {
    let mut entries: Vec<(String, Option<u64>)> = vec![(own_key, None)];
    for record in devices.iter().filter(|d| d.is_active()) {
        let until = record.guest.as_ref().map(|g| g.lease_expires_ms);
        entries.push((record.public_key.clone(), until));
    }
    let revoked = |key: &str| {
        devices
            .iter()
            .any(|d| d.public_key == key && !d.is_unrevoked())
    };
    for pairing in state {
        if now < pairing.bootstrap_until_ms && !revoked(&pairing.bootstrap_key) {
            entries.push((
                pairing.bootstrap_key.clone(),
                Some(pairing.bootstrap_until_ms),
            ));
        }
        if let Some(guest) = &pairing.guest_key
            && now < pairing.guest_until_ms
            && !revoked(guest)
        {
            entries.push((guest.clone(), Some(pairing.guest_until_ms)));
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_registration_narrows_and_keeps_the_bootstrap_key() {
        let bounds = AdmitBounds {
            link_ttl_ms: 100,
            skew_ms: 10,
            lease_max_ms: 1_000,
            guest_pending_ms: 100,
            per_minter: 1,
            total: 2,
        };
        let key = "ab".repeat(32);
        let other = "cd".repeat(32);
        let mut claim = AdmitClaim {
            minted_by: "m",
            minter_key: &key,
            pairing_id: "p",
            bootstrap_key: &key,
            bootstrap_until_ms: 90,
            lease_expires_at_ms: 500,
            guest: None,
        };
        let mut state = Vec::new();
        assert_eq!(register(&mut state, &claim, 0, &bounds, |_| false), Ok(()));
        claim.bootstrap_until_ms = 50;
        assert_eq!(register(&mut state, &claim, 0, &bounds, |_| false), Ok(()));
        assert_eq!(state[0].bootstrap_until_ms, 50);
        claim.bootstrap_until_ms = 111;
        assert_eq!(
            register(&mut state, &claim, 0, &bounds, |_| false),
            Err(AdmitRefusal::OutOfRange)
        );
        claim.bootstrap_until_ms = 90;
        claim.pairing_id = "q";
        assert_eq!(
            register(&mut state, &claim, 0, &bounds, |_| false),
            Err(AdmitRefusal::Busy)
        );
        claim.pairing_id = "p";
        claim.bootstrap_key = &other;
        assert_eq!(
            register(&mut state, &claim, 0, &bounds, |_| false),
            Err(AdmitRefusal::OtherBootstrapKey)
        );
    }
}
