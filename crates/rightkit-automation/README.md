# rightkit-automation

Brand-neutral desktop automation for macOS and Windows, in Rust only. It observes apps, windows and accessibility trees, and acts on them through an input ladder that never goes to a higher tier unless the caller allows it, recording which tier ran. It replaces `rightkit-computer` (retired; see `docs/CARGO-PUBLICATION.md`). Generic parts of HeardRight's `heardright_platform` and `heardright-command-host` moved here; see `docs/MOVED_FROM.md`. HeardRight's locked rules travel with it (`docs/LOCKED_RULES.md`).

Catalog capability: `desktop-automation`.

Source lives in three crates, all re-exported here: `rightkit-automation-core` (types, safety policy and the `macos`/`win` backends), `rightkit-automation-desktop` (`desktop`), and this one (engine, control, off-screen).

```text
snapshot  ->  stable element ids (AX / UIA), freshness guard
act       ->  kill switch -> allowlist -> lease fence -> freshness -> secure/credential/risk
              -> admission hook -> tier 1 semantic -> 2 in-app -> 3 per-pid events -> 4 foreground (opt-in)
              -> receipt (tier used, gate that refused) -> settle -> lifecycle event
```

| Capability | Where |
|---|---|
| macOS AX tree walk, focus, native write, per-pid events, per-window capture | `src/macos/` (zero third-party dependencies) |
| Windows UIA tree walk, Invoke/Toggle/Select/Expand/Value/Scroll/Text patterns, window messages, SendInput, PrintWindow, clipboard | `src/win/` |
| macOS system-wide AX element, hit test at a point, per-call AX timeout | `macos::ax` (`system_wide`, `element_at_position`, `AxOptions`) |
| Windows raw `SendInput` batch (any VK incl. `0xE8`, scan codes, extended bit, Unicode, mouse, `dwExtraInfo` tag), modifier snapshot and restore | `win::input` (`send_input_batch`, `RawInput`, `ModifierSnapshot`) |
| Media and system keys (play-pause, next, previous, volume up/down, mute), system-wide, macOS and Windows | `src/media_keys.rs` (`send_media_key`, `MediaKey`) |
| Engine: ids, freshness guard, ladder, receipts | `src/engine.rs` |
| Per-app control lease, epoch fencing, acknowledged input sequence (the engine's typed layer) | `src/lease.rs` |
| Hands: ladder order (api, browser, accessibility, screen), machine-wide foreground lease with owner take-back (`MachineForegroundLease`, `HeldStep`), ladder runner that records each rung (`Hands`), per-app action ledger, one-use capture ids, resolution errors; step-chooser seam only, no chooser installed | `src/lease.rs` (interface: `Rung`, `LADDER`, `LadderPlan`, `ForegroundLease`, `StepChooser`), `src/hands.rs` (implementation) |
| Admission pre-action hook (typed, engine layer) | `src/admission.rs` |
| Lifecycle events, content-free metrics | `src/events.rs` |
| Allowlist, deny list, kill switch, risk classes, credential gates | `src/policy.rs` |
| Screenshot redaction, PNG decode | `src/redact.rs`, `src/png.rs` |
| Sensitive input checks (card, IBAN, SSN and other checksums; credential, submit labels) | `src/sensitive.rs` |
| Gated drag (`Action::Drag`) and owner-confirmed secret fill (`Action::FillSecret`, `Automation::fill_secret`; origin-checked, tier 1 only, never receipted) | `src/engine.rs`, `src/secret.rs` |
| Screen-region capture (`screen::capture_region`, refuses on a secure surface), the user's foreground window and window placement (`foreign`), clipboard raw formats and change listener (`clipboard`, private content withheld) | `src/screen.rs`, `src/foreign.rs`, `src/clipboard.rs` |
| Windows IME composition (`win::ime`: compose, commit, cancel, candidate rectangle), TaskDialog click, MSAA default action, `WM_DROPFILES` target (`win::dropfiles`) | `src/win/` |
| macOS parameterized AX reads and web text-marker strings | `macos::ax` (`El::parameterized_raw`, `El::text_marker_string`, `TextMarkerRange`) |
| Text delivery with read-back proof | `src/delivery.rs`, `src/proof.rs` |
| Fail-closed app-data root | `src/paths.rs` (feature `paths`, via `rightkit-daemon::Suite`) |
| Tier 2 channel contract | `src/in_app.rs` (`InApp` trait; implemented by the caller, no server here) |
| EFF-001 effect gate, PTY-002 input lease with durable store, allowlist as an admission hook, content-free control events | `src/control/` (`admission`, `lease`, `lease_store`, `events`, `policy_hook`) |
| macOS raw per-pid input, AX reads and window capture behind that gate (`Gated`; `unsafe_ungated` is the named opt-out) | `src/macos/background.rs` |
| Off-screen launch and qualification of a window placed outside every display | `src/offscreen.rs` (`launch_offscreen`, `launch_offscreen_gated`, `start_native`) |
| Key chords, plus raw AppKit keycodes and flags | `src/keys.rs` (`keys::appkit`) |

## When to use it

- Use it when an in-process Rust app or CLI must observe and act on a desktop app in the background, with receipts for each step.
- Use it when a caller needs the kill switch, allowlist and admission hook around every effect.

Do not use it for Right Suite apps that expose their own in-app control service: use `rightkit-agent-tools`, or `rightkit-qa` behind its dev-only `control` feature (`rightkit-qa-driver` is a deprecated shim). The crate does not run as a daemon.

## Cargo features

| Feature | Default | Pulls in | Enables |
|---|---|---|---|
| `paths` | no | `rightkit-daemon` | The `paths` module (`evidence_dir`, `per_run_evidence_dir`). |
| `offscreen-private-spi` | no | none | macOS only: the WKWebView `_setWindowOcclusionDetectionEnabled:` private SPI used by `offscreen`. Without it `offscreen` fails with `OcclusionSpiNotCompiled`. |

The `in_app::InApp` trait is always available. The crate has no dependency on `rightkit-qa-driver`, `rightkit-qa` or any control server. The Windows backend is compiled with `cfg(windows)` and depends on the `windows` crate. Without `paths` the crate has no third-party dependencies on macOS.

## Tier 2 (`InApp`)

Tier 2 is a trait, not a client. A caller that owns an in-app control channel implements `in_app::InApp` (`handles(pid)`, `perform(pid, &InputEvent)`) and registers it with `Automation::add_in_app`. The engine has already applied the kill switch, allowlist, lease fence and gates before it asks the channel, and a channel answers `Unsupported` for anything it cannot express so the ladder moves to tier 3. The dev-only control server that implements it lives in `rightkit-qa` behind its `control` feature and is refused in release builds.

## Control plane and background input

`control` is for effects that do not go through `Automation`: `EffectGate` (validate, approve through a host hook, execute, settle), `InputLease` and `ControlSession` (epoch fencing, acknowledged sequence, optional durable `FileLeaseStore`), content-free `ControlEvent`s, and `PolicyAdmission`, which applies a `Policy` as the admission hook (deny by default; a target that is not `pid:<n>` for a resolvable, allowed app is refused). `macos::background::Gated` and `offscreen::launch_offscreen_gated` run through that gate. These gate types are separate from the engine's `lease`, `admission` and `events` modules (per-pid, in-memory, tied to receipts); see `control/mod.rs`.

## Usage

Illustrative. These calls are taken from `examples/mac_proof.rs`:

```rust
use rightkit_automation::*;

let automation = Automation::new(platform, policy); // platform: NativePlatform
let snap = automation.snapshot(Target::app(pid), Limits { max_depth: 14, max_nodes: 900 })?;
```

`snapshot` first asks the target to build its accessibility tree (`Platform::wake`, which on macOS sets `AXManualAccessibility`). For a read that must change nothing in the target, use `snapshot_passive` (or `screenshot_report_passive` for a redacted capture): the same policy, admission, secure-field and redaction rules, no wake, and so possibly a sparser tree for a Chromium, Electron or WebKit app. On macOS a passive node's `description` is its `AXDescription` followed, on new lines, by each distinct non-empty `AXHelp` line (the help alone when there is no `AXDescription`); `AXHelp` is never read on a secure node, and interactive snapshots do not read it.

`policy` is a `Policy` (allowlist and deny list). `NativePlatform` is `macos::MacPlatform` on macOS and `win::WinPlatform` on Windows. See `examples/mac_proof.rs` for how the platform value is built and for an `act` call.

## Platform support

- macOS: the accessibility (AX) backend. `examples/mac_proof.rs` exercises it on real apps; no run result is recorded here.
- Windows: the UI Automation backend in `src/win/`. Verify it on a Windows host before you rely on it: `rustright cargo test -p rightkit-automation --test e2e_win -- --nocapture`.
- Threading (macOS): NSWorkspace publishes the app list and frontmost app through the main run loop. Call from the main thread of a CLI or test, or from any thread of an app whose main loop runs.
- `launch` uses the system `open` command on macOS. Window capture tries `CGWindowListCreateImage` first and falls back to `screencapture` whenever that returns no image (`src/macos/capture.rs:54-57`). Both `open` and `screencapture` run as waited children, so a strict zero-child profile should call neither `launch` nor window capture.

## Safety rules enforced here

- Never types credentials. Payloads that look like credentials, and credential-labelled or secure fields, are refused at every tier, including delivery. No override flag.
- Evidence never lands relative to the working directory. `JsonlEvidence::open` and `screenshot` require absolute paths, and `paths::evidence_dir()` fails closed.
- Screenshots are redacted before they are returned. If a region must be masked and the file cannot be rewritten, the capture is deleted and the call errors.
- The per-app allowlist (`Policy`) is checked before launch when the spec names the app, and again on the launched process.
- The kill switch (`kill()`) fails every act, snapshot and batch step closed. It also denies every effect admitted through a `control::admission::EffectGate`, makes `offscreen::launch_offscreen` return `OffscreenError::KillSwitch`, and turns `macos::background::unsafe_ungated` into a no-op.
- `macos::background::Gated` has no `Default`: building one is an explicit choice of gate. `Gated::allow_all()` opts out of the allowlist by name; a host should pass a gate built on `PolicyAdmission`. `unsafe_ungated` bypasses the gate and the allowlist (not the kill switch) and is named so it can be grepped for.

## Capture-safety probe

`probe_capture_safety(&Target)` reports `Safe`, `Unsafe(reasons)` or `Unknown(gaps)` for a target app or window, with the evidence behind it. It reads OS state only and never sends input. `Safe` means every check ran and found nothing, never "nothing sensitive is on screen"; treat `Unknown` like `Unsafe` when capture must be refused.

- macOS: secure event input (system-wide), the app's focused AX element (`AXSecureTextField`; needs Accessibility), window sharing state `none`.
- Windows: window display affinity `WDA_MONITOR` or `WDA_EXCLUDEFROMCAPTURE`, focused password control (`ES_PASSWORD`, UIA `IsPassword`).
- Other OS: always `Unknown`.
- The focus checks describe the app's focus, not a single window's. Web content that does not expose its inner focus gives `Unknown`.

## Examples

- `examples/mac_proof.rs` and `examples/win_smoke.rs`: evidence-producing proofs.

## Version and changes

Published version: see [INDEX.md](../../INDEX.md). Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## Windows

- Status: the earlier check (`rustright cargo check -p rightkit-automation`, 2026-10-08, as recorded in this README) compiled `src/win/` against `windows` 0.61. The crate now declares 0.62, which that check does not cover, and no 0.62 compile is recorded here. `tests/e2e_win.rs` has not been run on Windows (its header says so). Its frontmost-app check reports `foreground changed` (`tests/e2e_win.rs:70`), so the run depends on desktop focus.
- Version: `Cargo.toml` declares `windows` 0.62 with 16 features.
- Tree and patterns: UI Automation via `CoCreateInstance` (in-process, multithreaded COM). Reads Invoke, Toggle, SelectionItem, ExpandCollapse, Value, Scroll and Text patterns (`src/win/uia.rs`).
- Tier 3 (targeted): `PostMessageW` of `WM_CHAR` or key messages to the focused child window. Modifier chords are refused as `Unsupported` and need tier 4.
- Tier 4 (foreground, explicit opt-in): `SendInput` for keys and Unicode text. Clicks move the cursor with `SetCursorPos` and restore it afterwards. Held modifiers are released first. `SendInput` has no window target, so the intended app must already be foreground.
- Activation: `SetForegroundWindow`, with `AttachThreadInput` to the foreground thread as the fallback. Capture: `PrintWindow` with `PW_RENDERFULLCONTENT` (2) into a compatible bitmap. Clipboard: Win32 `DataExchange`, unicode text read and write, with snapshot and restore.
- Launch: `CreateProcessW` suspended with `SW_SHOWNOACTIVATE`, assigned to a kill-on-close job with an optional `ActiveProcessLimit`, then resumed. A window is adopted only if its pid is the started pid, or a new process with the same app id inside the job. If no window appears within 5 s, the call returns an error and the launched tree is torn down.
- Limits: `status()` reports UIPI. A non-elevated process cannot drive an elevated app unless UIAccess signing is used. The code does not check session or desktop state before `SendInput`.
- Dependency: `windows` 0.62 under `cfg(windows)`, with features Foundation, Graphics_Gdi, Security, Storage_FileSystem, Storage_Xps, System_Com, System_DataExchange, System_JobObjects, System_Memory, System_Ole, System_Threading, System_Variant, UI_Accessibility, UI_HiDpi, UI_Input_KeyboardAndMouse and UI_WindowsAndMessaging. Consumers enable no Windows features. `WinPlatform::new()` sets per-monitor DPI awareness v2 and joins the COM MTA on the calling thread; `WinPlatform::new_minimal()` does neither (see its doc comment for what that leaves to the host). 
- Run on a Windows host: `rustright cargo test -p rightkit-automation --test e2e_win -- --nocapture`. The test header says it has not been run on Windows.
- Raw input (`win::input`): `send_input_batch(&[RawInput])` is one `SendInput` call from typed key, Unicode and mouse items, with an optional `dwExtraInfo` tag (`SendOptions`). `ModifierSnapshot` records held modifiers so a caller that releases them can restore them. No policy, focus or receipt checks: it is for hosts that own their own policy. Unit tests build the `INPUT` array without injecting.

## Desktop paste evidence

Enable `desktop-context` for macOS `desktop::paste_event_probe`. `PasteEventProbe::start` observes one PID & one nonzero host-generated paste tag, records at most eight Cmd+V transitions for at most two seconds & returns no text content. Listen-only taps retain normal OS permission checks; unavailable evidence returns `None`. User-disabled tap state stops observation. `finish` or Drop stops & joins its run loop.

On Windows, `desktop::uia_worker::Uia` runs probes on a private COM worker. A hung provider can consume one worker slot, but the next request can replace the worker after its deadline & grace period. Keep one handle per host & call `shutdown` with a budget when the app exits. Use `restore_stop_target_outcome` to distinguish a verified restore, a refused effect & an issued call whose result could not be confirmed.

`desktop::wezterm` verifies a bound Windows terminal pane with bounded CLI probes. Use `PanePreflight::Current` as positive evidence. An exhausted worker limit or incomplete check returns `Unknown`. Installed Windows verification covers provider hangs, same-process window changes & pane probe saturation.

### Windows link evidence prerequisite

`win::uia::point_link_state(x, y, max_ancestors)` returns `PointLinkState::{Link, NotLink, Unknown}`. `NotLink` requires readable control types & successful root comparisons through desktop root. Lookup/read/parent/comparison errors, an unavailable root & exhausted ancestor limits return `Unknown`. `point_is_hyperlink` keeps its existing boolean behavior. Both calls are synchronous; neither adds cancellation or hook-thread latency guarantees.
