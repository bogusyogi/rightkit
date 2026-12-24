//! The agent's browser command line: its arguments as requests, and the waits for the owner.

use std::time::Duration;

use rightkit_app_cli::engine::Failure;
use rightkit_app_cli::request::{self, WAIT_CALL_MS};
use serde_json::{Value, json};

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
