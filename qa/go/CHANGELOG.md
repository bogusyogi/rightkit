# Changelog

## Unreleased

- Add to `stepplugin`: `HostedLink`, a `Link` whose other end is the test itself, for a journey that calls the shared steps without a runner.
- Add to `owner`: `UIDom` (the `ui_dom` step, in the webview or a native window), `Pick` and `PickOf`, `CSSOf`, `NativeHits` and `NativeTarget`, over a `PageReader` such as `*OwnerApp`.
- Add to `rightctl`: `Session.Log`, what the app wrote to its output and error output since the session opened.
- Add `ios` and the command `cmd/rightkit-qa-ios` (`shortcut-e2e`, `trace-summary`, `shortcut-build`; device readiness and screenshot evidence), ported from the TypeScript package (#2320).
- Add the helpers of an app's in-app journeys on a `rightctl` session: `appdriver` (attributes, windows, waits), `liveapp` (recordings, texts, waits), `capturejourney` and `desktopcapture` (settled stills and frame geometry), `eventlog` (what one run appended to an app's log), `pageaudit`, `overlayqa`, `proof` (assertion log) and `signing` (who signed the program under test). Moved from Rust (#2320).
- Add to `owner`: `LiveAppConfig.LiveDataRoot`, the app's local data folder.
- Fix `gateoutput`: `ParseRecord` reads the reply of the current gate, which has fields it refused before; a workspace whose build did not pass is refused.
- Add `journeys` and the command `qa-journeys`: runs the Go journeys that an app lists in `journeys.toml` from the test programs the gate stored, one log per test and one `result.json`. Only a test that passed, with no part skipped, is a pass; blocked, skipped and missing are states of their own.
- Fix `owner`: a control token file that cannot be removed is an error of `Quit` and of a failed launch, with its path; a scratch folder that stays fails the test (`TestHarness`).
- Add to `owner`: `App.QuitAtEnd`, which quits at the end of a journey and fails it when that did not go clean.
- Add `vaultscreen`: create, save, lock and import in a vault app's window in a `rightctl` session, type a secret without waiting on its value, reach controls by Tab and check that they are named.
- Add to `owner`: `QaConfig.RealDataDir` and `ReadRealDataFile` (the app's data folder as `[snapshot]` names it).
- Add to `owner`: `QaConfig.ReadDataState` and `DataState.Changed`, which show that the folders `[snapshot]` covers did not change.
- Add to `owner`: `InstalledBinary` and `TesterBinary` (refuses the installed app as a tester build; Windows and macOS).
- Add `disposable`: proves from the engine's own `doctor` that a tester serves its own identity and a data folder apart from the owner's (`ProveTester`), or from inside a folder the test made (`Prove`).
- Add `canary`: run-time secrets that never format, and fail-closed searches of files and of a `rightctl` session's window; fields the window read masks are counted, not searched.
- `rightctl`: a close whose restore is verified while helpers of the app still run says "restored, but still running: <names>", not "NOT RESTORED". Both fail the test.
- Fix `rightctl`: an error about an order or a wait shows its name, its selector and a few harmless values, never typed or compared text, right-ctl's message or the page's answer. Add `Session.PictureOnTimeout` to leave out the picture of a timed-out wait while the page shows secrets.
- Add `synthetic`: made-up logins for import, speed and memory journeys (`FreshSeed`, `Logins`, `WriteChromeCSV`, `RemoveIfPresent`), all on the reserved `.invalid` domain. Printing a login never shows its password.
- Add `stepplugin`: the Go form of `rightkit-qa`'s `step_plugin` (serve loop, spawn requests, `clipboard_text`, `mcp`, `os_read`, objects and screen steps). Text put into a PowerShell script cannot end its string, also not with curly quotes; the clipboard step uses `clipboard`, on macOS and Windows.
- Add `legalgate`: passes an app's first-run agreement in a `rightctl` session (`Accept`, `AcceptIfShown`, `EnterMainView`); the caller names the screen, the boxes and the button.
- Add `clipboard` (macOS and Windows; BLOCKED elsewhere): `Read`, `Write`, `RoundTrip`, `Save`, which refuses a clipboard that holds a picture, a file or anything else that is not text, and `Preserving`, which puts the earlier text back even when the journey panics or fails at once.
- Add `rightctl`: a tester's session on an app through `right-ctl qa` (open, wait, click, type, texts, screenshot, any other order, restart, product commands, close). It never closes a session that someone else has open.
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
