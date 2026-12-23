//! What a device does with the circle messages a paired device sends over its link: member lists,
//! introductions, removals, owner-check keys and revoke notices. The host has already proven which
//! paired device the link is, and does the effects.

use serde_json::{Value, json};

use crate::LinkError;
use crate::circle::{CheckKeyUpdate, CircleRevoke, Introduction, MemberList, take_grant_conflicts};
use crate::link::{DeviceLink, RevokeMessage};
use crate::registry::PairedDevice;

/// Why a message was not taken.
#[derive(Debug)]
pub enum InboundError {
    Link(LinkError),
    /// The parameters are not the message; the text names which.
    BadParams(String),
    /// The answer could not be encoded.
    Malformed(String),
}

impl From<LinkError> for InboundError {
    fn from(error: LinkError) -> InboundError {
        InboundError::Link(error)
    }
}

pub trait CircleInboundHost {
    fn now_ms(&self) -> u64;
    /// This device's relay, told to a member that is being given the list.
    fn relay(&self) -> Option<String>;
    /// A pairing id two different joiners redeemed was rejected.
    fn grant_conflict(&self, pairing_id: &str, from: &str);
    /// Drop every connection and queue of a device that was just revoked.
    fn cut_off(&self, record: &PairedDevice);
    fn emit(&self, event: &str, payload: Value);
}

fn report_grant_conflicts(host: &impl CircleInboundHost, from: &str) {
    for pairing_id in take_grant_conflicts() {
        host.grant_conflict(&pairing_id, from);
    }
}

/// Without a `members` parameter the caller asks for the list; with one it hands it over.
pub fn members(
    link: &DeviceLink,
    caller: &str,
    params: &Value,
    host: &impl CircleInboundHost,
) -> Result<Value, InboundError> {
    if params.get("members").is_none() {
        let list = link.make_member_list(caller, host.relay().as_deref(), host.now_ms())?;
        let revokes = link.make_circle_revokes_for(caller, host.now_ms())?;
        let mut value =
            serde_json::to_value(&list).map_err(|e| InboundError::Malformed(e.to_string()))?;
        value["revokes"] =
            serde_json::to_value(&revokes).map_err(|e| InboundError::Malformed(e.to_string()))?;
        return Ok(value);
    }
    let list: MemberList = serde_json::from_value(params.clone())
        .map_err(|e| InboundError::BadParams(format!("bad member list: {e}")))?;
    let applied = link.apply_member_list(caller, &list, host.now_ms());
    report_grant_conflicts(host, caller);
    let added = applied?;
    for device_id in &added {
        host.emit(
            "device.circle.member_added",
            json!({ "deviceId": device_id, "by": caller }),
        );
    }
    Ok(json!({ "added": added.len() }))
}

pub fn introduce(
    link: &DeviceLink,
    caller: &str,
    params: &Value,
    host: &impl CircleInboundHost,
) -> Result<Value, InboundError> {
    let intro: Introduction = serde_json::from_value(params.clone())
        .map_err(|e| InboundError::BadParams(format!("bad introduction: {e}")))?;
    let applied = link.apply_introduction(caller, &intro, host.now_ms());
    report_grant_conflicts(host, caller);
    let record = applied?;
    host.emit(
        "device.circle.member_added",
        json!({ "deviceId": record.device.device_id, "by": caller }),
    );
    Ok(json!({ "added": true }))
}

pub fn revoke(
    link: &DeviceLink,
    caller: &str,
    params: &Value,
    host: &impl CircleInboundHost,
) -> Result<Value, InboundError> {
    let message: CircleRevoke = serde_json::from_value(params.clone())
        .map_err(|e| InboundError::BadParams(format!("bad circle revoke: {e}")))?;
    let changed = link.apply_circle_revoke(caller, &message, host.now_ms())?;
    Ok(revoked(changed, "circle", host))
}

pub fn check_key(
    link: &DeviceLink,
    caller: &str,
    params: &Value,
    host: &impl CircleInboundHost,
) -> Result<Value, InboundError> {
    let message: CheckKeyUpdate = serde_json::from_value(params.clone())
        .map_err(|e| InboundError::BadParams(format!("bad check key update: {e}")))?;
    let changed = link.apply_check_key_update(caller, &message, host.now_ms())?;
    if changed {
        host.emit("device.circle.check_key", json!({ "deviceId": caller }));
    }
    Ok(json!({ "stored": changed }))
}

/// A peer saying it removed this pairing. `resolve` proves the link is the issuer named in the
/// message, and runs before anything changes.
pub fn revoke_notice<E: From<InboundError>>(
    link: &DeviceLink,
    params: &Value,
    host: &impl CircleInboundHost,
    resolve: impl FnOnce(&str) -> Result<(), E>,
) -> Result<Value, E> {
    let message: RevokeMessage = serde_json::from_value(params.clone())
        .map_err(|e| InboundError::BadParams(format!("bad revoke message: {e}")))?;
    resolve(&message.issuer_device_id)?;
    let changed = link
        .apply_revoke(&message, host.now_ms())
        .map_err(InboundError::Link)?;
    Ok(revoked(changed, "peer", host))
}

fn revoked(changed: Option<PairedDevice>, by: &str, host: &impl CircleInboundHost) -> Value {
    if let Some(record) = &changed {
        host.cut_off(record);
        host.emit(
            "device.revoked",
            json!({ "deviceId": record.device.device_id, "by": by }),
        );
    }
    json!({ "revoked": changed.is_some() })
}
