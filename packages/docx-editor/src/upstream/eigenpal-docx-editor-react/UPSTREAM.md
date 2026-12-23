# @eigenpal/docx-editor-react 1.9.0 (patched copy)

Source of the React adapter from https://github.com/eigenpal/docx-editor (`packages/react`),
copyright EigenPal Inc., Apache License 2.0 (`LICENSE` in this directory). The engine and the
translations are the published `@eigenpal/docx-editor-core` and `-i18n` 1.9.0 packages.

Files here differ from the published release and are kept in upstream formatting.

| Change | Where |
|---|---|
| Entry with a host-owned toolbar (`renderToolbar`, `DocxHostToolbarContext`) and `onEditorViewReady`, `disableFindReplaceShortcuts`, `showOutline` | `hostToolbar.ts`, `components/DocxEditor.tsx` |
| Imports the published core entries in place of the monorepo sources; the agent panel is removed | `coreAgent.ts`, `coreManagers.ts`, `coreUtils.ts`, `components/DocxEditor.tsx` |
| Header, footer, footnote and image property edits call `onChange` | `components/DocxEditor.tsx` (`pushEdit`) |
| The view follows a later change of `readOnly` | `components/DocxEditor/HiddenProseMirror.tsx` |
| Lists started from the toolbar get their own number and a definition in the saved file | `components/DocxEditor/newLists.ts` |

`compiled/styles.css` is the adapter's stylesheet as built upstream from `styles/editor.css` with
Tailwind. This package does not rebuild it, so a new utility class added to these sources needs a
rule of its own.
