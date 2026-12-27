# rightkit-control

One control service in every Right app (ADR-0005, `docs/design/ADR-0005-one-control-service-in-every-app.md`): a public door for the app's declared product commands and an owner door for QA. The owner door exists only on a computer that holds an owner pass.

Version 0.6.8 adds `native_child_window` on macOS (see "A child's own hidden panel"). Version 0.6.7 adds read-only `native_window_in` on macOS (see "Reading a native window on macOS"). Version 0.6.4 adds the owner door on Linux. Version 0.5.0 adds the service with its two doors. Version 0.5.2 adds `native_input` (see "Input on a native window"). Version 0.4.0 was the owner pass alone.

## The two doors

`rightkit_control::builder(app).product_command(name, f).native_window(label, find).build()` returns a Tauri plugin. An app adds it unconditionally; there is no feature that leaves it out.

| Door | Pipe | Who | What | Opened by |
|---|---|---|---|---|
| Public | `control-<app>` | `right-ctl`, and each app named with `allow_signed_app` | `health` and the app's declared product commands | always |
| Owner | `control-<app>-owner` | the QA runner | driving: viewport, focus, pointer, key, type, wait, dom, ax, screenshot, the lease orders | an owner pass on this computer, plus the run's token on every order |

`allow_signed_app(app, commands, signer)` admits another app to the public door for the listed commands only. Its code signature is checked against `signer` on every call; a name alone admits nothing, and it is never admitted to the owner door.

The owner door has no order that runs caller-supplied code. Without a valid pass no listener of that name exists, the token file is never opened and the session variables are ignored. The pass is read and verified again on every owner order.

The owner door is built on Windows (since 0.5.0), macOS (0.6.0) and Linux (0.6.4). On any other system the crate builds the public door alone and `owner_session()` is `None`. The service sits behind the default feature `service`. A tool that only checks or mints passes depends on the crate with `default-features = false` and links no Tauri. On Windows the service needs one WebView2 binding feature: `wv2-0_39` (Tauri 2.12 and later, a default) or `wv2-0_38` (Tauri 2.11, with `default-features = false`).

An app that puts more than one page in a window (`tauri/unstable`, `Window::add_child`) turns on `multiwebview`. Tauri stops listing such a window as a webview window; with the feature, orders for its label still reach the window's own page. The added pages take no orders.

The name was used before: `rightkit-control` 0.1.1 to 0.3.0 on crates.io (October 2026) was the desktop input crate that became `rightkit-qa-driver` and then `rightkit-automation`. 0.4.0 and later share nothing with it but the name.

## Input on a native window

`native_window_in(label, find)` registers a window of another process of the same app. Besides `ax` and `screenshot`, the owner door's `native_input` drives it:

```json
{"method": "native_input", "params": {"label": "notch", "action": "click", "target": "notch.handle"}}
```

| Field | Meaning |
|---|---|
| `label` | the label given to `native_window_in` |
| `action` | `click`, `move`, `key`, `type` or `chord` |
| `target` | for `click` and `move`: an automation id, or `{"x": n, "y": n}` in screen pixels (the space of `ax` frames) |
| `key` | for `key`: one key such as `enter`, `escape`, `tab`, `up`, `f5` or `a`; no chords. For `chord`: modifiers and a key, such as `alt+space` or `ctrl+alt+v` |
| `button` | for `click`: `left` (default), `middle` or `right` |
| `requires_idle` | for `chord`: must be `true`. For `click`: `true` sends the click as system input instead of a posted message (see below) |
| `settle_ms` | for `chord`: how long to wait for the chord's effect before restoring focus and cursor (default 250, at most 2000) |
| `text` | for `type`: the text, at most 4096 UTF-16 units |

Except for `chord` and a `click` with `requires_idle: true`, input is posted to the window as messages (`WM_MOUSEMOVE`, `WM_LBUTTONDOWN`/`WM_LBUTTONUP`, or `WM_MBUTTON*` or `WM_RBUTTON*` for `button` middle or right, `WM_KEYDOWN`, `WM_KEYUP`, `WM_CHAR`). That never uses `SendInput`, so a background run does not move the user's cursor or take focus.

A posted click never reaches a low-level mouse hook (`WH_MOUSE_LL`), as a tool wheel opened by a middle press uses. For such a target send `click` with `button` and `requires_idle: true`: it moves the cursor to the point, sends the button as `SendInput`, under the same idle and full-screen guards and the same `user_active` answer as `chord`, and restores the cursor and the foreground window. An app whose hook drops injected events (`LLMHF_INJECTED`) ignores that click too.

`chord` exists for an app's global hotkeys (`RegisterHotKey`, low-level hooks), which a posted message never triggers. It sends real system input with `SendInput`, so it is guarded: it runs only when `requires_idle` is `true`, the user has been idle for at least 30 seconds (`GetLastInputInfo`) and no full-screen app is in front. Otherwise nothing is sent and the reply is `{"ok": false, "code": "user_active", "idle_ms": n, "reason": "idle" | "fullscreen", "required_idle_ms": 30000}`; the caller treats that as not run, never as a pass, and may retry when the user is idle. On success the foreground window and the cursor are put back after `settle_ms`, and the reply's `restored` says which were. The caller waits for the expected UI with its own step. The reply's `mechanism` says what was used. The order is refused when the window is hidden, minimised or off screen, when it does not belong to the process the finder named, when the point is outside the window, and for a window registered with `native_window`. It needs the owner pass and the run's token like every owner order, and the public door never offers it.

## Reading a native window on macOS

On macOS `native_window_in(label, find)` registers a window for `ax` and `screenshot` only; `native_input` on it is refused with `bad_request`. `find` returns `(pid, CGWindowID)`, both positive. The service posts no event, writes no accessibility attribute, and neither focuses, raises nor clicks anything. It reads through `rightkit-automation`'s passive paths (`snapshot_passive`, `screenshot_report_passive`), which never ask the target to build its accessibility tree (no `AXManualAccessibility`), so a Chromium, Electron or WebKit application that builds its tree only on request may show a sparser tree. A node's `description` keeps `AXDescription` and appends each distinct non-empty `AXHelp` line as a new line (the help alone when there is no `AXDescription`); `AXHelp` is never read on a secure node. Redaction is the same as everywhere: `ax` withholds secure values and `screenshot` masks them, failing closed.

The application must validate the target itself. `find` is the application's claim, not a selector from the caller: it must return the pid and window of a process the application has already checked is its own signed helper (code signature and bundle identity), and nothing the owner door sends reaches it. The service then looks the application up by that pid and proves, before the read, that it has a bundle path, a bundle identity and a start time, and that exactly one window has that id and belongs to that pid. After the read it asks `find` again and proves the same pid, window, bundle identity, start time and path, so a replaced window or a reused pid returns an error and no evidence. The service cannot tell that the pid is the right application; that is the application's check. The target may be a regular (Dock) or an accessory application (activation policy 1), because the lookup is by pid and not from the application list; the host needs the Accessibility and Screen Recording grants.

### A child's own hidden panel (macOS, 0.6.8)

`native_child_window(label, find, read_ax, read_png)` (macOS only; the method does not exist on Windows or Linux) is for a child process of the same signed app that renders a hidden, offscreen, read-only panel of its own. `find` is as above. `read_ax(pid, window)` returns the root of the live native node tree of the child's own AppKit view, in the `ax` node schema (`id`, `role`, `nativeRole`, `name`, `description`, `identifier`, `enabled`, `secure`, `caps`, `children`, and optionally `value` and `frame`); `read_png(pid, window)` returns a PNG of that same view. The child reads its own view and rasterizes it with AppKit, so the host needs no Accessibility or Screen Recording grant for it, and **nothing falls back to those grants**: a callback that answers nothing or panics, a visible session, or a failed proof returns an error.

The service calls a callback only for an authenticated owner `ax` or `screenshot` request in a hidden session, only after the proof above (positive ids, one window owned by the pid, bundle path, identity and start time), and it repeats the proof around every read. `visible` and `frame` come from the window list. It refuses a tree with a secure or editable node (`set_value`, `insert_text`), a field outside the schema (such as `truncated`), more than 6000 nodes, 40 levels or 4 MiB of text, and an image that is over 8 MiB or not a whole PNG; its errors repeat nothing the child sent. `native_input` is still refused.

**The child is trusted for its content.** Its view must show only non-sensitive controls and text, never an editable or secure field or any data of the user, and both callbacks must read that one view and nothing else. The service cannot verify this and does not mask or redact what the child returns. `native_window_in` is unchanged.

### A hidden window's own PNG (Windows)

`native_window_in_with_hidden_png(label, find, read_png)` (Windows only; the method does not exist on macOS or Linux) registers a never-shown, offscreen window of another process of the same signed app, such as a layered panel that `PrintWindow` cannot capture. `find` is as for `native_window_in`: `(pid, hwnd)`, both positive. `read_png(pid, hwnd)` returns a PNG of that window. In a normal session the registration is exactly `native_window_in` (`ax`, `screenshot` and `native_input` as there); no existing registration changes.

Only in an authenticated hidden owner session, `ax` still reads through UI Automation, `screenshot` asks `read_png` instead of capturing the window, and `native_input` is refused with `bad_request`. Before and after each hidden read the service proves that the process is live with an executable name, path and start time, that it owns that live window, that the window is not visible, and that the window list does not list it twice, for another process or on screen; after the read `find` must name exactly the same pid and handle again with the same process identity, or the result is an error. Before it calls `read_png` the service reads the window's UI Automation tree and refuses a truncated tree (more than 6000 nodes or 40 levels) or any secure or editable (`set_value`, `insert_text`) node. A reader that answers nothing or panics, and an image that is over 8 MiB or not a whole PNG, return an error, and **nothing falls back to `PrintWindow`** or any other screen capture. `visible` and `frame` in `ax` come from the window list, which may not list a never-shown window; they are then `false` and `null`.

**The app is trusted for the image.** Its view must show only non-sensitive, read-only controls, and `read_png` must read that one window. A read-only text control is accepted; the service does not mask or redact the image and cannot check that it matches the tree.

## The owner pass

A small JSON record with a detached signature:

```json
{"apps":["heardright"],"machine_id_sha256":"<64 hex>","not_after":"2026-12-09T00:00:00Z","os_account_sid":"S-1-5-21-...","schema":"rightkit.owner-pass/1"}
```

The signature is ECDSA P-256 over the record's exact bytes, 64 bytes (`r || s`). The private key is made once in the computer's security chip and cannot be copied out; the public half is compiled into this crate (`pass::OWNER_KEYS`).

`pass::verify(record, signature, &machine_facts, app, now)` returns the pass only when all of these hold, and names the first that does not:

| Refusal | Cause |
|---|---|
| `BadSignature` | no owner key signed these bytes |
| `Malformed` | not the schema, an unknown field, no app, a bad machine id or date |
| `OtherMachine` | the record names another computer |
| `OtherAccount` | the record names another OS account |
| `AppNotListed` | the record does not name this app |
| `Expired` | `now` is after `not_after` |

The signature is checked before the record is parsed. The check reads no file, no environment variable and no network, and depends on no RightKit crate.

`pass::machine_facts()` reads this computer's facts and `pass::pass_path()` gives the one fixed place a pass is read from:

| System | Pass folder | Machine id (`machine_id_sha256`) | Account (`os_account_sid`) | Owner key |
|---|---|---|---|---|
| Windows | `%LOCALAPPDATA%\RightKit\owner-pass` | SHA-256 of `MachineGuid` | the account SID | the Dell's TPM key |
| macOS | `~/Library/Application Support/RightKit/owner-pass` | SHA-256 of the hardware UUID text | the decimal user id | the Mac's Secure Enclave key |
| Linux | `~/.config/RightKit/owner-pass` | SHA-256 of `/etc/machine-id` | the decimal user id | the Linux development key (K12) |

The home folder comes from the account database, never from `HOME` or `XDG_*`, so a launcher that gives the app a private home cannot move the pass. Each folder holds `pass.json` (the record) and `pass.sig` (the signature).

### The Linux key (development)

Linux has no security chip to hold a key, so the Linux key is a P-256 key whose private half is given to the QA runner as `RIGHTKIT_OWNER_KEY` (PKCS#8 DER, base64) on the machine or cloud environment that runs QA. Only the runner reads the variable: `rightkit-qa` signs a one-day pass bound to this machine id and user id (`right-ctl-pass mint`, or automatically at an owner-door launch) and starts the app with the variable removed. The app reads no variable of that name, and the check above is the same on all three systems. Without the variable no pass is minted and the door stays shut; a pass copied to another machine or account, an expired pass and a pass signed by any other key are refused by the app itself.

While the Linux build is in development the keys compiled in are **development keys** (ruling K12, bogusyogi/orthic#48), not the owner's: `pass::LINUX_DEVELOPMENT_KEYS`, one per cloud lane that runs Linux journeys. `pass::verify` accepts a pass signed by an `OWNER_KEYS` key or, on Linux, by one of these. Three things keep them off released apps:

- They are compiled in on Linux only, so no Windows or macOS build carries them or trusts them.
- `@rightkit/release` refuses to pack or publish a Linux artifact whose bytes contain any of them, and refuses one that does not contain the owner's real Linux key (`linux-owner-key.json`, which lists the same development keys and whose `owner` is empty until that key exists). Every Linux release is refused until then.
- Before the first Linux release the owner makes the real key, its public half goes in `OWNER_KEYS` and `linux-owner-key.json`, the development keys are removed, and a new `rightkit-control` is published. Cloud runs then need a pass from the owner's key, as K9 says.

A lane adds its development key like this; the private half never leaves its session, and a lane that loses its session adds a new key and removes its old entry:

1. `openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 | openssl pkcs8 -topk8 -nocrypt -outform DER | base64 -w0 > k.b64` (the `pkcs8` step matters: OpenSSL 3.0's `genpkey -outform DER` writes a SEC1 key, which `rightkit-qa` refuses as "not a P-256 PKCS#8 key") in the lane's own session; set `RIGHTKIT_OWNER_KEY="$(cat k.b64)"` for its QA runs.
2. Print the public half with `base64 -d k.b64 | openssl pkey -inform DER -pubout -outform DER | tail -c 65 | od -An -v -tx1 | tr -d ' \n'`, and add it in one pull request: a commented entry in `LINUX_DEVELOPMENT_KEYS` (`src/pass/verify.rs`) and the same hex, with the lane's name, in `packages/release/linux-owner-key.json`. The release test fails if the two lists differ.
3. The keys collected so far ship together in one `rightkit-control` release; the lane re-pins to it.

### Hidden windows on Linux

WebKitGTK lays out, paints and takes input only in a mapped view. When the run asks for `hidden=1` and the app honours it by not showing its window, the owner door maps that window on its first order where no one sees it: at (-32000, -32000), fully transparent, out of the taskbar and pager, refusing focus from the window manager, kept below other windows, and never raised. It tells the window it has toplevel focus, the way the toolkit's focus-in would, so the page takes input without the window taking focus from anything else. A run that does not ask for `hidden` leaves the window to the app.

## Status

The pass check is exercised by the registry consumer `ci/consumers/rightkit-control`. The service was ported from `rightkit-qa`'s embedded control server with `eval`, fixtures, the QA marker and the suite-root override removed; no journey has driven an app through it yet. On macOS `tests/live_window` sends key and pointer orders to a real, hidden WKWebView; it does not go through the owner door, a batch or the Go client. No tests ship in the crate (E2E-TESTING-STANDARD D7).

## Private dev entry point

An app's `<app>-dev` binary calls `admit_dev_entry()` before `builder()` when `right-ctl qa open` started it. That opens the owner door for the session without an owner pass: each order needs the per-run token and must come from the program that opened the session. A shipped app must never call it. The function links the text `RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT`, and `@rightkit/release` refuses to notarize, sign or upload a binary that contains it.
