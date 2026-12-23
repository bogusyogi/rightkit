# Changelog

## 0.2.0

- Controllers and hooks for the sync status, settings, conflicts and devices; the health report and developer scan (`addDevFolder`, `healthRows`); the recovery code, Emergency Kit, backup export, restore and automatic backups (`classifyRecoveryRefusal`); travel mode; device unlock (`deviceUnlockAction`), password change and account defaults; the agent stop, agents, activity, agent pairing and approval card; the workload list; an item's recovery codes; and the sealed and plain exports.
- The join and pairing controllers have `ready()`: whether the current step's required fields are filled.
- New headless controllers with their hooks: the vault session, the guard, unlock and create, one-time codes, the generator, search, pairing, join, workload enrollment, the item form, import and the request queues. The app supplies every word and draws every screen.
- `reset` does nothing while `issue` or `pairFinish` is running, so a package or bundle is never lost. Disable Cancel meanwhile.
- A reply that arrives after a lock is dropped, and a poll that changes nothing notifies nobody.
- Tests: the save round trip through `createEngineCall`, a refused save's code, and the 30-second default clear time.

## 0.1.1

- `createSecretClipboard`: a copy still under way when `clearIfOurs` runs (a lock) no longer leaves its secret on the clipboard until the timer. `copySecret` also takes the function that reads the secret, so a lock during the read stops the copy.

## 0.1.0

- First release. Engine clients and view rules for a password vault window, with no copy, theme or components.
