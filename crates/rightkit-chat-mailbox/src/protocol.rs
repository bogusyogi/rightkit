//! What travels between a client and the mailbox, as JSON text over one WebSocket.
//!
//! ```text
//! mailbox  Challenge {nonce}
//! client   Hello     {who, signature}          signature over (mailbox host, nonce, address)
//! mailbox  Welcome   | Refused
//! client   Send      {envelope}                mailbox answers Receipt {held} or Refused
//! mailbox  Deliver   {envelope, accepted_at}   client stores it, then Confirm {from, id, signature}; Later {from, id}
//!                                              when it cannot take it now; Reject {reason} when it never can
//! mailbox  Receipt   {id, state, proof}        to the sender; `delivered` carries the receiver's own signature
//! ```

use rightkit_circle_key::{encode, verify_signature, Chain, Sign, Signed};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The longest text of one message.
pub const MAX_PLAINTEXT_BYTES: usize = 32 * 1024;
/// The longest a mailbox keeps a message.
pub const MAX_RETENTION_SECS: u64 = 7 * 24 * 60 * 60;
/// The longest frame either side reads. A full message with a cloud credential is about 75 KiB.
pub const MAX_FRAME_BYTES: usize = 128 * 1024;
/// The longest credential a message or a sign-in may carry, as JSON.
pub const MAX_CHAIN_BYTES: usize = 4 * 1024;
/// Room kept in a frame beyond an envelope as it is delivered: what is taken must always be deliverable.
pub const FRAME_SPARE_BYTES: usize = 8 * 1024;

/// The mailbox a message is for: its host, as in the request URL, and the owner's account. Both are inside every
/// signature and seal, so what was made for one mailbox is nothing to another.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Deployment {
    pub host: String,
    pub account: String,
}

/// X-Wing encapsulated key and AEAD tag.
const ENCAPSULATED_BYTES: usize = 1120;
const TAG_BYTES: usize = 16;

/// Ids and addresses: 32 lower-case hex characters.
pub fn is_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// One sealed message. A retry sends the same envelope: sealing again would make other bytes under the same id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    /// Chosen by the sender and unique for it.
    pub id: String,
    pub from: String,
    pub to: String,
    /// Seconds, by the sender's clock.
    pub sent_at: u64,
    /// Hex.
    pub encapsulated: String,
    /// Hex.
    pub sealed: String,
    /// The sender's Ed25519 signature over every field above, hex.
    pub signature: String,
    /// The credential of a sender that is a cloud session, so that the receiver checks it itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain: Option<Chain>,
}

impl Envelope {
    /// The envelope with its sender's signature. Whatever `signature` held is replaced.
    pub fn signed(mut self, key: &impl Sign, deployment: &Deployment) -> Envelope {
        self.signature = hex::encode(key.sign(&self.signing_bytes(deployment)));
        self
    }

    fn signing_bytes(&self, deployment: &Deployment) -> Vec<u8> {
        encode(
            "rightkit-chat-mailbox/envelope/1",
            &[
                deployment.host.as_bytes(),
                deployment.account.as_bytes(),
                self.id.as_bytes(),
                self.from.as_bytes(),
                self.to.as_bytes(),
                &self.sent_at.to_be_bytes(),
                self.encapsulated.as_bytes(),
                self.sealed.as_bytes(),
            ],
        )
    }

    /// The ids are ids, the sizes are those of a sealed message and `sender` signed it.
    pub fn is_well_formed(&self, sender: &[u8; 32], deployment: &Deployment) -> bool {
        // One encoding of each field, so nothing can be padded or written two ways.
        let hex_only = |text: &str| text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let chain_fits = self.chain.as_ref().is_none_or(|chain| {
            serde_json::to_vec(chain).is_ok_and(|bytes| bytes.len() <= MAX_CHAIN_BYTES)
        });
        chain_fits
            && hex_only(&self.encapsulated)
            && hex_only(&self.sealed)
            && hex_only(&self.signature)
            && is_id(&self.id)
            && is_id(&self.from)
            && is_id(&self.to)
            && self.encapsulated.len() == 2 * ENCAPSULATED_BYTES
            && self.sealed.len() >= 2 * TAG_BYTES
            && self.sealed.len() <= 2 * (MAX_PLAINTEXT_BYTES + TAG_BYTES)
            && hex::decode(&self.signature)
                .is_ok_and(|sig| verify_signature(sender, &self.signing_bytes(deployment), &sig))
    }

    /// What says that two envelopes under one id are the same message.
    pub fn digest(&self, deployment: &Deployment) -> String {
        hex::encode(Sha256::digest(self.signing_bytes(deployment)))
    }
}

/// Who a client says it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    /// A computer of the circle, by its address.
    Device(String),
    /// A cloud session, by its credential.
    Cloud(Chain),
}

/// What a receiver signs when it has stored a message: the word `delivered` is its own and not the mailbox's.
pub fn delivered_bytes(
    deployment: &Deployment,
    from: &str,
    to: &str,
    id: &str,
    digest: &str,
) -> Vec<u8> {
    encode(
        "rightkit-chat-mailbox/delivered/1",
        &[
            deployment.host.as_bytes(),
            deployment.account.as_bytes(),
            from.as_bytes(),
            to.as_bytes(),
            id.as_bytes(),
            digest.as_bytes(),
        ],
    )
}

/// The receiver's confirmation as the mailbox passes it on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    pub to: String,
    /// [`Envelope::digest`] of the message the receiver stored.
    pub digest: String,
    /// The receiver's Ed25519 signature over [`delivered_bytes`], hex.
    pub signature: String,
}

/// What the sign-in signature covers. `host` is the mailbox's, as in the request URL.
pub fn hello_bytes(host: &str, nonce: &str, address: &str) -> Vec<u8> {
    encode(
        "rightkit-chat-mailbox/hello/1",
        &[host.as_bytes(), nonce.as_bytes(), address.as_bytes()],
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromClient {
    Hello {
        who: Who,
        signature: String,
    },
    Send {
        envelope: Box<Envelope>,
    },
    Confirm {
        from: String,
        id: String,
        /// The receiver's signature over [`delivered_bytes`], hex.
        signature: String,
    },
    /// The receiver cannot take it now: the mailbox keeps it, frees the room it took and offers it again after a
    /// pause that grows.
    Later {
        from: String,
        id: String,
    },
    /// The receiver will never be able to take it: `reason` is `bad_signature`, `unknown_sender`, `does_not_open`
    /// or `removed`. A receiver that only failed to store it says nothing, and it comes again.
    Reject {
        from: String,
        id: String,
        reason: Reason,
    },
    Status {
        id: String,
    },
    /// An owner's removal list. Its signature, not the connection, says who it is from.
    Removals {
        list: Signed,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The mailbox keeps it and the receiver has not confirmed it.
    Held,
    /// The receiver confirmed that it has stored it.
    Delivered,
    /// It was not confirmed within the time the mailbox keeps a message, and was dropped.
    Expired,
    /// Dropped without being delivered; the receipt names why.
    Refused,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Not in the circle, or the signature is wrong.
    NotAdmitted,
    Removed,
    Ended,
    Malformed,
    /// The rate limit.
    TooFast,
    /// The sender's share or the mailbox is full. Nothing already accepted is dropped.
    Full,
    /// Another message of this sender already has this id.
    IdTaken,
    /// Nothing held for this receiver has that sender and id.
    NotYours,
    /// The receiver found the sender's signature wrong.
    BadSignature,
    /// The sender is not in the receiver's circle.
    UnknownSender,
    /// The seal does not open with the receiver's key.
    DoesNotOpen,
    /// The address is neither a computer of the circle nor a session that signed in and has not ended.
    UnknownReceiver,
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Reason::NotAdmitted => "not admitted",
            Reason::Removed => "the key was removed",
            Reason::Ended => "the credential has ended",
            Reason::Malformed => "not a valid message",
            Reason::TooFast => "too many messages, try later",
            Reason::Full => "the mailbox is full",
            Reason::IdTaken => "another message has this id",
            Reason::NotYours => "no such message is held for this receiver",
            Reason::BadSignature => "the signature is wrong",
            Reason::UnknownSender => "the sender is not in the receiver's circle",
            Reason::DoesNotOpen => "it does not open with the receiver's key",
            Reason::UnknownReceiver => "no computer or session has this address",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromMailbox {
    Challenge {
        nonce: String,
    },
    Welcome {
        address: String,
    },
    Deliver {
        envelope: Box<Envelope>,
        /// When the mailbox took it, seconds by its clock. A message's age counts from here.
        accepted_at: u64,
    },
    Receipt {
        id: String,
        state: State,
        /// Why it is `refused`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<Reason>,
        /// With `delivered`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proof: Option<Proof>,
    },
    /// One of the signed removal lists, sent to computers when they sign in and when the lists change.
    Removals {
        list: Signed,
    },
    Refused {
        reason: Reason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after_secs: Option<u64>,
    },
    /// The removal list with this signature was taken.
    Removed {
        signature: String,
    },
}
