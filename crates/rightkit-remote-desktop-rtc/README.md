# rightkit-remote-desktop-rtc

One WebRTC `Peer` for both ends of a remote desktop session, in pure Rust on `str0m` (no OpenSSL).

- The host offers or answers; `Role` decides which side sends video.
- `offer`, `answer`, `accept_answer` and `add_remote_candidate` carry signaling. Send it sealed. Every remote description is refused unless its DTLS fingerprint equals the one the sealed envelope named.
- `send_video` takes one encoded H.264 access unit (Annex B); the viewer gets access units back as events and calls `request_keyframe`.
- `control` is ordered and reliable. `pointer` is unordered and never retransmitted.
- `stats` reports the candidate pair the engine selected (`Host`, `ServerReflexive` or `Relayed`), bytes and round trip time.
- Calling `offer` again restarts ICE. `relay_only` uses TURN candidates only.

STUN servers and the TURN server are socket addresses; resolve names first. TURN is UDP only.
