# right-stage

Puts the files an app bundles, but does not build, where its build expects them: ffmpeg, ONNX Runtime, fonts, notices.

```bash
go run github.com/bogusyogi/rightkit/right-stage@COMMIT right-stage.json
```

An app calls it from the package step in its `.gate.toml`, before `tauri build`. `right-stage.json`, with paths relative to itself:

- `clear`: folders emptied first, so nothing from an earlier build is packed.
- `files`: each has `to` and either `from` (a file in the repository) or `url` with the download's `sha256`. For a file inside a `.tar.gz`, a zip or a Windows installer (opened with 7-Zip, never run), add `member` and `fileSha256`; for a whole folder of it, `folder`, and `to` is then a folder too. `systems` limits it to `macos`, `windows` or `linux`; `executable` makes it one.
- `lists`: a JSON file naming every other file in its folder with its size and SHA-256, after the `fields` given.

- `helpers`: small Mac apps built from a Swift package (`package`, `product`, `archs`) into `to`, with `info` for their Info.plist, the app's own version from the JSON file `version`, `resources`, a provisioning `profile`, and `appIntents` for a module whose actions Shortcuts should offer. Name each one's place in the app under `bundle.macOS.files` for Tauri, and its entitlements in `right-package.json`.
- `identity`: a Windows package that gives an installed app its own name in Windows Settings: `to` (an .msix), `manifest`, `version`, `assets` (PNG names and files) and `copies`, the folder that gets the same PNGs for the installer. Sign it from the app's installer hook, before the installer packs it: `!system '"$%RIGHT_RELEASE_NODE%" sign "path"' = 0`.

A download that is not the pinned file is refused, with one exception: a zip or tar.gz whose `member` still has its pinned `fileSha256` is taken, and a line says that the site packed it again. A `folder` or an installer gets no such exception. Downloads are kept in the user's cache folder and checked again at every use.

Signing on the Mac changes programs and libraries, so name such a list in `mac.hashLists` of `right-package.json` too.
