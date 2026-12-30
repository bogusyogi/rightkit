# rightkit-circle-list

Who of the owner's devices may use a Worker. The list is the signed device roster of `rightkit-vault-sync`: one Cloudflare account, one list, and everything reads it. No pairing, setup codes or owner settings.

```rust
let mut circle = Circle::new(account, first_device, max_age_ms, pin);
let pin = circle.update(&entries, now)?; // keep `pin`
circle.bind(&statement)?; // EndpointStatement::sign(account, &keys, &endpoint, number)
let until = circle.admit(&endpoint, now);
```

## Rules

- The whole chain is verified here, from the first device the caller names.
- The highest entry seen is pinned: a shorter list, or one that differs at that place, is refused and the list held stays.
- The recovery code's entry and the sign-in entry are not devices and are never admitted.
- A device's roster id is not an iroh endpoint id. The device binds its endpoint with a statement signed by its roster signing key; a higher number replaces a lower one; no device's signing key may be an endpoint.
- Accepted limit: the device does not prove that it holds the endpoint's key. A false statement admits nobody else, because the relay asks for that key at sign-in. But a stolen device can, while it is still on the list, name any endpoint it knows of, one after another, and once it is removed every one of them is refused: guests, and computers that have not sent their own statement to this Worker. A computer on the list that holds its own endpoint is not affected. The remedy for a guest is a new endpoint key. An active device naming the endpoint does not help: a device holds one endpoint, so it would give up its own, and the block returns when it takes its own back.
- A list read more than `max_age_ms` ago admits nobody. A Worker that has not read it since waking keeps what was already let in, only while the last list taken is no older than that; a grant that has ended or says refused ends the connection at once.
- One read of the list is given ten seconds.
- A removal wins over any other grant: an endpoint a removed device had named is refused, also where an access list would let it in, unless an active device names it now; only an active device is ever taken as the holder of an endpoint, so a grant is never filed under a removed one. This reaches only endpoints whose statement this Worker has taken.

A roster entry carries no time, so the age is that of the caller's read. A store that keeps answering with an old list cannot be caught by age; the pin catches only a store that goes back.

## Feature `worker`

`host::Host` is the same list inside a Cloudflare Durable Object, reading the sync Worker's D1 (`CIRCLE_DB`), keeping the pin and statements in the object's storage. Settings are in the module's documentation.

It builds natively and for `wasm32-unknown-unknown`.

## What others must do before a deployment moves

Prana (each device):
- Sign an `EndpointStatement` with its roster key for the iroh endpoint id it uses on the relay, and for the key it signs signaling requests with.
- Keep `number` rising across restarts and key changes.
- `POST /circle` to the relay and to the signaling Worker, before first use and after a change. A Worker that never saw a statement neither admits that endpoint by the list nor keeps it out after a removal.

`rightkit-cloudflare-setup`:
- Bind the sync Worker's D1 database as `CIRCLE_DB` on the relay and signaling Workers.
- Set `CIRCLE_ROOT`, `CIRCLE_ACCOUNT` and `CIRCLE_APP`.
- Set them only once devices send statements: from then on `OWNERS` counts for nothing. Check `GET /health` says `moved: true`.

`rightkit-vault-sync`:
- Publish 0.3.0 before this crate can be published. The published 0.2.1 has the older list format and no sign-in entry.
- Later, to prove a list is current: a signed time in the list.
