# @rightkit/workspace-ui

Headless calendar, contacts, drive, tasks and meeting models for workspace-style apps. The app draws the screens. The
package holds no IPC, no store and no product name: the models run over a typed client and state the host supplies.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.4.1 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/workspace-ui` | The client types, the host contract, the models, `escapeHtml`, vCard, avatar and calendar helpers. |
| `@rightkit/workspace-ui/models` | The headless models: `useCalendarModel`, `useCalendarNavModel`, `useMiniMonthModel`, `useDriveModel`, `useDriveNavModel`, `useDriveActions`, `useTasksModel`, `useTasksNavModel`, `useContactsModel`, `useContactsNavModel`, `useMeetModel`, the grid, event-form and Drive file helpers, and `DEFAULT_WORKSPACE_LABELS`. No markup, styles or app wording. |
| `@rightkit/workspace-ui/client` | The data model (`CalEvent`, `DriveFile`, `ContactFull`, ...) and `WorkspaceClient`. |
| `@rightkit/workspace-ui/host` | `WorkspaceHost`, `WorkspaceHostProvider`, `useWorkspaceHost`, `useWorkspaceState`, `useWorkspaceClient`, `useWorkspaceLook`, `HostAccountSwitcher`, `WorkspaceState`. |
| `@rightkit/workspace-ui/lib/avatar` | `colorFor`, `initialOf` (coloured-initial avatars). |
| `@rightkit/workspace-ui/lib/calendarUtils` | Day and week arithmetic, `rangeFor`, `eventDay`, `WEEKDAYS`. |

## Host contract

**The provider is required.** Every model and `HostAccountSwitcher` must render inside a
`<WorkspaceHostProvider host={host}>`. The types do not enforce it: without the provider they type-check and then
throw at render with `MISSING_WORKSPACE_HOST_PROVIDER` ("missing <WorkspaceHostProvider host={...}>"). Wrap each
mount point, or one provider around all of them. `host` is a `WorkspaceHost`:

| Field | What the host supplies |
|---|---|
| `client` | `WorkspaceClient`: every calendar, tasks, Drive, contacts and Meet call, plus `openExternal` and `saveTextDownload`, over the host's own transport. |
| `useState` | A selector hook over the host's state holding the `WorkspaceState` slices (`calendars`, `events`, `drivePath`, `taskLists`, ... with `set*` setters, and `activeAccount`). A zustand store with those fields satisfies it directly, so the host's other UI can share them. Pass the same function on every render: the models use it to tell which load is the newest. |
| `reportError`, `notify`, `dialog` | The host's error banner, toast, and confirm/prompt dialog. |
| `savePreference` | Persists `shownCals`, `calView`, `driveViewMode`. |
| `composeTo`, `linkIntoCompose` | Open a new message; put a Drive link into the open message (or a new one). |
| `saveDownload` | Saves (and may scan) a Drive download. |
| `openView` | Switches to another workspace view (Meet's "schedule" opens the calendar). |
| `AccountSwitcher` | Optional; what `HostAccountSwitcher` renders. |
| `look` | Optional `WorkspaceLook`: `avatarPalette` the avatar colours, `labels` any string the models produce, and an optional `icon(name)` for the app's own glyphs. |

Call a model that loads data (`useCalendarModel`, `useDriveModel`, `useTasksModel`, `useContactsModel`,
`useContactsNavModel`) once per surface. A model's `labels` option wins over `look.labels`, which wins over the
neutral English defaults.

`@rightkit/mail-ui` exports a ready host (`mailWorkspaceHost`) and `MailWorkspaceProvider` over it.

## Testing

```sh
pnpm --dir packages/workspace-ui typecheck
```
