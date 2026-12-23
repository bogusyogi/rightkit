# Go owner client for installed QA

This module lets Go journeys use the same background owner service as RightKit's Rust journeys. It contains the daemon client, the owner launch and observation APIs, and the reader for stored gate outputs. It uses the Go standard library.

Use the pinned `qa-owner-go` gate workspace for compilation and vetting. Gate does not launch an installed app. Run a consuming journey on its native host with the signed test program, snapshot configuration, installed binary and owner pass. A successful library build provides no evidence that a journey passed.

Use `owner.DefaultGuards()` with hidden launches. A failed snapshot, location or pass check stops the launch. On macOS, supply the executable path inside the bundle to the owner API. The owner launcher resolves its containing app and uses Launch Services. On Windows, supply the installed executable. Keep the foreground watch active through teardown and review the quit report before recording a pass.

On macOS the owner's private token file check reads the file's ACL with `fgetattrlist` through the Go standard library, so the module needs no cgo and builds under gate's `CGO_ENABLED=0`. The check refuses any ACL entry that is not a deny entry, an invalid reply and any unexpected error.

Track shared QA migration in #2320. Existing journeys remain until the Go programs match their observed results on the same signed releases.

## Binary and browser journeys

`e2e` runs a command-line binary and its daemon inside a sandbox, drives its terminal interface, reads its SQLite database, serves model provider stubs and drives a Chromium page. A consumer calls `e2e.Configure` with one `e2e.Product` value before any journey runs: its names, environment variable names, route file, model ids and trust prompt text.

Its value helpers (Rust-style renderings, JSON comparison, file digests and needle search, buffered process output, path lists, an o200k_base token count) need no `Configure` call.

`webdriver` is a WebDriver client for XCUITest journeys. The consumer passes the name of its endpoint variable to `EndpointFromEnvironment`.

`fixture` installs the test program under another name and dispatches on that name (`fixture.Dispatch`), with line and frame JSON-RPC readers for stand-in servers. The consumer owns its stand-in programs.

`rightctl` opens an app's `<app>-dev` program on a copy of the owner's data through `right-ctl qa` and drives its window: wait, click, type, read texts, take screenshots, any other order of the dev entry (`Do`), restart, product commands (`Command`). The test's end closes the app and puts the data back. Build the journeys with `go test -c` and run the binary itself, one test at a time.

`clipboard` reads and writes the clipboard's text on macOS and Windows and restores it after a journey. A failed read is an error, not an empty text. It refuses to start (BLOCKED) when the clipboard holds a picture, a file or anything else that is not text; a text's formatting is not kept.

`stepplugin` is the plugin side of the step protocol that `rightkit-qa`'s runner drives over stdio: `Serve` answers the runner, a `Product` names the installed app, and a `Plugin` adds the app's own step kinds. It carries the shared steps `ClipboardText`, `MCP`, `OSRead`, `ObjectsStep` and `ScreenStep`. Nothing is removed on its own at the end: a scenario calls the `remove`, `restore` and `close` steps, and removals touch only what the test made.

`legalgate` passes an app's first-run agreement in a `rightctl` session: it checks the boxes the caller names, agrees, sees the gate close, and can go on to the main view.

`synthetic` makes the logins of import, speed and memory journeys at run time and writes them as a Chrome password export. Remove that file in a defer: it holds the made-up passwords in plain text.

## Source checks of an interface

`uichecks` is the Go form of `@rightkit/qa/ui-checks`: `A11yContract`, `TargetSize`, `Motion`, `Contrast`, `OrphanModules` and `Markup` read an app's sources and return findings; `Report` renders them. They start no program: `OrphanModules` reads the tracked files from the git index. Fail the test on every finding and on every error: a source pattern that matches nothing, a missing entry or a check that could never fail is an error. `uichecks/agentui_test.go` runs them over the `agent-ui-*` packages of this repository. Those files are outside the Go module, so Go's test cache does not see them change: run that test with `-count=1` (`go test -count=1 ./uichecks`), as the `qa-owner-go` workspace in `.gate.toml` does.

## Journeys that write

A vault app's journeys that write run in a `rightctl` session; `vaultscreen` adds the steps of a vault window. Before the session opens, `disposable.ProveTester` runs the tester engine's `doctor` and refuses every answer but the tester identity with a data folder of its own, apart from the owner's; `owner.TesterBinary` refuses the installed app. `synthetic` makes the logins it imports and `canary` searches the window and the files for the secrets it typed. Type a secret with `vaultscreen.TypeSecret`, never `Session.TypeInto`: a password field reports no value, so that wait can only time out. A written secrets file and the clipboard are cleaned up in a `defer` or `t.Cleanup` that reports its own failure on the test.
