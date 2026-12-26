//! The `mock_admin` step: one request to an `/__admin/` path of the scenario's mock, to steer it
//! (a fault, a canned answer) without going through the engine. Platform calls belong to the engine;
//! this step reaches only the mock's admin surface.
//!
//! Fields: `id` (default `mock`), `method` (default `GET`), `path` (must start with `/__admin/`),
//! `body` (a JSON value, sent compact; `${...}` is substituted as in every step), `timeout_s`
//! (default 10). The mock is found, in order, as an in-process mock started by `mock_start` with
//! that `id`, then as the scenario variable `${<id>_url}` (and `${mock_url}` for the default id) that
//! the plugin's setup or a daemon-style step published for a mock it asked the runner to start.
//! Loopback only. Result `{ status, json }`, `json` being the body or null.
use super::{only, required, text};
use crate::http as qa_http;
use crate::scenario::{pv, Ctx};
use crate::util::{err, Error, Result};
use serde_json::{json, Map, Value};
use std::time::Duration;

pub(super) fn run(ctx: &mut Ctx, p: &Map<String, Value>) -> Result<Value> {
    only(
        p,
        "mock_admin",
        &["id", "method", "path", "body", "timeout_s"],
    )?;
    let id = text(p, "id")?.unwrap_or_else(|| "mock".to_string());
    let base = if let Some(m) = ctx.mocks.get(&id) {
        m.base.clone()
    } else {
        let mut keys = vec![format!("{id}_url")];
        if id == "mock" {
            keys.push("mock_url".to_string());
        }
        keys.iter()
            .find_map(|k| ctx.vars.get(k).and_then(Value::as_str).map(str::to_string))
            .ok_or_else(|| {
                Error(format!(
                    "mock_admin needs a running mock `{id}`: start one with mock_start, or have the plugin's setup start it and set `{}`",
                    keys[0]
                ))
            })?
    };
    run_with(port_of(&base)?, p)
}

/// The loopback port of a mock's base URL (`http://127.0.0.1:PORT`, `http://localhost:PORT`).
pub(super) fn port_of(base: &str) -> Result<u16> {
    let rest = base
        .strip_prefix("http://")
        .ok_or_else(|| Error(format!("the mock url {base} is not a plain http URL")))?;
    let authority = rest.split('/').next().unwrap_or("");
    let (host, port) = authority
        .rsplit_once(':')
        .ok_or_else(|| Error(format!("the mock url {base} has no port")))?;
    if host != "127.0.0.1" && host != "localhost" {
        return err(format!("the mock url {base} is not on loopback"));
    }
    port.parse::<u16>()
        .map_err(|_| Error(format!("the mock url {base} has no usable port")))
}

pub(super) fn run_with(port: u16, p: &Map<String, Value>) -> Result<Value> {
    only(
        p,
        "mock_admin",
        &["id", "method", "path", "body", "timeout_s"],
    )?;
    let method = text(p, "method")?.unwrap_or_else(|| "GET".to_string());
    // The method is written into the request line, so it must not carry a space or a line break.
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return err(format!(
            "mock_admin `method` {method} must be upper-case letters"
        ));
    }
    let path = required(p, "mock_admin", "path")?;
    if !path.starts_with("/__admin/")
        || path.contains("..")
        || path.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return err(format!(
            "mock_admin reaches only /__admin/ paths, got {path}: platform calls belong to the engine"
        ));
    }
    let body = pv(p, "body").map(Value::to_string);
    let timeout = pv(p, "timeout_s")
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(|s| Duration::from_secs_f64(s.min(300.0)))
        .unwrap_or(Duration::from_secs(10));
    let response = qa_http::request(
        qa_http::loopback(port),
        &method,
        &path,
        None,
        body.as_deref(),
        timeout,
    )?;
    let parsed = serde_json::from_str::<Value>(response.text().trim()).unwrap_or(Value::Null);
    Ok(json!({ "status": response.status, "json": parsed }))
}

#[cfg(test)]
mod method_tests {
    use super::run_with;
    use serde_json::{json, Map, Value};

    #[test]
    fn a_method_with_a_line_break_is_refused_before_anything_is_sent() {
        let p: Map<String, Value> = json!({
            "method": "GET /__admin/x HTTP/1.1",
            "path": "/__admin/x"
        })
        .as_object()
        .cloned()
        .unwrap_or_default();
        assert!(run_with(9, &p).is_err());
    }
}
