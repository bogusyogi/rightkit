# Changelog

## Unreleased

- Add `rightctl`: a tester's session on an app through `right-ctl qa` (open, wait, click, type, texts, screenshot, any other order, restart, product commands, close), the Go form of `rightkit-qa`'s `right_ctl_session`. It never closes a session that someone else has open.
- Add to `e2e`: Rust `{:?}` renderings of JSON values, options, sets and maps (`RustValueDebug`, `RustOptDebug`, `RustSetDebug`, `RustMapDebug`), `JSONEqual`, `FirstJSONLine`, `CollectJSONFields`, `SHA256Hex`, `FileDigests`, `FilesHolding`, `BufferedOutput`, `JoinPathList`, `TailRunes`, `AssertJSONStr` and `CountO200k` (the caller names the tiktoken-rs version that ships the vocabulary).
- Add `proc`: child processes for journeys (plain and contained commands, process-tree kill, kill on parent exit, capped output capture, bounded `Run`, process table and memory use) on Linux, macOS and Windows. A test binary that imports it serves the macOS process-group guard from its own executable.
- Add `xctest`: run XCUITest journeys through `xcodebuild` and print one verdict from the result bundle; the caller passes its test names and environment.
- Add to `owner`: `LoadSettings` (the settings file search of the Rust harness), `TestHarness` and `Guards.Missing`.
- Add to `e2e`: `PollUntil`, `PollUntilTrue`, decoded JSON readers, Rust-style assertions, checked tree copy, remove, publish and digest helpers, `IsolatedHomeEnv`, `TempDir` and `OpenSQLite` (the caller registers the driver).
- Add `agentkit` (agent lanes, spend ledger, resource sampler, write-roots check, merge receipts), `taskset`, `scoreboard` and the `measure` scripts; the consumer declares its names through `Configure` or a product JSON.
- Add to `owner`: `SetPosition`, `DropFile`, `App.KillChild`, `DomMatch.Rect` and `AttrOr`, `PNGSize`, `Tail`, `ProcessAlive`, and `OwnerLaunch` options for a directly started Linux app (home, working directory, removed variables, private session, die with the runner) and a macOS quit grace.
- Add `e2e` (sandbox, terminal driver, provider stubs, browser and SQLite helpers, configured by `e2e.Product`) and `webdriver` (XCUITest client).
- Add `fixture` (installed stand-in programs, line and frame JSON-RPC).
- Add to `e2e`: cell width, process signals, PTY resize, account-owned file writes and restore, Python-style JSON, and mock-server helpers (SSE, chat chunks, session event stream).
- Add `dogfood` (mutation journal, redacted case receipts and run record, provider tool witness).
- Add to `dogfood`: installed-artifact resolution, isolated daemon rig, journey history, surface inventory and case registry, macOS run record, provider receipts and recording proxy, configured by `dogfood.Product` (`dogfood.Configure`).
- Add to `owner`: `EnsurePass` (mints the Linux pass from a named key variable), `ErrNoPass` and the Linux virtual display session (`SharedXSession`).
- Add to `owner`: `QaConfig.RealDataDir` and `ReadRealDataFile` (the app's data folder as `[snapshot]` names it).
- Add to `owner`: `QaConfig.ReadDataState` and `DataState.Changed`, which show that the folders `[snapshot]` covers did not change.
- Add to `owner`: `InstalledBinary` and `TesterBinary` (refuses the installed app as a tester build; Windows and macOS).
- Add `disposable`: proves from the engine's own `doctor` that a tester serves its own identity and a data folder apart from the owner's (`ProveTester`), or from inside a folder the test made (`Prove`).
- Add `canary`: run-time secrets that never format, and fail-closed searches of files and of a `rightctl` session's window; fields the window read masks are counted, not searched.
- Add `synthetic`: seeded logins on `.invalid` addresses and a Chrome password export.
- Add `vaultscreen`: create, save, lock and import in a vault app's window in a `rightctl` session, type a secret without waiting on its value, reach controls by Tab and check that they are named.
