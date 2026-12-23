//! What each computer of the circle offers for a placement decision
//! (`PlacementRequest::place`).

use std::collections::BTreeSet;

use rightkit_agent_task_contract::device::DEVICE_OFFER_SCHEMA_VERSION;
use rightkit_agent_task_contract::{
    DeviceOffer, EffectClass, Placement, PlacementRequest, WaitReason,
};

use crate::circle_outbox::pushable;
use crate::{DeviceRef, MemberRole, Registry};
use serde_json::{Value, json};

/// What the transport knows of one paired device now.
#[derive(Default)]
pub struct Reach {
    pub live: bool,
    pub capabilities: Vec<String>,
}

/// This computer first, in use and holding the grants asked for, then every paired computer that
/// is not a guest. `reach` is asked with the device's public key (hex).
pub fn offers(
    registry: &Registry,
    own: DeviceRef,
    own_always_on: bool,
    own_grants: Vec<String>,
    up: &BTreeSet<String>,
    reach: impl Fn(&str) -> Reach,
) -> Vec<DeviceOffer> {
    let mut offers = vec![DeviceOffer {
        schema_version: DEVICE_OFFER_SCHEMA_VERSION,
        device: own,
        online: true,
        always_on: own_always_on,
        in_use: true,
        capabilities: Vec::new(),
        grants: own_grants,
        apps: Vec::new(),
    }];
    for record in registry
        .devices
        .iter()
        .filter(|d| d.is_active() && !d.is_guest() && pushable(d))
    {
        let reach = reach(&record.public_key);
        offers.push(DeviceOffer {
            schema_version: DEVICE_OFFER_SCHEMA_VERSION,
            device: record.device.clone(),
            online: reach.live || up.contains(&record.device.device_id),
            always_on: record.member_role() == MemberRole::Server,
            in_use: false,
            capabilities: reach.capabilities,
            grants: record
                .grants
                .iter()
                .filter_map(|g| serde_json::to_value(g).ok())
                .filter_map(|g| g.as_str().map(str::to_string))
                .collect(),
            apps: Vec::new(),
        });
    }
    offers
}

/// One placement call as it arrives in parameters.
#[derive(Debug)]
pub struct PlaceCall {
    pub request: PlacementRequest,
    pub effect: EffectClass,
    pub payload: Value,
    /// The device the work is for: this one unless the call names another.
    pub origin: String,
}

impl PlaceCall {
    /// The error is the message about the first parameter that is missing or wrong.
    pub fn parse(params: &Value, me: &str) -> Result<Self, String> {
        let request: PlacementRequest = serde_json::from_value(
            params
                .get("placement")
                .cloned()
                .ok_or_else(|| "missing `placement`".to_string())?,
        )
        .map_err(|e| format!("bad placement: {e}"))?;
        request.validate().map_err(|e| e.to_string())?;
        let effect: EffectClass = serde_json::from_value(
            params
                .get("effect")
                .cloned()
                .ok_or_else(|| "missing `effect`".to_string())?,
        )
        .map_err(|e| format!("bad effect: {e}"))?;
        let payload = params
            .get("payload")
            .filter(|p| p.is_object())
            .cloned()
            .ok_or_else(|| "`payload` must be an object".to_string())?;
        let origin = params
            .get("originDeviceId")
            .and_then(Value::as_str)
            .unwrap_or(me)
            .to_string();
        Ok(PlaceCall {
            request,
            effect,
            payload,
            origin,
        })
    }
}

/// Carry out a placement and say what was done. `send` runs the work on another computer;
/// `words` says why it waits.
pub fn place_answer<E>(
    placement: Placement,
    me: &str,
    words: impl FnOnce(WaitReason) -> &'static str,
    send: impl FnOnce(&str) -> Result<Value, E>,
) -> Result<Value, E> {
    match placement {
        Placement::Run { device_id } if device_id == me => {
            Ok(json!({ "decision": "run", "deviceId": device_id, "local": true }))
        }
        Placement::Run { device_id } => {
            let answer = send(&device_id)?;
            Ok(json!({
                "decision": "run",
                "deviceId": device_id,
                "local": false,
                "answer": answer,
            }))
        }
        Placement::Wait { reason } => Ok(json!({
            "decision": "wait",
            "waiting": true,
            "reason": reason,
            "message": words(reason),
        })),
    }
}

#[cfg(test)]
mod place_call_tests {
    use super::*;

    #[test]
    fn the_first_missing_parameter_is_named() {
        let refusal = PlaceCall::parse(&json!({}), "me").unwrap_err();
        assert_eq!(refusal, "missing `placement`");
    }
}
