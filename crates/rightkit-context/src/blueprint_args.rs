//! The words of a `blueprint` query: its repository flag, limits and refusals.

use std::path::PathBuf;
use std::time::Duration;

const BLUEPRINT_DEADLINE: Duration = Duration::from_secs(5);
pub const BLUEPRINT_WRITE_DEADLINE: Duration = Duration::from_secs(330);
const BLUEPRINT_WAIT_MARGIN: Duration = Duration::from_secs(2);
const BLUEPRINT_MAX_REQUEST_MS: u64 = 30_000;
const BLUEPRINT_INTERACTIVE_REQUEST_MS: u64 = 2_000;
const BLUEPRINT_GREP_REQUEST_MS: u64 = 10_000;
const BLUEPRINT_IMPACT_REQUEST_MS: u64 = 10_000;
const BLUEPRINT_MAX_BUILD_REQUEST_MS: u64 = 300_000;
const BLUEPRINT_VALUE_FLAGS: [&str; 2] = ["--max-bytes", "--deadline-ms"];

pub fn split_repo_flag(words: &[String]) -> Result<(Option<PathBuf>, Vec<String>), String> {
    let federating = words.first().map(String::as_str) == Some("federate");
    let mut repo = None;
    let mut rest = Vec::new();
    let mut iter = words.iter();
    while let Some(word) = iter.next() {
        let inline = if federating {
            word.strip_prefix("--repo-root=")
        } else {
            word.strip_prefix("--repo=")
                .or_else(|| word.strip_prefix("--repo-root="))
        };
        if let Some(value) = inline {
            repo = Some(PathBuf::from(value));
        } else if word == "--repo-root" || (word == "--repo" && !federating) {
            let value = iter
                .next()
                .ok_or_else(|| format!("blueprint: {word} needs a path"))?;
            repo = Some(PathBuf::from(value));
        } else {
            rest.push(word.clone());
        }
    }
    if rest.is_empty() {
        return Err("blueprint requires a query".into());
    }
    Ok((repo, rest))
}

fn blueprint_default_request_ms(query: &[String]) -> u64 {
    match query.first().map(String::as_str) {
        Some("grep") => BLUEPRINT_GREP_REQUEST_MS,
        Some("impact") => BLUEPRINT_IMPACT_REQUEST_MS,
        Some("build") => BLUEPRINT_MAX_BUILD_REQUEST_MS,
        Some(
            "search" | "resolve" | "recall" | "expand" | "path" | "architecture" | "neighborhood"
            | "traverse" | "status" | "changes" | "snapshot" | "candidates" | "read" | "outline"
            | "explore",
        ) => BLUEPRINT_INTERACTIVE_REQUEST_MS,
        _ => BLUEPRINT_MAX_REQUEST_MS,
    }
}

pub fn blueprint_read_deadline(query: &[String]) -> Duration {
    let explicit = query.iter().enumerate().find_map(|(index, word)| {
        if let Some(value) = word.strip_prefix("--deadline-ms=") {
            return value.parse::<u64>().ok();
        }
        if word == "--deadline-ms" {
            return query
                .get(index + 1)
                .and_then(|value| value.parse::<u64>().ok());
        }
        None
    });
    let engine_ms = match explicit {
        Some(ms) => ms.min(BLUEPRINT_MAX_BUILD_REQUEST_MS),
        None => blueprint_default_request_ms(query),
    };
    BLUEPRINT_DEADLINE.max(Duration::from_millis(engine_ms) + BLUEPRINT_WAIT_MARGIN)
}

fn blueprint_flag_value(flag: &str, value: &str) -> Result<(), String> {
    match value.parse::<u64>() {
        Ok(parsed) if parsed > 0 => Ok(()),
        _ => Err(format!(
            "blueprint: {flag} takes a positive whole number, not `{value}`"
        )),
    }
}

pub fn normalize_blueprint_flags(query: Vec<String>) -> Result<Vec<String>, String> {
    let mut normalized = Vec::with_capacity(query.len());
    let mut words = query.into_iter();
    while let Some(word) = words.next() {
        if BLUEPRINT_VALUE_FLAGS.contains(&word.as_str()) {
            let value = words
                .next()
                .ok_or_else(|| format!("blueprint: {word} needs a value"))?;
            blueprint_flag_value(&word, &value)?;
            normalized.push(word);
            normalized.push(value);
            continue;
        }
        let inline = BLUEPRINT_VALUE_FLAGS.iter().find_map(|flag| {
            word.strip_prefix(*flag)
                .and_then(|rest| rest.strip_prefix('='))
                .map(|value| (*flag, value.to_owned()))
        });
        match inline {
            Some((flag, value)) => {
                blueprint_flag_value(flag, &value)?;
                normalized.push(flag.to_owned());
                normalized.push(value);
            }
            None => normalized.push(word),
        }
    }
    Ok(normalized)
}

pub fn actionable_blueprint_refusal(error: String, query: &[String]) -> String {
    let advise = |next: &str| {
        if let Some((message, document)) = error.rsplit_once('\n') {
            if document.starts_with("{\"error\":") {
                return format!("{message}; {next}\n{document}");
            }
        }
        format!("{error}; {next}")
    };
    let verb = query.first().map(String::as_str).unwrap_or("");
    let explicit_deadline = query.iter().any(|word| word == "--deadline-ms");
    let explicit_bytes = query.iter().any(|word| word == "--max-bytes");
    if error.starts_with("deadline_exceeded") {
        let limit = match verb {
            "build" => BLUEPRINT_MAX_BUILD_REQUEST_MS,
            _ => BLUEPRINT_MAX_REQUEST_MS,
        };
        let default_ms = blueprint_default_request_ms(query);
        let next = if explicit_deadline {
            format!(
                "the {verb} query did not finish within the --deadline-ms given; raise it (allowed up to {limit} ms) or narrow the query with a path or node seed, --limit or --depth"
            )
        } else if default_ms < limit {
            format!(
                "the {verb} query did not finish within its default {default_ms} ms; repeat it with --deadline-ms {limit}, or narrow it with a path or node seed, --limit or --depth"
            )
        } else {
            format!(
                "the {verb} query did not finish within {default_ms} ms, its longest allowed limit"
            )
        };
        return advise(&next);
    }
    if error.starts_with("blueprint_oversized") {
        let next = if explicit_bytes {
            "raise --max-bytes further or narrow the query with --limit or --depth"
        } else {
            "repeat it with --max-bytes <larger byte bound> (for example --max-bytes 1048576), or narrow it with --limit or --depth"
        };
        return advise(next);
    }
    error
}

/// The batches a `build` or `refresh` that reached its deadline reports it has saved, else 0.
pub fn saved_progress(error: &str) -> u64 {
    if !error.contains("deadline_exceeded") {
        return 0;
    }
    error
        .split_once("\"progressSaved\":")
        .and_then(|(_, rest)| {
            rest.split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|digits| digits.parse::<u64>().ok())
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn repo_flag_is_taken_from_anywhere_except_as_a_federate_repo() {
        let (repo, rest) = split_repo_flag(&words("search x --repo /a")).unwrap();
        assert_eq!(repo, Some(PathBuf::from("/a")));
        assert_eq!(rest, words("search x"));
        let (repo, rest) = split_repo_flag(&words("federate --repo /a")).unwrap();
        assert_eq!(repo, None);
        assert_eq!(rest, words("federate --repo /a"));
        assert!(split_repo_flag(&words("--repo /a")).is_err());
    }

    #[test]
    fn inline_value_flags_are_split_and_checked() {
        assert_eq!(
            normalize_blueprint_flags(words("status --deadline-ms=5")).unwrap(),
            words("status --deadline-ms 5")
        );
        assert!(normalize_blueprint_flags(words("status --max-bytes 0")).is_err());
        assert!(normalize_blueprint_flags(words("status --max-bytes")).is_err());
    }

    #[test]
    fn read_deadline_is_never_below_the_resident_default() {
        assert_eq!(
            blueprint_read_deadline(&words("status")),
            BLUEPRINT_DEADLINE
        );
        assert_eq!(
            blueprint_read_deadline(&words("grep x")),
            Duration::from_secs(12)
        );
    }

    #[test]
    fn saved_progress_needs_a_deadline_refusal() {
        assert_eq!(saved_progress("deadline_exceeded {\"progressSaved\":7}"), 7);
        assert_eq!(saved_progress("other {\"progressSaved\":7}"), 0);
    }
}
