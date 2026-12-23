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
pub fn take_long_value(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, MissingValue> {
    let Some(at) = args.iter().position(|a| a == flag) else {
        return Ok(None);
    };
    if at + 1 >= args.len() || args[at + 1].starts_with("--") {
        return Err(MissingValue);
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
    let mut values: [Option<String>; N] = std::array::from_fn(|_| None);
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        let Some(slot) = names.iter().position(|name| name == flag) else {
            return Err(BadOption::Unknown(flag.clone()));
        };
        match options.next() {
            Some(value) if !value.starts_with("--") => values[slot] = Some(value.clone()),
            _ => return Err(BadOption::NoValue(flag.clone())),
        }
    }
    Ok(values)
}
