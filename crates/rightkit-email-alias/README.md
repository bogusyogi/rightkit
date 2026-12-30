# rightkit-email-alias

Create and remove email aliases at three providers (SimpleLogin, Addy.io and Fastmail masked email) through typed calls. Each provider has one fixed host and fixed paths. A caller names a provider, a site domain or an alias id, and a note. The crate never composes a URL from input, never follows a URL from a reply, and has no generic HTTP tool.

**Status: unreviewed, and not yet exercised against a live account.** No call has been made against a live SimpleLogin, Addy.io or Fastmail account. Every test uses a transport double and synthetic data. No independent security review has been done.

## What it does

- `create(transport, provider, &token, &CreateRequest { for_domain, note }, approval)` returns an `Alias` (`provider`, `id`, `address`, `enabled`).
- `create_for_login(transport, provider, &token, origin, approval)` makes an alias for a login's site and returns it with the two plain fields to store on the login; the address is its username. `alias_id(provider_field, id_field)` reads them back for a removal.
- `remove(transport, provider, &token, &alias_id, approval)` deletes the alias.
- `OwnerApproval` is taken by value. It is a type only the host's owner path constructs, through `OwnerApproval::granted_by_owner()`. It has no serde, `Clone` or `Default`, and an agent has no route to it. This is enforced by the host's call sites, not by the type system alone: the agent-facing code must never call the constructor.

## The calls

| Provider | Host | Create | Remove |
| --- | --- | --- | --- |
| SimpleLogin | `app.simplelogin.io` | `POST /api/alias/random/new?hostname={domain}`, header `Authentication: {token}`, body `{"note": ...}`; expects 201 with `id` (integer), `email`, `enabled` | `DELETE /api/aliases/{id}`; expects 200 |
| Addy.io | `app.addy.io` | `POST /api/v1/aliases`, `Authorization: Bearer {token}`, `X-Requested-With: XMLHttpRequest`, body `{"domain":"anonaddy.me","description":...,"format":"random_characters"}`; expects 201 with `data.id` (UUID), `data.email`, `data.active` | `DELETE /api/v1/aliases/{id}`; expects 204 |
| Fastmail | `api.fastmail.com` | `GET /jmap/session` for the account id under `primaryAccounts["https://www.fastmail.com/dev/maskedemail"]`, then `POST /jmap/api/` with `MaskedEmail/set` `create` (`state` enabled, `forDomain`, `description`); the created entry gives `id` and `email` | the same session, then `MaskedEmail/set` `update` `{id: {"state": "deleted"}}` |

Addy.io has no per-site field, so `for_domain` is checked but not sent to Addy.io; the description carries the note only.

## Guards

- **Token.** 8 to 4096 bytes of printable ASCII with no space, so it can travel in a header and be redacted by value. `Debug` prints `Token([redacted])`. There is no `Display`, `Clone`, serialisation or `Default`.
- **Domain.** Lowercased, then 4 to 253 bytes; two or more labels of 1 to 63 letters, digits and inner hyphens; the last label holds a letter, so a dotted IP address is refused.
- **Note.** At most 200 bytes, each printable ASCII or a space. Newlines, tabs and non-ASCII are refused.
- **Alias id.** SimpleLogin: decimal digits, no leading zero, at most 18. Addy.io: a UUID in 8-4-4-4-12 hexadecimal. Fastmail: 1 to 255 letters, digits, `-` or `_`. An id of one provider is refused for another.
- **Before any call.** Inputs are checked first. A refused input sends nothing.
- **Replies.** The status must be the one the operation expects. A 401 or 403 is `TokenRejected`, a 429 is `RateLimited`, a 3xx is `RedirectRefused`, any other status is `Upstream { status }`. The JSON shape is checked; a reply address must be a plain `local@domain` with a valid domain; a reply id must match its provider's shape. Fastmail's method name and call id are checked. Nothing from a reply is copied into an error.
- **Target.** Each request's path and query are checked against a fixed character set and carry no `..`. The query holds only the percent-encoded domain.
- **Errors.** Fixed text only. No token, address, id or reply content is ever in an error or a `Debug` output.
- **Unconfirmed create.** Once a create is answered as accepted (201 at SimpleLogin and Addy.io, a created entry at Fastmail), a reply that cannot be read into an alias gives `CreatedUnconfirmed`. The alias may exist at the provider, and this crate holds no id to remove it with, so the owner must check that account. A Fastmail reply whose envelope is malformed (wrong method name, call id or response count) is a plain `ResponseRejected`, and it too may hide a created alias.

## Transport

`HttpTransport` is the only code that sends. It uses `rightkit-http`: HTTPS only, certificate verification on, a first-party policy for the request's one host (public addresses only), no proxy, no redirect (a 3xx is an error), no retry, a 20 second bound on the whole call and on each phase, a 64 KiB reply bound, the credential sent only in the provider's header, and the bare token registered for redaction. Replies are returned as bodies only for a 2xx status.

`HttpTransport` needs the network, so the offline tests do not exercise it. Its behaviour is the behaviour of `rightkit-http` under the configuration above.

## What it does not do

- It does not store tokens, read a keychain or hold grants. The host supplies a `Token` and an `OwnerApproval`.
- It does not list aliases, change an alias, follow a URL from a reply, or paginate.
- It does not provide MCP, a CLI or a daemon.
- It does not support custom domains at Addy.io or any Fastmail account other than the one the session names.
- It has no live-account test. Any such test needs a disposable credential and the owner's approval.

## State

No threads, timers, files or resident state. A call builds its requests, sends them through one `rightkit-http` client created for that call, and drops everything when the call returns.
