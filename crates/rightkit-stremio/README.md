# rightkit-stremio

The neutral parts of a Stremio add-on client for desktop apps. The add-on protocol (transport, manifests, resources and the account API) is not here: the app brings the engine that speaks it and plugs it into these types.

Catalog capability: `stremio-addons`.

## What it owns

- `Web` and `Storage`: JSON requests over HTTPS to public addresses with bounded bodies, redirects and time; one owner-only JSON file per key.
- Add-on URL rules: https, `/manifest.json`, no user info (`parse_transport_url`). `adoptable` holds an account's collection to the same rule.
- Streams: `classify_stream` allows http(s) on the public web only and drops trackers that are not. `Candidates` lists them under opaque ids with a view that carries no URL; `resolve` checks the link's host again.
- `AccountKeeper`: the session key and its email are one item in the app's `rightkit-credentials` store; the record on disk keeps the email. When the store cannot keep the key nothing of it is written: the sign-in lasts this run, and `Account::session_only` says so for the app to show.
- `inspect_addon`: the one request that reads a manifest. It stores nothing and returns the name, id, version, host and the manifest itself; a redirect to another server is refused. The app's install takes that `AddonPreview`, so what the person confirmed is what is installed. `manifest()` holds the add-on's own texts: pass a name from it through `shown` wherever it is listed.
- `configure_page` and `take_offer`: an add-on's own settings page, and the one manifest on its host that the page's `stremio://` link may offer.
- `preview`, `meta`, `merge_by_id`, `merge_episodes`, `run_bounded`: protocol JSON to stable camelCase JSON, and bounded fan-out.

Failures are `StremioError` with a stable `code`; `Web` and `Storage` fail with `HostError`.

## What the app passes

User agent, storage directory and record key, the credential store and session key slot, and every bound (`WebLimits` and the counts).

## What the app's adapter keeps

De-duplication of torrent streams, and clearing its library cache on sign-out (`sign_out` does neither). Streams and trackers on this computer or the local network are refused.

A candidate that is not supported carries a reason code, and errors name hosts only; the wording is the app's.

## Not covered

`resolve` looks a direct or external link's host up and refuses a private address. It does not pin the address, and a redirect the player follows is not checked. Tracker host names are checked as written.
