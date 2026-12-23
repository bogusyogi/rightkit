//! Templates with positional arguments: `{}` takes the next argument, `{2}` the second.

/// `template` with its placeholders filled; a placeholder without an argument stays as written.
pub fn fill(template: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut next = 0;
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            rest = &rest[open..];
            break;
        };
        let name = &after[..close];
        let index = if name.is_empty() {
            next += 1;
            Some(next - 1)
        } else {
            name.parse::<usize>().ok().and_then(|n| n.checked_sub(1))
        };
        match index.and_then(|i| args.get(i)) {
            Some(value) => out.push_str(value),
            None => {
                out.push('{');
                out.push_str(name);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The argument that fills the first placeholder of `template` to give `text`.
pub fn argument_in<'a>(template: &str, text: &'a str) -> Option<&'a str> {
    let open = template.find('{')?;
    let close = open + template[open..].find('}')?;
    text.strip_prefix(&template[..open])?
        .strip_suffix(&template[close + 1..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_fill_in_order_or_by_number() {
        assert_eq!(fill("{} of {}", &["1", "2"]), "1 of 2");
        assert_eq!(fill("{2} before {1}", &["a", "b"]), "b before a");
        assert_eq!(fill("{} {x} {", &[]), "{} {x} {");
    }

    #[test]
    fn an_argument_is_read_back() {
        assert_eq!(argument_in("Opening {}", "Opening Main"), Some("Main"));
        assert_eq!(argument_in("Opening {}", "Closing Main"), None);
    }
}
