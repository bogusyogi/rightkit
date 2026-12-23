# @rightkit/docx-editor

DOCX editing pane over @eigenpal/docx-editor with a host-owned toolbar, find, print and Markdown export.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.1.2 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/docx-editor` | Every module whose exported names do not collide (generated barrel). |
| `@rightkit/docx-editor/<path>` | Any module under `src/` by path without extension, e.g. `@rightkit/docx-editor/appName`. |
| `@rightkit/docx-editor/<path>.css` | Stylesheets shipped next to their components. |

## Depends on

`@rightkit/document-core`

## Peer dependencies

`react`, `react-dom`

## Editor adapter

The React adapter is this package's own patched copy of `@eigenpal/docx-editor-react@1.9.0`
(`src/upstream/eigenpal-docx-editor-react`, Apache-2.0; changes are listed in its `UPSTREAM.md`).
The pane renders its own toolbar through its `renderToolbar` prop and `DocxHostToolbarContext`.
A host needs no patch, alias or bundler rewrite, and does not install `@eigenpal/docx-editor-react`.

`@rightkit/docx-editor/styles.css` imports the adapter's stylesheet, so a host imports this one
file and does not import an editor stylesheet separately.

## Product name

User-facing copy reads the product name from `hostAppName()` (default `"App"`). The store is the one
in `@rightkit/document-core/host`, which this package's `appName` module re-exports: call
`configureDocumentHost({ appName, id })` (or `setHostAppName("Your App")`) once at startup, before
rendering, and every document package reads it.

## Host contract

Hosts bundle this package with Vite (the build keeps extensionless relative imports and asset imports
such as `?raw`). Tailwind hosts add `node_modules/@rightkit/docx-editor/dist/**/*.js` to their content globs.

## Testing

```sh
pnpm --dir packages/docx-editor test
```
