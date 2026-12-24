//! L11: query compiler. `rightkit-search` owns the lexer, parser and term
//! data (`Query`, `OpTerm`); this module owns the Gmail-style operator vocabulary
//! (`syntax`) and compiles the parsed `Query` into the flat `SearchTerms`
//! accumulator the SQL builder (`search.rs`/`candidates.rs`) already consumes.
//! `parse_search_checked` is the typed-error entry point (unsupported
//! operators, unbalanced groups); `parse_search` wraps it for the existing
//! infallible call sites, silently dropping a malformed query to empty terms.

pub use super::search_terms::SearchTerms;
use rightkit_search::ast::{ParseError, Syntax};
pub use rightkit_search::snippet::{contains_any_term, excerpt_around};
use rightkit_search::terms::{OpTerm, Query};
use rightkit_search::values::{now_ms, parse_date_ms, parse_relative_ms, parse_size_bytes};

/// the Gmail-style operator vocabulary (lowercase, no colon).
const OPERATORS: [&str; 18] = [
    "from",
    "to",
    "cc",
    "bcc",
    "subject",
    "filename",
    "has",
    "is",
    "after",
    "before",
    "newer",
    "older",
    "in",
    "label",
    "size",
    "larger",
    "smaller",
    "rfc822msgid",
];

pub fn syntax() -> Syntax {
    Syntax::new(OPERATORS).with_text_prefix(is_text_prefix)
}

/// `10:30` and `Re:invoice` are text; any other word before a colon that is no operator is refused by name.
fn is_text_prefix(word: &str) -> bool {
    matches!(word, "re" | "fw" | "fwd")
        || (!word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()))
}

/// Strip the characters the free-text builder never keeps.
fn clean(value: &str) -> String {
    value.chars().filter(|c| !"\"*()".contains(*c)).collect()
}

/// Operators whose negation the accumulator holds. `-is:read` and `-is:unread` are each other.
fn can_exclude(t: &OpTerm) -> bool {
    matches!(t.op.as_str(), "from" | "to" | "cc" | "bcc" | "label" | "in")
        || (t.op == "is"
            && matches!(
                t.value.trim().to_ascii_lowercase().as_str(),
                "read" | "unread"
            ))
}

fn refusal(t: &OpTerm) -> ParseError {
    let minus = if t.negated { "-" } else { "" };
    ParseError::UnsupportedOperator {
        operator: t.op.clone(),
        raw: format!("{minus}{}:{}", t.op, t.value),
    }
}

/// The first filter the flat terms cannot hold. Applying it anyway would answer a different search,
/// so it is refused by name.
fn unsupported(q: &Query) -> Option<ParseError> {
    // `a OR b` between two filters would be applied as both.
    for group in &q.op_or_groups {
        if let Some(second) = group.iter().filter(|t| !t.op.is_empty()).nth(1) {
            return Some(refusal(second));
        }
    }
    let grouped = q.op_or_groups.iter().flatten().filter(|t| !t.op.is_empty());
    // One value fits each of these filters; a second would silently replace the first.
    let mut held: Vec<(&str, &str)> = Vec::new();
    for t in q.ops.iter().chain(grouped) {
        if t.negated && !can_exclude(t) {
            return Some(refusal(t));
        }
        let value = t.value.trim();
        let slot = match t.op.as_str() {
            "has" | "is" => continue,
            // `-label:` shares the one label slot; the other exclusions are lists.
            "label" => "label",
            _ if t.negated => continue,
            "size" => "larger",
            op => op,
        };
        if held
            .iter()
            .any(|(s, v)| *s == slot && !v.eq_ignore_ascii_case(value))
        {
            return Some(refusal(t));
        }
        held.push((slot, value));
    }
    None
}

/// Apply one operator term onto the accumulator. `negated` routes a negated
/// term to its exclusion field instead of its positive field. A value that does
/// not parse is dropped.
fn apply_op(s: &mut SearchTerms, t: &OpTerm, now_ms: i64) {
    let value = t.value.trim();
    if value.is_empty() {
        return;
    }
    match t.op.as_str() {
        "from" => {
            if t.negated {
                s.negated_from.push(value.to_string());
            } else {
                s.from = Some(value.to_string());
            }
        }
        "to" => {
            if t.negated {
                s.negated_to.push(value.to_string());
            } else {
                s.to = Some(value.to_string());
            }
        }
        "cc" => {
            if t.negated {
                s.cc_negated.push(value.to_string());
            } else {
                s.cc = Some(value.to_string());
            }
        }
        "bcc" => {
            if t.negated {
                s.bcc_negated.push(value.to_string());
            } else {
                s.bcc = Some(value.to_string());
            }
        }
        "subject" => s.subject = Some(value.to_string()),
        "filename" => s.filename = Some(value.to_string()),
        "label" => {
            s.label = Some(value.to_string());
            s.label_negated = t.negated;
        }
        "in" => {
            let folder = value.to_ascii_uppercase();
            if t.negated {
                s.negated_in.push(folder);
            } else {
                s.in_folder = Some(folder);
            }
        }
        "after" => {
            if let Some(ms) = parse_date_ms(value) {
                s.after_ms = Some(ms);
            }
        }
        "before" => {
            if let Some(ms) = parse_date_ms(value) {
                s.before_ms = Some(ms);
            }
        }
        "newer" => {
            if let Some(ms) = parse_relative_ms(value, now_ms) {
                s.newer_ms = Some(ms);
            }
        }
        "older" => {
            if let Some(ms) = parse_relative_ms(value, now_ms) {
                s.older_ms = Some(ms);
            }
        }
        "size" => {
            if let Some(bytes) = parse_size_bytes(value) {
                // Gmail's bare `size:` behaves as an exact-or-larger
                // convenience alias for `larger:` (see field doc comment).
                s.size_min = Some(bytes);
            }
        }
        "larger" => {
            if let Some(bytes) = parse_size_bytes(value) {
                s.size_min = Some(bytes);
            }
        }
        "smaller" => {
            if let Some(bytes) = parse_size_bytes(value) {
                s.size_max = Some(bytes);
            }
        }
        "rfc822msgid" => {
            s.rfc822_message_id = Some(value.trim_matches(['<', '>']).to_string());
        }
        "has" => {
            let lower = value.to_ascii_lowercase();
            if lower == "attachment" || lower == "attachments" {
                s.has_attachment = true;
            }
        }
        "is" => match (t.negated, value.to_ascii_lowercase().as_str()) {
            (false, "unread") | (true, "read") => s.unread = true,
            (false, "read") | (true, "unread") => s.is_read = Some(true),
            (false, "starred") => s.starred = true,
            (false, "important") => s.important = true,
            _ => {}
        },
        _ => {}
    }
}

impl SearchTerms {
    /// Compile a parsed `rightkit_search` query into the flat accumulator.
    /// An OR group with one operator term is flattened to AND: that term applies
    /// as a top-level filter, and the bare-text terms form one text disjunction
    /// (or, for negated bare text, exclusions). `parse_search_checked` refuses a
    /// group with more.
    pub fn from_query(q: &Query, now_ms: i64) -> Self {
        let mut s = SearchTerms::default();
        for t in &q.ops {
            apply_op(&mut s, t, now_ms);
        }
        s.text.extend(q.text.iter().cloned());
        s.phrases.extend(q.phrases.iter().cloned());
        s.negated_text.extend(q.negated_text.iter().cloned());
        s.or_groups.extend(q.or_groups.iter().cloned());
        for group in &q.op_or_groups {
            let mut text_or: Vec<String> = Vec::new();
            for t in group {
                if !t.op.is_empty() {
                    apply_op(&mut s, t, now_ms);
                } else if t.negated {
                    let value = if t.is_phrase {
                        t.value.trim().to_string()
                    } else {
                        clean(&t.value)
                    };
                    if !value.is_empty() {
                        s.negated_text.push(value);
                    }
                } else {
                    let cleaned = clean(&t.value);
                    if !cleaned.is_empty() {
                        text_or.push(cleaned);
                    }
                }
            }
            if !text_or.is_empty() {
                s.or_groups.push(text_or);
            }
        }
        s
    }
}

/// Parse a search string into operators and free-text terms, returning a
/// typed `ParseError` when the query contains an unsupported operator or an
/// unbalanced group instead of silently mistreating it as free text.
pub fn parse_search_checked(q: &str) -> Result<SearchTerms, ParseError> {
    // macOS replaces typed quotes with curly ones; both mark a phrase.
    let q = q.replace(['\u{201c}', '\u{201d}', '\u{201e}', '\u{201f}'], "\"");
    let query = Query::parse(&q, &syntax())?;
    if let Some(error) = unsupported(&query) {
        return Err(error);
    }
    Ok(SearchTerms::from_query(&query, now_ms()))
}

/// Parse a search string into operators and free-text terms. Supports Gmail
/// parity v1 (from:/to:/cc:/bcc:/subject:/filename:, has:attachment, is:*,
/// after:/before:/newer:/older:, in:*, label:foo, negation, OR/brace
/// grouping), size:/larger:/smaller:/rfc822msgid:, quoted-phrase FTS terms,
/// and parenthesis grouping. Malformed input (unsupported operator,
/// unbalanced group) is treated as an empty match rather than propagating an
/// error — existing callers of this function are infallible; use
/// `parse_search_checked` where the error should reach the user.
pub fn parse_search(q: &str) -> SearchTerms {
    parse_search_checked(q).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_bare_text() {
        let s = parse_search("invoice march");
        assert_eq!(s.text, vec!["invoice", "march"]);
    }

    #[test]
    fn compiles_quoted_phrase_separately_from_bare_text() {
        let s = parse_search("\"invoice march\" urgent");
        assert_eq!(s.phrases, vec!["invoice march"]);
        assert_eq!(s.text, vec!["urgent"]);
        let fts = s.fts().unwrap();
        assert!(fts.contains("\"invoice march\""));
        assert!(
            !fts.contains("\"invoice march\"*"),
            "phrase must not be prefix-wildcarded: {fts}"
        );
    }

    #[test]
    fn compiles_negated_operator() {
        let s = parse_search("-from:alice");
        assert_eq!(s.negated_from, vec!["alice"]);
        assert!(s.from.is_none());
    }

    #[test]
    fn compiles_negated_quoted_phrase_as_exclusion() {
        let s = parse_search("-\"foo bar\"");
        assert_eq!(s.negated_text, vec!["foo bar"]);
        assert!(s.phrases.is_empty());
    }

    #[test]
    fn compiles_size_operators() {
        let s = parse_search("larger:5m");
        assert_eq!(s.size_min, Some(5_000_000));
        let s = parse_search("smaller:10k");
        assert_eq!(s.size_max, Some(10_000));
        let s = parse_search("size:1g");
        assert_eq!(s.size_min, Some(1_000_000_000));
    }

    #[test]
    fn compiles_rfc822msgid_strips_angle_brackets() {
        let s = parse_search("rfc822msgid:<abc123@mail.example.com>");
        assert_eq!(
            s.rfc822_message_id.as_deref(),
            Some("abc123@mail.example.com")
        );
    }

    #[test]
    fn compiles_or_group_of_bare_text() {
        let s = parse_search("march OR lunch");
        assert_eq!(
            s.or_groups,
            vec![vec!["march".to_string(), "lunch".to_string()]]
        );
    }

    #[test]
    fn compiles_paren_group_as_and() {
        let s = parse_search("(from:alice subject:invoice)");
        assert_eq!(s.from.as_deref(), Some("alice"));
        assert_eq!(s.subject.as_deref(), Some("invoice"));
    }

    #[test]
    fn operator_or_group_flattens_to_and_with_text_disjunction() {
        let s = parse_search("{from:alice urgent} -is:read");
        assert_eq!(s.from.as_deref(), Some("alice"));
        assert_eq!(s.or_groups, vec![vec!["urgent".to_string()]]);
    }

    #[test]
    fn unsupported_operator_yields_empty_terms_via_infallible_entry_point() {
        let s = parse_search("bogus:value");
        assert!(
            s.is_empty(),
            "malformed query degrades to empty match, not text"
        );
    }

    #[test]
    fn unsupported_operator_is_typed_error_via_checked_entry_point() {
        let err = parse_search_checked("bogus:value").unwrap_err();
        assert!(
            matches!(err, ParseError::UnsupportedOperator { operator, .. } if operator == "bogus")
        );
    }

    #[test]
    fn a_clock_time_is_text() {
        let s = parse_search_checked("meeting 10:30").unwrap();
        assert_eq!(s.text, vec!["meeting", "10:30"]);
        let s = parse_search_checked("-10:30").unwrap();
        assert_eq!(s.negated_text, vec!["10:30"]);
    }

    #[test]
    fn a_reply_or_forward_prefix_is_text() {
        for q in ["re:invoice", "Re:invoice", "FW:invoice", "Fwd:invoice"] {
            let s = parse_search_checked(q).unwrap();
            assert_eq!(s.text, vec![q], "{q}");
            assert!(s.subject.is_none(), "{q}");
        }
        let s = parse_search_checked("Re:\"march invoice\"").unwrap();
        assert_eq!(s.phrases, vec!["re march invoice"]);
        let s = parse_search_checked("Re:Fwd:\"march invoice\"").unwrap();
        assert_eq!(s.phrases, vec!["re:fwd march invoice"]);
    }

    #[test]
    fn a_known_operator_is_read_and_its_misspelling_is_refused_by_name() {
        let s = parse_search_checked("from:alice 10:30").unwrap();
        assert_eq!(s.from.as_deref(), Some("alice"));
        for q in ["form:alice", "re2:x", "10a:30", "form:\"alice b\""] {
            let err = parse_search_checked(q).unwrap_err();
            let name = q.split(':').next().unwrap();
            assert!(
                matches!(&err, ParseError::UnsupportedOperator { operator, .. } if operator == name),
                "{q}: {err}"
            );
        }
    }

    #[test]
    fn a_negation_that_cannot_be_applied_is_refused_not_inverted() {
        for q in [
            "-subject:newsletter",
            "-filename:a.pdf",
            "-has:attachment",
            "-is:starred",
            "-after:2026-01-01",
            "-larger:5m",
        ] {
            assert!(parse_search_checked(q).is_err(), "{q}");
        }
        assert!(parse_search_checked("-is:read").unwrap().unread);
        assert_eq!(
            parse_search_checked("-is:unread").unwrap().is_read,
            Some(true)
        );
    }

    #[test]
    fn a_filter_that_would_replace_or_and_another_is_refused() {
        for q in [
            "from:alice OR from:bob",
            "{from:alice to:bob}",
            "from:alice from:bob",
            "label:work -label:done",
        ] {
            assert!(parse_search_checked(q).is_err(), "{q}");
        }
        let s = parse_search_checked("-from:a -from:b from:c from:C").unwrap();
        assert_eq!(s.negated_from, vec!["a", "b"]);
    }

    // Ported from the retired operator_parse.rs unit tests.

    #[test]
    fn parses_dates_both_separators() {
        assert_eq!(parse_date_ms("1970-01-01"), Some(0));
        assert_eq!(parse_date_ms("1970/01/02"), Some(86_400_000));
    }

    #[test]
    fn rejects_malformed_dates() {
        assert_eq!(parse_date_ms("not-a-date"), None);
    }

    #[test]
    fn parses_relative_durations() {
        let now = now_ms();
        assert!(parse_relative_ms("2d", now).is_some());
        assert!(parse_relative_ms("1y", now).is_some());
        assert_eq!(parse_relative_ms("x", now), None);
        assert_eq!(parse_relative_ms("", now), None);
    }

    #[test]
    fn parses_size_suffixes() {
        assert_eq!(parse_size_bytes("500"), Some(500));
        assert_eq!(parse_size_bytes("5k"), Some(5_000));
        assert_eq!(parse_size_bytes("5K"), Some(5_000));
        assert_eq!(parse_size_bytes("5m"), Some(5_000_000));
        assert_eq!(parse_size_bytes("1g"), Some(1_000_000_000));
        assert_eq!(parse_size_bytes("1.5m"), Some(1_500_000));
    }

    #[test]
    fn rejects_malformed_sizes() {
        assert_eq!(parse_size_bytes(""), None);
        assert_eq!(parse_size_bytes("abc"), None);
        assert_eq!(parse_size_bytes("-5m"), None);
    }
}
