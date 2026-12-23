//! What a host does about its guests from the registry alone: the rows it shows, which lapsed or
//! removed guests to cut off, and which paired device a name or id means.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::registry::{GUEST_REFUSED, PairedDevice};

/// The display name, or the device id when there is none.
pub fn device_label(device: &rightkit_device_link_types::DeviceRef) -> String {
    device
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(&device.device_id)
        .to_string()
}

pub fn platform_word(platform: &rightkit_device_link_types::DevicePlatform) -> String {
    serde_json::to_value(platform)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// One row per guest: its status is `approved`, `pending` or `lapsed`.
pub fn guest_rows(guests: &[PairedDevice], now: u64) -> Vec<Value> {
    guests
        .iter()
        .filter_map(|record| {
            let pass = record.guest.as_ref()?;
            let status = if pass.admits(now) {
                "approved"
            } else if pass.approved_ms.is_none() && now < pass.lease_expires_ms {
                "pending"
            } else {
                "lapsed"
            };
            Some(json!({
                "deviceId": record.device.device_id,
                "name": device_label(&record.device),
                "platform": platform_word(&record.device.platform),
                "status": status,
                "checkCode": pass.check_code,
                "reportedSession": pass.reported_session,
                "mintedBy": pass.minted_by,
                "approvedAtMs": pass.approved_ms,
                "leaseExpiresAtMs": pass.lease_expires_ms,
                "lastSeenMs": pass.last_seen_ms,
                "refused": GUEST_REFUSED,
            }))
        })
        .collect()
}

/// A guest to cut off now; `idle` means its lease still runs and it only went quiet.
#[derive(Debug, PartialEq, Eq)]
pub struct CutGuest {
    pub device_id: String,
    pub public_key: String,
    pub idle: bool,
}

/// The guests that stopped being active since the last pass. `cut` remembers who was already cut,
/// and forgets a guest that is active again.
pub fn guests_to_cut(
    devices: &[PairedDevice],
    now: u64,
    cut: &mut HashSet<String>,
) -> Vec<CutGuest> {
    let mut due = Vec::new();
    for record in devices.iter().filter(|d| d.guest.is_some()) {
        let id = &record.device.device_id;
        if record.is_active() {
            cut.remove(id);
            continue;
        }
        let approved = record
            .guest
            .as_ref()
            .is_some_and(|g| g.approved_ms.is_some());
        let revoked = !record.is_unrevoked();
        if !(approved || revoked) || !cut.insert(id.clone()) {
            continue;
        }
        let idle = !revoked
            && record
                .guest
                .as_ref()
                .is_some_and(|g| now < g.lease_expires_ms);
        due.push(CutGuest {
            device_id: id.clone(),
            public_key: record.public_key.clone(),
            idle,
        });
    }
    due
}

#[derive(Debug)]
pub enum Named {
    None,
    One(Box<PairedDevice>),
    Several,
}

/// The active device with this id, or with this name ignoring case and a `.local` suffix.
pub fn find_named(devices: &[PairedDevice], wanted: &str) -> Named {
    let name_key = |text: &str| {
        let lower = text.trim().to_ascii_lowercase();
        lower.strip_suffix(".local").unwrap_or(&lower).to_string()
    };
    let wanted_key = name_key(wanted);
    let mut matches = devices.iter().filter(|d| {
        d.is_active()
            && (d.device.device_id == wanted
                || d.device
                    .display_name
                    .as_deref()
                    .is_some_and(|name| name_key(name) == wanted_key))
    });
    match (matches.next(), matches.next()) {
        (None, _) => Named::None,
        (Some(one), None) => Named::One(Box::new(one.clone())),
        _ => Named::Several,
    }
}

#[cfg(test)]
mod tests;
