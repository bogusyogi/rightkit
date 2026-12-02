//! Total repository-path order.
//!
//! Port of `blueprint/src/graph/path-order.mjs`: paths compare by the bytes of their canonical
//! form (slashes normalised, a leading `./` removed, Unicode NFC), then by the bytes of the
//! slash-normalised form before NFC, so two spellings of one canonical path still have one order.

use std::borrow::Cow;
use std::cmp::Ordering;
use unicode_normalization::UnicodeNormalization;

fn slash_normalized(value: &str) -> Cow<'_, str> {
    if !value.contains('\\') && !value.starts_with("./") {
        return Cow::Borrowed(value);
    }
    let replaced = value.replace('\\', "/");
    match replaced.strip_prefix("./") {
        Some(stripped) => Cow::Owned(stripped.to_owned()),
        None => Cow::Owned(replaced),
    }
}

fn nfc(value: &str) -> Cow<'_, str> {
    if value.is_ascii() {
        Cow::Borrowed(value)
    } else {
        Cow::Owned(value.nfc().collect())
    }
}

/// A repository path with slashes normalised, a leading `./` removed and Unicode NFC applied.
pub fn normalize_repo_path(value: &str) -> String {
    nfc(&slash_normalized(value)).into_owned()
}

/// Total repository-path order: canonical bytes, then pre-NFC slash-normalised bytes.
pub fn compare_repo_paths(left: &str, right: &str) -> Ordering {
    let left = slash_normalized(left);
    let right = slash_normalized(right);
    nfc(&left)
        .as_bytes()
        .cmp(nfc(&right).as_bytes())
        .then_with(|| left.as_bytes().cmp(right.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slashes_and_leading_dot_do_not_change_order() {
        assert_eq!(compare_repo_paths("a\\b.rs", "./a/b.rs"), Ordering::Equal);
        assert_eq!(compare_repo_paths("a/b.rs", "a/c.rs"), Ordering::Less);
    }

    #[test]
    fn composed_and_decomposed_forms_share_a_canonical_form() {
        let composed = "caf\u{e9}.rs";
        let decomposed = "cafe\u{301}.rs";
        assert_eq!(normalize_repo_path(decomposed), composed);
        assert_ne!(compare_repo_paths(composed, decomposed), Ordering::Equal);
    }
}
