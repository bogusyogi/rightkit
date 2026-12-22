//! Template rendering: `{{ <reference> }}` is replaced by the owner-approved value.
//! Text is read once, left to right. A value is written into the output and never scanned,
//! so a value that looks like a placeholder stays as it is.

use crate::reference::{Reference, ReferenceError};
use std::fmt;
use zeroize::Zeroizing;

/// Why a template could not be planned or rendered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateError {
    /// A `{{` opens a secret reference that has no closing `}}`.
    Unclosed,
    /// A `{{ ... }}` holds a secret reference that is malformed.
    BadReference(ReferenceError),
    /// The template names a reference that the plan did not list.
    UnknownReference,
    /// The number of values differs from the number of planned references.
    ValueCount,
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unclosed => f.write_str("template has an unclosed secret reference"),
            Self::BadReference(error) => write!(f, "template reference: {error}"),
            Self::UnknownReference => {
                f.write_str("template names a reference missing from the plan")
            }
            Self::ValueCount => f.write_str("value count does not match the planned references"),
        }
    }
}

impl std::error::Error for TemplateError {}

#[derive(Debug)]
enum Token<'a> {
    Text(&'a str),
    Secret(Reference),
}

/// Lists the distinct references in `text`, in order of first appearance.
pub fn plan(text: &str, scheme: &str) -> Result<Vec<Reference>, TemplateError> {
    let mut refs: Vec<Reference> = Vec::new();
    for token in tokenize(text, scheme)? {
        if let Token::Secret(reference) = token {
            if !refs.contains(&reference) {
                refs.push(reference);
            }
        }
    }
    Ok(refs)
}

/// Writes `text` with each reference replaced by its value. `refs` must be the list from
/// [`plan`] for the same text, and `values` answers it in the same order.
pub fn render(
    text: &str,
    scheme: &str,
    refs: &[Reference],
    values: &[Zeroizing<String>],
) -> Result<Zeroizing<String>, TemplateError> {
    if refs.len() != values.len() {
        return Err(TemplateError::ValueCount);
    }
    let tokens = tokenize(text, scheme)?;
    let value_bytes: usize = values.iter().map(|value| value.len()).sum();
    // Sized up front so the buffer never reallocates and leaves a copy of a value behind.
    let mut out = Zeroizing::new(String::with_capacity(text.len() + value_bytes));
    for token in tokens {
        match token {
            Token::Text(part) => out.push_str(part),
            Token::Secret(reference) => {
                let index = refs
                    .iter()
                    .position(|planned| *planned == reference)
                    .ok_or(TemplateError::UnknownReference)?;
                let value = values.get(index).ok_or(TemplateError::ValueCount)?;
                out.push_str(value.as_str());
            }
        }
    }
    Ok(out)
}

fn tokenize<'a>(text: &'a str, scheme: &str) -> Result<Vec<Token<'a>>, TemplateError> {
    let prefix = format!("{scheme}://");
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("{{") {
        if !before.is_empty() {
            tokens.push(Token::Text(before));
        }
        let Some((content, tail)) = after.split_once("}}") else {
            // No closing braces left: only text is allowed after this point.
            if after
                .split("{{")
                .any(|piece| piece.trim_start().starts_with(prefix.as_str()))
            {
                return Err(TemplateError::Unclosed);
            }
            tokens.push(Token::Text("{{"));
            tokens.push(Token::Text(after));
            return Ok(tokens);
        };
        if content.contains("{{") {
            // The first opening brace is text; the next one may open a reference.
            tokens.push(Token::Text("{{"));
            rest = after;
            continue;
        }
        let trimmed = content.trim();
        if trimmed.starts_with(prefix.as_str()) {
            let reference =
                Reference::parse(trimmed, scheme).map_err(TemplateError::BadReference)?;
            tokens.push(Token::Secret(reference));
        } else {
            tokens.push(Token::Text("{{"));
            tokens.push(Token::Text(content));
            tokens.push(Token::Text("}}"));
        }
        rest = tail;
    }
    if !rest.is_empty() {
        tokens.push(Token::Text(rest));
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    const SCHEME: &str = "example";

    #[test]
    fn plan_lists_distinct_references_in_order() -> TestResult {
        let text = "a {{ example://i/one }} b {{example://v/i/two}} c {{ example://i/one }}";
        let refs = plan(text, SCHEME)?;
        assert_eq!(refs.len(), 2);
        let first = refs.first().ok_or("missing first reference")?;
        assert_eq!(first.field, "one");
        let second = refs.get(1).ok_or("missing second reference")?;
        assert_eq!(second.collection.as_deref(), Some("v"));
        Ok(())
    }

    #[test]
    fn render_never_rescans_a_value() -> TestResult {
        let text = "x {{ example://i/one }} y {{ example://i/two }}";
        let refs = plan(text, SCHEME)?;
        let values = vec![
            Zeroizing::new("{{ example://i/two }}".to_owned()),
            Zeroizing::new("synthetic-value".to_owned()),
        ];
        let out = render(text, SCHEME, &refs, &values)?;
        assert_eq!(out.as_str(), "x {{ example://i/two }} y synthetic-value");
        Ok(())
    }

    #[test]
    fn refuses_unclosed_reference() {
        assert_eq!(
            plan("{{ example://i/one", SCHEME),
            Err(TemplateError::Unclosed)
        );
        assert_eq!(
            plan("{{ oops {{ example://i/one", SCHEME),
            Err(TemplateError::Unclosed)
        );
    }

    #[test]
    fn leaves_other_braces_untouched() -> TestResult {
        let text = "{{ hello }} and {{}} then {{ example://i/one }}";
        let refs = plan(text, SCHEME)?;
        assert_eq!(refs.len(), 1);
        let values = vec![Zeroizing::new("synthetic-value".to_owned())];
        let out = render(text, SCHEME, &refs, &values)?;
        assert_eq!(out.as_str(), "{{ hello }} and {{}} then synthetic-value");
        Ok(())
    }

    #[test]
    fn refuses_bad_reference_and_value_count() -> TestResult {
        assert!(matches!(
            plan("{{ example://only }}", SCHEME),
            Err(TemplateError::BadReference(_))
        ));
        let refs = plan("{{ example://i/one }}", SCHEME)?;
        assert_eq!(
            render("{{ example://i/one }}", SCHEME, &refs, &[]).err(),
            Some(TemplateError::ValueCount)
        );
        Ok(())
    }
}
