# Changelog

## Unreleased

- Add to `owner`: `SetPosition`, `DropFile`, `App.KillChild`, `DomMatch.Rect` and `AttrOr`, `PNGSize`, `Tail`, `ProcessAlive`, and `OwnerLaunch` options for a directly started Linux app (home, working directory, removed variables, private session, die with the runner) and a macOS quit grace.
- Add `e2e` (sandbox, terminal driver, provider stubs, browser and SQLite helpers, configured by `e2e.Product`) and `webdriver` (XCUITest client).
- Add `fixture` (installed stand-in programs, line and frame JSON-RPC).
- Add to `e2e`: cell width, process signals, PTY resize, account-owned file writes and restore, Python-style JSON, and mock-server helpers (SSE, chat chunks, session event stream).
- Add `dogfood` (mutation journal, redacted case receipts and run record, provider tool witness).
- Add to `owner`: `EnsurePass` (mints the Linux pass from a named key variable), `ErrNoPass` and the Linux virtual display session (`SharedXSession`).
