//! The server's frames, over a stand-in engine at the [`EngineLink`] seam. Made-up data only.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rightkit_vault_agent::wire::{verify, AgentKey, AUTH};
use rightkit_vault_mcp::{
    build_host, pinned_hash, AgentServer, AgentServerConfig, EngineFailure, EngineLink,
    SessionDeclaration, DEFINITION_HASH_KEY, MAX_FRAME_BYTES, MODERN_VERSION, TOOL_NAMES,
};
use serde_json::{json, Value};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[derive(Default)]
struct Engine {
    /// The challenge of the next hello; `None` is a host that asks for no signature.
    challenges: Mutex<Vec<String>>,
    generation: AtomicU64,
    calls: Mutex<Vec<(String, Value)>>,
    /// What the next call after hello answers, when a test sets it.
    answer: Mutex<Option<Result<Value, EngineFailure>>>,
}

impl Engine {
    fn asking(challenges: &[&str]) -> Arc<Engine> {
        Arc::new(Engine {
            challenges: Mutex::new(challenges.iter().rev().map(|c| c.to_string()).collect()),
            ..Engine::default()
        })
    }

    fn calls(&self) -> Vec<(String, Value)> {
        self.calls.lock().map(|c| c.clone()).unwrap_or_default()
    }
}

impl EngineLink for Engine {
    fn open(&self) -> Result<u64, EngineFailure> {
        Ok(self.generation.load(Ordering::SeqCst))
    }

    fn call(&self, _generation: u64, method: &str, params: Value) -> Result<Value, EngineFailure> {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push((method.to_string(), params.clone()));
        }
        if method != "vault.agent.hello" {
            if let Some(answer) = self.answer.lock().ok().and_then(|mut a| a.take()) {
                return answer;
            }
        }
        Ok(match method {
            "vault.agent.hello" => {
                let mut hello = json!({ "principal_id": "ag_test", "status": "active" });
                if let Some(challenge) = self.challenges.lock().ok().and_then(|mut c| c.pop()) {
                    hello["challenge"] = json!(challenge);
                }
                hello
            }
            "vault.agent.services" => json!({ "services": [] }),
            _ => json!({ "status": "approval_required", "request_id": "rq_1" }),
        })
    }
}

fn server(
    engine: Arc<Engine>,
    key: Option<Arc<AgentKey>>,
) -> Result<AgentServer, Box<dyn std::error::Error>> {
    let mut config = AgentServerConfig::new(
        "tv-vault-mcp",
        engine,
        SessionDeclaration::new("ag_test", None),
    );
    if let Some(key) = key {
        config = config.with_key(key);
    }
    Ok(build_host(config)?)
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": name, "arguments": arguments } })
}

fn modern(id: u64, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
        "io.modelcontextprotocol/clientCapabilities": { "elicitation": { "form": {}, "url": {} } },
    });
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn auth_request() -> Value {
    json!({ "service": "github", "operation": "pr.read", "task_id": "t1", "reason": "a test" })
}

#[test]
fn every_call_after_hello_is_signed_with_a_rising_seq() -> TestResult {
    let key = Arc::new(AgentKey::generate()?);
    let engine = Engine::asking(&["challenge-one"]);
    let server = server(engine.clone(), Some(key.clone()))?;
    server.dispatch(&call(1, "list_services", json!({})));
    server.dispatch(&call(2, "auth_request", auth_request()));
    let calls = engine.calls();
    assert_eq!(calls.len(), 3);
    assert!(calls[0].1.get(AUTH).is_none(), "hello is not signed");
    for (n, (method, params)) in calls.iter().skip(1).enumerate() {
        assert_eq!(
            verify(
                &key.public_key(),
                "ag_test",
                "challenge-one",
                method,
                params
            ),
            Some(n as u64 + 1),
            "{method}"
        );
    }
    Ok(())
}

#[test]
fn a_new_connection_signs_its_own_challenge_from_one() -> TestResult {
    let key = Arc::new(AgentKey::generate()?);
    let engine = Engine::asking(&["first", "second"]);
    let server = server(engine.clone(), Some(key.clone()))?;
    server.dispatch(&call(1, "list_services", json!({})));
    engine.generation.fetch_add(1, Ordering::SeqCst);
    server.dispatch(&call(2, "list_services", json!({})));
    let calls = engine.calls();
    let (method, params) = calls.last().ok_or("no call")?;
    assert_eq!(
        verify(&key.public_key(), "ag_test", "second", method, params),
        Some(1)
    );
    Ok(())
}

#[test]
fn no_challenge_or_no_key_sends_no_signature() -> TestResult {
    let key = Arc::new(AgentKey::generate()?);
    for (engine, key) in [
        (Engine::asking(&[]), Some(key)),
        (Engine::asking(&["asked"]), None),
    ] {
        let server = server(engine.clone(), key)?;
        let reply = server.dispatch(&call(1, "list_services", json!({})));
        assert_eq!(
            reply.ok_or("no reply")?["result"]["structuredContent"]["status"],
            "ok"
        );
        assert!(engine.calls().iter().all(|(_, p)| p.get(AUTH).is_none()));
    }
    Ok(())
}

#[test]
fn a_stateless_client_discovers_lists_and_calls() -> TestResult {
    let server = server(Engine::asking(&[]), None)?;
    let found = server
        .dispatch(&modern(1, "server/discover", json!({})))
        .ok_or("no reply")?;
    let result = &found["result"];
    assert_eq!(result["supportedVersions"], json!([MODERN_VERSION]));
    assert_eq!(result["capabilities"], json!({ "tools": {} }));
    assert_eq!(result["resultType"], "complete");
    assert_eq!(result["cacheScope"], "private");
    assert!(result["ttlMs"].as_u64().is_some());
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "tv-vault-mcp"
    );

    // No `initialize` first: each request stands alone.
    let listed = server
        .dispatch(&modern(2, "tools/list", json!({})))
        .ok_or("no reply")?;
    let tools = listed["result"]["tools"].as_array().ok_or("no tools")?;
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, TOOL_NAMES);
    for tool in tools {
        let name = tool["name"].as_str().ok_or("no name")?;
        assert_eq!(
            tool["_meta"][DEFINITION_HASH_KEY].as_str(),
            pinned_hash(name)
        );
    }
    assert_eq!(listed["result"]["resultType"], "complete");
    assert!(listed["result"]["ttlMs"].as_u64().is_some());

    let asked = server
        .dispatch(&modern(
            3,
            "tools/call",
            json!({ "name": "auth_request", "arguments": auth_request() }),
        ))
        .ok_or("no reply")?;
    // The owner approves in the app. The client, which offered a form, is asked for nothing.
    assert_eq!(asked["result"]["resultType"], "complete");
    assert!(asked["result"].get("inputRequests").is_none());
    assert!(asked["result"].get("ttlMs").is_none());
    assert_eq!(
        asked["result"]["structuredContent"]["status"],
        "approval_required"
    );
    Ok(())
}

#[test]
fn a_stateless_request_is_checked_on_its_own() -> TestResult {
    let server = server(Engine::asking(&[]), None)?;
    let mut old = modern(1, "tools/list", json!({}));
    old["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("1900-01-01");
    let reply = server.dispatch(&old).ok_or("no reply")?;
    assert_eq!(reply["error"]["code"], -32022);
    assert_eq!(reply["error"]["data"]["supported"], json!([MODERN_VERSION]));

    let mut bare = modern(2, "tools/list", json!({}));
    bare["params"]["_meta"] = json!({ "io.modelcontextprotocol/protocolVersion": MODERN_VERSION });
    let discover = json!({ "jsonrpc": "2.0", "id": 3, "method": "server/discover" });
    for request in [bare, discover] {
        let reply = server.dispatch(&request).ok_or("no reply")?;
        assert_eq!(reply["error"]["code"], -32602);
    }
    for method in ["ping", "initialize", "resources/list"] {
        let reply = server
            .dispatch(&modern(4, method, json!({})))
            .ok_or("no reply")?;
        assert_eq!(reply["error"]["code"], -32601, "{method}");
    }
    Ok(())
}

#[test]
fn an_initialize_client_is_still_served() -> TestResult {
    let server = server(Engine::asking(&[]), None)?;
    let frames = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-06-18", "capabilities": {} } })
        .to_string(),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
        "x".repeat(MAX_FRAME_BYTES + 10),
        "not json".to_string(),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }).to_string(),
    ];
    let mut out = Vec::new();
    server.serve_on(format!("{}\n", frames.join("\n")).as_bytes(), &mut out)?;
    let replies: Vec<Value> = String::from_utf8(out)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies[1]["error"]["code"], -32600);
    assert_eq!(replies[2]["error"]["code"], -32700);
    assert_eq!(
        replies[3]["result"]["tools"].as_array().map(Vec::len),
        Some(TOOL_NAMES.len())
    );
    assert!(replies[3]["result"].get("resultType").is_none());
    Ok(())
}

#[test]
fn a_removed_tool_is_unknown() -> TestResult {
    let engine = Engine::asking(&[]);
    let server = server(engine.clone(), None)?;
    for name in ["browser_login", "ssh_sign"] {
        let reply = server
            .dispatch(&call(1, name, json!({})))
            .ok_or("no reply")?;
        assert_eq!(reply["error"]["code"], -32602, "{name}");
    }
    assert!(engine.calls().is_empty());
    Ok(())
}

type Answered = (Value, Vec<(String, Value)>);

/// Calls a tool with the engine answering `answer`; returns the structured outcome.
fn outcome(
    name: &str,
    arguments: Value,
    answer: Result<Value, EngineFailure>,
) -> Result<Answered, Box<dyn std::error::Error>> {
    let engine = Engine::asking(&[]);
    if let Ok(mut slot) = engine.answer.lock() {
        *slot = Some(answer);
    }
    let server = server(engine.clone(), None)?;
    let reply = server
        .dispatch(&call(1, name, arguments))
        .ok_or("no reply")?;
    Ok((reply["result"]["structuredContent"].clone(), engine.calls()))
}

#[test]
fn each_use_asks_the_engine_for_exactly_what_it_takes() -> TestResult {
    let common = |kind: &str, more: Value| {
        let mut args =
            json!({ "service": "github", "use": kind, "task_id": "t1", "reason": "a test" });
        if let (Some(args), Some(more)) = (args.as_object_mut(), more.as_object()) {
            args.extend(more.clone());
        }
        args
    };
    let pending = json!({ "status": "approval_required", "request_id": "rq_1", "code": "042137",
                          "receipt_id": "rc_1", "expires_at": 100 });
    for args in [
        common(
            "proxy",
            json!({ "paths": ["/v1/*"], "methods": ["GET"], "auth_prefix": "" }),
        ),
        common(
            "token",
            json!({ "permissions": { "contents": "read" }, "repositories": [] }),
        ),
        common(
            "run",
            json!({ "command": { "program": "/usr/bin/true", "args": ["", "-v"],
                                           "cwd": "/tmp", "variable": "API_KEY" } }),
        ),
        common("fill", json!({ "target": "login-password", "uses": 2 })),
        common("call", json!({ "operation": "pr.read" })),
    ] {
        let (out, calls) = outcome("grant_request", args.clone(), Ok(pending.clone()))?;
        assert_eq!(out["status"], "approval_required", "{args}");
        assert_eq!(out["code"], "042137");
        assert_eq!(out["request_id"], "rq_1");
        assert_eq!(
            calls.last(),
            Some(&("vault.grant.request".to_string(), args))
        );
    }
    // Refused here, before the engine hears anything.
    for args in [
        common("proxy", json!({})),
        common("token", json!({ "permissions": { "contents": "admin" } })),
        common(
            "run",
            json!({ "command": { "program": "/usr/bin/true", "cwd": "/tmp" } }),
        ),
        common("fill", json!({ "target": "f", "paths": ["/v1/x"] })),
        common("call", json!({ "operation": "pr.read", "uses": 2 })),
        common("reveal", json!({})),
    ] {
        let engine = Engine::asking(&[]);
        let server = server(engine.clone(), None)?;
        let reply = server
            .dispatch(&call(1, "grant_request", args.clone()))
            .ok_or("no reply")?;
        assert_ne!(
            reply["result"]["structuredContent"]["status"], "ok",
            "{args}"
        );
        assert!(engine.calls().is_empty(), "{args}");
    }
    Ok(())
}

#[test]
fn an_approved_request_names_its_grant() -> TestResult {
    let (out, _) = outcome(
        "auth_status",
        json!({ "request_id": "rq_1" }),
        Ok(json!({ "status": "ok", "request_id": "rq_1", "grant_id": "gr_1", "expires_at": 100 })),
    )?;
    assert_eq!(out["grant_id"], "gr_1");
    Ok(())
}

#[test]
fn grant_tools_give_only_the_fields_of_their_answer() -> TestResult {
    let id = json!({ "grant_id": "gr_1" });
    let grant = json!({ "grant_id": "gr_1", "service": "github", "use": "proxy", "tier": 1,
                        "host": "api.example.com", "methods": ["GET"], "paths": ["/v1/*"],
                        "command": null, "expires_at": 100, "uses_left": 5, "active": true,
                        "secret": "made-up-value" });
    let (out, _) = outcome(
        "grant_list",
        json!({}),
        Ok(json!({ "grants": [grant.clone()] })),
    )?;
    assert_eq!(out["grants"][0]["use"], "proxy");
    assert!(!out.to_string().contains("made-up-value"));
    let (out, _) = outcome("grant_show", id.clone(), Ok(grant))?;
    assert_eq!(out["grant"]["uses_left"], 5);
    assert!(!out.to_string().contains("made-up-value"));

    let proxy = |address: &str| {
        Ok(
            json!({ "status": "ok", "address": address, "token": "wp_00", "host": "api.example.com",
                   "expires_at": 100 }),
        )
    };
    let (out, calls) = outcome("grant_proxy", id.clone(), proxy("http://127.0.0.1:4321"))?;
    assert_eq!(out["address"], "http://127.0.0.1:4321");
    assert_eq!(out["token"], "wp_00");
    assert_eq!(
        calls.last(),
        Some(&("vault.grant.proxy".to_string(), id.clone()))
    );
    let (out, _) = outcome(
        "grant_proxy",
        id.clone(),
        proxy("http://proxy.example.com:80"),
    )?;
    assert_eq!(out["status"], "transport_failure");
    assert!(out.get("token").is_none());

    let (out, _) = outcome(
        "grant_token",
        id.clone(),
        Ok(
            json!({ "status": "ok", "token": "ghs_madeup", "token_expires_at": "2030-01-01T00:00:00Z" }),
        ),
    )?;
    assert_eq!(out["token"], "ghs_madeup");
    let (out, _) = outcome(
        "grant_run",
        id.clone(),
        Ok(
            json!({ "status": "ok", "exit_code": 3, "stdout": "a\n", "stderr": "", "truncated": false,
                   "timed_out": false }),
        ),
    )?;
    assert_eq!(
        (out["exit_code"].as_i64(), out["stdout"].as_str()),
        (Some(3), Some("a\n"))
    );
    let fill = json!({ "grant_id": "gr_1", "target": "login-password" });
    let (out, calls) = outcome(
        "grant_fill",
        fill.clone(),
        Ok(json!({ "status": "filled" })),
    )?;
    assert_eq!(out["filled"], true);
    assert_eq!(calls.last(), Some(&("vault.grant.fill".to_string(), fill)));
    Ok(())
}

#[test]
fn the_engines_refusals_keep_their_codes() -> TestResult {
    for (failure, status, code) in [
        (EngineFailure::Unsigned, "denied", "unsigned"),
        (EngineFailure::Suspended, "denied", "suspended"),
        (EngineFailure::RepairRequired, "denied", "repair_required"),
        (EngineFailure::OutsideGrant, "denied", "outside_grant"),
        (EngineFailure::NoFiller, "unavailable", "no_filler"),
    ] {
        let (out, _) = outcome("grant_run", json!({ "grant_id": "gr_1" }), Err(failure))?;
        assert_eq!(
            (out["status"].as_str(), out["error_code"].as_str()),
            (Some(status), Some(code))
        );
    }
    Ok(())
}
