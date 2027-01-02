# Changelog

## 0.4.11

- Added: crop PDF pages (More, Crop pages). Drag over the part to keep, adjust it by its handles, margins or arrow keys, then double-click or press Crop. Pages are chosen by click, Shift-click, presets or a typed list, and are cropped in one save. Remove crop brings the rest back. Needs `rightkit-pdf` 0.5.1 in the host.
- Fixed: the print window waits for the page pictures and fails the print if one does not load. Needs `@rightkit/document-core` 0.4.5.
- Fixed: page pictures in the Pages panel were drawn too small on high-density screens.

## 0.4.10

- Fixed: typing in a line of 2,000 characters or more (JSON on one line) no longer freezes the page. The editor inserts the text itself there; the browser's insertion took 0.1 to 0.25 s a letter in a 12 KB line. Input methods, corrections and shorter lines are as before.

## 0.4.9

- Added: `pane:active:paint` carries the time since the click or key that asked for the tab, and `ui:blocked` records each stretch of half a second or more in which the page could not react. Durations only; the diagnostics setting turns both off.

## 0.4.8

- Fixed: a file opened read-only until the user pressed Edit. Every editable format opens ready to edit again; Edit/Read still switches it.

## 0.4.7

- Fixed: prevent PDF page restore and zoom drift when a host stylesheet applies reduced-motion `transition-duration` to `*` by disabling CSS transitions (`transition-property: none`) on `[data-page]` slots, seeding the saved `scale` alongside `fit` on document load, guarding `usePdfFit` against unlaid-out (`<= 48 px`) containers, fixing the `"10000"` initial `scaleDraft`, and gating initial page restore on pane visibility (`shown`) with `restoredRef` set only once the scroll runs.

## 0.4.6

- Fixed: mirror file-backed drafts into SQLite `view_meta` via `saveViewState` (serialized per path) and flush pending debounced drafts in `flushViewMeta` so unsaved edits survive an abrupt Windows WebView2 stop inside Chromium's ~5 s `localStorage` flush window without losing saved scroll/page state or resurrecting cleared drafts.

## 0.4.5

- Fixed: a PDF shows the same spot after its scale changes. A reopened PDF could show an earlier page than the saved one, when fit-to-width came after the saved page was restored, and a zoom or a window resize moved the reader to another page.

## 0.4.4

- Fixed: flush pending debounced `saveViewState` writes on `pagehide`, `visibilitychange` (`hidden`), unmount, tab teardown (`dropViewState`), and awaited on window close/quit (`onCloseRequested`, `quitNow`), and flush the prior file's pending write immediately when another file persists within the 400 ms window so neither file loses its view state. Closing waits at most one second for the save.

## 0.4.3

- Fixed: catch rejected `explorerWatchDir` / `explorerUnwatchDir` promises when restoring persisted expanded sidebar folders that no longer exist on disk, preventing `unhandledrejection` page errors.

## 0.4.2

- Fixed: formatting tables replaced the document with the formatted text from before the formatter had loaded, losing what was typed meanwhile.
- Fixed, **not built or tested**: after Save As, text typed during the write has a recovery draft under the new file.
- Fixed: a PDF edit refused as a missing or unreadable file has the codes `file_not_found` and `file_not_readable`. Not compiled.

## 0.4.1
- Added, moved from a host, not built or run: the `./legal` entry (the legal gate's rules without the workspace); `configureLegal` takes `texts`, the bundled documents; `legalDocumentText`, `legalGateTexts` and `quitOrExit` (quit on decline, exit when the quit fails). Gate document links also carry `path`.

- Added, moved from a host, not built or run: `DOCUMENT_SHORTCUTS` with `shortcutHint`, the one table of keys the handler, help overlay and hints read; `useSidebarRailModel`; `docxMenuRules`; a pane's `paneStyle` from `useDocumentRouterTableModel`.
- **Breaking**: help groups list `[action, label]` instead of `[combo, label]`; `keyShortcutsAttr` takes an action; `shortcutChord` is removed.
- Added, all moved from a host app's screens: `documentMenuKind`, `hasSideBySideView`, `hasScriptsSwitch`; `encodingNotice` (also on each pane of `useDocumentRouterTableModel`) and `paneGatedProps`; `contentPlaneState` and `recentMenuRows`; `explorerRowState` and `recentRowState`; `groupFolderSearchHits` (also `groups` from `useFolderSearchPanelModel`).
- `useTabContextMenuModel` also answers `entries`, the rows the tab menu offers (new optional `pinned`, `pinLimitReached`). `useExplorerRowMountLimit` also answers `rows` and `showTruncated` and takes the active path as an optional third argument. `useThemeSectionModel` also answers `resolvedId`, `selectPrimary` and `selectSecondary`. Additive.

## 0.4.0

- **Breaking**: the package no longer brings an app's screens or look. The frame, title bar, tab strip, sidebar, start page, menus, find bar, dialogs, command palette, settings screens and every stylesheet of its own are the host's. Their state, rules, timing, storage and native calls stay here as hooks and functions (`use…Model`), which return data and handlers.
  - `AppRoot` takes the workspace as `children`; it still shows them only behind a current legal receipt and stays closed when the configuration is missing.
  - `useAppContext()` answers `menuProps`, `modeProps` and `findBarProps` instead of finished elements.
  - `configureDocumentWorkspace` requires `notices`, the words of every message the hooks show; `settings` is gone, the host composes its own settings screen.
  - `./theme.css` is gone. `./styles.css` holds only the sheets of the packages the viewers use; the host styles the viewers' own class names.
- The document viewers and editors stay components of this package.
- Fixed: Save As over a file that another tab shows with unsaved edits is refused (new notice `saveTargetHasEdits`); without edits, that tab closes. Edits made while a Word or image copy is written stay in the tab, which keeps its file; text typed while a text copy is written moves to the new file as unsaved.
- Fixed: saving a Word document or an image, also with Save As over the open file, no longer replaces a version another program wrote since it was opened. The file stays, the edits stay in the tab, and the user is asked. Opening a file again whose Word, image or PDF tab has unsaved edits shows that tab, and one that did not change keeps its viewer. An image changed on disk is shown anew, without the edits saved before. Needs the `rightkit-document-workspace` 0.4.0 crate.
- Fixed: values typed into a PDF form stay, and the tab stays unsaved, when you switch to Read or the form is read again. They show in Read mode and can be saved or discarded there.
- Fixed: closing a web site tab with Save keeps the tab open when you typed in any of its pages while the save was running. The newer text used to be lost.
- The black-out panel says what stays in the copy: the size of each gap and everything outside the marks, and that digital signatures will no longer be valid.

## 0.3.27

- Keyboard navigation is marked with `data-keyboard-nav`, replacing a product-named attribute.

## 0.3.26

- A form box beside a paragraph is named by the words above it, not by the paragraph.

## 0.3.25

- A form field whose printed name runs over several lines is called by the whole name.
- `Save or discard the form values first` goes away once the form is saved.
- The bar with `Save changes` in the Pages panel covers the list behind it.

## 0.3.24

- Form boxes and black-out marks follow the page when its size on screen changes. Before, a mark drawn right after the panel opened could land beside the place that was dragged.
- A form field without a name of its own is called by the words printed beside it.
- A placed signature is about as wide as one on paper, not three quarters of the page.
- The Pages panel keeps `Save changes` in view and sets each page's buttons beside its picture.
- The delete button of a selected highlight or picture can be seen.

## 0.3.23

- PDF forms are filled on the page itself, over the printed fields, as well as in the side list. Fields go by the form's own words. Values are saved by the normal Save or by `Save form`, and closing the panel with unsaved values asks first. Needs `rightkit-pdf` 0.3.9 in the host.
- Radio buttons without listed options show their choices.
- The signature pad is white with black ink in every theme and as wide as its dialog.
- The Fill form, Black out and Pages panels have one title and one Close.

## 0.3.22

- A refused PDF edit is taken back once. Before, the edit made just before it could be undone too.
- Messages at the bottom of the window show in full, on a solid background.

## 0.3.21

- An edited PDF line can grow into the empty space after it, up to the next text on that line or the page margin. Before, any longer text was refused.
- Clicking PDF text that cannot be read for editing says so. Before, an empty text box opened on top of it.

## 0.3.20

- Saving an edited PDF line that contains a ligature such as "ﬁ" works. The check after the save compared it letter by letter and refused a good file.
- Clicking text in a PDF that cannot be edited says so.
- Lines set in TeX fonts are edited in a serif face, bold where the page is bold.

## 0.3.19

- While you edit a line of a PDF, its words show at their real size. In files that state the text size as 1 and scale it on the page they were too small to see.
- A PDF edit that cannot be made is taken back at once with the reason, instead of failing when you save.

## 0.3.18

- When a file with unsaved edits was moved or deleted, the app says so and offers Save as, instead of offering to reload it.

## 0.3.17

- Crop and Adjust show their names beside the icon, not under it.
- The PDF editing bar is marked Experimental, like the Word one.
- The image panels have more room, and the sliders line up in columns.

## 0.3.16

- Uses media-ui 0.3.12.

## 0.3.15

- The size shown for a very large image is the size of the file, not of the copy on screen.

## 0.3.14

- Text recognition works on scans with a very large page. The page was always drawn at 300 DPI, so a page larger than about 21 by 21 inches was refused as over 40 million pixels.

## 0.3.13

- An HTML page that froze the app while it was starting opens with scripts off the next time, with a button to turn them on. Before, restoring its tab froze every launch.
- Uses markdown-editor 0.4.0.

## 0.3.12

- Fixed: Find no longer calls a valid pattern “Invalid”. It says “Too complex” when a pattern could take too long, and accepts more everyday patterns.
- Fixed: a PDF is no longer loaded again after a zoom, for example when Find opens. A password-protected PDF asked for its password a second time.
- Fixed: Find in a PDF marks every match it counts, also with a pattern and when a match runs over a line end.
- Changed: the “Site root not detected” notice shows only on a page that has a link starting at the site root.

## 0.3.11

- Changed: the tick on the chosen theme is no longer smaller than the rest of the text.

## 0.3.10

- Fixed: after switching tabs, undoing every change in a PDF, Word file or picture now shows it as saved again. The Save button used to stay.
- Fixed: the strip under a picture has the same colour as the area around it.

## 0.3.9

- Fixed: pressing Escape on the “File changed on disk” question, or clicking outside it, no longer lets the next save replace the other program’s changes. The save asks again.
- Fixed: in a narrow window the Markdown tools no longer cover each other, and the web page bar no longer hides its source button.

## 0.3.8

- Changed: the source editor and image tools use icons and plain names in place of short words such as `fmt` and `img`.
- Fixed: source tools no longer overlap in a narrow window.

## 0.3.7

- Fixed: the replace row stays open after a replacement in a Word file.
- Fixed: a PDF without an outline no longer shows an empty outline panel that could not be closed.
- Changed: a failed save says that it was the save that failed.

## 0.3.6

- Fixed: Save leaves an unchanged Word file or image as it is. It wrote the whole file again.
- Fixed: notices sit above the bar under the page and show more of their text.
- Changed: while editing a Word file, Done stays on the last row of tools.

## 0.3.5

- Fixed: Markdown paragraphs follow the line height and Markdown spacing settings. They had a fixed spacing.
- Fixed: opening a PDF no longer hands checkboxes and scrollbars to the system's light or dark setting.
- Fixed: the command palette sits below the top edge on a dimmed background before Settings has been opened.
- Changed: the Typography, Editor and Privacy settings use the shared rows, with switches for on and off.
- Changed: File associations names the result only once every selected format opens in the app.
- Removed: `onOff`.

## 0.3.4

- Fixed: the start page's Open button keeps its gap below the text.
- Changed: menus and pop-up panels are almost solid, so page text does not show through them.
- Fixed: the PDF password prompt is a dialog in the theme's colours again. It was unstyled text.

## 0.3.3
- Changed: PDF redaction saves a checked copy and never writes over the open file.
- Added: `appIconUrl` in the workspace configuration. The sidebar shows the host's icon beside the wordmark, and no icon when none is given.
- Fixed: the print window opens and closes through the shell's window interface, so it no longer stays hidden on Windows.

## 0.3.2

- Changed: the open tab has its own colour, `--tab-tint`, one step off the page, in light and dark.
- Changed: dark file badges, notices, fields and selected rows follow the darker `suite-dark` greys.

## 0.3.1

- Fixed: PDF page thumbnails could stay blank after the window redrew.
- Added: two documents side by side, pinned tabs, tab previews, and search inside every file of a folder.
- Added for PDF: underline, strikethrough, drawn signature, notes list, presentation, page move/delete/merge/split, form filling, black-out with verification, and searchable scans. The host registers the PDF tool commands.
- Added for text: colours, line numbers and folding for code and data files, a CSV table, a JSON tree and Follow for logs. Code, data and logs use the fixed-width font.
- Added for Markdown: page and source side by side with linked scrolling. Save as PDF for Markdown, HTML, text and Word.
- Added for images: TIFF and HEIC, photo details, very large pictures, and print fitted or at actual size.
- Changed: the document bar stays on one row while everything fits.
- Fixed: an image save that cannot be prepared is reported.

## 0.3.0

- Changed (breaking): files open for reading. One Edit button (Cmd/Ctrl+E, Esc leaves) starts editing and Done ends it; an untitled document opens in editing. `app/useReadEdit` holds the state, and Cmd/Ctrl+E no longer toggles the sidebar (Cmd/Ctrl+\\ does).
- Changed (breaking): one look in light, dark grey or match-system. The theme ids are `suite-light` and `suite-dark`; saved ids from earlier versions move to the matching one, with a centred reading column.
- Changed: the document bar sits at the bottom of the page and carries Page/Source, text options, the format's tools and Edit. Save state, Find and Info are in the title bar. `DocStatsPill` is gone; its counts are in Info.
- Changed: tabs keep their width while several are closed in a row, so the close button stays under the pointer. The page is one rounded sheet, and the collapsed sidebar is a rail.
- Changed (breaking): the legal receipt is read from and written by the native receipt service. `legalAcceptanceCurrent`, `legalReceiptRecord` and `legalReceiptFields` (settings fields) are gone; `state/legalReceipt` gives About the current receipt. A host must register the native receipt commands. A missing legal configuration still blocks the workspace.
- Changed (breaking): the sidebar has three modes (`hidden`, `rail`, `expanded`) held by the workspace; `setSidebarOpen` replaces `setSidebarCollapsed`.
- Changed: the explorer row menu takes one `target` (recent file, file, folder or other).
- Removed (breaking): `documents/pdf/pdfBench`, `documents/pdf/pdfBenchAutopilot` and `app/resourceCensusDev`. Shipped packages carry no test hooks.
- Changed (breaking): opening a listed file calls the host command `explorer_open_file` (`rightkit-document-workspace` 0.3.0).
- Fixed: closing a Word document with Save keeps the tab open when the save fails.
- Fixed: Word, image and PDF saves ask before replacing a file that changed on disk.
- Fixed: unsaved edits from the last session are kept when the file changed meanwhile, and the user picks a version.
- Fixed: Windows line endings in plain text files survive an edit.
- Fixed: the MDX preview keeps its state while the source fills the window.
- Added: `./theme.css`, the workspace's look for hosts that bundle with Tailwind, and the legal receipt provider in the main entry.
- Added: a Markdown document reopens with the caret where it was.
- Fixed: the Motion setting wins over the system preference everywhere, in both directions.
- Fixed: a PDF that changed on disk asks before the save instead of failing with an error.
- Fixed: choosing the version on disk for a Word, PDF or image file clears its unsaved mark, and a save already running cannot write the replaced content back.
- Fixed: several files that changed on disk are asked about one after the other, and an unanswered question is asked again at the next start.
- Fixed: edits typed while a Word or image file is being saved stay marked as unsaved.
- Fixed: when a linked page is reloaded twice, the newest content wins.

## 0.2.1

- Fix (security): the legal gate failed open. `AppRoot` skipped the gate (`needsGate = legal !== null && ...`) and opened the workspace when the host passed no `firstRun`, and an unconfigured `configureLegal` left nothing to check. It now fails closed: without `firstRun` or without `configureLegal`, `AppRoot` renders a blocking "Legal configuration missing" screen (role `alert`, a Quit button) and never the workspace. New exports: `legalConfigured()` (`state/legal`), `missingLegalConfiguration()` (`app/AppRoot`); `legalAcceptanceCurrent` is false until `configureLegal` runs. Hosts that configure both (the documented contract) see no change.

## 0.2.0 (unpublished)

Shape review 2026-11-11 (`docs/audits/2026-11-11-shape-matrix/reports/family-documents.md`; design in `reports/documents-redraw-design.md`). Taken on the recommended option, pending the owner's confirmation.

The review judged this package the wrong shape: it was the ViewRight application, with ViewRight's legal gate (window size, palette, wordmark font, agreement copy), its licence and update wiring (app key `viewright`, `viewright.cc` URLs), a module-load name bug and `viewright:*` names built in. 0.2.0 makes it a shell the host configures.

Added:
- `configureDocumentWorkspace(config)` and `workspaceConfig()` (`config` module, root export): `appName`, `id`, `appVersion`, `supportEmail`, `firstRun` (`legal`: the gate's `LegalStepConfig`; `gateWindow`: its fixed size), `settings.about`, `settings.sections`, `backgroundUpdateCheck`. See the README. Values are read where used, so the trust line, agreement sentence and gate app name no longer read the name at module load (the gate said "App" when the host imported the package before naming itself).
- From `@rightkit/document-core`: the PDF editor (`documents/pdf/*`, with the PDF-editor native commands in `documents/pdf/pdfBridge` and the PDF print path in `documents/pdf/pdfPrinting`), the settings sections (`settings/sections/{Editor,FileAssociations,MacFileAssociationsBlock,Theme,Typography}Section`, `onOff`) and `settings/rk-settings.css`, and the workspace-only hooks `app/useCloseFindOnSurfaceChange`, `app/useEditText`, `documents/FullscreenIcon`, `documents/txt/cmScroll`, `documents/useMirroredEditText`, `documents/useSplitResize`. All are on the root barrel except `documents/pdf/pdfBridge`.
- `styles.css` imports pdf.js's `pdf_viewer.css` and `@rightkit/pdf-ui/styles.css`. New dependencies `@rightkit/pdf-ui` and `pdfjs-dist` 6.4.299.

Removed (breaking; these are the host's composition and move to the host):
- `state/updateLicense` (update client, licence client, `APP_VERSION`, `UPDATE_LICENSE_URL`, background update check), `settings/publishedSections` (`UpdatesPanel`, `AboutFrame`, `PublishedLicense`, `LegalPanel`), `settings/sections/UpdateLicenseBlock` and `settings/sections/AboutSection`. A host passes its About page as `settings.about` and its check as `backgroundUpdateCheck`. Dependencies `@rightkit/app-update`, `@rightkit/license`, `@rightkit/legal-ui` and `@tauri-apps/plugin-process` removed.
- The built-in legal gate copy, palette (`#0C6AA5` accent), Tanker wordmark URL and 960x560 size: the host passes them in `firstRun`. Without `firstRun` there is no gate (fail-open; fixed in 0.2.1, which blocks instead).
- "Email to support" sends to `supportEmail`; without it the action is not shown (was `hello@viewright.cc`).

Changed (breaking):
- Every `viewright:*` window and Tauri event is `<id>:*` (`documentEvent`), the print-preview window flag is `?<id>-print-preview`, QA globals are `__<camelId>ResourceCensus` and `__<camelId>ResourceMatrixStatus`, the macOS native PDF owner id is `<id>-native-pdf-<n>` and the bench download `<id>-pdf-bench-<time>.json`. ViewRight keeps its names with `id: "viewright"`.
- `appName` re-exports the one store in `@rightkit/document-core/host`.

One PDF viewer, duplicates removed:
- The range transport is `@rightkit/pdf-ui`'s (`createPdfRangeTransport`, `pdfRangeDocumentInit`); the copy in `pdfBenchTransport` (`HostPdfRangeTransport`, `formatPdfRangeHeader`, `parseContentRangeTotal`, the length probe) is deleted.
- The password dialog is `@rightkit/pdf-ui`'s `PdfPasswordPrompt` (same copy and keys); the local copy is deleted. It is styled by `rk-pdf-password*` and the `--rk-pdf-*` variables instead of the shell's `ActionDialog`, so it looks different until the host sets those variables.
- Not done: the PDF pane still renders pages with its own viewer (`documents/pdf/PdfViewer`) instead of `@rightkit/pdf-ui`'s `PdfViewer` with `pageLayers`. Rebasing it changes how ViewRight's editor draws, edits and saves pages and needs a ViewRight run against the cases in pdf-ui 0.3.0's CHANGELOG; recorded in the design note.

Not verified here: no host run; `pnpm --filter @rightkit/document-workspace build` passes (it failed before this change in `state/updateLicense.ts`, now removed).

## 0.1.2 (unpublished)

- Removed the browser-QA fixtures: `state/explorer` fixture locations and listings, `state/library` fixture recents and pins, the `qaLegal` legal-gate bypass in `AppRoot` and the `isBrowserQaMode()` gates in `SettingsPanel`. The legal gate shows until acceptance is current; the host bridge is native only.
- `getLicenseClient()` always returns the native licence client (`createLicenseClient(nativeIpc)`); the browser-QA mock branch is gone with `@rightkit/license/testing`.
- Type-checks against `@rightkit/app-update` 0.4.3, whose `install` can refuse with `deferred` (#1019): a deferred install is not a licence refusal and still reports the native message, as before.

## 0.1.1

- Ask 5: host contract documented in `README.md`: legal data is passed in with `configureLegal({ manifest, contract })`, product name with `setHostAppName()`, the DOCX host-toolbar patch requirement, and `VITE_RIGHTKIT_BROWSER_QA`. The `@rightkit-host` alias is documented as the test-fixture alias only; the README previously described it as the host's data path, which the code does not use.
- Ask 4: pins `prosemirror-view` 1.42.8 (was 1.42.6).
- Wording fix in the published section comments; no behaviour change.

## 0.1.0

- First release. Multi-format document workspace shell: tabs, sidebar, document router, loaders, savers and actions.
