//! Enrollment pairing: the short-code comparison that lets an active device vouch for a new one.
//!
//! This is the `rk-pair/1` commit-reveal short authentication string of `rightkit-identity` (the same one
//! `rightkit-sync-keys` runs for its key transfer), with the roster's keys bound in:
//!
//! ```text
//!   new device N                                         approver A (active)
//!   nonce_n; commit = H(N keys, nonce_n)
//!   1. Request { account, N sign+enc keys, commit }  ------------->
//!                          <-------------  2. Offer { A id, root device id, nonce_a }
//!   3. Reveal { nonce_n }  ------------------------------------------->  A checks the commitment
//!   code = SAS(N keys, nonce_n, nonce_a, binding = account || A id || root id)      (both sides)
//!   4. The person compares the two six-digit codes. Each side takes the typed code (3 tries).
//!   5. A drafts the Enroll entry (it carries nonce_n and nonce_a); N checks the draft against its own request and
//!      offer and countersigns it (proof that it holds the key being enrolled); A signs and appends it.
//! ```
//!
//! A relay that substitutes keys toward either side must fix its keys before it learns the other side's nonce, so
//! it cannot steer the code; the codes then agree by chance, one in a million per session. The root device id is in
//! the code binding, so the new device's trust anchor is authenticated by the person comparing the codes and not
//! taken from the server. The server never decides who is enrolled: it only carries these messages.
//!
//! The code is 20 bits. It is safe only because a person checks it online under a small attempt budget
//! ([`MAX_WRONG_CODES`]); the relay must expire pairing sessions and rate-limit `Request`.

use rightkit_identity::pairing::{pairing_code, pairing_commit, CODE_DIGITS, NONCE_BYTES};
use serde::{Deserialize, Serialize};

use crate::codec::{ct_eq, hex_32, random_array, valid_name, Enc};
use crate::error::{Error, Result};
use crate::identity::{DeviceId, DeviceKeys};
use crate::roster::{Action, PairingProof, RosterEntry};

/// Wrong codes one side accepts before the session is burned.
pub const MAX_WRONG_CODES: u32 = 3;

const HOST_DOMAIN: &str = "rightkit-vault-sync/pairing/1 host";

/// New device to approver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRequest {
    pub account: String,
    #[serde(with = "hex_32")]
    pub sign_key: [u8; 32],
    #[serde(with = "hex_32")]
    pub enc_key: [u8; 32],
    pub commit: String,
}

/// Approver to new device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingOffer {
    pub approver: DeviceId,
    /// The root device of the account's roster, which the new device will pin.
    pub root: DeviceId,
    pub nonce_approver: [u8; NONCE_BYTES],
}

/// New device to approver.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingReveal {
    pub nonce_new: [u8; NONCE_BYTES],
}

fn key_bytes(sign_key: &[u8; 32], enc_key: &[u8; 32]) -> Vec<u8> {
    let mut v = Vec::with_capacity(64);
    v.extend_from_slice(sign_key);
    v.extend_from_slice(enc_key);
    v
}

fn host_binding(account: &str, approver: &DeviceId, root: &DeviceId) -> Vec<u8> {
    let mut e = Enc::new(HOST_DOMAIN);
    e.str(account);
    e.str(approver.as_str());
    e.str(root.as_str());
    e.finish()
}

fn code_for(request: &PairingRequest, nonce_new: &[u8; NONCE_BYTES], offer: &PairingOffer) -> String {
    pairing_code(
        &key_bytes(&request.sign_key, &request.enc_key),
        nonce_new,
        &offer.nonce_approver,
        None,
        &host_binding(&request.account, &offer.approver, &offer.root),
    )
}

/// Attempt budget and the confirmed flag of one side.
#[derive(Clone, Debug, Default)]
struct Budget {
    wrong: u32,
    confirmed: bool,
}

impl Budget {
    fn check(&mut self, want: &str, typed: &str) -> Result<()> {
        if self.wrong >= MAX_WRONG_CODES {
            return Err(Error::Pairing("too many wrong codes: start again"));
        }
        let digits: String = typed.chars().filter(char::is_ascii_digit).collect();
        if digits.len() == CODE_DIGITS && ct_eq(digits.as_bytes(), want.as_bytes()) {
            self.confirmed = true;
            Ok(())
        } else {
            self.wrong += 1;
            Err(Error::Pairing("the code does not match"))
        }
    }
}

/// The new device's side.
pub struct NewDeviceSession {
    id: DeviceId,
    request: PairingRequest,
    nonce_new: [u8; NONCE_BYTES],
    offer: Option<PairingOffer>,
    budget: Budget,
}

impl NewDeviceSession {
    pub fn start(keys: &DeviceKeys, account: &str) -> Result<(NewDeviceSession, PairingRequest)> {
        if !valid_name(account) {
            return Err(Error::Invalid {
                what: "account id",
                reason: "not a valid name",
            });
        }
        let nonce_new = random_array::<NONCE_BYTES>()?;
        let (sign_key, enc_key) = (keys.sign_public(), keys.enc_public());
        let request = PairingRequest {
            account: account.to_string(),
            sign_key,
            enc_key,
            commit: pairing_commit(&key_bytes(&sign_key, &enc_key), &nonce_new, None),
        };
        Ok((
            NewDeviceSession {
                id: keys.id().clone(),
                request: request.clone(),
                nonce_new,
                offer: None,
                budget: Budget::default(),
            },
            request,
        ))
    }

    /// Take the approver's offer. Returns the reveal to send back and the code to show.
    pub fn receive_offer(&mut self, offer: &PairingOffer) -> Result<(PairingReveal, String)> {
        if self.offer.is_some() {
            return Err(Error::Pairing("an offer was already received"));
        }
        if offer.approver == self.id {
            return Err(Error::Pairing("a device cannot approve itself"));
        }
        let code = code_for(&self.request, &self.nonce_new, offer);
        self.offer = Some(offer.clone());
        Ok((
            PairingReveal {
                nonce_new: self.nonce_new,
            },
            code,
        ))
    }

    /// The code this device shows, once the offer is in.
    pub fn code(&self) -> Option<String> {
        self.offer
            .as_ref()
            .map(|offer| code_for(&self.request, &self.nonce_new, offer))
    }

    /// The code the person read off the approver's screen.
    pub fn confirm_code(&mut self, typed: &str) -> Result<()> {
        let want = self.code().ok_or(Error::Pairing("no offer yet"))?;
        self.budget.check(&want, typed)
    }

    /// The root device the account's roster must start with. Available only after the codes matched, because the
    /// code is what authenticates it.
    pub fn root(&self) -> Result<&DeviceId> {
        match (&self.offer, self.budget.confirmed) {
            (Some(offer), true) => Ok(&offer.root),
            _ => Err(Error::Pairing("the codes have not been confirmed")),
        }
    }

    /// Check the approver's draft against this device's own request and offer, then sign it. Refuses before the
    /// code was confirmed, and anything that is not exactly this device enrolled by the approver it paired with.
    pub fn countersign(&mut self, keys: &DeviceKeys, draft: &RosterEntry) -> Result<Vec<u8>> {
        if !self.budget.confirmed {
            return Err(Error::Pairing("the codes have not been confirmed"));
        }
        let offer = self
            .offer
            .as_ref()
            .ok_or(Error::Pairing("no offer yet"))?;
        let proof = PairingProof {
            nonce_new: self.nonce_new,
            nonce_approver: offer.nonce_approver,
        };
        let matches = keys.id() == &self.id
            && draft.account == self.request.account
            && draft.action == Action::Enroll
            && draft.device == self.id
            && draft.sign_key == self.request.sign_key
            && draft.enc_key == self.request.enc_key
            && draft.signer == offer.approver
            && draft.pairing == Some(proof);
        if !matches {
            return Err(Error::Pairing("the draft is not this pairing"));
        }
        Ok(keys.sign(&draft.signing_bytes()))
    }
}

/// The approving device's side.
pub struct ApproverSession {
    request: PairingRequest,
    offer: PairingOffer,
    nonce_new: Option<[u8; NONCE_BYTES]>,
    budget: Budget,
}

impl ApproverSession {
    /// `approver` is this device, `root` the root device of the roster it holds.
    pub fn begin(
        approver: &DeviceId,
        root: &DeviceId,
        request: &PairingRequest,
    ) -> Result<(ApproverSession, PairingOffer)> {
        if !valid_name(&request.account) {
            return Err(Error::Pairing("the request names no valid account"));
        }
        if request.sign_key == request.enc_key {
            return Err(Error::Pairing("the request reuses one key twice"));
        }
        let offer = PairingOffer {
            approver: approver.clone(),
            root: root.clone(),
            nonce_approver: random_array::<NONCE_BYTES>()?,
        };
        Ok((
            ApproverSession {
                request: request.clone(),
                offer: offer.clone(),
                nonce_new: None,
                budget: Budget::default(),
            },
            offer,
        ))
    }

    /// Check the reveal against the commitment and return the code to show.
    pub fn receive_reveal(&mut self, reveal: &PairingReveal) -> Result<String> {
        if self.nonce_new.is_some() {
            return Err(Error::Pairing("a reveal was already received"));
        }
        let commit = pairing_commit(
            &key_bytes(&self.request.sign_key, &self.request.enc_key),
            &reveal.nonce_new,
            None,
        );
        if !ct_eq(commit.as_bytes(), self.request.commit.as_bytes()) {
            return Err(Error::Pairing("the reveal does not match the commitment"));
        }
        self.nonce_new = Some(reveal.nonce_new);
        Ok(code_for(&self.request, &reveal.nonce_new, &self.offer))
    }

    pub fn code(&self) -> Option<String> {
        self.nonce_new
            .as_ref()
            .map(|nonce| code_for(&self.request, nonce, &self.offer))
    }

    /// The code the person read off the new device's screen.
    pub fn confirm_code(&mut self, typed: &str) -> Result<()> {
        let want = self.code().ok_or(Error::Pairing("no reveal yet"))?;
        self.budget.check(&want, typed)
    }

    pub fn request(&self) -> &PairingRequest {
        &self.request
    }

    /// The nonces to put in the enrollment entry. Available only after the codes matched.
    pub fn proof(&self) -> Result<PairingProof> {
        match (self.nonce_new, self.budget.confirmed) {
            (Some(nonce_new), true) => Ok(PairingProof {
                nonce_new,
                nonce_approver: self.offer.nonce_approver,
            }),
            _ => Err(Error::Pairing("the codes have not been confirmed")),
        }
    }
}
