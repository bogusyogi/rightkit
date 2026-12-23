//! The tools-off question task: its params, the checks before it is accepted and the shape of its
//! result. The host runs the model and holds the switch that turns requests on.

use rightkit_agent_task_contract::act_params::{plain_model, quote_of};
use rightkit_agent_task_contract::TaskEnvelope;
use rightkit_job_queue::{JobError, JobResult};
use serde::Deserialize;
use serde_json::{json, Value};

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
    if let Some(local) = local_device {
        if local != envelope.target_device.device_id {
            return Err(JobError::new(
                "not_this_device",
                "the task names another device; it never runs here",
            ));
        }
    }
    Ok(())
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
