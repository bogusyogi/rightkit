# Changelog

## 0.3.12

- Fixed: on Windows, a double-click on a page's text while its scripts run opens the editor. The page view used to fail with "Something went wrong", because the editor looked into the new frame before it had a body.

## 0.3.11

- Fixed: double-click editing, Find, links, zoom and the kept scroll position work on a page that has its own Content-Security-Policy. The page's policy used to block the app's own script; it still applies to everything the page wrote.

## 0.3.10

- Fix: `HtmlSafeBlockEditor` is now wrapped with `React.forwardRef` so React 18 hosts attach `richEditRef` to the imperative editor handle used by `HtmlRichEditToolbar` and `HtmlDocumentLayout`.

## 0.3.9

- Security: `parse5` 8.1.1 (GHSA-wp8c-jm64-5g84). A document with two low surrogates in a row made the parser throw.

## 0.3.8

- Fixed: a click on a link in an HTML preview could do nothing. The page's message can reach the app before the app knows of the click; the app now waits up to half a second for it. A page still cannot open a link without a click.
- Fixed: a stylesheet or picture whose address has a ?query or #fragment (a cache-buster) is read; the preview removed the stylesheet and showed the page unstyled.
- The HTML theme reads CSS variables through `cssVar` from `@rightkit/react-shell`.

## 0.3.7

- Uses `@rightkit/document-core` 0.4.0.

## 0.3.6

- Fixed: a web page can no longer open the print dialog on its own; only a print the person asked for is accepted.

## 0.3.5

- Fixed: a web page in a hidden tab now really slows down. Its timers used to keep running at full speed, because the page started them before the rule was in place.

## 0.3.4

- Fixed: on macOS with page scripts off, clicking an image while editing opens it, so it can be replaced. Nothing happened before.

## 0.3.3

- Fixed: closing a link, image or property prompt with Cancel or Apply left no caret in the text. The caret goes back to the editor now, as it did with Escape.

## 0.3.2

- Fixed: on a Mac with scripts off, a link to another local page loaded the app inside the page area. It opens the page now, and links to a section of the same page scroll to it.

## 0.3.1

- Fixed: changing a paragraph to a quote, code block or container crashed the page view.
- Fixed: with scripts off, a block whose id matches a built-in name (`target`, `title`, `images`) can be edited.
- Fixed: with scripts off, app shortcuts such as Ctrl+S work while the page has focus.

## 0.3.0

- Fixed: editing one block keeps the rest of the page as it was written. Elements the visual editor cannot edit travel as locked pieces in place, table parts the parser adds are not written back, link addresses the sanitiser drops are restored, and only the characters that changed are replaced. A block that cannot be kept exactly opens in Source.
- Removed (breaking): `initialSourceDrawerOpen` and the QA resource counters.
- Fixed: a page script can no longer open links or developer tools without a click.
- Fixed: Escape and Alt+Up/Down work while editing a block inside the page.
- Fixed: "Back to top" in the preview follows the Motion setting.
- Fixed: very deeply nested pages no longer overflow while they are indexed.
- Fixed: leaving the properties panel returns the caret to the block.
- Fixed: an edit that would drop a script or style block inside the edited block is refused.

## 0.2.0 (unpublished)

Shape review 2026-11-11 (`docs/audits/2026-11-11-shape-matrix/reports/family-documents.md`; design in `reports/documents-redraw-design.md`). Taken on the recommended option, pending the owner's confirmation.

- Changed (breaking): window events shared with the workspace are `<id>:undo`, `<id>:redo`, `<id>:print`, `<id>:html-reload`, `<id>:html-select-all` (`documentEvent` from `@rightkit/document-core/host`; were `viewright:*`). The site scheme in the base URL and both CSPs is `<id>-site` (`hostScheme("site")`, was `viewright-site`); the preview scheme comes from document-core's `previewScheme()`. A host passes its `id` to `configureDocumentHost`; ViewRight keeps its names with `id: "viewright"`.
- Changed (breaking): the postMessage protocol between the parent and the interactive preview's bridge script uses fixed neutral names `rk-document:interactive-html-*` (were `viewright:interactive-html-*`). Both ends are in this package.
- `appName` re-exports the one store in `@rightkit/document-core/host` (was a separate copy).
- `app/shortcutChords` moved here from `@rightkit/document-core` (its only user).
- Still `viewright`-named, for this package's own step: `data-viewright-href`, the `viewrightTheme` frame dataset, the `viewright-html-inframe-style` element id and the `open.viewright.invalid` link broker origin.

## 0.1.1

- Ask 4: pins `prosemirror-view` 1.42.8 (was 1.42.6), matching the host so one copy is in use and plugin keys survive. This package does not import `prosemirror-transform`.
- Doc comment wording fix only (`HtmlViewer` `onOpenPath`); no behaviour change.

## 0.1.0

- First release. HTML document editor and viewer: ProseMirror editing, sanitising and source view.
