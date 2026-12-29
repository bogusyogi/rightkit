# rightkit-qa-host

Dev-only. An app's unpublished `<app>-dev` crate implements `QaApp`, calls `enter::<App>()` first in `main`, and starts the app library with the result. A dev program that runs only inside a session calls `run_session::<App, _>(hold, app)` instead: a plain start is refused, and what `hold` takes is kept while `app` runs. Never add it to a shipped crate: `@rightkit/release` refuses a binary that contains it.

- `right-ctl qa open` starts the dev program with `--qa-session`. It refuses while the shipped app or one of its helpers runs, or while an earlier session is not restored, or while the app's `ready` refuses. Only a new session asks `ready`; the guard and the restore do not.
- The original data is set aside unopened and moved back when the app ends. `right-ctl qa close` reports the result.
- `right-ctl qa restart` ends the app and starts it again on the same session data (`--qa-restart`, then `--qa-session-again`). The first session's guard stays: it waits up to 60 seconds for the new app, takes it over before the app opens the data, and restores when the last app ends. If no app comes, it restores then.
- Owner commands: `--qa-restore-now` puts the earlier data back and keeps the present data beside it; `--qa-keep-now` keeps the present data.
- Not covered: files outside the data roots, preferences and credentials outside them, and effects on other computers (sync, mail, licences).

An isolated dev entry, whose copy of the app has its own data folder and key store, uses `isolated` instead of `QaApp`: `restore_answer` for `--qa-restore`, `run_folder` for one tester folder per run, `or_exit` when its identity cannot be taken, and `admit_or_exit` before it starts the app.

## Moving an app

1. Take out of the shipped crate: `rightkit-control`, `rightkit-qa`, a `qa-native` feature and the code behind them. An app that agents command in its shipped form serves those commands with `rightkit-agent-tools`.
2. Add an unpublished `<app>-dev` crate that depends on the app's library and on this one, as `desktop-app-template/crates/dev` does. What QA needs from the app goes into its `QaApp`, not into the app.
3. Drive it from Go: `rightctl.NewSuite` with `suite.Run` in `TestMain`, one `suite.Session` for each test and `BaselineVerified` after a reset that was read back.
4. In `journeys.toml` name the app and `right-ctl` under `[programs]`, and give each desktop journey `surface = "dev"`, a `batch` and a `reset`.
5. Delete `rightkit-qa.toml`, owner passes and the old runners once the same journeys pass here. To run them: `docs/RUNNING-JOURNEYS.md`.

Design: `docs/design/SUITE-QA-ARCHITECTURE.md`.
