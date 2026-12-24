# Changelog

## 0.1.0

- `home::Home`: the engine readers behind a hover card's summary (thread, needs, tasks, devices, voice), trimmed, stale-checked, one fetch at a time. Moved from a host. Not compiled.
- Additive, moved from a host. `plugin_asks::PluginAsks`: the periodic chat plugin pass and the one question per assistant that needs approval. Not compiled or run.

- Threshold, reset and limit detection over usage meters.
- New modules `queue` (one card at a time, held while hovered or paused), `toasts` (no repeat within five minutes), `levels` (what was already announced, and drive level rises) and `sessions` (busy, finished and waiting Claude Code and Codex sessions, read from their files), from Prana. Adds `serde_json`. Not compiled.
