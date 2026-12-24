# rightkit-reddit-reader

The Reddit thread reader's rules: one anonymous GET of a subreddit's public listing, every thread checked, the new threads stored once per channel scope, and a newest-first list. The host app supplies the on/off gate, the role gate, the store (schema and migration), the endpoint settings and the product's user agent and platform key.

- `Reader::fetch` and `Reader::list` over a host-implemented `ReaderPort` (channel lookup, base URL, thread store and read).
- `protocol`: the input, thread and output shapes.
- Depends on `rightkit-social-publish` (channel `Scope`, instants, the request-scope check, the HTTP client) and `rightkit-http`.
- Never logs in, posts, votes or sends a credential.
