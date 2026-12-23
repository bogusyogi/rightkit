//! A paired device's signed request for this computer to do something: who it is from, what the
//! signature covers, what a paired device may never ask for, and the answer kept for a repeat. The
//! host supplies the journal that runs tasks, the rules of its task kinds, and the events.

use rightkit_device_link_types::EffectClass;
use rightkit_fs::digest::sha256_bytes;
use serde_json::{Value, json};

use crate::host_support::link_code;
use crate::identity::DeviceIdentity;
use crate::link::{DeviceLink, LinkRequest, ReplayDisposition, ReplayEntry, ReplayOutcome};
use crate::registry::PairedDevice;
use crate::{LinkError, REQUEST_MAX_WINDOW_MS};

#[derive(Debug)]
pub enum RequestError {
    Link(LinkError),
    BadParams(String),
    Refused {
        code: String,
        message: String,
        retryable: bool,
    },
}

/// Why the host's journal did not take a request.
#[derive(Debug)]
pub struct JournalFailure {
    pub code: String,
    pub message: String,
}

#[derive(Debug)]
pub enum Submitted {
    Accepted(Value),
    Duplicate {
        outcome: ReplayOutcome,
        receipt: Value,
    },
    /// The request id was stored with another body.
    Mismatch,
}

pub trait RequestJournal {
    fn record_refusal(&self, entry: &ReplayEntry, reason: &str) -> Result<(), JournalFailure>;
    fn submit_request(
        &self,
        body: &Value,
        entry: &ReplayEntry,
    ) -> Result<Submitted, JournalFailure>;
}

/// What the host's task kind of this name allows. An unknown name is all false.
#[derive(Clone, Copy, Debug, Default)]
pub struct KindRule {
    /// Runs only for this computer's own owner.
    pub local_only: bool,
    /// No effect outside the journal.
    pub effect_free: bool,
    /// Only for a device the owner paired, not a guest or a grant holder.
    pub owner_paired_only: bool,
}

pub trait RequestHost {
    fn now_ms(&self) -> u64;
    fn journal(&self) -> Option<&dyn RequestJournal>;
    fn kind(&self, name: &str) -> KindRule;
    fn owner_paired(&self, caller: &PairedDevice) -> bool;
    fn accepted(&self, device_id: &str, deduplicated: bool);
    /// A refusal, for the host's event and audit log.
    fn refused(&self, device_id: &str, reason: &str);
}

fn refusal(code: &str, message: impl Into<String>) -> RequestError {
    RequestError::Refused {
        code: code.to_string(),
        message: message.into(),
        retryable: false,
    }
}

fn unavailable(code: String, message: String) -> RequestError {
    RequestError::Refused {
        code,
        message,
        retryable: true,
    }
}

/// Handle the `{ link_request, payload }` parameters. `resolve` checks that the connection's device
/// is the one the request names and returns its record; nothing is authorized before it.
pub fn link_request<E: From<RequestError>>(
    link: &DeviceLink,
    params: &Value,
    host: &impl RequestHost,
    resolve: impl FnOnce(&str) -> Result<PairedDevice, E>,
) -> Result<Value, E> {
    let request: LinkRequest = params
        .get("link_request")
        .cloned()
        .ok_or_else(|| RequestError::BadParams("missing `link_request`".to_string()))
        .and_then(|v| {
            serde_json::from_value(v)
                .map_err(|e| RequestError::BadParams(format!("bad `link_request`: {e}")))
        })?;
    let payload = params
        .get("payload")
        .filter(|p| p.is_object())
        .cloned()
        .ok_or_else(|| RequestError::BadParams("`payload` must be an object".to_string()))?;
    let caller = resolve(&request.device_id)?;

    let authorized = link.authorize(&request, host.now_ms()).map_err(|e| {
        host.refused(&request.device_id, link_code(&e).0);
        RequestError::Link(e)
    })?;

    let entry = match authorized.replay.clone() {
        ReplayDisposition::Duplicate(ReplayOutcome::Accepted { task_id }) => {
            host.accepted(&authorized.device.device_id, true);
            return Ok(json!({ "accepted": true, "taskId": task_id, "deduplicated": true }));
        }
        ReplayDisposition::Duplicate(ReplayOutcome::Refused { reason }) => {
            return Err(refusal(&reason, "refused when first delivered").into());
        }
        ReplayDisposition::Fresh(entry) => entry,
    };
    let journal = host.journal().ok_or_else(|| {
        unavailable(
            "journal_unavailable".to_string(),
            "the task journal is not running".to_string(),
        )
    })?;
    let refuse = |reason: &str, message: &str| -> RequestError {
        if let Err(e) = journal.record_refusal(&entry, reason) {
            return unavailable(e.code, e.message);
        }
        host.refused(&authorized.device.device_id, reason);
        refusal(reason, message)
    };

    let canonical = serde_json::to_vec(&payload)
        .map_err(|e| RequestError::BadParams(format!("payload: {e}")))?;
    if request.args_hash != format!("sha256:{}", sha256_bytes(&canonical)) {
        return Err(refuse(
            "args_hash_mismatch",
            "the payload is not the one the request signed",
        )
        .into());
    }
    if authorized.requires_owner_approval {
        return Err(refuse(
            "owner_approval_required",
            "this effect class needs the owner's approval for each act, which is not wired yet",
        )
        .into());
    }
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let rule = host.kind(&kind);
    if rule.local_only {
        return Err(refuse(
            "kind_local_only",
            "this kind runs only for this computer's own owner, never for a paired device",
        )
        .into());
    }
    if !rule.effect_free {
        return Err(refuse(
            "kind_not_allowed",
            "a paired device may request only kinds with no effect outside the journal",
        )
        .into());
    }

    let mut body = payload;
    let device_id = authorized.device.device_id.clone();
    body["origin"] = serde_json::to_value(&authorized.principal)
        .map_err(|e| refusal("principal", e.to_string()))?;
    for (outer, inner) in [
        ("idempotency_key", None),
        ("utterance", Some("utterance_id")),
    ] {
        let slot = match inner {
            None => body.get_mut(outer),
            Some(inner) => body.get_mut(outer).and_then(|o| o.get_mut(inner)),
        };
        if let Some(Value::String(text)) = slot {
            *text = format!("device-link:{device_id}:{text}");
        }
    }
    if rule.owner_paired_only && !host.owner_paired(&caller) {
        return Err(refuse(
            "kind_owner_paired_only",
            "this kind is for a device the owner paired, not a guest or a grant holder",
        )
        .into());
    }

    match journal.submit_request(&body, &entry) {
        Ok(Submitted::Accepted(receipt)) => {
            host.accepted(&device_id, false);
            let task_id = receipt
                .get("taskId")
                .or_else(|| receipt.get("task_id"))
                .cloned()
                .unwrap_or(Value::Null);
            Ok(json!({ "accepted": true, "taskId": task_id, "receipt": receipt }))
        }
        Ok(Submitted::Duplicate { outcome, receipt }) => match outcome {
            ReplayOutcome::Accepted { task_id } => Ok(json!({
                "accepted": true,
                "taskId": task_id,
                "deduplicated": true,
                "receipt": receipt,
            })),
            ReplayOutcome::Refused { reason } => {
                Err(refusal(&reason, "refused when first delivered").into())
            }
        },
        Ok(Submitted::Mismatch) => Err(RequestError::Link(LinkError::Replay).into()),
        Err(e) => {
            let retryable = matches!(e.code.as_str(), "journal_unavailable" | "admission_closed");
            Err(RequestError::Refused {
                code: e.code,
                message: e.message,
                retryable,
            }
            .into())
        }
    }
}
/// The parameters of a request this computer sends to `record`: the signed request over the
/// payload's hash, with the payload.
pub fn outgoing_request(
    identity: &DeviceIdentity,
    record: &PairedDevice,
    effect: EffectClass,
    payload: &Value,
    now: u64,
) -> Result<Value, RequestError> {
    if !record.is_active() {
        return Err(RequestError::Refused {
            code: "revoked".to_string(),
            message: "the device is revoked".to_string(),
            retryable: false,
        });
    }
    let canonical = serde_json::to_vec(payload)
        .map_err(|e| RequestError::BadParams(format!("payload: {e}")))?;
    let args_hash = format!("sha256:{}", sha256_bytes(&canonical));
    let task_id = sha256_bytes(format!("{now}:{args_hash}").as_bytes())[..32].to_string();
    let request = LinkRequest::sign(
        identity,
        &record.pairing_id,
        effect,
        &task_id,
        &args_hash,
        &record.device.device_id,
        now,
        REQUEST_MAX_WINDOW_MS,
    )
    .map_err(RequestError::Link)?;
    Ok(json!({ "link_request": request, "payload": payload }))
}

#[cfg(test)]
mod tests;
