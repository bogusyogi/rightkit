# rightkit-pty-keeper

Named shell sessions over `rightkit-pty` (ConPTY with native PowerShell on Windows), kept in the user's own process so a lost connection can resume them.

- Host: hold `serve(dir, native_shell())` while the user's program runs. Only the current user can connect.
- Command: route `terminal …` to `cli(dir, args)`: `allow`, `forbid`, `list`, `new`, `resume`, `close`.
- Phone: run `terminal new|resume <name> <cols> <rows>` over SSH without a PTY, read the `ok` or `no <reason>` line, then send `wire` frames and read terminal bytes.
- Off until `allow`ed at the computer. At most 8 sessions with 512 KiB of scrollback each. `resume` never starts a shell. Sessions end with the keeper's process.
