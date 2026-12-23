# Changelog

## 0.3.1

- A revoked or denied key that cannot be deleted from the cache is no longer trusted: it is overwritten with an entry that is never fresh. If the store refuses that too, the running vault ignores the cache, but a restarted app can still trust the key until the offline grace ends.
- A key the service sent before a revocation or a sign-out, and that arrives after it, is no longer cached.

## 0.3.0

- Requires `rightkit-http` 0.4.0 (a breaking release), so this release is breaking too.

## 0.2.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.2.0 — unpublished staging

- BREAKING (D23): public signatures take `rightkit-credentials` 0.4 types (`Secret` in `SecretMap`, `Store` in the credential-backed stores), which changes their type identity from 0.2. Requires rightkit-credentials 0.4.0 and rightkit-http 0.3.1 (unpublished staging).

## 0.1.0 (2026-10-17)

- Added (#163): split-key secret vault. Payload sealed under a random data key; the key wrapped under `HKDF-SHA256(server_key || client_secret)` with ChaCha20-Poly1305 (`ring`, same construction as `rightkit-sync`'s cipher). Server half from the entitlement service (`HttpServerKeySource`), client half in the OS credential store (`CredentialsClientSecret`), offline server-key cache in the OS credential store (`CredentialsKeyCache`, 7-day default grace). `load`, `save`, `rotate` (re-wrap), `reset` (after a 410 erase), `refresh`, `sign_out`. Storage is the `BlobStore` trait.
- Unverified at release: written without a build or test run (standing order); first CI run is the first compile. The service response shape is assumed pending rightsites#81. No rollback detection; concurrent saves are last-writer-wins.
