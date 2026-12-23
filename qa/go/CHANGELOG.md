# Changelog

## Unreleased

- Add `agentkit` (agent lanes, spend ledger, resource sampler, write-roots check, merge receipts), `taskset`, `scoreboard` and the `measure` scripts; the consumer declares its names through `Configure` or a product JSON.
- Add `e2e` (sandbox, terminal driver, provider stubs, browser and SQLite helpers, configured by `e2e.Product`) and `webdriver` (XCUITest client).
- Add `fixture` (installed stand-in programs, line and frame JSON-RPC).
- Add to `e2e`: cell width, process signals, PTY resize, account-owned file writes and restore, Python-style JSON, and mock-server helpers (SSE, chat chunks, session event stream).
- Add `dogfood` (mutation journal, redacted case receipts and run record, provider tool witness).
- Add to `dogfood`: installed-artifact resolution, isolated daemon rig, journey history, surface inventory and case registry, macOS run record, provider receipts and recording proxy, configured by `dogfood.Product` (`dogfood.Configure`).
- Add to `owner`: `EnsurePass` (mints the Linux pass from a named key variable), `ErrNoPass` and the Linux virtual display session (`SharedXSession`).
