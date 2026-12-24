//! The profile command line: its options as the params of `profile.card` and `profile.propose`.

use rightkit_app_cli::args::{none_left, take_long_value as take, BadArgument};
use serde_json::{json, Value};

/// Why the arguments were refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadArgs {
    Argument(BadArgument),
    /// Both `--task` and `--specialist`.
    TaskAndSpecialist,
    NoSource,
    /// Fewer words than `<area> <key>`.
    Shape,
    /// No value after the key.
    NothingProposed,
}

impl From<BadArgument> for BadArgs {
    fn from(bad: BadArgument) -> Self {
        Self::Argument(bad)
    }
}

/// `card [--task T | --specialist ID]`; a task and a specialist exclude each other.
pub fn card_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let task = take(&mut arguments, "--task")?;
    let specialist = take(&mut arguments, "--specialist")?;
    none_left(&arguments)?;
    Ok(match (task, specialist) {
        (Some(_), Some(_)) => return Err(BadArgs::TaskAndSpecialist),
        (None, Some(specialist)) => json!({ "specialist": specialist }),
        (task, None) => json!({ "task": task.unwrap_or_default() }),
    })
}

/// `propose <area> <key> <value…> --source S [--ref TEXT] [--from DATE]`.
pub fn propose_params(arguments: &[String]) -> Result<Value, BadArgs> {
    let mut arguments = arguments.to_vec();
    let source = take(&mut arguments, "--source")?.ok_or(BadArgs::NoSource)?;
    let reference = take(&mut arguments, "--ref")?;
    let from = take(&mut arguments, "--from")?;
    let [area, key, value @ ..] = arguments.as_slice() else {
        return Err(BadArgs::Shape);
    };
    if value.is_empty() {
        return Err(BadArgs::NothingProposed);
    }
    let mut params =
        json!({ "area": area, "key": key, "value": value.join(" "), "source": source });
    if let Some(reference) = reference {
        params["sourceRef"] = json!(reference);
    }
    if let Some(from) = from {
        params["trueFrom"] = json!(from);
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_for_a_task_or_a_specialist() {
        let words: Vec<String> = ["--task", "mail", "--specialist", "a"]
            .map(String::from)
            .to_vec();
        assert_eq!(card_params(&words), Err(BadArgs::TaskAndSpecialist));
    }
}
