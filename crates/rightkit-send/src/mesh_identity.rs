//! Each computer sends the fingerprint of its sharing certificate to its paired computers over the
//! device link, which authenticates the sender. A paired device's local-network twin is bound only
//! to the fingerprint it sent this way.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::lock;
use crate::mesh::{Mesh, MeshDevice, MeshHost, MeshLink, SmallVerdict};
use crate::mesh_host::HostBase;
use crate::mesh_phone::is_phone;
use crate::peer_gate::PeerHello;

const TAG: &str = "share_identity";
/// How long before a device is sent the same fingerprint again. It covers a peer that restarted
/// before it bound, or could not take the item.
const TELL_AGAIN: Duration = Duration::from_secs(300);

#[derive(Serialize, Deserialize)]
struct Item {
    t: String,
    #[serde(default)]
    fp: String,
}

fn is_fingerprint(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn item(fingerprint: &str) -> Option<Vec<u8>> {
    serde_json::to_vec(&Item {
        t: TAG.to_string(),
        fp: fingerprint.to_string(),
    })
    .ok()
}

/// `None` for any other small item; `Some(None)` for one of ours with no usable fingerprint.
pub(crate) fn read_item(plaintext: &[u8]) -> Option<Option<String>> {
    let item: Item = serde_json::from_slice(plaintext).ok()?;
    (item.t == TAG).then(|| is_fingerprint(&item.fp).then(|| item.fp.to_ascii_lowercase()))
}

/// What each device was last sent, and when.
pub(crate) struct Told(Mutex<Vec<(String, String, Instant)>>);

impl Told {
    pub(crate) const fn new() -> Self {
        Told(Mutex::new(Vec::new()))
    }

    /// True, and noted, when `device_id` is due to be sent `fingerprint` at `now`.
    fn due(&self, device_id: &str, fingerprint: &str, now: Instant) -> bool {
        let mut told = lock(&self.0);
        let recent = told.iter().any(|(device, sent, at)| {
            device == device_id
                && sent == fingerprint
                && now.saturating_duration_since(*at) < TELL_AGAIN
        });
        if !recent {
            told.retain(|(device, _, _)| device != device_id);
            told.push((device_id.to_string(), fingerprint.to_string(), now));
        }
        !recent
    }
}

impl<H: MeshHost> Mesh<H> {
    /// Sends this computer's sharing fingerprint to each paired computer the device link has on
    /// the local network.
    pub(crate) fn tell_share_fingerprint(
        &'static self,
        link: &Arc<dyn MeshLink>,
        devices: &[MeshDevice],
    ) {
        let Some(fingerprint) = self.host.lan().lan_fingerprint() else {
            return;
        };
        let Some(bytes) = item(&fingerprint) else {
            return;
        };
        for device in devices {
            let id = &device.device_id;
            if is_phone(&device.platform)
                || link.peer_lan_ip(id).is_none()
                || matches!(link.peer_hello(id), PeerHello::Legacy)
                || !self.told.due(id, &fingerprint, Instant::now())
            {
                continue;
            }
            let link = Arc::clone(link);
            let id = id.clone();
            let bytes = bytes.clone();
            self.host.spawn(
                "share-identity",
                Box::new(move || {
                    let outcome = match link.send_small(&id, &bytes, true) {
                        Ok(_) => "sent",
                        Err(failure) => failure.code(),
                    };
                    self.host.log(
                        false,
                        "share.identity",
                        json!({ "peer": id, "outcome": outcome }),
                    );
                }),
            );
        }
    }

    pub(crate) fn take_share_fingerprint(
        &'static self,
        from: &MeshDevice,
        sent: Option<String>,
    ) -> SmallVerdict {
        if !self.enabled() {
            return SmallVerdict::Held;
        }
        let Some(fingerprint) = sent else {
            return SmallVerdict::Dropped("identity_malformed");
        };
        self.trust()
            .note_share_fingerprint(&from.device_id, &fingerprint);
        SmallVerdict::Handled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_fingerprint_is_read_from_a_share_identity_item() {
        let fingerprint = "AB".repeat(32);
        let sent = item(&fingerprint).expect("encodes");
        assert_eq!(read_item(&sent), Some(Some("ab".repeat(32))));
        assert_eq!(
            read_item(br#"{"t":"share_identity","fp":"ab"}"#),
            Some(None)
        );
        assert_eq!(read_item(br#"{"t":"share_identity"}"#), Some(None));
        assert_eq!(read_item(br#"{"t":"text","id":"1","text":"x"}"#), None);
    }

    #[test]
    fn a_fingerprint_is_sent_again_only_after_the_wait_or_when_it_changes() {
        let told = Told::new();
        let start = Instant::now();
        assert!(told.due("dev_a", "one", start));
        assert!(!told.due("dev_a", "one", start));
        assert!(told.due("dev_b", "one", start));
        assert!(told.due("dev_a", "two", start));
        assert!(told.due("dev_a", "two", start + TELL_AGAIN));
    }
}
