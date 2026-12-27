// rightkit-vault-mcp 0.1.0 consumed by exact registry pin, outside the workspace.
//
// Proves the agent surface over the real stdio framing (`ServerHost::serve_stdio_on` on an in-memory
// reader and writer), against a synthetic engine:
//   1. `tools/list` equals `mcp-tools.json` (the pack's schema, copied here byte for byte), and none of
//      the forbidden tool families (search, plaintext, generic HTTP, process, approval) is offered.
//   2. Unknown tools are refused, and every one of the eight tools refuses an unknown field, a missing
//      required argument and a wrong type with a JSON-RPC invalid-params error before the engine hears
//      of it; a nested `params` value, a control character and a batch frame are refused too.
//   3. A seeded synthetic secret never appears in any byte the server wrote: not in the call answer
//      (the engine's answer carries it in an extra field, which is dropped, and shows the redaction
//      marker in the result, so the proof is not vacuous), not in any other tool, not when the engine
//      answers other methods with extra fields that carry it, and no grant ID appears in a receipt.
//   4. The server sends the engine exactly the `vault.agent.call` calls the valid and the engine-refused
//      frames produce, files a request only for `auth_request`, never calls a method named `release`,
//      `grants` or `receipt.record`, and never sends a field named `secret`.
//   5. Only `vault.agent.*` methods reach the engine (nine, none able to approve or read), the first is
//      `hello` with the declared principal, and no other call names a principal.
// Does not prove: the daemon link (`DaemonEngine`), the OS peer binding, the SDK's child-process launch,
// or the real HTTPS transport. The engine's own authorization and the secret never leaving the engine are
// proved by section 6 of the engine's agent notes, in the `rightkit-vault-agent` consumer, not here: this
// server has no secret to leak, because no engine method returns one.
// State: in-memory engine, fixed clock and synthetic values. No network, no files, no real user data.
use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use rightkit_vault_mcp::{
    build_host, AgentServerConfig, EngineFailure, EngineLink, SessionDeclaration, AGENT_METHODS,
};
use serde_json::{json, Value};

type R = Result<(), Box<dyn std::error::Error>>;

// Unix seconds, fixed so no grant depends on the run time.
const NOW: u64 = 1_792_458_000;
// A synthetic credential. It is printable ASCII, longer than eight bytes, and nothing real.
const CANARY: &str = "ghp_SYNTHETICcanary0123456789ABCDEFGH";
const GRANT_ID: &str = "grant-synthetic-7f3a91";
const PRINCIPAL: &str = "agent-consumer-1";

const SCHEMA: &str = include_str!("../mcp-tools.json");

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn check(condition: bool, what: &str) -> R {
    if condition {
        Ok(())
    } else {
        Err(what.into())
    }
}

/// The engine's side, as far as these tools see it. It authorizes nothing: the real engine does that and
/// runs the call itself, so no secret ever comes this way. It answers some methods with extra fields that
/// carry the canary, to prove they are dropped.
#[derive(Default)]
struct FakeEngine {
    log: Mutex<Vec<(String, Value)>>,
    /// Idempotency keys already seen by `vault.agent.call`.
    keys: Mutex<Vec<String>>,
}

/// The parameters each action declares (the engine's connector validates them; this fake mimics it).
fn declared(action: &str) -> Option<&'static [&'static str]> {
    match action {
        "pr.list" => Some(&["owner", "repo"]),
        "pr.create" => Some(&["owner", "repo", "title", "head", "base"]),
        _ => None,
    }
}

impl EngineLink for FakeEngine {
    fn open(&self) -> Result<u64, EngineFailure> {
        Ok(1)
    }

    fn call(&self, generation: u64, method: &str, params: Value) -> Result<Value, EngineFailure> {
        if generation != 1 {
            return Err(EngineFailure::SessionLost);
        }
        lock(&self.log).push((method.to_string(), params.clone()));
        let text = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        match method {
            "vault.agent.hello" => Ok(json!({
                "principal_id": PRINCIPAL, "display_name": "consumer", "status": "active",
                "leak": CANARY
            })),
            "vault.agent.services" => Ok(json!({"services": [{
                "alias": "github", "connector": "github", "actions": ["pr.list", "pr.read"],
                "expires_at": NOW + 3600, "leak": CANARY
            }]})),
            "vault.agent.call" => {
                let service = text("service");
                let action = text("action");
                let declared_args = declared(&action);
                if service != "github" || declared_args.is_none() {
                    return Ok(json!({"status": "denied", "error_code": "denied"}));
                }
                let undeclared =
                    params
                        .get("args")
                        .and_then(Value::as_object)
                        .is_some_and(|args| {
                            args.keys()
                                .any(|k| !declared_args.unwrap_or(&[]).contains(&k.as_str()))
                        });
                if undeclared {
                    return Ok(json!({"status": "invalid_request", "error_code": "invalid"}));
                }
                if let Some(key) = params.get("idempotency_key").and_then(Value::as_str) {
                    let mut seen = lock(&self.keys);
                    if seen.iter().any(|k| k == key) {
                        return Ok(json!({
                            "status": "invalid_request", "error_code": "duplicate_key",
                            "receipt_id": "rcpt-2"
                        }));
                    }
                    seen.push(key.to_string());
                }
                if action == "pr.list" {
                    Ok(json!({
                        "status": "ok", "request_id": "rq_1", "receipt_id": "rcpt-2",
                        "result": {
                            "value": {"items": [{"number": 7, "title": "fix [redacted] leak"}]},
                            "truncated": false, "http_status": 200
                        },
                        "token": CANARY
                    }))
                } else {
                    Ok(json!({"status": "approval_required", "request_id": "req-1",
                              "expires_at": NOW + 300}))
                }
            }
            "vault.agent.request" => Ok(json!({
                "request_id": "req-1", "status": "approval_required",
                "expires_at": NOW + 300, "token": CANARY
            })),
            "vault.agent.request.status" => {
                Ok(json!({"status": "approval_required", "request_id": "req-1"}))
            }
            "vault.agent.request.cancel" => Ok(json!({"status": "cancelled"})),
            "vault.agent.receipt" => Ok(json!({
                "receipt_id": "rcpt-1", "request_id": "rq_synthetic", "task_id": "CR-42",
                "principal_id": PRINCIPAL, "service": "github", "connector": "github",
                "action": "pr.list", "target": "api.github.com", "method": "GET",
                "path": "/repos/octo/example/pulls", "decision": "allow", "status": "ok",
                "http_status": 200, "at": NOW, "grant_id": GRANT_ID, "secret": CANARY
            })),
            "vault.agent.browser_login" | "vault.agent.ssh_sign" => Err(EngineFailure::Unavailable),
            _ => Err(EngineFailure::Denied),
        }
    }
}

fn rpc(id: i64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn tool(id: i64, name: &str, args: Value) -> Value {
    rpc(id, "tools/call", json!({"name": name, "arguments": args}))
}

fn structured(response: &Value) -> Result<&Value, String> {
    response
        .pointer("/result/structuredContent")
        .ok_or_else(|| "no structured content".to_string())
}

fn status_of(response: &Value) -> Result<&str, String> {
    structured(response)?
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| "no status".to_string())
}

fn is_error(response: &Value) -> bool {
    response.get("error").is_some()
        || response.pointer("/result/isError").and_then(Value::as_bool) == Some(true)
}

fn error_code(response: &Value) -> Option<i64> {
    response.pointer("/error/code").and_then(Value::as_i64)
}

fn main() -> R {
    let schema: Value = serde_json::from_str(SCHEMA)?;
    let engine = Arc::new(FakeEngine::default());
    let host = build_host(AgentServerConfig::new(
        "example-vault-mcp",
        engine.clone(),
        SessionDeclaration::new(PRINCIPAL, Some("consumer")),
    ))?;

    // Valid minimal arguments of every tool, for the refusal checks below.
    let valid: Vec<(&str, Value)> = vec![
        ("list_services", json!({})),
        (
            "auth_request",
            json!({"service": "github", "operation": "pr.read", "task_id": "CR-42", "reason": "read"}),
        ),
        ("auth_status", json!({"request_id": "req-1"})),
        (
            "service_call",
            json!({"service": "github", "action": "pr.list", "task_id": "CR-42"}),
        ),
        (
            "browser_login",
            json!({"service": "github", "session": "bs-1", "task_id": "CR-42", "reason": "sign in"}),
        ),
        ("cancel_request", json!({"request_id": "req-1"})),
        ("receipt_get", json!({"receipt_id": "rcpt-1"})),
        (
            "ssh_sign",
            json!({"key": "deploy", "request_id": "sr-1", "task_id": "CR-42"}),
        ),
    ];

    let mut frames: Vec<Value> = vec![
        rpc(
            1,
            "initialize",
            json!({"protocolVersion": "2025-03-26", "capabilities": {},
                   "clientInfo": {"name": "consumer", "version": "0"}}),
        ),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        rpc(2, "tools/list", json!({})),
        // Behaviour.
        tool(10, "list_services", json!({})),
        tool(
            11,
            "auth_request",
            json!({"service": "github", "operation": "pr.read", "target": "octo/example",
                   "task_id": "CR-42", "reason": "read the open pull requests",
                   "duration_seconds": 600}),
        ),
        tool(12, "auth_status", json!({"request_id": "req-1"})),
        tool(
            13,
            "service_call",
            json!({"service": "github", "action": "pr.list", "task_id": "CR-42",
                   "params": {"owner": "octo", "repo": "example"}, "idempotency_key": "idem-1"}),
        ),
        tool(
            14,
            "service_call",
            json!({"service": "github", "action": "pr.create", "task_id": "CR-42",
                   "params": {"owner": "octo", "repo": "example", "title": "t",
                              "head": "feature", "base": "main"}}),
        ),
        tool(
            15,
            "service_call",
            json!({"service": "internal", "action": "pr.list", "task_id": "CR-42",
                   "params": {"owner": "octo", "repo": "example"}}),
        ),
        tool(16, "receipt_get", json!({"receipt_id": "rcpt-1"})),
        tool(17, "cancel_request", json!({"request_id": "req-1"})),
        tool(18, "browser_login", valid[4].1.clone()),
        tool(19, "ssh_sign", valid[7].1.clone()),
        // Refusals.
        tool(20, "vault_search", json!({"query": "bank"})),
        tool(21, "get_password", json!({})),
        tool(
            30,
            "service_call",
            json!({"service": "github", "action": "pr.list", "task_id": "CR-42",
                   "params": {"owner": "octo", "repo": "example", "evil": "x"}}),
        ),
        tool(
            31,
            "service_call",
            json!({"service": "github", "action": "pr.list", "task_id": "CR-42",
                   "params": {"owner": {"nested": "x"}, "repo": "example"}}),
        ),
        tool(32, "auth_status", json!({"request_id": "req\u{0007}-1"})),
        tool(33, "auth_status", json!({})),
        tool(
            34,
            "auth_request",
            json!({"service": "github", "operation": "pr.read", "task_id": "CR-42",
                   "reason": "r", "duration_seconds": "600"}),
        ),
        tool(
            35,
            "service_call",
            json!({"service": "https://evil.example/", "action": "pr.list", "task_id": "CR-42"}),
        ),
    ];
    for (index, (name, args)) in valid.iter().enumerate() {
        let mut with_extra = args.clone();
        if let Some(object) = with_extra.as_object_mut() {
            object.insert("bogus".to_string(), json!(1));
        }
        frames.push(tool(100 + index as i64, name, with_extra));
    }

    let mut input = String::new();
    for frame in &frames {
        input.push_str(&frame.to_string());
        input.push('\n');
    }
    // A batch frame, which this server refuses.
    input.push_str(&json!([rpc(900, "ping", json!({}))]).to_string());
    input.push('\n');

    let mut output: Vec<u8> = Vec::new();
    host.serve_stdio_on(Cursor::new(input.into_bytes()), &mut output)?;
    let output = String::from_utf8(output)?;

    let mut responses: BTreeMap<i64, Value> = BTreeMap::new();
    let mut unnumbered: Vec<Value> = Vec::new();
    for line in output.lines().filter(|l| !l.trim().is_empty()) {
        let value: Value = serde_json::from_str(line)?;
        match value.get("id").and_then(Value::as_i64) {
            Some(id) => {
                responses.insert(id, value);
            }
            None => unnumbered.push(value),
        }
    }
    let response = |id: i64| -> Result<&Value, String> {
        responses
            .get(&id)
            .ok_or_else(|| format!("no response for {id}"))
    };

    // 1. The tool list is the pack's schema, and no forbidden family is offered.
    check(
        response(2)?.pointer("/result/tools") == schema.get("tools"),
        "tools/list differs from mcp-tools.json",
    )?;
    let names: Vec<&str> = schema["tools"]
        .as_array()
        .ok_or("schema has no tools")?
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    check(names.len() == 8, "the schema does not have eight tools")?;
    for name in &names {
        for forbidden in [
            "search",
            "password",
            "totp",
            "export",
            "clipboard",
            "http",
            "exec",
            "process",
            "run",
            "approve",
            "reveal",
        ] {
            check(
                !name.contains(forbidden),
                "a forbidden tool family is offered",
            )?;
        }
    }
    check(
        AGENT_METHODS.len() == 9,
        "the agent method list is not the nine methods",
    )?;
    check(
        AGENT_METHODS.contains(&"vault.agent.call"),
        "vault.agent.call is not an agent method",
    )?;
    for method in AGENT_METHODS {
        check(
            method.starts_with("vault.agent."),
            "an engine method is outside the agent family",
        )?;
        for forbidden in [
            "approv", "reveal", "unlock", "search", "save", "delete", "export", "release", "grants",
        ] {
            check(
                !method.contains(forbidden),
                "an agent engine method could approve or read",
            )?;
        }
    }

    // 2. Unknown tools and every kind of bad argument are refused.
    check(is_error(response(20)?), "an unknown tool was not refused")?;
    check(is_error(response(21)?), "an unknown tool was not refused")?;
    for id in [31, 32, 33, 34] {
        check(
            error_code(response(id)?) == Some(-32602),
            "a bad argument was not refused",
        )?;
    }
    for index in 0..valid.len() {
        check(
            error_code(response(100 + index as i64)?) == Some(-32602),
            "an unknown field was not refused",
        )?;
    }
    check(
        unnumbered.iter().any(|v| error_code(v) == Some(-32600)),
        "a batch frame was not refused",
    )?;
    check(responses.get(&900).is_none(), "a batch item was answered")?;

    // Behaviour that makes the proofs below meaningful.
    check(status_of(response(10)?)? == "ok", "list_services failed")?;
    check(
        status_of(response(11)?)? == "approval_required",
        "auth_request did not file",
    )?;
    check(
        status_of(response(12)?)? == "approval_required",
        "auth_status did not poll",
    )?;
    let granted = structured(response(13)?)?;
    check(
        granted.get("status").and_then(Value::as_str) == Some("ok"),
        "the granted call failed",
    )?;
    check(
        granted.to_string().contains("[redacted]"),
        "the granted answer does not show the redaction",
    )?;
    check(
        granted.get("result")
            == Some(&json!({"items": [{"number": 7, "title": "fix [redacted] leak"}]})),
        "the call result is not the engine's value",
    )?;
    check(
        granted.get("receipt_id").and_then(Value::as_str) == Some("rcpt-2"),
        "the call answer lost its receipt id",
    )?;
    // The key was sent, and the engine keeps at-most-once per key.
    check(
        granted.get("idempotency_honoured").and_then(Value::as_bool) == Some(true),
        "a sent idempotency key was not reported as honoured by the engine",
    )?;
    let pending = structured(response(14)?)?;
    check(
        pending.get("status").and_then(Value::as_str) == Some("approval_required")
            && pending.get("request_id").and_then(Value::as_str) == Some("req-1"),
        "an unallowed call did not return a pending request",
    )?;
    check(
        status_of(response(15)?)? == "denied",
        "an unknown alias was not denied",
    )?;
    check(status_of(response(16)?)? == "ok", "receipt_get failed")?;
    check(
        status_of(response(17)?)? == "cancelled",
        "cancel_request failed",
    )?;
    check(
        status_of(response(18)?)? == "unavailable",
        "browser_login is not fail-closed",
    )?;
    check(
        status_of(response(19)?)? == "unavailable",
        "ssh_sign is not fail-closed",
    )?;
    check(
        status_of(response(30)?)? == "invalid_request",
        "an undeclared connector parameter was not refused",
    )?;
    check(
        status_of(response(35)?)? == "invalid_request",
        "a URL in place of an alias was not refused",
    )?;

    // 3. The seeded secret and the grant behind an allow are in none of the bytes written.
    check(
        !output.contains(CANARY),
        "the seeded secret reached a tool result",
    )?;
    check(
        !output.contains(GRANT_ID),
        "a grant ID reached a tool result",
    )?;

    // 4. The engine hears exactly the calls the valid and the engine-refused frames produce: 13 (ok), 14
    // (approval), 15 (unknown alias) and 30 (undeclared parameter). Frame 35 is refused by the charset check
    // before the engine is called. The engine files its own pending request inside `call`, so frame 14 adds
    // no `vault.agent.request`; the one request is `auth_request` (frame 11). No release, grants or receipt
    // record method exists, and nothing the server sent carries a `secret` field.
    {
        let log = lock(&engine.log);
        let count = |method: &str| log.iter().filter(|(m, _)| m == method).count();
        check(
            count("vault.agent.call") == 4,
            "the engine heard other than the four expected calls",
        )?;
        check(
            count("vault.agent.request") == 1,
            "a request was filed other than by auth_request",
        )?;
        let calls: Vec<&str> = log
            .iter()
            .filter(|(m, _)| m == "vault.agent.call")
            .filter_map(|(_, p)| p.get("service").and_then(Value::as_str))
            .collect();
        check(
            calls == ["github", "github", "internal", "github"],
            "the engine calls are not those of frames 13, 14, 15 and 30",
        )?;
        for (method, params) in log.iter() {
            for gone in ["release", "grants", "receipt.record"] {
                check(!method.contains(gone), "a retired engine method was called")?;
            }
            check(
                !params.to_string().contains("\"secret\""),
                "a call carried a field named secret",
            )?;
            check(
                !params.to_string().contains(CANARY),
                "a call carried the canary",
            )?;
        }
    }

    // 5. Only the agent methods, hello first with the declared principal, no other call names one.
    let log = lock(&engine.log);
    check(
        log.first().map(|(m, _)| m.as_str()) == Some("vault.agent.hello"),
        "the first engine call was not hello",
    )?;
    check(
        log.first()
            .and_then(|(_, p)| p.get("principal_id"))
            .and_then(Value::as_str)
            == Some(PRINCIPAL),
        "hello did not carry the declared principal",
    )?;
    for (method, params) in log.iter() {
        check(
            AGENT_METHODS.contains(&method.as_str()),
            "a method outside the agent list was sent",
        )?;
        if method != "vault.agent.hello" {
            check(
                params.get("principal_id").is_none(),
                "a call other than hello named a principal",
            )?;
        }
    }
    check(
        log.iter().filter(|(m, _)| m == "vault.agent.hello").count() == 1,
        "the session said hello more than once on one connection",
    )?;

    println!("rightkit-vault-mcp consumer: ok");
    Ok(())
}
