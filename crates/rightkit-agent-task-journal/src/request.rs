//! The tools-off question task: its params, the checks before it is accepted and the shape of its
//! result. The host runs the model and holds the switch that turns requests on.

use rightkit_agent_task_contract::act_params::{check_target, plain_model, quote_of};
use rightkit_agent_task_contract::TaskEnvelope;
use rightkit_job_queue::{JobError, JobResult};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::job_error;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestParams {
    pub schema_version: u32,
    pub text: Option<String>,
    pub route: Option<String>,
    pub model: Option<String>,
    pub reply: Option<String>,
}

/// `routes` are the route names the host runs.
pub fn parse_request_params(params: &Value, routes: &[&str]) -> JobResult<RequestParams> {
    let parsed: RequestParams = serde_json::from_value(params.clone())
        .map_err(|e| JobError::bad_input(format!("invalid agent.request params: {e}")))?;
    if parsed.schema_version != 1 {
        return Err(JobError::bad_input(format!(
            "unsupported agent.request params schema version {}",
            parsed.schema_version
        )));
    }
    if let Some(route) = &parsed.route {
        if !routes.contains(&route.as_str()) {
            return Err(JobError::new(
                "unsupported_route",
                format!(
                    "agent.request runs only the {} routes",
                    routes.join(" and ")
                ),
            ));
        }
    }
    if let Some(model) = &parsed.model {
        if !plain_model(model) {
            return Err(JobError::bad_input("model is not a plain model id"));
        }
    }
    if parsed
        .reply
        .as_deref()
        .is_some_and(|r| r != "text" && r != "speech")
    {
        return Err(JobError::bad_input("reply must be \"text\" or \"speech\""));
    }
    Ok(parsed)
}

/// The request must be quoted in the intent, bounded, without context references, and aimed at
/// this device when its id is known.
pub fn check_request(
    params: &Value,
    envelope: &TaskEnvelope,
    local_device: Option<&str>,
    routes: &[&str],
    max_bytes: usize,
) -> JobResult<()> {
    let parsed = parse_request_params(params, routes)?;
    if !envelope.context_refs.is_empty() {
        return Err(JobError::new(
            "unsupported_context",
            "agent.request takes no context references yet",
        ));
    }
    let Some(quote) = quote_of(&envelope.intent.source) else {
        return Err(JobError::new(
            "unsupported_origin",
            "agent.request needs a request quoted in intent.source (direct, delegated or unavailable-pointer)",
        ));
    };
    if parsed.text.is_some() {
        return Err(JobError::bad_input(
            "text is not allowed when intent.source carries a quote: the quote is the request",
        ));
    }
    if quote.trim().is_empty() || quote.len() > max_bytes {
        return Err(JobError::bad_input(format!(
            "the quoted request must be 1 to {max_bytes} bytes"
        )));
    }
    check_target(envelope, local_device).map_err(job_error)
}

/// The task result. `routing` is what [`crate::routes::over_routes`] reported.
pub fn request_result(
    kind: &str,
    routing: &Value,
    model: Option<&str>,
    text: &str,
    usage: Value,
    cost_usd: Value,
    duration_ms: u64,
) -> Value {
    json!({
        "schema_version": 1,
        "kind": kind,
        "route": routing["route"],
        "routes": routing["states"],
        "attempts": routing["attempts"],
        "model": model,
        "text": text,
        "usage": usage,
        "cost_usd": cost_usd,
        "duration_ms": duration_ms,
    })
}

/// The result of a task answered in plain text, with no routing to report.
pub fn text_result(kind: &str, text: &str) -> Value {
    json!({
        "schema_version": 1,
        "kind": kind,
        "text": text,
    })
}

/// The `agent_off` refusal, worded by the host, while its switch is not `on`.
pub fn require_on(on: bool, off: &str) -> JobResult<()> {
    if on {
        Ok(())
    } else {
        Err(JobError::new("agent_off", off))
    }
}

/// Adds what [`crate::routes::over_routes`] reported to a task result.
pub fn with_routing(mut done: Value, routing: &Value) -> Value {
    done["route"] = routing["route"].clone();
    done["routes"] = routing["states"].clone();
    done["attempts"] = routing["attempts"].clone();
    done
}

/// The refusal of one more question from a device that already has `limit` of them queued or running.
pub fn ask_queue_full(limit: usize) -> JobError {
    JobError::new(
        "ask_queue_full",
        format!(
            "this device already has {limit} questions queued or running; wait for one to finish"
        ),
    )
}

/// The checks of a question submitted from a phone, in order: no engine-only fields, the host's switch, the
/// parameters, the envelope, a sender paired by the owner in `registry`, and at least one read tool to answer with.
#[cfg(feature = "link-replay")]
pub fn check_ask(
    params: &Value,
    envelope: &TaskEnvelope,
    local_device: Option<&str>,
    registry: Option<&std::path::Path>,
    require_switch: impl FnOnce() -> JobResult<()>,
    tools_on: impl FnOnce() -> bool,
    no_tools_message: &str,
) -> JobResult<()> {
    use rightkit_agent_task_contract::act_params;
    act_params::check_ask_unstamped(params).map_err(job_error)?;
    require_switch()?;
    act_params::parse_ask_params(params).map_err(job_error)?;
    act_params::check_ask_envelope(envelope, local_device).map_err(job_error)?;
    verify_ask_origin(envelope, registry)?;
    if !tools_on() {
        return Err(JobError::new("no_tools_enabled", no_tools_message));
    }
    Ok(())
}

/// Whether the question comes from a device the owner paired, as `registry` records it.
#[cfg(feature = "link-replay")]
pub fn verify_ask_origin(
    envelope: &TaskEnvelope,
    registry: Option<&std::path::Path>,
) -> JobResult<()> {
    let origin = &envelope.origin;
    rightkit_device_link_core::policy::verify_owner_paired_origin(
        registry,
        origin.kind == rightkit_agent_task_contract::PrincipalKind::PairedDevice,
        &origin.subject,
        origin.connection.as_deref(),
        "agent.ask",
    )
    .map_err(|r| JobError::new(r.code, r.message))
}

#[cfg(test)]
mod switch_and_text_tests {
    use super::*;

    #[test]
    fn a_switched_off_lane_refuses_in_the_hosts_words() {
        assert!(require_on(true, "off").is_ok());
        let refused = require_on(false, "questions are off").expect_err("refused");
        assert_eq!(refused.code, "agent_off");
        assert_eq!(refused.message, "questions are off");
    }

    #[test]
    fn a_text_result_is_versioned_and_names_its_kind() {
        assert_eq!(
            text_result("agent.ask", "hi"),
            json!({ "schema_version": 1, "kind": "agent.ask", "text": "hi" })
        );
    }
}
