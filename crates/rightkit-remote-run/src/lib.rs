//! Running a command for another computer or for the owner. The argument, branch, digest and paging
//! checks are always here; the run engines (`owner`, `peer`) are behind the `engine` feature.
//! Every approval and grant decision is the host's.

mod checkout;
#[cfg(feature = "engine")]
pub mod owner;
#[cfg(feature = "engine")]
pub mod peer;
#[cfg(feature = "engine")]
mod tree;

pub use checkout::{check_out_exact, Checkout, GitOutput, Refusal};
#[cfg(feature = "engine")]
pub use owner::Via;
#[cfg(feature = "engine")]
pub use tree::stop_tree;

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use rightkit_fs::digest::Sha256Hasher;

/// Runs `peer` when the request's `tool` is `peer_tool`, else `owner`: a request that names no
/// tool is the owner's.
#[cfg(feature = "engine")]
pub fn route_by_tool<T>(
    params: &serde_json::Value,
    peer_tool: &str,
    peer: impl FnOnce() -> T,
    owner: impl FnOnce() -> T,
) -> T {
    if params["tool"] == peer_tool {
        peer()
    } else {
        owner()
    }
}

/// A flag or relative value: ASCII letters, digits and `-_.,@+/`, not absolute, no `..` part.
pub fn plain_arg(arg: &str, max_bytes: usize) -> bool {
    !arg.is_empty()
        && arg.len() <= max_bytes
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.,@+/".contains(&b))
        && !arg.starts_with('/')
        && !arg.split('/').any(|part| part == "..")
}

/// A [`plain_arg`] that can be a branch name and never reads as a flag or a revision expression.
pub fn branch_ok(branch: &str, max_bytes: usize) -> bool {
    plain_arg(branch, max_bytes)
        && !branch.starts_with('-')
        && !branch.ends_with('/')
        && !branch.ends_with(".lock")
        && !branch.contains("//")
        && !branch.contains("@{")
}

/// The full 40-character lowercase hex id of a commit.
pub fn is_commit_sha(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `owner/name`, lowercase, of a repository remote URL.
pub fn repo_slug(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let mut parts = trimmed.rsplit(['/', ':']);
    let name = parts.next()?;
    let owner = parts.next()?;
    (!name.is_empty() && !owner.is_empty()).then(|| format!("{owner}/{name}").to_ascii_lowercase())
}

/// No control, bidi or invisible character, so what a person reads is what the text holds.
pub fn shows_as_written(text: &str) -> bool {
    !text.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{200B}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2028}'..='\u{2029}'
                    | '\u{2060}'..='\u{2064}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            )
    })
}

/// [`shows_as_written`] for a command argument, which may also hold newlines and tabs.
pub fn argument_shows_as_written(text: &str) -> bool {
    !text.chars().any(|c| {
        matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2028}'..='\u{2029}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        ) || (c.is_control() && !matches!(c, '\n' | '\t'))
    })
}

/// SHA-256 over each part and argument preceded by its length, so no two lists collide by joining.
pub fn bound_digest(parts: &[&str], args: &[String]) -> String {
    let mut ctx = Sha256Hasher::new();
    for part in parts.iter().copied().chain(args.iter().map(String::as_str)) {
        ctx.update(&(part.len() as u64).to_le_bytes());
        ctx.update(part.as_bytes());
    }
    ctx.finalize()
}

/// At most `max` bytes of `buf` from `from` as text, and the offset to continue at. A character
/// split at the end is left for the next call unless `done` and the buffer ends there.
pub fn chunk(buf: &[u8], from: usize, done: bool, max: usize) -> (String, usize) {
    let from = from.min(buf.len());
    let end = (from + max).min(buf.len());
    let slice = &buf[from..end];
    match std::str::from_utf8(slice) {
        Ok(text) => (text.to_string(), end),
        Err(e) if !(done && end == buf.len()) && e.valid_up_to() > 0 => {
            let valid = e.valid_up_to();
            (
                String::from_utf8_lossy(&slice[..valid]).into_owned(),
                from + valid,
            )
        }
        Err(_) => (String::from_utf8_lossy(slice).into_owned(), end),
    }
}

/// At most `max` bytes of the file at `path` from `from`; empty when it cannot be opened.
pub fn read_from(
    path: &Path,
    from: u64,
    max: usize,
    read_failed: impl FnOnce(std::io::Error),
) -> Vec<u8> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    if file.seek(SeekFrom::Start(from)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if let Err(error) = file.take(max as u64).read_to_end(&mut buf) {
        read_failed(error);
    }
    buf
}

#[cfg(all(test, feature = "engine"))]
mod route_tests {
    use super::route_by_tool;
    use serde_json::json;

    #[test]
    fn only_the_named_tool_goes_to_the_peer_engine() {
        let route = |params| route_by_tool(&params, "peer.run", || "peer", || "owner");
        assert_eq!(route(json!({"tool": "peer.run"})), "peer");
        assert_eq!(route(json!({"tool": "owner.run"})), "owner");
        assert_eq!(route(json!({})), "owner");
    }
}
