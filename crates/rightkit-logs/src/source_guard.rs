//! Build-time privacy guard for log calls that may only record an error code. A host's `build.rs`
//! names the events; the build fails when one of those calls logs anything but
//! `code=<formatter>`.

use std::fs;
use std::path::Path;

/// The arguments of the call `site` sits in, up to its closing parenthesis.
fn call_args(site: &str) -> Option<&str> {
    let mut depth = 1usize;
    for (at, ch) in site.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&site[..at]);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_code_only(call: &str, event: &str, formatter_call: &str) -> bool {
    call.split_whitespace().collect::<String>()
        == format!(r#"{event},&format!("code={{}}",{formatter_call}),"#)
}

/// Check every `(file, quoted event)` pair under `root`: each call logging the event must be
/// `(<event>, &format!("code={}", <formatter_call>),)`. Prints `rerun-if-changed` for each file.
///
/// Panics (failing the build) when an event is no longer logged or logs something else.
pub fn check_code_only(
    root: &Path,
    events: &[(&str, &str)],
    formatter_call: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    for (file, event) in events {
        println!("cargo:rerun-if-changed={file}");
        let source = fs::read_to_string(root.join(file))?;
        let sites: Vec<&str> = source
            .match_indices(event)
            .map(|(at, _)| &source[at..])
            .collect();
        assert!(
            !sites.is_empty(),
            "{event} no longer logged in {file}; update the privacy guard"
        );
        for site in sites {
            let call = call_args(site).ok_or("unclosed log_message call")?;
            assert!(
                is_code_only(call, event, formatter_call),
                "{file}: {event} must log `code=` from the error code formatter, found: {call}"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_code_form_passes() {
        let good = "\"e\",\n    &format!(\"code={}\", code(err)),\n);";
        assert!(is_code_only(call_args(good).unwrap(), "\"e\"", "code(err)"));
        let bad = "\"e\", &format!(\"error={err}\"));";
        assert!(!is_code_only(call_args(bad).unwrap(), "\"e\"", "code(err)"));
    }
}
