//! Who may connect. The circle list replaces [`FixedList`] by implementing [`Circle`].

use rightkit_chat_mailbox::protocol::{hello_bytes, is_id, Reason, Who};
use rightkit_circle_key::{verify_signature, Checker, Refused};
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
    /// A session's whole credential, which its messages must carry.
    pub chain_digest: Option<String>,
}

pub trait Circle {
    /// The Ed25519 keys of the computers that may remove keys and sign cloud grants.
    fn owners(&self) -> Vec<[u8; 32]>;

    /// Whether `address` is a computer of the circle.
    fn is_computer(&self, address: &str) -> bool;

    /// Admits `who`, who proves its key by signing the mailbox's `host` and `nonce`.
    fn admit(
        &self,
        who: &Who,
        host: &str,
        nonce: &str,
        signature: &str,
        checker: &Checker,
        now: u64,
    ) -> Result<Member, Reason>;
}

#[derive(Deserialize)]
struct Computer {
    id: String,
    sign_key: String,
    #[serde(default)]
    owner: bool,
}

/// The computers named in the `CIRCLE` setting, and the cloud sessions their owners' keys admit.
pub struct FixedList(Vec<Computer>);

impl FixedList {
    /// `None` when there is not one usable computer, so the mailbox refuses everybody.
    pub fn parse(text: &str) -> Option<FixedList> {
        let list: Vec<Computer> = serde_json::from_str(text).ok()?;
        let good = |c: &Computer| is_id(&c.id) && key(&c.sign_key).is_some();
        (!list.is_empty() && list.iter().all(good)).then_some(FixedList(list))
    }
}

fn key(text: &str) -> Option<[u8; 32]> {
    hex::decode(text).ok()?.try_into().ok()
}

fn proves(sign_key: &[u8; 32], host: &str, nonce: &str, address: &str, signature: &str) -> bool {
    hex::decode(signature).is_ok_and(|signature| {
        verify_signature(sign_key, &hello_bytes(host, nonce, address), &signature)
    })
}

impl Circle for FixedList {
    fn is_computer(&self, address: &str) -> bool {
        self.0.iter().any(|c| c.id == address)
    }

    fn owners(&self) -> Vec<[u8; 32]> {
        self.0
            .iter()
            .filter(|c| c.owner)
            .filter_map(|c| key(&c.sign_key))
            .collect()
    }

    fn admit(
        &self,
        who: &Who,
        host: &str,
        nonce: &str,
        signature: &str,
        checker: &Checker,
        now: u64,
    ) -> Result<Member, Reason> {
        match who {
            Who::Device(address) => {
                let computer = self.0.iter().find(|c| &c.id == address);
                let computer = computer.ok_or(Reason::NotAdmitted)?;
                if checker.is_removed(address) {
                    return Err(Reason::Removed);
                }
                let public = key(&computer.sign_key).ok_or(Reason::NotAdmitted)?;
                if !proves(&public, host, nonce, address, signature) {
                    return Err(Reason::NotAdmitted);
                }
                Ok(Member {
                    address: address.clone(),
                    sign_key: computer.sign_key.clone(),
                    cloud: false,
                    expires_at: None,
                    grant: None,
                    chain_digest: None,
                })
            }
            Who::Cloud(chain) => {
                let session = checker.check(chain, now).map_err(|no| match no {
                    Refused::Removed => Reason::Removed,
                    Refused::Expired => Reason::Ended,
                    _ => Reason::NotAdmitted,
                })?;
                if !proves(&session.keys.sign, host, nonce, &session.id, signature) {
                    return Err(Reason::NotAdmitted);
                }
                Ok(Member {
                    address: session.id,
                    sign_key: hex::encode(session.keys.sign),
                    cloud: true,
                    expires_at: Some(session.expires_at),
                    grant: Some(session.parent),
                    chain_digest: Some(chain_digest(chain)),
                })
            }
        }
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
