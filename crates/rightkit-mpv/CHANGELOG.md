# Changelog

## 0.2.0

- `libmpv` feature: `EmbeddedMpv` runs mpv inside the app through a libmpv loaded at run time, with the same typed
  controls, source checks and state as the helper.
- `surface` also builds on macOS with that feature: an OpenGL view over the window's content, clicks falling through.
- The helper backend is unchanged.

## 0.1.0

- mpv helper (launch policy, typed controls, state reducer) and the Windows video child window, from an app.
- A loopback URL must name exactly `127.0.0.1:<port>`; userinfo and other hosts after the prefix are refused.
- `surface::place` and `surface::destroy` refuse windows that `surface::create_child` did not make.
- Lines from mpv are limited to 8 MiB; a longer one is dropped.
- A `load` that cannot reach the helper ends in the `helper_exited` error state, not in loading.
- So does a `load` accepted while the helper was exiting, when a slow `on_state` delayed the end of the channel.
- `--load-unsafe-playlists` is refused as an extra flag.
- Written, not compiled.
- Keys and clicks in the picture pause and seek; those the host has to act on arrive as `PlayerState::input` with `input_count`. An embedded picture has none of mpv's default bindings.
- `Control::KeepAbove`, `Control::FullScreen` and the file's chapters (`PlayerState::chapters`). Not compiled.
