//! Which calls of an agent run are effects, what a later read-back looks for and whether it proves the effect
//! happened: the [`EffectRules`] of the tools in [`crate::agent_catalog`].

use rightkit_agent_task_contract::{EffectClass, ObservedOutcome};
use rightkit_agent_task_journal::effect_ledger::{EffectRules, Read};
use rightkit_fs::digest::sha256_bytes;
use serde_json::{Value, json};

use crate::agent_catalog::{DEFINITE_REFUSALS, NO_EFFECT_CODES};

/// What the effect ledger needs to know about the calls of an agent run.
pub struct Rules;

impl EffectRules for Rules {
    fn class_of(&self, method: &str, args: &Value) -> Option<EffectClass> {
        match method {
            "google.mail_send" | "google.calendar_add" => Some(EffectClass::Publication),
            "browser.do" => match args["action"]["type"].as_str() {
                Some("click" | "press") => Some(EffectClass::Publication),
                _ => None,
            },
            "payment.fill" => Some(EffectClass::Spend),
            "files.manage" => match args["op"].as_str() {
                Some("trash") => Some(EffectClass::IrreversibleDestruction),
                _ => None,
            },
            "term.exec" | "term.write" | "screen.act" => Some(EffectClass::IrreversibleDestruction),
            _ => None,
        }
    }

    fn expected(&self, method: &str, args: &Value, read: &Read<'_>) -> Option<Value> {
        let asked = |key: &str| args[key].as_str().unwrap_or_default();
        match method {
            "files.manage" => std::path::Path::new(asked("path"))
                .is_absolute()
                .then(|| json!({"method": method, "path": asked("path")})),
            "google.mail_send" => asked("bcc").trim().is_empty().then(|| {
                json!({
                    "method": method,
                    "subject": sha256_bytes(asked("subject").as_bytes()),
                    "to": addresses(asked("to")),
                    "cc": addresses(asked("cc")),
                    "body": words(asked("body")),
                })
            }),
            "google.calendar_add" => {
                let mut want = json!({
                    "method": method,
                    "summary": sha256_bytes(asked("summary").as_bytes()),
                    "location": sha256_bytes(asked("location").as_bytes()),
                    "timeMin": args["start"],
                    "timeMax": args["end"],
                    "start": instant(&args["start"])?,
                    "end": instant(&args["end"])?,
                });
                let before = entries(&want, read)?;
                want["before"] = json!(before);
                Some(want)
            }
            _ => None,
        }
    }

    fn observe(
        &self,
        want: &Value,
        since_ms: u64,
        read: &Read<'_>,
    ) -> (ObservedOutcome, Option<String>) {
        let unknown = (ObservedOutcome::Unknown, None);
        match want["method"].as_str() {
            Some("files.manage") => {
                let path = std::path::Path::new(want["path"].as_str().unwrap_or_default());
                match std::fs::symlink_metadata(path) {
                    Ok(_) => (ObservedOutcome::NotHappened, None),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        (ObservedOutcome::Happened, None)
                    }
                    Err(_) => unknown,
                }
            }
            Some("google.mail_send") => {
                let Some(listed) = read("google_mail_list", json!({"label": "SENT", "limit": 25}))
                else {
                    return unknown;
                };
                let since = i64::try_from(since_ms).unwrap_or(i64::MAX) - CLOCK_SLACK_MS;
                listed["messages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|message| {
                        message["internalDateMs"]
                            .as_i64()
                            .is_some_and(|at| at >= since)
                            && want["subject"]
                                == sha256_bytes(
                                    message["subject"]["text"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .as_bytes(),
                                )
                    })
                    .filter_map(|message| message["id"].as_str())
                    .find(|id| {
                        read("google_mail_read", json!({"id": id, "maxChars": 12000}))
                            .is_some_and(|message| same_mail(&message, want))
                    })
                    .map_or(unknown, |id| {
                        (ObservedOutcome::Happened, Some(id.to_string()))
                    })
            }
            Some("google.calendar_add") => {
                let (Some(now), Some(before)) = (entries(want, read), want["before"].as_array())
                else {
                    return unknown;
                };
                now.into_iter()
                    .find(|id| !before.iter().any(|old| old == id.as_str()))
                    .map_or(unknown, |id| (ObservedOutcome::Happened, Some(id)))
            }
            _ => unknown,
        }
    }

    fn rechecked(&self, method: &str) -> bool {
        method == "files.manage"
    }

    fn no_effect(&self, code: &str) -> bool {
        NO_EFFECT_CODES.contains(&code) || DEFINITE_REFUSALS.contains(&code)
    }

    fn outside_ref(&self, answer: &Value) -> Option<String> {
        answer["messageId"]
            .as_str()
            .or_else(|| answer["eventId"].as_str())
            .or_else(|| answer["id"].as_str())
            .map(str::to_string)
    }
}

const CLOCK_SLACK_MS: i64 = 60 * 1000;

fn words(text: &str) -> String {
    sha256_bytes(
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .as_bytes(),
    )
}

fn instant(value: &Value) -> Option<i64> {
    value
        .as_str()
        .and_then(rightkit_time::DateTime::parse_rfc3339)
        .map(|time| time.unix_seconds())
}

fn entries(want: &Value, read: &Read<'_>) -> Option<Vec<String>> {
    let listed = read(
        "google_calendar_list",
        json!({"timeMin": want["timeMin"], "timeMax": want["timeMax"], "limit": 200}),
    )?;
    if listed["truncated"].as_bool() != Some(false) {
        return None;
    }
    let text = |field: &Value| sha256_bytes(field["text"].as_str().unwrap_or_default().as_bytes());
    Some(
        listed["events"]
            .as_array()?
            .iter()
            .filter(|event| {
                event["attendeeCount"].as_u64() == Some(0)
                    && want["summary"] == text(&event["summary"])
                    && want["location"] == text(&event["location"])
                    && instant(&event["start"]) == want["start"].as_i64()
                    && instant(&event["end"]) == want["end"].as_i64()
            })
            .filter_map(|event| event["id"].as_str().map(str::to_string))
            .collect(),
    )
}

fn whole(field: &Value) -> Option<&str> {
    (field["truncated"].as_bool() == Some(false))
        .then(|| field["text"].as_str())
        .flatten()
}

fn addresses(list: &str) -> std::collections::BTreeSet<String> {
    list.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '<' | '>' | '"' | '(' | ')'))
        .filter(|part| part.contains('@'))
        .map(str::to_ascii_lowercase)
        .collect()
}

fn same_mail(message: &Value, want: &Value) -> bool {
    let (Some(to), Some(cc), Some(body)) = (
        whole(&message["to"]),
        whole(&message["cc"]),
        whole(&message["body"]),
    ) else {
        return false;
    };
    let sent_to = addresses(to);
    !sent_to.is_empty()
        && want["to"] == json!(sent_to)
        && want["cc"] == json!(addresses(cc))
        && want["body"] == words(body)
}
