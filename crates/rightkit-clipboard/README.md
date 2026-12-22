# rightkit-clipboard

Rich clipboard without Tauri (rightkit#956): text, HTML, PNG image, file lists and app-defined formats in one transaction.

- macOS: `NSPasteboard` (one primary item with every representation, plus one item per file). `Board::Named` targets a private pasteboard that never touches what the person copied; `Apple CFPasteboard ...` names are refused.
- Windows: the Win32 clipboard (`CF_UNICODETEXT`, `HTML Format`, `PNG`, `CF_HDROP`) with a message-only owner window for writes. No private clipboard: a named board is rejected.
- `read`, `read_with`, `write`, `formats`, `platform_snapshot` (files, a bitmap, text, with the AppleScript and `CF_DIB` fallbacks), `dib_to_bmp`, `purge_stale`, `clipboard_temp_dir`.

`rightkit-tauri-shell` keeps the typed `take_item` contract (it grants files through its path broker) over this crate and re-exports it as `rightkit_tauri_shell::clipboard`.

Concealed copies (`write_concealed`, `ConcealedGuard`) are advisory: clipboard histories and cloud sync that honour the markers skip the value, but same-user processes can still read it while it is present. `clear_if_matches` is a bounded conditional clear (RP-C87). Windows reads and clears under one clipboard open. macOS best-effort: it re-checks the pasteboard `changeCount` immediately before clearing, but `NSPasteboard` has no atomic compare-and-clear, so another application can still write between that check and the clear and have its content cleared. Do not rely on a strict never-overwrite guarantee on macOS.

`copy_secret` (0.1.2) writes a concealed value and starts a timer that clears it after 5 seconds to 10 minutes, but only if the clipboard still holds that value. `SecretCopy::clear_now` clears early and dropping the handle does not cancel the timer. `on_exit` clears a pending secret at once. Linux has no clipboard backend here, so `copy_secret` returns the "not implemented" error there.

## Limits

- Clipboard managers that ignore the concealed/transient marks keep the value in their history.
- A program that reads the clipboard at once, or at any point before the clear, gets the value. The timer does not stop reads.
- Cloud clipboard: the value can reach other devices unless the OS honours the cloud-exclusion mark.

Not published before 0.1.1 (0.1.0 was unreleased).
