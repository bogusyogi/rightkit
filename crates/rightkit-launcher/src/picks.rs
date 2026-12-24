//! What a query picks out of the user's items: the computed answer, quicklinks, snippets,
//! shell commands, ranked names and recently used entries. The application words the rows.

use crate::{
    calc,
    config::{self, Config},
    rank::{matches_item, score},
    rates,
    usage::Usage,
};

/// A computed answer. `detail` is none for plain arithmetic, which the application explains.
pub struct Answer {
    pub title: String,
    pub detail: Option<String>,
    pub copy: String,
}

/// A unit conversion, else a currency conversion, else arithmetic. `calculator` switches the
/// first and last; `units` words a conversion as amount, source and target.
pub fn answer(
    text: &str,
    rates: Option<&rates::Rates>,
    calculator: bool,
    units: impl Fn(&str, &str, &str) -> String,
) -> Option<Answer> {
    let unit = calculator
        .then(|| calc::convert_with(text, |amount, from, target| units(amount, from, target)))
        .flatten();
    if let Some(found) = unit {
        return Some(Answer {
            title: found.title,
            detail: Some(found.detail),
            copy: found.copy,
        });
    }
    if let Some((title, detail)) = rates.and_then(|rates| rates::convert(text, rates)) {
        let copy = match title.rsplit_once(' ') {
            Some((number, _)) => number.to_string(),
            None => title.clone(),
        };
        return Some(Answer {
            title,
            detail: Some(detail),
            copy,
        });
    }
    let answer = calculator.then(|| calc::evaluate(text)).flatten()?;
    Some(Answer {
        title: answer.clone(),
        detail: None,
        copy: answer,
    })
}

fn named<'a>(name: &'a str, keyword: &'a str) -> &'a str {
    if name.is_empty() { keyword } else { name }
}

/// Matching quicklinks as title and filled address.
pub fn quicklinks(
    config: &Config,
    text: &str,
    clipboard: impl Fn() -> String,
    date: &str,
    limit: usize,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for link in config.quicklinks.iter().filter(|l| !l.template.is_empty()) {
        let Some(argument) = matches_item(text, &link.keyword, &link.name) else {
            continue;
        };
        let target = config::fill(
            &link.template,
            &[
                ("query", &config::encode_query(&argument)),
                ("clipboard", &clipboard()),
                ("date", date),
            ],
        );
        let name = named(&link.name, &link.keyword);
        let title = if argument.is_empty() {
            name.to_string()
        } else {
            format!("{name}: {argument}")
        };
        out.push((title, target));
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// A matching snippet with its nested snippets and placeholders filled.
pub struct Expanded {
    pub title: String,
    pub first_line: String,
    pub body: String,
}

pub fn snippets(
    config: &Config,
    text: &str,
    clipboard: impl Fn() -> String,
    date: &str,
    limit: usize,
) -> Vec<Expanded> {
    let mut out = Vec::new();
    let snippets = &config.snippets;
    for snippet in snippets.iter().filter(|s| !s.body.is_empty()) {
        let Some(argument) = matches_item(text, &snippet.keyword, &snippet.name) else {
            continue;
        };
        let visiting: Vec<String> = [&snippet.name, &snippet.keyword]
            .iter()
            .map(|name| name.to_lowercase())
            .filter(|name| !name.is_empty())
            .collect();
        let nested = config::expand(&snippet.body, snippets, &visiting);
        let body = config::fill(
            &nested,
            &[
                ("argument", &argument),
                ("clipboard", &clipboard()),
                ("date", date),
            ],
        );
        out.push(Expanded {
            title: named(&snippet.name, &snippet.keyword).to_string(),
            first_line: body
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(140)
                .collect(),
            body,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// A matching shell command: its title, the line shortened for display, and the line.
pub fn commands(config: &Config, text: &str, limit: usize) -> Vec<(String, String, String)> {
    config
        .commands
        .iter()
        .filter(|c| !c.line.is_empty())
        .filter(|c| matches_item(text, &c.keyword, &c.name).is_some())
        .take(limit)
        .map(|c| {
            (
                named(&c.name, &c.keyword).to_string(),
                c.line.chars().take(140).collect(),
                c.line.clone(),
            )
        })
        .collect()
}

/// The items whose name matches `text`, best first: match score plus `bonus`, then the shorter
/// name.
pub fn ranked<'a, T>(
    text: &str,
    items: &'a [T],
    name: impl Fn(&T) -> &str,
    bonus: impl Fn(&T) -> i32,
    limit: usize,
) -> Vec<&'a T> {
    let mut scored: Vec<(&T, i32)> = items
        .iter()
        .filter_map(|item| score(text, name(item)).map(|points| (item, points + bonus(item))))
        .collect();
    scored.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then(name(a.0).chars().count().cmp(&name(b.0).chars().count()))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(item, _)| item)
        .collect()
}

/// The most used keys under `prefix`, with the prefix taken off, that `keep` accepts. `scan`
/// bounds how many are looked at.
pub fn recent(
    usage: &Usage,
    prefix: &str,
    scan: usize,
    limit: usize,
    now: f64,
    keep: impl Fn(&str) -> bool,
) -> Vec<String> {
    usage
        .top(prefix, scan, now)
        .into_iter()
        .filter(|key| keep(key))
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shorter_name_wins_a_tie() {
        let names = ["Note pad plus".to_string(), "Note".to_string()];
        let found = ranked("note", &names, |name| name.as_str(), |_| 0, 5);
        assert_eq!(found.first().map(|name| name.as_str()), Some("Note"));
    }

    #[test]
    fn arithmetic_has_no_detail_and_needs_the_calculator() {
        let units = |_: &str, _: &str, _: &str| String::new();
        let found = answer("2+2", None, true, units);
        assert!(found.is_some_and(|answer| answer.detail.is_none() && answer.copy == "4"));
        assert!(answer("2+2", None, false, units).is_none());
    }
}

/// Seconds since the Unix epoch, the clock of the use counts.
pub fn now_seconds() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// How long ago something was, in its largest whole unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Age {
    JustNow,
    Minutes(u64),
    Hours(u64),
    Days(u64),
}

/// `just now`, `5 min ago`, `3 h ago` or `2 d ago`, in the host's words.
pub fn ago_words(age: Age) -> String {
    let (key, count) = match age {
        Age::JustNow => return crate::host::t("just now").to_string(),
        Age::Minutes(count) => ("{} min", count),
        Age::Hours(count) => ("{} h", count),
        Age::Days(count) => ("{} d", count),
    };
    let span = crate::host::tf(key, &[&count.to_string()]);
    crate::host::tf("{} ago", &[&span])
}

/// The age at `now` of something dated `at`; a date in the future is just now.
pub fn age(at: f64, now: f64) -> Age {
    let seconds = (now - at).max(0.0);
    if seconds < 60.0 {
        Age::JustNow
    } else if seconds < 3_600.0 {
        Age::Minutes((seconds / 60.0) as u64)
    } else if seconds < 86_400.0 {
        Age::Hours((seconds / 3_600.0) as u64)
    } else {
        Age::Days((seconds / 86_400.0) as u64)
    }

    #[test]
    fn each_age_has_its_words() {
        assert_eq!(ago_words(Age::JustNow), "just now");
        assert_eq!(ago_words(Age::Minutes(5)), "5 min ago");
        assert_eq!(ago_words(Age::Hours(3)), "3 h ago");
        assert_eq!(ago_words(Age::Days(2)), "2 d ago");
    }
}
