# Changelog
## Unreleased
- First run: with `RIGHTKIT_QA_FIRST_RUN=<new folder>` the session creates that folder and a credential scope and calls the new `QaApp::use_throwaway_data` instead of `use_production_data`. The default refuses. Data roots must answer inside the folder. No snapshot, guard or restore; the close deletes only that folder, and keeps it in doubt. No restart.

## 0.1.1

- `right-ctl qa restart` support: `--qa-restart` asks the restore guard to wait for the next app, and `--qa-session-again` starts it on the same session data with no new snapshot. The same guard follows every app of a session and restores after the last one, or after 60 seconds when none comes.
- Add `app_data::{data_roots_with_webview, stored_data_key}` and, with feature `history`, `app_data::newest_delivery`: the data roots per system, the key read and the newest dictation of a transcript history. Moved from an app.

- `QaApp::ready`, defaulting to `Ok(())`: asked once when a new session starts, immediately before the instance is held for it. An app moves its usable-data check there from `hold_single_instance`. The guard and the restore never ask it, so a recovery is not blocked.
- Add `isolated::{restore_answer, RESTORE_ARG, RESTORE_ANSWER}`: the `--qa-restore` answer of a dev entry whose copy of the app has its own data folder and key store. Moved from an app.

## 0.1.0

- First version, moved from HeardRight's dev entry point (rightkit#2472): `QaApp`, `enter` and `Launch`. A session copies the app's data folders, sets the originals aside, runs on the copy, and a guard process outside the app's process tree moves the originals back when the app ends, also after a forced kill. The session's copy is deleted unless it holds newer work.
