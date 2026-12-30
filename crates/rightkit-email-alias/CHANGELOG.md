# Changelog

## 0.1.1

- `create_for_login` makes an alias for a login's origin and gives the fields to store with it (`alias_provider`, `alias_id`); `alias_id` reads them back. `Provider::ALL`, `Provider::id` and `Provider::from_id` list and name the providers for a host.

## 0.1.0

- First release (RightPass RP-C54). `create` and `remove` for three providers, each with one fixed host: SimpleLogin (`app.simplelogin.io`), Addy.io (`app.addy.io`) and Fastmail masked email (`api.fastmail.com`). Provider set per RP-D08.
- `OwnerApproval` is taken by value by both operations. Its constructor, `granted_by_owner`, is documented for the host's owner path only; the type has no `Clone`, `Default`, or serde derives.
- `Token` is checked on entry (8 to 4096 bytes of printable ASCII, no space), held in zeroing memory and prints as `[redacted]`. `Token::new` takes a `Zeroizing<String>`, so no unzeroed copy is made by the crate; it does not read any store.
- A create that the provider accepted but whose reply cannot be read into an alias returns `AliasError::CreatedUnconfirmed`, so the owner knows to check the account.
- `rightkit-http` is pinned at `0.4.2`, the version of the path crate.
- `CreateRequest` is checked before any call: the domain is a plain lowercase DNS name of two or more labels (normalised to lowercase), the note is at most 200 printable ASCII bytes or spaces. Alias ids are checked per provider (`AliasId::parse`), and an id of one provider is refused for another.
- Replies are read strictly: the expected status, the expected JSON shape, a plain address (`check_address`), an id in its provider's shape. Fastmail's session account id is checked, and the session's `apiUrl` is never followed. Non-JSON, wrong shapes and unexpected statuses are refused with fixed text.
- Status mapping: 401 and 403 give `TokenRejected`, 429 gives `RateLimited`, a 3xx gives `RedirectRefused`, any other unexpected status gives `Upstream { status }`.
- `Transport` is the only code that sends. `HttpTransport` sends through `rightkit-http`: HTTPS only, first-party policy for the one host, no redirect, no retry, a 20 second bound, a 64 KiB reply bound, and the token registered for redaction. The token goes only into the provider's credential header.
- Tests are offline, through a transport double: the exact request for each provider, each refusal (inputs, ids, tokens, statuses), hostile replies, and a check that the token never appears in an error or a `Debug` output.
