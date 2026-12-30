//! The agent commands of the vault command line (P6.3). A program an agent runs uses these to ask for a grant and to
//! use one; none of them prints a stored secret.
//!
//! ```text
//! agent register NAME [--os-user USER]     make this agent's key; the owner pairs it in the app
//! agent list | agent revoke NAME
//! request [--agent NAME] --needs ITEM:USE[@HOST] ... --reason TEXT [--wait]
//!         [--path P] [--method M] [--permission NAME:read|write] [--repo NAME] [--env VAR] [--cwd DIR]
//!         [--target FIELD] [--seconds N] [--idle N] [--uses N] [-- PROGRAM ARG...]
//! grant list | grant show ID | grant revoke ID | grant revoke --all
//! proxy --grant ID
//! token ITEM --grant ID
//! run [ITEM] --grant ID
//! fill ITEM --grant ID --target FIELD
//! log [--verify]
//! ```
//!
//! Every command but `agent register` and `agent list` talks to the engine's agent endpoint as one registered agent
//! (`--agent`, or the only one there is) and signs each request with its key.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_daemon::{
    executable_name, Client, ClientConfig, HostExpectation, ServiceError, Suite,
};
use rightkit_password_vault::client::{Outcome, Status};
use rightkit_vault_agent::wire::AgentKey;
use serde_json::{json, Value};

/// The first words these commands answer to.
pub const AGENT_WORDS: &[&str] = &[
    "agent", "request", "grant", "proxy", "token", "run", "fill", "log",
];
const WAIT: Duration = Duration::from_secs(600);
const KEY_FILE: &str = "key";

/// One need of a `request`: `ITEM:USE[@HOST]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    pub item: String,
    /// `proxy`, `token`, `run`, `fill`, or a connector action such as `pr.create`.
    pub verb: String,
    pub host: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ask {
    pub needs: Vec<Need>,
    pub reason: String,
    pub wait: bool,
    pub paths: Vec<String>,
    pub methods: Vec<String>,
    pub permissions: Vec<(String, String)>,
    pub repositories: Vec<String>,
    pub variable: Option<String>,
    pub cwd: Option<String>,
    pub target: Option<String>,
    pub seconds: Option<u64>,
    pub idle: Option<u64>,
    pub uses: Option<u64>,
    /// The program and its arguments, for `run`.
    pub command: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Register {
        name: String,
        os_user: Option<String>,
    },
    Agents,
    Forget {
        name: String,
    },
    Request(Box<Ask>),
    Grants,
    Show {
        grant: String,
    },
    Revoke {
        grant: Option<String>,
    },
    Proxy {
        grant: String,
    },
    Token {
        item: String,
        grant: String,
    },
    Run {
        item: Option<String>,
        grant: String,
    },
    Fill {
        item: String,
        grant: String,
        target: String,
    },
    Log {
        verify: bool,
    },
}

/// A command and the agent it was said for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub agent: Option<String>,
    pub command: Command,
}

/// An agent's name is a folder name.
fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['-', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn need(text: &str) -> Option<Need> {
    let (item, rest) = text.split_once(':')?;
    let (verb, host) = match rest.split_once('@') {
        Some((verb, host)) => (verb, Some(host)),
        None => (rest, None),
    };
    (!item.is_empty() && !verb.is_empty() && host.is_none_or(|h| !h.is_empty())).then(|| Need {
        item: item.to_string(),
        verb: verb.to_string(),
        host: host.map(str::to_string),
    })
}

struct Flags {
    positional: Vec<String>,
    named: Vec<(String, String)>,
    switches: Vec<String>,
    after: Vec<String>,
}

fn flags(args: &[String]) -> Option<Flags> {
    let mut out = Flags {
        positional: Vec::new(),
        named: Vec::new(),
        switches: Vec::new(),
        after: Vec::new(),
    };
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--" => {
                out.after = words.cloned().collect();
                if out.after.is_empty() {
                    return None;
                }
                break;
            }
            "--wait" | "--all" | "--verify" => out.switches.push(word.clone()),
            flag if flag.starts_with("--") => {
                out.named.push((flag.to_string(), words.next()?.clone()));
            }
            _ => out.positional.push(word.clone()),
        }
    }
    Some(out)
}

impl Flags {
    /// The one value of `name`; `Err` when it was given twice.
    fn one(&mut self, name: &str) -> Option<Option<String>> {
        let mut values = self.all(name);
        (values.len() <= 1).then(|| values.pop())
    }

    fn all(&mut self, name: &str) -> Vec<String> {
        let (taken, kept) = std::mem::take(&mut self.named)
            .into_iter()
            .partition::<Vec<_>, _>(|(flag, _)| flag == name);
        self.named = kept;
        taken.into_iter().map(|(_, value)| value).collect()
    }

    fn switch(&mut self, name: &str) -> bool {
        let before = self.switches.len();
        self.switches.retain(|s| s != name);
        self.switches.len() != before
    }

    /// Nothing was left over: an unknown flag is refused, not ignored.
    fn spent(&self) -> Option<()> {
        (self.named.is_empty() && self.switches.is_empty()).then_some(())
    }
}

/// The words after the program name. `None` for anything that is not one of these commands, whole.
pub fn parse(args: &[String]) -> Option<Invocation> {
    let (word, rest) = args.split_first()?;
    let mut f = flags(rest)?;
    let agent = f.one("--agent")?;
    if agent.as_deref().is_some_and(|a| !name_ok(a)) {
        return None;
    }
    let positional = f.positional.clone();
    let positional: Vec<&str> = positional.iter().map(String::as_str).collect();
    if word != "request" && !f.after.is_empty() {
        return None;
    }
    let command = match (word.as_str(), positional.as_slice()) {
        ("agent", ["register", name]) if name_ok(name) => Command::Register {
            name: name.to_string(),
            os_user: f.one("--os-user")?,
        },
        ("agent", ["list"]) => Command::Agents,
        ("agent", ["revoke", name]) if name_ok(name) => Command::Forget {
            name: name.to_string(),
        },
        ("request", []) => {
            let needs = f
                .all("--needs")
                .iter()
                .map(|n| need(n))
                .collect::<Option<Vec<_>>>()?;
            let permissions = f
                .all("--permission")
                .iter()
                .map(|p| {
                    p.split_once(':')
                        .map(|(a, b)| (a.to_string(), b.to_string()))
                })
                .collect::<Option<Vec<_>>>()?;
            let number = |value: Option<String>| match value {
                Some(v) => v.parse::<u64>().ok().map(Some),
                None => Some(None),
            };
            let ask = Ask {
                reason: f.one("--reason")??,
                wait: f.switch("--wait"),
                paths: f.all("--path"),
                methods: f.all("--method"),
                permissions,
                repositories: f.all("--repo"),
                variable: f.one("--env")?,
                cwd: f.one("--cwd")?,
                target: f.one("--target")?,
                seconds: number(f.one("--seconds")?)?,
                uses: number(f.one("--uses")?)?,
                idle: number(f.one("--idle")?)?,
                command: std::mem::take(&mut f.after),
                needs,
            };
            if ask.needs.is_empty() {
                return None;
            }
            Command::Request(Box::new(ask))
        }
        ("grant", ["list"]) => Command::Grants,
        ("grant", ["show", id]) => Command::Show {
            grant: id.to_string(),
        },
        ("grant", ["revoke", id]) => Command::Revoke {
            grant: Some(id.to_string()),
        },
        ("grant", ["revoke"]) if f.switch("--all") => Command::Revoke { grant: None },
        ("proxy", []) => Command::Proxy {
            grant: f.one("--grant")??,
        },
        ("token", [item]) => Command::Token {
            item: item.to_string(),
            grant: f.one("--grant")??,
        },
        ("run", rest @ ([] | [_])) => Command::Run {
            item: rest.first().map(|i| i.to_string()),
            grant: f.one("--grant")??,
        },
        ("fill", [item]) => Command::Fill {
            item: item.to_string(),
            grant: f.one("--grant")??,
            target: f.one("--target")??,
        },
        ("log", []) => Command::Log {
            verify: f.switch("--verify"),
        },
        _ => return None,
    };
    f.spent()?;
    Some(Invocation { agent, command })
}

/// One connection to the engine's agent endpoint.
pub trait Link {
    /// `Err` is the engine's fixed code.
    fn call(&self, method: &str, params: Value) -> Result<Value, String>;
}

impl Link for Client {
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        Client::call(self, method, params).map_err(|e: ServiceError| e.code)
    }
}

/// A connection that has said hello and signs what it sends.
pub struct Session<L: Link> {
    link: L,
    key: AgentKey,
    principal: String,
    challenge: String,
    seq: std::cell::Cell<u64>,
}

impl<L: Link> Session<L> {
    pub fn open(link: L, key: AgentKey) -> Result<Session<L>, String> {
        let hello = link.call(
            "vault.agent.hello",
            json!({ "public_key": key.public_key() }),
        )?;
        let text = |name: &str| {
            hello
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "host_error".to_string())
        };
        Ok(Session {
            principal: text("principal_id")?,
            challenge: text("challenge")?,
            link,
            key,
            seq: std::cell::Cell::new(0),
        })
    }

    pub fn call(&self, method: &str, mut params: Value) -> Result<Value, String> {
        self.seq.set(self.seq.get() + 1);
        self.key.sign(
            &self.principal,
            &self.challenge,
            self.seq.get(),
            method,
            &mut params,
        );
        self.link.call(method, params)
    }
}

fn random_task() -> String {
    let nanos = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
    format!("cli-{}-{nanos}", std::process::id())
}

/// Sets one member of a JSON object.
fn set(object: &mut Value, key: &str, value: Value) {
    if let Some(map) = object.as_object_mut() {
        map.insert(key.to_string(), value);
    }
}

/// The parameters of `vault.grant.request` for one need.
fn grant_params(ask: &Ask, need: &Need, cwd: &Path) -> Result<Value, String> {
    let mut params = json!({
        "service": need.item,
        "task_id": random_task(),
        "reason": ask.reason,
    });
    if let Some(seconds) = ask.seconds {
        set(&mut params, "duration_seconds", json!(seconds));
    }
    if let Some(idle) = ask.idle {
        set(&mut params, "idle_seconds", json!(idle));
    }
    if let Some(uses) = ask.uses {
        set(&mut params, "uses", json!(uses));
    }
    if let Some(host) = &need.host {
        set(&mut params, "host", json!(host));
    }
    match need.verb.as_str() {
        "proxy" => {
            set(&mut params, "use", json!("proxy"));
            set(&mut params, "paths", json!(ask.paths));
            if !ask.methods.is_empty() {
                set(&mut params, "methods", json!(ask.methods));
            }
        }
        "token" => {
            set(&mut params, "use", json!("token"));
            let permissions: serde_json::Map<String, Value> = ask
                .permissions
                .iter()
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect();
            set(&mut params, "permissions", Value::Object(permissions));
            set(&mut params, "repositories", json!(ask.repositories));
        }
        "run" => {
            let (program, args) = ask.command.split_first().ok_or("invalid")?;
            // The engine runs it, so it is named whole: the engine's PATH and directory are not the agent's.
            let program = absolute(cwd, program);
            set(&mut params, "use", json!("run"));
            set(
                &mut params,
                "command",
                json!({
                    "program": program,
                    "args": args,
                    "cwd": ask.cwd.as_ref().map_or_else(|| cwd.to_path_buf(), |d| absolute(cwd, d)),
                    "variable": ask.variable.as_deref().ok_or("invalid")?,
                }),
            );
        }
        "fill" => {
            set(&mut params, "use", json!("fill"));
            set(
                &mut params,
                "target",
                json!(ask.target.as_deref().ok_or("invalid")?),
            );
        }
        action => {
            set(&mut params, "use", json!("call"));
            set(&mut params, "operation", json!(action));
        }
    }
    Ok(params)
}

fn absolute(base: &Path, given: &str) -> PathBuf {
    base.join(given)
}

/// Runs a command that needs the engine. `pause` waits between two looks at a request and answers `false` to give up.
pub fn act<L: Link>(
    session: &Session<L>,
    command: &Command,
    cwd: &Path,
    pause: &mut dyn FnMut() -> bool,
) -> Result<Value, String> {
    // The item named on the line must be the grant's: a slip of the id does not use another credential.
    let for_item = |grant: &str, item: &str| -> Result<(), String> {
        let shown = session.call("vault.grant.show", json!({ "grant_id": grant }))?;
        if shown.get("service").and_then(Value::as_str) == Some(item) {
            Ok(())
        } else {
            Err("invalid".to_string())
        }
    };
    match command {
        Command::Request(ask) => {
            let mut answers = Vec::new();
            for need in &ask.needs {
                let params = grant_params(ask, need, cwd)?;
                let mut answer = session.call("vault.grant.request", params)?;
                let pending = |a: &Value| a.get("status") == Some(&json!("approval_required"));
                if ask.wait && pending(&answer) {
                    let id = answer.get("request_id").cloned().unwrap_or(Value::Null);
                    if let Some(code) = answer.get("code").and_then(Value::as_str) {
                        eprintln!("Approve in the app. Code {code}.");
                    }
                    while pending(&answer) && pause() {
                        let mut next = session
                            .call("vault.agent.request.status", json!({ "request_id": id }))?;
                        if next.get("code").is_none() {
                            set(
                                &mut next,
                                "code",
                                answer.get("code").cloned().unwrap_or(Value::Null),
                            );
                        }
                        answer = next;
                    }
                }
                set(
                    &mut answer,
                    "need",
                    json!(format!("{}:{}", need.item, need.verb)),
                );
                answers.push(answer);
            }
            Ok(json!({ "requests": answers }))
        }
        Command::Grants => session.call("vault.grant.list", json!({})),
        Command::Show { grant } => session.call("vault.grant.show", json!({ "grant_id": grant })),
        Command::Revoke { grant } => session.call(
            "vault.grant.revoke",
            match grant {
                Some(id) => json!({ "grant_id": id }),
                None => json!({ "all": true }),
            },
        ),
        Command::Proxy { grant } => session.call("vault.grant.proxy", json!({ "grant_id": grant })),
        Command::Token { item, grant } => {
            for_item(grant, item)?;
            session.call("vault.grant.token", json!({ "grant_id": grant }))
        }
        Command::Run { item, grant } => {
            if let Some(item) = item {
                for_item(grant, item)?;
            }
            session.call("vault.grant.run", json!({ "grant_id": grant }))
        }
        Command::Fill {
            item,
            grant,
            target,
        } => {
            for_item(grant, item)?;
            session.call(
                "vault.grant.fill",
                json!({ "grant_id": grant, "target": target }),
            )
        }
        Command::Log { verify } => session.call("vault.grant.log", json!({ "verify": verify })),
        Command::Register { .. } | Command::Agents | Command::Forget { .. } => {
            Err("invalid".to_string())
        }
    }
}

/// The status a fixed engine code is reported with.
pub fn status_of(code: &str) -> Status {
    match code {
        "denied" | "forbidden" | "not_allowed" | "halted" | "suspended" | "unsigned"
        | "repair_required" | "outside_grant" | "rate_limited" => Status::Denied,
        "locked" | "no_vault" | "unavailable" | "agent_unavailable" | "no_filler" => {
            Status::Unavailable
        }
        "expired" => Status::Expired,
        "invalid" | "agent_needed" | "exists" | "unknown_method" => Status::InvalidRequest,
        "approval_required" => Status::ApprovalRequired,
        _ => Status::TransportFailure,
    }
}

/// What a program tells these commands about itself.
pub struct AgentCli<'a> {
    pub name: &'a str,
    /// The engine's program name, installed beside this one.
    pub engine: &'a str,
    pub service: &'a str,
    /// The `hello` label of the agent endpoint.
    pub agent_app: &'a str,
    pub suite: &'a dyn Fn() -> Option<Suite>,
    /// The folder that holds one folder per registered agent. `None` when there is no home to put it in.
    pub agents_dir: Option<PathBuf>,
}

fn registered(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.path().join(KEY_FILE).is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| name_ok(n))
        .collect();
    names.sort();
    names
}

fn key_of(dir: &Path, agent: Option<&str>) -> Result<AgentKey, String> {
    let name = match agent {
        Some(name) => name.to_string(),
        None => match registered(dir).as_slice() {
            [only] => only.clone(),
            _ => return Err("agent_needed".to_string()),
        },
    };
    AgentKey::load(&dir.join(name).join(KEY_FILE)).map_err(|_| "agent_needed".to_string())
}

fn forget<L: Link>(session: &Session<L>, name: &str, key: &Path) -> Result<Value, String> {
    session.call(
        "vault.grant.revoke",
        json!({ "all": true, "pairing": true }),
    )?;
    std::fs::remove_file(key).map_err(|_| "unavailable")?;
    Ok(json!({ "agent": name, "pairing_removed": true, "key_removed": true }))
}

fn register(dir: &Path, name: &str, os_user: Option<&str>) -> Result<Value, String> {
    let folder = dir.join(name);
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&folder).map_err(|_| "unavailable")?;
    let key = AgentKey::generate().map_err(|_| "unavailable")?;
    key.save_new(&folder.join(KEY_FILE)).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            "exists".to_string()
        } else {
            "unavailable".to_string()
        }
    })?;
    let executable = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string());
    Ok(json!({
        "agent": name,
        "public_key": key.public_key(),
        "executable": executable,
        "os_user": os_user,
        "next": "Pair this agent in the app (Agents) with this public key, program and user.",
    }))
}

/// Runs one agent command and prints its one JSON line.
pub fn run(cli: &AgentCli<'_>, invocation: &Invocation) -> u8 {
    let done = perform(cli, invocation);
    let outcome = match done {
        Ok(result) => {
            let mut outcome = Outcome::local(Status::Ok, "ok");
            outcome.error_code = None;
            outcome.result = Some(result);
            outcome
        }
        Err(code) => Outcome::local(status_of(&code), &code),
    };
    outcome.write_line(&mut io::stdout().lock())
}

fn perform(cli: &AgentCli<'_>, invocation: &Invocation) -> Result<Value, String> {
    let dir = cli.agents_dir.as_deref().ok_or("unavailable")?;
    match &invocation.command {
        Command::Register { name, os_user } => register(dir, name, os_user.as_deref()),
        Command::Agents => Ok(json!({ "agents": registered(dir) })),
        // The agent ends its own pairing, then its key goes. With the engine closed or locked nothing is removed, so
        // the pairing is never left behind with no key to end it.
        Command::Forget { name } => {
            let key = dir.join(name).join(KEY_FILE);
            if !key.is_file() {
                return Err("invalid".to_string());
            }
            let session = connect(cli, dir, Some(name))?;
            forget(&session, name, &key)
        }
        command => {
            let session = connect(cli, dir, invocation.agent.as_deref())?;
            let cwd = std::env::current_dir().map_err(|_| "unavailable")?;
            let started = std::time::Instant::now();
            let mut pause = || {
                std::thread::sleep(Duration::from_secs(1));
                started.elapsed() < WAIT
            };
            act(&session, command, &cwd, &mut pause)
        }
    }
}

fn connect(cli: &AgentCli<'_>, dir: &Path, agent: Option<&str>) -> Result<Session<Client>, String> {
    let key = key_of(dir, agent)?;
    let suite = (cli.suite)().ok_or("suite_unresolved")?;
    let expect = HostExpectation::sibling_executable(executable_name(cli.engine))
        .map_err(|_| "host_error")?;
    let config = ClientConfig::new(cli.service.to_string(), cli.agent_app.to_string())
        // A pinned command may run for minutes.
        .deadline(Some(Duration::from_secs(330)))
        .suite(suite);
    let client = Client::connect_expecting(&config, &expect).map_err(|_| "unavailable")?;
    Session::open(client, key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_vault_agent::wire;
    use std::cell::RefCell;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn the_planned_command_lines_are_accepted() {
        for line in [
            "agent register muse --os-user muse-svc",
            "agent list",
            "agent revoke muse",
            "request --agent muse --needs github:pr.create --reason r --wait --idle 600",
            "request --needs acme:proxy@api.acme.example --path /v1/* --reason r",
            "request --needs tool:run --env API_TOKEN --reason r -- ./tool.sh --flag",
            "grant list",
            "grant show gr_1",
            "grant revoke gr_1",
            "grant revoke --all",
            "proxy --grant gr_1",
            "token github --grant gr_1",
            "run deploy --grant gr_1",
            "fill site --grant gr_1 --target password",
            "log --verify",
        ] {
            assert!(parse(&words(line)).is_some(), "{line}");
        }
    }

    #[test]
    fn there_is_no_yes_no_search_and_no_read() {
        for line in [
            "request --needs a:proxy --reason r --yes yes",
            "request --needs a --reason r",
            "request --reason r",
            "grant revoke",
            "grant revoke gr_1 --all",
            "agent register ../x",
            "proxy --grant a --grant b",
            "read ward://a/b",
            "list",
            "run --env-file a -- prog",
            "log -- x",
        ] {
            assert!(parse(&words(line)).is_none(), "{line}");
        }
    }

    /// Answers like the engine and checks every signature.
    struct Engine {
        key: String,
        calls: RefCell<Vec<(String, Value)>>,
    }

    impl Link for &Engine {
        fn call(&self, method: &str, params: Value) -> Result<Value, String> {
            if method == "vault.agent.hello" {
                return Ok(json!({ "principal_id": "ag_1", "challenge": "ch_1" }));
            }
            let seq = wire::verify(&self.key, "ag_1", "ch_1", method, &params).ok_or("unsigned")?;
            let mut calls = self.calls.borrow_mut();
            assert_eq!(seq, calls.len() as u64 + 1);
            calls.push((method.to_string(), params));
            Ok(match method {
                "vault.grant.request" => {
                    json!({ "status": "approval_required", "request_id": "rq_1", "code": "123456" })
                }
                "vault.agent.request.status" => json!({ "status": "ok", "grant_id": "gr_1" }),
                "vault.grant.show" => json!({ "service": "github" }),
                _ => json!({ "status": "ok" }),
            })
        }
    }

    fn command(line: &str) -> Result<Command, Box<dyn std::error::Error>> {
        Ok(parse(&words(line)).ok_or("not parsed")?.command)
    }

    #[test]
    fn a_request_waits_signed_for_the_owners_answer_and_keeps_the_code() -> TestResult {
        let key = AgentKey::generate()?;
        let engine = Engine {
            key: key.public_key(),
            calls: RefCell::new(Vec::new()),
        };
        let session = Session::open(&engine, key)?;
        let ask =
            command("request --needs tool:run --env API_TOKEN --reason r --wait -- tool.sh a")?;
        let out = act(&session, &ask, Path::new("/work"), &mut || true)?;
        assert_eq!(
            out.pointer("/requests/0/grant_id").and_then(Value::as_str),
            Some("gr_1")
        );
        assert_eq!(
            out.pointer("/requests/0/code").and_then(Value::as_str),
            Some("123456")
        );
        let calls = engine.calls.borrow();
        let (_, params) = calls.first().ok_or("nothing sent")?;
        assert_eq!(
            params.pointer("/command/program").and_then(Value::as_str),
            Path::new("/work").join("tool.sh").to_str()
        );
        assert_eq!(
            params.pointer("/command/cwd").and_then(Value::as_str),
            Some("/work")
        );
        assert_eq!(params.pointer("/command/args"), Some(&json!(["a"])));
        Ok(())
    }

    #[test]
    fn a_grant_is_used_only_for_the_item_named() -> TestResult {
        let key = AgentKey::generate()?;
        let engine = Engine {
            key: key.public_key(),
            calls: RefCell::new(Vec::new()),
        };
        let session = Session::open(&engine, key)?;
        let cwd = Path::new("/");
        let wrong = command("token stripe --grant gr_1")?;
        assert_eq!(
            act(&session, &wrong, cwd, &mut || false),
            Err("invalid".to_string())
        );
        let right = command("token github --grant gr_1")?;
        act(&session, &right, cwd, &mut || false)?;
        let methods: Vec<String> = engine.calls.borrow().iter().map(|c| c.0.clone()).collect();
        assert_eq!(
            methods,
            ["vault.grant.show", "vault.grant.show", "vault.grant.token"]
        );
        Ok(())
    }

    #[test]
    fn forgetting_an_agent_ends_its_pairing_before_its_key_goes() -> TestResult {
        let key = AgentKey::generate()?;
        let engine = Engine {
            key: key.public_key(),
            calls: RefCell::new(Vec::new()),
        };
        let file = std::env::temp_dir().join(format!("rkvc-forget-{}", std::process::id()));
        std::fs::write(&file, "k")?;
        let session = Session::open(&engine, key)?;
        forget(&session, "muse", &file)?;
        assert!(!file.exists());
        let calls = engine.calls.borrow();
        let (method, params) = calls.first().ok_or("no call")?;
        assert_eq!(calls.len(), 1);
        assert_eq!(method, "vault.grant.revoke");
        assert_eq!(params.get("pairing"), Some(&json!(true)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn registering_keeps_one_private_key_per_name_and_prints_the_public_half_only() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rkvc-agents-{}", std::process::id()));
        let _left = std::fs::remove_dir_all(&dir);
        let out = register(&dir, "muse", Some("muse-svc"))?;
        let path = dir.join("muse").join(KEY_FILE);
        let secret = std::fs::read_to_string(&path)?;
        assert!(!out.to_string().contains(&secret));
        assert_eq!(
            std::fs::metadata(&path)?.permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(register(&dir, "muse", None), Err("exists".to_string()));
        assert_eq!(registered(&dir), ["muse"]);
        assert_eq!(
            out.get("public_key"),
            Some(&json!(key_of(&dir, None)?.public_key()))
        );
        register(&dir, "second", None)?;
        assert_eq!(key_of(&dir, None).err(), Some("agent_needed".to_string()));
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
