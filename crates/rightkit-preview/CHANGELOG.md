# Changelog

## 0.1.0 (unpublished)

- New crate, moved from CutRight's desktop shell: the preview session, its frame prefetch and audio, the `playback_*`, `media_scope_allow` and `reveal_path` commands and the `rightkit-playback` host. Command names, payloads and the frame layout are unchanged. Not compiled.
- Security fix: the page could grant itself any path, recursively, to the asset protocol, reveal and playback. A path is now granted only when the person picked or dropped it (or it is app data), or it lies in a project folder that was given before or was made where nothing else was. A project initialised over existing files must be picked once through the folder dialog before it opens again.
- Security fix: `playback_open` took a tools folder from the page, which chose the title font, and any media file. It takes no tools folder now, and a file must pass the same check as a grant.
- Fix: closing a replaced session deleted the title files of the session that replaced it.
