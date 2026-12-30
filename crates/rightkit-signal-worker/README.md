# rightkit-signal-worker

Sealed signaling between one owner's computers and the phones they granted, as a Cloudflare Worker with two Durable Objects. Optional: it is deployed to the owner's own Cloudflare account, not published. It never carries media, input or files.

| Route | Signed by | Purpose |
| --- | --- | --- |
| `GET /rooms/<computer id>/<session>` | that computer, or a phone it granted | The session's WebSocket |
| `POST /access` | an owner computer | Grants and removals for phones, to itself only |
| `POST /turn` | an owner computer | Short-lived TURN credentials for one session |
| `POST /turn/revoke` | an owner computer | Ends a session's credentials |
| `POST /circle` | the statement's own signature | A device's signed statement of its endpoint |
| `GET /health` | nobody | How owner computers are admitted, and whether the deployment has moved off `OWNERS` |

`<session>` is 32 lower-case hex characters the computer chooses. Ids are Ed25519 public keys in hex.

## Signing

Every route takes `x-signal-key` (the device id), `x-signal-at` (now, in ms; 5 minutes of slack) and `x-signal-signature`: Ed25519 in hex over `rightkit-signal-v1`, the address's host, the method, the path, the time and the SHA-256 of the body in hex, joined by line feeds. A WebSocket upgrade signs `GET` and an empty body.

Owner computers are the active devices of the account's signed list once `CIRCLE_ROOT` is set, as in `rightkit-relay-worker`: the device names the signing key it uses here with `POST /circle` (an `EndpointStatement` of `rightkit-circle-list`), and `OWNERS` then counts for nothing. A removed computer's session ends within about a minute and its relay credentials are revoked. Until then, owner computers are the ids in `OWNERS`; with none set the Worker refuses everybody. `POST /access` takes 1 to 256 of `{"id", "at", "until", "allowed", "turn"}`: the latest `at` wins, of two with the same `at` the one that gives less wins in each part, the earlier end too, and entries are never deleted.

## A session

Binary messages are sealed envelopes, passed on unread. Seal them end to end before they get here: the Worker checks who connects, not what is inside. Text messages from the Worker are `peer_joined`, `peer_left`, `host_unavailable`, `rate_limited`, `queue_full`, `too_large` and `not_granted`. Either end sends the text `close` to end the session.

- A session belongs to the first phone that joins it.
- A phone is refused with `503 host_unavailable` while the computer is not connected. Nothing waits for a computer and nothing wakes it.
- Envelopes for a phone that is not connected wait: at most 32 and 256 KiB, for 60 seconds. An envelope is at most 16 KiB.
- A device sends 32 envelopes at once, then one a second.
- When the computer leaves or either end says `close`, every row of the session is deleted.

## TURN

Set the Worker secrets `TURN_KEY_ID` and `TURN_KEY_API_TOKEN`; without them `/turn` answers `turn_not_configured`. `POST /turn` takes `{"session", "phone", "relayed_bytes"}` and answers the provider's `iceServers` and when they end. Ask again, with the bytes relayed so far, to carry on. `POST /turn/revoke` takes `{"session", "relayed_bytes"}`.

One relayed session at a time, 30 minutes at most, credentials of 600 seconds, and `MONTHLY_GB` (50) of estimated relay a month: each issue counts 300 MB (2 Mbps both ways for its lifetime) and is never given back. The estimate is not the provider's bill. Removing a grant revokes its credentials.

| Answer | Meaning |
| --- | --- |
| `turn_not_granted` 403 | The phone has no TURN grant |
| `turn_busy` 409 | Another session holds the relay |
| `issuance_unknown` 409 | An issue has no known outcome yet; its reservation is held until it would end |
| `session_over` 410 | 30 minutes passed, or the session was revoked |
| `quota_exceeded` 429 | The month's estimate is used up |
| `provider_quota` 429, `provider_rejected` 502 | The provider refused; nothing was issued |
| `provider_unknown` 504 | The provider may have issued; see `issuance_unknown` |
| `revoke_unresolved` 502 | The provider did not confirm; the credentials are held until they end |

The computer closing its peer connection is the real cutoff; a revocation is not.

## Develop

As `rightkit-relay-worker`: `wasm32-unknown-unknown`, `wasm-bindgen` 0.2.131 on the `PATH`, `pnpm fetch` here, then `gate build . --workspace rightkit-signal-worker`. `pnpm run deploy --var OWNERS:<ids>` deploys the last build.
