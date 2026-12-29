# Go owner client for installed QA

This module lets Go journeys use the same background owner service as RightKit's Rust journeys. It contains the daemon client, the owner launch and observation APIs, and the reader for stored gate outputs. It uses the Go standard library.

Use the pinned `qa-owner-go` gate workspace for compilation and vetting. Gate does not launch an installed app. Run a consuming journey on its native host with the signed test program, snapshot configuration and installed binary, or drive the app through its `<app>-dev` entry. A successful library build provides no evidence that a journey passed.

Use `owner.DefaultGuards()` with hidden launches. A failed snapshot, location or pass check stops the launch. On macOS, supply the executable path inside the bundle to the owner API. The owner launcher resolves its containing app and uses Launch Services. On Windows, supply the installed executable. Keep the foreground watch active through teardown and review the quit report before recording a pass.

On macOS the owner's private token file check reads the file's ACL with `fgetattrlist` through the Go standard library, so the module needs no cgo and builds under gate's `CGO_ENABLED=0`. The check refuses any ACL entry that is not a deny entry, an invalid reply and any unexpected error.

Track shared QA migration in #2320. Existing journeys remain until the Go programs match their observed results on the same signed releases.

`ios` and the command `cmd/rightkit-qa-ios` hold the iOS device readiness and screenshot evidence checks, the trace summary, the real-Shortcut run and the Shortcut build; the app's values come from a JSON config, and only `shortcut-e2e --device` touches a device.

## Binary and browser journeys

`e2e` runs a command-line binary and its daemon inside a sandbox, drives its terminal interface, reads its SQLite database, serves model provider stubs and drives a Chromium page. A consumer calls `e2e.Configure` with one `e2e.Product` value before any journey runs: its names, environment variable names, route file, model ids and trust prompt text.

Its value helpers (Rust-style renderings, JSON comparison, file digests and needle search, buffered process output, path lists, an o200k_base token count) need no `Configure` call.

`webdriver` is a WebDriver client for XCUITest journeys. The consumer passes the name of its endpoint variable to `EndpointFromEnvironment`.

`fixture` installs the test program under another name and dispatches on that name (`fixture.Dispatch`), with line and frame JSON-RPC readers for stand-in servers. The consumer owns its stand-in programs.

`rightctl` opens an app's `<app>-dev` program on a copy of the owner's data through `right-ctl qa` and drives its window: wait, click, type, read texts, take screenshots, any other order of the dev entry (`Do`), restart, product commands (`Command`). The test's end closes the app and puts the data back. Build the journeys with `go test -c` and run the binary itself, one test at a time.

`clipboard` reads and writes the clipboard's text on macOS and Windows and restores it after a journey. A failed read is an error, not an empty text. It refuses to start (BLOCKED) when the clipboard holds a picture, a file or anything else that is not text; a text's formatting is not kept.

`stepplugin` is the plugin side of the step protocol that `rightkit-qa`'s runner drives over stdio: `Serve` answers the runner, a `Product` names the installed app, and a `Plugin` adds the app's own step kinds. It carries the shared steps `ClipboardText`, `MCP`, `OSRead`, `ObjectsStep` and `ScreenStep`. Nothing is removed on its own at the end: a scenario calls the `remove`, `restore` and `close` steps, and removals touch only what the test made. A journey that calls those steps without a runner uses `HostedLink`, which starts the programs itself.

`owner.UIDom` is the `ui_dom` step over an `*OwnerApp` or another `PageReader`; `Pick`, `NativeHits` and `NativeTarget` point other steps at the same elements.

`installed` checks an installed app's engine from outside: its signature and delivery receipt, a staged copy, the engine's requests over its pipes, and a stop that proves nothing is left running.

`programs` holds the tests of a crate's own built program, one folder a crate. The crate's gate workspace runs them after its build and names the folder of the built programs after `-args`; without it they are skipped.

`legalgate` passes an app's first-run agreement in a `rightctl` session: it checks the boxes the caller names, agrees, sees the gate close, and can go on to the main view.

`synthetic` makes the logins of import, speed and memory journeys at run time and writes them as a Chrome password export. Remove that file in a defer: it holds the made-up passwords in plain text.

`desktopinput` is real desktop input: `PressChord` and `HoldKey` send keys only while the test's own paste window has the focus (or through `ShowDesktop`, while the desktop has it), `PlayWAV` plays on the default speakers and restores their volume, and `RecordFrames` saves PNG pictures of one screen region. Call `desktopinput.Main()` first in `TestMain`: the paste window is a second process of the test binary (`cmd/paste-target` is the same program on its own). macOS needs Accessibility and Screen Recording permission for the test runner, and `ShowDesktop` needs Finder to show no window. It uses no cgo and no script host; other systems get a "not supported" error. It is for tests of packages. An app's journey runs through `<app>-dev` and `right-ctl` and adds no program of its own (`docs/design/SUITE-QA-ARCHITECTURE.md`, "Session & Safety Rules").

## Source checks of an interface

`uichecks` is the Go form of `@rightkit/qa/ui-checks`: `A11yContract`, `TargetSize`, `Motion`, `Contrast`, `OrphanModules` and `Markup` read an app's sources and return findings; `Report` renders them. They start no program: `OrphanModules` reads the tracked files from the git index. Fail the test on every finding and on every error: a source pattern that matches nothing, a missing entry or a check that could never fail is an error. `uichecks/agentui_test.go` runs them over the `agent-ui-*` packages of this repository. Those files are outside the Go module, so Go's test cache does not see them change: run that test with `-count=1` (`go test -count=1 ./uichecks`), as the `qa-owner-go` workspace in `.gate.toml` does.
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

`output` is `<gate workspace>/<stored program>` without `.exe`, `dir` is the package's folder, `test` is one name or a list. `qa-journeys check` reads the file and finds each test in its folder. `qa-journeys run --commit SHA --stored FILE --out NEWDIR` takes the reply of `gate stored --commit SHA --to build`, checks each program against the gate's digest for that commit, and runs the journeys one after another without a time limit. It writes one log per test and `result.json` (`rightkit.journeys.go/1`). It sets no switch: set the app's own in the environment.

Only a journey whose test passed, with no part skipped, is `passed`. A test whose every error, or whose skip, starts with `BLOCKED:` is `blocked`, unless it also panics or a second part fails: then it is `failed`, and a journey is as good as its worst test. Without `--id` every journey of the platform that is not `state = "declared"` is chosen, and one that names no Go test is `missing`. An unknown id, another commit or a changed program is refused before anything starts. `release_critical` is not read: QA informs the owner and never blocks a release (`docs/design/SUITE-QA-ARCHITECTURE.md`). Run it in a checkout of that commit: the runner reads `journeys.toml` and the start folders from disk and does not compare them with the commit; the result names the file's digest. Do not skip inside `synctest.Test`: Go reports no skip there.

Give all of an app's runnable entries their `go` key in one change. The Rust `rightkit-qa` runner refuses a `journeys.toml` that has the key. The result is not the receipt of the Rust `rightkit-qa` runner.

## Journeys that write

An app's own journeys build on the session with `appdriver` (attributes, windows, waits), `liveapp`, `eventlog` (reads only what this run appended to the app's log), `capturejourney`, `desktopcapture`, `pageaudit`, `overlayqa`, `proof` and `signing`. None of them records, types into another app or writes the clipboard; `desktopinput` is the package that presses keys and takes screen pictures.

A vault app's journeys that write run in a `rightctl` session; `vaultscreen` adds the steps of a vault window. Before the session opens, `disposable.ProveTester` runs the tester engine's `doctor` and refuses every answer but the tester identity with a data folder of its own, apart from the owner's; `owner.TesterBinary` refuses the installed app. `synthetic` makes the logins it imports and `canary` searches the window and the files for the secrets it typed. Type a secret with `vaultscreen.TypeSecret`, never `Session.TypeInto`: a password field reports no value, so that wait can only time out. A written secrets file and the clipboard are cleaned up in a `defer` or `t.Cleanup` that reports its own failure on the test.
