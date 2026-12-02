//! The signed circle messages a computer sends a member: the member list and the removal, with
//! the canonical bytes each signature covers.
//!
//! Only data and the signed bytes live here. `rightkit-device-link-core` signs and applies them
//! on a computer; [`crate::verify`] checks them on a phone.

use serde::{Deserialize, Serialize};

use crate::circle::{CheckKey, EndorsementBatch, GrantPair};
use crate::device::DeviceRef;
use crate::wire::Enc;

const MEMBERS_DOMAIN: &str = "pulse-link/circle-members/v1";
const REVOKE_DOMAIN: &str = "pulse-link/circle-revoke/v1";
const PAIRING_DOMAIN: &str = "pulse-link/circle-pairing/v1";

/// One member as another member describes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircleMember {
    /// Id, platform and name. The id must derive from `public_key`.
    pub device: DeviceRef,
    /// Identity public key, 64 hex. It is also the device's mesh endpoint id.
    pub public_key: String,
    /// The relay URL this member is reached by, `https` only; a dial hint, never trusted.
    pub relay: Option<String>,
    /// A cloud agent of the owner: when its lease ends, in epoch ms. Signed only when present,
    /// so the bytes of every other member are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_lease_ms: Option<u64>,
}

/// A signed list of every member the issuer holds an endorsement for, for a device it just admitted
/// (or a phone that asks for it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberList {
    pub schema_version: u32,
    pub issuer_device_id: String,
    /// The device the list is for; a list names its reader.
    pub recipient_device_id: String,
    /// The recipient's admission id (32 hex), chosen by its admitter.
    pub introduction_id: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub members: Vec<CircleMember>,
    /// The endorsement batches that vouch for the listed members, and the chain of batches that
    /// endorse their signers. A listed member without a verifiable chain is not added.
    #[serde(default)]
    pub endorsements: Vec<EndorsementBatch>,
    /// The join-token endorsements (grant and redemption) of listed members that joined by token
    /// or QR, with no batch of their own.
    #[serde(default)]
    pub grant_pairs: Vec<GrantPair>,
    pub signature: String,
}

impl MemberList {
    /// The canonical bytes the issuer's device key signs.
    pub fn signing_input(&self) -> Vec<u8> {
        let mut enc = Enc::new(MEMBERS_DOMAIN)
            .str(&self.issuer_device_id)
            .str(&self.recipient_device_id)
            .str(&self.introduction_id)
            .u64(self.issued_at_ms)
            .u64(self.expires_at_ms)
            .u64(self.members.len() as u64);
        for member in &self.members {
            enc = encode_member(enc, member);
        }
        encode_pairs(encode_batches(enc, &self.endorsements), &self.grant_pairs).finish()
    }
}

/// A signed removal of one circle member, sent to each other member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircleRevoke {
    pub schema_version: u32,
    pub issuer_device_id: String,
    pub recipient_device_id: String,
    pub target_device_id: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub signature: String,
}

impl CircleRevoke {
    /// The canonical bytes the issuer's device key signs.
    pub fn signing_input(&self) -> Vec<u8> {
        Enc::new(REVOKE_DOMAIN)
            .str(&self.issuer_device_id)
            .str(&self.recipient_device_id)
            .str(&self.target_device_id)
            .u64(self.issued_at_ms)
            .u64(self.expires_at_ms)
            .finish()
    }
}

/// The pairing id two circle members both store for each other (32 hex): SHA-256 over the two
/// device ids in sorted order.
pub fn circle_pairing_id(a: &str, b: &str) -> String {
    let (low, high) = if a <= b { (a, b) } else { (b, a) };
    let digest = rightkit_crypto::sha256(&Enc::new(PAIRING_DOMAIN).str(low).str(high).finish());
    rightkit_crypto::hex_encode(&digest[..16])
}

/// An owner-check key in a message that carries one.
pub fn encode_check(enc: Enc, check: Option<&CheckKey>) -> Enc {
    match check {
        Some(c) => enc.u64(1).str(&c.device).str(&c.public_key),
        None => enc.u64(0),
    }
}

/// A member in a message that lists members.
pub fn encode_member(enc: Enc, member: &CircleMember) -> Enc {
    let enc = enc.device(&member.device).str(&member.public_key);
    let enc = match &member.relay {
        Some(relay) => enc.u64(1).str(relay),
        None => enc.u64(0),
    };
    match member.cloud_lease_ms {
        Some(lease) => enc.str("cloud").u64(lease),
        None => enc,
    }
}

/// A batch's signed bytes in a message that carries one (an introduction, a member list).
pub fn encode_batch(enc: Enc, batch: &EndorsementBatch) -> Enc {
    let mut enc = enc.u64(batch.bodies.len() as u64);
    for body in &batch.bodies {
        enc = encode_check(
            enc.str(&body.device_id).str(&body.public_key),
            body.member_check.as_ref(),
        )
        .u64(u64::from(body.can_admit))
        .u64(body.issued_at_ms);
    }
    let mut enc = enc.u64(batch.grants.len() as u64);
    for grant in &batch.grants {
        enc = enc
            .str(&grant.admitter_device_id)
            .str(&grant.pairing_id)
            .str(&grant.secret_hash)
            .u64(u64::from(grant.can_admit))
            .u64(grant.issued_at_ms)
            .u64(grant.expires_at_ms)
            .str(&grant.member_class)
            .u64(grant.lease_expires_at_ms);
    }
    let sig = &batch.sig;
    encode_check(enc, Some(&sig.check))
        .str(&sig.challenge)
        .str(&sig.client)
        .str(&sig.key_id)
        .str(&sig.nonce)
        .u64(sig.issued)
        .u64(sig.expires)
        .str(&sig.signature)
}

/// Grant pairs in a message that carries them: each pair's batch, then its redemption.
pub fn encode_pairs(enc: Enc, pairs: &[GrantPair]) -> Enc {
    let mut enc = enc.u64(pairs.len() as u64);
    for pair in pairs {
        let r = &pair.redemption;
        enc = encode_batch(enc, &pair.batch)
            .str(&r.pairing_id)
            .str(&r.joiner_device_id)
            .str(&r.joiner_public_key)
            .u64(r.redeemed_at_ms)
            .str(&r.member_class)
            .u64(r.lease_expires_at_ms)
            .str(&r.signature);
    }
    enc
}

/// Endorsement batches in a message that carries them.
pub fn encode_batches(enc: Enc, batches: &[EndorsementBatch]) -> Enc {
    let mut enc = enc.u64(batches.len() as u64);
    for batch in batches {
        enc = encode_batch(enc, batch);
    }
    enc
}
