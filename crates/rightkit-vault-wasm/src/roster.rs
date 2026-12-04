//! Roster verification with no secret: replay a signed roster with `rightkit-vault-sync`'s `Roster::apply` from a root
//! device the caller trusts, and report where a device stands. Used on its own (`roster_verify`) and by the pairing
//! session, which replays the approver's roster before it believes the enrollment.
//!
//! A roster entry travels as the JSON `rightkit-vault-sync` writes (`snake_case` keys, hex keys and signatures). The
//! sync worker spells the action `Enroll` and `Revoke`; the crate writes `enroll` and `revoke`. Both are read.
#![deny(unsafe_code)]

use rightkit_vault_sync::{DeviceId, Roster, RosterEntry};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::crypt::{ct_eq, hex_32, hex_encode};
use crate::error::{Code, CoreError, Result};
use crate::{MAX_ROSTER_BYTES, MAX_ROSTER_ENTRIES};

/// The roster position a device has verified (`RosterPin` in `web/src/enroll/types.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PinWire {
    pub root_device: String,
    pub roster_seq: u64,
    pub roster_hash: String,
    pub generation: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VerdictWire {
    state: &'static str,
    roster_seq: u64,
    roster_hash: String,
    generation: u64,
}

fn entry_from_value(mut value: Value) -> Option<RosterEntry> {
    if let Some(Value::String(action)) = value.get_mut("action") {
        *action = action.to_ascii_lowercase();
    }
    serde_json::from_value(value).ok()
}

fn bad_entry() -> CoreError {
    CoreError::roster_invalid("A roster entry is not readable.")
}

/// One roster entry (or an approver's draft of one).
pub(crate) fn parse_entry(json: &str) -> Result<RosterEntry> {
    if json.len() > MAX_ROSTER_BYTES {
        return Err(bad_entry());
    }
    let value: Value = serde_json::from_str(json).map_err(|_| bad_entry())?;
    entry_from_value(value).ok_or_else(bad_entry)
}

/// A roster as a JSON array of entries: at least one, at most `MAX_ROSTER_ENTRIES`.
pub(crate) fn parse_entries(json: &str) -> Result<Vec<RosterEntry>> {
    if json.len() > MAX_ROSTER_BYTES {
        return Err(bad_entry());
    }
    let values: Vec<Value> = serde_json::from_str(json).map_err(|_| bad_entry())?;
    if values.is_empty() || values.len() > MAX_ROSTER_ENTRIES {
        return Err(bad_entry());
    }
    values
        .into_iter()
        .map(|value| entry_from_value(value).ok_or_else(bad_entry))
        .collect()
}

/// Apply every entry in order to a roster that accepts only `root` as its first device. Any refusal is
/// `roster_invalid`. The first entry must be sequence 1: a roster cannot be replayed from the middle.
pub(crate) fn replay(account: &str, root: &DeviceId, entries: &[RosterEntry]) -> Result<Roster> {
    let mut roster = Roster::new(account, root.clone());
    for entry in entries {
        roster.apply(entry).map_err(|_| {
            CoreError::roster_invalid("The device list does not verify from the trusted root.")
        })?;
    }
    Ok(roster)
}

fn invalid(message: &'static str) -> CoreError {
    CoreError::invalid(message)
}

/// `roster_verify`: replay `entries_json` from the root the pin names and report `device_id`'s state.
///
/// `roster_invalid` for any break in the chain; `rollback` when the verified head is below the pin, or when the entry
/// at the pinned sequence has another hash. The roster carries no recovery generation, so the generation reported is the
/// pin's own.
pub fn roster_verify(pin_json: &str, entries_json: &str, device_id: &str) -> Result<String> {
    let pin: PinWire = serde_json::from_str(pin_json)
        .map_err(|_| invalid("The roster position is not readable."))?;
    let root = DeviceId::parse(&pin.root_device)
        .map_err(|_| invalid("The pinned root device is not valid."))?;
    let pinned_hash =
        hex_32(&pin.roster_hash).ok_or_else(|| invalid("The pinned roster hash is not valid."))?;
    if pin.roster_seq == 0 {
        return Err(invalid("The pinned roster position is not valid."));
    }
    let device = DeviceId::parse(device_id).map_err(|_| invalid("The device id is not valid."))?;

    let entries = parse_entries(entries_json)?;
    let first = entries.first().ok_or_else(bad_entry)?;
    if first.seq != 1 {
        return Err(CoreError::roster_invalid(
            "The device list must start at its first entry.",
        ));
    }
    let roster = replay(&first.account, &root, &entries)?;

    if roster.head_seq() < pin.roster_seq {
        return Err(CoreError::new(
            Code::Rollback,
            "The device list is older than one already seen.",
        ));
    }
    let at_pin = roster.entry(pin.roster_seq).ok_or_else(|| {
        CoreError::new(
            Code::Rollback,
            "The device list does not hold the entry already seen.",
        )
    })?;
    if !ct_eq(&at_pin.hash(), &pinned_hash) {
        return Err(CoreError::new(
            Code::Rollback,
            "The device list differs from the one already seen.",
        ));
    }

    let state = match roster.device(&device) {
        None => "absent",
        Some(record) if record.revoked.is_some() => "revoked",
        Some(_) => "active",
    };
    serde_json::to_string(&VerdictWire {
        state,
        roster_seq: roster.head_seq(),
        roster_hash: hex_encode(&roster.head_hash()),
        generation: pin.generation,
    })
    .map_err(|_| CoreError::internal())
}
