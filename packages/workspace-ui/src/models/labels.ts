// Every string the workspace models produce. Defaults are neutral English; a host replaces any of them through
// `WorkspaceLook.labels` or a model's `labels` option. Static page text (headings, buttons) is the host's own.
import { useWorkspaceLook } from "../host.js";
import { meetInviteHtml } from "../lib/html.js";

export interface CalendarLabels {
  calendarViewMonth: string;
  calendarViewWeek: string;
  calendarViewDay: string;
  calendarDayTitle(day: Date): string;
  calendarMonthTitle(month: Date): string;
  calendarWeekTitle(start: Date, end: Date): string;
  /** Sunday first. */
  calendarWeekdays: readonly string[];
  /** Sunday first. */
  calendarMiniWeekdays: readonly string[];
  calendarHour(hour: number): string;
  calendarUntitled: string;
  calendarMoreEvents(count: number): string;
  calendarOnlineMarker: string;
  calendarEventWhenDate(day: Date): string;
  calendarAllDay: string;
  calendarRepeats: string;
  calendarGuests(count: number): string;
  calendarEditTitle: string;
  calendarNewTitle: string;
  calendarSave: string;
  calendarCreate: string;
  calendarRepeatNone: string;
  calendarRepeatDaily: string;
  calendarRepeatWeekly: string;
  calendarRepeatMonthly: string;
  calendarRepeatYearly: string;
  /** Keyed by RRULE BYDAY code. */
  calendarByday: Readonly<Record<string, string>>;
  calendarEndsNever: string;
  calendarEndsOnDate: string;
  calendarEndsAfter: string;
  calendarRecurEditTitle: string;
  calendarRecurDeleteTitle: string;
  calendarRecurPrompt(summary: string): string;
  calendarRecurOne: string;
  calendarRecurFollowing: string;
  calendarRecurAll: string;
  calendarConfirmDelete(summary: string): string;
  calendarNeedsTitleAndStart: string;
  calendarNeedsRepeatCount: string;
  calendarNeedsGuests: string;
  calendarCheckingAvailability: string;
  calendarAllFree: string;
  calendarBusyGuests(guests: string[]): string;
  calendarEventCreated: string;
  calendarEventUpdated: string;
  calendarEventDeleted: string;
  calendarSeriesTruncated: string;
  calendarResponded(response: string): string;
  calendarAllCalendars: string;
  calendarCombineAll: string;
  calendarShowOnly(name: string): string;
}

export interface DriveLabels {
  driveRootName: string;
  driveRootChoice: string;
  driveShelfRecent: string;
  driveShelfShared: string;
  driveShelfStarred: string;
  driveShelfTrash: string;
  driveTypeAll: string;
  driveTypeFolders: string;
  driveTypeDocuments: string;
  driveTypeSpreadsheets: string;
  driveTypePresentations: string;
  driveTypePdfs: string;
  driveTypeImages: string;
  driveTypeVideos: string;
  driveViewList: string;
  driveViewGrid: string;
  driveDropHint(folderName: string): string;
  driveEmptyTrash: string;
  driveEmptySearch: string;
  driveEmpty: string;
  driveStorageUsed(used: string, limit: string | null): string;
  drivePreviewAction: string;
  driveOpenExternal: string;
  driveDownloadAction: string;
  driveInsertLink: string;
  driveRenameAction: string;
  driveMoveAction: string;
  driveShareAction: string;
  driveTrashAction: string;
  driveMoveTitle(name: string): string;
  driveShareTitle(name: string): string;
  driveRoleReader: string;
  driveRoleCommenter: string;
  driveRoleWriter: string;
  drivePersonUnknown: string;
  driveNewFolderPrompt: string;
  driveFolderCreated: string;
  driveUploaded(count: number): string;
  driveRenamePrompt: string;
  driveRenamed: string;
  driveConfirmTrash(name: string): string;
  driveTrashed: string;
  driveNoShareLink: string;
  driveUnsafeShareLink: string;
  driveLinked(name: string, inserted: boolean): string;
  driveMoved(folderName: string): string;
  driveShared(email: string, role: string): string;
  driveAccessRemoved: string;
}

export interface TasksLabels {
  taskUntitled: string;
  taskDue(date: string): string;
  taskNewListPrompt: string;
  taskListCreated: string;
  taskRenameListPrompt: string;
  taskConfirmDeleteList(title: string): string;
  taskListDeleted: string;
  taskClearedCompleted(listTitle: string): string;
  taskNeedsTitle: string;
}

export interface ContactsLabels {
  contactNoName: string;
  contactEmptySearch: string;
  contactEmpty: string;
  contactCopies(count: number, email: string): string;
  contactNewTitle: string;
  contactEditTitle: string;
  contactSave: string;
  contactCreate: string;
  contactNeedsNameOrEmail: string;
  contactSaved: string;
  contactCreated: string;
  contactDeleted: string;
  contactConfirmDelete(name: string): string;
  contactExported(count: number): string;
  contactNoneInFile: string;
  contactConfirmImport(count: number, account: string): string;
  contactImported(done: number, total: number): string;
  contactNoDuplicates: string;
  contactConfirmMerge(count: number, name: string): string;
  contactMerged: string;
}

export interface MeetLabels {
  meetNew: string;
  meetCreating: string;
  meetReady(code: string): string;
  meetInviteSubject: string;
  /** HTML body of the invitation message. */
  meetInviteBody(uri: string, code: string): string;
  meetLinkAdded: string;
  meetInvalidCode: string;
  meetSeedTitle: string;
}

export type WorkspaceLabels = CalendarLabels & DriveLabels & TasksLabels & ContactsLabels & MeetLabels;

const WEEKDAY_SHORT = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

export const DEFAULT_WORKSPACE_LABELS: WorkspaceLabels = {
  calendarViewMonth: "Month",
  calendarViewWeek: "Week",
  calendarViewDay: "Day",
  calendarDayTitle: (d) => d.toLocaleDateString([], { weekday: "long", month: "long", day: "numeric", year: "numeric" }),
  calendarMonthTitle: (d) => d.toLocaleDateString([], { month: "long", year: "numeric" }),
  calendarWeekTitle: (s, e) =>
    s.getMonth() === e.getMonth()
      ? `${s.toLocaleDateString([], { month: "long" })} ${s.getDate()}–${e.getDate()}, ${e.getFullYear()}`
      : `${s.toLocaleDateString([], { month: "short", day: "numeric" })} – ${e.toLocaleDateString([], { month: "short", day: "numeric", year: "numeric" })}`,
  calendarWeekdays: WEEKDAY_SHORT,
  calendarMiniWeekdays: ["S", "M", "T", "W", "T", "F", "S"],
  calendarHour: (h) => `${(h % 12) || 12} ${h < 12 ? "AM" : "PM"}`,
  calendarUntitled: "(no title)",
  calendarMoreEvents: (n) => `+${n} more`,
  calendarOnlineMarker: "Video call",
  calendarEventWhenDate: (d) => d.toLocaleDateString([], { weekday: "long", month: "long", day: "numeric" }),
  calendarAllDay: "all day",
  calendarRepeats: "repeats",
  calendarGuests: (n) => `${n} guest${n > 1 ? "s" : ""}`,
  calendarEditTitle: "Edit event",
  calendarNewTitle: "New event",
  calendarSave: "Save",
  calendarCreate: "Create",
  calendarRepeatNone: "Does not repeat",
  calendarRepeatDaily: "Daily",
  calendarRepeatWeekly: "Weekly",
  calendarRepeatMonthly: "Monthly",
  calendarRepeatYearly: "Yearly",
  calendarByday: { MO: "Mon", TU: "Tue", WE: "Wed", TH: "Thu", FR: "Fri", SA: "Sat", SU: "Sun" },
  calendarEndsNever: "Never",
  calendarEndsOnDate: "On date",
  calendarEndsAfter: "After…",
  calendarRecurEditTitle: "Edit recurring event",
  calendarRecurDeleteTitle: "Delete recurring event",
  calendarRecurPrompt: (summary) => `“${summary}” repeats. Apply to:`,
  calendarRecurOne: "This event",
  calendarRecurFollowing: "This and following events",
  calendarRecurAll: "All events",
  calendarConfirmDelete: (summary) => `Delete "${summary}"? Guests will be notified.`,
  calendarNeedsTitleAndStart: "Event needs a title and start time.",
  calendarNeedsRepeatCount: "Enter a number of repeats from 1 to 730.",
  calendarNeedsGuests: "Add guests first.",
  calendarCheckingAvailability: "Checking…",
  calendarAllFree: "All guests are free.",
  calendarBusyGuests: (guests) => `Busy: ${guests.join(", ")}`,
  calendarEventCreated: "Event created",
  calendarEventUpdated: "Event updated",
  calendarEventDeleted: "Event deleted",
  calendarSeriesTruncated: "This and following events removed",
  calendarResponded: (response) => `RSVP: ${response}`,
  calendarAllCalendars: "All calendars",
  calendarCombineAll: "Combine all calendars into one view",
  calendarShowOnly: (name) => `Show only ${name}`,

  driveRootName: "My files",
  driveRootChoice: "My files (root)",
  driveShelfRecent: "Recent",
  driveShelfShared: "Shared with me",
  driveShelfStarred: "Starred",
  driveShelfTrash: "Trash",
  driveTypeAll: "All types",
  driveTypeFolders: "Folders",
  driveTypeDocuments: "Documents",
  driveTypeSpreadsheets: "Spreadsheets",
  driveTypePresentations: "Presentations",
  driveTypePdfs: "PDFs",
  driveTypeImages: "Images",
  driveTypeVideos: "Video",
  driveViewList: "List view",
  driveViewGrid: "Grid view",
  driveDropHint: (folder) => `Drop files to upload to ${folder}`,
  driveEmptyTrash: "Trash is empty.",
  driveEmptySearch: "No matching files.",
  driveEmpty: "Nothing here yet.",
  driveStorageUsed: (used, limit) => `${used} ${limit ? `of ${limit} used` : "used"}`,
  drivePreviewAction: "Preview",
  driveOpenExternal: "Open in browser",
  driveDownloadAction: "Download",
  driveInsertLink: "Insert link in email",
  driveRenameAction: "Rename",
  driveMoveAction: "Move",
  driveShareAction: "Share",
  driveTrashAction: "Move to trash",
  driveMoveTitle: (name) => `Move “${name}” to…`,
  driveShareTitle: (name) => `Share “${name}”`,
  driveRoleReader: "Viewer",
  driveRoleCommenter: "Commenter",
  driveRoleWriter: "Editor",
  drivePersonUnknown: "—",
  driveNewFolderPrompt: "New folder name",
  driveFolderCreated: "Folder created",
  driveUploaded: (n) => `Uploaded ${n} file${n > 1 ? "s" : ""}`,
  driveRenamePrompt: "Rename to",
  driveRenamed: "Renamed",
  driveConfirmTrash: (name) => `Move "${name}" to trash? You can restore it later.`,
  driveTrashed: "Moved to trash",
  driveNoShareLink: "That item has no shareable link.",
  driveUnsafeShareLink: "That item's link is not a secure web address, so it was not inserted.",
  driveLinked: (name, inserted) => (inserted ? `Linked ${name}` : `Linked ${name} into a new email`),
  driveMoved: (folder) => `Moved to ${folder}`,
  driveShared: (email, role) => `Shared with ${email} (${role})`,
  driveAccessRemoved: "Access removed",

  taskUntitled: "(untitled)",
  taskDue: (date) => `due ${date}`,
  taskNewListPrompt: "New list name",
  taskListCreated: "List created",
  taskRenameListPrompt: "Rename list",
  taskConfirmDeleteList: (title) => `Delete the list "${title}" and all its tasks? This cannot be undone.`,
  taskListDeleted: "List deleted",
  taskClearedCompleted: (title) => `Cleared completed in ${title}`,
  taskNeedsTitle: "Task needs a title.",

  contactNoName: "(no name)",
  contactEmptySearch: "No matching contacts.",
  contactEmpty: "No contacts yet.",
  contactCopies: (n, email) => `${n} copies · ${email}`,
  contactNewTitle: "New contact",
  contactEditTitle: "Edit contact",
  contactSave: "Save",
  contactCreate: "Create",
  contactNeedsNameOrEmail: "A contact needs at least a name or an email.",
  contactSaved: "Contact saved",
  contactCreated: "Contact created",
  contactDeleted: "Contact deleted",
  contactConfirmDelete: (name) => `Delete "${name}"? Moves to the contact trash (30-day undo).`,
  contactExported: (n) => `Exported ${n} contacts`,
  contactNoneInFile: "No contacts found in that file.",
  contactConfirmImport: (n, account) => `Import ${n} contact(s) into ${account}?`,
  contactImported: (done, total) => `Imported ${done} of ${total} contacts`,
  contactNoDuplicates: "No duplicate contacts found",
  contactConfirmMerge: (n, name) => `Merge ${n} duplicate(s) into "${name}"? Pictures of the duplicates are not kept.`,
  contactMerged: "Merged duplicates",

  meetNew: "New meeting",
  meetCreating: "Creating…",
  meetReady: (code) => `Meeting ready · ${code}`,
  meetInviteSubject: "Meeting invitation",
  meetInviteBody: (uri, code) =>
    meetInviteHtml({ intro: "You're invited to a video call.", join: "Join", code: "Meeting code" }, uri, code),
  meetLinkAdded: "Meeting link added to a new email",
  meetInvalidCode: "Enter a valid meeting code or link (e.g. abc-defg-hij).",
  meetSeedTitle: "Meeting",
};

export interface WorkspaceModelOptions {
  /** Overrides the host's `look.labels` and the neutral defaults. */
  labels?: Partial<WorkspaceLabels>;
}

/** Neutral defaults, then the host's `look.labels`, then `labels`. Works with or without a provider. */
export function useWorkspaceLabels(labels?: Partial<WorkspaceLabels>): WorkspaceLabels {
  const look = useWorkspaceLook();
  return { ...DEFAULT_WORKSPACE_LABELS, ...look?.labels, ...labels };
}
