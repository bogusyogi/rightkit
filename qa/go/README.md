# QA clients & journey runner

Use `gate build . --workspace qa-owner-go` for the library & runner. A build alone never proves an app journey. Start a desktop journey from the app’s qualified private dev entry through `right-ctl qa`. Use disposable accounts & scratch data until qualification. Keep screenshots, expectations & verdicts with the tester. See [Suite QA architecture](../../docs/design/SUITE-QA-ARCHITECTURE.md).

Some consumers still use the installed owner client tracked in #2320. Keep those existing routes isolated until their replacements prove parity. Never mint a new owner pass or use an installed production binary as a substitute for a missing dev entry. Report an unavailable prerequisite as blocked.

On macOS the owner's private token file check reads the file's ACL with `fgetattrlist` through the Go standard library, so the module needs no cgo and builds under gate's `CGO_ENABLED=0`. The check refuses any ACL entry that is not a deny entry, an invalid reply and any unexpected error.

`ios` and the command `cmd/rightkit-qa-ios` hold the iOS device readiness and screenshot evidence checks, the trace summary, the real-Shortcut run and the Shortcut build; the app's values come from a JSON config, and only `shortcut-e2e --device` touches a device.

## Binary and browser journeys

`e2e` runs a command-line binary and its daemon inside a sandbox, drives its terminal interface, reads its SQLite database, serves model provider stubs and drives a Chromium page. A consumer calls `e2e.Configure` with one `e2e.Product` value before any journey runs: its names, environment variable names, route file, model ids and trust prompt text.

Its value helpers (Rust-style renderings, JSON comparison, file digests and needle search, buffered process output, path lists, an o200k_base token count) need no `Configure` call.

`webdriver` is a WebDriver client for XCUITest journeys. The consumer passes the name of its endpoint variable to `EndpointFromEnvironment`.

`fixture` installs the test program under another name and dispatches on that name (`fixture.Dispatch`), with line and frame JSON-RPC readers for stand-in servers. The consumer owns its stand-in programs.

`rightctl` opens an app's `<app>-dev` program on a copy of the owner's data through `right-ctl qa` and drives its window: wait, click, type, read texts, take screenshots, any other order of the dev entry (`Do`), restart, product commands (`Command`). The test's end closes the app and puts the data back. Build the named program through Gate. The runner selects exact test names from the manifest.

`clipboard` reads and writes the clipboard's text on macOS and Windows and restores it after a journey. A failed read is an error, not an empty text. It refuses to start (BLOCKED) when the clipboard holds a picture, a file or anything else that is not text; a text's formatting is not kept.

`stepplugin` is the plugin side of the step protocol that `rightkit-qa`'s runner drives over stdio: `Serve` answers the runner, a `Product` names the installed app, and a `Plugin` adds the app's own step kinds. It carries the shared steps `ClipboardText`, `MCP`, `OSRead`, `ObjectsStep` and `ScreenStep`. Nothing is removed on its own at the end: a scenario calls the `remove`, `restore` and `close` steps, and removals touch only what the test made. A journey that calls those steps without a runner uses `HostedLink`, which starts the programs itself.

`owner.UIDom` is the `ui_dom` step over an `*OwnerApp` or another `PageReader`; `Pick`, `NativeHits` and `NativeTarget` point other steps at the same elements.

`installed` checks an installed app's engine from outside: its signature and delivery receipt, a staged copy, the engine's requests over its pipes, and a stop that proves nothing is left running.

`programs` holds the tests of a crate's own built program, one folder a crate. The crate's gate workspace runs them after its build and names the folder of the built programs after `-args`; without it they are skipped.

`legalgate` passes an app's first-run agreement in a `rightctl` session: it checks the boxes the caller names, agrees, sees the gate close, and can go on to the main view.

`synthetic` makes the logins of import, speed and memory journeys at run time and writes them as a Chrome password export. Remove that file in a defer: it holds the made-up passwords in plain text.

`desktopinput` is real desktop input: `PressChord` and `HoldKey` send keys only while the test's own paste window has the focus (or through `ShowDesktop`, while the desktop has it), `PlayWAV` plays on the default speakers and restores their volume, and `RecordFrames` saves PNG pictures of one screen region. Call `desktopinput.Main()` first in `TestMain`: the paste window is a second process of the test binary (`cmd/paste-target` is the same program on its own). macOS needs Accessibility and Screen Recording permission for the test runner, and `ShowDesktop` needs Finder to show no window. It uses no cgo and no script host; other systems get a "not supported" error. It is for tests of packages. An app's journey runs through `<app>-dev` and `right-ctl` and adds no program of its own (`docs/design/SUITE-QA-ARCHITECTURE.md`, "Session & Safety Rules").

## Source checks of an interface

`uichecks` is the Go form of `@rightkit/qa/ui-checks`: `A11yContract`, `TargetSize`, `Motion`, `Contrast`, `OrphanModules` and `Markup` read an app's sources and return findings; `Report` renders them. They start no program: `OrphanModules` reads the tracked files from the git index. Fail the test on every finding and on every error: a source pattern that matches nothing, a missing entry or a check that could never fail is an error. `uichecks/agentui_test.go` runs them over the `agent-ui-*` packages of this repository. Those files are outside the Go module, so Go's test cache does not see them change: the `qa-owner-go` workspace runs that test uncached.

## Running journeys

The procedure for a run, with its environment and its refusals, is [docs/RUNNING-JOURNEYS.md](../../docs/RUNNING-JOURNEYS.md).

`journeys` (command `cmd/qa-journeys`) runs the Go journeys that an app lists in `journeys.toml`. It compiles nothing. An entry names its test next to its other keys:

```toml
[[journey]]
id = "J-001"
title = "..."
platforms = ["macos", "windows"]
go = { output = "qa-go/journeys-go", dir = "qa-e2e/go", test = "TestJ001" }
```

Use the Gate workspace & stored program name without an executable suffix in `output`. Use the Go package folder in `dir`. Give one exact name or a list in `test`. A group names `members` instead of its own test. Each member must be a runnable leaf on every platform of the group.

1. Run the stored `qa-journeys check --root DIR` before launch. It validates the manifest, test functions, folders, platform bindings & unique mappings. A declared journey is coverage still owed.
2. Save `gate stored . --workspace ID --commit SHA --to build` output outside the app. Use the complete revision & keep the source checkout clean. Run `qa-journeys run --root DIR --commit SHA --stored FILE --out NEWDIR`. Keep that new directory outside the app. Provide any required app opt-in separately. Only request an external, physical, manual or foreground case by exact `--id` with separate authorization.
3. Review `result.json` & the per-program redacted summaries. Only a completed `rightkit.journeys.go/2` result with all selected tests passing counts. A missing, skipped, blocked or interrupted test cannot qualify. The receipt identifies the checkout, manifest, Gate records, programs, runner, host, selected leaves & exclusions. Never turn an earlier receipt into new proof. QA results & `release_critical` are informational.

By default each test has its own process. Reuse requires a matching program, directory, `surface`, `batch`, `reset`, `class`, `tier` & sorted `tokens`. Engine, package & SDK read-only probes may use `reset = "read-only"`. For dev sessions, use `reset = "verified"` or `"restart"` & call `Session.BaselineVerified()` only after observing the app’s baseline for each test. Report isolated data roots independently with `Config.Isolation`. A close must account for every helper & confirm restoration or prove isolation. The runner limits startup, idle time, each case, each worker & total run time. Controller loss requests cleanup through the worker’s private pipe.

## Journeys that write

An app's own journeys build on the session with `appdriver` (attributes, windows, waits), `liveapp`, `eventlog` (reads only what this run appended to the app's log), `capturejourney`, `desktopcapture`, `pageaudit`, `overlayqa`, `proof` and `signing`. None of them records, types into another app or writes the clipboard; `desktopinput` is the package that presses keys and takes screen pictures.

A vault app's journeys that write run in a `rightctl` session; `vaultscreen` adds the steps of a vault window. Before the session opens, `disposable.ProveTester` runs the tester engine's `doctor` and refuses every answer but the tester identity with a data folder of its own, apart from the owner's; `owner.TesterBinary` refuses the installed app. `synthetic` makes the logins it imports and `canary` searches the window and the files for the secrets it typed. Type a secret with `vaultscreen.TypeSecret`, never `Session.TypeInto`: a password field reports no value, so that wait can only time out. A written secrets file and the clipboard are cleaned up in a `defer` or `t.Cleanup` that reports its own failure on the test.
