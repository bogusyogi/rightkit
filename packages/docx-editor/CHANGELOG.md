# Changelog

## 0.2.6

- Fixed: a document that finished loading took the caret from the field the user was typing in, so the next words went into the document. It now takes the focus only when no other text field has it.

## 0.2.5

- Fixed: loading a file told a host that holds the comment list that it was empty, so a host that saves the list lost its threads. The list is reported once a file opened in the editor has loaded.

## 0.2.4

- Fixed: a loaded file with the dates and title of the open one was ignored, and a save could write the old text into it.
- Fixed: a comment went on the wrong words when text before them changed while it was being written.
- Fixed: suggesting mode was lost when a file was loaded, and an earlier file that finished loading late replaced the newer one.
- Fixed: two tracked changes could get one id, and comment changes made in the same moment overwrote each other.
- Fixed: read mode answered that a change was made, a file that failed to open renamed the document, Enter in Paste Special pasted an old clipboard, and fields in popups lost their focus and keys.
- Fixed: ArrowUp/ArrowDown used the line of the previous arrow press after a click, an edit or an undo had moved the caret, and jumped back.
- Fixed: Ctrl/Cmd+Enter in the AI response preview accepted an empty text while the result was still being made or after it failed, replacing the selection with nothing.
- Fixed, **not built or tested**: a save with a header or footer still open no longer leaves the document marked unsaved.

## 0.2.3

- Fixed: Page setup reads and changes the section the cursor is in. With the cursor in an earlier section it showed and changed the last one. (audit mailright-013-4)
- Fixed: a comment inside a tracked change could be saved as a reply to another comment with the same number, and be deleted with it.
- Fixed: Print and Save as PDF hold every page of a document of 8 pages or more. Pages away from the view came out blank or were left off.
- Fixed: a crafted Word file could pass the size check before opening, through shifted or miscounted ZIP records or a part larger than it declares. All are refused.
- Fixed: Print and Save as PDF no longer load anything from the network that a Word file names.
- Ships its own host-toolbar editor adapter, so an app needs no patch and no bundler alias for `@eigenpal/docx-editor-react`.
- Fixed: undo and redo act only in the document that has the focus, one edit at a time and in order, also for headers, footers, page setup and notes. Before, undo in one document could take back work in another.
- Fixed: letters typed while a save is running are in the next save.
- Fixed: a removed header or footer and a changed page setup are saved without a further text edit.
- Fixed: a save holds the text of a header or footer that is still open, and typing there marks the document as changed.
- Fixed: comments that share words with another, or sit on a link or field, stay in the file. After an edit of their paragraph they are attached to the whole paragraph.
- Fixed: comments added after a save are kept in a file that had none, a reply or a resolved thread marks the document as changed, and undo brings a comment back with its text.
- Fixed: a new comment on words that carry one keeps the older one, a comment without a mark can be deleted in the rail, and deleting the last comment empties the file's comment parts.
- Fixed: text typed in a header is kept when a footer is opened next or the header is removed and brought back, and a redraw of the pages no longer rebuilds the open header.
- Fixed: Delete and the find and link keys act only in the editor that has the focus.
- Fixed: read mode refuses every change of the document, also from the comment and change cards, the right-click menus and the link key.
- Fixed: Replace, Next and Previous go by the text as it is after an edit, and a replacement takes the formatting of the words it replaces.
- Fixed: a chosen font size is no longer doubled.
- Fixed: with the cursor in a link, the link dialog changes that link. Mail addresses, `#bookmark` and upper-case addresses are kept as such, and the link popup completes an address like the dialog does.
- Fixed: Enter on Cancel, or on another button of a dialog, presses that button instead of applying the dialog.
- Fixed: a failed export says so instead of looking like nothing happened.
- Fixed: Markdown export keeps the text of fields, content controls, moved text and formulas, and escapes a bar in a table cell once.

## 0.2.2

- The zoom control of the document tool bar stays on one row when the bar wraps.

## 0.2.1

- Added: tracked changes and comments panels with accept, reject, reply and resolve; footnotes panel; header and footer editing; reviewer name.
- Added: find and replace with patterns, and Save as PDF.

## 0.2.0

- Added: section repair for documents whose section settings are missing or damaged, so they open instead of failing.
- Dependency added: `jszip`.
- Added: `documents/docx/docxExports`, which tells a host whether exported bytes still hold every edit.
- Fixed: one save writes the file once, and Save As no longer writes the original too.

## 0.1.2 (unpublished)

Shape review 2026-11-11 (`docs/audits/2026-11-11-shape-matrix/reports/family-documents.md`; design in `reports/documents-redraw-design.md`). Taken on the recommended option, pending the owner's confirmation.

- `appName` re-exports the one store in `@rightkit/document-core/host` (was a separate copy), so a host names the product once for every document package. `setHostAppName` and `hostAppName` are still exported. Requires `@rightkit/document-core` 0.2.0.
- The eigenpal dependency and the host-toolbar patch are unchanged (decision 7 is open; the two options are recorded in the design note).

## 0.1.1

- Ask 4: pins `prosemirror-view` 1.42.8 and `prosemirror-transform` 1.12.4 (were 1.42.6 and ^1.12.2), matching the host so one copy of each ProseMirror package is in use.
- Ask 5: the host-toolbar patch (`patches/docx-editor-react-host-toolbar.patch`) is documented as the source of `renderToolbar`. Registering it in the workspace root `patchedDependencies` is still pending.
- `DocxPane` no longer imports the editor stylesheet itself; `styles.css` already imports it, so hosts import `@rightkit/docx-editor/styles.css` once.
- Ask 1 review: `HostDocxToolbar` matches the host toolbar apart from import paths and the component name, so no behaviour was ported. Host names in budget, blank-document and find copy read from `hostAppName()`.

## 0.1.0

- First release. DOCX editing pane over @eigenpal/docx-editor with a host-owned toolbar, find, print and Markdown export.
