//! Forwards a verified relay task to the computer it targets and follows it to its end. The host
//! verifies the task first and reaches the other computer through its own link.

use std::time::Instant;

use rightkit_agent_task_contract::relay_task::{
    finish, follow_query, forward_body, permanent, RelayParams, BEAT_EVERY, FOLLOW_MAX, LOST_AFTER,
    POLL,
};
use serde_json::Value;

use crate::{RunCtl, RunState, TaskError};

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
