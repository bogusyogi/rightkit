//! The words of a command line read into the params of schedule, rule, sender, signal and fact
//! requests. The host words what was refused.

use rightkit_app_cli::args::{
    self, none_left, take_flag, take_long_value as take, whole_number, BadArgument, BadDuration,
};
use serde_json::{json, Value};

/// Why the arguments were refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadArgs {
    Argument(BadArgument),
    /// Not exactly one id, address or domain.
    OnePattern,
    /// A sender without its category.
    NoCategory,
    /// The `--every` length.
    Every(BadDuration),
    /// `--at` is not Unix seconds.
    At,
    /// Not exactly one of `--daily`, `--every` and `--at`.
    OneTime,
    /// A `--param` that is not `key=value`.
    Param,
    /// Not exactly one of `--on-schedule` and `--on-mail`.
    OneTrigger,
    /// Not exactly one of `--notify` and `--recipe`.
    OneAction,
    /// Not exactly one time of day for the brief.
    BriefTime,
}

impl From<BadArgument> for BadArgs {
    fn from(bad: BadArgument) -> Self {
        Self::Argument(bad)
    }
}

fn limit_param(arguments: &mut Vec<String>) -> Result<Option<i64>, BadArgument> {
    take(arguments, "--limit")?
        .map(|text| whole_number("--limit", &text))
        .transpose()
}

fn one_pattern(arguments: &[String]) -> Result<String, BadArgs> {
    args::sole(arguments, "--").ok_or(BadArgs::OnePattern)
}

/// The params of the signals read.
pub fn signals_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let state = take(&mut arguments, "--state")?;
    let limit = limit_param(&mut arguments)?;
    none_left(&arguments)?;
    let mut params = json!({});
    if let Some(state) = state {
        params["state"] = json!(state);
    }
    if let Some(limit) = limit {
        params["limit"] = json!(limit);
    }
    Ok(params)
}

/// The params of the facts read.
pub fn facts_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let signal = take(&mut arguments, "--signal")?;
    let limit = limit_param(&mut arguments)?;
    none_left(&arguments)?;
    let mut params = json!({});
    if let Some(signal) = signal {
        params["signal"] = json!(signal);
    }
    if let Some(limit) = limit {
        params["limit"] = json!(limit);
    }
    Ok(params)
}

/// The params that put one address or domain on a sender list.
pub fn sender_set_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let category = take(&mut arguments, "--as")?.ok_or(BadArgs::NoCategory)?;
    let note = take(&mut arguments, "--note")?;
    let pattern = one_pattern(&arguments)?;
    let mut params = json!({ "pattern": pattern, "category": category });
    if let Some(note) = note {
        params["note"] = json!(note);
    }
    Ok(params)
}

/// The params of a new schedule: exactly one of daily, every or once.
pub fn schedule_add_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let daily = take(&mut arguments, "--daily")?;
    let every = take(&mut arguments, "--every")?;
    let at = take(&mut arguments, "--at")?;
    let zone = take(&mut arguments, "--zone")?;
    let label = take(&mut arguments, "--label")?;
    let misfire = take(&mut arguments, "--misfire")?;
    let id = one_pattern(&arguments)?;
    let mut params = json!({ "id": id });
    match (daily, every, at) {
        (Some(time), None, None) => {
            params["kind"] = json!("daily");
            params["time"] = json!(time);
            if let Some(zone) = zone {
                params["zone"] = json!(zone);
            }
        }
        (None, Some(every), None) => {
            params["kind"] = json!("interval");
            params["everySeconds"] = json!(args::duration_secs(&every).map_err(BadArgs::Every)?);
        }
        (None, None, Some(at)) => {
            params["kind"] = json!("once");
            params["atUnix"] = json!(at.parse::<i64>().map_err(|_| BadArgs::At)?);
        }
        _ => return Err(BadArgs::OneTime),
    }
    if let Some(label) = label {
        params["label"] = json!(label);
    }
    if let Some(misfire) = misfire {
        params["misfire"] = json!(misfire);
    }
    Ok(params)
}

/// The params of a proposed rule: one trigger and one action.
pub fn rule_propose_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let on_schedule = take(&mut arguments, "--on-schedule")?;
    let category = take(&mut arguments, "--category")?;
    let from = take(&mut arguments, "--from")?;
    let on_mail = take_flag(&mut arguments, "--on-mail");
    let notify = take(&mut arguments, "--notify")?;
    let recipe = take(&mut arguments, "--recipe")?;
    let mut recipe_params = serde_json::Map::new();
    while let Some(pair) = take(&mut arguments, "--param")? {
        let (key, value) = pair.split_once('=').ok_or(BadArgs::Param)?;
        recipe_params.insert(key.to_string(), json!(value));
    }
    let id = one_pattern(&arguments)?;
    let trigger = match (on_schedule, on_mail) {
        (Some(schedule_id), false) => json!({ "type": "schedule", "schedule_id": schedule_id }),
        (None, true) => {
            let mut trigger = json!({ "type": "mail" });
            if let Some(category) = category {
                trigger["category"] = json!(category);
            }
            if let Some(from) = from {
                trigger["sender"] = json!(from);
            }
            trigger
        }
        _ => return Err(BadArgs::OneTrigger),
    };
    let action = match (notify, recipe) {
        (Some(text), None) => json!({ "type": "notify", "text": text }),
        (None, Some(recipe)) => {
            json!({ "type": "run_recipe", "recipe": recipe, "params": recipe_params })
        }
        _ => return Err(BadArgs::OneAction),
    };
    Ok(json!({ "id": id, "trigger": trigger, "action": action }))
}

/// The daily brief as a schedule and the rule it runs, both under `id`: their params in that order.
pub fn brief_params(
    arguments: &[String],
    id: &str,
    label: &str,
) -> Result<(Value, Value), BadArgs> {
    let mut arguments = arguments.to_vec();
    let zone = take(&mut arguments, "--zone")?;
    let time = args::sole(&arguments, "--").ok_or(BadArgs::BriefTime)?;
    let mut schedule = json!({ "id": id, "kind": "daily", "time": time, "label": label });
    if let Some(zone) = zone {
        schedule["zone"] = json!(zone);
    }
    let rule = json!({
        "id": id,
        "trigger": { "type": "schedule", "schedule_id": id },
        "action": { "type": "run_recipe", "recipe": "brief", "params": {} },
    });
    Ok((schedule, rule))
}
