//! A request the owner answers: filed with the engine, then polled until it is settled.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::engine::Failure;
use crate::out;

/// How long one wait call asks the engine to hold.
pub const WAIT_CALL_MS: u64 = 15_000;

/// The id in the engine's answer to a submit; `missing` says what was not returned.
pub fn id_of(submitted: &Value, missing: &str) -> Result<String, Failure> {
    submitted
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| Failure::Unknown(missing.to_string()))
}

/// Takes a filed request back; a failure is reported and the request expires on its own.
pub fn withdraw(id: &str, call: &impl Fn(Value) -> Result<Value, Failure>) {
    if let Err(failure) = call(json!({ "op": "withdraw", "id": id })) {
        eprintln!("could not withdraw request {id}; it expires on its own: {failure:?}");
    }
}

/// Polls request `id` with `{"op": "wait"}` until `settled` accepts an answer. After `give_up`
/// the request is withdrawn and `gave_up` is returned. A failed wait that was not a refusal
/// withdraws it too, so it cannot be approved after the asker has gone.
pub fn await_answer(
    id: &str,
    give_up: Duration,
    gave_up: Failure,
    settled: impl Fn(&Value) -> bool,
    call: impl Fn(Value) -> Result<Value, Failure>,
) -> Result<Value, Failure> {
    let started = Instant::now();
    loop {
        if started.elapsed() >= give_up {
            withdraw(id, &call);
            return Err(gave_up);
        }
        match call(json!({ "op": "wait", "id": id, "waitMs": WAIT_CALL_MS })) {
            Ok(answer) if settled(&answer) => return Ok(answer),
            Ok(_) => {}
            Err(failure) => {
                if !matches!(failure, Failure::Refused { .. }) {
                    withdraw(id, &call);
                }
                return Err(failure);
            }
        }
    }
}

/// Where an owner's answer stands after polling.
#[derive(Debug)]
pub enum Polled {
    /// The answer's `state` is no longer `pending`.
    Settled(Option<String>, Value),
    /// Still `pending` after the whole wait.
    TimedOut,
}

/// Polls `ask` while its answer's `state` is `pending`, for at most `wait`. With `pause_first`
/// the pause comes before the first call.
pub fn poll_pending<E>(
    wait: Duration,
    pause: Duration,
    pause_first: bool,
    mut ask: impl FnMut() -> Result<Value, E>,
) -> Result<Polled, E> {
    let deadline = Instant::now() + wait;
    let rest = || {
        rightkit_wait::named("the owner to answer").settle(pause);
    };
    loop {
        if pause_first {
            rest();
        }
        let answer = ask()?;
        let state = answer["state"].as_str().map(str::to_string);
        if state.as_deref() != Some("pending") {
            return Ok(Polled::Settled(state, answer));
        }
        if Instant::now() >= deadline {
            return Ok(Polled::TimedOut);
        }
        if !pause_first {
            rest();
        }
    }
}

/// The notes printed beside a finished command.
#[derive(Clone, Copy, Debug)]
pub struct CommandNotes<'a> {
    pub cut: &'a str,
    pub stopped: &'a str,
}

/// Prints a finished command's answer (`exitCode`, `stdout`, `stderr`, `truncated`, `timedOut`);
/// true when it exited 0 within its time.
pub fn print_command(
    program: &str,
    id: &str,
    answer: &Value,
    machine: bool,
    notes: CommandNotes<'_>,
) -> bool {
    let exit_code = answer.get("exitCode").and_then(Value::as_i64);
    let timed_out = answer.get("timedOut").and_then(Value::as_bool) == Some(true);
    if machine {
        let receipt = json!({
            "id": id,
            "exitCode": exit_code,
            "stdout": answer.get("stdout"),
            "stderr": answer.get("stderr"),
            "truncated": answer.get("truncated"),
            "timedOut": timed_out,
        });
        out::write(program, format_args!("{receipt}"), true);
    } else {
        let text = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or("");
        out::write(program, format_args!("{}", text("stdout")), false);
        eprint!("{}", text("stderr"));
        if answer.get("truncated").and_then(Value::as_bool) == Some(true) {
            eprintln!("{}", notes.cut);
        }
        if timed_out {
            eprintln!("{}", notes.stopped);
        }
        match exit_code {
            Some(code) => out::write(program, format_args!("exit code: {code}"), true),
            None => out::write(
                program,
                format_args!("exit code: none (ended on a signal)"),
                true,
            ),
        }
    }
    exit_code == Some(0) && !timed_out
}

/// Asks every time `ask` returns until the answer is `settled` or `give_up` has passed. `ask`
/// does its own waiting. `Ok(None)` is giving up.
pub fn wait_until(
    give_up: Duration,
    settled: impl Fn(&Value) -> bool,
    mut ask: impl FnMut() -> Result<Value, Failure>,
) -> Result<Option<Value>, Failure> {
    let started = Instant::now();
    loop {
        if started.elapsed() >= give_up {
            return Ok(None);
        }
        let answer = ask()?;
        if settled(&answer) {
            return Ok(Some(answer));
        }
    }
}

/// How long a job is followed and which failures are waited out.
#[derive(Clone, Debug)]
pub struct FollowRules<'a> {
    pub give_up: Duration,
    /// Reported after `give_up`, once the job is withdrawn.
    pub gave_up: Failure,
    /// How long transient failures are waited out after the last answer.
    pub reconnect: Duration,
    pub retry: Duration,
    /// Refusal codes that are transient, as an unreachable engine is.
    pub transient: &'a [&'a str],
}

/// What happens while a job is followed.
#[derive(Debug)]
pub enum JobStep<'a> {
    /// The far side stopped answering; said once per gap.
    Reconnecting,
    Output {
        stdout: &'a str,
        stderr: &'a str,
    },
}

/// How following a job ended.
#[derive(Debug)]
pub enum Followed {
    /// The last answer, in state `finished`.
    Finished(Value),
    /// The job itself was refused.
    Refused(Failure),
    /// The waiting failed.
    Failed(Failure),
    /// `step` returned false.
    Stopped,
}

/// Follows job `id` through `call(op, params)` with the ops `wait` and `withdraw`, handing each
/// new piece of output to `step`.
pub fn follow_job(
    id: &str,
    rules: &FollowRules<'_>,
    call: impl Fn(&str, Value) -> Result<Value, Failure>,
    mut step: impl FnMut(JobStep<'_>) -> bool,
) -> Followed {
    let (mut out_at, mut err_at) = (0u64, 0u64);
    let started = Instant::now();
    let mut last_seen = Instant::now();
    let mut reconnecting = false;
    loop {
        if started.elapsed() >= rules.give_up {
            if let Err(failure) = call("withdraw", json!({ "id": id })) {
                eprintln!("could not withdraw job {id}; it stops on its own: {failure:?}");
            }
            return Followed::Failed(rules.gave_up.clone());
        }
        let answer = match call(
            "wait",
            json!({ "id": id, "outOffset": out_at, "errOffset": err_at, "waitMs": WAIT_CALL_MS }),
        ) {
            Ok(answer) => {
                last_seen = Instant::now();
                answer
            }
            Err(failure) => {
                let transient = match &failure {
                    Failure::Refused { code, .. } => rules.transient.contains(&code.as_str()),
                    Failure::Unreachable(_) => true,
                    Failure::Unknown(_) => false,
                };
                if transient && last_seen.elapsed() < rules.reconnect {
                    if !reconnecting && !step(JobStep::Reconnecting) {
                        return Followed::Stopped;
                    }
                    reconnecting = true;
                    rightkit_wait::named("the job's computer to answer again").settle(rules.retry);
                    continue;
                }
                return Followed::Failed(failure);
            }
        };
        reconnecting = false;
        let text = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or("");
        if !step(JobStep::Output {
            stdout: text("stdout"),
            stderr: text("stderr"),
        }) {
            return Followed::Stopped;
        }
        out_at = answer["outOffset"].as_u64().unwrap_or(out_at);
        err_at = answer["errOffset"].as_u64().unwrap_or(err_at);
        match answer["state"].as_str() {
            Some("finished") => return Followed::Finished(answer),
            Some("refused") => {
                return Followed::Refused(Failure::Refused {
                    code: text("code").to_string(),
                    message: text("message").to_string(),
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_lost_wait_withdraws_and_a_refused_one_does_not() {
        for (failure, calls) in [
            (Failure::Unknown("x".into()), 2),
            (
                Failure::Refused {
                    code: "denied".into(),
                    message: "no".into(),
                },
                1,
            ),
        ] {
            let seen = RefCell::new(Vec::new());
            let ended = await_answer(
                "r1",
                Duration::from_secs(60),
                Failure::Unknown("late".into()),
                |_| true,
                |params| {
                    seen.borrow_mut().push(params["op"].clone());
                    Err(failure.clone())
                },
            );
            assert!(ended.is_err());
            assert_eq!(seen.borrow().len(), calls);
        }
    }

    #[test]
    fn a_pending_answer_times_out_and_a_settled_one_returns() {
        let pending = || Ok::<_, ()>(json!({ "state": "pending" }));
        let ended = poll_pending(Duration::ZERO, Duration::ZERO, false, pending);
        assert!(matches!(ended, Ok(Polled::TimedOut)));
        let done = || Ok::<_, ()>(json!({ "state": "approved" }));
        let ended = poll_pending(Duration::ZERO, Duration::ZERO, false, done);
        assert!(matches!(ended, Ok(Polled::Settled(Some(s), _)) if s == "approved"));
    }
}
