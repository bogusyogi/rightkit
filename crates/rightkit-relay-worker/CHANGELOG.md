# Changelog

## 0.2.0

- A removal from the device list wins over the signed access list for the endpoints the removed device had named, also after a restart.
- Owner devices can be admitted by the account's signed device list (`rightkit-circle-list`) in place of `OWNERS`: a device posts a signed statement of its endpoint to `POST /circle`, and a removed device loses its open connection. A deployment that sets only `OWNERS` behaves as before.
- Added `GET /health`: how owner devices are admitted, and `moved: false` while that is `OWNERS`.
- `ed25519-dalek` 3, on the fixed `curve25519-dalek` (RUSTSEC-2026-0620).
- Fixed: an entry that ended more than 30 days ago was deleted, so an older signed grant for that device, sent again, admitted it. Entries stay.
- Fixed: a `MONTHLY_GB` that is not a number, or has a space around it, counted as no allowance and stopped all traffic without a word. A space is ignored, and anything else is refused with the reason.
- New crate, in Rust, which replaces the TypeScript package `@rightkit/relay-worker` with the same behaviour: an iroh relay for one owner's devices as a Cloudflare Worker and one Durable Object. It speaks `iroh-relay-v1` and `iroh-relay-v2` over WebSocket, so an endpoint needs only this address as its relay URL. Owner devices are set at deploy time; every other device needs a signed entry in the access list, and removing it closes its open connection.
