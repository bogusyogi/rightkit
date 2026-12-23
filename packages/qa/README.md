# @rightkit/qa

Shared browser and QA primitives for Right Suite apps: run storage and evidence bundles, bearer-authenticated loopback control, owned-process cleanup, pane and frame checks, paint checks, a raw Chrome DevTools Protocol page driver, and the Chrome for Testing re-export.

| Item | Value |
|---|---|
| Where it runs | Dev and test tooling (Node, and browser-driven test harnesses) |
| Rust pair | None declared. For native desktop QA use the Rust `rightkit-qa` crate with `rightkit-qa-driver`. |
| Version | see INDEX.md |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/qa` | `export *` from evidence, devserver, frames, guard, loopback, ownership, paint, panes, process, dialog, storage, page and chrome modules. Includes `QaBrowserSession`, `QaPage`, `QaElement`, `QaKeyboard`, `QaMouse`, `TimeoutError`, `ElementOccludedError`, `FillMismatchError`, `freePort`. From 0.4.8 also `CdpClient`, `connectCdp`, `freePortSync`, `waitForHttp`, `stopDevServer`, `readDetachedRecord`, `DevServerIdentityError`. |
| `@rightkit/qa/chrome` | Re-export of `@rightkit/qa-chrome` |
| `@rightkit/qa/journeys` | End-to-end journeys standard (`docs/E2E-TESTING-STANDARD.md`): manifest reader, adapter protocol helpers, receipt validator, census, advisory gate. Also `journeys` from `@rightkit/qa`; CLI `rightkit-qa-journeys`. |

`runBrowserJourneys` runs an app's browser journeys (dev server, browser, one page per journey, teardown, `results.json`); the browser launcher is passed in. `viteDevServerOptions` builds the `startDevServer` options for a Vite dev server.

Dependency: `@rightkit/qa-chrome` (exact `0.1.10`).

Peer dependencies: none.

## Example

```ts
import { launchChromeForTesting, QaBrowserSession } from "@rightkit/qa";

const chrome = await launchChromeForTesting();
const browser = await QaBrowserSession.connect(chrome.wsEndpoint);
try {
  const page = await browser.newPage();
  await page.setViewport({ width: 1280, height: 720, deviceScaleFactor: 1 });
  await page.goto("http://127.0.0.1:3000", { waitUntil: "networkidle0", timeout: 10_000 });
  const button = await page.waitForSelector("button", { visible: true });
  await button?.click();
  await page.screenshot({ path: "viewport.png" });
} finally {
  try { await browser.close(); } finally { await chrome.close(); }
}
```

The page driver uses Node's built-in `WebSocket`. It has no Puppeteer or Playwright dependency. Method names mirror Puppeteer's for the common calls (`goto`, `click`, `evaluate`, `waitForSelector`, `screenshot`).

## Attach to a running app and drive its mouse

`QaBrowserSession.attach` connects to an app that is already running with a debugging port, such as an installed WebView2 app started with `--remote-debugging-port`. Give exactly one of `port` or `httpEndpoint` (a full http or https origin). It reads the browser socket from `http://<host>:<port>/json/version` (from `/json/version` on `httpEndpoint` when that is given). It creates no target, and nothing it attaches to is closed.

- `pages()` lists page targets (`targetId`, `url`, `title`).
- `attachPage(targetId)` or `attachPage(info => ...)` (the predicate must match exactly one page) returns a `QaPage` attached with `Target.attachToTarget`, flattened.
- `close()` on an attached page detaches it. Closing the session detaches every attached page. Neither sends `Target.closeTarget`.
- The host defaults to `127.0.0.1`. A non-loopback host (loopback is `localhost`, `::1` and `127.x.x.x`), and a browser socket on a non-loopback host, is refused unless `allowRemoteHost: true`. A debugging port controls the whole app, so only allow a machine you control.

`page.mouse` holds the pointer position and pressed buttons. A move while a button is held sends the matching `buttons` mask. `page.click` and `page.hover` send their own events, so release any held mouse button before calling them.

Hover, pressed and after-click capture of a control in a running app:

```ts
import { QaBrowserSession } from "@rightkit/qa";

const settle = () => new Promise((resolve) => setTimeout(resolve, 120));
const browser = await QaBrowserSession.attach({ port: 9333 }); // host defaults to 127.0.0.1
try {
  const [target] = await browser.pages();
  if (!target) throw new Error("the app has no page target");
  const page = await browser.attachPage(target.targetId);
  const box = await (await page.$("#save"))?.boundingBox();
  if (!box) throw new Error("#save is not visible");
  const x = box.x + box.width / 2, y = box.y + box.height / 2;

  await page.mouse.move(x, y, { steps: 4 });   // pointer rests on the control
  await settle();
  await page.screenshot({ path: "save-hover.png" });

  await page.mouse.down();                     // held press, not yet released
  await settle();
  await page.screenshot({ path: "save-pressed.png" });

  await page.mouse.up();                       // release on the control: this is the click
  await settle();
  await page.screenshot({ path: "save-after.png" });
  await page.close();                          // detaches; the app's page stays open
} finally {
  await browser.close();                       // detaches attached pages; never closes the app
}
```

`evaluate` throws the page's JavaScript exception (or a `TimeoutError`) rather than returning an error value. Wrap the call if you need the error as data.

## Console, occlusion, fill, wheel, user agent and failure artifacts

- `page.consoleEntries()` returns the newest 200 console calls and uncaught exceptions of the page, oldest first, as `{ type, text, url?, line?, timestamp }`. `type` is the console method (`log`, `error`, ...) or `exception`. Capture is always on; `clearConsoleEntries()` empties the buffer. Entries may contain page data, so do not write them to shared logs.
- `page.click(target, { checkOccluded: true })` checks, after the pointer moves and before it presses, that `elementFromPoint` at the click point is the target or one of its descendants. Otherwise it throws `ElementOccludedError`, whose `occluder` names the element on top (tag, id, class; never text). The check walks into open shadow roots to name the element on top; a cover inside a closed shadow root is named by its host. The default is `false`.
- `page.fill(target, value, { replace?, verify? })`. The default inserts at the caret, as `type()` does. `replace: true` selects the whole field first; an empty value then deletes it. `verify: true` (requires `replace`) reads the value back once and throws `FillMismatchError` on a difference. The error gives lengths, not values.
- `page.mouse.wheel({ deltaX?, deltaY? })` sends one `mouseWheel` event at the tracked pointer position. The pointer does not move.
- `page.setUserAgent(ua, { platform?, acceptLanguage? })` overrides the user agent for the page and its later navigations. Each call replaces the whole override. `page.resetUserAgent()` restores the `navigator.userAgent` captured before the first override.
- `waitForFunction(fn, { failureArtifacts: { directory, label?, extra? } })` and `waitForSelector(...)` write a screenshot and a JSON state dump on timeout: url, title, bounded page text (`pageText`), the focused element's descriptor without its value (`activeElement`), console entries, and `extra()` if given (`extra`, or `extraError` when it throws, never settles or cannot serialise). Paths are on `error.artifacts` (`json`, `screenshot?`). `directory` must be absolute. A failed write is appended to the error message; the timeout still throws.

- `page.send(method, params?, timeout?)` is a page-scoped raw CDP escape hatch: unsupported surface, with Chrome's names, params and results. Prefer the typed methods. `page.setFocusEmulation(enabled)` sends `Emulation.setFocusEmulationEnabled`.
- Navigation and reloads: `evaluate`, `waitForFunction` and `waitForSelector` re-resolve the main-frame context when Chrome reports it missing, and retry within the caller's timeout.
- `onPoll: () => void | Promise<void>` on `waitForFunction` and `waitForSelector` runs once per poll, before the predicate. A throw rejects the wait with that error.
- `click(target, { scroll: { inline: "nearest" } })` and `hover(target, { scroll })` choose horizontal alignment; the default is `center`, as before.
- `fill(target, value, { replace: true, verify: { timeoutMs } })` polls the readback until it matches or the window ends; `verify: true` reads once.

`spawnOwnedProcess(command, args, options)` starts a process in its own group (POSIX) and records it. `stopOwnedProcess(handle)` stops only a handle that `spawnOwnedProcess` returned, signalling the whole group. Bare pids and other objects are refused. `ownedProcessReceipt()` returns `{ leftoverPids }`, the pids of launched processes still running.

`freePort()` returns a free `127.0.0.1` port by binding port 0 and releasing it. Another process can take the port before use.

## Dev-server launcher

`startDevServer({ command, args?, cwd?, env?, shell?, windowsHide?, ports?, portFloor?, portEnv?, maxPortAttempts?, readiness })` starts a dev server hidden, gives it a port, and waits until it answers.

- The port goes to the process as the environment variable `portEnv` (default `PORT`), and every `{port}` in `args` is replaced with it.
- `readiness`: `urls` (an array, or a function of the port) that must each answer 2xx, or a `check(port)` predicate. `attemptTimeoutMs` bounds one request, `totalTimeoutMs` one launch's wait, `intervalMs` the delay between rounds.
- Port choice: `ports` in order (a held port is skipped before anything is spawned on it); otherwise the first free port at or above `portFloor`, probed by binding; otherwise `freePort()`. A collision (EADDRINUSE in the output) moves to the next candidate.
- Result: `{ pid, port, url, attempts, stop(), output() }`. `stop()` kills the whole process tree the launch started and reports `leftoverPids`.
- An installed app is refused: a `command` under an installed-apps location throws `InstalledAppRefused` before anything is spawned, unless installed-QA mode is on (`RIGHT_RELEASE_QA_STAGE=installed`, set by `right-release qa --stage installed`).
- A failed launch stops its whole tree before it throws `DevServerError` (`reason`, `pid`, `port`, `attempts`, `leftoverPids`, and a bounded `output` tail). The message includes the last 2 KB of output.

```ts
const dev = await startDevServer({
  command: process.execPath,
  args: [viteBin, "--host", "127.0.0.1", "--port", "{port}", "--strictPort"],
  portFloor: 5173,
  cwd: root,
  env: { VITE_MAILRIGHT_QA: "1" },
  readiness: { urls: (port) => [`http://127.0.0.1:${port}/`], attemptTimeoutMs: 2500, totalTimeoutMs: 20_000, intervalMs: 300 },
});
// ... run the tests against dev.url ...
await dev.stop();
```

## Detached dev servers (0.4.8)

By default a dev server's output goes to this process's pipes, and only `stop()` stops it; this package registers no exit hook. `startDevServer({ ..., detached: true, recordPath })` starts one that outlives the caller, so a "start, return, stop later" pair of scripts works.

- The server gets its own process group (POSIX), or a detached process (Windows). Its stdio is the log file `${recordPath}.log`, not this process's pipes, and the child is unreferenced, so the caller can exit.
- Once the server is ready, a JSON record is written to `recordPath`: `{ format, pid, startTime, command, url, port, logPath, recordedAt }`. `startTime` and `command` are read from the OS process table, and a record is never replaced. A call whose `recordPath` already exists refuses before it spawns anything.
- The handle exposes `pid`, `url`, `port`, `recordPath`, `logPath`, `startTime`, `command`, and `output()` (the tail of the log).
- `stopDevServer({ recordPath })` reads the record and stops the server's whole process tree, but only when the live process still has the recorded start time and command. `stopDevServer({ pid })` does the same for a server this process started. Any other process is refused with `DevServerIdentityError`, and nothing is signalled. It returns `true` when a running server was stopped, and `false` when nothing was running (a missing record is a no-op). A record is removed once its server is gone.

```ts
const dev = await startDevServer({
  command: process.execPath, args: [viteBin, "--port", "{port}", "--strictPort"], portFloor: 5173,
  detached: true, recordPath: "/abs/qa/dev.json",
  readiness: { urls: (port) => [`http://127.0.0.1:${port}/`], attemptTimeoutMs: 2500, totalTimeoutMs: 20_000, intervalMs: 300 },
});
// later, in another process:
await stopDevServer({ recordPath: "/abs/qa/dev.json" });
```

The package has no CLI entry, so there are no `devserver start` or `devserver stop` commands; call these functions from a script.

## TypeScript suites under Node's runner (ts-register)

`node --import @rightkit/qa/ts-register --test <files>.ts` runs `.ts` test sources whose imports are extensionless (`./x` finds `x.ts`, `x.tsx`, `x/index.ts`, `x/index.tsx`) or JSON without import attributes. Node strips the types; the hook only resolves. `@rightkit/qa/ts-hooks` is the same hook for `module.register`.

## Raw CDP, page sockets and labelled waits (0.4.8)

- `connectCdp(endpoint, { timeout? })` returns a `CdpClient` on a browser endpoint or on a page-level `webSocketDebuggerUrl`. `send(method, params?, sessionId?, timeoutMs?)` sends one command. `on(method, listener, sessionId?)` subscribes to one session's events, and `onAny(method, listener)` subscribes to every session's, with the listener getting `(params, sessionId)`. Both return an unsubscribe function. `close()` is synchronous, so it needs no await.
- `QaBrowserSession.connectPage(wsUrl, { timeout?, allowRemoteHost? })` returns a `QaPage` on one page's socket, with no browser session. Its commands are the root session's. `close()` closes that socket and sends no `Target` command. Loopback only unless `allowRemoteHost: true`.
- `page.send(method, params, { timeout?, sessionId? })` addresses a flattened child session. A number as the third argument still sets the timeout.
- `evaluate("expr", { label: "name" })` prefixes a thrown error as `name: <message>`. The label applies to string expressions only.
- `waitForFunction(expr, { label, timeout?, pollMs? })`: a labelled wait times out with exactly `Timed out waiting for <label>`. Its defaults are 45 s and 250 ms, and the predicate is coerced with `Boolean()`. Without `label`, `waitForFunction` is unchanged.
- `page.waitForAnimationFrames(frames = 2)` resolves after that many animation frames.
- `page.screenshot({ path, returnPath: true })` writes the file and resolves with its path. Without `returnPath` it resolves with the Buffer, as before.
- `keyboard.tap({ key, code?, windowsVirtualKeyCode?, modifiers? })` sends keyDown and then keyUp, with no text and no modifier presses.
- `mouse.click(x, y, { button?, clickCount? })` presses and releases without a preceding `mouseMoved`. `mouse.doubleClick(x, y)` is a click, then a press and release with clickCount 2. `mouse.drag(points, { moveDelayMs? })` presses the left button at the first point, moves with it held, and releases at the last point. It needs at least two points, and it releases the button if a move fails. These three refuse while a button is held.
- `freePortSync()` is `freePort` for module scope. It runs a tiny inline `node -e` child through `spawnSync`, and that child only binds and releases a port.
- `waitForHttp(url, { timeoutMs?, intervalMs? })` polls with GET until the URL answers 2xx, and throws `Timed out waiting for <url>` on timeout.

## Keyboard keys

`page.keyboard.press(chord)` accepts named keys (`Enter`, `Tab`, `Escape`, arrows, `Home`, `End`, `PageUp`, `PageDown`, `Backspace`, `Delete`, `Space`, `Shift`, `Control`, `Alt`, `Meta`), function keys `F1` through `F24`, letters, digits, and every printable US-layout symbol, including backslash.

- Shifted symbols send Shift. `?` is Shift+`/`, `+` is Shift+`=`, `!` is Shift+`1`. Such a key carries `modifiers` 8 and its shifted `key` and `text`; no separate Shift key-down is sent.
- Chords join parts with `+`. A literal plus key goes last: `+` and `Control++`.
- `code` follows the US layout (`?` has code `Slash`). Other layouts are not modelled.

## Browser escape hatch (unsupported surface)

These methods expose Chrome's own DevTools protocol. Their names, params and results follow the browser version, not this package, and may break when Chrome changes. Use the typed `QaPage` API where it exists.

- `browser.send(method, params?)` sends one browser-scoped command with no `sessionId` and resolves with its raw result.
- `browser.version()` returns `Browser.getVersion`.
- `browser.commandLine()` returns the browser argv from `Browser.getBrowserCommandLine` as `string[]`.

`commandLine()` needs the browser launched with `--enable-automation`. `launchChromeForTesting` does not pass that flag, so launch with `launchChromeForTesting({ args: ["--enable-automation"] })`. Without it, the call rejects with an error that names the requirement; the browser is unchanged.

## QA runs on the owner's real data under a snapshot and restore

Adrian, 2026-11-03: "dev mode, is mine. im the fucking owner, my data. no dummy data, no fucking made up shit. real data. snapshot and restore." This package starts no app and makes no throwaway home, data folder or fixture. The snapshot of the owner's real data is taken and restored by the Rust `rightkit-qa journeys run` (`[snapshot]` in `rightkit-qa.toml`, see the crate README); this package validates what that run recorded: `rightkit.journeys.receipt/2` carries the snapshot id, the manifest sha256 and `restore_verified`, and an adapter reports `start.snapshot_id` (protocol 2). Browser sessions (Chrome for Testing) keep their own browser profile, which is not the owner's data.

`assertNoPermissionDialog(pid, frontmostNames)` fails on a macOS dialog agent among sampled foreground names. The live check is a no-op: this package has no window-by-owner enumeration (TODO in `livePermissionDialogCheck`).

## End-to-end journeys (0.6.0)

Implements the Node side of `docs/E2E-TESTING-STANDARD.md`. The app declares user journeys in `journeys.toml` (and, for the gate, `journeys-map.toml`); The Rust runner selects, builds, snapshots the real data, launches an adapter, restores and writes a receipt that this package's validator re-checks offline.

```
rightkit-qa-journeys check [--root DIR]
rightkit-qa-journeys census [--root DIR] [--base REF] [--json]      # report only
rightkit-qa-journeys validate-receipt FILE [--root DIR] [--manifest PATH] [--results PATH] [--tree SHA] [--require-clean] [--check-files]
rightkit-qa-journeys gate [--root DIR] [--base REF] [--receipts DIR]  # advisory: always exits 0
```

- `check` exits 1 on any problem. `validate-receipt` exits 0 only for a verdict of `passed`; `failed` and `incomplete` exit 1. A receipt is never accepted on its own word: `validate-receipt` recomputes counts and verdict from `results.jsonl` (beside the receipt unless `--results`), the manifest and the digests, and a missing results file, manifest or evidence file is `incomplete`.
- Adapter protocol 2: the runner writes `selection.json` and an empty `results.jsonl` and sets `RIGHTKIT_JOURNEYS_PROTOCOL=2`, `RIGHTKIT_JOURNEYS_SELECTION`, `RIGHTKIT_JOURNEYS_RESULTS` and `RIGHTKIT_JOURNEYS_SNAPSHOT_ID` (the snapshot of the real data the run is made under). A Node adapter uses `Reporter.fromEnv()` then `start` (which reads the snapshot id from the environment and refuses without one), one `journey` per selected id, `end`; its exit code is 0 whenever it finished the protocol. Every line carries `run_id` and `nonce`.
- Tests are tagged `// rk-test: pure`, `contract` or `pin #<issue>`; `census` counts tagged, untagged and malformed tags, journeys, tests per journey, and the change against `--base`.
- This package has no runner: `journeys run` is the Rust `rightkit-qa` command, which owns the snapshot and restore. The Node side reads the manifest, validates receipts (`rightkit.journeys.receipt/2`: snapshot id, manifest sha256, restore verified; adapter protocol 2) and runs the advisory gate, which does not fetch approval comments.

## Ownership: this package versus the Rust `rightkit-qa` crate

Both runners stay. Pick by what the test drives.

| Surface | Owner | Evidence in code |
|---|---|---|
| Browser page (any web app in Chrome for Testing) | `@rightkit/qa` and `@rightkit/qa-chrome` | `src/page.ts` (`QaBrowserSession`, `QaPage`), `@rightkit/qa-chrome` `launchChromeForTesting` |
| Pane, frame and paint checks on a browser page | `@rightkit/qa` | `src/panes.ts`, `src/frames.ts`, `src/paint.ts` |
| macOS native app | Rust `rightkit-qa` (`control::launch`, in-app `rightkit-qa-driver` server) | `crates/rightkit-qa/src/control.rs` |
| Windows WebView2 (Tauri) app | Rust `rightkit-qa` (embedded control server on a named pipe) | `crates/rightkit-qa/src/control.rs`, `suite.rs` |
| Engine (CLI words, framed stdio sidecar) | Rust `rightkit-qa` (`engine::EngineTarget`) | `crates/rightkit-qa/src/engine.rs` |

The pane, frame and paint helpers take a driver object with `execute` (paint also needs `executeAsync`; frames also need `switchToFrame` and `switchToParentFrame`). `QaPage` has none of these methods, so it needs an adapter.

This package drives no native app and no WebView2 window it never replaces the Rust crate for them.

**QA is a development tool, not a user automation surface.** The native rows are the Rust runner's: since ADR-0005 revision 6 (accepted 2026-12-04) it drives the installed app through the owner door of `rightkit-control`, which opens only for an owner pass on that machine. The older in-app server (`rightkit-qa-driver`'s `qa-control` feature, an app's `qa-native` build) is withdrawn; a shipped app contains no such server and `right-release` refuses to seal or upload one that does; this package's `QaBrowserSession.attach` connects only to a debugging port that the browser or app was already started with. The only supported automation surface for users is an app's own command line or plugin. See `crates/rightkit-qa-driver/README.md`, "QA control never ships".

## Known issues

- `@rightkit/qa-chrome` is pinned exactly to `0.1.10` (the published 0.5.2 pins `0.1.10`). A qa-chrome release therefore needs a `@rightkit/qa` republish to reach consumers.

## UI checks

`@rightkit/qa/ui-checks` holds source-level checks an app runs with its own paths and data: `checkA11yContract`, `checkMarkupContract`, `checkTargetSize`, `checkMotion`, `checkContrast`, `checkOrphanModules`. Each prints its findings and returns the exit code.
## iOS Shortcut and trace tooling

`rightkit-qa-ios <command> --config <file>` (macOS for the device and signing commands). The config file holds the app's values:

- `shortcut-e2e` runs the installed app through its real Shortcut and microphone with `devicectl` and writes `receipt.json`. Section `shortcutE2e`: `bundleId`, `appGroup`, `processName`, `shortcutName`, `cancelUrl`, `traceFile`, `trace`.
- `trace-summary` prints a JSONL trace summary and applies evidence gates. Section `traceSummary`: `title`, `resultEvents`, `successEvent`, `localEnginePrefixes`, `coverage` (rules `all`, `any`, `sameSession`, `positiveAfter`, `startsAfter`, `sessionEnds`).
- `shortcut-build` writes a signed Shortcut. Section `shortcut`: `output` (relative to the config), `name`, `appName`, `bundleId`, `teamId`, `clientVersion`, `minimumClientVersion`, `icon`, `types`, `actions`.

## iOS device and screenshot evidence

`parseIosDevices(json)` reads `devicectl list devices --json-output`; `iosDeviceReadiness`, `findIosDevice` and `selectOneIosDevice` judge the result. `checkScreenshotEvidence(evidence, { requiredStates, maxAgeMinutes })` checks a `{ screenshots: [{ state, path, width, height, timestamp }] }` list; the app owns the state names. PNGs must be 8-bit and not interlaced.
