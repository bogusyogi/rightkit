//! Revoking a device from this computer: the record first, then every live path, then telling the
//! device, with a copy of the notice left where it collects mail while it is away.

use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

use crate::LinkError;
use crate::circle_outbox::pushable;
use crate::link::DeviceLink;
use crate::registry::PairedDevice;

/// What the revocation reaches in the host.
pub trait RevokeHost {
    fn now_ms(&self) -> u64;
    /// The device is about to be removed: stop its transfers.
    fn removing(&self, device_id: &str);
    /// Close every live path to the device.
    fn cut_off(&self, device_id: &str, public_key: &str);
    /// Tell the device now. True when it answered.
    fn send_notice(&self, record: &PairedDevice) -> bool;
    /// Deposit `notice` for the device's mailbox, running `cut_off` inside the deposit so nothing
    /// reaches the device in between. `None` when there is no mailbox or no key, so `cut_off` did
    /// not run; otherwise whether the notice is queued.
    fn deposit_parting(
        &self,
        record: &PairedDevice,
        notice: Value,
        cut_off: &mut dyn FnMut() -> bool,
    ) -> Option<bool>;
}

#[derive(Debug)]
pub enum RevokeError {
    Link(LinkError),
    /// The record still reads as not revoked.
    StillActive,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Told {
    pub notified: bool,
    pub queued: bool,
}

/// The revoke notice to leave in the mailbox: only for a member that takes circle messages, never
/// for a guest.
fn parting_notice(
    link: &DeviceLink,
    own_device_id: &str,
    record: &PairedDevice,
    now: u64,
) -> Option<Value> {
    if record.is_guest() || !pushable(record) {
        return None;
    }
    serde_json::to_value(link.make_revoke(own_device_id, now)).ok()
}

fn cut_off_and_tell(
    link: &DeviceLink,
    record: &PairedDevice,
    was_active: bool,
    host: &impl RevokeHost,
) -> Result<bool, RevokeError> {
    let device_id = &record.device.device_id;
    let after = link
        .revoke_local(device_id, host.now_ms())
        .map_err(RevokeError::Link)?;
    if after.is_unrevoked() {
        return Err(RevokeError::StillActive);
    }
    host.cut_off(device_id, &record.public_key);
    Ok(was_active && host.send_notice(record))
}

/// Revoke `record` and tell it. `parting` counts the revocations whose notice still needs the
/// transport up.
pub fn revoke_and_tell(
    link: &DeviceLink,
    own_device_id: &str,
    record: &PairedDevice,
    parting: &AtomicUsize,
    host: &impl RevokeHost,
) -> Result<Told, RevokeError> {
    host.removing(&record.device.device_id);
    let was_active = record.is_active();
    let mut told: Result<bool, RevokeError> = Ok(false);
    let mut cut_off = || {
        told = cut_off_and_tell(link, record, was_active, host);
        !matches!(told, Ok(false))
    };
    parting.fetch_add(1, Ordering::SeqCst);
    let deposited = parting_notice(link, own_device_id, record, host.now_ms())
        .and_then(|notice| host.deposit_parting(record, notice, &mut cut_off));
    let queued = match deposited {
        Some(queued) => queued,
        None => {
            cut_off();
            false
        }
    };
    parting.fetch_sub(1, Ordering::SeqCst);
    Ok(Told {
        notified: told?,
        queued,
    })
}
