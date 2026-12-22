# Changelog

## 0.1.2

- Requires `rightkit-password-vault` 0.3.0.

## 0.1.1

* `lockdown` method (RightPass W4-07): asks the engine whether an agent session is active, on a service, app label and method named by the host manifests (`rightkit_lockdown`; no built-in default), and returns exactly `{locked, agent_sessions, epoch}`. Fails closed: no target, an unreachable or unverified engine, an error or a malformed or inconsistent answer all give `{locked: true, agent_sessions: 0, epoch: 0}`.
* New API: `upstream::{LockdownTarget, LockdownProbe, BrokerLockdown}`, `identity::{lockdown_from_manifests, load_lockdown}`, `protocol::Host::with_lockdown`. `Host::new` is unchanged.
* `fill` sends `url` (the page origin) with `vault.reveal`, so the engine can limit the extension's reveal to a login the page matches.
* Still frame 0 only: a same-origin subframe is not served.

## 0.1.0

* Initial: frame codec, caller allowlist from host manifests, matcher-decided `matches`/`fill`, pending `capture`, broker upstream as `rp-extension`.
