# @rightkit/mail-ui

Mail client UI: inbox, reader, compose editor, recipients, attachments, account switcher and the mail store.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.3.1 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/mail-ui` | Every module whose exported names do not collide (generated barrel). |
| `@rightkit/mail-ui/<path>` | Any module under `src/` by path without extension, e.g. `@rightkit/mail-ui/appName`. |
| `@rightkit/mail-ui/<path>.css` | Stylesheets shipped next to their components. |

## Peer dependencies

`react`, `@rightkit/react-shell`, `@rightkit/platform-ui`, `@rightkit/settings-ui` and `@rightkit/workspace-ui`.
The last four keep state the host shares (toast bus, Escape stack, contexts), so there must be one copy of each.

## Required host commands

`openExternal` calls `rk_shell_open_external` of `rightkit-tauri-shell`, which the host must register (0.8.15 does).
It refuses links longer than 4096 bytes.

`HeldWorkBar` (with `HeldWorkDialog`, over `useHeldWork`) calls `held_work_list`, `held_work_send_again` and
`held_work_discard`. The host mounts the bar. A host without the commands shows nothing. They are called only after
`app_lock_status` has answered that the app is unlocked, and a lock empties the list.

## Host data

Legal and version data stay in the host app. Alias `@rightkit-host` to the host project root
(Vite `resolve.alias`); the package imports `@rightkit-host/legal/legal-manifest.json`,
`@rightkit-host/src/generated/legal-contract.json`, `@rightkit-host/package.json` and
`@rightkit-host/legal/*.md?raw` where it needs them.

## Product name

User-facing copy reads the product name from `hostAppName()` (default `"App"`). Call
`setHostAppName("Your App")` (exported from the root and from `appName`) once at startup, before
rendering.

## Host configuration and headless models
`await configureMailHost({ ... })` once, before preferences are read and before the first use of the mail store.
It takes the product name, event, menu, scheme and storage names, the email document's look, the avatar palette
and optional `labels` (neutral English by default). A host that does not call it keeps the earlier values.

To draw a screen with its own markup, words and styles a host uses: `useComposeModel` with `useSend`,
`useRecipientField`, `useComposeEditor` with `ComposeEditorContent`, `useFindBar` with `useReaderFindProvider`,
`useAttachmentPreview` with `useAttachmentPdfPreview` and `AttachmentPdfViewer`, and `useAliasSignatureDraft`.
The email reader stays the package's `EmailFrame`, which owns the sandbox and content policy; restyle it with
`className` and `look`. All are root exports.

The other screens, also root exports:

- App: `useMailApp` (view, app lock, hash routes), `useMailBanners`, `useAppSwitcher`, `useAccountSwitcher`,
  `useMailSearchBox`, `useMailSidebar`, `useMailShortcuts`, `useShortcutHelp`, `useShortcutBindings`,
  `useBuildInfo` and `startMailStoreTrace`.
- List: `useInboxModel`, with `useThreadRow` for each row.
- Reader: `useReaderView`, `useReaderToolbar`, `useReaderMessage`, `useMessageMenu`.
- Over the window: `useMailContextMenu`, `useSendToasts`, `usePresendCheck`, `useOriginalMessage`.
- Settings: `useSettingsView`, `useAccountSettings`, `useReadingSettings`, `useNotificationSettings`,
  `useComposeDefaults`, `useAiSettings`, `usePrivacySettings`, `useLocalDataSettings`, `useSemanticSettings`,
  `useRuntimeHealth`, `useLabelVisibility`, `useVacationSettings`, `useForwardingSettings`, `useFilterSettings`,
  and `createMailSecrets` and `createSemanticModelsBackend` for the shared settings sections. Compose extras
  and storage stay on `@rightkit/mail-ui/compose-settings` and `/storage-settings`.
- `reportFailure` and `reportRenderError` for errors the host catches.

A model returns ids, states and actions. The host words the screen; only toasts, dialogs and errors the package
raises itself come from `labels`. That includes the refusals of `createMailSecrets` and
`createSemanticModelsBackend`: `secretCannotClear`, `modelIndexingStopped(code)` and `modelCannotRemove`.

A host that draws the package's dialogs mounts `useDialogModel()` once at its root: it returns `request` (with an
`id` to use as the key) and `resolve(value)`. A newer dialog resolves the open one as dismissed.

No package shortcut fires while a modal is open: an element with `aria-modal="true"`, as RightKit's modals have,
or a request of `useDialogModel`. A host's own modal must set the attribute.

`startPerfMonitor(perfEvent)` (both root exports) logs UI stalls, long tasks and heap growth to the sink passed in.

## Sidebar behavior

Import `useSidebarModel`, `buildLabelTree` and `SidebarModelOptions` from `@rightkit/mail-ui/sidebar` to compose a sidebar without importing the legacy view. The host supplies presentation, storage and transfer decoding.

## Appearance

Call `configureMailAppearance` once, alongside `initPreferences` and before any use of the shared mail store. Pass the host's presets, fonts, default IDs and storage keys. Apply the returned `bootTheme` before rendering and pass the returned `themeStore` to the shell. Keep preset names and picker presentation in the host. The shared store handles saved choices, legacy migration, system changes and native window appearance.

## Workspace views

The calendar, contacts, Drive, tasks and Meet views and their navs are `@rightkit/workspace-ui`'s, and they throw
at render without a `WorkspaceHostProvider`. This package supplies MailRight's host for them and ready wrappers:

- `CalendarView`, `TasksView`, `DriveView`, `ContactsView`, `MeetView` (root export): workspace-ui's views already
  inside the provider over `mailWorkspaceHost`. Mount or lazy-load these, not the bare views from workspace-ui:
  `lazy(() => import("@rightkit/mail-ui").then((m) => ({ default: m.CalendarView })))`.
- `MailWorkspaceProvider`: the provider over `mailWorkspaceHost`, for anything else from workspace-ui (navs,
  dialogs, `useDrive`). `Sidebar` renders the navs inside it.
- `mailWorkspaceHost` and `mailWorkspaceClient`: the host itself.

## Host contract

Hosts bundle this package with Vite (the build keeps extensionless relative imports and asset imports
such as `?raw`). Tailwind hosts add `node_modules/@rightkit/mail-ui/dist/**/*.js` to their content globs.

## Testing

```sh
pnpm --dir packages/mail-ui test
```

Modules left out of the root barrel because an export name collides with an earlier module
(import them by subpath): `lib/ipc/agentApprovals.ts`, `lib/ipc/agents.ts`, `lib/ipc/attachments.ts`, `lib/ipc/compose.ts`, `lib/ipc/legal.ts`, `lib/ipc/mail.ts`, `lib/ipc/people.ts`, `lib/ipc/pro.ts`, `lib/ipc/qaGate.ts`, `lib/ipc/qaMockMail.ts`, `lib/ipc/secure.ts`, `lib/ipc/semantic.ts`, `lib/ipc/system.ts`, `lib/ipc/workspace.ts`, `store/types.ts`
