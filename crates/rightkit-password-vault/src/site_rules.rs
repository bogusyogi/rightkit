//! A site's password rules in the `passwordrules` attribute syntax (`minlength: 8; required: lower; required: digit;
//! allowed: [-_]`), turned into generator options. A login keeps its site's rules in the plain field [`RULES_FIELD`].
//! `max-consecutive` is not applied.

use crate::error::{Error, Result};
use crate::generator::PasswordOptions;

/// The login field holding the rules of its site.
pub const RULES_FIELD: &str = "password_rules";
const MAX_RULES: usize = 1024;

/// Which of lower, upper, digits and symbols a rule names, and the symbols when it lists them.
#[derive(Default)]
struct Classes {
    lower: bool,
    upper: bool,
    digits: bool,
    symbols: bool,
    listed: Option<String>,
}

fn refused() -> Error {
    Error::Invalid {
        what: "password rules",
        reason: "the rules cannot be read or cannot be met",
    }
}

fn classes(value: &str) -> Result<Classes> {
    let mut found = Classes::default();
    let mut rest = value.trim();
    while !rest.is_empty() {
        if let Some(custom) = rest.strip_prefix('[') {
            // The class ends at the last `]` before the next comma-separated name, so `]` may be listed.
            let end = custom.rfind(']').ok_or_else(refused)?;
            for c in custom.get(..end).ok_or_else(refused)?.chars() {
                match c {
                    'a'..='z' => found.lower = true,
                    'A'..='Z' => found.upper = true,
                    '0'..='9' => found.digits = true,
                    c if c.is_ascii_punctuation() => {
                        found.symbols = true;
                        found.listed.get_or_insert_with(String::new).push(c);
                    }
                    _ => {}
                }
            }
            rest = custom.get(end + 1..).unwrap_or("");
        } else {
            let (name, after) = rest.split_once(',').unwrap_or((rest, ""));
            match name.trim().to_ascii_lowercase().as_str() {
                "lower" => found.lower = true,
                "upper" => found.upper = true,
                "digit" => found.digits = true,
                "special" => found.symbols = true,
                "ascii-printable" | "unicode" => {
                    found.lower = true;
                    found.upper = true;
                    found.digits = true;
                    found.symbols = true;
                }
                _ => {}
            }
            rest = after;
        }
        rest = rest.trim_start_matches([',', ' ']);
    }
    Ok(found)
}

/// `base` bent to the rules: the length brought inside the site's range, classes the site does not allow switched off,
/// required ones switched on. A `required` naming several classes is met by requiring the first.
pub fn options_for_rules(rules: &str, base: PasswordOptions) -> Result<PasswordOptions> {
    if rules.len() > MAX_RULES {
        return Err(refused());
    }
    let mut options = base;
    let (mut min, mut max) = (8usize, 128usize);
    let mut allowed = Classes::default();
    let mut limited = false;
    let mut required = [false; 4];
    for rule in rules.split(';') {
        let Some((name, value)) = rule.split_once(':') else {
            continue;
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "minlength" => min = min.max(value.trim().parse().map_err(|_| refused())?),
            "maxlength" => max = max.min(value.trim().parse().map_err(|_| refused())?),
            kind @ ("required" | "allowed") => {
                let found = classes(value)?;
                limited = true;
                if kind == "required" {
                    let each = [found.lower, found.upper, found.digits, found.symbols];
                    if let Some(first) = each.iter().position(|on| *on) {
                        if let Some(slot) = required.get_mut(first) {
                            *slot = true;
                        }
                    }
                }
                allowed.lower |= found.lower;
                allowed.upper |= found.upper;
                allowed.digits |= found.digits;
                allowed.symbols |= found.symbols;
                if let Some(listed) = found.listed {
                    allowed
                        .listed
                        .get_or_insert_with(String::new)
                        .push_str(&listed);
                }
            }
            _ => {}
        }
    }
    if min > max {
        return Err(refused());
    }
    options.length = options.length.clamp(min, max);
    if limited {
        options.lower = allowed.lower;
        options.upper = allowed.upper;
        options.digits = allowed.digits;
        options.symbols = allowed.symbols;
        if allowed.listed.is_some() {
            options.allowed_symbols = allowed.listed;
        }
    }
    let [lower, upper, digits, symbols] = required;
    options.min_lower = if options.lower {
        options.min_lower.max(u8::from(lower))
    } else {
        0
    };
    options.min_upper = if options.upper {
        options.min_upper.max(u8::from(upper))
    } else {
        0
    };
    options.min_digits = if options.digits {
        options.min_digits.max(u8::from(digits))
    } else {
        0
    };
    options.min_symbols = if options.symbols {
        options.min_symbols.max(u8::from(symbols))
    } else {
        0
    };
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generator::generate_password;

    #[test]
    fn a_sites_rules_shape_the_password() -> Result<()> {
        let rules = "minlength: 8; maxlength: 12; required: lower; required: digit; allowed: [-_]";
        let options = options_for_rules(rules, PasswordOptions::default())?;
        assert_eq!(options.length, 12);
        for _ in 0..50 {
            let password = generate_password(options.clone())?;
            let text = password.expose();
            assert!(text.bytes().any(|b| b.is_ascii_digit()));
            assert!(text
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'));
        }
        Ok(())
    }

    #[test]
    fn a_digits_only_site_gets_digits_only() -> Result<()> {
        let options =
            options_for_rules("required: digit; maxlength: 8", PasswordOptions::default())?;
        let password = generate_password(options)?;
        assert!(password.expose().bytes().all(|b| b.is_ascii_digit()));
        Ok(())
    }

    #[test]
    fn rules_that_cannot_be_met_are_refused() {
        for rules in ["minlength: 20; maxlength: 10", "minlength: many"] {
            assert!(options_for_rules(rules, PasswordOptions::default()).is_err());
        }
    }
}
