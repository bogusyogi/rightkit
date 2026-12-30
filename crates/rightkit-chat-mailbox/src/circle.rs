//! A computer's identity and trust, both from the owner's signed device list (`rightkit-circle-list`), so that a
//! message is sealed to the key the list holds and never to one a mailbox names.

use rightkit_circle_key::{Keys, Removed};
use rightkit_circle_list::Circle;
use rightkit_vault_sync::DeviceKeys;

use crate::client::{Identity, Peer, Trust};

/// This computer, from the two seeds of its roster keys. Its address is its device id in the list.
pub fn identity(sign_seed: &[u8; 32], enc_seed: &[u8; 32]) -> Result<Identity, String> {
    let address = DeviceKeys::from_seeds(sign_seed, enc_seed)
        .map_err(|e| e.to_string())?
        .id()
        .to_string();
    let keys = Keys::from_seeds(sign_seed, enc_seed)?;
    Ok(Identity::Device { address, keys })
}

/// What received messages are checked against, and who can be sent to: the list's active devices, which are also
/// the owners. `removed` is what the app kept. `None` when the list has not been read or is too old.
pub fn trust(list: &Circle, now_ms: i64, removed: Removed) -> Option<Trust> {
    let devices = list.devices(now_ms)?;
    Some(Trust {
        owners: devices.iter().map(|d| d.sign_key).collect(),
        former: list.ever_sign_keys(),
        computers: devices
            .into_iter()
            .map(|d| Peer {
                address: d.id.to_string(),
                sign_key: d.sign_key,
                enc_key: d.enc_key.as_bytes().to_vec(),
            })
            .collect(),
        removed,
    })
}
