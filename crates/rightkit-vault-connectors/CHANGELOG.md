# Changelog

## 0.1.1

- Requires `rightkit-password-vault` 0.3.0.

## 0.1.0

- First release (RightPass W4-03). `Connector` and `SpecConnector`; the `github` connector (`pr.list`, `pr.read`, `pr.create` on `api.github.com`); the `stripe` connector (`invoice.list`, read-only, on `api.stripe.com`); `custom::load_custom` for owner-defined actions declared as data (fixed host, method and path template, typed parameters, one auth header, a response allow-list), validated at load by the same check as the built-in actions.
- Request building is separate from sending: `ActionSpec::plan` gives a `RequestPlan` (no secret), `RequestPlan::bind` a `PreparedRequest` whose final URL and redacted headers can be inspected offline, `Transport` / `HttpTransport` is the only code that sends.
- `Gateway::call` runs `policy::authorize` on the planned host, method and canonical path, reads the secret only after `Decision::Allow`, executes through an `Authorization` only the gateway can make, and returns a `Receipt` for every call, refused ones included. Approval-required and denied calls send nothing.
- Request-forgery guards: typed, charset-closed parameters; percent-encoding of every value; no parameter reaches the host, scheme or port; CR, LF and every control character refused; assembled URL re-checked against its own host and path; HTTPS only, public addresses only, no proxy, no redirect, no retry; timeout and response size bounded by the action and lowered to the grant's `max_response_bytes`.
- The secret goes only into the declared auth header, is refused when shorter than 8 bytes or not printable ASCII, and is redacted by value (raw and percent-encoded) from every result string; errors are fixed text; responses are allow-listed scalar fields, with names that may carry a credential refused at load.
- Proven by the registry consumer recipe (`ci/consumers/rightkit-vault-connectors`), offline. No unit tests, per the 2026-11-03 rule.
