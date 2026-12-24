# @rightkit/library-ui

The logic of a library list and reader over a host-supplied `LibrarySource` (the main entry holds no IPC), and of a download and transcription queue on `./queue`, which does call Tauri. No screens, styles or icons: the host draws its own.

| Item | Value |
|---|---|
| Where it runs | App webview (React hooks and rules) |
| Version | 0.4.0 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/library-ui` | The library contract (`LibrarySource`, `LibraryRow`, `LibraryDetail`, `LibraryQuery`), host configuration (`configureLibraryHost`), the list hooks and rules (`useLibraryActions`, `useLibraryQuery`, `useLibrarySelection`, `useGroupSelection`, `useOriginIcon`, date, name and export helpers) and the reader rules (find, SRT and transcript lines, view text, available views, word count, carousel slide text). `findLines` gives the lines of a transcript with unique keys and the query's matches numbered across them, capped. |
| `@rightkit/library-ui/tauri` | Tauri sources over the list and reader contract for dictation hosts: `deliveryLibrarySource` (delivery history) and `createFileTranscriptionPort`. Imports Tauri. |
| `@rightkit/library-ui/queue` | The logic of a download and transcription queue: controllers, hooks and rules (submit, drop and paste, sign-in, retry, history paging, the transcript reader's state), and the values of the history filter and sort menus and of the cookie-import browsers (`HISTORY_*`, `SIGN_IN_BROWSERS`). No screens, styles or copy: the host draws its own and supplies the words. Not IPC-free: this entry imports `@tauri-apps/api`, `@tauri-apps/plugin-dialog` and `@rightkit/tauri-shell`. |

## The contract

The main entry (`@rightkit/library-ui`) holds no IPC; only `./queue` does (above). The host implements
`LibrarySource` over its own store and maps each record to a `LibraryRow` (list) and `LibraryDetail` (reader). Only `query` and `copyText` are required; a host list and reader
hide what the source does not offer (`remove`, `update`, `exportAll`, `saveText`, `retention`, `recovery`,
`originIcon`, `detail`, `subscribe`).

```tsx
import { configureLibraryHost, useLibraryQuery } from "@rightkit/library-ui";

configureLibraryHost({ appName: "Your App", storageKeys: { skipDeleteConfirm: "your-app.skipDeleteConfirm" } });
```

A host list offers the origin filter by each origin's `label` and sends its `filterKey` as `LibraryQuery.origin`
(default: the label). A source that matches on its own key (a raw process name, an id) sets `filterKey`;
`deliveryRow` does. A row's `groupLabel` names its group where the group's own label does not.

## Host configuration

`configureLibraryHost({ appName?, storagePrefix?, storageKeys? })`: the product name in copy, and the browser-storage
keys the list keeps (`skipDeleteConfirm`, `groupSelection`, `recoveryDismissed`; default `rk-library.<key>`). A host
with stored choices passes its existing keys. The configuration is also importable alone from
`@rightkit/library-ui/host` for configuration alone.

## Peer dependencies

`react`, `react-dom`

## Host contract

Hosts bundle this package with Vite. It ships no stylesheet and no class names: nothing to add to Tailwind content
globs.
