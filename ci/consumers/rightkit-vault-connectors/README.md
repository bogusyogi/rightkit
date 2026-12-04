# rightkit-vault-connectors 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-connectors =0.1.0` exactly. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed assertion.

## What it proves

All of it offline: requests are built and inspected, never sent. A recording transport stands in for the network.

- `github` `pr.list`, `pr.read`, `pr.create` and `stripe` `invoice.list`: the exact final URL (fixed host, no port, canonical path, query in declaration order, defaults applied), the method, the JSON body, and the headers. The secret is in the declared auth header and in no other header, not in the URL, not in the body, not in `Debug` output; `redacted_headers` shows `[redacted]`.
- Forgery refusals for typed parameters: path traversal (`..`, `.`, `/`, `\`, `%2f`), userinfo and host tricks (`@`, `:`, `?`, `#`), CR and LF and other control characters, query injection (`&`, `%26`, out-of-set enum values, out-of-range limits, signs and non-ASCII digits), leading zeros, over-long values, unknown parameter names (`host`, `url`, `scheme`, `port`), missing required parameters, an unknown action and an unknown connector. An error's text carries no value the agent sent and no secret.
- Owner-defined custom actions: a valid definition loads and plans; every one of the template, host, parameter, header, response and file-level refusals fails at load with a fixed phrase (non-https or scheme in host, wildcard, port, userinfo, uppercase, IP literal, local name, CRLF, bad path templates, mismatched placeholders, mistyped parameter kinds, forbidden or secret-named headers, secret-named or empty response allow-lists, unknown fields, ids outside `custom.`, oversize and malformed files).
- Redaction: allow-listed scalars only (nested objects, arrays, unlisted and secret-named fields dropped); the secret, raw and percent-encoded, is scrubbed from strings; lists truncate at `max_items`; non-JSON and wrong-shape responses are refused; status 3xx, non-2xx and an oversize body map to `RedirectRefused`, `Upstream` and `ResponseTooLarge`; secrets shorter than 8 bytes, with CR or LF, a space or non-ASCII are refused.
- `Gateway::call` with `policy::authorize`: a standing grant allows and sends once; no grant, another path, another method, another host, a spent or fresh-every-use grant give approval required and send nothing and never ask for the secret; a mismatched or revoked principal is denied; a passed deadline is expired; an invalid request or unknown action is refused before the policy; a failing secret provider is unavailable; 302, 500, non-JSON and an oversize answer map to the right receipt status and exit code; the grant's `max_response_bytes` lowers the bound. Receipts name request, connector, action, host, method, path, decision and status, and contain no secret and no parameter value. A custom connector runs through the same gateway, with its secret in its own auth header.

## What it deliberately does not prove

- `HttpTransport` against a real server: no network is used. Its construction is exercised; TLS, the address policy on resolved addresses, the no-redirect rule and timeouts are `rightkit-http` behaviour proved by that crate's own consumer.
- Anything about GitHub's or Stripe's real responses beyond the shapes the recipe feeds in.

State: none. No files, no network, no process, no user data.
