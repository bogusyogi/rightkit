# Changelog

## Unreleased

- New crate: a threaded WebRTC peer for host and viewer on `str0m` (offer and answer, trickle candidates, STUN and TURN, relay-only mode, DTLS fingerprint check, one H.264 track, `control` and `pointer` data channels, path statistics, ICE restart).
- `Peer::set_turn` adds or replaces the TURN allocation of a running peer, ahead of an ICE restart.
- A `Peer` that fails to set up ends its socket reader threads; an address that cannot be bound is skipped unless none can be.
- A socket that keeps failing no longer spins a core; errors such as an ICMP port unreachable still do not end its reader.
