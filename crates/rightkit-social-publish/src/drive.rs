//! `publish.run` and what the three drive commands share. [`prepare_drive`] checks the role, the token, the
//! poll interval, the scope, the job and the base URL and builds the [`Drive`]; [`run`] steps the job until it is
//! finished, waiting or `outcome_unknown`. A host passes the drive to `machine::step_once` and
//! `machine::reconcile_once` for `publish.step` and `publish.reconcile`. All three take the host's
//! [`PublishGate`], which is asked again before every write.

use serde_json::Value;

use crate::Fail;
use crate::calendar_time as time;
use crate::http::{self, EndpointSettings};
use crate::jobs::PublishJobStore;
use crate::machine::{self, Drive, MachineStore};
use crate::protocol::{PublishDriveInput, PublishRunOutput};
use crate::queue::PublishGate;
use crate::quota;
use crate::util::{bad, non_empty, not_found, parse_input, require_channel, to_value};

/// The optional `refresh_token` of a drive input (Bluesky). A per-command secret like `token`: never stored.
pub fn refresh_token_of(input: &Value) -> Result<Option<String>, Fail> {
    match input.get("refresh_token") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(t)) if !t.trim().is_empty() && !t.chars().any(char::is_control) => {
            Ok(Some(t.clone()))
        }
        Some(_) => Err(bad(
            "refresh_token must be a non-empty string with no control characters",
        )),
    }
}

/// The job (read once for its platform), the validated base URL, the token check and a client with retries
/// off. Refused by [`PublishJobStore::require_role`] before anything else.
pub fn prepare_drive(
    store: &dyn PublishJobStore,
    endpoints: EndpointSettings,
    input: &PublishDriveInput,
    refresh: Option<String>,
) -> Result<Drive, Fail> {
    store.require_role()?;
    non_empty(&input.token, "token")?;
    if input.token.chars().any(char::is_control) {
        return Err(bad("token must not contain control characters"));
    }
    let now = time::now_secs(input.now.as_deref())?;
    let poll_interval = input.poll_interval_secs.unwrap_or(0);
    if !(0..=3_600).contains(&poll_interval) {
        return Err(bad("poll_interval_secs must be between 0 and 3600"));
    }
    require_channel(store, &input.scope)?;
    let job = store
        .load_job(&input.scope, &input.job_id)?
        .ok_or_else(|| not_found(&input.job_id))?;
    let base = http::base_url(&endpoints, &job.platform, input.base_url.as_deref())?;
    Ok(Drive {
        client: http::client(),
        base,
        token: input.token.clone(),
        now,
        poll_interval,
        refresh,
        access: std::sync::Mutex::new(None),
        endpoints,
        oauth: None,
        rotated_refresh: Default::default(),
    })
}

/// `publish.run`: step until the job is finished, waiting or `outcome_unknown`, bounded by `max_steps`
/// (default 20, at most 100). Pacing applies as for `publish.step` (the job's first write is the only one
/// checked).
pub fn run(
    store: &dyn MachineStore,
    checks: &dyn PublishGate,
    endpoints: EndpointSettings,
    input: Value,
) -> Result<Value, Fail> {
    store.require_role()?;
    let ignore = quota::ignore_pacing(store, &input)?;
    let refresh = refresh_token_of(&input)?;
    let req: PublishDriveInput = parse_input(input, "publish.run")?;
    let max_steps = req.max_steps.unwrap_or(20);
    if !(1..=100).contains(&max_steps) {
        return Err(bad("max_steps must be between 1 and 100"));
    }
    let drive = prepare_drive(store, endpoints, &req, refresh)?;
    let pace = quota::pace_for(store, &req.scope, &req.job_id, drive.now, ignore)?;
    let mut last = machine::step_once(store, checks, &req.scope, &req.job_id, &drive, &pace)?;
    let mut steps = 1;
    let mut calls = last.calls;
    let mut outcomes = vec![last.outcome.clone()];
    while steps < max_steps && !machine::run_should_stop(&last) {
        last = machine::step_once(store, checks, &req.scope, &req.job_id, &drive, &pace)?;
        steps += 1;
        calls += last.calls;
        outcomes.push(last.outcome.clone());
    }
    let stopped = if last.outcome == "not_due" {
        "waiting".to_string()
    } else if machine::run_should_stop(&last) {
        last.job.state.clone()
    } else {
        "max_steps".to_string()
    };
    to_value(&PublishRunOutput {
        job: last.job,
        steps,
        outcomes,
        stopped,
        calls,
    })
}
