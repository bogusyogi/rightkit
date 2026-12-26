//! The pairing commands of a command line: what each asks the engine, checks and reads from stdin.
//! The host words what is shown, through [`Said`], and what is refused, through [`Why`].

use std::io::IsTerminal;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_app_cli::engine::Failure;
use serde_json::{Value, json};

use crate::join_request::{self, Asked};

/// The host's engine method names.
pub struct Methods<'a> {
    pub identity: &'a str,
    pub join_request: &'a str,
    pub join_status: &'a str,
    pub join: &'a str,
    pub pair_join: &'a str,
    pub pair_code: &'a str,
    pub role_set: &'a str,
}

/// The `device.*` methods the pairing commands call.
pub const DEVICE_METHODS: Methods<'static> = Methods {
    identity: "device.identity",
    join_request: "device.join.request",
    join_status: "device.join.request.status",
    join: "device.join",
    pair_join: "device.pair.join",
    pair_code: "device.pair.code",
    role_set: "device.role.set",
};

/// How long an unseen invite is waited on.
pub const UNSEEN_AFTER: Duration = Duration::from_secs(25);
/// The wait for one join call's answer.
pub const JOIN_WAIT: Duration = Duration::from_secs(100);
/// The client-side invite deadline when the queued answer names none.
const DEFAULT_INVITE_WINDOW_MS: u64 = 10 * 60 * 1000;

/// What a `device` command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceCommand<'a> {
    Help,
    /// This device's identity, as the engine answers it.
    Identity,
    /// This device's endpoint id alone.
    RelayId,
    List,
    Guests,
    GuestsStopAll,
    Invite,
    Join(&'a str),
    Reject(&'a str),
    Revoke(&'a str),
    Role {
        device: &'a str,
        role: &'a str,
    },
}

/// Why a `device` command line was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadDevice<'a> {
    /// `command` takes no arguments.
    Arguments(&'a str),
    Guests,
    /// There is no `pair` command: an invite adds a device.
    Pair,
    /// There is no `approve` command: the owner approves on the host.
    Approve,
    Join,
    Reject,
    Revoke,
    Role,
    Unknown(&'a str),
}

impl<'a> DeviceCommand<'a> {
    /// Reads the words after `device`.
    pub fn parse(arguments: &'a [String]) -> Result<Self, BadDevice<'a>> {
        let help = |word: &String| matches!(word.as_str(), "--help" | "-h");
        let Some((command, rest)) = arguments.split_first() else {
            return Ok(Self::Help);
        };
        let command = command.as_str();
        if matches!(command, "help" | "--help" | "-h") || rest.iter().any(help) {
            return Ok(Self::Help);
        }
        let none = |parsed: Self| {
            if rest.is_empty() {
                Ok(parsed)
            } else {
                Err(BadDevice::Arguments(command))
            }
        };
        let one = |bad: BadDevice<'a>| match rest {
            [word] => Ok(word.as_str()),
            _ => Err(bad),
        };
        match command {
            "id" => none(Self::Identity),
            "relay-id" => none(Self::RelayId),
            "list" => none(Self::List),
            "guests" => match rest {
                [] => Ok(Self::Guests),
                [verb] if verb == "stop-all" => Ok(Self::GuestsStopAll),
                _ => Err(BadDevice::Guests),
            },
            "invite" => none(Self::Invite),
            "pair" => Err(BadDevice::Pair),
            "join" => one(BadDevice::Join).map(Self::Join),
            "reject" => one(BadDevice::Reject).map(Self::Reject),
            "revoke" => one(BadDevice::Revoke).map(Self::Revoke),
            "role" => match rest {
                [device, role] if matches!(role.as_str(), "server" | "computer") => {
                    Ok(Self::Role { device, role })
                }
                _ => Err(BadDevice::Role),
            },
            "approve" => Err(BadDevice::Approve),
            other => Err(BadDevice::Unknown(other)),
        }
    }

    /// The method and params of a command that is one plain engine call.
    pub fn request(&self) -> Option<(&'static str, Value)> {
        Some(match self {
            Self::Identity => ("device.identity", json!({})),
            Self::List => ("device.list", json!({})),
            Self::Guests => ("device.guest.list", json!({})),
            Self::GuestsStopAll => ("device.guest.stop_all", json!({})),
            Self::Reject(id) => ("device.pair.reject", json!({ "pairingId": id })),
            Self::Revoke(id) => ("device.revoke", json!({ "deviceId": id })),
            _ => return None,
        })
    }
}

/// Where a join by code stands, from the host's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinState<'a> {
    Paired,
    AwaitingApproval,
    Other(Option<&'a str>),
}

pub fn join_state(answer: &Value) -> JoinState<'_> {
    match answer.get("state").and_then(Value::as_str) {
        Some("paired") => JoinState::Paired,
        Some("awaiting-approval") => JoinState::AwaitingApproval,
        other => JoinState::Other(other),
    }
}

/// One engine call; the last value replaces the usual wait for the answer.
pub type EngineCall<'a> = dyn Fn(&str, Value, Option<Duration>) -> Result<Value, Failure> + 'a;

pub struct Pairing<'a> {
    pub methods: Methods<'a>,
    /// The start of a join command's token.
    pub token_prefix: &'a str,
    /// How long an unseen invite is waited on.
    pub unseen_after: Duration,
    /// How long the engine may take to join with a token.
    pub join_wait: Duration,
    pub call: &'a EngineCall<'a>,
}

/// Something to show while a command runs.
pub enum Said<'a> {
    /// The invite is filed and the owner has not answered.
    InviteWaiting,
    /// The host is reached and its code is about to be read.
    Connected {
        host_name: Option<&'a str>,
        fingerprint: Option<&'a str>,
        seconds_left: Option<u64>,
        /// Standard input is a terminal.
        interactive: bool,
    },
    /// The engine wants the owner's PIN.
    AskPin { interactive: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The engine returned no valid endpoint id.
    NoEndpointId,
    /// Nothing on this computer is showing the invite to its owner.
    Unseen,
    Locked,
    Declined,
    Expired,
    Lost,
    /// What was given to `join` is not an endpoint id.
    NotAnEndpointId,
    /// The code is not the right digits.
    BadCode,
    /// The engine returned no pairing id for the join.
    NoPairingId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    JoinCommand,
    Code,
    Pin,
}

/// Why a command stopped.
#[derive(Debug)]
pub enum Stopped {
    /// An engine call to `method` failed.
    Engine { method: String, failure: Failure },
    /// Refused before or after an engine call to `method`.
    Refused { method: String, why: Why },
    /// The answer to `method` does not say what happened: the engine may have acted.
    Unknown { method: String, why: Why },
    /// Standard input could not be read.
    Unread { input: Input, error: String },
    /// The system could not make a random request id.
    Random,
}

/// What a join with a token answered.
pub struct Joined<'a> {
    pub host_name: Option<&'a str>,
    pub check_code: Option<&'a str>,
    /// The code of a failed relay enrolment.
    pub relay_not_enrolled: Option<&'a str>,
    /// Set when the relay was not saved; the engine's warning, when it gave one.
    pub relay_not_kept: Option<Option<&'a str>>,
}

pub fn joined(answer: &Value) -> Joined<'_> {
    let enrol_failed = answer
        .get("relayEnrol")
        .and_then(|e| e.get("state"))
        .and_then(Value::as_str)
        == Some("failed");
    Joined {
        host_name: answer.get("hostName").and_then(Value::as_str),
        check_code: answer.get("checkCode").and_then(Value::as_str),
        relay_not_enrolled: enrol_failed
            .then(|| answer["relayEnrol"]["code"].as_str().unwrap_or("unknown")),
        relay_not_kept: (answer.get("relayKept").and_then(Value::as_bool) == Some(false))
            .then(|| answer["warning"].as_str()),
    }
}

/// How a join by code ended.
pub enum Join {
    /// Joined with a token; read it with [`joined`].
    Token(Value),
    /// The code was sent; `host_name` is what the host called itself.
    Code {
        answer: Value,
        host_name: Option<String>,
    },
}

fn read_line(input: Input) -> Result<String, Stopped> {
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|error| Stopped::Unread {
            input,
            error: error.to_string(),
        })?;
    Ok(line)
}

fn engine(method: &str) -> impl FnOnce(Failure) -> Stopped {
    let method = method.to_string();
    move |failure| Stopped::Engine { method, failure }
}

fn refused(method: &str, why: Why) -> Stopped {
    Stopped::Refused {
        method: method.to_string(),
        why,
    }
}

/// The invite's deadline: the host's `expiresAtMs` (an explicit 0 stays 0), else the default window.
fn invite_deadline(queued: &Value, now_ms: u64) -> u64 {
    match queued.get("expiresAtMs").and_then(Value::as_u64) {
        Some(expires) => expires,
        None => now_ms.saturating_add(DEFAULT_INVITE_WINDOW_MS),
    }
}

fn remaining_seconds(expires_at_ms: Option<u64>) -> Option<u64> {
    let expires = expires_at_ms?;
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis(),
    )
    .ok()?;
    Some(expires.saturating_sub(now) / 1000)
}

impl Pairing<'_> {
    fn ask(&self, method: &str, params: Value) -> Result<Value, Stopped> {
        (self.call)(method, params, None).map_err(engine(method))
    }

    /// This device's endpoint id, checked: the engine's answer value.
    pub fn relay_id(&self) -> Result<String, Stopped> {
        let method = self.methods.identity;
        let answer = self.ask(method, json!({}))?;
        answer
            .get("endpointId")
            .and_then(Value::as_str)
            .filter(|id| {
                join_request::endpoint_id(id).is_some_and(|hex| hex.eq_ignore_ascii_case(id))
            })
            .map(str::to_string)
            .ok_or_else(|| refused(method, Why::NoEndpointId))
    }

    /// Files an invite under a random id and waits for the owner; the engine's ready answer.
    pub fn invite(&self, say: impl Fn(Said<'_>)) -> Result<Value, Stopped> {
        let request = self.methods.join_request;
        let status = self.methods.join_status;
        let mut bytes = [0u8; 16];
        rightkit_crypto::random_fill(&mut bytes).map_err(|_| Stopped::Random)?;
        let id = rightkit_crypto::hex_encode(&bytes);
        let queued = self.ask(request, json!({ "requestId": id }))?;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let expires = invite_deadline(&queued, now_ms);
        say(Said::InviteWaiting);
        let asked = join_request::await_answer(
            expires,
            self.unseen_after,
            || (self.call)(status, json!({ "requestId": id }), None),
            || {
                rightkit_wait::named("the owner to answer the device invite")
                    .settle(Duration::from_millis(1000));
            },
        )
        .map_err(engine(status))?;
        let why = match asked {
            Asked::Ready(answer) => return Ok(answer),
            Asked::Unseen => Why::Unseen,
            Asked::Denied { locked: true } => Why::Locked,
            Asked::Denied { locked: false } => Why::Declined,
            Asked::Expired => Why::Expired,
            Asked::Lost => Why::Lost,
        };
        Err(refused(status, why))
    }

    fn join_token(&self, argument: &str) -> Result<Value, Stopped> {
        let method = self.methods.join;
        let mut token = argument.trim().to_string();
        if token == "-" {
            token = read_line(Input::JoinCommand)?;
        }
        (self.call)(
            method,
            json!({ "token": token.trim() }),
            Some(self.join_wait),
        )
        .map_err(engine(method))
    }

    /// Joins with a token (given, or `-` for stdin) or with the host's endpoint id and the code
    /// read from stdin.
    pub fn join(&self, target: &str, say: impl Fn(Said<'_>)) -> Result<Join, Stopped> {
        if target.trim().starts_with(self.token_prefix) || target.trim() == "-" {
            return self.join_token(target).map(Join::Token);
        }
        let pair_join = self.methods.pair_join;
        let pair_code = self.methods.pair_code;
        let Some(host) = join_request::endpoint_id(target) else {
            return Err(refused(pair_join, Why::NotAnEndpointId));
        };
        let joined = self.ask(pair_join, json!({ "host": host }))?;
        let Some(pairing_id) = joined.get("pairingId").and_then(Value::as_str) else {
            // The session may have been opened, so this is not a refusal.
            return Err(Stopped::Unknown {
                method: pair_join.to_string(),
                why: Why::NoPairingId,
            });
        };
        let host_name = joined.get("hostName").and_then(Value::as_str);
        say(Said::Connected {
            host_name,
            fingerprint: joined.get("hostFingerprint").and_then(Value::as_str),
            seconds_left: remaining_seconds(joined.get("expiresAtMs").and_then(Value::as_u64)),
            interactive: std::io::stdin().is_terminal(),
        });
        let code = read_line(Input::Code)?;
        let Some(digits) = join_request::pairing_code(&code) else {
            return Err(refused(pair_code, Why::BadCode));
        };
        let answer = self.ask(
            pair_code,
            json!({ "pairingId": pairing_id, "code": digits }),
        )?;
        Ok(Join::Code {
            answer,
            host_name: host_name.map(str::to_string),
        })
    }

    /// Sets a device's role, asking for the PIN only when the engine demands it.
    pub fn set_role(
        &self,
        device_id: &str,
        role: &str,
        say: impl Fn(Said<'_>),
    ) -> Result<Value, Stopped> {
        let method = self.methods.role_set;
        let mut params = json!({ "deviceId": device_id, "role": role });
        let mut answer = (self.call)(method, params.clone(), None);
        if let Err(Failure::Refused { code, .. }) = &answer
            && code == "unlock_needs_auth"
        {
            say(Said::AskPin {
                interactive: std::io::stdin().is_terminal(),
            });
            let pin = read_line(Input::Pin)?;
            params["pin"] = json!(pin.trim());
            answer = (self.call)(method, params, None);
        }
        answer.map_err(engine(method))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_answered_without_a_pairing_id_is_unknown_and_asks_for_no_code() {
        let asked = std::cell::RefCell::new(Vec::new());
        let call = |method: &str, _: Value, _: Option<Duration>| {
            asked.borrow_mut().push(method.to_string());
            Ok::<Value, Failure>(json!({}))
        };
        let pairing = Pairing {
            methods: DEVICE_METHODS,
            token_prefix: "join:",
            unseen_after: Duration::ZERO,
            join_wait: Duration::ZERO,
            call: &call,
        };
        let stopped = pairing.join(&"a".repeat(64), |_| panic!("nothing to show"));
        assert!(matches!(
            stopped,
            Err(Stopped::Unknown {
                why: Why::NoPairingId,
                ..
            })
        ));
        assert_eq!(asked.into_inner(), [DEVICE_METHODS.pair_join]);
    }

    #[test]
    fn an_invite_without_a_host_deadline_gets_the_default_window_and_an_explicit_zero_stays() {
        let unset = json!({ "requestId": "x" });
        assert_eq!(
            invite_deadline(&unset, 1_000),
            1_000 + DEFAULT_INVITE_WINDOW_MS
        );
        let zero = json!({ "expiresAtMs": 0 });
        assert_eq!(invite_deadline(&zero, 1_000), 0);
    }
}
