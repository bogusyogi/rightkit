# rightkit-relay-worker

An iroh relay for one owner's devices, as a Cloudflare Worker with one Durable Object. It replaces a self-hosted `iroh-relay`: set its address as the endpoint's relay URL and change nothing else. Private package: it is deployed to the owner's own Cloudflare account, not published.

## What it carries

It forwards datagrams between devices that cannot reach each other directly. They are QUIC packets, encrypted end to end by the devices; the Worker sees endpoint ids, sizes and times, never contents. It stores the access list and one byte count a month.

| Route | Purpose |
| --- | --- |
| `GET /relay` | The relay WebSocket, `iroh-relay-v2` or `iroh-relay-v1` |
| `GET /ping`, `GET /generate_204` | The probes iroh sends |
| `POST /access` | Signed changes to the access list |
| `POST /circle` | A device's signed statement of its endpoint |
| `GET /health` | How owner devices are admitted, and whether the deployment has moved off `OWNERS` |

## Who gets in

A device proves its endpoint key by signing a fresh challenge. iroh's one-round-trip sign-in needs the TLS session's key material, which a Worker cannot read; iroh then falls back to the challenge by itself.

- **Owner devices** are the active devices of the signed list, once `CIRCLE_ROOT` is set (below). `OWNERS` then counts for nothing.
- **Until then**, they are the endpoint ids in `OWNERS` (64 hex characters each, comma separated). With none set, the Worker refuses everybody.
- **Every other device** needs an entry in the access list, which any owner device can change.

`POST /access` takes a JSON list of 1 to 256 changes, `{"id", "at", "until", "allowed"}`: the endpoint id, when the change was made, when the entry ends (`null` for never; both in ms) and whether the device may connect. Headers: `x-relay-key`, the signer's endpoint id, and `x-relay-signature`, its Ed25519 signature in hex over `rightkit-relay-access-v1`, the address's host and the SHA-256 of the body in hex, joined by line feeds.

For each device the latest `at` wins, and a refusal wins a tie, so replaying an older entry changes nothing. Entries are never deleted, because an older grant would then count as new. A removed or expired device loses its open connection: at once for a removal, within a minute for an expiry.

## The circle

`rightkit-circle-list` holds the rules. The list is the account's device roster, read from the D1 database of the owner's sync Worker, which is bound here read-only as `CIRCLE_DB`; the chain is verified here. Set `CIRCLE_ROOT` (the first device), `CIRCLE_ACCOUNT` and `CIRCLE_APP`; `CIRCLE_MAX_AGE_SECONDS` (900) is how long a list may be believed after it was last read. A setting that is missing refuses everybody, never a return to `OWNERS`.

With a circle, an access entry counts only while the device that signed it is on the list, and ends for good once that device is removed. A device that names a new endpoint keeps the entries it signed. Entries made before the circle was turned on, or before the signer was kept, have no device behind them: give them again. A change as new as the one held makes nothing longer.

A device names its endpoint once with `POST /circle` (`EndpointStatement`, signed by its roster key); a higher number replaces it. The endpoint key is never the roster key. The list is read again after 20 seconds and on each check of the open connections (once a minute), so a removed device loses its connection within about a minute.

## Limits

- 256 connections, 32 of them waiting to sign in for at most 10 seconds; 64 KiB a frame.
- 32 MiB of burst and then 16 MiB a second from each connection.
- `MONTHLY_GB` in total, 50 by default. Set to anything but a number above zero, the Worker refuses everybody and says so. The count is saved every 16 MiB and every minute while devices are connected, so a restart can lose a little of it.
- Workers Free: a WebSocket message counts as a twentieth of a request. Measured with iroh 1.4.1, 20 MB took about 21,300 messages, so the 100,000 requests a day carry about 1.9 GB. Over the allowance, Cloudflare refuses until 00:00 UTC.

## What it does not do

There is no QUIC address discovery (UDP 7842), because a Worker has no UDP. iroh then learns a device's public address only from port mapping, so more connections between two networks stay on the relay. Devices on one network still connect directly.

## Develop

It is Rust. Gate compiles it for `wasm32-unknown-unknown`, packs it into `build/` with `crates/rightkit-vault-sync-worker/scripts/package-worker.mjs` and runs the tests, which start that build in Cloudflare's local runtime and drive it over real sockets. Wrangler, Cloudflare's own tool, runs and deploys it; that is the only reason for `package.json`.

Once: `rustup target add wasm32-unknown-unknown`, `wasm-bindgen` 0.2.131 on the `PATH` (from its GitHub release, checked as the sync Worker's README says) and `pnpm fetch` in this folder. Then `gate build . --workspace rightkit-relay-worker`. `pnpm run deploy --var OWNERS:<ids>` deploys the last build.
