# Changelog

## Unreleased

- Fixed: `task_results` asks for the running task's status after the event stream reports lost events, so its card comes down and its result is told when it ended among them.

## 0.1.0

- Changed, moved from a host, not compiled: `hub_alerts::HubAlerts::take` takes the notification and alert-kind settings, and `levels::drop_hub_owned_warnings` takes the hub check setting and whether the hub runs.
- Moved from a host, not compiled: `notice::Kind::always_delivered` and `notice::Raised::card` with `RaisedCard` and `Says`.
- `plugin_asks`: `run_answer` runs the allow or decline command and reads the state it answers with; `PluginAsks::watch` takes the delay before the first pass. Moved from a host, with tests of both and of the order of the questions. Not compiled or run.
- Additive, moved from a host, not compiled: `hub_alerts::HubAlerts` (alerts a service raises by id, shown once), `notice::Kind::{about_provider, tree_mark}`, `session_watch::Ended::kind` and `SessionWatch::lit`.
- Additive, moved from a host, not compiled: `notice` (`Kind` with its names, seconds, sounds, press and focus rules; `AskSlot`, `Chime`, `SoundSwitch`, `Press`, `Raised` and `raised`), `sessions::claude_session_dirs` and `codex_sessions_dir` (also the default of `SessionHost::codex_sessions_dir`), and `levels::drop_hub_owned_warnings`. Adds rightkit-env.
- `center::Notices::close_ask`: an ask slot is emptied only by the source whose card it holds. Not compiled.
- Additive, moved from a host, not compiled: `center` (ask slots ahead of the card queue, toast and sound routing), `session_watch` (the threads that run the session scanners), `task_results` (follows task events and reads how each ended), `levels::FileLevels` and `drive_rises`, `Watcher::observe_kept`, `toasts::RecentIds` and `plain`. Adds rightkit-daemon, -file-watch, -fs, -time and -wait.

- `home::Home`: the engine readers behind a hover card's summary (thread, needs, tasks, devices, voice), trimmed, stale-checked, one fetch at a time. Moved from a host. Not compiled.
- Additive, moved from a host. `plugin_asks::PluginAsks`: the periodic chat plugin pass and the one question per assistant that needs approval. Not compiled or run.

- Threshold, reset and limit detection over usage meters.
- New modules `queue` (one card at a time, held while hovered or paused), `toasts` (no repeat within five minutes), `levels` (what was already announced, and drive level rises) and `sessions` (busy, finished and waiting Claude Code and Codex sessions, read from their files), from Prana. Adds `serde_json`. Not compiled.
