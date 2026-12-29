# rightkit-mpv

mpv as a supervised helper process, driven over a private per-launch JSON IPC channel with a typed command set.
The host supplies the verified mpv binary (`find_mpv`), the window title and any extra flags, and receives one
`PlayerState` per visible change. Sources are limited to `https`, `http://127.0.0.1:<port>` and existing local files.

On Windows, `surface::{create_child, place, destroy}` makes and manages the child window passed to mpv as `--wid`.
They act only on windows `create_child` made, on the thread that owns them.
Keys and clicks in mpv's window pause and seek; the others the host needs are reported in `PlayerState::input`.
Subtitle controls (`AddSubtitle`, `SubtitleDelay`, `SubtitleScale`, `SubtitlePos`, `SubtitleStyle`) keep the same typed IPC boundary and source validation, and `PlayerState::sub_delay` reports the active subtitle timing offset. Call `AddSubtitle` off the UI thread for remote `https://` URLs; under mpv's defaults, ASS subtitles keep their own styling.
