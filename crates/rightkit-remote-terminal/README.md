# rightkit-remote-terminal

SSH terminal client for a phone or desktop app, over any `AsyncRead + AsyncWrite` stream (a TCP socket or a tunnel).

- The host key is pinned. `read_host_key` is the only way to learn one; an unpinned or changed key is refused before authentication.
- The caller supplies the private key (Ed25519 or ECDSA).
- `list_sessions`, `Open::New` and `Open::Resume` of named sessions. A missing session is an error, never a new shell.
- Unix hosts use tmux over a PTY. Windows hosts run `prana terminal` (the `rightkit-pty-keeper` protocol) without a PTY.
- After a lost stream the session is reattached by name. Input typed meanwhile is rejected, not replayed.

The live test (Linux) needs `sshd` and `tmux` installed and fails without them.
