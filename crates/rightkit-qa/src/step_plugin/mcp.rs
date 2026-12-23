use super::link::Link;
use super::params::{budget, str_of, Params};
use super::Product;
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

const DEFAULT_S: u64 = 30;
const PROTOCOL_VERSION: &str = "2025-06-18";

fn send(link: &mut Link, child: &str, message: &Value) -> Result<(), String> {
    link.write(child, &format!("{message}\n")).map(|_| ())
}

/// What one `mcp` step sends after the handshake.
#[derive(Debug, PartialEq, Eq)]
pub enum McpRequest<'a> {
    /// A request the step writes: `method`, with `params`.
    Method(&'a str),
    /// `line`, sent as it is, so a journey can send what is not a request.
    Line(&'a str),
}

/// The step's `method` or `line`; exactly one of them.
pub fn mcp_request(p: &Params) -> Result<McpRequest<'_>, String> {
    let given = |key| str_of(p, key).filter(|s| !s.is_empty());
    match (given("method"), given("line")) {
        (Some(method), None) => Ok(McpRequest::Method(method)),
        (None, Some(line)) => Ok(McpRequest::Line(line)),
        (None, None) => Err("the step needs the string `method` or `line`".to_string()),
        (Some(_), Some(_)) => Err("the step takes `method` or `line`, not both".to_string()),
    }
}

/// The next line on the child's stdout that is not blank, as JSON.
fn message(link: &mut Link, child: &str, what: &str, deadline: Instant) -> Result<Value, String> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!("the gateway did not answer {what} in time"));
        }
        let ms = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
        let read = link.read(child, "line", ms)?;
        if read.get("timed_out").and_then(Value::as_bool) == Some(true) {
            return Err(format!("the gateway did not answer {what} in time"));
        }
        let text = read.get("text").and_then(Value::as_str).unwrap_or("");
        if text.trim().is_empty() {
            if read.get("eof").and_then(Value::as_bool) == Some(true) {
                return Err("the gateway closed its stdout before answering".to_string());
            }
            continue;
        }
        return serde_json::from_str::<Value>(text)
            .map_err(|_| "the gateway wrote a line that is not JSON on stdout".to_string());
    }
}

fn response(link: &mut Link, child: &str, id: u64, deadline: Instant) -> Result<Value, String> {
    let what = format!("request {id}");
    loop {
        let message = message(link, child, &what, deadline)?;
        if message.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        if let Some(error) = message.get("error") {
            return Err(format!(
                "the gateway answered request {id} with an error: {error}"
            ));
        }
        return Ok(message.get("result").cloned().unwrap_or(Value::Null));
    }
}

fn converse(
    product: &Product,
    link: &mut Link,
    child: &str,
    request: &McpRequest<'_>,
    params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let deadline = Instant::now() + timeout;
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": product.plugin, "version": product.version},
        },
    });
    send(link, child, &initialize)?;
    let initialized = response(link, child, 1, deadline)?;
    if *request == McpRequest::Method("initialize") {
        return Ok(initialized);
    }
    send(
        link,
        child,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )?;
    match request {
        McpRequest::Method(method) => {
            send(
                link,
                child,
                &json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params}),
            )?;
            response(link, child, 2, deadline)
        }
        McpRequest::Line(line) => {
            link.write(child, &format!("{line}\n"))?;
            message(link, child, "the line", deadline)
        }
    }
}

/// One MCP request to `program` over stdio, after the handshake. With `method` the answer is that
/// request's `result`; with `line` it is the whole next message.
pub fn mcp(
    product: &Product,
    link: &mut Link,
    program: &Path,
    p: &Params,
) -> Result<Value, String> {
    let request = mcp_request(p)?;
    let params = p.get("params").cloned().unwrap_or_else(|| json!({}));
    let began = Instant::now();
    let child = link.start(
        &program.to_string_lossy(),
        &[],
        true,
        &format!("{}-mcp", product.process),
    )?;
    let outcome = converse(
        product,
        link,
        &child.id,
        &request,
        params,
        budget(p, DEFAULT_S),
    );
    if let Err(why) = link.close_stdin(&child.id) {
        eprintln!("qa steps: could not close the gateway's input: {why}");
    }
    let stopped = link
        .wait(&child.id, 5_000)
        .ok()
        .and_then(|v| v.get("exited").and_then(Value::as_bool))
        .unwrap_or(false);
    if !stopped {
        if let Err(why) = link.kill(&child.id) {
            eprintln!("qa steps: could not stop the gateway: {why}");
        }
    }
    let result = outcome?;
    let elapsed_ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(json!({"result": result, "elapsed_ms": elapsed_ms}))
}
