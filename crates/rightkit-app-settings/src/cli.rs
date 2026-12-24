//! The command-line client of a settings owner that is another process: values are read from the
//! state file it publishes, and a change is handed to it through the engine, then settled into
//! changed, adjusted, stale, refused or unconfirmed. The host names itself and its owner process.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rightkit_app_cli::engine::Failure;
use serde_json::{json, Map, Value};

use crate::{
    check_order, close_matches, handed_from_reply, leading, parse_value_like as parse_value,
    published_gauges, same_value as same, settle_shown, settle_value, show_value as show, BadOrder,
    ChangeOutcome, Gauge, Handed,
};

/// The host's names, limits and ways of reaching the owner of the settings.
#[derive(Clone, Copy)]
pub struct Owner<'a> {
    /// The command the person typed.
    pub program: &'a str,
    /// The name a failed write to stdout is reported under.
    pub label: &'a str,
    pub app: &'a str,
    /// What the owning process is called, after the app's name.
    pub owner: &'a str,
    pub state_file: &'a str,
    pub state_schema: &'a str,
    /// The `product` the state file must name.
    pub product: &'a str,
    /// The engine method that takes a command for the owner.
    pub submit_method: &'a str,
    /// How long the state file is watched for a change.
    pub confirm_for: Duration,
    pub poll_every: Duration,
    /// How long the owner may take to answer a command.
    pub answer_wait: Duration,
    /// The same for a change the owner may ask a person about.
    pub owner_wait: Duration,
    pub reply_margin: Duration,
    /// The exit code when the engine is not running.
    pub down_exit: u8,
    pub submit: fn(&str, Value, Duration) -> Result<Value, Failure>,
    pub state_dir: fn() -> Result<PathBuf, String>,
    pub read_state: fn(&Path) -> Result<Option<Value>, ()>,
    /// Whether the owning process is known not to be running.
    pub is_down: fn() -> bool,
    /// The refusal of a key this command may never change.
    pub owner_only: fn(&str) -> Option<String>,
    /// What to say for an unpublished key that another command sets.
    pub elsewhere: fn(&str) -> Option<String>,
}

/// Removes the subcommand: the first word, unless it is an option.
pub fn take_command(args: &mut Vec<String>) -> Option<String> {
    args.first()
        .is_some_and(|first| !first.starts_with('-'))
        .then(|| args.remove(0))
}

/// The positionals and whether `--yes` was given; only `set` and `gauges` take it.
pub fn take_positionals(
    program: &str,
    command: Option<&str>,
    args: Vec<String>,
) -> Result<(Vec<String>, bool), String> {
    let (flags, positional): (Vec<String>, Vec<String>) =
        args.into_iter().partition(|arg| arg.starts_with("--"));
    if let Some(arg) = flags.iter().find(|flag| *flag != "--yes") {
        return Err(format!(
            "unknown option {arg}; try {program} settings --help"
        ));
    }
    let yes = !flags.is_empty();
    if yes && !matches!(command, Some("set" | "gauges")) {
        return Err(format!(
            "--yes applies only to {program} settings set and {program} settings gauges"
        ));
    }
    Ok((positional, yes))
}

/// `set <key> <value…>`. `usage` answers a missing key or value.
pub fn set(
    o: &Owner<'_>,
    positional: &[String],
    yes: bool,
    machine: bool,
    usage: &str,
) -> Result<u8, String> {
    let Owner {
        program,
        app,
        owner,
        state_file,
        ..
    } = *o;
    let (key, words) = match positional.split_first() {
        Some((key, words)) if !words.is_empty() => (key.as_str(), words),
        _ => return Err(usage.into()),
    };
    if let Some(refusal) = (o.owner_only)(key) {
        return Err(refusal);
    }
    let text = words.join(" ");
    let (dir, settings) = published(o)?;
    let current = settings
        .get(key)
        .ok_or_else(|| unknown_key(o, key, &settings))?;
    let new = parse_value(&text, current).map_err(|why| format!("{key} {why}"))?;

    if same(current, &new) {
        outcome(
            o.label,
            machine,
            json!({"key": key, "value": new, "applied": false, "status": "unchanged"}),
            format!("{key} is already {}; nothing sent", show(&new)),
        );
        return Ok(0);
    }
    if !yes {
        outcome(
            o.label,
            machine,
            json!({"key": key, "from": current, "to": new, "applied": false, "status": "dry run"}),
            format!(
                "would change {key}: {} -> {}\nnothing sent; add --yes to hand the change to the {app} {owner}",
                show(current),
                show(&new)
            ),
        );
        return Ok(0);
    }

    let handed = hand_over(
        o,
        &json!({"command": "set", "key": key, "value": new}),
        o.owner_wait,
    )?;
    let settled = settle_value(
        &handed,
        current,
        || wait_for(o, &dir, key, &new),
        || {
            published(o)
                .ok()
                .and_then(|(_, now)| now.get(key).cloned())
                .unwrap_or(Value::Null)
        },
    );
    match settled {
        ChangeOutcome::OwnerDown => Ok(o.down_exit),
        ChangeOutcome::Refused { status, reason } => Ok(refused_change(
            o,
            machine,
            key,
            json!({"key": key, "from": current, "to": new, "applied": false, "status": status, "reason": reason}),
            &status,
            &reason,
        )),
        ChangeOutcome::Changed => {
            outcome(
                o.label,
                machine,
                json!({"key": key, "from": current, "to": new, "applied": true, "status": "changed"}),
                format!("changed: {key}: {} -> {}", show(current), show(&new)),
            );
            Ok(0)
        }
        ChangeOutcome::Stale(shown) => {
            outcome(
                o.label,
                machine,
                json!({"key": key, "from": current, "to": new, "now": shown, "applied": false, "status": "sent, not confirmed", "reason": "snapshot_stale"}),
                format!(
                    "sent, not confirmed: the {owner} answered, but {state_file} still shows {key} = {}; the {owner} may not have saved its snapshot (check `{program} settings get {key}` before sending again)",
                    show(&shown)
                ),
            );
            Ok(3)
        }
        ChangeOutcome::Adjusted(shown) => {
            outcome(
                o.label,
                machine,
                json!({"key": key, "from": current, "to": new, "now": shown, "applied": false, "status": "adjusted"}),
                format!(
                    "adjusted: the {owner} accepted {key} but shows {} instead of {}",
                    show(&shown),
                    show(&new)
                ),
            );
            Ok(4)
        }
        ChangeOutcome::Unconfirmed => Ok(unconfirmed_change(
            o,
            machine,
            json!({"key": key, "from": current, "to": new, "applied": false, "status": "sent, not confirmed"}),
            &format!("{key} = {}", show(&new)),
            &format!("get {key}"),
        )),
    }
}
/// The gauges the owner publishes.
pub fn gauge_rows(o: &Owner<'_>) -> Result<Vec<Gauge>, String> {
    let (_, state) = published_state(o)?;
    published_gauges(&state).ok_or_else(|| {
        format!(
            "the {}'s snapshot publishes no gauges; update {} and try again",
            o.owner, o.app
        )
    })
}

fn unknown_gauge(o: &Owner<'_>, id: &str, gauges: &[Gauge]) -> String {
    let ids: Vec<&str> = gauges.iter().map(|g| g.id.as_str()).collect();
    format!(
        "no gauge \"{id}\"; the {}'s gauges are {}; try {} settings gauges list",
        o.owner,
        ids.join(", "),
        o.program
    )
}

pub fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// `gauges on|off <id>`.
pub fn gauge_connect(
    o: &Owner<'_>,
    id: &str,
    wanted: bool,
    yes: bool,
    machine: bool,
) -> Result<u8, String> {
    let all = gauge_rows(o)?;
    let current = all
        .iter()
        .find(|g| g.id == id)
        .ok_or_else(|| unknown_gauge(o, id, &all))?
        .on;
    let name = format!("gauge {id}");
    if current == wanted {
        outcome(
            o.label,
            machine,
            json!({"gauge": id, "on": wanted, "applied": false, "status": "unchanged"}),
            format!("{name} is already {}; nothing sent", on_off(wanted)),
        );
        return Ok(0);
    }
    if !yes {
        outcome(
            o.label,
            machine,
            json!({"gauge": id, "from": current, "to": wanted, "applied": false, "status": "dry run"}),
            format!(
                "would change {name}: {} -> {}\nnothing sent; add --yes to hand the change to the {} {}",
                on_off(current),
                on_off(wanted),
                o.app,
                o.owner
            ),
        );
        return Ok(0);
    }
    let body = |status: &str, reason: &str| json!({"gauge": id, "from": current, "to": wanted, "applied": false, "status": status, "reason": reason});
    gauge_finish(
        o,
        &json!({"command": "connect", "provider": id, "value": wanted}),
        machine,
        &name,
        &body,
        || {
            gauge_rows(o)
                .ok()
                .and_then(|now| now.iter().find(|g| g.id == id).map(|g| g.on))
                == Some(wanted)
        },
        GaugeDone {
            done: json!({"gauge": id, "from": current, "to": wanted, "applied": true, "status": "changed"}),
            done_line: format!("changed: {name}: {} -> {}", on_off(current), on_off(wanted)),
        },
    )
}

/// `gauges order <id>…`.
pub fn gauge_order(o: &Owner<'_>, ids: &[&str], yes: bool, machine: bool) -> Result<u8, String> {
    let all = gauge_rows(o)?;
    check_order(ids, &all).map_err(|bad| match bad {
        BadOrder::Unknown(id) => unknown_gauge(o, &id, &all),
        BadOrder::Twice(id) => format!("gauge \"{id}\" is listed twice"),
    })?;
    let wanted: Vec<&str> = ids.to_vec();
    let current = leading(&all, wanted.len());
    if current == wanted {
        outcome(
            o.label,
            machine,
            json!({"gauges": wanted, "applied": false, "status": "unchanged"}),
            format!(
                "the gauges already start {}; nothing sent",
                wanted.join(", ")
            ),
        );
        return Ok(0);
    }
    if !yes {
        outcome(
            o.label,
            machine,
            json!({"from": current, "to": wanted, "applied": false, "status": "dry run"}),
            format!(
                "would change the gauge order: {} -> {} (the rest follow)\nnothing sent; add --yes to hand the change to the {} {}",
                current.join(", "),
                wanted.join(", "),
                o.app,
                o.owner
            ),
        );
        return Ok(0);
    }
    let body = |status: &str, reason: &str| json!({"from": current, "to": wanted, "applied": false, "status": status, "reason": reason});
    gauge_finish(
        o,
        &json!({"command": "order", "value": wanted}),
        machine,
        "the gauge order",
        &body,
        || {
            gauge_rows(o)
                .map(|now| leading(&now, wanted.len()) == wanted)
                .unwrap_or(false)
        },
        GaugeDone {
            done: json!({"from": current, "to": wanted, "applied": true, "status": "changed"}),
            done_line: format!(
                "changed: the gauge order: {} -> {}",
                current.join(", "),
                wanted.join(", ")
            ),
        },
    )
}

struct GaugeDone {
    done: Value,
    done_line: String,
}
fn gauge_finish(
    o: &Owner<'_>,
    command: &Value,
    machine: bool,
    name: &str,
    body: &dyn Fn(&str, &str) -> Value,
    shown: impl Fn() -> bool,
    done: GaugeDone,
) -> Result<u8, String> {
    let GaugeDone { done, done_line } = done;
    let Owner { program, owner, .. } = *o;
    let handed = hand_over(o, command, o.answer_wait)?;
    match settle_shown(&handed, o.confirm_for, o.poll_every, shown) {
        ChangeOutcome::OwnerDown => Ok(o.down_exit),
        ChangeOutcome::Refused { status, reason } => Ok(refused_change(
            o,
            machine,
            name,
            body(&status, &reason),
            &status,
            &reason,
        )),
        ChangeOutcome::Changed => {
            outcome(o.label, machine, done, done_line);
            Ok(0)
        }
        ChangeOutcome::Stale(_) | ChangeOutcome::Adjusted(_) => {
            outcome(
                o.label,
                machine,
                body("adjusted", ""),
                format!(
                    "adjusted: the {owner} accepted {name} but shows something else; check `{program} settings gauges list`"
                ),
            );
            Ok(4)
        }
        ChangeOutcome::Unconfirmed => Ok(unconfirmed_change(
            o,
            machine,
            body("sent, not confirmed", ""),
            &format!("{name} changed"),
            "gauges list",
        )),
    }
}

/// Says the owner refused to change `name`, or could not save it; the exit code.
fn refused_change(
    o: &Owner<'_>,
    machine: bool,
    name: &str,
    body: Value,
    status: &str,
    reason: &str,
) -> u8 {
    let owner = o.owner;
    let words = refusal_words(o, reason);
    let line = if status == "not_saved" {
        format!("not_saved: the {owner} applied {name} for now but could not save it ({words})")
    } else {
        format!("{status}: the {owner} did not change {name} ({words})")
    };
    outcome(o.label, machine, body, line);
    1
}

/// Says the state file never showed `expected` and which settings command, `check`, tells; the exit
/// code.
fn unconfirmed_change(
    o: &Owner<'_>,
    machine: bool,
    body: Value,
    expected: &str,
    check: &str,
) -> u8 {
    let Owner {
        program,
        owner,
        state_file,
        ..
    } = *o;
    outcome(
        o.label,
        machine,
        body,
        format!(
            "sent, not confirmed: the {owner} gave no answer and {state_file} did not show {expected} within {} s; check `{program} settings {check}` before sending again",
            o.confirm_for.as_secs()
        ),
    );
    3
}

fn refusal_words(o: &Owner<'_>, reason: &str) -> String {
    let Owner { app, owner, .. } = *o;
    match reason {
        "invalid" => "the value or key is not valid".into(),
        "protected_setting" | "owner_channel_required" => {
            format!("an owner-only setting: change it in {app}'s own settings")
        }
        "last_gauge" => "the last gauge on cannot be turned off".into(),
        "unsupported" => format!("this {owner} does not support the command"),
        "defaults_sync_failed" => "applied live but could not be saved to disk".into(),
        "owner_check_declined" => {
            format!(
                "it makes {app} less protected, and it was not confirmed with Windows Hello or Touch ID"
            )
        }
        "owner_check_unavailable" => {
            format!(
                "it makes {app} less protected, and Windows Hello or Touch ID could not ask you; change it in {app}'s own settings"
            )
        }
        "" => "no reason given".into(),
        other => other.replace('_', " "),
    }
}

/// Hands `command` to the owning process through the engine and waits up to `wait` for its answer.
pub fn hand_over(o: &Owner<'_>, command: &Value, wait: Duration) -> Result<Handed, String> {
    let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
    let params = json!({ "command": command, "waitMs": wait_ms });
    let reply = match (o.submit)(o.submit_method, params, wait + o.reply_margin) {
        Ok(reply) => reply,
        Err(Failure::Unreachable(why)) => {
            eprintln!(
                "{}",
                json!({
                    "error": format!("{app}'s background engine did not answer, so nothing was sent; open {app} and try again ({why})", app = o.app),
                    "code": "engine_unavailable",
                })
            );
            return Ok(Handed::OwnerDown);
        }
        Err(Failure::Unknown(_)) => return Ok(Handed::Unanswered),
        Err(Failure::Refused { code, message }) => return Err(format!("{message} ({code})")),
    };
    handed_from_reply(&reply).ok_or_else(|| {
        format!(
            "the {} {} did not take the command, so nothing was changed; try again",
            o.app, o.owner
        )
    })
}

/// Hands over a command that changes no setting, and says it was sent unless the owner refused it.
pub fn tell(
    o: &Owner<'_>,
    command: &Value,
    machine: bool,
    body: Value,
    line: String,
) -> Result<u8, String> {
    match hand_over(o, command, o.answer_wait)? {
        Handed::OwnerDown => return Ok(o.down_exit),
        Handed::Answered { status, reason } if status == "rejected" => {
            return Err(format!(
                "the {} refused it ({})",
                o.owner,
                refusal_words(o, &reason)
            ));
        }
        Handed::Answered { .. } | Handed::Unanswered => {}
    }
    outcome(o.label, machine, body, line);
    Ok(0)
}

fn outcome(label: &str, machine: bool, body: Value, line: String) {
    if machine {
        rightkit_app_cli::out::write(label, format_args!("{body}"), true);
    } else {
        rightkit_app_cli::out::write(label, format_args!("{line}"), true);
    }
}

/// The settings the owner publishes, and its state folder.
pub fn published(o: &Owner<'_>) -> Result<(PathBuf, Map<String, Value>), String> {
    let (dir, state) = published_state(o)?;
    let settings = state["settings"].as_object().cloned().ok_or_else(|| {
        format!(
            "the {}'s snapshot publishes no settings; update {} and try again",
            o.owner, o.app
        )
    })?;
    Ok((dir, settings))
}

fn published_state(o: &Owner<'_>) -> Result<(PathBuf, Value), String> {
    let Owner {
        app,
        owner,
        state_file,
        ..
    } = *o;
    let dir = (o.state_dir)()?;
    if (o.is_down)() {
        return Err(format!(
            "the {app} {owner} isn't running, so these settings are its last published values; open {app} and try again"
        ));
    }
    let state = (o.read_state)(&dir)
        .map_err(|_| format!("{state_file} isn't readable (not a {app} {owner} snapshot)"))?
        .ok_or_else(|| {
            format!(
                "the {app} {owner} isn't running (it has not published {state_file}); open {app} and try again"
            )
        })?;
    if state["product"] != o.product {
        return Err(format!("{state_file} isn't a {app} {owner} snapshot"));
    }
    Ok((dir, state))
}

/// The keys in order.
pub fn sorted(settings: &Map<String, Value>) -> Vec<&String> {
    let mut keys: Vec<&String> = settings.keys().collect();
    keys.sort();
    keys
}

/// The refusal of a key the owner does not publish, with close matches.
pub fn unknown_key(o: &Owner<'_>, key: &str, settings: &Map<String, Value>) -> String {
    let Owner {
        program,
        app,
        owner,
        ..
    } = *o;
    let close = close_matches(key, settings.keys());
    let head = (o.elsewhere)(key).unwrap_or_else(|| {
        format!(
            "the {app} {owner} does not publish \"{key}\" (no setting by that name; a {owner} built before the key was added does not publish it either)"
        )
    });
    if close.is_empty() {
        format!("{head}; {program} settings list shows the keys it publishes")
    } else {
        format!("{head}; close matches: {}", close.join(", "))
    }
}

fn wait_for(o: &Owner<'_>, dir: &Path, key: &str, wanted: &Value) -> bool {
    crate::wait_for_setting(
        &dir.join(o.state_file),
        o.state_schema,
        key,
        wanted,
        o.confirm_for,
        o.poll_every,
    )
}
