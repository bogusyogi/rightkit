# Changelog

## 0.2.1

- Added loopback HTTP proxy (`proxy`), GitHub App installation token mint/revoke (`mint`), and pinned command execution (`pinned`) over `rightkit-password-vault` 0.4.0.

## 0.2.0

- GitHub's `pr.create` asks the owner each time: it publishes the agent's own text under the owner's name.
- `gitlab` connector: `mr.list`, read-only, on `gitlab.com`, with the `PRIVATE-TOKEN` header, an integer project id and a state enum. Keeps `iid`, `title`, `state` and `web_url`.
- `cloudflare` connector: `zone.list`, read-only, on `api.cloudflare.com`, with `Authorization: Bearer`, `page` (1 to 100) and `per_page` (1 to 50). Keeps `id`, `name`, `status` and the total count.
- `Gateway::standard` registers the GitHub, Stripe, GitLab and Cloudflare connectors.
- Custom actions: PUT, PATCH and DELETE are refused at load unless `owner_confirms_each_use` is `true`. With it set, the gateway hands every matching grant to `policy::authorize` as `FreshEveryUse`, unless the new `PolicyContext::confirmed` holds the same request (`RequestPlan::same_request`), so each call needs the owner's approval. New: `ActionSpec::owner_confirms_each_use` (default `false`), `HttpMethod::is_write`, `RequestPlan::owner_confirms_each_use` and `RequestPlan::is_write`.
- The secret scrub now removes the secret from result strings in JSON-escaped, percent-encoded (any case, and fully escaped), hex (any case), base64 and base64url (padded or not) forms, as well as raw, for secrets of 8 characters or more. A surviving form refuses the response. Secrets under 8 characters keep the raw and percent rule.
- The scrub also looks inside percent-decoded text and base64 or base64url runs at any alignment, so a secret inside a larger blob, or partly percent-encoded, is replaced whole. A number or boolean carrying the secret refuses the response.
- A declared object with none of its fields is refused as an unknown shape, not returned empty.
- `ActionSpec::plan` runs `validate` first, so a host-side connector meets the write rule too. `Receipt` gains `write` (serde default false), set from the plan's `is_write`.
- Tests: `tests/connector_bypass.rs`, offline, through a `Transport` double. They cover smuggled parameters and paths, dot segments, forged definitions, redirects, oversize bodies, unknown shapes, every secret encoding, error and receipt leaks, policy refusals, custom write methods and the new connectors.

## 0.1.1

- Requires `rightkit-password-vault` 0.3.0.

## 0.1.0

- First release (RightPass W4-03). `Connector` and `SpecConnector`; the `github` connector (`pr.list`, `pr.read`, `pr.create` on `api.github.com`); the `stripe` connector (`invoice.list`, read-only, on `api.stripe.com`); `custom::load_custom` for owner-defined actions declared as data (fixed host, method and path template, typed parameters, one auth header, a response allow-list), validated at load by the same check as the built-in actions.
- Request building is separate from sending: `ActionSpec::plan` gives a `RequestPlan` (no secret), `RequestPlan::bind` a `PreparedRequest` whose final URL and redacted headers can be inspected offline, `Transport` / `HttpTransport` is the only code that sends.
- `Gateway::call` runs `policy::authorize` on the planned host, method and canonical path, reads the secret only after `Decision::Allow`, executes through an `Authorization` only the gateway can make, and returns a `Receipt` for every call, refused ones included. Approval-required and denied calls send nothing.
- Request-forgery guards: typed, charset-closed parameters; percent-encoding of every value; no parameter reaches the host, scheme or port; CR, LF and every control character refused; assembled URL re-checked against its own host and path; HTTPS only, public addresses only, no proxy, no redirect, no retry; timeout and response size bounded by the action and lowered to the grant's `max_response_bytes`.
- The secret goes only into the declared auth header, is refused when shorter than 8 bytes or not printable ASCII, and is redacted by value (raw and percent-encoded) from every result string; errors are fixed text; responses are allow-listed scalar fields, with names that may carry a credential refused at load.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-vault-connectors`), offline. No unit tests, per the 2026-11-03 rule.
