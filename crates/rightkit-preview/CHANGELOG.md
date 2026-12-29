# Changelog

## 0.1.0 (unpublished)

- Fix: track admission generations in `prefetch::FrameQueue` and retire every popped frame through an RAII guard (including cache hits), preventing stale in-flight markers and cross-seek interference.

- A refresh no longer replaces a session opened while it was rebuilding the earlier one. Not compiled.
- **Fixed:** closing, querying and controlling the preview could freeze the window: those three commands ran on the main thread. They are async now, so two sent without awaiting may run in either order. Not compiled. (RightKit audit r12 V7)

- A `playback_open` overtaken by a later open or close drops its session instead of replacing the newer one. `Playback::open` takes the number `Playback::ticket` gave. Not compiled.
- No trace line per frame on stderr any more (moved from CutRight, `claude/audit2-fix` 2cf94ff). Error lines stay.

- New crate, moved from CutRight's desktop shell: the preview session, its frame prefetch and audio, the `playback_*`, `media_scope_allow` and `reveal_path` commands and the `rightkit-playback` host. Command names, payloads and the frame layout are unchanged. Not compiled.
- Security fix: the page could grant itself any path, recursively, to the asset protocol, reveal and playback. A path is now granted only when the person picked or dropped it (or it is app data), or it lies in a project folder under the app's projects folder or one the person said yes to. Any other project folder is asked about once, in a dialog the app words and the page cannot answer. Nothing in a project file admits its folder. `playback_open` and `playback_refresh_finishing` need the same right.
- Security fix: `playback_open` took a tools folder from the page, which chose the title font. It takes none now.
- Fix: closing a replaced session deleted the title files of the session that replaced it.
