# Changelog

## 0.1.4

- Windows: use the shared RightKit Windows SDK 0.62 feature inventory, preserving the crate’s API and platform activation.

## 0.1.3
- Add `restore_any_blocking(reason, timeout) -> bool`: `restore_any` that waits, up to `timeout`, until the worker has processed the restore and every command queued before it. The quit path calls it so players paused for a recording are resumed before the process exits (HeardRight #357). `restore_any` is unchanged. Additive.

## 0.1.2
- Add `mac::NOW_PLAYING_PROBE_JXA` and `mac::MacBackend::embedded()`: the now-playing probe built in and run with `osascript -l JavaScript -e`, so a host need not bundle a script. `MacBackend::new` is unchanged. Additive.

## 0.1.1
- Add the macOS backend `mac::MacBackend` (moved from HeardRight `media_control_mac.rs`). The probe script path is a host input; diagnostics go through the crate's event sink.

## 0.1.0

- First release. Lifecycle, worker and Windows backend extracted from HeardRight `tauri-app-next/src-tauri/src/media_control*` (2026-11-19).
- Diagnostics go to a host-installed `EventSink`.
- `Backend` is public; `install_backend` lets a host supply a backend where none is built in.
