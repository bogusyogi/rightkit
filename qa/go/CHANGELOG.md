# Changelog

## Unreleased

- `journeys`: on a Mac a `right-ctl` that was signed after the build qualifies as the app does: it is compared without its signature.
- `journeys`: `qa-journeys verify RESULT --stored FILE` prints the commit, tree, manifest and passed journeys of a `result.json`, and exits 0 only when it is a finished pass of the clean checkout and of the programs in Gate's records. It runs nothing and needs the host of the run.
- Fixed: `rightctl`: an order that the app refused lost its code, because `right-ctl qa do` exits with a failure when a step failed. `Refusal` failed on every refusal & a failed step said `with no code`.
- `journeys`: `result.json` is `rightkit.journeys.go/3`. New: `run_id`, `host` (system version, login session, over SSH), `duration_ms` of each test, and in `session` the `profile`, `restarts`, `phases`, `restore` and `reopen` beside `close`.
- `journeys`: a program that is stopped or dies keeps the outcomes of the tests that had ended. Before, all of its tests became failed.
- `rightctl.Suite`: a skipped journey stays skipped, and the session record is written after a failed close too. Add `rightctl.Config.Reopen`.
- `rightctl.Suite`: after a managed session closed, its batch ends. A second session used to replace a failed restore with its own good one.
- `journeys`: a native journey may use a managed session. A session's programs beside the app, such as its engine, must be Gate's where Gate stored that name. `app_build` and the verdict line say when no session proved the app. `--show-output` prints what a program that did not pass said.
- Breaking: a manifest with `dev` journeys needs `[programs]` with `app` & `controller`. The runner compares the session's app & `right-ctl` with the files Gate stored; a session of any other file does not qualify. A Mac app signed after the build does: it is compared without its signature. `--stored` is given once for each Gate record, the test program's first.
- Fixed: a failed close or clean-up replaced every test's outcome with a failure. The tests keep what they reported & the program & the verdict fail.

- Bind isolated controller calls, session lookup & cleanup to the same private suite directory. Reject a missing or conflicting root before launching.

- Run exact selections with bounded workers, explicit reset policies, checked Gate outputs and redacted v2 evidence. Reject a missing account pool. Require independent isolation or a verified snapshot at session close.



## Unreleased (RightPass port)

- Breaking: `owner.EnsurePass` no longer signs a Linux pass. The owner pass is retired: its refusals name the app's `<app>-dev` entry.
- Fix: recovery no longer restores the snapshot of a run that never started the app. It used to replace live data the owner had changed since. The copy now moves to `<managed root>/set-aside`.
- Fix: a failed macOS launch reports what `open` said.
- Add `rightctl.Suite`: the journeys of a test program share one session, so the owner's data is copied and restored once per run. The app is started again after a failed journey.
- Add `rightctl.Config.Window`: the window that orders address when they name none, for an app that makes its window at run time.
- Fix: `appdriver.SetViewport` reads `innerWidth` and `innerHeight`, as the app sends them. It read `width` and `height`, so every real call failed. `owner.SettledViewport` is the one reader.
- `legalgate.AcceptOwner` and `journeys.RefuseTimeout`. Moved from RightPass. Not compiled.
- `owner.LaunchHidden`, `owner.RequireHealth` and `owner.InstalledEngine`; `rightctl.(*Session).RequireHealth`, `rightctl.SessionFolder` and `rightctl.AppPid`; `vaultscreen.RequireNoVault`; `installed.CommandLine`, `installed.EndedClean` and `installed.StartSidecar`; new package `testrun` (run lock, owner-data guard, proved run folder). Moved from RightPass. Not compiled.
## Unreleased

- Add, moved from an app (written, not compiled): in `appdriver` `Shell` (react-shell pages, palette, themes, pointer and pictures) with `Screen`, `NavSelector` and `NavEntry`, `Switch`, `Door` and `ReadDoor`, `ReadHealth`, `RequireHealth`, `RequireRefused`, `WithCompanion` and `PairRows`; in `daemon` `ConnectDefault`, `Order` and `RefusedWith`; in `dictation` `RecordToSeal` and `ReadSeal`, `Cancellations`, `Listing` and `Dictation.Steps`; `rightctl.KilledRestore` and `RunEvidence`; `owner.MachineLock.Handover` and `FocusReport.Reason`; `liveapp.IsRecording` and `RequireRecording`; `journeys.RequireFolders`; `capturejourney.OptIn` and `ReportOnExit`; `pageaudit.ThemeSweep` and `SizeSweep`; `canonicaleval.Main`. `RecordToSeal`, `ReadDoor` and `ConnectDefault`, which reach the real app, skip as BLOCKED unless their opt-in variable is 1. `KilledRestore` fails when its change changed nothing, `Switch.Read` on a value that is no boolean, and the sweeps with no page, a missing picture or (`SizeSweep`) a clipped control or a page with no visible control that is not declared in `SizeSweep.NoControls` with a reason; a declared page that has one fails too, and a failing page does not stop the walk. `TrackHistory` refuses a history page with no tab. `RecordToSeal` itself fails a discarded or unconfirmed recording and refuses an app without a history tracker; `ReadDoor` refuses process 0, `ReadHealth` and `RequireHealth` an answer whose ok is not true.
- Add what HeardRight's journeys still held (written, not compiled): `canonicaleval` (the canonical-corpus WER scorer; the caller now names the report's corpus); `dictation` gains `Dictate`, `RequireDelivered`, `Field.Hold` (hold-to-talk), `CardGrid` (speech-model card reader) and `PageOf`; `appdriver` gains `ReadState`, `LabelSlug` and `Choice`; `eventlog.Mark` and `From`; `rightctl.Pids`; `desktopcapture.Rect.FromRight` and `FromCorner`; `capturejourney.RegionAbove`; `desktopinput.VisibleTitled` and `KeepPointer` (Windows). Selectors, labels, clips and waits come from the caller.
- `rightctl` exports `Verdict`, `JourneyVerdict` and `ScrollDelta`; `Reads` and `Session.Look` (reading orders only); `Session.Revoke`; `Actor.Of`.
- Add to `rightctl`, from MailRight's journeys (written, not compiled): `Proof.Actor()` and `Actor`, the actions that work only while a proof holds; `ListTotal`, `ListSpan`, `FindTotal`, `InviteShows` and `Without`; `Report.Skip`.
- Add to `rightctl`, from MailRight's journeys (written, not compiled): reading counts, texts and attributes and waiting for elements to come and go; `Retype`, `Drag`, `Key`, `Write`, `ClickNow`, `ClickShown`; the shell dialogs (`Confirm`, `ConfirmIfAsked`, `Answer`, `CloseDialog`), `Dismiss`, `SettingsSection`, `LoadedList`, `ScrollRows`, `FocusByTab`, `PickByKeyboard`; `Config.PrivateSelectors` for a caller whose selectors can hold the user's words.
- Add to `rightctl`, from MailRight's journeys (written, not compiled): `Session.Dom` with `Box` and `Match`, `Value`, `Nth`, `Until`, `Steady`, `Within`, `Crashed` and `NoCrash`; scrolling to a match (`Reveal`, `ClickIn`, `Wheel`, `Height`); `Prove` and `Proof`, which a restart or a close ends; per-step results (`Report`, `Block`, `NotRun`); `NotAsked`, `Chord`, `PlainWords`, `WordFrom`, `AllContain`, `Addresses`, `SameSet`.
- Add `dictation`: the driver of a dictation journey (paste target under a focus watch, delivery and quiet waits, abort, dictation into the desktop, push-to-talk press events, deletion of only the history rows a journey made). Add `desktopinput.TopWindows`, `WindowAt`, `HoldPointer` (Windows) and `DesktopHold.Watch`, `appdriver.WaitUserIdle`, `NativeClick` and `FrameProbe`, and `capturejourney.Region` (stills and frame sequences of a screen rectangle). Ported from HeardRight (#2960). Not compiled.
- Add what HeardRight's journeys held: in `rightctl` `Config.EventLog` and `CloseMargin`, `NeedTime`, `FreshEvidence`, `Session.Evidence`, `EventLog`, `DesktopWindows`, `Refusal` and the killed-half test (`RunKilled`); in `appdriver` the page reads and pointer orders (`All`, `First`, `Count`, `TextOf`, `BodyText`, `RawBodyText`, `RequireOne`, `Click`, `ClickByText`, `SetViewport`, `WaitAny`, `Settle`, `Wheel`, `Park`, `HoverFirst`); in `journeys` `Gate`, `Block`, `RunSuite` and `Manifest.FolderFaults`; `proof.Note`; `daemon.Command`; in `owner` `MachineLock`, `FolderAbove`, `RightCtlExecutable` and `BuiltProgram`. Not compiled.
- Fix `owner` on Windows: an app launched with `DieWithRunner` kept running after the runner crashed. It and everything it starts are now in a job that ends with the runner or when the app is stopped; an app in that job cannot start a program with `CREATE_BREAKAWAY_FROM_JOB`. macOS still ignores `DieWithRunner`: the app keeps running. `proc` adds `StartKilledWithParent`. Not compiled.
- Add to `rightctl`: `Config.Never`, what no order or command of a journey may name, refused before it is sent.
- Add `programs`: tests of a crate's own built program, run by that crate's gate workspace.
- Add `desktopinput` and the command `cmd/paste-target` (Windows and macOS, amd64 and arm64): focus-guarded keys, an own window that takes a paste, speaker playback, pointer parking, the desktop focused, user idle time and screen frames of a region.
- Add `uichecks`: the Go form of `@rightkit/qa/ui-checks` (accessible names, target sizes, reduced motion, contrast, unreachable modules, required markup) and its run over the `agent-ui-*` packages.
- `uichecks` also checks that the `agent-ui-*` packages reach the daemon only through the generated client, send the event-stream token in a header and keep the state behind the shared surfaces wired.
- Add to `stepplugin`: `HostedLink`, a `Link` whose other end is the test itself, for a journey that calls the shared steps without a runner.
- Add to `owner`: `UIDom` (the `ui_dom` step, in the webview or a native window), `Pick` and `PickOf`, `CSSOf`, `NativeHits` and `NativeTarget`, over a `PageReader` such as `*OwnerApp`.
- Add `installed`: checks of an installed app's engine from outside: signature and quarantine, a staged copy, the delivery receipt, the engine's requests over its pipes, snapshots of folders, and a stop that proves nothing is left running. It replaces `@rightkit/qa`'s `installed-harness` and `process-tree`.
- Add to `proc`: `OwnedCommand.Start` for a program that is no test, `Child.EndSignal`, and `ProcessEntry.Created`.
- Fix `proc` on macOS: `TerminateTree` no longer fails for a child that already left and was not collected.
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
