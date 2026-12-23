//! What a broker program reads from its command line: flag pairs, and a signed revocation list from a file
//! or standard input.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use crate::signed::MAX_DOCUMENT_BYTES;

/// `--name value` pairs, each name allowed and given once. `None` for anything else.
pub fn flags(rest: &[String], allowed: &[&str]) -> Option<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let mut items = rest.iter();
    while let Some(name) = items.next() {
        let key = name.strip_prefix("--")?;
        if !allowed.contains(&key) {
            return None;
        }
        let value = items.next()?;
        if out.insert(key.to_string(), value.clone()).is_some() {
            return None;
        }
    }
    Some(out)
}

/// The signed document in `file`, or on standard input. One over the size limit is refused, not cut short.
pub fn read_document(file: Option<&Path>) -> Result<String, String> {
    match file {
        Some(path) => {
            let name = path.display().to_string();
            let opened =
                std::fs::File::open(path).map_err(|e| format!("{name} could not be read: {e}"))?;
            read_bounded(opened, &name)
        }
        None => read_bounded(std::io::stdin().lock(), "standard input"),
    }
}

fn read_bounded(source: impl Read, name: &str) -> Result<String, String> {
    let limit = u64::try_from(MAX_DOCUMENT_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    // One byte past the limit tells a document that is too long from one that just fits.
    source
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{name} could not be read: {e}"))?;
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(format!("{name} is too large to be a signed document"));
    }
    String::from_utf8(bytes).map_err(|e| format!("{name} could not be read: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn only_allowed_flags_given_once_with_a_value_are_read() {
        let allowed = ["state-dir", "file"];
        let read = flags(&words("--state-dir /s --file f"), &allowed);
        assert_eq!(read.map(|map| map.len()), Some(2));
        for line in [
            "--label x",
            "state-dir /s",
            "--state-dir",
            "--state-dir /a --state-dir /b",
        ] {
            assert_eq!(flags(&words(line), &allowed), None, "{line}");
        }
    }

    #[test]
    fn a_document_over_the_limit_is_refused_and_one_at_the_limit_is_read() {
        let fits = vec![b'a'; MAX_DOCUMENT_BYTES];
        let read = read_bounded(fits.as_slice(), "list");
        assert_eq!(read.map(|text| text.len()), Ok(MAX_DOCUMENT_BYTES));
        let over = vec![b'a'; MAX_DOCUMENT_BYTES + 1];
        assert_eq!(
            read_bounded(over.as_slice(), "list"),
            Err("list is too large to be a signed document".to_string())
        );
    }
}
