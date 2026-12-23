use super::Server;
use super::args::{self, Args};
use super::tools::{self, Spec, Words};
use crate::bounded::{Bounded, Bounds, Runner, reply_value, stopped};
use crate::{Call, GATEWAY_CLIENT, Origin, Refusal, audit, manifest};
use rightkit_mcp::Result as McpResult;
use rightkit_mcp::{McpError, RequestContext, ToolDescriptor, ToolProvider, ToolResult};
use serde_json::{Value, json};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const MAX_RESULT_BYTES: usize = 8 * 1024 * 1024;

static RUNNER: OnceLock<Runner> = OnceLock::new();

fn leaked(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn gateway_call(tool: &str) -> Call {
    Call {
        client: GATEWAY_CLIENT.to_string(),
        origin: Origin::Gateway,
        tool: tool.to_string(),
        ..Call::default()
    }
}

pub(super) struct Gateway {
    pub(super) server: Server,
}

impl Gateway {
    fn runner(&self) -> &'static Runner {
        RUNNER.get_or_init(|| {
            Runner::new(Bounds {
                timeout: Duration::from_secs(45),
                max_running: 3,
                exit_delay: Duration::from_secs(1),
                worker_stack: 4 * 1024 * 1024,
                worker_name: leaked(format!("{}-call", self.server.name)),
                exit_name: leaked(format!("{}-exit", self.server.name)),
                log_prefix: self.server.name,
                restart_hint: "start tunnel-client again",
            })
        })
    }

    fn words(&self) -> Words {
        Words {
            app: self.server.app_name,
            cli: self.server.cli_name,
        }
    }

    fn run_remote(&self, call: Call) -> Result<Value, Refusal> {
        let recorded = call.clone();
        let run = self.runner().bounded(move || crate::execute(&call));
        match run {
            Bounded::Done(outcome) => outcome,
            other => {
                let refusal = stopped(&other, self.server.app_name);
                match audit::record(&recorded, &Err(refusal.clone())) {
                    Ok(()) => Err(refusal),
                    Err(error) => Err(Refusal::new("audit_failed", error)),
                }
            }
        }
    }

    fn run_remote_args(&self, call: Call, args: Value) -> Result<Value, Refusal> {
        let recorded = call.clone();
        let shown = args.clone();
        let run = self
            .runner()
            .bounded(move || crate::execute_args(&call, &args));
        match run {
            Bounded::Done(outcome) => outcome,
            other => {
                let refusal = stopped(&other, self.server.app_name);
                match audit::record_args(&recorded, &shown, &Err(refusal.clone())) {
                    Ok(()) => Err(refusal),
                    Err(error) => Err(Refusal::new("audit_failed", error)),
                }
            }
        }
    }

    fn handle(&self, request: &Value) -> McpResult<Value> {
        let started = Instant::now();
        let Some(name) = request.pointer("/params/name").and_then(Value::as_str) else {
            return Err(args::invalid("missing tool name".to_string()));
        };
        let arguments = request.pointer("/params/arguments");
        let Some(spec) = tools::exposed().into_iter().find(|spec| spec.name == name) else {
            let specs = (self.server.utility_tools)();
            let table = tools::utility_table(&specs);
            if specs.iter().any(|spec| spec.name == name) {
                tools::utility_admit(&table, self.server.name, name)?;
                return Err(args::invalid(format!(
                    "{name} is admitted but this gateway has no executor for it; use the {} command line",
                    self.server.cli_name
                )));
            }
            return Err(unknown(name));
        };
        let outcome = match spec.name {
            "files_info" => {
                let args = Args::parse(spec.name, arguments, args::allowed(spec.name))?;
                let path = args.required_text("path", args::PATH_MAX)?;
                self.run_remote_args(
                    Call {
                        path: Some(path),
                        ..gateway_call(spec.manifest)
                    },
                    args.raw(),
                )
            }
            "docs_read" => {
                let args = Args::parse(spec.name, arguments, &["path", "pages", "maxChars"])?;
                let path = args.required_text("path", args::PATH_MAX)?;
                self.run_remote(Call {
                    path: Some(path),
                    pages: args.text("pages", 32)?,
                    max_chars: args.number("maxChars", 1)?,
                    ..gateway_call(spec.manifest)
                })
            }
            "files_read" => {
                let args = Args::parse(spec.name, arguments, args::allowed(spec.name))?;
                let raw = args.raw();
                if ["paths", "startLine", "endLine"]
                    .iter()
                    .any(|key| !raw[*key].is_null())
                {
                    self.run_remote_args(
                        Call {
                            path: args.text("path", args::PATH_MAX)?,
                            offset: args.number("offset", 0)?,
                            limit: args.number("limit", 1)?,
                            ..gateway_call(spec.manifest)
                        },
                        raw,
                    )
                } else {
                    let path = args.required_text("path", args::PATH_MAX)?;
                    self.run_remote(Call {
                        path: Some(path),
                        offset: args.number("offset", 0)?,
                        limit: args.number("limit", 1)?,
                        ..gateway_call(spec.manifest)
                    })
                }
            }
            "files_image" => {
                let args = Args::parse(spec.name, arguments, args::allowed(spec.name))?;
                let path = args.required_text("path", args::PATH_MAX)?;
                self.run_remote(Call {
                    path: Some(path),
                    max_pixel: args.number("maxPixel", 1)?,
                    ..gateway_call(spec.manifest)
                })
            }
            "files_find" => {
                let args = Args::parse(spec.name, arguments, args::allowed(spec.name))?;
                let query = args.required_text("query", args::QUERY_MAX)?;
                self.run_remote_args(
                    Call {
                        query: Some(query),
                        root: args.root("root")?,
                        ext: args.extensions("ext")?,
                        limit: args.number("limit", 1)?,
                        ..gateway_call(spec.manifest)
                    },
                    json!({"mode": args.raw()["mode"]}),
                )
            }
            "chat_read" => {
                let args = Args::parse(spec.name, arguments, &["chat", "limit"])?;
                let chat = args.chat_id("chat")?;
                self.run_remote(Call {
                    chat: Some(chat),
                    limit: args.number("limit", 1)?,
                    ..gateway_call(spec.manifest)
                })
            }
            "chat_peers" => {
                Args::parse(spec.name, arguments, &[])?;
                self.run_remote(gateway_call(spec.manifest))
            }
            "files_patch" | "files_manage" | "docs_write" | "files_fetch" | "term_exec"
            | "term_write" | "term_read" | "term_stop" | "procs_list" | "procs_stop"
            | "screen_observe" | "screen_act" | "apps_launch" | "media_control" | "chat_send"
            | "chat_reply" | "chat_inbox" | "chat_start" | "term_list" | "term_resize"
            | "chat_term_read" | "chat_term_write" | "clipboard_read" | "chat_stop" => {
                let args = Args::parse(spec.name, arguments, args::allowed(spec.name))?;
                self.run_remote_args(gateway_call(spec.manifest), args.raw())
            }
            _ => return Err(unknown(name)),
        };
        Ok(self.reply(spec, outcome, started))
    }

    fn reply(&self, spec: &Spec, outcome: Result<Value, Refusal>, started: Instant) -> Value {
        let (result, label) = reply_value(outcome, MAX_RESULT_BYTES);
        eprintln!(
            "{}: {} {} {}ms",
            self.server.name,
            spec.name,
            label,
            started.elapsed().as_millis()
        );
        result
    }
}

fn unknown(name: &str) -> McpError {
    let shown: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(64)
        .collect();
    let code = manifest::gateway_refusal_code(name);
    McpError::RpcWithData {
        code: -32602,
        message: format!("unknown tool \"{shown}\""),
        data: json!({"code": code}),
    }
}

impl ToolProvider for Gateway {
    fn list(&self) -> Vec<ToolDescriptor> {
        let specs = (self.server.utility_tools)();
        let table = tools::utility_table(&specs);
        tools::exposed()
            .iter()
            .map(|spec| spec.descriptor(self.words()))
            .chain(tools::utility_descriptors(&specs, &table))
            .collect()
    }

    fn list_tools(&self, _request: &Value, _context: &RequestContext) -> McpResult<Value> {
        let mut tools: Vec<Value> = tools::exposed()
            .iter()
            .map(|spec| spec.listed(self.words()))
            .collect();
        let specs = (self.server.utility_tools)();
        let table = tools::utility_table(&specs);
        for descriptor in tools::utility_descriptors(&specs, &table) {
            tools.push(serde_json::to_value(descriptor).unwrap_or(Value::Null));
        }
        Ok(json!({ "tools": tools }))
    }

    fn call(&self, name: &str, _args: Value) -> McpResult<ToolResult> {
        Err(McpError::ToolNotFound(name.to_string()))
    }

    fn call_tool(&self, request: &Value, _context: &RequestContext) -> Option<McpResult<Value>> {
        Some(self.handle(request))
    }
}
