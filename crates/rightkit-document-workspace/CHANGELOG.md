# Changelog

## 0.5.3

- Faster: `explorer_list_dir` resolves only links. Every other entry takes its path and metadata from the folder read, so a folder of 1,700 entries no longer costs two or more disk calls per entry.

## 0.5.2

- Requires `rightkit-pdf` 0.5.0, which is split into `rightkit-pdf-core`. (bogusyogi/rightkit#2960)

## 0.5.1

- Fixed `folder_search` to stream match spans directly without accumulating full-line match vectors, stopping at the remaining budget plus one lookahead and checking cancellation periodically within a line.
- Fixed `folder_search::window` to enforce the `MAX_SHOWN_CHARS` (240) cap strictly by shrinking leading context first and clipping highlight offsets to the displayed slice.

## 0.5.0

- Breaking: needs `rightkit-tauri-shell` 0.10 and tauri 2.13. No other change. An app that patches `tauri-runtime-wry` moves that pin to `trw-2.14.0-rk1` in the same change.

## 0.4.2

- Fixed, **not compiled or tested**: a PDF over 150 MiB saves, and a save over the source is refused when another program changed it during the write. Needs the new `rightkit-docs` `write_pdf_bytes`.
- Fixed: a PDF the page names that the host does not grant, or cannot resolve, is refused as `file_not_readable`, not as malformed content. Not compiled.
- Fixed: a save whose write-target record fails logs a content-free line instead of dropping the error. Not compiled.
- Fixed: a legacy settings value that is not a JSON object is reported instead of being dropped without a word; everything else is imported. Not compiled.
- Fixed: a Markdown folder index skips an unreadable subfolder instead of failing the whole index. Not compiled.
- Fixed: Markdown resource inspection reads at most 16 MiB of text per call. Not compiled.
- Fixed: saving view state keeps the recent list at 200 rows, and a view-state read failure no longer logs the document path. Not compiled.
- Fixed: unwatching an explorer folder by the path the renderer passed stops its watch. Not compiled.
- **Breaking:** the site-root, relative-file, revoke and file-watch commands run off the interface thread, so a slow disk no longer freezes the window; their JavaScript calls are unchanged. Not compiled.
- **Breaking:** toggle_pin and record_recent no longer declare the unused format argument; JavaScript calls that still send it are unaffected. Not compiled.
- Requires `rightkit-pdf` 0.4.0. Not compiled.

## 0.4.1

- Additive, moved from a host, not compiled: `tauri_host::document_stream` (the ranged document stream under the size limits opening uses), `tauri_host::open_service` (the app's local `open` service, not started by a hidden launch) and `tauri_host::menu` (ids, key equivalents, click routing and `set_native_menu_state` of the macOS menu bar). Feature `tauri-host` now brings `rightkit-agent-tools` and `rightkit-daemon`.
- Additive: the package has a `links` key and publishes its command names to a dependent's build script, for `rightkit_build_script::acl`.
- **Breaking** (`tauri-host`): `DocumentHost` no longer takes `home_isolated` (a `home` of `None` is isolated) or `asset_policy` (the package owns it).
- Additive, moved from a host, not compiled: `settings::BRIDGE_KEYS` and `settings::BRIDGE_SCHEMA_VERSION`, the schema of the native settings document, beside the `@rightkit/document-core` renderer defaults it must match.

## 0.4.0

- Added: `document_io::write_document_payload_checked` and `DocumentBackend::write_bytes_checked` / `write_raw_bytes_checked` (with defaults) let a binary save carry the source digest and end in `WorkspaceError::WriteConflict` when the file changed outside. Needs `rightkit-docs` 0.1.9. A write by another program between the last check and the replace is still possible. Not compiled.
- Fixed: a Word or image save could replace a file another program had changed since it was opened. `read_document` returns the SHA-256 of a Word document or image, `write_document_base64` takes it in both request forms (header `x-rk-source-sha256`, JSON field `expectedSourceSha256`) and answers the digest of what it wrote; a changed file ends in `write_conflict` and stays as it is. `file_fingerprint` returns the digest when asked with `digest: true`. PDF saves keep their own check in the two-phase save.
- **Breaking**: `document_io::parse_write_request` returns a `WriteRequest` and asks for headers more than once; `file_fingerprint` takes `digest`; `FileFingerprint` has `source_sha256`.
- Feature `tauri-host`: module `tauri_host` with the Tauri commands, `PathBroker` adapter, `file-changed` and `explorer:changed` watchers, dialogs, PDF, OCR and HTML-preview commands, moved from an app. The app passes one `DocumentHost` to `tauri_host::manage`. The default build is unchanged.
- **Breaking**, security: the explorer refuses a network folder the user has not opened anything in, before the disk is asked. On Windows, looking at `\\server\share` contacts that server and can send it the user's login. A network folder passes at or above a granted file, at or below a pinned folder, or in the user's own home, Desktop, Documents, Downloads and OneDrive folders. Local folders and mapped drives work as before.
  - `explorer_list_dir`, `explorer_watch_dir`, `explorer_unwatch_dir`, `explorer_reveal` and `explorer_open_file` take the app's `&Db`, and all but `explorer_open_file` (which had it) newly take its `&dyn PathGrants`.
  - `run_folder_search` takes `&Db`, and judges its root the same way.
  - `toggle_pin_dir` pins a network folder only if it already passes; unpinning a stored pin goes by its text.
  - `authorize_existing_for_read` and `remote_images` refuse a network path that is not granted before the disk is asked.
  - `PathGrants` gains `granted_at_or_above_by_text`, without a default. A host on `rightkit-tauri-shell` 0.8.23 returns `PathBroker::granted_at_or_above_by_text(path)`.
- Security: a link or junction in a local folder that leads to a network place is read, not followed, unless that place is open. The explorer lists it as `other`; opening, revealing, pinning, searching or reading through it is refused, as are linked documents, sibling images and an assets folder behind such a link.
- Security: a pin on which a link now leads to another computer is left out, not looked at.
- Security: the same holds for a page's assets, links and site root, for editing a picture outside the app and for showing a file in its folder; the check is `rightkit-tauri-shell`'s. The Markdown index asks the listing, not the disk, whether an entry is a folder.
- **Breaking**, security: `open_linked_document` without a source document refuses a network path by its text. The user opens such a file with the app's own dialog.
- Fixed: `run_folder_search` finds its folder itself. It asked the host for a file, and a host on `rightkit-tauri-shell` refuses a folder there, so every search ended in an error.
- Fixed: a search hit on a mapped drive is spelled with the drive, so it can be opened; a missing folder is `FileNotFound` in every system language.
- Security: `\\?\::{GUID}` is judged as a device path, not as a drive.
- Security: `open_linked_document` with a source document judges a network path by its text, before the disk is asked: the source must be granted and the target must lie below its site root. On Windows, looking at such a path contacts that server.
- `inline_assets`: capped reads of images, styles and scripts for an inlined page; scripts need their own consent.
- `remote_images` (feature `remote-images`): fetches a remote image only after consent for that document.
- `index_consented_markdown_folder`: a Markdown folder is indexed only after consent.
- Linked-document policy, `parse_write_request`, `FolderSearches`, `FileWatchState`, `ExplorerWatchState`, explorer record rules and `legacy_import`, moved from an app.
- Feature `docs-backend`: `DocsBackend`, the document backend over `rightkit-docs`.

## 0.3.3
- Added `image_external::edit`: opens an authorized picture in Paint on Windows, or in the default program, and refuses any other file.

## 0.3.2

- Fixed: on macOS an app that decodes TIFF or HEIC pictures did not link.

## 0.3.1

- Added `folder_search`: bounded, cancellable text search (plain or pattern) through every readable text file under a folder.
- Added `image_commands`: TIFF and HEIC decoding through the system decoder, screen-size decoding of very large pictures, and read-only photo details with location as a separate request.

## 0.3.0

- Changed (breaking): listing a folder grants nothing. `explorer_list_dir` no longer takes `PathGrants`, and every entry carries its bare canonical path.
- Added: `explorer_open_file` grants read access to one supported file when the user opens it. A host registers it as a command; `@rightkit/document-workspace` 0.3.0 calls it before it opens a listed file.

## 0.2.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.8. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-app-settings` 0.3 -> 0.4. 0.1.4 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.4 in place (#1572). No source change in this crate since 0.1.4.

## 0.1.4 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.3

- Added `SettingsStore::in_app_folder(app_folder, namespace)`: the store opens `settings.json` and `explorer.json` directly in the app's own data folder (rightkit-fs `AppDirs::data`), so a host needs no parent-folder resolver (viewright#57). `new(data_dir, namespace)` is unchanged and opens the same files under `<data_dir>/<namespace>/`. Additive.

## 0.1.2 — 2026-11-03

- Declared `markdown_index` (it shipped in 0.1.1 as a file but was never a `pub mod`, so no host could import it).

## 0.1.1

- Added the viewer command bodies (library, document IO, explorer, markdown resources, settings) behind `PathGrants`, `DocumentBackend` and `WorkspaceWatcher`, returning `WorkspaceError`. Additive.

## 0.1.0 (unreleased)

- First RightKit release, moved from ViewRight (src-tauri persistence.rs, migrations/0001_init.sql).
- `markdown_index::index_markdown_folder` (the body of the `index_markdown_folder` command; consent and path grants stay with the caller) and `WorkspaceError`. Moved from ViewRight (commands/markdown_index.rs).
