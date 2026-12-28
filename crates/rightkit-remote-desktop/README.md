# rightkit-remote-desktop

Session and input rules for viewing and controlling a desktop from a paired device. Pure Rust: the host app supplies transport, capture, input injection, consent UI and the lock and secure-desktop signals.

- `session::Session` starts view-only; one controller after an explicit grant. Every call that ends or interrupts control returns the keys and buttons to release.
- `wire` encodes the reliable `control` messages (bounded JSON) and the 20-byte `pointer` message.
- `ice` and `budget` cover relay credentials and usage limits.

No audio, clipboard or recording. Not published.
