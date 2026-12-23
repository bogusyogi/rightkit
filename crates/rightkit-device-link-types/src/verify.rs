//! Pure verification of the circle records a phone receives: an owner-check key's binding, an
//! endorsement batch, a join-token redemption, a signed member list and signed removals.
//!
//! No file, no socket, no clock and no error type of a transport: the caller passes the time and
//! the devices it already trusts, and gets back the devices to add and the ids to remove.

use std::collections::{HashMap, HashSet};

use rightkit_crypto::{
    ecdsa_p256_verify, ed25519_verify, hex_encode, rsa_pkcs1_sha256_verify, sha256, EcdsaEncoding,
};
use serde::{Deserialize, Serialize};

use crate::circle::{
    CheckKey, EndorsementBatch, EndorsementBody, GrantPair, KeyBinding, Redemption, TokenGrant,
    MEMBER_CLASS_GUEST, MEMBER_CLASS_MEMBER,
};
use crate::device::{DevicePlatform, DEVICE_REF_SCHEMA_VERSION};
use crate::list::{circle_pairing_id, CircleRevoke, MemberList};
use crate::registry::GUEST_LEASE_MAX_MS;
use crate::wire::{platform_tag, Enc};
use crate::PAIRING_TTL_MS;

const REDEEM_DOMAIN: &str = "pulse-circle-redeem-v2";
const DEVICE_ID_DOMAIN: &[u8] = b"pulse-link/device-id/v1";
const OWNER_DEVICE: &str = "mac-owner-check";
const HELLO_DEVICE: &str = "windows-hello";
const PROOF_MAX_LIFETIME: u64 = 120;
const CLOCK_SKEW_MS: u64 = 30_000;
const REDEMPTION_DELIVERY_ALLOWANCE_MS: u64 = 0;
const LIST_TTL_MS: u64 = 10 * 60 * 1000;
const REVOKE_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const MAX_MEMBERS: usize = 32;
const MAX_BATCHES: usize = 32;
const MAX_PAIRS: usize = 32;
const MAX_NAME_CHARS: usize = 64;
const MAX_RELAY_CHARS: usize = 256;

/// A device the phone already trusts, as it keeps the record.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownDevice {
    pub endpoint_id: String,
    pub device_id: String,
    pub name: Option<String>,
    pub platform: String,
    pub relay: Option<String>,
    pub paired_at_ms: u64,
    pub pairing_id: String,
    #[serde(default)]
    pub introduced_by: Option<String>,
    #[serde(default)]
    pub admit_check: Option<CheckKey>,
    #[serde(default)]
    pub endorsed_by: Option<CheckKey>,
    #[serde(default)]
    pub grant_pairing_id: Option<String>,
}

/// What a verified member list changes.
pub struct Verified {
    pub add: Vec<KnownDevice>,
    pub remove: Vec<String>,
}

/// Why a signed message was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListFault {
    Malformed(&'static str),
    NotAuthorized(&'static str),
    SignatureInvalid,
    Expired,
}

/// What the receiver knows when it checks a message.
#[derive(Clone, Copy)]
pub struct Local<'a> {
    pub me: &'a str,
    pub known: &'a [KnownDevice],
    pub revoked: &'a [String],
    pub schema_version: u32,
    pub now_ms: u64,
}

/// A device id and its identity key, hex.
#[derive(Clone, Copy)]
pub struct Party<'a> {
    pub id: &'a str,
    pub key_hex: &'a str,
}

/// The device id a public key derives to.
pub fn device_id_for_key(public_key: &[u8]) -> String {
    let mut input = DEVICE_ID_DOMAIN.to_vec();
    input.extend_from_slice(public_key);
    let digest = sha256(&input);
    format!("dev_{}", hex_encode(&digest[..16]))
}

fn unhex_vec(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2)
        || text.len() > 1200
        || !text.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

fn unhex_fixed<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 {
        return None;
    }
    unhex_vec(text)?.try_into().ok()
}

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_p256(public: &[u8]) -> bool {
    public.len() == 65 && public[0] == 4
}

fn is_hello_rsa(public: &[u8]) -> bool {
    public.len() == 270
        && public.starts_with(&[0x30, 0x82, 0x01, 0x0a, 0x02, 0x82, 0x01, 0x01, 0x00])
        && public[9] & 0x80 != 0
        && public.ends_with(&[0x02, 0x03, 0x01, 0x00, 0x01])
}

fn check_key_shape(check: &CheckKey) -> bool {
    matches!(check.device.as_str(), OWNER_DEVICE | HELLO_DEVICE)
        && check.public_key.len() <= 600
        && !check.public_key.is_empty()
        && check.public_key.bytes().all(|b| b.is_ascii_hexdigit())
        && check.binding.as_ref().is_none_or(|b| {
            b.device_id.len() <= 64
                && b.device_key.len() == 64
                && b.nonce.len() <= 64
                && b.signature.len() <= 600
        })
}

fn owner_signature_ok(public: &[u8], message: &[u8], signature: &[u8]) -> bool {
    if is_hello_rsa(public) {
        return signature.len() == 256 && rsa_pkcs1_sha256_verify(public, message, signature);
    }
    let encoding = if signature.len() == 64 {
        EcdsaEncoding::Fixed
    } else {
        EcdsaEncoding::Asn1
    };
    ecdsa_p256_verify(public, message, signature, encoding)
}

fn binding_signature_ok(check_device: &str, check_public: &str, b: &KeyBinding) -> bool {
    let (Some(public), Some(signature)) = (unhex_vec(check_public), unhex_vec(&b.signature)) else {
        return false;
    };
    let key_shape = match check_device {
        OWNER_DEVICE => is_p256(&public),
        HELLO_DEVICE => is_hello_rsa(&public),
        _ => false,
    };
    let ids_ok = b.device_id.len() <= 64
        && b.device_id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && b.device_key.len() == 64
        && b.device_key.bytes().all(|c| c.is_ascii_hexdigit());
    let nonce_ok =
        (32..=64).contains(&b.nonce.len()) && b.nonce.chars().all(|c| c.is_ascii_hexdigit());
    if !key_shape
        || !ids_ok
        || !nonce_ok
        || b.expires < b.issued
        || b.expires - b.issued > PROOF_MAX_LIFETIME
    {
        return false;
    }
    let action = hex_encode(&sha256(
        format!(
            "pulse-check-bind-v1\ndevice:{}\nkey:{}\ncheck:{check_device}:{check_public}\n",
            b.device_id, b.device_key
        )
        .as_bytes(),
    ));
    let message = format!(
        "pulse.approval.v1\nkind:bind\nrequest:bind\naction:{action}\nclient:\ndevice:{check_device}\nkey:{}\nnonce:{}\nissued:{}\nexpires:{}",
        hex_encode(&sha256(&public)[..16]),
        b.nonce,
        b.issued,
        b.expires
    );
    owner_signature_ok(&public, message.as_bytes(), &signature)
}

/// Whether `check` carries a binding that names this device id and key and verifies.
pub fn check_bound(check: &CheckKey, device_id: &str, device_key: &str) -> bool {
    let bound = check.binding.as_ref().is_some_and(|b| {
        b.device_id == device_id
            && b.device_key == device_key
            && binding_signature_ok(&check.device, &check.public_key, b)
    });
    if !bound {
        eprintln!("circle: owner-check key is not bound to {device_id}; ignored");
    }
    bound
}

fn grant_shape_ok(grant: &TokenGrant, now: u64) -> bool {
    lower_hex(&grant.pairing_id, 32)
        && lower_hex(&grant.secret_hash, 64)
        && !grant.admitter_device_id.is_empty()
        && grant.admitter_device_id.len() <= 64
        && grant
            .admitter_device_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !grant.can_admit
        && match grant.member_class.as_str() {
            MEMBER_CLASS_MEMBER => grant.lease_expires_at_ms == 0,
            MEMBER_CLASS_GUEST => {
                grant.lease_expires_at_ms > grant.issued_at_ms
                    && grant.lease_expires_at_ms - grant.issued_at_ms <= GUEST_LEASE_MAX_MS
            }
            _ => false,
        }
        && grant.expires_at_ms.checked_sub(grant.issued_at_ms) == Some(PAIRING_TTL_MS)
        && grant.issued_at_ms <= now.saturating_add(CLOCK_SKEW_MS)
}

/// The canonical bytes the admitting device's key signs for a redemption.
pub fn redemption_signing_input(redemption: &Redemption) -> Vec<u8> {
    Enc::new(REDEEM_DOMAIN)
        .str(&redemption.pairing_id)
        .str(&redemption.joiner_device_id)
        .str(&redemption.joiner_public_key)
        .u64(redemption.redeemed_at_ms)
        .str(&redemption.member_class)
        .u64(redemption.lease_expires_at_ms)
        .finish()
}

fn redemption_shape_ok(r: &Redemption, now: u64) -> bool {
    let Some(key) = unhex_fixed::<32>(&r.joiner_public_key) else {
        return false;
    };
    lower_hex(&r.pairing_id, 32)
        && lower_hex(&r.joiner_public_key, 64)
        && lower_hex(&r.signature, 128)
        && r.joiner_device_id == device_id_for_key(&key)
        && r.redeemed_at_ms <= now.saturating_add(CLOCK_SKEW_MS)
        && match r.member_class.as_str() {
            MEMBER_CLASS_MEMBER => r.lease_expires_at_ms == 0,
            MEMBER_CLASS_GUEST => {
                r.lease_expires_at_ms > r.redeemed_at_ms
                    && r.lease_expires_at_ms - r.redeemed_at_ms <= GUEST_LEASE_MAX_MS
            }
            _ => false,
        }
}

/// Whether a redemption is a well-formed use of this grant.
pub fn redemption_fits(grant: &TokenGrant, r: &Redemption, now: u64) -> bool {
    redemption_shape_ok(r, now)
        && r.member_class == grant.member_class
        && r.lease_expires_at_ms <= grant.lease_expires_at_ms
        && r.pairing_id == grant.pairing_id
        && r.joiner_device_id != grant.admitter_device_id
        && r.redeemed_at_ms <= grant.expires_at_ms
        && r.redeemed_at_ms >= grant.issued_at_ms
}

fn body_shape_ok(body: &EndorsementBody, now: u64) -> bool {
    let Some(key) = unhex_fixed::<32>(&body.public_key) else {
        return false;
    };
    body.device_id == device_id_for_key(&key)
        && match (&body.member_check, body.can_admit) {
            (Some(c), true) => check_key_shape(c),
            (None, false) => true,
            _ => false,
        }
        && body.issued_at_ms <= now.saturating_add(CLOCK_SKEW_MS)
}

fn endorse_action(bodies: &[EndorsementBody], grants: &[TokenGrant]) -> String {
    let lines: String = bodies
        .iter()
        .map(EndorsementBody::line)
        .chain(grants.iter().map(TokenGrant::line))
        .collect();
    hex_encode(&sha256(
        format!(
            "pulse-circle-endorse-v1\ncount:{}\n{lines}",
            bodies.len() + grants.len()
        )
        .as_bytes(),
    ))
}

/// Whether the batch's shape holds and its owner-check signature verifies.
pub fn batch_valid(batch: &EndorsementBatch, now: u64) -> bool {
    if (batch.bodies.is_empty() && batch.grants.is_empty())
        || batch.bodies.len() > MAX_MEMBERS
        || batch.grants.len() > 1
        || !check_key_shape(&batch.sig.check)
        || batch.grants.iter().any(|g| !grant_shape_ok(g, now))
    {
        return false;
    }
    let mut previous: Option<&str> = None;
    for body in &batch.bodies {
        if !body_shape_ok(body, now) || previous.is_some_and(|p| p >= body.device_id.as_str()) {
            return false;
        }
        previous = Some(&body.device_id);
    }
    let sig = &batch.sig;
    let action = endorse_action(&batch.bodies, &batch.grants);
    let Some(public) = unhex_vec(&sig.check.public_key) else {
        return false;
    };
    let Some(signature) = unhex_vec(&sig.signature) else {
        return false;
    };
    let shape_ok = match sig.check.device.as_str() {
        OWNER_DEVICE => is_p256(&public),
        HELLO_DEVICE => is_hello_rsa(&public),
        _ => false,
    };
    let nonce_ok =
        (32..=64).contains(&sig.nonce.len()) && sig.nonce.chars().all(|c| c.is_ascii_hexdigit());
    let field_ok = ![sig.challenge.as_str(), action.as_str(), sig.client.as_str()]
        .iter()
        .any(|f| f.contains('\n'));
    if !shape_ok
        || !nonce_ok
        || !field_ok
        || sig.expires < sig.issued
        || sig.expires - sig.issued > PROOF_MAX_LIFETIME
        || hex_encode(&sha256(&public)[..16]) != sig.key_id
    {
        return false;
    }
    let message = format!(
        "pulse.approval.v1\nkind:device\nrequest:{}\naction:{}\nclient:{}\ndevice:{}\nkey:{}\nnonce:{}\nissued:{}\nexpires:{}",
        sig.challenge,
        action,
        sig.client,
        sig.check.device,
        sig.key_id,
        sig.nonce,
        sig.issued,
        sig.expires
    );
    owner_signature_ok(&public, message.as_bytes(), &signature)
}

/// The owner-check key a host proved in the pairing transcript, when its batch names this device.
pub fn host_admit_check(
    batch: &EndorsementBatch,
    me: Party<'_>,
    host: Party<'_>,
    transcript_hash_hex: &str,
    now: u64,
) -> Option<CheckKey> {
    (batch.sig.challenge == transcript_hash_hex
        && batch.endorses(me.id, me.key_hex)
        && batch_valid(batch, now)
        && check_bound(&batch.sig.check, host.id, host.key_hex))
    .then(|| batch.sig.check.clone())
}

/// The owner-check key behind a join-token redemption, when the grant and the redemption fit this
/// pairing and the host's device key signed the redemption.
pub fn host_grant_check(
    batch: &EndorsementBatch,
    redemption: &Redemption,
    me: Party<'_>,
    host: Party<'_>,
    pairing_id: &str,
    secret_hash: &str,
    now: u64,
) -> Option<CheckKey> {
    let [grant] = batch.grants.as_slice() else {
        return None;
    };
    let host_key = unhex_fixed::<32>(host.key_hex)?;
    let signature = unhex_fixed::<64>(&redemption.signature)?;
    (grant.admitter_device_id == host.id
        && grant.pairing_id == pairing_id
        && grant.secret_hash == secret_hash
        && redemption.joiner_device_id == me.id
        && redemption.joiner_public_key == me.key_hex
        && batch_valid(batch, now)
        && redemption_fits(grant, redemption, now)
        && check_bound(&batch.sig.check, host.id, host.key_hex)
        && ed25519_verify(&host_key, &redemption_signing_input(redemption), &signature))
    .then(|| batch.sig.check.clone())
}

fn clean_name(name: &str) -> bool {
    name.chars().count() <= MAX_NAME_CHARS
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
}

fn is_computer_tag(platform: &str) -> bool {
    matches!(platform, "mac" | "windows")
}

fn pinned_issuer(issuer: &KnownDevice) -> Result<&CheckKey, ListFault> {
    issuer
        .admit_check
        .as_ref()
        .filter(|_| issuer.introduced_by.is_none() && is_computer_tag(&issuer.platform))
        .ok_or(ListFault::NotAuthorized(
            "only a computer whose owner added this phone with Touch ID or Windows Hello may share the circle",
        ))
}

fn member_fits(member: &crate::list::CircleMember) -> bool {
    let Some(key) = unhex_fixed::<32>(&member.public_key) else {
        return false;
    };
    let device = &member.device;
    let relay_ok = member.relay.as_deref().is_none_or(|r| {
        r.get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
            && r.len() <= MAX_RELAY_CHARS
            && !r.chars().any(char::is_control)
    });
    device.device_id == device_id_for_key(&key)
        && device.schema_version == DEVICE_REF_SCHEMA_VERSION
        && device.display_name.as_deref().is_none_or(clean_name)
        && relay_ok
}

/// Verify a member list from the computer that owns this phone's circle, and work out which
/// devices it adds and which ids it removes.
pub fn verify_list(
    list: &MemberList,
    issuer: &KnownDevice,
    issuer_key: &[u8; 32],
    local: Local<'_>,
) -> Result<Verified, ListFault> {
    let Local {
        me,
        known,
        revoked,
        schema_version,
        now_ms: now,
    } = local;
    if list.schema_version != schema_version {
        return Err(ListFault::Malformed("circle list version"));
    }
    if list.recipient_device_id != me || list.issuer_device_id != issuer.device_id {
        return Err(ListFault::NotAuthorized(
            "the member list is not for this phone from that computer",
        ));
    }
    pinned_issuer(issuer)?;
    let signature = unhex_fixed::<64>(&list.signature).ok_or(ListFault::Malformed("hex length"))?;
    if !ed25519_verify(issuer_key, &list.signing_input(), &signature) {
        return Err(ListFault::SignatureInvalid);
    }
    unhex_fixed::<16>(&list.introduction_id).ok_or(ListFault::Malformed("hex length"))?;
    if list.expires_at_ms <= now {
        return Err(ListFault::Expired);
    }
    if list.issued_at_ms > now.saturating_add(CLOCK_SKEW_MS)
        || list.expires_at_ms < list.issued_at_ms
        || list.expires_at_ms - list.issued_at_ms > LIST_TTL_MS
        || list.members.len() > MAX_MEMBERS
        || list.endorsements.len() > MAX_BATCHES
        || list.grant_pairs.len() > MAX_PAIRS
    {
        return Err(ListFault::Malformed("circle list window"));
    }
    if !list.members.iter().all(member_fits) {
        return Err(ListFault::Malformed("circle member"));
    }
    let mut keys: Vec<CheckKey> = Vec::new();
    let mut admitters: HashMap<CheckKey, (String, String)> = HashMap::new();
    for h in known.iter().chain(std::iter::once(issuer)) {
        let Some(key) = &h.admit_check else {
            continue;
        };
        if !keys.contains(key) && check_bound(key, &h.device_id, &h.endpoint_id) {
            keys.push(key.clone());
            admitters.insert(key.clone(), (h.device_id.clone(), h.endpoint_id.clone()));
        }
    }
    let all: Vec<&EndorsementBatch> = list
        .endorsements
        .iter()
        .chain(list.grant_pairs.iter().map(|p| &p.batch))
        .collect();
    let valid: Vec<bool> = all.iter().map(|b| batch_valid(b, now)).collect();
    let mut used = vec![false; all.len()];
    let mut bodies: HashMap<&str, (&EndorsementBody, &EndorsementBatch)> = HashMap::new();
    loop {
        let mut progress = false;
        for (i, batch) in all.iter().copied().enumerate() {
            if used[i] || !valid[i] || !keys.contains(&batch.sig.check) {
                continue;
            }
            used[i] = true;
            progress = true;
            for body in &batch.bodies {
                if revoked.contains(&body.device_id) {
                    continue;
                }
                if body.can_admit {
                    if let Some(key) = &body.member_check {
                        if !keys.contains(key)
                            && check_bound(key, &body.device_id, &body.public_key)
                        {
                            keys.push(key.clone());
                            admitters.insert(
                                key.clone(),
                                (body.device_id.clone(), body.public_key.clone()),
                            );
                        }
                    }
                }
                let better = bodies
                    .get(body.device_id.as_str())
                    .is_none_or(|(have, _)| !have.can_admit && body.can_admit);
                if better {
                    bodies.insert(body.device_id.as_str(), (body, batch));
                }
            }
        }
        if !progress {
            break;
        }
    }
    let pair_ok: Vec<bool> = list
        .grant_pairs
        .iter()
        .enumerate()
        .map(|(n, pair)| {
            pair_verified(
                pair,
                list.endorsements.len() + n,
                &valid,
                &keys,
                &admitters,
                revoked,
                now,
            )
        })
        .collect();
    let mut joiners: HashMap<&str, HashSet<&str>> = HashMap::new();
    for host in known {
        if let Some(pairing_id) = &host.grant_pairing_id {
            joiners
                .entry(pairing_id.as_str())
                .or_default()
                .insert(host.device_id.as_str());
        }
    }
    for (pair, ok) in list.grant_pairs.iter().zip(&pair_ok) {
        if *ok {
            joiners
                .entry(pair.redemption.pairing_id.as_str())
                .or_default()
                .insert(pair.redemption.joiner_device_id.as_str());
        }
    }
    let conflicts: Vec<&str> = joiners
        .iter()
        .filter(|(_, who)| who.len() > 1)
        .map(|(id, _)| *id)
        .collect();
    let mut remove: Vec<String> = Vec::new();
    for pairing_id in &conflicts {
        for id in joiners[pairing_id].iter() {
            if known
                .iter()
                .find(|h| h.device_id == *id)
                .is_none_or(|h| h.introduced_by.is_some())
            {
                remove.push((*id).to_string());
            }
        }
    }
    let mut add = Vec::new();
    for member in &list.members {
        let device = &member.device;
        let id = &device.device_id;
        if id == me
            || *id == issuer.device_id
            || known.iter().any(|h| h.device_id == *id)
            || revoked.contains(id)
            || member.cloud_lease_ms.is_some()
        {
            continue;
        }
        let platform = platform_tag(device.platform).to_string();
        let Some((body, batch)) = bodies.get(id.as_str()) else {
            let Some((pair, _)) = list.grant_pairs.iter().zip(&pair_ok).find(|(p, ok)| {
                **ok && !p.redemption.is_guest()
                    && p.redemption.joiner_device_id == *id
                    && p.redemption.joiner_public_key == member.public_key
                    && !conflicts.contains(&p.redemption.pairing_id.as_str())
            }) else {
                continue;
            };
            add.push(KnownDevice {
                endpoint_id: member.public_key.clone(),
                device_id: id.clone(),
                name: device.display_name.clone(),
                platform,
                relay: member.relay.clone(),
                paired_at_ms: now,
                pairing_id: circle_pairing_id(me, id),
                introduced_by: Some(issuer.device_id.clone()),
                admit_check: None,
                endorsed_by: Some(pair.batch.sig.check.clone()),
                grant_pairing_id: Some(pair.redemption.pairing_id.clone()),
            });
            continue;
        };
        if body.public_key != member.public_key {
            continue;
        }
        let admit = body.can_admit
            && matches!(
                device.platform,
                DevicePlatform::Mac | DevicePlatform::Windows
            )
            && body.member_check.as_ref().is_some_and(|k| {
                admitters.get(k).is_some_and(|(d, _)| d == id)
                    && check_bound(k, id, &member.public_key)
            });
        add.push(KnownDevice {
            endpoint_id: member.public_key.clone(),
            device_id: id.clone(),
            name: device.display_name.clone(),
            platform,
            relay: member.relay.clone(),
            paired_at_ms: now,
            pairing_id: circle_pairing_id(me, id),
            introduced_by: Some(issuer.device_id.clone()),
            admit_check: body.member_check.clone().filter(|_| admit),
            endorsed_by: Some(batch.sig.check.clone()),
            grant_pairing_id: None,
        });
    }
    remove.sort();
    remove.dedup();
    add.retain(|h| !remove.contains(&h.device_id));
    Ok(Verified { add, remove })
}

fn pair_verified(
    pair: &GrantPair,
    batch_at: usize,
    valid: &[bool],
    keys: &[CheckKey],
    admitters: &HashMap<CheckKey, (String, String)>,
    revoked: &[String],
    now: u64,
) -> bool {
    let Some(grant) = pair.grant() else {
        return false;
    };
    let check = &pair.batch.sig.check;
    let Some((admitter_id, admitter_key)) = admitters.get(check) else {
        return false;
    };
    let (Some(key), Some(signature)) = (
        unhex_fixed::<32>(admitter_key),
        unhex_fixed::<64>(&pair.redemption.signature),
    ) else {
        return false;
    };
    now <= grant
        .expires_at_ms
        .saturating_add(REDEMPTION_DELIVERY_ALLOWANCE_MS)
        && !(pair.redemption.is_guest() && now >= pair.redemption.lease_expires_at_ms)
        && valid[batch_at]
        && keys.contains(check)
        && *admitter_id == grant.admitter_device_id
        && !revoked.contains(admitter_id)
        && redemption_fits(grant, &pair.redemption, now)
        && ed25519_verify(
            &key,
            &redemption_signing_input(&pair.redemption),
            &signature,
        )
}

/// The ids of the devices a batch of signed removals removes from this phone's circle.
pub fn verify_revokes(
    revokes: &[CircleRevoke],
    issuer: &KnownDevice,
    issuer_key: &[u8; 32],
    local: Local<'_>,
) -> Vec<String> {
    let Local {
        me,
        known,
        schema_version,
        now_ms: now,
        ..
    } = local;
    if pinned_issuer(issuer).is_err() {
        return Vec::new();
    }
    let issuer_check = issuer
        .admit_check
        .as_ref()
        .filter(|k| check_bound(k, &issuer.device_id, &issuer.endpoint_id));
    let mut out: Vec<String> = Vec::new();
    for message in revokes.iter().take(MAX_MEMBERS) {
        let window_ok = message.expires_at_ms > now
            && message.issued_at_ms <= now.saturating_add(CLOCK_SKEW_MS)
            && message.expires_at_ms >= message.issued_at_ms
            && message.expires_at_ms <= now.saturating_add(REVOKE_TTL_MS + CLOCK_SKEW_MS);
        if message.schema_version != schema_version
            || message.recipient_device_id != me
            || message.issuer_device_id != issuer.device_id
            || !window_ok
        {
            continue;
        }
        let Some(signature) = unhex_fixed::<64>(&message.signature) else {
            continue;
        };
        if !ed25519_verify(issuer_key, &message.signing_input(), &signature) {
            continue;
        }
        let Some(target) = known
            .iter()
            .find(|h| h.device_id == message.target_device_id)
        else {
            continue;
        };
        let self_removal = message.issuer_device_id == message.target_device_id;
        let covered = target.introduced_by.as_deref() == Some(message.issuer_device_id.as_str())
            || issuer_check.is_some() && target.endorsed_by.as_ref() == issuer_check;
        if (target.introduced_by.is_none() && !self_removal)
            || (!self_removal && !covered)
            || message.issued_at_ms.saturating_add(CLOCK_SKEW_MS) < target.paired_at_ms
        {
            continue;
        }
        if !out.contains(&target.device_id) {
            out.push(target.device_id.clone());
        }
    }
    out
}
