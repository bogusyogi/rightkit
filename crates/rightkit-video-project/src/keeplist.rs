//! The keep list an editor writes: one span per line, `START END [label]`, times in seconds
//! of the source. Blank lines and lines starting with `#` are skipped. The label is the third
//! word; anything after it is ignored.

use std::path::Path;

use crate::error::ProjectError;

#[derive(Debug, Clone, PartialEq)]
pub struct KeepSpan {
    pub start_s: f64,
    pub end_s: f64,
    pub label: String,
}

/// Parses a keep list. A line without two numbers is refused with its line number.
pub fn parse_keeplist(text: &str) -> Result<Vec<KeepSpan>, ProjectError> {
    let mut spans = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let mut time = || {
            words
                .next()
                .and_then(|w| w.parse::<f64>().ok())
                .filter(|t| t.is_finite())
                .ok_or_else(|| {
                    ProjectError::BadInput(format!(
                        "keep list line {}: expected `START END [label]` in seconds",
                        index + 1
                    ))
                })
        };
        let (start_s, end_s) = (time()?, time()?);
        spans.push(KeepSpan {
            start_s,
            end_s,
            label: words.next().unwrap_or_default().to_string(),
        });
    }
    Ok(spans)
}

/// Reads and parses the keep list at `path`.
pub fn read_keeplist(path: &Path) -> Result<Vec<KeepSpan>, ProjectError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| ProjectError::io(format!("reading {}", path.display()), e))?;
    parse_keeplist(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_blank_lines_are_skipped_and_the_label_is_the_third_word() {
        let spans = parse_keeplist("# take 2\n\n 1.5 3 hook extra\n4 5.25\n").unwrap();
        assert_eq!(
            spans,
            vec![
                KeepSpan {
                    start_s: 1.5,
                    end_s: 3.0,
                    label: "hook".into()
                },
                KeepSpan {
                    start_s: 4.0,
                    end_s: 5.25,
                    label: String::new()
                },
            ]
        );
        assert!(parse_keeplist("1.0 hook").is_err());
    }
}
