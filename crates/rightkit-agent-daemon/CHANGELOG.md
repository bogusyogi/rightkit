# Changelog

## 0.3.1

- Fixed: `daemon schedule` with nothing after it panicked. It lists the schedules, as intended.

## 0.3.0

- Requires `rightkit-agent-engine-protocol` 0.5.0.

## 0.2.0

- Depends on `rightkit-agent-engine-protocol` 0.4.0 (additive events and fields, see its changelog). Breaking for dependents: the crate exposes protocol types in its public API, so those types are now the 0.4 ones.

## 0.1.2

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.1.1

- Host naming options, defaults unchanged: `http_client::set_user_agent` / `user_agent()` (default `RightKit/0.1`, `DEFAULT_USER_AGENT`) and `set_source_trust_header` / `source_trust_header()` (default `x-rightkit-agent-source-trust`, `DEFAULT_SOURCE_TRUST_HEADER`). Call once at start-up; a host passes its own literal.

## 0.1.0 (unpublished)

- New module `http_client` (`daemon_client`, `endpoint_client`, `public_client`, `pinned_client`, `send_any`, `daemon_call`, ...), moved from `rightkit-http`'s `agent_host` feature. New dependencies: `rightkit-http` (`async`, `gzip`), `url`, `serde_json` (#1572).

- New crate. The agent host's daemon primitives moved here from `rightkit-daemon` 0.5.4, where they were two modules behind two features (moved from CodeRight `coderight-daemon-core` and `coderight-daemon-runtime`): `agent_daemon_core` (the `x-rightkit-agent-source-trust` authority gate, `DaemonSettingsStore`, `EngineConfig`, `LiveTurnHandle` and `LiveTurnGuard`) and `agent_daemon_runtime` (the `lifecycle` module: `LifecycleCommand` parsing, `LifecycleAuthority` and the `LifecycleBackend` trait). The 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/reports/family-foundation-runtime.md) found it is CodeRight's daemon code and pulled `axum`, `tokio`, `async-trait` and `rightkit-agent-engine-protocol` into a crate every desktop app adopts.
- Paths: `rightkit_daemon::agent_daemon_core::X` and `rightkit_daemon::agent_daemon_runtime::X` are now `rightkit_agent_daemon::X`; the lifecycle items are also under `rightkit_agent_daemon::lifecycle::X` (for example `rightkit_agent_daemon::lifecycle::LifecycleAuthority`).
- Features: there are no `agent_daemon_core` or `agent_daemon_runtime` features. The only consumer, `rightkit-agent-server`, enabled both, so the whole crate is always compiled.
- No behaviour change.
- Requires `rightkit-agent-engine-protocol` 0.2.0, whose approval records carry the approvals core's `Binding` (mandatory digest) instead of an optional `payload_digest`. Decision 4 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.
