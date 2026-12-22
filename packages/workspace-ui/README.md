# @rightkit/workspace-ui

Calendar, contacts, drive, tasks and meeting views, and their navs, for workspace-style apps. The views hold no
IPC, no store and no product name: they render over a typed client and state the host supplies.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.3.0 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/workspace-ui` | Views (`CalendarView`, `ContactsView`, `DriveView`, `TasksView`, `MeetView`, the calendar and Drive dialogs), navs (`CalendarNav`, `ContactsNav`, `DriveNav`, `TasksNav`), `useDrive`, the host contract, the data model, `Icon`, vCard and avatar helpers, calendar helpers. |
| `@rightkit/workspace-ui/models` | The headless models, for a host that draws its own screens: `useCalendarModel`, `useCalendarNavModel`, `useMiniMonthModel`, `useDriveModel`, `useDriveNavModel`, `useDriveActions`, `useTasksModel`, `useTasksNavModel`, `useContactsModel`, `useContactsNavModel`, `useMeetModel`, the grid, event-form and Drive file helpers, and `DEFAULT_WORKSPACE_LABELS`. No markup, styles or app wording. |
| `@rightkit/workspace-ui/client` | The data model (`CalEvent`, `DriveFile`, `ContactFull`, ...) and `WorkspaceClient`. |
| `@rightkit/workspace-ui/host` | `WorkspaceHost`, `WorkspaceHostProvider`, `useWorkspaceHost`, `useWorkspaceState`, `WorkspaceState`. |
| `@rightkit/workspace-ui/lib/avatar` | `colorFor`, `initialOf` (coloured-initial avatars). |
| `@rightkit/workspace-ui/lib/calendarUtils` | Day and week arithmetic, `rangeFor`, `eventDay`, `WEEKDAYS`. |

## Host contract

**The provider is required.** Every view and nav (`CalendarView`, `ContactsView`, `DriveView`, `TasksView`,
`MeetView`, the dialogs, `CalendarNav`, `ContactsNav`, `DriveNav`, `TasksNav`) and `useDrive` must render inside a
`<WorkspaceHostProvider host={host}>`. The types do not enforce it: a view rendered (or lazy-loaded) without the
provider type-checks and then throws at render with `MISSING_WORKSPACE_HOST_PROVIDER` ("missing
<WorkspaceHostProvider host={...}>"). Wrap each mount point, or one provider around all of them. `host` is a
`WorkspaceHost`:

| Field | What the host supplies |
|---|---|
| `client` | `WorkspaceClient`: every calendar, tasks, Drive, contacts and Meet call, plus `openExternal` and `saveTextDownload`, over the host's own transport. |
| `useState` | A selector hook over the host's state holding the `WorkspaceState` slices (`calendars`, `events`, `drivePath`, `taskLists`, ... with `set*` setters, and `activeAccount`). A zustand store with those fields satisfies it directly, so the host's other UI can share them. Pass the same function on every render: the models use it to tell which load is the newest. |
| `reportError`, `notify`, `dialog` | The host's error banner, toast, and confirm/prompt dialog. |
| `savePreference` | Persists `shownCals`, `calView`, `driveViewMode`. |
| `composeTo`, `linkIntoCompose` | Open a new message; put a Drive link into the open message (or a new one). |
| `saveDownload` | Saves (and may scan) a Drive download. |
| `openView` | Switches to another workspace view (Meet's "schedule" opens the calendar). |
| `AccountSwitcher` | Optional; shown in each view's header. |
| `look` | Optional `WorkspaceLook`: `icon(name)` replaces the views' glyphs, `avatarPalette` the avatar colours, `labels` any string the models produce. |

Every model needs the provider too. Call a model that loads data (`useCalendarModel`, `useDriveModel`,
`useTasksModel`, `useContactsModel`, `useContactsNavModel`) once per surface. A model's `labels` option wins over
`look.labels`, which wins over the neutral English defaults.

MailRight's host is `mailWorkspaceHost` in `@rightkit/mail-ui`, which also exports `MailWorkspaceProvider` (the
provider over that host) and the five views already wrapped in it (`CalendarView`, `TasksView`, `DriveView`,
`ContactsView`, `MeetView`); MailRight mounts those, not the bare views from this package.

Glyphs come from Lucide (`lucide-react`); the package imports no app's icon set. Hosts bundle the package with
Vite; Tailwind hosts add `node_modules/@rightkit/workspace-ui/dist/**/*.js` to their content globs.

## Testing

```sh
pnpm --dir packages/workspace-ui typecheck
```
