# Changelog

## 0.2.0

- A removal from the device list wins over a phone grant for the keys the removed device had named, also after a restart. Live relay (TURN) credentials of a removed computer or phone are revoked within about a minute, whether or not it is connected.
- Owner computers can be admitted by the account's signed device list (`rightkit-circle-list`) in place of `OWNERS`: a device posts a signed statement of its signaling key to `POST /circle`, and a removed computer's session ends and its relay credentials are revoked. A deployment that sets only `OWNERS` behaves as before.
- Added `GET /health`: how owner computers are admitted, and `moved: false` while that is `OWNERS`.
- `ed25519-dalek` 3, on the fixed `curve25519-dalek` (RUSTSEC-2026-0620).
- New crate: an owner's optional signaling Worker. One Durable Object per session carries sealed envelopes between a computer and a phone it granted, and one ledger holds the grants and hands out short-lived TURN credentials within a budget.
