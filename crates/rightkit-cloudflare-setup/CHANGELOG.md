# Changelog

## 0.1.2

- `RECOVERY_SCOPES` and `ConsentRequest::recovery_url`: recovery asks for read access only, and may return to an app's own scheme.
- `connect`: the same-tab consent request (PKCE S256, contract scopes, no `offline_access`); builds for wasm32.
- `apply_over`: the same set-up for a host that can only call out asynchronously (a Cloudflare Worker). The
  orchestrator, spec and errors now build for wasm32; the blocking constructors, sign-in and token storage stay native.
  `SetupError` gains `Transport`. Features are unchanged.

## 0.1.1

- Accept Cloudflare Realtime's live `POST /realtime/turn_keys` HTTP 201 `"secret"` field (retaining `"apiToken"` as an alias).
- Distinguish Cloudflare API JSON envelope result schema mismatches from non-JSON responses in `parse_cf_envelope_with_info`.

## 0.1.0

- Initial release of `rightkit-cloudflare-setup`: shared direct Cloudflare multi-Worker setup crate over `rightkit-oauth` and `rightkit-http` (OAuth PKCE loopback + refresh, SHA-256 verified prebuilt bundles, D1/R2/Durable Objects migrations, in-place var updates, ownership tags, TURN key lifecycle, and free-plan guard).
- Supersedes `crates/rightkit-vault-sync-worker/scripts/cf-deploy.mjs`.
