# rightkit-qa-host

Dev-only. An app's unpublished `<app>-dev` crate implements `QaApp`, calls `enter::<App>()` first in `main`, and starts the app library with the result. A dev program that runs only inside a session calls `run_session::<App, _>(hold, app)` instead: a plain start is refused, and what `hold` takes is kept while `app` runs. Never add it to a shipped crate: `@rightkit/release` refuses a binary that contains it.

- `right-ctl qa open` starts the dev program with `--qa-session`. It refuses while the shipped app or one of its helpers runs, or while an earlier session is not restored, or while the app's `ready` refuses. Only a new session asks `ready`; the guard and the restore do not.
- The original data is set aside unopened and moved back when the app ends. `right-ctl qa close` reports the result.
- `right-ctl qa restart` ends the app and starts it again on the same session data (`--qa-restart`, then `--qa-session-again`). The first session's guard stays: it waits up to 60 seconds for the new app, takes it over before the app opens the data, and restores when the last app ends. If no app comes, it restores then.
- Owner commands: `--qa-restore-now` puts the earlier data back and keeps the present data beside it; `--qa-keep-now` keeps the present data.
- Not covered: files outside the data roots, preferences and credentials outside them, and effects on other computers (sync, mail, licences).

An isolated dev entry, whose copy of the app has its own data folder and key store, uses `isolated` instead of `QaApp`: `restore_answer` for `--qa-restore`, `run_folder` for one tester folder per run, `or_exit` when its identity cannot be taken, and `admit_or_exit` before it starts the app.

Design: `docs/design/SUITE-QA-ARCHITECTURE.md`.
