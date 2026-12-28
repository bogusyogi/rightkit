# Changelog

## Unreleased

- New crate: a threaded WebRTC peer for host and viewer on `str0m` (offer and answer, trickle candidates, STUN and TURN, relay-only mode, DTLS fingerprint check, one H.264 track, `control` and `pointer` data channels, path statistics, ICE restart).
- `Peer::set_turn` adds or replaces the TURN allocation of a running peer, ahead of an ICE restart.
