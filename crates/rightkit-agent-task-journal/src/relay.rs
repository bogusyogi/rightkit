//! Forwards a verified relay task to the computer it targets and follows it to its end. The host
//! verifies the task first and reaches the other computer through its own link.

use std::time::Instant;

use rightkit_agent_task_contract::relay_task::{
    finish, follow_query, forward_body, permanent, RelayParams, BEAT_EVERY, FOLLOW_MAX, LOST_AFTER,
    POLL,
};
use rightkit_agent_task_contract::{relay_task, DevicePlatform, TaskEnvelope};
use rightkit_job_queue::{JobError, JobResult};
use serde_json::Value;

use crate::{job_error, RunCtl, RunState, TaskError, TaskInput};

/// `call` sends one method to the target and returns its answer or `(code, message)`.
/// `stopped_message` is the text of a cancelled run; `cancel_failed` reports a cancel that the
/// target did not take.
pub fn run_relay(
    ctl: &RunCtl,
    parsed: &RelayParams,
    request: &str,
    started: Instant,
    stopped_message: &str,
    mut call: impl FnMut(&str, &Value) -> Result<Value, (String, String)>,
    cancel_failed: impl Fn(&str),
) -> Result<Value, TaskError> {
    let body = forward_body(parsed, request);
    let forwarded = call("task.relay", &body).map_err(|(code, message)| {
        if permanent(&code) {
            TaskError::new(&code, message)
        } else {
            TaskError::new(
                "target_unreachable",
                "the computer did not answer; the request was not run there".to_string(),
            )
        }
    })?;
    let remote_id = forwarded
        .get("taskId")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            TaskError::new(
                "relay_unconfirmed",
                "the computer did not name the task it started".to_string(),
            )
        })?;
    let ask = follow_query(parsed, remote_id);
    let mut last_answer = Instant::now();
    let mut last_beat = Instant::now();
    ctl.beat();
    loop {
        if ctl.state() == RunState::Stopped {
            if let Err((code, message)) = call("task.relay.cancel", &ask) {
                cancel_failed(&format!("{code}: {message}"));
            }
            return Err(TaskError::new("cancelled", stopped_message.to_string()));
        }
        if started.elapsed() > FOLLOW_MAX {
            return Err(TaskError::new(
                "relay_timed_out",
                "the run on the other computer did not end in time; it was left as it is"
                    .to_string(),
            ));
        }
        match call("task.relay.result", &ask) {
            Ok(answer) => {
                last_answer = Instant::now();
                if last_beat.elapsed() >= BEAT_EVERY {
                    last_beat = Instant::now();
                    ctl.beat();
                }
                if answer.get("finished").and_then(Value::as_bool) == Some(true) {
                    return finish(&answer)
                        .map_err(|(code, message)| TaskError::new(&code, message));
                }
            }
            Err((code, _)) if permanent(&code) => {
                return Err(TaskError::new(
                    &code,
                    "the other computer refused to report on the task".to_string(),
                ));
            }
            Err(_) => {
                if last_answer.elapsed() > LOST_AFTER {
                    return Err(TaskError::new(
                        "target_lost",
                        "the other computer stopped answering; its run may still be going there"
                            .to_string(),
                    ));
                }
            }
        }
        rightkit_wait::named("relay follow pause").settle(POLL);
    }
}

/// Whether the phone's signature over a relayed run has expired.
pub fn relay_expired(params: &Value) -> bool {
    // A clock that reads before 1970 proves nothing, so the signature counts as lapsed.
    let now = crate::now_ms();
    now <= 0 || relay_task::expired(params, u64::try_from(now).unwrap_or(0))
}

/// The check of a relayed task, at submission and again at the run.
pub fn verify_relay(
    params: &Value,
    envelope: &TaskEnvelope,
    local_device: Option<&str>,
    sealed: impl Fn(&str, &str) -> bool,
) -> JobResult<RelayParams> {
    relay_task::verify(params, envelope, local_device, sealed).map_err(job_error)
}

/// A phone's signed request for the computer `target`.
pub struct RelayRequest<'a> {
    pub phone: &'a str,
    pub client: &'a str,
    pub request: &'a str,
    pub target: &'a str,
    /// The idempotency key.
    pub key: &'a str,
    pub signed: &'a Value,
}

/// The task body that relays `relayed`. `platform_of` answers for an active pairing; `seal` is the host process's MAC
/// over the envelope.
pub fn relay_body(
    relayed: &RelayRequest<'_>,
    local_device: Option<String>,
    platform_of: impl FnOnce(&str) -> Option<DevicePlatform>,
    seal: impl FnOnce(&str) -> JobResult<String>,
) -> JobResult<Value> {
    let Some(local) = local_device else {
        return Err(JobError::new(
            "not_ready",
            "this computer's device id is not known yet; try again in a moment".to_string(),
        ));
    };
    let platform = platform_of(relayed.target).ok_or_else(|| {
        JobError::new(
            "unknown_device",
            "that computer is not an active pairing of this one".to_string(),
        )
    })?;
    let envelope = relay_task::build_envelope(
        relayed.phone,
        relayed.client,
        relayed.request,
        relayed.target,
        relayed.key,
        local,
        platform,
    );
    let seal = seal(&relay_task::seal_text(&envelope, relayed.phone))?;
    relay_task::build_params(
        &envelope,
        relayed.phone,
        relayed.client,
        relayed.signed,
        &seal,
    )
    .map_err(job_error)
}

/// A relayed run from its stored task: verified again, refused once the signature expired, then [`run_relay`].
/// `call` sends a peer method to the named computer.
pub fn run_relay_task(
    input: &TaskInput<'_>,
    local_device: Option<&str>,
    sealed: impl Fn(&str, &str) -> bool,
    stopped_message: &str,
    mut call: impl FnMut(&str, &str, &Value) -> Result<Value, (String, String)>,
    cancel_failed: impl Fn(&str),
) -> Result<Value, TaskError> {
    let started = Instant::now();
    let parsed = verify_relay(input.params, input.envelope, local_device, sealed)?;
    let target = input.envelope.target_device.device_id.clone();
    let request = relay_task::quote_of(input.envelope)?.to_string();
    if relay_expired(input.params) {
        return Err(TaskError::new(
            "relay_expired",
            "the phone's signature expired before the request could be sent; ask again".to_string(),
        ));
    }
    run_relay(
        input.ctl,
        &parsed,
        &request,
        started,
        stopped_message,
        |method, body| call(&target, method, body),
        cancel_failed,
    )
}
