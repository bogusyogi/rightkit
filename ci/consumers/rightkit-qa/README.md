# rightkit-qa 0.10.30 registry consumer (PK14)

Standalone consumer, outside the workspace, pinning `rightkit-qa =0.10.30` exactly with
`credential-owner` and `in-app-shot`. It exercises run-kind parsing and the scenario capture and
tier rules, `QaConfig::parse` on a committed sample, `Settings` parsing and typed reads, `check`
over a JSON result, the digest, base64 and secret-leak helpers, screenshot argument validation,
and credential owner configuration rejecting a traversal path before any native store access.
Those checks hold in-memory values only and are unchanged. The `control`, `browser`, `android`
and `wv2-*` features are not enabled.

Added for rightkit-control 0.6.5 and rightkit-qa 0.10.26 (bogusyogi/rightkit#2212, orthic#36 26a
and 26b): scenarios that start processes, open windows and write temporary files. Each prints one
`PASS` or `FAIL` line, the run ends with a summary, and any `FAIL` exits non-zero. A scenario that
cannot run says why and fails (`NOT COVERED: ...`); none is skipped.

On Linux the consumer also pins, exactly, rightkit-control =0.6.11, tauri =2.12.5 and x11rb =0.13.2 (the versions the root lock file holds),
and tauri-build =2.7.4 for the generated window context (the script file, tauri.conf.json and ui/).
Windows and macOS take none of them. Linux also takes `rightkit-daemon` 0.9.2, the requirement `rightkit-qa` itself
declares, so that one copy resolves, for the raw owner-door connection of 26a below (`Client` and `Suite` only).

## 26a: the owner door's `storage` order (Linux)

This executable is also the app. Started with `RIGHTKIT_CONSUMER_DOOR_APP=open` or `closed` it is a
real Tauri window (`ui/index.html`) hosting `rightkit_control::builder(..).build()`. The harness
starts it with `rightkit_qa::owner_launch::RunningApp::launch`, the launch an owner-door journey
uses, and reads the page's `localStorage` with `OwnerApp::storage`. The page holds
`settings.panel`, `auth.token` (a secret) and no `onboarding.done`; its marker text says so, and
each scenario checks it first, so a refusal is never an absent value. Only the page's script writes that marker,
so reading it also proves the script ran under the window's content security policy (`tauri.conf.json`).

`OwnerApp::storage` (reached through `RunningApp`) always sends `{"key": <a string>}`, so it cannot send an order
with no key or with a key that is not a string. `src/door.rs` sends those two itself, on a connection of its own
to the app's owner door: `rightkit_daemon::Client` connected as `right-qa` to `OwnerApp::service()` on
`Suite::per_user_default()`, the client, suite and name `OwnerApp` uses, with the run's token (`control::token`)
attached the way `OwnerApp` attaches it. The door's refusal is read as a code and a message and each is compared
exactly, not by substring. The words are those of `rightkit-control` 0.6.5 (`readable_storage_key`): code
`bad_request` with the message `storage needs a non-empty 'key'` for a missing, empty or non-string key, and code
`not_allowed` with the message `'<key>' is not a storage key this app names readable
(Control::readable_storage_keys)` for a key the app did not name, which carries the key's name and never its value.

| Scenario | Fails when |
|---|---|
| `26a-storage-allowed` | the open app (`readable_storage_keys(["settings.panel", "onboarding.done"])`) does not return the page's `settings.panel` value, twice, or answers the named but unset `onboarding.done` with anything but null |
| `26a-storage-refused` | any of `auth.token`, `settings`, `settings.panel.`, `Settings.Panel`, ` settings.panel` and `*` is answered, or refused with a code other than `not_allowed`, or the refusal text carries a value the page holds; or an empty key is not `bad_request` |
| `26a-storage-denied-key-named` | the open app's refusal of `auth.token` is not code `not_allowed` with exactly the message `'auth.token' is not a storage key this app names readable (Control::readable_storage_keys)` (the key by name, no value), sent as a raw order, or `RunningApp::storage` does not give exactly `not_allowed: ` followed by that message |
| `26a-storage-key-missing` | the order `{}` (no key) is answered, or refused with a code other than `bad_request`, or with a message other than exactly `storage needs a non-empty 'key'` |
| `26a-storage-key-numeric` | the order `{"key":3}` is answered, or refused with a code other than `bad_request`, or with a message other than exactly `storage needs a non-empty 'key'`, or the refusal carries a value the page holds |
| `26a-storage-no-readable-keys` | the closed app (no `readable_storage_keys`) answers `settings.panel`, `onboarding.done` or `auth.token`, or refuses with another code, or the refusal carries a value |

## 26b: a real system file and text drop (Linux X11)

The drop target is a child process: this executable started with `--xdnd-target <mode> <dir>`
(`src/xtarget.rs`), a small X11 client of its own written with `x11rb`. It has its own window and
`_NET_WM_PID`, sets `XdndAware` 5 (except in `unaware` mode), answers `XdndPosition` with
`XdndStatus`, reads the dropped data through the `XdndSelection` on `XdndDrop`, writes what it
received into its folder and answers `XdndFinished`. It logs each XDND message it receives and sends
to `events.log` before it answers. The drag source is the crate's: `os_drop::drop_on`, the function
`OwnerApp::drop_files` and `OwnerApp::drop_text` call after they read the page. A bare X11 client has
no owner door, so the consumer calls it directly with the child's pid. XTest moves the real pointer
onto the child's window and XDND 5 runs between the two processes.

Attribution is two independent records of one drop that must agree. The crate's `DropReport` says
which window and pid the drop was offered to (`target_window`, `target_pid`, `target_is_app`), and
that the `XdndStatus` it matched came from that window. The child's own log says which window sent
each `XdndStatus` and `XdndFinished`, to which source window, and how many `XdndPosition` messages it
received. The scenarios require the report's pid to be the child's pid and not this process's, the
report's window to be the window the child created, every `XdndStatus` and the `XdndFinished` in the
child's log to come from that window and go to the one source window, and the child's counts to
equal the crate's.

| Scenario | Fails when |
|---|---|
| `26b-fixture-rule` | `os_drop::fixture_names` accepts no files or a file outside the temp directory, or its refusal names more than the file name |
| `26b-drop-files` | the drop is refused, not completed or not by the child's window and pid; the `text/uri-list` the child received is not byte for byte the CRLF-ended `file://` list of the three fixtures (one name has a space, `%20`, one a number sign, `%23`), or lacks `/tag%233.txt` or holds a raw `#` (checked on the bytes the child wrote down, not on the crate's own encoding); or the child, which reads each listed file and, as a URI parser does, ends a path at a raw `#`, does not read the three fixtures' exact bytes |
| `26b-drop-text` | the child does not receive exactly the dropped text (non-ASCII included) as `UTF8_STRING`, offered with `text/plain`, or the attribution above differs |
| `26b-drop-not-aware` | a drop onto a window with a pid but no `XdndAware` returns a report, or fails for another reason than finding no drop-aware window, or the window received any XDND message or any content |
| `26b-drop-status-withheld` | the target (`withhold` mode: XDND-aware, it logs every `XdndEnter`, `XdndPosition`, `XdndDrop` and `XdndLeave` it receives and answers none) is not reported as reached by its own window and pid, or the report has a `status_received`, an `accepted`, an action, a drop, a finish or a data request, or counts other `XdndPosition` messages than the child logged; or the child's own log, read again after a pause, has an `XdndStatus`, `XdndDrop`, `XdndFinished` or `received` line, or the child wrote a file; or the source does not leave |
| `26b-drop-refused-by-target` | a target that is aware but answers every `XdndStatus` with the accept bit clear gets a drop, a data request or an `XdndFinished`, the source does not leave it, or the report does not carry the refusal |

Three targets do not take a drop, and `os_drop` reports each differently, so each has its own scenario. A window
that is not XDND-aware is never offered the drop: `drop_on` returns an error and nothing is sent
(`26b-drop-not-aware`). An aware target that answers every `XdndStatus` with the accept bit clear gets a report
with `status_received` true and `accepted` false (`26b-drop-refused-by-target`). An aware target that never
answers gets a report with `status_received` false and `accepted` false, no drop, no `XdndFinished` and no data
(`26b-drop-status-withheld`). A report with `accepted` true and `status_received` false does not occur from this
sender: `os_drop` sets both from the one `XdndStatus` (`src/os_drop.rs:557-558` in `rightkit-qa` 0.10.26,
`status_received` first), so the consumer builds no such report and asserts nothing about one. The withheld
scenario prints a `NOTE` line saying so.

On Windows and macOS `26b-drop-unsupported` requires `os_drop::drop_on` to return an error that says
the drop is not built yet and that nothing was dragged, for files and for text. `26a` is reported as
not applicable there: the owner door opens on those systems only for an installed app under an armed
snapshot, which a registry consumer cannot have, and it opens only for an owner pass in any case.

## What the host provides (Linux)

- An X server. If `DISPLAY` is unset or refuses the connection the `26b` scenarios fail with
  `NOT COVERED: no X display`. The gate host provides one with `xvfb-run`, for example
  `xvfb-run -a -s "-screen 0 1280x1024x24" dbus-run-session -- <the consumer binary>`. With both
  `DISPLAY` and `DBUS_SESSION_BUS_ADDRESS` set, `rightkit-qa` uses the caller's display and bus for the
  app; with either missing it starts a private `Xvfb`, `dbus-daemon` and `gnome-keyring-daemon` (host
  packages `xvfb`, `dbus-x11`, `gnome-keyring`).
- An owner pass for the app names this consumer uses (`rkqa-consumer-open`, `rkqa-consumer-closed`).
  `rightkit_qa::pass_mint::ensure_linux_pass` mints a one-day pass in the account's pass folder from
  `RIGHTKIT_OWNER_KEY`, a Linux lane key registered in `rightkit-control` (`LINUX_DEVELOPMENT_KEYS`).
  Without the key or a valid pass the `26a` scenarios fail with `NOT COVERED: no owner pass`. The
  hosted registry-consumer lane (`scripts/ci/registry-consumer.mjs`) runs on Windows and macOS only and
  passes its child no `DISPLAY` and no secret, so these scenarios are for the Linux pre-flight on the
  gate host.
- WebKitGTK 4.1 and GTK 3 runtime libraries, as the `rightkit-control` default features need.
- State written: one temporary folder per scenario group (fixtures, the app's run folder and private
  home, the target's folder), removed afterwards; the owner pass above; no network and no real user
  data. The apps and the drop target are killed when their scenario ends, and the target ends itself
  after two minutes.

## Not covered

The `control` and `embedded` surfaces, `in_app`, `browser`, `android`, run and retention paths on
disk, scenario execution, installed credential owner authentication and store access, the media and
loudness validators, and report writing. Not covered by 26b: a drop onto a WebKitGTK page through
`OwnerApp::drop_files` itself (that adds the page lookup in front of `os_drop::drop_on`), Wayland,
and the Windows and macOS drag sources, which `rightkit-qa` 0.10.26 does not have. Not covered by 26a: a `storage`
order whose key is `null`, a boolean, an array or an object (they meet the same check as the numeric key, but only
`{}` and `{"key":3}` are sent).
This recipe must be revisited if the PK14 public API changes.
Run only by the CI consumer lane.
