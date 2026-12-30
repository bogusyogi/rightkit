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
- A list read more than `max_age_ms` ago admits nobody.
- A removal wins over any other grant: an endpoint a removed device had named is refused, also where an access list would let it in, unless an active device names it now. This reaches only endpoints whose statement this Worker has taken.

A roster entry carries no time, so the age is that of the caller's read. A store that keeps answering with an old list cannot be caught by age; the pin catches only a store that goes back.

## Feature `worker`

`host::Host` is the same list inside a Cloudflare Durable Object, reading the sync Worker's D1 (`CIRCLE_DB`), keeping the pin and statements in the object's storage. Settings are in the module's documentation.

It builds natively and for `wasm32-unknown-unknown`.
