use std::fmt;

use crate::Error;

/// A tmux session name that is safe to place in a remote command line: 1 to 64 ASCII letters,
/// digits, `_` or `-`, not starting with `-`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionName(String);

impl SessionName {
    pub fn new(name: &str) -> Result<Self, Error> {
        let allowed = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-';
        if name.is_empty() || name.len() > 64 || name.starts_with('-') || !name.bytes().all(allowed)
        {
            return Err(Error::BadSessionName);
        }
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A tmux command for the host's login shell. The PATH tail covers package-manager installs that a
/// non-interactive SSH command does not see. `=name` stays quoted: zsh expands a bare leading `=`.
pub(crate) fn tmux(arguments: &str) -> String {
    format!("PATH=\"$PATH:/opt/homebrew/bin:/usr/local/bin\" tmux -u {arguments}")
}

/// The Windows host's session keeper. It is run without a PTY: it answers `ok` or `no <reason>` on
/// one line, then carries frames in and terminal bytes out.
pub(crate) fn keeper(arguments: &str) -> String {
    format!("prana terminal {arguments}")
}

/// Keystrokes as the keeper's frames (kind 0, big-endian `u16` length, bytes).
pub(crate) fn input_frames(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 3);
    for chunk in bytes.chunks(8 * 1024) {
        out.push(0);
        out.extend_from_slice(&(chunk.len() as u16).to_be_bytes());
        out.extend_from_slice(chunk);
    }
    out
}

/// A new size in cells as the keeper's frame (kind 1).
pub(crate) fn resize_frame(cols: u16, rows: u16) -> [u8; 7] {
    let (c, r) = (cols.to_be_bytes(), rows.to_be_bytes());
    [1, 0, 4, c[0], c[1], r[0], r[1]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_the_keepers_own() {
        use rightkit_pty_keeper::wire;
        let long = vec![b'x'; wire::MAX_FRAME + 5];
        assert_eq!(input_frames(&long), wire::input_frames(&long));
        assert_eq!(resize_frame(300, 50), wire::resize_frame(300, 50));
    }

    #[test]
    fn only_plain_names_reach_a_command_line() {
        for bad in ["", "-x", "a b", "a;id", "a'b", "$(id)", "a.b", "a:1", "a\n"] {
            assert!(SessionName::new(bad).is_err(), "{bad:?}");
        }
        assert!(SessionName::new(&"a".repeat(65)).is_err());
        assert_eq!(SessionName::new("work_2-b").unwrap().as_str(), "work_2-b");
    }
}
