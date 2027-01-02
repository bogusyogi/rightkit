# Changelog

## 0.4.5

- Fixed: printing a PDF on Windows no longer freezes the app. Page pictures go to the print window as short addresses, not as tens of megabytes of text through the window thread.

## 0.4.4

- Added: the diagnostic event name `ui:blocked`.

## 0.4.3

- Changed: `.cmd` and `.bat` are not document formats any more. Windows runs them on double-click, and an app that registers this table took that over.

## 0.4.2

- Fixed: a saved theme that no longer ships forced the reading column on every load, over a saved full width. The reading width is now full unless the user chose the column.

## 0.4.1

- Changed: the default document font id is `newsreader`, not `sentient`, a font no host ships any more. A saved choice is unchanged.
- Added: `./settings/readingLimits` (`READING_LINE_HEIGHT`, `SOURCE_FONT_SIZES`), and a stored line height or source size outside them is now held to them. Moved from a host app. Not compiled or run.
- `bootScript` no longer shows the window on the first frame, before `useReadyShow` has run `beforeShow`: it shows it only if the bundle has not after `BOOT_SHOW_FALLBACK_MS` (4 s). Not compiled, not run.
- Added: `@rightkit/document-core/settings/bootScript`: `bootScript({ backgroundVar, windowLabel? })`, the pre-bundle script that paints the last theme's ink and shows the hidden window early, beside the provider that stores the ink. Moved from a host app.
- Added: `effectiveMarkdownReading` and `globalReadingWidthPx` (`./settings/markdownReading`): what an unset Markdown width, size or spacing currently is. Moved from a host app.

## 0.4.0

- Fixed: a toolbar button or menu item acts on the main mouse button only, not on a right or middle click.
- Added: `localOnlyPrintMarkup` strips script and every network load from a file's content before it is printed.
- **Breaking**: themes, accents, fonts and text sizes come from the host: `configureDocumentAppearance()` once at startup, then `documentThemes()`, `accentPresets()`, `bundledFonts()`, `fontSizes()` and `defaultThemeId()`. `THEMES`, `BASE_THEME_IDS`, `ACCENT_PRESETS`, `BUNDLED_FONTS`, `FONT_SIZES`, `DEFAULT_DARK` and `DEFAULT_LIGHT` are gone. Without configuration there is one neutral light and one dark theme with system fonts.
- `writeDocumentBytes` takes the digest of the file the edit started from and answers the digest of what it wrote; `FileFingerprint` has `sourceSha256`; new `fileFingerprintWithDigest`. Needs the `rightkit-document-workspace` 0.4.0 crate: an older host answers nothing and the call fails.

## 0.3.7

- `FileGone`: the dialog for a file that can no longer be found while its tab has unsaved edits.

## 0.3.6

- Added: `searchRegexProblem` says whether a pattern has a syntax error or could take too long to run.
- Fixed: `i` finds a capital dotted `İ` in web pages and MDX when case is ignored.

## 0.3.5

- Fixed: Escape, or a click outside, on the “File changed on disk” question no longer counts as “Keep my changes”. A host passes `onDismiss` to tell the two apart.

## 0.3.4

- Changed: the error dialog is titled “Something went wrong”. It also covers saving, not only opening.

## 0.3.3

- Fixed: changing the theme after an upgrade keeps the reading column. It went back to the old full width.

## 0.3.2

- Changed: `suite-dark` uses darker neutral greys: frame and cards #1f1f1f, page #181818, hover #2c2c2c.

## 0.3.1

- Changed: `suite-dark` has a lighter frame around a darker page.
- Added: `PaneVisibleContext` and `usePaneVisible`, for a pane that is on screen while another one is active.
- Added: `savePrintHostAsPdf` and `saveCurrentWebviewAsPdf` write the print layout to a PDF through the host command `save_page_as_pdf`.
- Added: the `both` view (page and source side by side) and the TIFF and HEIC/HEIF formats.
- Added: `printImage` takes the page style, so a picture prints fitted or at actual size.

## 0.3.0

- Changed (breaking): two themes, `suite-light` and `suite-dark`, replace the earlier set, with a green accent by default. Saved ids move to the matching one. The reading column is on by default; settings saved with a retired theme get it once.
- Changed: toolbar menus open upward when there is no room below.
- Added: `documents/findCompute` (the one find engine, for previews that run it inside a frame), `settings/markdownReading` (reading width, size and font settings), `state/shellClient` (the typed native shell client) and `documents/preview/previewFrame` as public subpaths.
- Changed (breaking): `state/tauriBridge` no longer exports `openDevtools`, `setInspectableHtmlPreview`, `releaseInspectableHtmlPreview` and `setDevtoolsShortcutScope`. DevTools open for one preview frame through `htmlDevtoolsAction`, never for the app window.
- Changed (breaking): `revokePreview` takes the preview kind before the token.
- Removed (breaking): the QA read-outs in `perfEventCounters` and the `qaPlatform` address override in `platform`. Shipped packages carry no test hooks.
- Dependency added: `dompurify`.
- Fixed: a find pattern whose repeats could run for minutes, such as `(a+)+`, is reported as invalid instead of freezing the page.
- Fixed: a find reply that arrives after the wait still corrects the count.
- Fixed: turning diagnostics off holds at the next start even when settings could not be cached.
- Added: `LoadedDocument.reloadSeq`, raised when a reload must replace the mounted viewer, and `ViewMeta.selection`, the saved caret.

## 0.2.0 (unpublished)

Shape review 2026-11-11 (`docs/audits/2026-11-11-shape-matrix/reports/family-documents.md`; design in `reports/documents-redraw-design.md`). Taken on the recommended option, pending the owner's confirmation.

The review judged this package the wrong shape: a catch-all holding ViewRight's whole PDF editor, its settings sections and workspace-only hooks beside the editor base, with five separate product-name stores across the document packages and names fixed to one app's prefix. It is dissolved as a catch-all: every part with an owner moved to it. What stays is the editor base that `@rightkit/html-editor`, `@rightkit/markdown-editor`, `@rightkit/docx-editor` and `@rightkit/document-workspace` all import; it cannot live in the workspace (the workspace imports the editors, so the editors importing the workspace would be a cycle), so it is not a re-export shim.

Moved out (breaking: the subpaths are gone from this package):
- To `@rightkit/document-workspace`: the PDF editor, `documents/pdf/*` (viewer, toolbar, thumbnails, outline, OCR, inline text editing, save plan, macOS native read pane, benchmark harness); the PDF-editor native commands of `state/tauriBridge` (`ocrPage`, `ocrAvailable`, `ocrBackendMissing`, `inspectPdfPage`, `listPdfFonts`, `composePdfPreview`, `preparePdfSave`, `commitPdfSave`, now `documents/pdf/pdfBridge`); `printPdf` and `printPdfDocument` of `app/documentPrinting` (now `documents/pdf/pdfPrinting`); `settings/sections/*` and `settings/rk-settings.css`; `app/useCloseFindOnSurfaceChange`, `app/useEditText`, `documents/FullscreenIcon`, `documents/txt/cmScroll`, `documents/useMirroredEditText`, `documents/useSplitResize`.
- To `@rightkit/html-editor`: `app/shortcutChords`.
- To `@rightkit/markdown-editor`: `documents/scopedSelectAll`, `documents/mdx/mdxRuntimeScript` (and its `.txt`).
- `styles.css` no longer imports pdf.js's `pdf_viewer.css` (the workspace's does). Dependencies `pdfjs-dist` and `@codemirror/view` removed.

Added:
- `host` (also on the root): `configureDocumentHost({ appName?, id? })`, the one host-identity store for every document package, read at use time. `hostAppName`, `setHostAppName` (now a shorthand), `hostId`, `documentEvent(name)` = `<id>:<name>`, `hostScheme(suffix)` = `<id>-<suffix>`, `hostHeader(suffix)` = `x-<id>-<suffix>`, `hostStorageKey(key)` = `<id>:<key>`, `hostQaGlobal(name)` = `__<camelId><Name>`. Default `id` is `"rk-document"`; a host whose native side uses `viewright:*` events and `viewright-*` schemes passes `id: "viewright"` and every name is as before.
- `state/tauriBridge` exports `byteArrayToBase64` (used by the PDF bridge).

Changed (breaking):
- `appName` module removed; import `hostAppName`/`setHostAppName` from the root or `host`.
- Names shared with the host's native side now come from `id`: the stream scheme (`<id>-stream`, was `viewright-stream`), the `write_document_base64` path header (`x-<id>-path-hex`), the native menu event (`menuCommandEvent()` replaces the constant `MENU_COMMAND_EVENT`), the Markdown format event (`markdownFormatEvent()` replaces `MARKDOWN_FORMAT_EVENT`), the Tauri events `<id>:open-url` (`onAppEvent("open-url")`, was `onAppEvent("viewright:open-url")`) and `<id>:context-*`, the preview scheme (`previewScheme()` replaces the constant `PREVIEW_SCHEME`), the recent-URL storage key `<id>:recent-urls` and the QA global `__<camelId>QaPerf`.
- The find-highlight style element id is `rk-document-search-highlight-styles` (was `viewright-search-highlight-styles`).

Not changed here, recorded for a later step: the theme ids `viewright-paper` and `viewright-night` and the settings key `vr.settings.v1` are stored user data, so renaming them needs a migration; the bridge still calls fixed native command names (the paired Rust command set in `rightkit-document-workspace` is the report's step 3).

## 0.1.2 (unpublished)

- Removed (breaking, Adrian, 2026-11-03: "no dummy data, no fucking made up shit. real data."): the browser-QA fixture layer. `BROWSER_QA_BUILD`, `isBrowserQaMode()`, `qaReloadPdfBytes()`, every fixture branch of `state/tauriBridge` and the `state/browserQa`, `browserQaText`, `browserQaDocx` and `browserQaPdf` modules (and their `index` exports) are gone. Outside the Tauri webview the bridge keeps its plain no-op returns.
- Removed (breaking, Adrian, 2026-11-03: no dummy data): the in-memory browser-QA licence client. `browserQaLicenseClient()` is gone from `state/tauriBridge`, `state/browserQaLicense` is deleted, and the `@rightkit/license` dependency with it (`@rightkit/license/testing` no longer exists).
- `@rightkit/license` is a dependency again: the settings sections `document-core` exports come from `@rightkit/settings-ui`, whose `sections` entry imports its peer `@rightkit/license`; without it an installed `document-core` failed to import.

## 0.1.1

- Ask 1: the host bridge (`state/tauriBridge`), diagnostics (`state/diagnostics`) and platform modules are the single copy the document editors import. Hosts delete their own copies. Host-facing changes a host must adopt:
  - Browser-QA build switch is `VITE_RIGHTKIT_BROWSER_QA=1` (was the host-named variable). A host QA build sets this variable; without it the QA fixtures are dropped.
  - `parseViewRightError` is now `parseHostError`.
  - The file-association field `viewrightIsPreferred` is now `hostIsPreferred`.
  - Diagnostics allowlist adds `pdf-editor:viewer-load`.
- Ask 2 and 3 are in `@rightkit/markdown-editor` 0.1.1; ask 4 pins are in `@rightkit/docx-editor` 0.1.1 and `@rightkit/html-editor` 0.1.1.
- The accent preset `blue` reads its name from `hostAppName()` when displayed, so `setHostAppName()` at startup takes effect.
- Wording fix in the toolbar primitives comment; no behaviour change.

## 0.1.0

- First release. Shared base for the document editors: platform bridge, settings, state, PDF helpers and the format registry.
