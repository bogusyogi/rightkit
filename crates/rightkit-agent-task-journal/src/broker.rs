//! The tool broker of an agent run (feature `tool-broker`): the per-run local service the run's tool calls arrive on, the MCP
//! server a command-line agent starts to reach it, and the stop of the processes that run started.
//!
//! The host names the service and answers each list and call ([`ToolBridge`]); what a call may do is decided there.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::Duration;

use rightkit_child_process::{find_processes, sweep, AdoptedIdentity, ProcessQuery};
use rightkit_daemon::contract::{MethodPolicy, MethodTable};
use rightkit_daemon::{
    host_with_options, CallContext, Client, ClientConfig, Emit, Handler, HostExpectation,
    HostOptions, Hosted, PrivateSecret, ServiceConfig, ServiceError, Suite,
};
use rightkit_mcp::{
    BatchPolicy, McpError, RequestContext, Result as McpResult, ServerHost, ServerOptions,
    ToolDescriptor, ToolProvider, ToolResult,
};
use serde_json::{json, Value};

const BROKER_METHODS: [&str; 2] = ["list", "call"];
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The names and bounds that are the host's.
#[derive(Clone, Copy)]
pub struct BrokerIdentity {
    /// The MCP server name, as the agent sees its tools (`mcp__<server>__<tool>`).
    pub server: &'static str,
    /// The environment variable that carries the run secret to the MCP server.
    pub token_env: &'static str,
    /// The first argument that starts this program as the MCP server.
    pub shim_flag: &'static str,
    pub suite_label: &'static str,
    pub service: &'static str,
    pub role: &'static str,
    pub client_app: &'static str,
    /// The application's version.
    pub version: &'static str,
    /// Said for a call the application did not answer.
    pub unreachable: &'static str,
    pub max_connections: usize,
    pub max_line_bytes: usize,
}

/// One tool answer: its text, whether it is an error, and an image as `(mime, base64)`.
pub struct CallAnswer {
    pub text: String,
    pub is_error: bool,
    pub image: Option<(String, String)>,
}

/// The host's side of a run: the tools it offers and what a call does.
pub trait ToolBridge {
    fn list(&self) -> Vec<Value>;
    fn call(&self, name: &str, arguments: &Value) -> CallAnswer;
    /// The caller stopped waiting before its answer was ready.
    fn reply_dropped(&self);
}

enum BrokerOp {
    List,
    Call { name: String, arguments: Value },
}

struct BrokerRequest {
    op: BrokerOp,
    reply: mpsc::Sender<Value>,
}

struct BrokerHandler {
    requests: Mutex<mpsc::Sender<BrokerRequest>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Handler for BrokerHandler {
    fn call(
        &self,
        _cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        let ended = || ServiceError::new("run_ended", "the run has ended");
        let op = match method {
            "list" => BrokerOp::List,
            "call" => BrokerOp::Call {
                name: params["name"].as_str().unwrap_or_default().to_string(),
                arguments: params["arguments"].clone(),
            },
            _ => {
                return Err(ServiceError::new(
                    "unknown_operation",
                    "unknown broker operation",
                ));
            }
        };
        let (reply, answer) = mpsc::channel();
        lock(&self.requests)
            .send(BrokerRequest { op, reply })
            .map_err(|_| ended())?;
        answer.recv().map_err(|_| ended())
    }
}

/// The running service of one run.
pub struct RunBroker {
    hosted: Hosted,
}

impl RunBroker {
    pub fn shutdown(&self) {
        self.hosted.shutdown();
    }
}

/// The calls waiting for the run to answer them.
pub struct BrokerQueue {
    requests: mpsc::Receiver<BrokerRequest>,
}

impl BrokerQueue {
    /// Answers each request through `bridge` until `done` is set.
    pub fn serve(self, done: &AtomicBool, bridge: &dyn ToolBridge) {
        while !done.load(Ordering::SeqCst) {
            match self.requests.recv_timeout(Duration::from_millis(100)) {
                Ok(BrokerRequest { op, reply }) => {
                    let answer = match op {
                        BrokerOp::List => json!({"tools": bridge.list()}),
                        BrokerOp::Call { name, arguments } => {
                            let CallAnswer {
                                text,
                                is_error,
                                image,
                            } = bridge.call(&name, &arguments);
                            match image {
                                Some((mime, data)) => json!({
                                    "text": text, "isError": is_error,
                                    "image": {"mime": mime, "data": data},
                                }),
                                None => json!({"text": text, "isError": is_error}),
                            }
                        }
                    };
                    if reply.send(answer).is_err() {
                        bridge.reply_dropped();
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

/// Starts the run's service and writes the MCP configuration at `config_path`, owner-only, naming this program with the
/// run's secret in its environment. The error is a full sentence for the run's failure.
pub fn start(
    identity: &BrokerIdentity,
    config_path: &Path,
) -> Result<(RunBroker, BrokerQueue), String> {
    let broker_failed = |e: &dyn std::fmt::Display| format!("tool broker: {e}");
    let suite = Suite::per_run_temp(identity.suite_label).map_err(|e| broker_failed(&e))?;
    let secret = PrivateSecret::generate().map_err(|e| broker_failed(&e))?;
    let (requests, queue) = mpsc::channel::<BrokerRequest>();
    let mut table = MethodTable::new();
    for method in BROKER_METHODS {
        table = table.method(method, MethodPolicy::local([identity.client_app]));
    }
    let broker_config = ServiceConfig::new(
        identity.service,
        identity.role,
        10,
        identity.version,
        Default::default(),
    )
    .with_methods(&table)
    .private_secret(secret.clone());
    let hosted = host_with_options(
        &suite,
        broker_config,
        Arc::new(BrokerHandler {
            requests: Mutex::new(requests),
        }),
        HostOptions::new().max_connections(identity.max_connections),
    )
    .map_err(|e| broker_failed(&e))?;
    let exe = std::env::current_exe().map_err(|e| format!("engine path: {e}"))?;
    let mut env = serde_json::Map::new();
    env.insert(identity.token_env.to_string(), json!(secret.expose()));
    let mut servers = serde_json::Map::new();
    servers.insert(
        identity.server.to_string(),
        json!({
            "command": exe.to_string_lossy(),
            "args": [identity.shim_flag, "--suite-root", suite.root().to_string_lossy()],
            "env": Value::Object(env),
        }),
    );
    rightkit_fs::write_private_text(config_path, &json!({ "mcpServers": servers }).to_string())
        .map_err(|e| format!("mcp config: {e}"))?;
    Ok((RunBroker { hosted }, BrokerQueue { requests: queue }))
}

/// Stops every process of this program's own tree that was started with the configuration in `mark`, with its children.
/// Answers how many were targeted.
pub fn kill_marked(mark: &str, sweep_failed: impl FnOnce(String)) -> usize {
    let config = Path::new(mark)
        .join("mcp.json")
        .to_string_lossy()
        .into_owned();
    let Ok(matched) = find_processes(&ProcessQuery::new().arg_containing(config)) else {
        return 0;
    };
    let Some(me) = std::num::NonZeroU32::new(std::process::id())
        .and_then(|pid| AdoptedIdentity::capture(pid).ok().flatten())
    else {
        return 0;
    };
    let Ok(mine) = me.descendants() else {
        return 0;
    };
    let matched: Vec<_> = matched
        .iter()
        .filter(|found| mine.iter().any(|d| d.pid() == found.identity().pid()))
        .collect();
    let mut targets: Vec<AdoptedIdentity> = Vec::new();
    for found in matched {
        if let Ok(descendants) = found.identity().descendants() {
            targets.extend(descendants.into_iter().rev());
        }
        targets.push(found.identity().clone());
    }
    if let Err(error) = sweep(&targets, Duration::from_millis(1500)) {
        sweep_failed(error.to_string());
    }
    targets.len()
}

struct Shim {
    broker: Mutex<Upstream>,
}

impl ToolProvider for Shim {
    fn list(&self) -> Vec<ToolDescriptor> {
        Vec::new()
    }

    fn call(&self, name: &str, _args: Value) -> McpResult<ToolResult> {
        Err(McpError::ToolNotFound(name.to_string()))
    }

    fn list_tools(&self, _request: &Value, _context: &RequestContext) -> McpResult<Value> {
        Ok(json!({"tools": lock(&self.broker).list()}))
    }

    fn call_tool(&self, request: &Value, _context: &RequestContext) -> Option<McpResult<Value>> {
        let name = request["params"]["name"].as_str().unwrap_or_default();
        let (text, is_error, image) =
            lock(&self.broker).call(name, &request["params"]["arguments"]);
        let mut content = vec![json!({"type": "text", "text": text})];
        if let Some((mime, data)) = image {
            content.push(json!({"type": "image", "data": data, "mimeType": mime}));
        }
        Some(Ok(json!({"content": content, "isError": is_error})))
    }
}

struct Upstream {
    client: Option<Client>,
    unreachable: &'static str,
}

impl Upstream {
    fn connect(identity: &BrokerIdentity, root: &Path, secret: &PrivateSecret) -> Upstream {
        let connected = (|| {
            let exe = std::env::current_exe().ok()?;
            let config = ClientConfig::new(identity.service, identity.client_app)
                .suite(Suite::at(root).ok()?)
                .secret(secret.clone())
                .deadline(Some(Duration::from_secs(5)));
            let client =
                Client::connect_expecting(&config, &HostExpectation::executable(exe)).ok()?;
            client.set_deadline(None);
            Some(client)
        })();
        Upstream {
            client: connected,
            unreachable: identity.unreachable,
        }
    }

    fn ask(&mut self, method: &str, params: Value) -> Option<Value> {
        let client = self.client.as_ref()?;
        match client.call(method, params) {
            Ok(reply) => Some(reply),
            Err(_) => {
                self.client = None;
                None
            }
        }
    }

    fn list(&mut self) -> Vec<Value> {
        self.ask("list", json!({}))
            .and_then(|r| r["tools"].as_array().cloned())
            .unwrap_or_default()
    }

    fn call(&mut self, name: &str, arguments: &Value) -> (String, bool, Option<(String, String)>) {
        match self.ask("call", json!({"name": name, "arguments": arguments})) {
            Some(reply) => (
                reply["text"].as_str().unwrap_or_default().to_string(),
                reply["isError"].as_bool().unwrap_or(true),
                reply["image"]["data"].as_str().map(|data| {
                    (
                        reply["image"]["mime"]
                            .as_str()
                            .unwrap_or("image/png")
                            .to_string(),
                        data.to_string(),
                    )
                }),
            ),
            None => (
                json!({"error": self.unreachable, "code": "engine_unreachable"}).to_string(),
                true,
                None,
            ),
        }
    }
}

/// The MCP server process of a run: `--suite-root <dir>` after the flag, the run secret in the environment (cleared before
/// anything else runs). Answers the process exit code.
pub fn shim_main(
    identity: &BrokerIdentity,
    program: &str,
    arguments: Vec<String>,
    serve_failed: impl FnOnce(String),
) -> i32 {
    let usage = format!(
        "usage: {program} {} --suite-root <dir> (the run secret is in {})",
        identity.shim_flag, identity.token_env
    );
    let mut root: Option<PathBuf> = None;
    let mut it = arguments.into_iter();
    while let Some(flag) = it.next() {
        match (flag.as_str(), it.next()) {
            ("--suite-root", Some(v)) if !v.is_empty() => root = Some(v.into()),
            _ => {
                eprintln!("{usage}");
                return 64;
            }
        }
    }
    let secret = rightkit_env::var(identity.token_env).filter(|t| !t.is_empty());
    #[cfg(unix)]
    if rightkit_sys::host::remove_var(identity.token_env).is_err() {
        eprintln!("cannot clear the agent credential safely");
        return 1;
    }
    #[cfg(not(unix))]
    std::env::remove_var(identity.token_env);
    let (Some(root), Some(secret)) = (root, secret.and_then(|s| PrivateSecret::from_hex(&s).ok()))
    else {
        eprintln!("{usage}");
        return 64;
    };
    let shim = Shim {
        broker: Mutex::new(Upstream::connect(identity, &root, &secret)),
    };
    let host = ServerHost::new(identity.server, identity.version, Arc::new(shim))
        .with_options(ServerOptions {
            batch_policy: BatchPolicy::Ignore,
            ..ServerOptions::default()
        })
        .with_protocol_versions(
            PROTOCOL_VERSIONS
                .iter()
                .map(|version| version.to_string())
                .collect(),
        )
        .with_max_stdio_frame_bytes(identity.max_line_bytes);
    if let Err(error) = host.serve_stdio_io() {
        serve_failed(error.to_string());
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDENTITY: BrokerIdentity = BrokerIdentity {
        server: "test",
        token_env: "RIGHTKIT_TEST_RUN_TOKEN",
        shim_flag: "--test-mcp",
        suite_label: "agent-test",
        service: "agent",
        role: "test-agent-broker",
        client_app: "test-agent-shim",
        version: "0",
        unreachable: "the run did not answer",
        max_connections: 4,
        max_line_bytes: 1024 * 1024,
    };

    struct Echo;
    impl ToolBridge for Echo {
        fn list(&self) -> Vec<Value> {
            vec![json!({"name": "echo"})]
        }
        fn call(&self, _name: &str, _arguments: &Value) -> CallAnswer {
            CallAnswer {
                text: "ran".to_string(),
                is_error: false,
                image: None,
            }
        }
        fn reply_dropped(&self) {}
    }

    /// A shim with the run's secret is served; one with a wrong secret is answered
    /// `unauthenticated` by the host, gets no connection, and nothing runs.
    #[test]
    fn the_broker_serves_only_a_shim_with_the_run_secret() {
        let scratch = Suite::per_run_temp("broker-test").expect("scratch folder");
        let config_path = scratch.root().join("mcp.json");
        let (hosted, queue) = start(&IDENTITY, &config_path).expect("broker");
        let written = std::fs::read_to_string(&config_path).expect("mcp config");
        let config: Value = serde_json::from_str(&written).expect("mcp config is JSON");
        let server = &config["mcpServers"][IDENTITY.server];
        let root = PathBuf::from(server["args"][2].as_str().expect("suite root"));
        let secret = PrivateSecret::from_hex(
            server["env"][IDENTITY.token_env]
                .as_str()
                .expect("run secret"),
        )
        .expect("run secret is hex");

        let done = AtomicBool::new(false);
        let (served, refused_list, refused_call) = std::thread::scope(|scope| {
            scope.spawn(|| queue.serve(&done, &Echo));
            let served = Upstream::connect(&IDENTITY, &root, &secret).list();
            let other = PrivateSecret::generate().expect("another secret");
            let mut wrong = Upstream::connect(&IDENTITY, &root, &other);
            let refused_list = wrong.list();
            let refused_call = wrong.call("any", &json!({}));
            done.store(true, Ordering::SeqCst);
            (served, refused_list, refused_call)
        });
        hosted.shutdown();

        assert_eq!(served.len(), 1);
        assert!(refused_list.is_empty());
        let (text, is_error, _) = refused_call;
        assert!(is_error && text.contains("engine_unreachable"));
    }
}
