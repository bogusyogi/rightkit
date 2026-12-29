# rightkit-qa 0.10.30 registry consumer (PK14)

Standalone consumer, outside the workspace, pinning `rightkit-qa =0.10.30` exactly with
`credential-owner` and `in-app-shot`. It exercises run-kind parsing and the scenario capture and
tier rules, `QaConfig::parse` on a committed sample, `Settings` parsing and typed reads, `check`
over a JSON result, the digest, base64 and secret-leak helpers, and screenshot argument validation.
Those checks hold in-memory values only and are unchanged. The `control`, `browser`, `android`
and `wv2-*` features are not enabled.

The Linux X11 drop scenarios start processes and write temporary files. Each
prints a PASS or FAIL line and any failure exits non-zero.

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
the drop is not built yet and that nothing was dragged, for files and for text.


## What the host provides (Linux)

- An X server. If `DISPLAY` is unset or refuses the connection the `26b` scenarios fail with
  `NOT COVERED: no X display`. The gate host can provide one with `xvfb-run`, for example
  `xvfb-run -a -s "-screen 0 1280x1024x24" dbus-run-session -- <the consumer binary>`.
- State written: one temporary folder per scenario group (fixtures, the app's run folder and private
  home, the target's folder), removed afterwards; no network and no real user
  data. The apps and the drop target are killed when their scenario ends, and the target ends itself
  after two minutes.

## Not covered

The `control` and `embedded` surfaces, `in_app`, `browser`, `android`, run and retention paths on
disk, scenario execution, installed credential owner authentication and store access, the media and
loudness validators, and report writing. Not covered by 26b: a drop onto a WebKitGTK page through
`OwnerApp::drop_files` itself (that adds the page lookup in front of `os_drop::drop_on`), Wayland,
and the Windows and macOS drag sources, which `rightkit-qa` 0.10.26 does not have.
This recipe must be revisited if the PK14 public API changes.
Run only by the CI consumer lane.
