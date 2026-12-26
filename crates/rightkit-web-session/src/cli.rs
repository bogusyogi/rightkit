//! The agent's browser command line: its arguments as requests, and the waits for the owner.

use std::time::Duration;

use rightkit_app_cli::args::CliFailure;
use rightkit_app_cli::engine::Failure;
use rightkit_app_cli::out;
use rightkit_app_cli::request::{self, WAIT_CALL_MS};
use serde_json::{Value, json};

/// How long a request waits for the owner before it is given up.
pub const REQUEST_GIVE_UP: Duration = Duration::from_secs(10 * 60 + 30);
/// How long a sign-in waits for the owner before it is given up.
pub const LOGIN_GIVE_UP: Duration = Duration::from_secs(15 * 60 + 30);

/// What the app supplies to the `browser` command.
pub struct BrowserCli<'a> {
    /// The name a failed write to stdout is reported under.
    pub label: &'a str,
    /// The command the person typed.
    pub command: &'a str,
    pub help: &'a str,
    /// One engine call.
    pub call: fn(&str, Value) -> Result<Value, Failure>,
    /// The chat this command runs in, refusing a `--chat` that names another one.
    pub chat: fn(Option<&str>) -> Result<String, CliFailure>,
}

pub fn run(cli: &BrowserCli<'_>, arguments: Vec<String>) -> Result<(), CliFailure> {
    let Some(command) = arguments.first().map(String::as_str) else {
        cli.print(cli.help);
        return Ok(());
    };
    if matches!(command, "help" | "--help" | "-h") {
        cli.print(cli.help);
        return Ok(());
    }
    let rest = &arguments[1..];
    match command {
        "request" => cli.request(rest),
        "open" => {
            let [session, url] = rest else {
                return Err(cli.usage("open takes <session> <url>"));
            };
            cli.simple("browser.open", json!({ "session": session, "url": url }))
        }
        "observe" => {
            let [session] = rest else {
                return Err(cli.usage("observe takes <session>"));
            };
            cli.simple("browser.observe", json!({ "session": session }))
        }
        "act" => {
            let params = act_params(rest).ok_or_else(|| {
                cli.usage(
                    "act takes <session> click <x> <y> | type <text> | key <name> | scroll <dy>",
                )
            })?;
            cli.simple("browser.act", params)
        }
        "login" => cli.login(rest),
        "end" => {
            let [session] = rest else {
                return Err(cli.usage("end takes <session>"));
            };
            cli.simple("browser.end", json!({ "session": session }))
        }
        "status" => cli.simple("browser.status", json!({})),
        other => Err(format!(
            "unknown browser command: {other} ({} browser --help)",
            cli.command
        )
        .into()),
    }
}

impl BrowserCli<'_> {
    fn print(&self, value: impl std::fmt::Display) {
        out::write(self.label, format_args!("{value}"), true);
    }

    fn usage(&self, words: &str) -> CliFailure {
        format!("{words} ({} browser --help)", self.command).into()
    }

    fn simple(&self, method: &str, params: Value) -> Result<(), CliFailure> {
        self.print((self.call)(method, params)?);
        Ok(())
    }

    fn request(&self, arguments: &[String]) -> Result<(), CliFailure> {
        let asked = site_request(arguments).map_err(|bad| match bad {
            BadRequest::UnknownOption(other) => {
                self.usage(&format!("unknown option for request: {other}"))
            }
            BadRequest::NoValue(flag) => CliFailure::from(format!("{flag} requires a value")),
            BadRequest::Incomplete => self.usage("request needs --site HOST and --reason TEXT"),
        })?;
        let chat = (self.chat)(asked.chat.as_deref())?;
        let answer = await_session(
            &asked,
            &chat,
            REQUEST_GIVE_UP,
            Failure::Refused {
                code: "expired".to_string(),
                message: "nobody approved this request within ten minutes".to_string(),
            },
            "Waiting for the owner to approve",
            "the engine did not return a request id",
            |params| (self.call)("browser.request", params),
        )?;
        self.print(answer);
        Ok(())
    }

    fn login(&self, arguments: &[String]) -> Result<(), CliFailure> {
        let (session, url) =
            login_args(arguments).ok_or_else(|| self.usage("login takes <session> [--url URL]"))?;
        let answer = await_sign_in(
            session,
            url,
            LOGIN_GIVE_UP,
            Failure::Refused {
                code: "owner_timeout".to_string(),
                message: "the owner did not finish signing in within 15 minutes".to_string(),
            },
            "Waiting for the owner to sign in and tap Done.",
            |params| (self.call)("browser.login", params),
        )?;
        self.print(answer);
        Ok(())
    }
}

/// What `request --site … --reason … [--chat …]` asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteRequest {
    pub sites: Vec<String>,
    pub reason: String,
    pub chat: Option<String>,
}

/// Why `request` arguments were refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadRequest {
    UnknownOption(String),
    NoValue(String),
    /// No site or no reason.
    Incomplete,
}

pub fn site_request(arguments: &[String]) -> Result<SiteRequest, BadRequest> {
    let mut sites: Vec<String> = Vec::new();
    let mut reason: Option<String> = None;
    let mut chat: Option<String> = None;
    let mut options = arguments.iter();
    while let Some(flag) = options.next() {
        let value = |options: &mut std::slice::Iter<'_, String>| {
            options
                .next()
                .cloned()
                .ok_or_else(|| BadRequest::NoValue(flag.clone()))
        };
        match flag.as_str() {
            "--site" => sites.push(value(&mut options)?),
            "--reason" => reason = Some(value(&mut options)?),
            "--chat" => chat = Some(value(&mut options)?),
            other => return Err(BadRequest::UnknownOption(other.to_string())),
        }
    }
    let Some(reason) = reason else {
        return Err(BadRequest::Incomplete);
    };
    if sites.is_empty() {
        return Err(BadRequest::Incomplete);
    }
    Ok(SiteRequest {
        sites,
        reason,
        chat,
    })
}

/// The params of `act <session> click <x> <y> | type <text> | key <name> | scroll <dy>`; `None`
/// when the arguments are none of these or a coordinate is not a finite number.
pub fn act_params(arguments: &[String]) -> Option<Value> {
    let [session, verb, rest @ ..] = arguments else {
        return None;
    };
    let number = |text: &String| text.parse::<f64>().ok().filter(|n| n.is_finite());
    let action = match (verb.as_str(), rest) {
        ("click", [x, y]) => json!({ "type": "click", "x": number(x)?, "y": number(y)? }),
        ("type", words) if !words.is_empty() => json!({ "type": "text", "text": words.join(" ") }),
        ("key", [name]) => json!({ "type": "key", "key": name }),
        ("scroll", [dy]) => json!({ "type": "scroll", "dy": number(dy)? }),
        _ => return None,
    };
    Some(json!({ "session": session, "action": action }))
}

/// The session and start address of `login <session> [--url URL]`.
pub fn login_args(arguments: &[String]) -> Option<(&str, Option<&str>)> {
    let [session, rest @ ..] = arguments else {
        return None;
    };
    let url = match rest {
        [] => None,
        [flag, url] if flag == "--url" => Some(url.as_str()),
        _ => return None,
    };
    Some((session, url))
}

/// Files `asked` in the name of `chat` and waits until the owner approves it; the answer is
/// `{"session": …}`. `waiting` is printed before ` (<id>).`.
pub fn await_session(
    asked: &SiteRequest,
    chat: &str,
    give_up: Duration,
    gave_up: Failure,
    waiting: &str,
    missing_id: &str,
    call: impl Fn(Value) -> Result<Value, Failure>,
) -> Result<Value, Failure> {
    let submitted = call(
        json!({ "op": "submit", "sites": asked.sites, "reason": asked.reason, "chat": chat }),
    )?;
    let id = request::id_of(&submitted, missing_id)?;
    eprintln!("{waiting} ({id}).");
    let answer = request::await_answer(
        &id,
        give_up,
        gave_up,
        |answer| answer.get("state").and_then(Value::as_str) == Some("approved"),
        call,
    )?;
    Ok(json!({ "session": answer["session"] }))
}

/// Hands `session` to the owner and waits until it is active again; `gave_up` after `give_up`.
pub fn await_sign_in(
    session: &str,
    url: Option<&str>,
    give_up: Duration,
    gave_up: Failure,
    waiting: &str,
    call: impl Fn(Value) -> Result<Value, Failure>,
) -> Result<Value, Failure> {
    let mut params = json!({ "op": "start", "session": session });
    if let Some(url) = url {
        params["url"] = json!(url);
    }
    call(params)?;
    eprintln!("{waiting}");
    let active = request::wait_until(
        give_up,
        |answer| answer.get("state").and_then(Value::as_str) == Some("active"),
        || call(json!({ "op": "wait", "session": session, "waitMs": WAIT_CALL_MS })),
    )?;
    if active.is_none() {
        return Err(gave_up);
    }
    Ok(json!({ "state": "active" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_coordinate_that_is_not_finite_is_refused() {
        assert!(act_params(&words("s click 1 2")).is_some());
        assert!(act_params(&words("s click inf 2")).is_none());
        assert!(act_params(&words("s scroll NaN")).is_none());
    }
}
