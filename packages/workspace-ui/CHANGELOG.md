# Changelog

## Unreleased

- `useFirstVisibleHour(ref, hourHeight)`: a day or week grid opens scrolled to the first visible hour. Moved from a host app; additive. Written, not compiled.

## 0.5.0

- `MonthCell.label`, the day in words.
- Written, not compiled. Field rules move into the models: `useDriveModel().queryKeyDown` and `share.emailKeyDown`, `useMeetModel().codeKeyDown` (Enter submits, but not while an input method is composing); `minCount` and `maxCount` on the event form model; `minuteOffset()` and `spanGeometry()` for a timed event's place in an hour column; `canEmail` on a contact row.
- Written, not compiled. Fix: "Ends after" takes 1 to 730 repeats (`repeatCount`, `MAX_REPEATS`). A blank field saved as one repeat and there was no upper limit; a new event now asks for a number (`calendarNeedsRepeatCount`), and `repeatRule()` throws for any other value.
- Written, not compiled. `meetInviteHtml()` builds the invite body from the host's sentences; `useImageFallback()` for a picture that may not load.
- Written, not compiled. Adds `driveThumbnailLink`, `eventTitle`, `chipTime`, `useCalendarNavModel().checkFor`, `useContactsNavModel().groupRows`, and `showUntil`, `showCount` and a weekday `initial` on the event form model.
- **Breaking**, data loss: `WorkspaceClient.mergeContacts`. Merging duplicates in Contacts deleted them after carrying over only their addresses and phone numbers, without organisation, notes, postal addresses and labels.
- **Breaking**, fix: `WorkspaceClient.updateEvent` takes an `EventPatch`, only what the user changed. Editing an event emptied its description and location, reset the guests' answers, and, for a whole series, dropped the events before the one that was open. The form's all-day end is the last day; a one-day event used to be sent without a length.
- Export `useFilePicker` and `useFileDrop`, the file input and drop zone the Drive, Drive nav and Contacts views take files through. Each resets the input after a pick, so the same file can be chosen again.
- Export `useOpenMenu`, which tracks the one open item menu and the element it hangs from.
- Export `useOpenLink`, which opens a link in the browser and reports a failure to the host.
- Export `driveRowDate`, the modified date a Drive row shows.
- Export `laneGeometry` (a timed event's left edge and width, as percentages of its column), `dayEventCap` (the events a month day shows and how many it hides) and `MONTH_DAY_EVENT_CAP` (4).

## 0.4.0

- **Breaking:** `driveUpload` takes the file as base64, and a file over 45 MB is refused before it is read.
- `eventSeed` takes an optional `start` for the new-event form.
- **Breaking:** the views, navs, glyphs (`icons`) and `useDrive` left the package; the app draws its own over `./models`. `lucide-react` and `@rightkit/react-shell` are no longer dependencies.
- **Breaking:** `WorkspaceLook.icon` is optional and takes any name.
- Export `escapeHtml`.

## 0.3.0

- Add headless models at `@rightkit/workspace-ui/models` for hosts that draw their own calendar, Drive, tasks, contacts and Meet screens. The packaged views now render over the same models.
- A local edit supersedes an unanswered load, so an older list no longer replaces a newer change. Switching accounts resets the selected calendar, drops calendars the account lacks and closes open dialogs.
- Escape the meeting link and code in the invitation text.
- **Breaking:** `@rightkit/react-shell` and `@rightkit/settings-ui` are peers now, so the host resolves one copy of each.

## 0.2.1

- The views and navs need `WorkspaceHostProvider` and throw at render without it, although they type-check. The README now says the provider is required, and the thrown error names exactly what is missing: `MISSING_WORKSPACE_HOST_PROVIDER` (new export), "missing <WorkspaceHostProvider host={...}> (exported by @rightkit/workspace-ui)", with the views and navs that need it and MailRight's ready wrapper (`@rightkit/mail-ui` `MailWorkspaceProvider` and wrapped views). No behaviour change otherwise.

## 0.2.0 (unpublished)

Taken on the recommended option of the shape review, pending the owner's confirmation.

- BREAKING: the views render over a host the app supplies (`WorkspaceHostProvider`, `WorkspaceHost`) and import
  nothing from `@rightkit/mail-ui`: no store, hooks, IPC, icons or account switcher of the mail app. Calls go
  through the typed `WorkspaceClient`; shared state through the host's `useState` selector over the
  `WorkspaceState` slices; errors, notices, dialogs, preferences, compose, downloads and view switches through
  host actions; the account switcher is an optional host component.
- Moved here from `@rightkit/mail-ui` (deleted there): the Drive, calendar, contacts and tasks navs, `useDrive`,
  the calendar helpers (`calendarUtils`, `WEEKDAYS`), the avatar helpers (`colorFor`, `initialOf`) and the
  workspace data model (`CalEvent`, `DriveFile`, `ContactFull`, `EventForm`, ...). mail-ui imports them from here.
- Glyphs from `lucide-react` (`Icon`), not the mail app's icon set.
- Emailing a contact opens a new message through `composeTo` without switching the host to its inbox first.
- Dependencies: `@rightkit/mail-ui` removed; `lucide-react` added. New subpath exports `./client`, `./host`,
  `./lib/avatar`, `./lib/calendarUtils`.

## 0.1.0

- First release. Calendar, contacts, drive, tasks and meeting views for workspace-style apps.
