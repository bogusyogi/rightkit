//! The Inbox command line: its options as the params of `inbox.*`.

use rightkit_app_cli::args::{
    self, take_long_value as take, whole_number, BadArgument, BadDuration,
};
use serde_json::{json, Value};

/// Why the arguments were refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadArgs {
    Argument(BadArgument),
    /// The `--for` length.
    Duration(BadDuration),
    /// Not exactly one item id.
    OneId,
    /// Not exactly one of `--for` and `--until`.
    ForOrUntil,
}

impl From<BadArgument> for BadArgs {
    fn from(bad: BadArgument) -> Self {
        Self::Argument(bad)
    }
}

fn one_id(arguments: &[String]) -> Result<String, BadArgs> {
    args::sole(arguments, "--").ok_or(BadArgs::OneId)
}

/// `list [--state S] [--limit N]`.
pub fn list_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let state = take(&mut arguments, "--state")?;
    let limit = take(&mut arguments, "--limit")?;
    args::none_left(&arguments)?;
    let mut params = json!({});
    if let Some(state) = state {
        params["state"] = json!(state);
    }
    if let Some(limit) = limit {
        params["limit"] = json!(whole_number("--limit", &limit)?);
    }
    Ok(params)
}

/// `get <id>` and `dismiss <id>`.
pub fn id_params(arguments: &[String]) -> Result<Value, BadArgs> {
    Ok(json!({ "id": one_id(arguments)? }))
}

/// `snooze <id> --for <length> | --until <unix-seconds>`.
pub fn snooze_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let length = take(&mut arguments, "--for")?;
    let until = take(&mut arguments, "--until")?;
    let id = one_id(&arguments)?;
    let mut params = json!({ "id": id });
    match (length, until) {
        (Some(length), None) => {
            params["forSeconds"] = json!(args::duration_secs(&length).map_err(BadArgs::Duration)?);
        }
        (None, Some(until)) => params["until"] = json!(whole_number("--until", &until)?),
        _ => return Err(BadArgs::ForOrUntil),
    }
    Ok(params)
}

/// `act <id> [--action A] [--retry N]`.
pub fn act_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let action = take(&mut arguments, "--action")?;
    let retry = take(&mut arguments, "--retry")?;
    let id = one_id(&arguments)?;
    let mut params = json!({ "id": id });
    if let Some(action) = action {
        params["action"] = json!(action);
    }
    if let Some(retry) = retry {
        params["retry"] = json!(whole_number("--retry", &retry)?);
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_snooze_takes_exactly_one_of_a_length_and_an_end() {
        assert_eq!(snooze_params(&words("i")), Err(BadArgs::ForOrUntil));
        assert_eq!(
            snooze_params(&words("i --for 1h --until 5")),
            Err(BadArgs::ForOrUntil)
        );
        assert_eq!(
            snooze_params(&words("i --for 1h")),
            Ok(json!({ "id": "i", "forSeconds": 3600 }))
        );
    }
}
