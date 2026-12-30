//! What travels between a client and the mailbox, as JSON text over one WebSocket.
//!
//! ```text
//! mailbox  Challenge {v, nonce, mailbox}       the mailbox's own id, which every message carries
//! client   Hello     {v, who, signature}       signature over (mailbox host, nonce, address)
//! mailbox  Welcome   | Refused
//! client   Send      {envelope}                mailbox answers Receipt {held} or Refused
//! mailbox  Deliver   {envelope, accepted_at}   client stores it, then Confirm {from, id, signature}; Later {from, id}
//!                                              when it cannot take it now; Reject {reason} when it never can
//! mailbox  Receipt   {id, state, proof}        to the sender; `delivered` carries the receiver's own signature
//! client   Removals  {list}                    mailbox answers Removed or RemovalRefused
//! ```
//!
//! A later version may add message kinds, states and reasons. What a side does not know it skips.

use rightkit_circle_key::{encode, verify_signature, Chain, Sign, Signed};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The version of this protocol, in the challenge, the sign-in and every envelope.
pub const VERSION: u32 = 1;
/// The longest text of one message.
pub const MAX_PLAINTEXT_BYTES: usize = 32 * 1024;
/// The longest a text is once padded: its length, then it.
pub const MAX_PADDED_BYTES: usize = MAX_PLAINTEXT_BYTES + 4;
/// The longest a mailbox keeps a message.
pub const MAX_RETENTION_SECS: u64 = 7 * 24 * 60 * 60;
/// The longest frame either side reads. A full message with a cloud credential is about 75 KiB.
pub const MAX_FRAME_BYTES: usize = 128 * 1024;
/// The longest credential a message or a sign-in may carry, as JSON.
pub const MAX_CHAIN_BYTES: usize = 4 * 1024;
/// Room kept in a frame beyond an envelope as it is delivered: what is taken must always be deliverable.
pub const FRAME_SPARE_BYTES: usize = 8 * 1024;

/// X-Wing encapsulated key and AEAD tag.
const ENCAPSULATED_BYTES: usize = 1120;
const TAG_BYTES: usize = 16;

/// Ids and addresses: 32 lower-case hex characters.
pub fn is_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The names of one message: the mailbox it is made for, its id and who it goes from and to.
#[derive(Clone, Copy, Debug)]
pub struct Route<'a> {
    pub mailbox: &'a str,
    pub id: &'a str,
    pub from: &'a str,
    pub to: &'a str,
}

/// One sealed message. A retry sends the same envelope: sealing again would make other bytes under the same id.
/// A later version may add fields: a reader takes what it knows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Envelope {
    /// [`VERSION`].
    pub v: u32,
    /// The id of the mailbox it was made for, which the mailbox holds and tells at sign-in. It is inside the seal and
    /// the signature, so what was made for one mailbox is nothing to another, whatever address either is reached by.
    pub mailbox: String,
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
    /// An envelope of this version, sent at `sent_at`, not yet signed and without a credential.
    pub fn new(route: &Route<'_>, sent_at: u64, encapsulated: &[u8], sealed: &[u8]) -> Envelope {
        Envelope {
            v: VERSION,
            mailbox: route.mailbox.into(),
            id: route.id.into(),
            from: route.from.into(),
            to: route.to.into(),
            sent_at,
            encapsulated: hex::encode(encapsulated),
            sealed: hex::encode(sealed),
            signature: String::new(),
            chain: None,
        }
    }

    /// The envelope with its sender's signature. Whatever `signature` held is replaced.
    pub fn signed(mut self, key: &impl Sign) -> Envelope {
        self.signature = hex::encode(key.sign(&self.signing_bytes()));
        self
    }

    fn signing_bytes(&self) -> Vec<u8> {
        encode(
            "rightkit-chat-mailbox/envelope/1",
            &[
                &self.v.to_be_bytes(),
                self.mailbox.as_bytes(),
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
    pub fn is_well_formed(&self, sender: &[u8; 32]) -> bool {
        // One encoding of each field, so nothing can be padded or written two ways.
        let hex_only = |text: &str| text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let chain_fits = self.chain.as_ref().is_none_or(|chain| {
            serde_json::to_vec(chain).is_ok_and(|bytes| bytes.len() <= MAX_CHAIN_BYTES)
        });
        chain_fits
            && is_id(&self.mailbox)
            && hex_only(&self.encapsulated)
            && hex_only(&self.sealed)
            && hex_only(&self.signature)
            && is_id(&self.id)
            && is_id(&self.from)
            && is_id(&self.to)
            && self.encapsulated.len() == 2 * ENCAPSULATED_BYTES
            && self.sealed.len() >= 2 * TAG_BYTES
            && self.sealed.len() <= 2 * (MAX_PADDED_BYTES + TAG_BYTES)
            && hex::decode(&self.signature)
                .is_ok_and(|sig| verify_signature(sender, &self.signing_bytes(), &sig))
    }

    /// What says that two envelopes under one id are the same message.
    pub fn digest(&self) -> String {
        hex::encode(Sha256::digest(self.signing_bytes()))
    }
}

/// Who a client says it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Who {
    /// A computer of the circle, by its address.
    Device(String),
    /// A cloud session, by its credential.
    Cloud(Chain),
}

/// What a receiver signs when it has stored a message: the word `delivered` is its own and not the mailbox's.
pub fn delivered_bytes(mailbox: &str, from: &str, to: &str, id: &str, digest: &str) -> Vec<u8> {
    encode(
        "rightkit-chat-mailbox/delivered/1",
        &[
            mailbox.as_bytes(),
            from.as_bytes(),
            to.as_bytes(),
            id.as_bytes(),
            digest.as_bytes(),
        ],
    )
}

/// The receiver's confirmation as the mailbox passes it on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Proof {
    pub to: String,
    /// [`Envelope::digest`] of the message the receiver stored.
    pub digest: String,
    /// The receiver's Ed25519 signature over [`delivered_bytes`], hex.
    pub signature: String,
}

impl Proof {
    pub fn new(to: impl Into<String>, digest: impl Into<String>, signature: String) -> Proof {
        Proof {
            to: to.into(),
            digest: digest.into(),
            signature,
        }
    }
}

/// What the sign-in signature covers. `host` is the mailbox's, as in the request URL, and `mailbox` its own id.
pub fn hello_bytes(v: u32, mailbox: &str, host: &str, nonce: &str, address: &str) -> Vec<u8> {
    encode(
        "rightkit-chat-mailbox/hello/1",
        &[
            &v.to_be_bytes(),
            mailbox.as_bytes(),
            host.as_bytes(),
            nonce.as_bytes(),
            address.as_bytes(),
        ],
    )
}

/// Unstable: the wire between the two crates of one release. Its variants and their fields may change in a patch
/// release; an app uses [`crate::client`], not these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FromClient {
    Hello {
        v: u32,
        who: Who,
        signature: String,
        /// A removal list waits: a computer over its day is let in for that alone.
        #[serde(default)]
        urgent: bool,
    },
    /// What was put off for this receiver may be taken now.
    Again,
    /// Send the signed device list: a session checks it itself.
    List,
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
    /// The receiver will never be able to take it: `reason` is `bad_signature`, `does_not_open` or `removed`. With
    /// `unknown_sender` the message is put off like `later`, never dropped. A receiver that only failed to store it says nothing, and it comes again.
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
#[non_exhaustive]
pub enum State {
    /// The mailbox keeps it and the receiver has not confirmed it.
    Held,
    /// The receiver confirmed that it has stored it.
    Delivered,
    /// It was not confirmed within the time the mailbox keeps a message, and was dropped.
    Expired,
    /// Dropped without being delivered; the receipt names why.
    Refused,
    /// The mailbox does not know the id. Also a state of a later version.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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
    /// The message was made for another mailbox: seal it again.
    OtherMailbox,
    /// A protocol version the other side does not speak.
    UnsupportedVersion,
    /// A reason of a later version.
    #[serde(other)]
    Other,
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
            Reason::OtherMailbox => "made for another mailbox",
            Reason::UnsupportedVersion => "a version the other side does not speak",
            Reason::Other => "a reason this version does not know",
        })
    }
}

/// Unstable: the wire between the two crates of one release. Its variants and their fields may change in a patch
/// release; an app uses [`crate::client`], not these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FromMailbox {
    Challenge {
        v: u32,
        nonce: String,
        mailbox: String,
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
    /// The removal list with this signature will not be taken.
    RemovalRefused {
        signature: String,
        reason: Reason,
    },
    /// A piece of the signed device list, its entries as the sync server holds them; `more` while pieces follow.
    List {
        entries: Vec<serde_json::Value>,
        more: bool,
    },
    /// A message kind of a later version.
    #[serde(other)]
    Other,
}
