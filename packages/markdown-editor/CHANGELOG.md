# Changelog

## Unreleased

- Changed: a diagram drawn before the host sets `--doc-font` falls back to Georgia; the fallback no longer names Sentient.
- Fixed: saving the properties form rewrote every property as text (lists, numbers and booleans became quoted strings), also with nothing edited. Only edited properties are written, as the kind they were.
- Fixed: formatting tables split a cell at an escaped pipe (`\|`), adding an empty column, and rewrote tables written inside code blocks.

## 0.4.4

- Uses `@rightkit/document-core` 0.4.0.
- Fixed, moved from a host: a read-only document hides its block actions, code-fence language chip and image "Edit" button. A host's own rule for this can be deleted.
- Fixed: the app's Print takes an MDX file's page only when you asked for it, without its script and without loading anything from the network. The preview frame can still call the browser's own print.
- Text in an SVG `<foreignObject>` is left out of a printed MDX file.
- Fixed: editing a table, a list of steps, a comparison or a set of questions in its form no longer drops links, bold text, checkboxes, column alignment or heading levels. The form changes only the values you edit; a block that holds more than the form can show opens as source. The table grid keeps `\|` inside a cell, and opens the source of a table with rows it cannot write back.
- Fixed: a table, form or source block opened again with an unfinished edit shows that edit. It used to show the old text.

## 0.4.3

- After inserting a heading, list, quote or footnote from the insert menu, its example words are selected, so typing replaces them. They used to stay in the text.
- Inserting on an empty line no longer adds a second blank line.

## 0.4.2

- Undo puts the cursor back where it stood before the edit. After undoing a new line it used to land in the block below, so the next words went into the wrong paragraph.

## 0.4.1

- Pictures stored next to a Markdown file show on the page again, at their own size. They stayed hidden after a first failed attempt.
- A picture that cannot be found says so instead of leaving a gap.
- A note box has the same quiet outline as other boxes.

## 0.4.0

- Editing one block leaves every other block's text exactly as written. Pressing Enter, or typing in a block with escapes, used to rewrite the rest of the file: `\*` escapes were dropped, tables were re-spaced and trailing spaces removed.
- Typing in a code block after an edit above it goes to the right place in the source, and text typed after splitting a paragraph and emptying its second half stays in that paragraph.
- Escapes, entities, bare addresses, reference links and wrapped lines in the edited block survive the edit.
- A file with abbreviation definitions no longer gets them written twice.
- Pressing Enter in a large file takes milliseconds, not seconds: only the changed text is committed.
- Paste, image, slash-menu and "show in source" positions stay right after edits higher up.
- Breaking: the per-block patch helpers (`computePmSourcePatch`, `computeCodeFenceTransactionPatches`, `serializeBlockToMarkdown`, `computeMarkdownTableSourcePatch` and their counters) are gone, and `commitPmTransactionToCore` no longer takes `fallbackSource` or `transaction`. `pmBlockSource` holds each block's authored text and current range.

## 0.3.3

- Fixed: code blocks keep their colours when a page is opened again or an edit is undone.
- Fixed: paragraphs follow the line spacing setting. They had a fixed spacing.

## 0.3.2

- Fixed: an MDX page follows the dark theme. Its light text was drawn on a white page.

## 0.3.1

- Fixed: a page shown beside another one keeps its content while the other is active.
- Added: focus and typewriter modes on the page, and scroll linking with the source.

## 0.3.0

- Changed: tables have ruled rows without a box or vertical lines.
- Added: `documents/markdown/remoteImages`: remote images load only after the reader approves them, per document.
- Added: Mermaid diagrams render in a separate frame with no access to the document.
- Added: a size limit for the projection cache.
- Removed (breaking): `qaCoreObservation` and the QA resource counters.
- Fixed: text typed while a paste is still saving its images is kept, and the paste lands where it was made. A paste that fails says so.
- Fixed: MDX imports are read from the parsed document, so multi-line imports work and code samples are left alone.
- Added: `restoredSelection` on `MarkdownEditor`.
- Fixed: text typed over a selection while an image is being pasted is kept.

## 0.2.0 (unpublished)

Shape review 2026-11-11 (`docs/audits/2026-11-11-shape-matrix/reports/family-documents.md`; design in `reports/documents-redraw-design.md`). Taken on the recommended option, pending the owner's confirmation.

- Changed (breaking): window events shared with the workspace are `<id>:undo`, `<id>:redo`, `<id>:print`, `<id>:open-find`, `<id>:open-url-tab` and the Markdown format event `markdownFormatEvent()` (`documentEvent` from `@rightkit/document-core/host`; were `viewright:*`). ViewRight keeps its names with `id: "viewright"`.
- Changed (breaking): names private to this package are fixed and neutral: the MDX postMessage protocol `rk-document:mdx-*`, and the ProseMirror meta keys `rk-document:markdown-intent`, `rk-document:markdown-find-replace` and `rk-document:code-fence-highlight` (were `viewright:*`).
- `appName` re-exports the one store in `@rightkit/document-core/host` (was a separate copy).
- `documents/scopedSelectAll` and `documents/mdx/mdxRuntimeScript` (with its `.txt`) moved here from `@rightkit/document-core` (their only user).
- Still `viewright`-named, for this package's own step: the local image scheme `viewright-local:`, the `__viewrightQaMarkdown` QA global, the `viewright.invalid` MDX base URL and the `viewright-code-fence-highlight` style id. The `<!-- viewright: KIND -->` hint prefix is a file format on users' disks and stays accepted.

## 0.1.1

- Ask 2: adds `markdownReading.css` (reading column typography and measure: `.reading`, `.vr-markdown-document-geometry`, `.vr-reading-measure`, `.vr-reading-container`, breakout rules and the `.vr-pm-markdown-doc` base). Driven by the host's `--doc-font`, `--doc-size`, `--doc-leading`, `--doc-fg` and `--doc-measure` (set by `@rightkit/document-core` from Settings). New export `./documents/markdown/markdownReading.css`, and it is imported from `styles.css`.
- Ask 3: the projection cache (`markdownToPmDoc`) is now a 24 MiB byte-bounded LRU instead of a 4-entry map. Entries are charged an estimate per source unit; documents over the budget are projected but not cached.
- Ask 4: pins `prosemirror-view` 1.42.8 and `prosemirror-transform` 1.12.4, matching the host, so the editor and host share one copy of each (plugin keys survive).

## 0.1.0

- First release. Markdown and MDX editor: ProseMirror WYSIWYG, source mode, math, diagrams and properties panel.
