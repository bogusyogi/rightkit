# Changelog

## 0.1.3

- Fixed: waitlist mutations are now serialized per normalized email (via optional transactional `WAITLIST_COORDINATOR` Durable Object binding or per-email KV serialization fallback) and confirmation emails send a deterministic `Idempotency-Key` header so overlapping initial signups send at most one confirmation email and concurrent disjoint updates preserve every field.
- Additive: `WaitlistEnv.WAITLIST_COORDINATOR`, `handleWaitlistCoordinatorRequest`, and `confirmationIdempotencyKey`.

## 0.1.2

- `./cors` and `./rate-limit` entry points.
- `./update-feed`: the thin updater-manifest proxy for older installs. A malformed `Authorization` answers 401, and `platform` is passed to the upstream.

## 0.1.1

- The rate-limit counter is keyed by the same hash as `ip_hash`. 0.1.0 stored the raw IP address as the key for an hour.
- A failing rate-limit store no longer loses the signup.
- An unexpected failure answers `server_error` (500) with the CORS headers instead of throwing.
- A JSON body that is not an object answers `invalid_json`; it answered `invalid_email`.

## 0.1.0

- First release: configurable waitlist worker (allowed origins, detail fields, source, rate limit, optional confirmation email, keyed or plain IP hash).
