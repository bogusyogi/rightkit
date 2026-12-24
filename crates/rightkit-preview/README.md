# rightkit-preview

Embedded preview player for video projects: decoded, composited frames and audio under one clock, the Tauri commands `@rightkit/video-ui` calls, and the check on which files the page may be given.

With feature `tauri`, register the commands in `commands` (`playback_open`, `playback_refresh_finishing`, `playback_close`, `playback_status`, `playback_control`, `playback_frame`, `playback_set_gain`, `media_scope_allow`, `reveal_path`) and call `commands::install` during setup. The host passes a `PreviewConfig`: its bundle and cache folders, the folder it makes projects in, the record file, its question to the person about any other project folder (in its own words) and its `colour.chain` call.

The media tests are ignored by default: they need `runtime/` (ffmpeg, ffprobe, fonts) under `RIGHTKIT_PREVIEW_RESOURCES`, and a GPU.
