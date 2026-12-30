//! Who may connect. The circle list replaces [`FixedList`] by implementing [`Circle`].

use rightkit_chat_mailbox::protocol::{hello_bytes, is_id, Reason, Who, VERSION};
use rightkit_circle_key::{verify_signature, Checker, Refused};
use rightkit_circle_list::Device;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// A connected party.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub address: String,
    /// Hex Ed25519 key, which signs this party's messages.
    pub sign_key: String,
    /// A cloud session. It may only chat, and its words are never the owner's.
    pub cloud: bool,
    /// Seconds. A computer of the circle does not end.
    pub expires_at: Option<u64>,
    /// The cloud grant a session came from, which a removal can name.
    pub grant: Option<String>,
    /// The hex key of the computer that signed that grant.
    pub granted_by: Option<String>,
    /// A session's whole credential, which its messages must carry.
    pub chain_digest: Option<String>,
}

/// What a party signs to sign in, besides its address.
pub struct Challenge<'a> {
    pub mailbox: &'a str,
    pub host: &'a str,
    pub nonce: &'a str,
}

pub trait Circle {
    /// The Ed25519 keys of the computers that may remove keys and sign cloud grants.
    fn owners(&self) -> Vec<[u8; 32]>;

    /// The keys whose removal lists count: those of every computer that was ever in the circle.
    fn former(&self) -> Vec<[u8; 32]> {
        self.owners()
    }

    /// The key the computer at `address` signs with; `None` when it is not a computer of the circle.
    fn computer_key(&self, address: &str) -> Option<[u8; 32]>;

    fn is_computer(&self, address: &str) -> bool {
        self.computer_key(address).is_some()
    }

    /// Admits `who`, who proves its key by signing the mailbox's `host` and `nonce`.
    fn admit(
        &self,
        who: &Who,
        at: &Challenge<'_>,
        signature: &str,
        checker: &Checker,
        now: u64,
    ) -> Result<Member, Reason> {
        match who {
            Who::Device(address) => {
                let public = self.computer_key(address).ok_or(Reason::NotAdmitted)?;
                if checker.is_removed(address) {
                    return Err(Reason::Removed);
                }
                if !proves(&public, at, address, signature) {
                    return Err(Reason::NotAdmitted);
                }
                Ok(Member {
                    address: address.clone(),
                    sign_key: hex::encode(public),
                    cloud: false,
                    expires_at: None,
                    grant: None,
                    granted_by: None,
                    chain_digest: None,
                })
            }
            Who::Cloud(chain) => {
                let session = checker.check(chain, now).map_err(|no| match no {
                    Refused::Removed => Reason::Removed,
                    Refused::Expired => Reason::Ended,
                    _ => Reason::NotAdmitted,
                })?;
                if !proves(&session.keys.sign, at, &session.id, signature) {
                    return Err(Reason::NotAdmitted);
                }
                Ok(Member {
                    address: session.id,
                    sign_key: hex::encode(session.keys.sign),
                    cloud: true,
                    expires_at: Some(session.expires_at),
                    grant: Some(session.parent),
                    // The checker has verified that this key signed the grant.
                    granted_by: Some(chain.grant.signer.clone()),
                    chain_digest: Some(chain_digest(chain)),
                })
            }
            // A way to sign in of a later version.
            _ => Err(Reason::NotAdmitted),
        }
    }
}

#[derive(Deserialize)]
struct Computer {
    id: String,
    sign_key: String,
    #[serde(default)]
    owner: bool,
}

/// The computers named in the `CIRCLE` setting: for tests and a deployment without a circle list.
pub struct FixedList(Vec<Computer>);

impl FixedList {
    /// `None` when there is not one usable computer, so the mailbox refuses everybody.
    pub fn parse(text: &str) -> Option<FixedList> {
        let list: Vec<Computer> = serde_json::from_str(text).ok()?;
        let good = |c: &Computer| is_id(&c.id) && key(&c.sign_key).is_some();
        (!list.is_empty() && list.iter().all(good)).then_some(FixedList(list))
    }
}

/// The active devices of the owner's signed list, as last read. Every one is a computer and an owner; a device's
/// id in the list is its address here.
#[derive(Default, PartialEq, Eq)]
pub struct Listed(Vec<(String, [u8; 32])>, Vec<[u8; 32]>);

impl Listed {
    /// `ever` are the signing keys of every device that was on the list.
    pub fn new(devices: &[Device], ever: Vec<[u8; 32]>) -> Listed {
        Listed(
            devices
                .iter()
                .map(|d| (d.id.to_string(), d.sign_key))
                .collect(),
            ever,
        )
    }
}

impl Circle for Listed {
    fn former(&self) -> Vec<[u8; 32]> {
        self.1.clone()
    }

    fn owners(&self) -> Vec<[u8; 32]> {
        self.0.iter().map(|(_, key)| *key).collect()
    }

    fn computer_key(&self, address: &str) -> Option<[u8; 32]> {
        self.0.iter().find(|(id, _)| id == address).map(|(_, k)| *k)
    }
}

fn key(text: &str) -> Option<[u8; 32]> {
    hex::decode(text).ok()?.try_into().ok()
}

fn proves(sign_key: &[u8; 32], at: &Challenge<'_>, address: &str, signature: &str) -> bool {
    let signed = hello_bytes(VERSION, at.mailbox, at.host, at.nonce, address);
    hex::decode(signature).is_ok_and(|signature| verify_signature(sign_key, &signed, &signature))
}

impl Circle for FixedList {
    fn owners(&self) -> Vec<[u8; 32]> {
        self.0
            .iter()
            .filter(|c| c.owner)
            .filter_map(|c| key(&c.sign_key))
            .collect()
    }

    fn computer_key(&self, address: &str) -> Option<[u8; 32]> {
        self.0
            .iter()
            .find(|c| c.id == address)
            .and_then(|c| key(&c.sign_key))
    }
}

pub(crate) fn chain_digest(chain: &rightkit_circle_key::Chain) -> String {
    let bytes = serde_json::to_vec(chain).unwrap_or_default();
    hex::encode(Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::chain_digest;
    use rightkit_circle_key::{Chain, CloudGrant, Keys, Sign};

    /// It is kept with each WebSocket, where Cloudflare allows about 2 KB in all.
    #[test]
    fn a_credential_is_kept_as_a_digest() {
        let owner = Keys::generate().unwrap();
        let grant = CloudGrant::issue(&owner, &owner.sign_public(), "g".into(), 1, 100);
        let chain = Chain::issue(&owner, &grant, owner.public(), 1, 100).unwrap();
        assert_eq!(chain_digest(&chain).len(), 64);
    }
}
