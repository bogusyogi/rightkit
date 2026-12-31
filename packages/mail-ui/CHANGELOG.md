# Changelog

## 0.5.1

- The app count shows unread mail in Primary, not in every tab, and `setUnreadBadge` also puts it on the tray (rightkit-tauri-shell 0.10.6).

## 0.5.0
- `bootMailHost()` and `startMailDiagnostics()`; `useSnoozeDraft()`; `useRuntimeHealth()` gives `statuses` and `pollSeconds`.
- Written, not compiled. **Breaking:** `RIGHTKIT_IMG_BASE` is removed (`imageBase()` follows the host's scheme), and the values in force without `configureMailHost` are neutral names and a plain reading document instead of one app's. `avatarPalette` is optional.
- Written, not compiled. Decisions move into the package: `useReaderToolbar()` gives `actions[].danger`; `useDialogModel()` gives `submit`, `confirm` and `cancel`; `useThreadRow()` gives `stopClicks`; `useAccountSwitcher()` gives `addAccount()`; `inboxFolderBanner()` gives `retentionDays`; `useAttachmentPreview` gives `offerDownload`; `usePrivacySettings()` gives `attachments.scanner` and `appLock.autoLockChoices`; `createMailSecrets()` gives `keySlots()`; `bootShellPreferences()` reads preferences over the shell's settings commands. The default `heldSummary` leaves out a zero count.
- Written, not compiled. Fix: `mailWorkspaceHost` gives `look.avatarPalette`, the mail host's palette or the shared one, so workspace views colour people as the mail views do.
- Written, not compiled. Inbox and sidebar port, additive: `inboxToolbarModel()` gives `labelRefs`, `actions[].danger`, `sort.options` and `page.range`; `inboxCategoryTabs()` gives `name`; `useInboxModel` gives `isFocused`; `useHeldWork()` gives `visible` and each item `recipientLine`; `useMailSidebar()` gives `badge` and `name` on rows, `labelRow()`, `openMailbox()`, `openView()`, `openSavedSearch()` and `dropSavedSearch()`; `useAccountSwitcher()` gives `badge`; `folderActions` gives `isDangerAction()`.
- Written, not compiled. Reader port, additive: `useAttachmentPreview` gives `sheetStatus`, `sheetCutText` and `emptySheetFile` (with `sheetCutOf`, `emptySheetFileOf`); `useFindBar` gives `countLabel` and `canStep`; `useReaderMessage` gives `findText`, `senderName`, `authLine` and `translation.sourceCode`; `useMessageInvite` gives `busy`; label `previewSheetRows`.
- Written, not compiled. Add `confirmDialog(message)` in `hooks/dialog`; `useRuntimeHealth()` returns `stale` and per-service `lastSuccessText` and `lastError`; `useLocalDataSettings().archive.fraction`; `useLocalLogs()` returns `previewKb`, `maxKb`, `canUseLog` and `canReveal`; `useVacationSettings()` returns `startMax` and `endMin`; `useStorageSettingsModel()` gives `ineligibleReason` and `canCompact`; `useFilterSettings()` takes `onEditStart`.
- Written, not compiled. Add `useComposeModel().onFilesPicked` and `drive.queryKeyDown`, `useComposeEditor().toolbar.sequence()` and `fontSizes`, `removeProps` on each `useRecipientField` chip, and `status`, `label()` and `hasAliasChoice` on `useComposeSettingsModel`.
- Written, not compiled. The mail window's surface rules (`useMailApp().surfaces`), the density attribute, the error banner hidden on settings (`useMailBanners().errorBanner`), `useAppLock().canUnlock`, the search box's `activeOptionIndex` and `onSuggestionMouseDown`.
- Security: the sender line said "Verified" for a passing SPF or DKIM alone, which a sender gets for their own domain while showing another address. Only a DMARC pass says it now. Not compiled.
- Fix: merging contacts calls the new `merge_contacts` command, which carries over everything the duplicates hold.
- Pressing New message twice while it waits for the account's addresses opens one draft. Not compiled.
- The trust check covers every received message of a conversation, one at a time; only mail the account actually sent is skipped, so a forged mail from your own address is checked. Not compiled.
- The vacation reply's End date is its last day: it used to stop at the start of that day. Not compiled.
- Remote images are decided for each message by its own sender's rule, and the trust check covers every sender in the conversation, not only the first message's. Not compiled.
- New message uses the chosen Default From only in an account that can send as it, and a message's signature comes from its own account: account B no longer sends from account A's address or with A's signature. Not compiled.
- Leaving the search field without changing the search keeps the open conversation. Not compiled.
- A Drive link put into a new message is a link; it used to appear and send as its HTML source. Not compiled.
- Forward takes the message's files along, inline pictures included; a file that cannot be taken along (too large or unreadable) is named and the forward opens without it. New label `composeForwardFilesLeft`. Forwards used to leave with the text alone. Not compiled.
- The `@rightkit/workspace-ui` peer is `>=0.5.0`.
- **Breaking**, fix: `updateEvent` sends an `EventPatch`, only what the user changed in a calendar event.
- Fix: Delete on a received conversation that holds an unsent reply deleted the reply for good and left the conversation. The conversation goes to Trash now, with Undo; only a thread of drafts alone is discarded. One trashed message no longer stops Delete on the rest.
- Changed: the default `downloadClean` text says "no threat found" instead of "scanned clean": the scanner may report nothing for a file it did not read.
- Fix: a closed recipient list stays closed when a search answers late; Escape closes only that list, not the message. Removing a recipient keeps what is being typed. An open draft always has its own account's From addresses, contact groups and recipient search, also after restore or Undo; its groups (`composeGroups`) are apart from the Contacts screen's. An AI rewrite does not replace text typed while it ran. (bogusyogi/mailright#81)
- Add `useComposeEditor().format`: the heading, font and size at the selection, for the toolbar's selects. `setFontFamily("")` removes the font.
- Fixed: a second Send and a quit sent a held message at once, inside its Undo time. Every held message now has its own deadline and its own Undo. The deadline is stored with the draft at Send. A quit waits up to 6 seconds for a message that is nearly due; one due later goes after the next start and unlock. Undo is not offered over the lock screen. The store has `pendingSends` instead of `pendingSend`, and `undoSend` takes the message's `nonce`. (bogusyogi/mailright#81)
- Add `useSemanticModelDownload(enabled)` and `semanticModelStatus`, moved from MailRight: the meaning-search model is fetched in the background when it is missing, with an hourly retry. An install that somebody else started counts as open and is looked at again, and there is never more than one waiting retry. (bogusyogi/mailright#81)

- Fix: a search with a clock time (`10:30`) or a reply prefix (`Re:invoice`) is read by meaning search too; it was taken for an operator. Add `hasSearchOperator` and `SEARCH_TEXT_PREFIXES`. (bogusyogi/mailright#81)
- Add `diagnosticsLogs`, the Settings diagnostics logs client: the telemetry writer, with the support bundle collected after its queue is flushed.
- Add `useAccountSettings().sync` (`failed` with `error` and `shortError`, `synced` with `lastSync`, or `never`), `emptyState` (`none`, `no-accounts`, `needs-credentials`, `needs-install`) and `credentialsRow`; the option `keysPage` (default false) selects the empty state.
- Add `usePrivacySettings().appLock.tone`, `images.tone`, `trackers.tone` and `databaseTone` (`ok`, `warn` or `idle`, typed `StatusTone`).
- Add `useLocalDataSettings().archive.state` (`complete`, `downloading` or `paused`) and `archive.action` (`pause`, `resume` or null).
- Add `useComposeSettingsModel().outboxRows` with `state` (`scheduled` with `sendAt`, or `status`) and `givenUp`.
- Fix: the semantic model page shows download progress, and shows the model as installed while meaning search is off. The reason meaning search could not be switched on stays on screen. (bogusyogi/mailright#61)
- Add `inboxToolbarModel().snooze.submitPicker(value, report)`: it parses the picked date-time, snoozes the selection, or passes the problem's message (`snoozeProblem`) to `report`.
- Add `useMailSidebar().canCompose`, `activeMailboxId` and `activeLabelId`.
- Add `useThreadRow().openName`, the subject or, when there is none, the sender.
- Add `useOpenMessageScroll(rootRef, reader, { item, open })`, which opens an oldest-first thread at its first open message. The host passes its row selectors.
- Add `useMessageInvite(messageId, open?)`, which takes the open thread's account when none is given; the three-argument form still works. Add the `InviteCardModel` type.
- Add `useComposeModel().dropProps`, the drop handlers that attach files dropped anywhere on the compose drawer.
- Add `label` to each `useComposeDrafts()` item: the subject, else the recipients, empty when neither is set.
- Add `useReaderMessage().trackerNote`, the "N trackers blocked" note, or null.
- Add `name` and `email` to `useReaderMessage().senderCard.shown`, with the card's fallbacks to the message's sender.

## 0.4.5

- Fix: `LEGAL_MANIFEST_SHA256` covers the material documents, like the native receipt of `rightkit-mail-tauri` 0.2.0. The browser QA receipt matches again. (bogusyogi/mailright#70)

## 0.4.4

- Fix: the inbox shows its loading rows until the first list has been read, not "add your credentials" or "no mail". (bogusyogi/mailright#70)

## 0.4.3

- Fix: another account can be connected while mail is syncing. An action that ends no longer clears the busy label of one that still runs.

## 0.4.2

- Fix: a recipient whose quoted name holds a comma (`"Doe, Jane" <jane@example.com>`) stays one chip, is removed whole and is counted once; a semicolon separates recipients in what is sent too.

## 0.4.1
- Fix: a production build no longer carries the browser QA switch. `browserQaEnabled` is written so the bundler drops it, name included; the release check refused every app that shipped 0.4.0.

## 0.4.0
- Fix: a reply opens without waiting for the send-as list (loaded on account activation, new store action `loadSendAs`); Reply all drops your own addresses and repeats; `mailto:` links held by the shell arrive (`<mailto event>-ready`); SVG `xlink:href` links open; Undo of archive, trash and spam on the open thread restores only the labels that changed, and a failure is reported; list relabel and snooze during a search use the rows on screen; single-thread snooze has Undo; an earlier draft can be edited and the forward shortcut skips drafts.
- Fix: Undo of a slow archive, trash or spam is offered when its plain notice has already gone; a new message opened before the signature has loaded (`mailto:` at start-up) still gets it, and two opened at once are both kept.
- Fix: a draft with images in its body does not reopen while the Content-IDs of its stored attachments are unknown, so no image is attached twice.
- Add `useLocalLogs({ logs, supportAddress, labels })`, the headless model of the local-log screen (tail, copy, reveal, clear, support mail), and `LOCAL_LOG_MAX_BYTES`.
- Fix: a failed send comes back as a draft only when nothing was queued; when that cannot be told yet (app locked), it is checked again after unlock, so a sent message is not offered for sending again.
- Fix: Reply and Reply all to your own message, also from the message, its menu and the keyboard, address the people it was sent to, send-as aliases included; an unsent draft is never answered.
- Fix: label views and searches take the toolbar, reader, message menu, banner, snooze shortcut and bulk scope of the rows on screen, not of the sidebar folder; the draft banner follows the message.
- Links in an email open again: each asks for a new window, which the shell turns into the system browser. Scripts and forms stay blocked.
- Fix: the thread list pages to the oldest local thread (`list_threads` cursor, unread, sort, limit; new `count_threads` / `countThreads`), then loads older mail from Gmail; `loadThreads(grow)` keeps loaded pages; `threads-invalidated` reloads.
- Add `clearAttachmentCache`, `usePrivacySettings().attachments.clearCache` and the `attachmentCacheCleared` label.

- Search covers all mail but Spam and Trash by default (`searchHere` narrows), ranks by relevance, reports rejected queries (`searchError`), debounces about 200 ms; `useMeaningReady` no longer polls.
- `useNewMailPoll` no longer polls or notifies: it follows the shell's `mail-new` event, refreshes counts and chimes only when desktop notifications are off.
- **Breaking:** `bulkAction` and `relabel` return the `LabelChange`s made and `undoLabels` reverses them; permanent-delete actions are gone; add `useBulkLabels`, list snooze, mark important and the Forums tab; a bulk action removes rows only when they leave the list, keeps keyboard focus, and Undo restores earlier snooze times.
- Reader: oldest-first preference, end-of-thread reply actions and paged long threads; find follows opened messages, plain text included (`useTextFind`); bodies are prepared once; a malformed `cid:` no longer throws; `openExternal` writes spaces as %20.
- A send the app lock turns away stays held and goes after unlock, with its undo window.
- Add `useMailtoSetting`, `usePrivacySettings().appLock.setAutoLockMinutes` and the `autoLockMinutes` preference; `driveUpload` takes base64; remote images are off until the saved choice is read.
- Add `useMessageInvite`, filter editing in `useFilterSettings`, and the invite's time in "Create event".
- Compose never drops text: encrypted local drafts, several minimised drafts, `useSend` gains `discardCompose` and `minimizeCompose` (`closeCompose` now saves), recipient checks, undo of Send & Archive unarchives, file drop, HTML signatures.
- Add `outboxSendAgain` and `sendQueuedAgain` for a send that used up its attempts; `OutboxRow` gains `attempts` and `given_up`.
- **Breaking:** the screens left the package; the app draws its own over the models. Removed: the inbox, reader, compose and sidebar views, `Icons`, `AccountSwitcher`, `AttachmentPreviewModal`, `AttachmentPdfPreview`, `AttachmentTypeIcon`, `FindBar`, `ComposeEditor`, `RecipientField`, `RecipientSuggestions`, `BuildInfoLine`, `HeldWorkBar`, `HeldWorkDialog` (the `useHeldWork` model stays), `useCompose`, the five wrapped workspace views and all page CSS. `./components/AccountSwitcher` and `./components/Icons` are no longer exported.
- `MailWorkspaceProvider` takes an optional `AccountSwitcher`; without it the workspace screens show none.
- `styles.css` now only imports the PDF viewer's stylesheet. `tailwindcss` is no longer a dependency.
- The `@rightkit/workspace-ui` peer is `>=0.4.0`.

## 0.3.1
- Fix: `useHeldWork` calls the host only once the lock state is known and unlocked, empties its list on lock and does not show the locked refusal as an error.
- Fix: no mail or app-switcher shortcut fires while a modal dialog is open. This includes dialogs the host marks `aria-modal`, such as a settings modal or a lock screen.
- Fix: storage settings report the failure of a started compaction also after Settings is closed, keep the last figures while they are read again or when that read fails, and change nothing when the confirmation is cancelled.
- Add `useDialogModel` for hosts that draw their own `showDialog` dialogs.
- Add `startPerfMonitor`: stall, long task and heap events written to a log sink the host passes.

## 0.3.0

- Add headless models for the inbox, reader, compose, search, sidebar, settings and shortcuts, for hosts that draw their own screens. The packaged views render over the same models. Hosts pass their own labels.
- Add held work: `useHeldWork`, `HeldWorkBar` and `HeldWorkDialog` list mail and label changes an earlier version left queued. The person sends each one again or discards it.
- Changing the From identity swaps only the signature block. It is found inside formatted text, quoted and forwarded text is left alone, and a block edited by hand is kept without adding a second one.
- **Breaking:** `tailLog`, `clearLog` and `revealInExplorer` are gone; use `createNamedLogs` from `@rightkit/logs`.
- Discarding a draft no longer offers Undo, because Gmail deletes drafts permanently.
- **Breaking:** `@rightkit/platform-ui`, `@rightkit/react-shell`, `@rightkit/settings-ui` and `@rightkit/workspace-ui` are peers now, so the host resolves one copy of each.

## 0.2.2

- Export the sidebar interaction model used by the existing Sidebar. Hosts can compose label trees, collapse and saved searches, selection and drag targets with their own presentation.
- Export compose settings behavior from `@rightkit/mail-ui/compose-settings`. Hosts supply outbox, signature and snippet presentation.
- Export storage status and confirmed compaction behavior from `@rightkit/mail-ui/storage-settings`. Hosts supply the confirmation and result presentation.
- Configure appearance with host-owned presets, fonts and storage keys before the mail store starts. Replace the old product palette and theme exports with `configureMailAppearance`.

## 0.2.1

- Fix: the agent wire. rightkit-agent-gateway 0.3.0 renamed an agent's `accounts` to `scopes` and an audit row's `account_id` to `scope`; `lib/ipc/agents` read only the old names. `AgentRow` gains `scopes` and `AgentAuditRow` gains `scope`; `agentsList`, `agentPair`, `agentSetProfile` and `agentAuditList` normalize every row (`normalizeAgentRow`: `scopes ?? accounts`; `normalizeAgentAuditRow`: `scope ?? account_id`) and set both names, so code reading either works with hosts on both gateway versions. `agentPair` still sends `accounts`.
- Fix: the workspace views were unusable on their own. `@rightkit/workspace-ui` 0.2.0's views throw at render without a `WorkspaceHostProvider`, and MailRight lazy-loads all five without one. New root exports: `MailWorkspaceProvider` (the provider over `mailWorkspaceHost`) and `CalendarView`, `TasksView`, `DriveView`, `ContactsView`, `MeetView`, workspace-ui's views already inside it; MailRight lazy-loads these from `@rightkit/mail-ui` instead of the bare views. `Sidebar` renders the navs inside `MailWorkspaceProvider`. Needs `@rightkit/workspace-ui` 0.2.1.

## 0.2.0 (unpublished)

Taken on the recommended option of the shape review (the `@rightkit/workspace-ui` redraw), pending the owner's
confirmation.

- BREAKING: the workspace navs (`CalendarNav`, `ContactsNav`, `DriveNav`, `TasksNav`), `useDrive`, `calendarUtils`
  and `WEEKDAYS` moved to `@rightkit/workspace-ui` and are deleted here, with the `./hooks/useDrive` and
  `./lib/calendarUtils` exports. The workspace types (`CalEvent`, `DriveFile`, `ContactFull`, `EventForm`, ...),
  `colorFor` and `initialOf` are workspace-ui's; mail-ui re-exports them from there.
- New `mailWorkspaceHost` and `mailWorkspaceClient`: MailRight's `WorkspaceHost` (its Tauri commands, its store,
  toast, dialog, preferences, compose and download flows). `Sidebar` renders the workspace navs over it.
- Depends on `@rightkit/workspace-ui` (the dependency ran the other way before).

## 0.1.0

- First release. Mail client UI: inbox, reader, compose editor, recipients, attachments, account switcher and the mail store.
