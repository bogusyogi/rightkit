# rightkit-stremio

A Stremio add-on engine for desktop apps. stremio-core is the engine; this crate runs it on `rightkit-http` and adds the installed add-on collection, catalogue rows, meta, stream lists as opaque candidates, the Stremio account and the memory of the stream last played.

Catalog capability: `stremio-addons`. Not published (`publish = false`): stremio-core is a git dependency.

## What it owns

- `Stremio::open(StremioConfig)` and its blocking calls, each returning stable camelCase JSON. Failures are `StremioError` with a stable `code`.
- Add-on rules: https, `/manifest.json`, no user info (`parse_transport_url`). The account's collection is held to the same rule.
- Streams: `classify_stream` allows http(s) on the public web only and drops trackers that are not. The app's view carries no URL.
- The session key and its email are one item in the app's `rightkit-credentials` store; the account record on disk keeps the email.

## What the app passes

Data directory, user agent, app version, `StorageKeys`, the credential store and session key slot, and every bound (`Limits`).

## Not covered

`resolve` looks a direct or external link's host up and refuses a private address. It does not pin the address, and a redirect the player follows is not checked. Tracker host names are checked as written.
