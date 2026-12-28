# Changelog

## Unreleased

- New crate: SSH terminal client over any `AsyncRead + AsyncWrite` stream, with a pinned host key, public key auth, a PTY, explicit list/new/resume of named sessions (tmux, or the `prana terminal` keeper on Windows hosts) and automatic reattach without input replay.
