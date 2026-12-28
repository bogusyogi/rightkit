# right-stage

Puts the files an app bundles, but does not build, where its build expects them: ffmpeg, ONNX Runtime, fonts, notices.

```bash
go run github.com/bogusyogi/rightkit/right-stage@COMMIT right-stage.json
```

An app calls it from the package step in its `.gate.toml`, before `tauri build`. `right-stage.json`, with paths relative to itself:

- `clear`: folders emptied first, so nothing from an earlier build is packed.
- `files`: each has `to` and either `from` (a file in the repository) or `url` with the download's `sha256`. For a file inside a `.tar.gz` or zip, add `member` and `fileSha256`. `systems` limits it to `macos`, `windows` or `linux`; `executable` makes it one.
- `lists`: a JSON file naming every other file in its folder with its size and SHA-256, after the `fields` given.

A download that is not the pinned file is refused. Downloads are kept in the user's cache folder and checked again at every use.

Signing on the Mac changes programs and libraries, so name such a list in `mac.hashLists` of `right-package.json` too.
