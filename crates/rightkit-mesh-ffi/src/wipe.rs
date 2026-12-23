use rightkit_mesh::circle::{WIPE_TARGETS, WipeNotice, WipeOrder, WipeTarget, handle_wipe_notice};
use serde_json::{Value, json};

use crate::pairing::{PmError, now_ms, unhex};
use crate::store::Trust;

pub fn accept(
    trust: &Trust,
    me: &str,
    issuer_endpoint: &str,
    notice_json: &str,
) -> Result<Value, PmError> {
    let from = unhex::<32>(issuer_endpoint)?;
    let notice: WipeNotice = serde_json::from_str(notice_json)
        .map_err(|_| PmError::new("malformed", "the wipe notice did not parse"))?;
    let order = handle_wipe_notice(trust, me, &from, &notice, now_ms())
        .map_err(|e| PmError::new("refused", e.to_string()))?;
    Ok(json!({
        "order": {
            "targetDeviceId": order.target_device_id,
            "targetEndpoint": order.target_endpoint,
            "issuedMs": order.issued_ms,
            "targets": order.targets,
        },
    }))
}

pub fn acknowledge(order_json: &str, erased_json: &str) -> Result<Value, PmError> {
    let order = order_from(order_json)?;
    let erased: Vec<WipeTarget> = serde_json::from_str(erased_json)
        .map_err(|_| PmError::new("malformed", "the erased list did not parse"))?;
    let ack = order.acknowledge(&erased, now_ms());
    let complete = WIPE_TARGETS.iter().all(|target| erased.contains(target));
    Ok(json!({
        "ack": serde_json::to_value(&ack)
            .map_err(|_| PmError::new("malformed", "the acknowledgement did not serialize"))?,
        "complete": complete,
    }))
}

fn order_from(text: &str) -> Result<WipeOrder, PmError> {
    let value: Value = serde_json::from_str(text)
        .map_err(|_| PmError::new("malformed", "the wipe order did not parse"))?;
    let word = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| PmError::new("malformed", "the wipe order is missing a field"))
    };
    let issued_ms = value
        .get("issuedMs")
        .and_then(Value::as_u64)
        .ok_or_else(|| PmError::new("malformed", "the wipe order is missing a field"))?;
    let targets: Vec<WipeTarget> = value
        .get("targets")
        .cloned()
        .and_then(|raw| serde_json::from_value(raw).ok())
        .ok_or_else(|| PmError::new("malformed", "the wipe order names no targets"))?;
    if targets != WIPE_TARGETS {
        return Err(PmError::new(
            "refused",
            "a wipe order names only the synced copies and the circle key",
        ));
    }
    Ok(WipeOrder {
        target_device_id: word("targetDeviceId")?,
        target_endpoint: word("targetEndpoint")?,
        issued_ms,
        targets,
    })
}
