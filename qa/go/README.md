# Go owner client for installed QA

This module lets Go journeys use the same background owner service as RightKit's Rust journeys. It contains the daemon client, the owner launch and observation APIs, and the reader for stored gate outputs. It uses the Go standard library.

Use the pinned `qa-owner-go` gate workspace for compilation and vetting. Gate does not launch an installed app. Run a consuming journey on its native host with the signed test program, snapshot configuration, installed binary and owner pass. A successful library build provides no evidence that a journey passed.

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

`stepplugin` is the plugin side of the step protocol that `rightkit-qa`'s runner drives over stdio: `Serve` answers the runner, a `Product` names the installed app, and a `Plugin` adds the app's own step kinds. It carries the shared steps `ClipboardText`, `MCP`, `OSRead`, `ObjectsStep` and `ScreenStep`. Nothing is removed on its own at the end: a scenario calls the `remove`, `restore` and `close` steps, and removals touch only what the test made.

`legalgate` passes an app's first-run agreement in a `rightctl` session: it checks the boxes the caller names, agrees, sees the gate close, and can go on to the main view.

`synthetic` makes the logins of import, speed and memory journeys at run time and writes them as a Chrome password export. Remove that file in a defer: it holds the made-up passwords in plain text.

`desktopinput` is real desktop input: `PressChord` and `HoldKey` send keys only while the test's own paste window has the focus (or through `ShowDesktop`, while the desktop has it), `PlayWAV` plays on the default speakers and restores their volume, and `RecordFrames` saves PNG pictures of one screen region. Call `desktopinput.Main()` first in `TestMain`: the paste window is a second process of the test binary (`cmd/paste-target` is the same program on its own). macOS needs Accessibility and Screen Recording permission for the test runner, and `ShowDesktop` needs Finder to show no window. It uses no cgo and no script host; other systems get a "not supported" error.

## Journeys that write

An app's own journeys build on the session with `appdriver` (attributes, windows, waits), `liveapp`, `eventlog` (reads only what this run appended to the app's log), `capturejourney`, `desktopcapture`, `pageaudit`, `overlayqa`, `proof` and `signing`. None of them records, types into another app or writes the clipboard; `desktopinput` is the package that presses keys and takes screen pictures.

A vault app's journeys that write run in a `rightctl` session; `vaultscreen` adds the steps of a vault window. Before the session opens, `disposable.ProveTester` runs the tester engine's `doctor` and refuses every answer but the tester identity with a data folder of its own, apart from the owner's; `owner.TesterBinary` refuses the installed app. `synthetic` makes the logins it imports and `canary` searches the window and the files for the secrets it typed. Type a secret with `vaultscreen.TypeSecret`, never `Session.TypeInto`: a password field reports no value, so that wait can only time out. A written secrets file and the clipboard are cleaned up in a `defer` or `t.Cleanup` that reports its own failure on the test.
