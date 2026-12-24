# @eigenpal/docx-editor-react 1.9.0 (patched copy)

Source of the React adapter from https://github.com/eigenpal/docx-editor (`packages/react`),
copyright EigenPal Inc., Apache License 2.0 (`LICENSE` in this directory). The engine and the
translations are the published `@eigenpal/docx-editor-core` and `-i18n` 1.9.0 packages.

Files here differ from the published release and are kept in upstream formatting.

| Change | Where |
|---|---|
| Entry with a host-owned toolbar (`renderToolbar`, `DocxHostToolbarContext`) and `onEditorViewReady`, `disableFindReplaceShortcuts`, `showOutline` | `hostToolbar.ts`, `components/DocxEditor.tsx` |
| Imports the published core entries in place of the monorepo sources; the agent panel is removed | `coreAgent.ts`, `coreManagers.ts`, `coreUtils.ts`, `components/DocxEditor.tsx` |
| Header, footer, page setup and note edits call `onChange` and are steps of the body's undo history; `useHistory` and its page-wide undo keys are removed | `components/DocxEditor.tsx` (`pushEdit`), `components/DocxEditor/documentStep.ts` |
| A save holds an open header or footer, edits outside the body text, and the text typed while it ran | `components/DocxEditor/hooks/useFileIO.ts`, `useHeaderFooterEditing.ts`, `components/InlineHeaderFooterEditor.tsx` |
| Comments the engine cannot mark stay in the list and the file; removed ones return on undo | `components/DocxEditor/commentPlaces.ts`, `hooks/useCommentManagement.ts`, `useDocumentLoader.ts` |
| The link of a comment to a tracked change is `revisionParentId`, not `parentId` | `components/DocxEditor/commentFactories.ts`, `hooks/useCommentLifecycle.ts`, `useFileIO.ts`, `hooks/useCommentSidebarItems.tsx`, `components/CommentMarginMarkers.tsx` |
| An empty comment list empties the file's comment parts | `components/DocxEditor/emptyComments.ts` |
| Editor-wide keys need the focus in this editor | `components/DocxEditor/hooks/useKeyboardShortcuts.ts` |
| The view follows a later change of `readOnly`, and refuses every change of the document while it is on; cards and menus leave out what would change it | `components/DocxEditor/HiddenProseMirror.tsx`, `hooks/useContextMenus.ts`, `components/sidebar/*Card.tsx` |
| Enter on a button of a dialog presses that button | `components/dialogs/enterConfirms.ts` |
| Link addresses are completed by one rule, and the link under the cursor is the one edited | `components/dialogs/linkAddress.ts`, `components/ui/HyperlinkPopup.tsx`, `hooks/useHyperlinkActions.ts` |
| Lists started from the toolbar get their own number and a definition in the saved file | `components/DocxEditor/newLists.ts` |

`compiled/styles.css` is the adapter's stylesheet as built upstream from `styles/editor.css` with
Tailwind. This package does not rebuild it, so a new utility class added to these sources needs a
rule of its own.
