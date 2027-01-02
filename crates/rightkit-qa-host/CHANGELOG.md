# Changelog

## Unreleased

- Breaking: `enter` and `run_session` refuse `--qa-session` and its restarts before the app's data is looked at. They ran on a copy of the owner's data, which QA may not read (Adrian, 2 January 2027). Give the dev entry its own folder with `isolated`. `--qa-restore`, `--qa-restore-now` and `--qa-keep-now` still finish a session that an earlier version left open.

## 0.4.9

- Fixed (macOS 27): the tooltip of a hovered control showed on the screen in a hidden session again. macOS 27 shows it by another route, so its window is never ordered in now, which holds for every route.

## 0.4.8

- Fixed (macOS): the tooltip of a hovered control still showed in about half of the hidden sessions. AppKit no longer shows any there.
- Fixed: a line break in typed text is the Return key. On Windows it was dropped, so two lines typed into a text area became one.

## 0.4.7

- Fixed (macOS): the tooltip of a hovered control showed on the screen in a hidden session, as a window of its own.
- Fixed (macOS): Cmd+A, C, X and V work with the caret in a frame of the page's own origin too.
- Changed (macOS): a refused chord has a code of its own, `clipboard_consent` or `chord_unseen`, which a tester may show.

## 0.4.6

- Fixed (macOS): Cmd+A, C, X and V did nothing in a hidden app, which has no key window for the Edit menu. The page gets the chord first; if no listener takes it, the web view does the edit.
- New (macOS): a `key` order with Cmd+C or Cmd+X is refused with `clipboard_consent` unless it says `"clipboard": true`, because it replaces what the person at the computer has copied.

## 0.4.5

- New: `timing` lists `longFrames`, the frames that kept the page from reacting, each with the scripts that took the time (function, file name, forced layout). The first call starts the record. Chromium only; elsewhere the list is empty.

## 0.4.4

- New, Windows: `native_panel` registers a panel the app paints itself. In a hidden session `native_input` moves the pointer on it, clicks it and leaves it, with `target: {across, down}` as parts of its size. HeardRight's test script did this on its own. The panel must answer posted pointer messages while hidden, as `offscreen-qa` in rightkit-overlay-win makes it do.

## 0.4.3

- New: `QaApp::LEFT_OUT` names folders of a data root that a session does not copy. Every open copied and hashed the whole root; HeardRight's 1.8 GB of saved recordings made an open take over 70 s. The originals stay in the held data and come back with it.

## 0.4.2

- Fixed: on a Mac a hidden session took the front as it started, and the keyboard from the person at the computer, unless the app's dev entry turned that off itself. `attach_in_owner_session` does it now, and the new `attach` for an entry that runs only as an admitted session. `build` cannot do it and is deprecated, which Gate refuses in an app: move to one of the two.

## 0.4.1

- Fixed: a session that creates a missing data folder now leaves it absent again. Recovery saves the new data outside any new parents, keeps unrelated files in place & remembers normal app use during a restart.
- Fixed: recovery now compares each session copy with its own work timestamp. A webview with no history no longer keeps an unchanged copy of the whole app.
- Fixed: an admitted private session hosts its doors under the suite folder its launch file names. It used the user's own folder and met the installed app. Pair with right-ctl from rightkit-agent-tools 0.5.2. A shipped app, and any session without such a folder, still uses the user's own.
- New: `session_suite()` is that folder. Hand it to the app's engine and its clients; `isolated_engine` refuses an admitted session without one, so such a session never runs and never reports itself isolated.

## 0.4.0

- Own private session admission, owner verification, native controls and live-window tests.

## 0.3.0

- The dev entry distinguishes a restored snapshot, data explicitly kept, pending recovery and an isolated copy. An isolated copy never claims to have restored owner data. Pair this host with right-ctl from rightkit-agent-tools 0.5.0 and a tester that compares the owner roots.

## 0.2.0

- Breaking: needs `rightkit-control` 0.7 and tauri 2.13; `OwnerSession` is the type of that version. An app that patches `tauri-runtime-wry` moves that pin to `trw-2.14.0-rk1` in the same change.

## 0.1.5

- Fix: the restore guard writes why it failed before it releases its lock. `qa close` could read "the restore guard stopped ()", with no reason.

## 0.1.4

- Fix: on Windows the restore waits up to 60 seconds, not 5, for exiting WebView2 processes to release the app's folder. A restore that gave up left the session's data in place of the owner's until `--qa-restore-now`.

## 0.1.3
- Fix: retry `move_folder` briefly on Windows when exiting WebView2 child processes return `ERROR_ACCESS_DENIED` (5) or `ERROR_SHARING_VIOLATION` (32) during QA data restore.

## 0.1.2
- Add `app_data::data_roots_with_roaming`, for an app that also keeps data in the Windows Roaming profile. Moved from an app. Not compiled.
- Add `isolated::{run_folder, or_exit, admit_or_exit}` for a dev entry whose copy of the app is isolated: the per-run tester folder under the app's tester root (the app passes the root, its variable's name and the value it read), and the admit-or-exit of its launch. Moved from an app. Not compiled.
- Written, not compiled. Add `run_session`: the `main` of a dev program that runs only inside a session. It points the app at its data, refuses a plain start and keeps the app's own hold (an earlier version's instance name) until the app ends. Moved from an app.

## 0.1.1

- Fix: a read-only file in the app's data no longer fails the snapshot with permission denied, and on Windows a copy that holds read-only files can be deleted.
- Fix: on Windows a copy of a read-only file was reported as snapshotted without being flushed. Its read-only attribute is now cleared for the flush and put back, on the copy only, and a copy that cannot be flushed fails the snapshot.
- `right-ctl qa restart` support: `--qa-restart` asks the restore guard to wait for the next app, and `--qa-session-again` starts it on the same session data with no new snapshot. The same guard follows every app of a session and restores after the last one, or after 60 seconds when none comes.
- Add `app_data::{data_roots_with_webview, stored_data_key}` and, with feature `history`, `app_data::newest_delivery`: the data roots per system, the key read and the newest dictation of a transcript history. Moved from an app.

- `QaApp::ready`, defaulting to `Ok(())`: asked once when a new session starts, immediately before the instance is held for it. An app moves its usable-data check there from `hold_single_instance`. The guard and the restore never ask it, so a recovery is not blocked.
- Add `app_data::{webview_root, created, newest_change}`: the webview's folder for an app whose data root does not lie beside it, creating missing data roots, and the newest change of an app that keeps its work in files. Moved from an app.
- Add `isolated::{restore_answer, RESTORE_ARG, RESTORE_ANSWER}`: the `--qa-restore` answer of a dev entry whose copy of the app has its own data folder and key store. Moved from an app.

## 0.1.0

- First version, moved from HeardRight's dev entry point (rightkit#2472): `QaApp`, `enter` and `Launch`. A session copies the app's data folders, sets the originals aside, runs on the copy, and a guard process outside the app's process tree moves the originals back when the app ends, also after a forced kill. The session's copy is deleted unless it holds newer work.
