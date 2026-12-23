//! What a search field does with its keystrokes, and what typed text names a thing to open.

use std::ffi::OsStr;
use std::path::PathBuf;

/// One UTF-16 unit of typed text. A high surrogate is held in `high` until its pair arrives;
/// `None` while waiting, and for a unit that makes no character.
pub fn utf16_typed(high: &mut Option<u16>, unit: u16) -> Option<char> {
    let decoded = match (high.take(), unit) {
        (Some(first), 0xDC00..=0xDFFF) => char::decode_utf16([first, unit]).next(),
        (_, 0xD800..=0xDBFF) => {
            *high = Some(unit);
            return None;
        }
        _ => char::decode_utf16([unit]).next(),
    };
    decoded.and_then(Result::ok)
}

/// Removes the character before `caret`, or back over the word before it when `word`.
pub fn backspace(line: &mut Vec<char>, caret: &mut usize, word: bool) -> bool {
    if *caret == 0 {
        return false;
    }
    let mut start = *caret - 1;
    if word {
        while start > 0 && line[start] == ' ' {
            start -= 1;
        }
        while start > 0 && line[start - 1] != ' ' {
            start -= 1;
        }
    }
    line.drain(start..*caret);
    *caret = start;
    true
}

/// Typed text that names something to open.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// An `http` or `https` address.
    Address,
    /// A drive, share or `~` path; `~` is `home` when there is one. The path may not exist.
    Path(PathBuf),
}

pub fn typed_target(text: &str, home: Option<&OsStr>) -> Option<Target> {
    let lower = text.to_lowercase();
    let address = lower
        .strip_prefix("https://")
        .or(lower.strip_prefix("http://"));
    if address.is_some_and(|rest| !rest.is_empty() && !rest.contains(' ')) {
        return Some(Target::Address);
    }
    let bytes = text.as_bytes();
    let drive = bytes.len() >= 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/');
    let tilde = text.starts_with('~');
    if !(drive || tilde || text.starts_with("\\\\")) {
        return None;
    }
    Some(Target::Path(match (tilde, home) {
        (true, Some(profile)) => {
            PathBuf::from(profile).join(text[1..].trim_start_matches(['\\', '/']))
        }
        _ => PathBuf::from(text),
    }))
}
