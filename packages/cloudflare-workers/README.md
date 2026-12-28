# @rightkit/cloudflare-workers

Prebuilt Cloudflare Worker bundles (`relay`, `signal`, and `vault-sync`) with a SHA-256 `dist/manifest.json`, built by RightKit Gate and packaged for apps that embed and deploy them through `rightkit-cloudflare-setup`.

## Contents

- `dist/relay/` — `rightkit-relay-worker` (`index.js`, `index_bg.js`, `index_bg.wasm`, `worker/shim.mjs`, `snippets/...`)
- `dist/signal/` — `rightkit-signal-worker` (`index.js`, `index_bg.js`, `index_bg.wasm`, `worker/shim.mjs`, `snippets/...`)
- `dist/vault-sync/` — `rightkit-vault-sync-worker` (`index.js`, `index_bg.js`, `index_bg.wasm`, `worker/shim.mjs`, `snippets/...`)
- `dist/manifest.json` — package version, compatibility date, bindings, Durable Object classes and migrations, cron schedules, and per-file SHA-256 digests verified by `rightkit-cloudflare-setup` before upload.

`dist/` is built by Gate and never committed to git. Consuming apps pin an exact version of this package at build time, embed `dist/` into their app bundle, and pin the file SHA-256 digests in source so end users need neither `wrangler` nor Node.
