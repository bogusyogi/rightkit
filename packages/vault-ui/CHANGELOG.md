# Changelog

## 0.2.0

- New `createSecretField` / `useSecretField`, `createTotpReveal` / `useTotpReveal` (a code read on request and dropped after 30 seconds) and `useLatestValue`.
- `createUnlock` takes `needKey`, accepts any host's three vault calls and reads a refusal's `code`.
- `createGenerator` works without `generators`, `kept` and `copyText`, and keeps the guard's words in `errorDetail`.
- `useVaultSearch` takes another host's search and hit shape and reports `error`.
- New headless controllers with their hooks: the vault session, the guard, unlock and create, one-time codes, the generator, search, pairing, join, workload enrollment, the item form, import and the request queues. The app supplies every word and draws every screen.
- `reset` does nothing while `issue` or `pairFinish` is running, so a package or bundle is never lost. Disable Cancel meanwhile.
- A reply that arrives after a lock is dropped, and a poll that changes nothing notifies nobody.

## 0.1.1

- `createSecretClipboard`: a copy still under way when `clearIfOurs` runs (a lock) no longer leaves its secret on the clipboard until the timer. `copySecret` also takes the function that reads the secret, so a lock during the read stops the copy.

## 0.1.0

- First release. Engine clients and view rules for a password vault window, with no copy, theme or components.
