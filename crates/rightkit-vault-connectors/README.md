# rightkit-vault-connectors

Typed service connectors for an agent-facing credential broker. An agent can run a named action and read an allow-listed answer. It never sees the credential, never composes a URL and has no generic HTTP tool.

**Status: unreviewed.** No independent security review has been done. Use synthetic credentials until one has passed.

## What it does

- An **action** is one fixed host, one method, one path template with typed parameters, one auth header and a response allow-list (`ActionSpec`). A grant for a resource does not authorise arbitrary requests: the host, method and path must all match.
- `github`: `pr.list`, `pr.read`, `pr.create` on `api.github.com`. Owner and repository are `Slug`s, the number a `Number`; the pull request body text is not returned.
- `stripe`: `invoice.list`, read-only, on `api.stripe.com`. Payment-page links are not returned.
- `gitlab`: `mr.list`, read-only, on `gitlab.com`. The token goes in the `PRIVATE-TOKEN` header; the project is an integer id and the state one word of a fixed set. Only the number, title, state and web link come back.
- `cloudflare`: `zone.list`, read-only, on `api.cloudflare.com`. The token goes in `Authorization: Bearer`; `page` is 1 to 100 and `per_page` 1 to 50. Only the zone's id, name and status come back, with the service's total count.
- `load_custom(json, transport)`: owner-defined actions from data. The same `ActionSpec::validate` runs, so a custom action is exactly as constrained as a built-in one. Custom connector ids start with `custom.` so none can shadow a built-in.
- `Gateway::call(&CallRequest, &PolicyContext, &dyn SecretProvider) -> CallOutcome`: plan, `policy::authorize`, and only on `Decision::Allow` read the secret and send. Approval-required, denied, expired and invalid calls send nothing and never ask for the secret. Every call returns a `Receipt`.
- `Connector::execute(action, params, secret, &Authorization)`: the extra argument is a proof only the gateway can make, for the exact host, method and path the policy allowed, carrying the grant's response bound. A caller that skips the policy cannot run an action.

## Request building is separate from sending

```text
ActionSpec::plan(params)  -> RequestPlan      no secret, no network; host, method, canonical path, query, body
RequestPlan::bind(secret) -> PreparedRequest  final URL, redacted_headers(), http_request()
Transport::send(prepared) -> RawResponse      the only code that touches the network
RequestPlan::shape_response(secret, status, body) -> RedactedResult   offline shaping and redaction
```

## Guards

- **Parameters.** Every value has a kind with a closed charset (`Slug`, `Number`, `Token`, `Ref`, `Bool`, `Limit`, `Enum`, `Text`, `Multiline`). Unknown parameters, missing required ones and anything outside the kind are errors. Path values fill whole segments; `.` and `..` are never accepted; every value is percent-encoded again when written. No parameter can change the host, scheme or port. CR, LF and all control characters are refused (`Multiline` allows `\n` and `\t` in a JSON body only).
- **Definitions.** At load: lowercase DNS host of at least two labels, no wildcard, port, userinfo, IP literal or local name; a path template of whole-segment `{name}` placeholders and plain literals (no `%`, `?`, `#`, backslash, empty, `.` or `..` segment) whose placeholders match the declared path parameters exactly; header names and values in a closed charset, no `Host`, `Content-Length`, cookie or similar; a bounded timeout and response size; a non-empty response allow-list.
- **Writes.** `HttpMethod::is_write` marks POST, PUT, PATCH and DELETE as writes; GitHub's `pr.create` is a POST and asks the owner each time, since it publishes the agent's own text. The receipt carries the marker as `Receipt::write`, also for a refused call. `ActionSpec::plan` runs the load check again, so the write rule holds on any connector, not only one built by `SpecConnector::new`. A PUT, PATCH or DELETE action is refused at load unless it sets `owner_confirms_each_use: true`. Such an action makes the gateway hand the policy every matching grant as `FreshEveryUse`, so each call needs the owner's approval, whatever grant is cached.
- **Final check.** The assembled URL is re-checked against its own host and path and for forbidden bytes before it is bound.
- **Transport.** HTTPS only, certificate verification, first-party policy for the request's one host (loopback, private, link-local and metadata addresses refused on the resolved addresses), no proxy, no redirect (a 3xx is an error), no retry, timeouts and response size bounded, credential scope of that host.
- **Secret.** Goes only into the declared auth header. Refused when shorter than 8 bytes (it could not be redacted by value) or not printable ASCII without spaces. Registered with `rightkit-http` for redaction. Every result string is scrubbed of the secret in the forms a service could echo it in: raw, JSON-escaped, percent-encoded (per byte and fully escaped, any letter case), hex (any case), base64 and base64url, padded or not. A string that still carries the secret after that, because it is hidden in a larger base64 blob (at any alignment) or only partly percent-encoded, is replaced whole with `[redacted]`. A number or boolean is not scrubbed, so the serialised result is checked as a whole: any surviving form refuses the response. A secret shorter than 8 characters is scrubbed raw and percent-encoded only, as before. Errors are fixed text. `Debug` of a prepared request shows `[redacted]`.
- **Responses.** Only scalar values at allow-listed paths survive; objects, arrays, unknown and later-added fields are dropped. Allow-list entries whose name contains `token`, `secret`, `password`, `key`, `auth`, `cookie`, `credential`, `session`, `signature`, `bearer`, `cert` or `private` are refused at load. Non-JSON or a response of the wrong shape is refused without quoting it. Lists are cut at `max_items`; strings at 2048 characters. For arbitrary services no claim of guaranteed redaction is made: the allow-list is the control.
- **Receipt.** `request_id`, `task_id`, `principal_id`, `connector`, `action`, `target` (host), `method`, `path`, `decision`, `status`, `http_status`, `response_bytes`, `at`. No parameter value, header, body or secret.

## What it does not do

- It does not resolve a resource alias, hold grants, decrement `use_budget`, or read the vault. The broker does that; `Receipt::decision` carries the grant id to decrement.
- It does not provide MCP, a CLI or a daemon.
- It does not handle OAuth, token refresh, pagination beyond the typed `page` and `starting_after` parameters, or request bodies other than JSON.
- DNS rebinding between the address check and the connection is handled by `rightkit-http` (it connects only to the checked addresses); this crate adds nothing to it.

## Owner-defined actions

See `custom.rs` for the file shape. The agent never writes one; the owner defines it in a trusted UI and approves it separately.

State: no files, threads or timers. A call builds a request, sends it through one `rightkit-http` client created for that call, and drops it.
