// Every piece of text the headless models and hooks produce. A host overrides any of it through
// configureMailHost({ labels }); the defaults are neutral English and name no product. Static words
// of a screen (button captions, headings, placeholders) are not here: the host writes its own markup.
// The held-work ones are the exception, because the package draws that bar and dialog itself.
import type { SemanticState } from "./ipc/semantic.js";

export interface MailLabels {
  composeFileTooLarge(name: string, maxMb: number): string;
  composeFileUnreadable(name: string): string;
  composeDriveNeedsAccount: string;
  composeDriveRoot: string;
  composeDriveAttached(filename: string): string;
  composeGroupEmpty(name: string): string;
  composeGroupNotAdded(name: string): string;
  composeAttachmentMissed(names: string): string;
  composeAttachmentsTooLarge(name: string, maxMb: number): string;
  /** A forward opened without files of the original: their names, or null when they could not be listed. */
  composeForwardFilesLeft(names: string | null): string;
  composeAiNotApplied: string;
  draftNotStored(textKept: boolean): string;
  composeGroupAdded(count: number, name: string): string;
  composeAiProofread: string;
  composeAiShorter: string;
  composeAiWarmer: string;
  composeAiMoreDirect: string;
  composeScheduleNeedsTime: string;

  sendNeedsRecipient: string;
  sendInvalidRecipient(entry: string): string;
  draftDiscardConfirm: string;
  draftDiscardFailed(error: string): string;
  draftKeptLocally(error: string): string;
  draftImagesUnreadable: string;
  sendDone: string;
  sendScheduled: string;
  scheduleNeedsRecipient: string;
  scheduleNeedsFutureTime: string;
  draftSaving: string;
  draftSaved: string;
  sendWarnNoSubject: string;
  sendWarnNoAttachment: string;
  sendWarnManyRecipients(count: number): string;
  sendWarnExternal(domain: string, count: number): string;

  editorBody: string;
  editorLinkPrompt: string;

  previewSheetTooLarge(maxMb: number): string;
  previewSheetNameCsv: string;
  previewSheetNameTsv: string;
  previewTruncated: string;
  previewPdfTruncated(shown: number, total: number): string;
  /** The spreadsheet preview's note when it shows less than the sheet holds; `columnLimit` is null when no columns were cut. */
  previewSheetRows(shown: number, total: number, columnLimit: number | null): string;

  emailShowQuoted: string;

  noSubject: string;
  undo: string;
  sendPending: string;
  downloadRiskyConfirm(name: string): string;
  downloadScanning(name: string): string;
  downloadThreat(name: string): string;
  downloadClean(name: string): string;
  downloadNotScanned(name: string): string;
  attachmentNotFound(name: string): string;
  savedToDrive(name: string): string;
  /** Undo toast after an action on selected threads. */
  bulkDone(action: string, count: number): string;
  threadDraftDiscarded: string;
  threadArchived: string;
  threadTrashed: string;
  threadSpammed: string;
  threadMoved: string;
  threadSnoozed: string;
  conversationMuted: string;
  conversationUnmuted: string;
  tasksListMissing: string;
  taskAdded: string;
  blockSenderConfirm(address: string): string;
  senderSkipsInbox(address: string): string;
  labelNewPrompt: string;
  labelRenamePrompt: string;
  labelFallbackName: string;
  labelDeleteConfirm(name: string): string;
  labelAdded(name: string): string;
  dragUnreadable: string;
  snoozeNeedsTime: string;
  snoozeInvalidTime: string;
  snoozeNeedsFutureTime: string;
  meaningEmptyNote: string;
  meaningErrorNote: string;
  preferenceNotSaved(message: string): string;

  accountNameEmpty: string;
  accountUpdated: string;
  accountRemoveConfirm(accountId: string): string;
  filterNeedsCriterion: string;
  filterCreated: string;
  filterSaved: string;
  vacationNeedsText: string;
  vacationDatesReversed: string;
  vacationSaved: string;
  appLockEnabled(provider: string): string;
  appLockDisabled: string;
  imageCacheCleared(count: number): string;
  attachmentCacheCleared(count: number): string;
  keyRotateConfirm: string;
  keyRotated: string;
  pathCopied: string;
  pathNotCopied: string;
  aiSettingsSaved: string;
  aiKeySaved: string;
  translateKeySaved: string;
  secretUnknown: string;
  secretCannotClear: string;
  modelName: string;
  modelDescription: string;
  modelIndexingStopped(code: string | null): string;
  modelUnsupported: string;
  modelNoSource: string;
  modelCannotCancel: string;
  modelCannotRemove: string;

  /** The sender line's badge; `authTitle` is its tooltip. */
  authVerified: string;
  authFailed: string;
  authTitle(spf: string, dkim: string, dmarc: string): string;
  /** A Gmail system label or category, by id; `name` is the package's wording. */
  systemLabelName(id: string, name: string): string;
  /** The semantic search status line; `state` is null while the first answer is loading. */
  semanticStatus(state: SemanticState | null, text: string): string;
  /** A shortcut's title and its group's heading; `title` and `group` are the package's wording. */
  shortcutTitle(id: string, title: string): string;
  shortcutGroup(group: string): string;
  searchCoverage(downloaded: number, total: number, active: boolean): string;

  /** What a reply or forward writes into the message body and subject. */
  replySubject(subject: string): string;
  forwardSubject(subject: string): string;
  replyQuoteHeader(when: string, who: string): string;
  forwardMarker: string;
  forwardFields(fromName: string, fromAddr: string, date: string, subject: string, to: string): string;

  heldSummary(messages: number, changes: number): string;
  heldReview: string;
  heldTitle: string;
  heldWarning: string;
  heldSendAgain: string;
  heldDiscard: string;
  heldDiscardConfirm(subject: string): string;
  heldClose: string;
  heldNoRecipient: string;
  heldRecipient(to: string): string;
  heldAccount(accountId: string): string;
  /** `when` is the original scheduled time, or null when the message had none. */
  heldScheduled(when: string | null): string;
  heldQueued(when: string): string;
  heldChange(opClass: string, added: string[], removed: string[]): string;
}

export const defaultMailLabels: Readonly<MailLabels> = {
  composeFileTooLarge: (name, maxMb) => `${name} is too large (max ${maxMb} MB).`,
  composeFileUnreadable: (name) => `Could not read ${name}.`,
  composeDriveNeedsAccount: "Pick an account before attaching from Drive.",
  composeDriveRoot: "My Drive",
  composeDriveAttached: (filename) => `Attached ${filename} from Drive`,
  composeGroupEmpty: (name) => `"${name}" has no members with email addresses.`,
  composeGroupNotAdded: (name) => `"${name}" was not added: its draft is no longer open.`,
  composeAttachmentMissed: (names) => `${names} was not attached: its draft was closed before the file was ready.`,
  composeAttachmentsTooLarge: (name, maxMb) => `${name} was not attached: files on one message can total ${maxMb} MB.`,
  composeForwardFilesLeft: (names) =>
    names === null
      ? "The original message's files were not attached: they could not be listed."
      : `Not attached to this forward: ${names}. Attach these yourself before sending.`,
  composeAiNotApplied: "The rewrite was not applied because the message has changed or another draft is open now.",
  draftNotStored: (textKept) =>
    textKept
      ? "The draft's files could not be saved on this computer; only its text is saved. Remove some files before you quit."
      : "The draft could not be saved on this computer. Copy its text before you quit.",
  composeGroupAdded: (count, name) => `Added ${count} from ${name}`,
  composeAiProofread: "Proofread",
  composeAiShorter: "Make shorter",
  composeAiWarmer: "Warmer",
  composeAiMoreDirect: "More direct",
  composeScheduleNeedsTime: "Pick a time to schedule.",

  sendNeedsRecipient: "Add a recipient before sending.",
  sendInvalidRecipient: (entry) => `"${entry}" is not a valid email address.`,
  draftDiscardConfirm: "Discard this draft? Its text and attachments will be deleted.",
  draftDiscardFailed: (error) => `The draft could not be removed from Gmail: ${error}`,
  draftKeptLocally: (error) => `Gmail did not save the draft. It is kept on this computer. ${error}`,
  draftImagesUnreadable: "The draft's images could not all be read, so it was not opened. It is unchanged in Gmail.",
  sendDone: "Message sent",
  sendScheduled: "Send scheduled",
  scheduleNeedsRecipient: "Add a recipient before scheduling.",
  scheduleNeedsFutureTime: "Pick a future time to schedule.",
  draftSaving: "Saving draft…",
  draftSaved: "Draft saved",
  sendWarnNoSubject: "This message has no subject.",
  sendWarnNoAttachment: "You mention an attachment, but nothing is attached.",
  sendWarnManyRecipients: (count) => `This message goes to ${count} recipients.`,
  sendWarnExternal: (domain, count) => `Sending outside ${domain} — ${count} external recipient${count > 1 ? "s" : ""}.`,

  editorBody: "Message body",
  editorLinkPrompt: "Link URL (https://…)",

  previewSheetTooLarge: (maxMb) => `Preview unavailable for files over ${maxMb} MB.`,
  previewSheetNameCsv: "Sheet 1 (CSV)",
  previewSheetNameTsv: "Sheet 1 (TSV)",
  previewTruncated: "[Preview truncated]",
  previewPdfTruncated: (shown, total) => `Showing first ${shown} of ${total} pages.`,
  previewSheetRows: (shown, total, columnLimit) =>
    `Showing ${shown} of ${total} rows${columnLimit ? `, first ${columnLimit} columns` : ""}`,

  emailShowQuoted: "Show quoted text",

  noSubject: "(no subject)",
  undo: "Undo",
  sendPending: "Sending...",
  downloadRiskyConfirm: (name) => `"${name}" is an executable or script type that can harm your computer. Download anyway?`,
  downloadScanning: (name) => `Saved ${name} — scanning…`,
  downloadThreat: (name) => `Warning: Antivirus scan flagged a threat in ${name}.`,
  downloadClean: (name) => `Saved ${name} (no threat found)`,
  downloadNotScanned: (name) => `Saved ${name} (AV scan unavailable)`,
  attachmentNotFound: (name) => `Attachment not found: ${name}`,
  savedToDrive: (name) => `Saved ${name} to Drive`,
  bulkDone: (action, count) => {
    const done: Record<string, string> = {
      archive: "Archived",
      trash: "Moved to Trash",
      untrash: "Restored",
      spam: "Reported spam",
      unspam: "Moved to Inbox",
      unarchive: "Moved to Inbox",
      read: "Marked read",
      unread: "Marked unread",
      star: "Starred",
      unstar: "Unstarred",
      mute: "Muted",
      label: "Labelled",
      move: "Moved",
      important: "Marked important",
      notImportant: "Marked not important",
      snooze: "Snoozed",
      unsnooze: "Moved to Inbox",
    };
    return `${done[action] ?? ""} ${count}`;
  },
  threadDraftDiscarded: "Draft discarded",
  threadArchived: "Archived",
  threadTrashed: "Moved to Trash",
  threadSpammed: "Reported spam",
  threadMoved: "Moved",
  threadSnoozed: "Snoozed",
  conversationMuted: "Conversation muted",
  conversationUnmuted: "Conversation unmuted",
  tasksListMissing: "No Google Tasks list found for this account.",
  taskAdded: "Added to Tasks",
  blockSenderConfirm: (address) => `Block ${address}? Future mail from them will be sent to Trash.`,
  senderSkipsInbox: (address) => `Future mail from ${address} will skip the Inbox`,
  labelNewPrompt: "New label name (use Parent/Child to nest)",
  labelRenamePrompt: "Rename label",
  labelFallbackName: "this label",
  labelDeleteConfirm: (name) => `Delete "${name}"? It's removed from all messages — the messages themselves stay.`,
  labelAdded: (name) => `Added label ${name}`,
  dragUnreadable: "Could not read the dragged thread.",
  snoozeNeedsTime: "Pick a date and time to snooze until.",
  snoozeInvalidTime: "Invalid date format.",
  snoozeNeedsFutureTime: "Snooze time must be in the future.",
  meaningEmptyNote: "Nothing matched by meaning; showing keyword results.",
  meaningErrorNote: "Meaning search is unavailable; showing keyword results.",
  preferenceNotSaved: (message) => `A setting could not be saved: ${message}`,

  accountNameEmpty: "Display name cannot be empty.",
  accountUpdated: "Account updated",
  accountRemoveConfirm: (accountId) =>
    `Remove ${accountId}? This signs the account out and deletes its locally stored mail from this device. You can reconnect later, but it will re-sync from scratch.`,
  filterNeedsCriterion: "Add at least one criterion (from / to / subject / words / attachment).",
  filterCreated: "Filter created",
  filterSaved: "Filter saved",
  vacationNeedsText: "Add a subject or a message before turning the vacation responder on.",
  vacationDatesReversed: "Vacation start date must be on or before the end date.",
  vacationSaved: "Vacation responder saved",
  appLockEnabled: (provider) => `${provider} app lock enabled`,
  appLockDisabled: "App lock disabled",
  imageCacheCleared: (count) => `Cleared ${count} cached image file${count === 1 ? "" : "s"}`,
  attachmentCacheCleared: (count) => `Cleared ${count} cached attachment file${count === 1 ? "" : "s"}`,
  keyRotateConfirm: "Rotate the database encryption key now? This re-encrypts the local database.",
  keyRotated: "Encryption key rotated",
  pathCopied: "Path copied",
  pathNotCopied: "Could not copy the path",
  aiSettingsSaved: "AI settings saved",
  aiKeySaved: "AI key saved",
  translateKeySaved: "Translation key saved",
  secretUnknown: "Unknown credential.",
  secretCannotClear: "A saved key cannot be removed yet. Save a new value to replace it.",
  modelName: "Semantic search model",
  modelDescription: "Finds mail by meaning. Runs on this computer.",
  modelIndexingStopped: (code) =>
    code ? `Indexing stopped (${code}). Restart the app to try again.` : "Indexing stopped. Restart the app to try again.",
  modelUnsupported: "Not available on this computer yet.",
  modelNoSource: "No install source in this build.",
  modelCannotCancel: "A model download cannot be cancelled here.",
  modelCannotRemove: "This model cannot be removed.",

  authVerified: "Verified",
  authFailed: "Failed auth",
  authTitle: (spf, dkim, dmarc) => `SPF ${spf} · DKIM ${dkim} · DMARC ${dmarc}`,
  systemLabelName: (_id, name) => name,
  semanticStatus: (_state, text) => text,
  shortcutTitle: (_id, title) => title,
  shortcutGroup: (group) => group,
  searchCoverage: (downloaded, total, active) =>
    `Searched the local archive — ${downloaded.toLocaleString()} of ${total.toLocaleString()} messages downloaded${active ? ", download in progress" : ""}. Older mail may not appear yet.`,

  replySubject: (subject) => `Re: ${subject}`,
  forwardSubject: (subject) => `Fwd: ${subject}`,
  replyQuoteHeader: (when, who) => `On ${when}, ${who} wrote:`,
  forwardMarker: "---------- Forwarded message ----------",
  forwardFields: (fromName, fromAddr, date, subject, to) =>
    `From: ${fromName} <${fromAddr}>\nDate: ${date}\nSubject: ${subject}\nTo: ${to}`,

  heldSummary: (messages, changes) => {
    const held = [
      messages ? `${messages} message${messages === 1 ? "" : "s"}` : "",
      changes ? `${changes} change${changes === 1 ? "" : "s"}` : "",
    ]
      .filter(Boolean)
      .join(" and ");
    return `${held} from the older app ${messages + changes === 1 ? "was" : "were"} not sent.`;
  },
  heldReview: "Review",
  heldTitle: "Not sent",
  heldWarning: "Check Sent first. The older app may already have sent this.",
  heldSendAgain: "Send again",
  heldDiscard: "Discard",
  heldDiscardConfirm: (subject) => `Discard "${subject}"? It will not be sent.`,
  heldClose: "Close",
  heldNoRecipient: "No recipient",
  heldRecipient: (to) => `To: ${to}`,
  heldAccount: (accountId) => `Account: ${accountId}`,
  heldScheduled: (when) => (when ? `Originally scheduled for ${when}` : "Not scheduled"),
  heldQueued: (when) => `Queued ${when}`,
  heldChange: (opClass, added, removed) =>
    [opClass, added.length ? `add ${added.join(", ")}` : "", removed.length ? `remove ${removed.join(", ")}` : ""]
      .filter(Boolean)
      .join(" · "),
};
