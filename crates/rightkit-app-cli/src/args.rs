//! Values as typed on a command line.

/// Why a duration could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadDuration {
    /// The trailing letter is not `s`, `m`, `h` or `d`.
    Unit,
    /// What precedes it is not a whole number.
    Number,
    /// The seconds do not fit.
    TooLarge,
}

/// Seconds in `90`, `90s`, `15m`, `2h` or `7d`.
pub fn duration_secs(text: &str) -> Result<i64, BadDuration> {
    let (digits, unit) = match text.char_indices().last() {
        Some((at, c)) if c.is_ascii_alphabetic() => (&text[..at], c),
        _ => (text, 's'),
    };
    let unit = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        _ => return Err(BadDuration::Unit),
    };
    digits
        .parse::<i64>()
        .map_err(|_| BadDuration::Number)?
        .checked_mul(unit)
        .ok_or(BadDuration::TooLarge)
}

/// Removes `flag` and its value; the value may not start with `-`, and the flag may appear once.
pub fn take_option(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    if let Some(index) = args.iter().position(|s| s == flag) {
        args.remove(index);
        if index >= args.len() || args[index].starts_with('-') {
            return Err(format!("{flag} requires a value"));
        }
        let value = args.remove(index);
        if args.iter().any(|s| s == flag) {
            return Err(format!("duplicate {flag}"));
        }
        Ok(Some(value))
    } else {
        Ok(None)
    }
}

/// [`take_option`] read as a whole number.
pub fn take_u64_option(args: &mut Vec<String>, flag: &str) -> Result<Option<u64>, String> {
    take_option(args, flag)?
        .map(|value| value.parse().map_err(|_| format!("invalid {flag}")))
        .transpose()
}

/// [`take_option`] read as a count, or `default`.
pub fn take_number(args: &mut Vec<String>, flag: &str, default: usize) -> Result<usize, String> {
    take_option(args, flag)?.map_or(Ok(default), |s| {
        s.parse().map_err(|_| format!("invalid {flag}"))
    })
}
/// Removes `flag`; true when it was there.
pub fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    if let Some(index) = args.iter().position(|s| s == flag) {
        args.remove(index);
        true
    } else {
        false
    }
}

/// Refuses arguments left over.
pub fn require_empty(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(format!("unexpected arguments: {}", args.join(" ")))
    }
}

/// A flag that was given without its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissingValue;

/// Removes `flag` and its value, which may not start with `-`. A repeat stays in the list.
pub fn take_first_option(
    args: &mut Vec<String>,
    flag: &str,
) -> Result<Option<String>, MissingValue> {
    let Some(at) = args.iter().position(|a| a == flag) else {
        return Ok(None);
    };
    args.remove(at);
    if at >= args.len() || args[at].starts_with('-') {
        return Err(MissingValue);
    }
    Ok(Some(args.remove(at)))
}

/// Removes `flag` and its value, which may not start with `--`; on refusal the list is unchanged.
pub fn take_long_value(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, BadArgument> {
    let Some(at) = args.iter().position(|a| a == flag) else {
        return Ok(None);
    };
    if at + 1 >= args.len() || args[at + 1].starts_with("--") {
        return Err(BadArgument::NoValue(flag.to_string()));
    }
    let value = args.remove(at + 1);
    args.remove(at);
    Ok(Some(value))
}

/// Why an option list was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadOption {
    /// A word that is not one of the names.
    Unknown(String),
    /// A name with no value, or followed by another `--` word.
    NoValue(String),
}

/// Reads a list that is only `--name value` pairs; the values come back in the order of `names`,
/// the last one winning.
pub fn named_values<const N: usize>(
    options: &[String],
    names: [&str; N],
) -> Result<[Option<String>; N], BadOption> {
    named_options(options, names, []).map(|(values, [])| values)
}

/// [`named_values`] of a list that may also hold the words of `flags`, and which of them it held.
pub fn named_options<const N: usize, const M: usize>(
    options: &[String],
    names: [&str; N],
    flags: [&str; M],
) -> Result<([Option<String>; N], [bool; M]), BadOption> {
    let mut values: [Option<String>; N] = std::array::from_fn(|_| None);
    let mut given = [false; M];
    let mut options = options.iter();
    while let Some(option) = options.next() {
        if let Some(slot) = flags.iter().position(|flag| flag == option) {
            given[slot] = true;
            continue;
        }
        let Some(slot) = names.iter().position(|name| name == option) else {
            return Err(BadOption::Unknown(option.clone()));
        };
        match options.next() {
            Some(value) if !value.starts_with("--") => values[slot] = Some(value.clone()),
            _ => return Err(BadOption::NoValue(option.clone())),
        }
    }
    Ok((values, given))
}

/// Splits an argument list at its first `--`: what comes before, and what follows when there is one.
pub fn split_literal(arguments: &[String]) -> (&[String], Option<&[String]>) {
    match arguments.iter().position(|a| a == "--") {
        Some(at) => (&arguments[..at], Some(&arguments[at + 1..])),
        None => (arguments, None),
    }
}

/// The one word of the list, when there is exactly one and it does not start with `option`, the
/// `-` or `--` that marks an option.
pub fn sole(arguments: &[String], option: &str) -> Option<String> {
    match arguments {
        [only] if !only.starts_with(option) => Some(only.clone()),
        _ => None,
    }
}

/// One page of a timeline: by cursor, or everything before a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Paging {
    Page { limit: u64, cursor: Option<String> },
    Before { limit: u64, before: Option<i64> },
}

/// Removes `--limit`, `--page`, `--cursor` and `--before`; `--before` excludes the other two paging
/// words.
pub fn take_paging(args: &mut Vec<String>, default_limit: u64) -> Result<Paging, String> {
    let limit = take_u64_option(args, "--limit")?.unwrap_or(default_limit);
    let paged = take_flag(args, "--page");
    let cursor = take_option(args, "--cursor")?;
    let before = take_option(args, "--before")?
        .map(|v| v.parse::<i64>().map_err(|_| "invalid --before".to_string()))
        .transpose()?;
    if paged || cursor.is_some() {
        if before.is_some() {
            return Err("--before cannot be combined with --page or --cursor".to_string());
        }
        return Ok(Paging::Page { limit, cursor });
    }
    Ok(Paging::Before { limit, before })
}

/// Why an argument was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadArgument {
    /// An argument the command does not take.
    Unknown(String),
    /// An option with no value.
    NoValue(String),
    NotNumber {
        name: String,
        text: String,
    },
}

impl std::fmt::Display for BadArgument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown(arg) => write!(f, "unknown option {arg}; try --help"),
            Self::NoValue(arg) => write!(f, "{arg} needs a value"),
            Self::NotNumber { name, text } => {
                write!(f, "{name} needs a whole number, not \"{text}\"")
            }
        }
    }
}

/// Whether a command line asks for help: nothing at all, the word `help` first, or `--help` or
/// `-h` anywhere.
pub fn help_asked(args: &[String]) -> bool {
    args.is_empty()
        || args.first().is_some_and(|a| a == "help")
        || args.iter().any(|a| a == "--help" || a == "-h")
}

/// The value of the option `name` as a whole number.
pub fn whole_number(name: &str, text: &str) -> Result<i64, BadArgument> {
    text.parse().map_err(|_| BadArgument::NotNumber {
        name: name.to_string(),
        text: text.to_string(),
    })
}

/// Refuses the first argument left over.
pub fn none_left(arguments: &[String]) -> Result<(), BadArgument> {
    match arguments.first() {
        Some(extra) => Err(BadArgument::Unknown(extra.clone())),
        None => Ok(()),
    }
}

/// The valued options of a command line read by [`parse_options`].
pub struct Options(Vec<(String, String)>);

impl Options {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn number(&self, name: &str) -> Result<Option<u64>, BadArgument> {
        match self.get(name) {
            None => Ok(None),
            Some(text) => {
                text.trim()
                    .parse::<u64>()
                    .map(Some)
                    .map_err(|_| BadArgument::NotNumber {
                        name: name.to_string(),
                        text: text.to_string(),
                    })
            }
        }
    }
}

/// Positionals and the options named in `takes`, each with a value; after `--` every word is
/// positional.
pub fn parse_options(
    args: Vec<String>,
    takes: &[&str],
) -> Result<(Vec<String>, Options), BadArgument> {
    let mut positional = Vec::new();
    let mut options = Vec::new();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            positional.extend(iter.by_ref());
            break;
        }
        if arg.starts_with("--") {
            if !takes.contains(&arg.as_str()) {
                return Err(BadArgument::Unknown(arg));
            }
            let value = iter
                .next()
                .ok_or_else(|| BadArgument::NoValue(arg.clone()))?;
            options.push((arg, value));
        } else {
            positional.push(arg);
        }
    }
    Ok((positional, Options(options)))
}

/// A command that did not succeed: the JSON to print, if any, and the exit code.
#[derive(Debug)]
pub struct CliFailure {
    pub body: Option<serde_json::Value>,
    pub exit: u8,
}

impl From<String> for CliFailure {
    fn from(message: String) -> Self {
        Self {
            body: Some(serde_json::json!({ "error": message })),
            exit: 2,
        }
    }
}

impl From<&str> for CliFailure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

/// [`BadArgument`] worded for a terminal: `command` names what was run and `help` the help command
/// each sentence points at.
pub fn bad_argument(bad: BadArgument, command: &str, help: &str) -> CliFailure {
    match bad {
        BadArgument::NoValue(flag) => format!("{flag} requires a value ({help})"),
        BadArgument::NotNumber { name, .. } => format!("{name} takes a whole number ({help})"),
        BadArgument::Unknown(extra) => {
            format!("unexpected argument for {command}: {extra} ({help})")
        }
    }
    .into()
}

/// Removes `--json` and says whether it was there. For a command named in `literal_commands`,
/// everything after the first `--` is left as typed.
pub fn take_machine_flag(arguments: &mut Vec<String>, literal_commands: &[&str]) -> bool {
    let literal_from = match arguments.first() {
        Some(command) if literal_commands.contains(&command.as_str()) => {
            split_literal(arguments).0.len()
        }
        _ => arguments.len(),
    };
    let machine = arguments[..literal_from].iter().any(|a| a == "--json");
    let mut position = 0;
    arguments.retain(|a| {
        position += 1;
        position > literal_from || a != "--json"
    });
    machine
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_is_asked_by_an_empty_line_the_first_word_or_a_flag() {
        let words = |line: &str| {
            line.split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        for asked in ["", "help", "read a.txt --help", "-h"] {
            assert!(help_asked(&words(asked)), "{asked}");
        }
        for not_asked in ["read a.txt", "find help"] {
            assert!(!help_asked(&words(not_asked)), "{not_asked}");
        }
    }
}
