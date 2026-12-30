# Changelog

## 0.4.2

- Fix: after a change of `filter.variant` (a tab), `useLibraryQuery` kept returning the previous tab's rows with `loaded` true until the new ones were read, 0.2 to 0.75 s in HeardRight, so a list showed them under the new tab. It now returns no rows and `loaded` false until then. A changed search or date still keeps the rows. A change of tab reads the new tab once.

## 0.4.1

- Fix: `dateRange`, `dayLabel`, and `dateFilterRange` now share a local-calendar midnight helper (`new Date(y, m, d + deltaDays, 0, 0, 0, 0)`) instead of subtracting fixed 24-hour intervals, so today/yesterday/week/month boundaries and labels stay accurate across DST spring-forward and fall-back transitions while keeping rolling intervals separate.

## 0.4.0 (unpublished)
- Fix: the sign-in hook offered cookie import for every platform and the engine refuses all but Instagram. `useJobSignIn` returns `canImportCookies`; show the import controls on it. Written, not compiled.
- `STANDARD_DELIVERY_WIRE`: the delivery store's wire values. Moved from a host app; additive. Written, not compiled.
- Fix: `useHistoryStats` returned a new object on every render; it now returns the same one until a reading or the known term count changes. Not compiled.
- `./queue`: `videoQualityOptions`, `accountState`, `speechRuntimeState`, `failedOf`, `fileBadgeCode`, `ingestDoctorChecks`, `INGEST_UPDATE_COMMANDS`, `INGEST_REQUEST_COMMAND`, `useDropOverlayVisible`; `usePasteBarController` returns `submitOrPick` and `onDraftKeyDown`; `useTranscriptDetailController` returns `seek`, `handleOpenTarget` and `handleRevealTarget`. Main entry: `findKeyDown`, `findPosition`. Rules moved from a host app; additive. Written, not compiled.
- `appFilterOption`, `deliveryExportRow`, and an optional known term count on `useHistoryStats`. Rules moved from a host app; additive. Not compiled.
- `./queue`: `openJobSignIn`, `entitledAction`, `truncatedAtMinutes`, `historyEmptyReason`, `loadedRowsNotice` and `HISTORY_PAGE_SIZE`. Rules moved from a host app; additive. Written, not compiled.
- **Breaking**: `./tauri` no longer has `tauriLibrarySource`, `LIBRARY_SORT_VARIANTS`, `TauriLibraryCommands` or `TauriLibraryOptions`: it named one app's commands and no app imports it. Written, not compiled.
- `findLines` (main entry); `./queue`: `HISTORY_KIND_FILTERS`, `HISTORY_CATEGORY_FILTERS`, `HISTORY_SOURCE_FILTERS`, `HISTORY_SORTS`, `SIGN_IN_BROWSERS` and `SignInBrowser`. Rules and values a host's own screens repeated. Additive. Written, not compiled.
- **Breaking**: no screens, styles or icons are left; each host draws its own. Written, not compiled.
  - Removed from the main entry: `LibraryScreen`, `LibraryRows`, `LibraryToolbar`, `LibraryActionsLine`, `LibraryConfirmDialog`, `LibraryRowView`, `LibraryNotice`, `LibraryContext`, `useLibraryContext`, `useLibraryButton`, `DEFAULT_LIBRARY_LABELS`, `RecoveryBanner`, `OriginIcon`, `LibraryReader`, `DetailShell`, `BackButton`, `TabButton`, `MediaPlayer`, `FindBar`, `TranscriptBody`, `CarouselLayout`, `ImageGrid`, the props and option types of these, and the class strings `rowActionChip`, `filterControl`, `badgeClass`, `emptyClass`, `surfaceClass` and `rowInputClass`.
  - New: `useLibraryActions`, what the removed list did with its rows (copy, correct, delete one, selected or every match, keep-period with its confirmation and rollback, export, origin filter options), with `LibraryActionMessages`, `LibraryOriginFilter` and `LibraryFilterOption`. It holds no words: the host passes every sentence. The text of an exported selection keeps its own headings.
  - New export: `availableViews`, the views a detail has content for.
  - Dependencies dropped: `@phosphor-icons/react`, `@rightkit/doc-render`, `lucide-react`.
  - Removed export: `./styles.css`.
  - Kept: `useOriginIcon`, `countWords`, `readingMinutes`, `textForTab`, `splitSlideText`, `DetailTab`, every list hook and helper, the find rules, and all of `./queue`, `./delivery`, `./host` and `./tauri`.

## 0.3.0 (unpublished; 0.2.7 was never published)
- `useRecentDashboard` option `wordsSince`: the host counts the words of the week in its store, so "this week" and the time saved are no longer short past the recent rows. Without the option nothing changes. Additive. Not compiled.
- `useRecentRowActions` returns `canSaveEdit`. Additive. Not compiled.
- `useHistoryStats`, `useHistoryChanges`, `createHistoryExport`, and `showsOriginal` / `shownText` from `useDeliveryHistory`. Moved from an app; additive. Written, not compiled.
- A save that works clears the error of the one that failed before it. Not compiled.
- A row is listed once when new rows arrive between two pages of the list. Not compiled.
- `useHistoryLibrary`: the total goes down when records are deleted. Not compiled.
- A transcript that cannot be saved as a file now shows the error; it used to say nothing. New option `saveFailedMessage`. Not compiled.
- A refresh of the list reads as many rows as were loaded, not only the first page, so selected rows stay and Export writes all of them. Not compiled.
- "Load more" no longer stays on "Loading" after the list refreshed while it was reading. Not compiled.
- **Breaking**, fix: a shorter "Keep" asks first, with the number of rows it deletes. `LibraryRetention.set` takes `mayDelete` and resolves a `LibraryRetentionChange`.
- Fix: when deleting the old rows fails, "Keep" shows the period the host has stored.
- `useHistoryLibrary`: holding Delete or Backspace no longer confirms its own question and deletes the selected records. Each step needs a press of its own.
- `useHistoryLibrary`: load, delete and export errors read as text, not as `[object Object]`.
- "Delete all" leaves the rows of a source that is unchecked. They were hidden, but were deleted with the rest.
- `./queue`: "Retry all" shows the jobs the backend accepted when it refused the rest. They take the place of their own failed rows; a refused job keeps its row and its reason.
- `useTranscriptDetailController` option `initialShowTimestamps`, `timestampsAtStart` and `copyFormatFor`: the reader's timestamp preferences reach a record as it loads and when it is copied. Without the option nothing changes. `usePasteBarController` takes over a changed `defaults` value at once; it used to keep the first one. Additive.
- `CategoryFilter` includes `other`, the category that `categoryForKind` gives an unknown source. Additive.
- `useFileTranscription` option `initialPath`: transcribes that file when the screen opens. Additive.
- `./queue`: `createIngestClients`, every client of the queue, reader and player over the commands of `rightkit-ingest-tauri`, with `INGEST_SETTINGS_COMMANDS`, `INGEST_SETTINGS_CONFLICT` and `INGEST_AUTH_COMMANDS`; `jobStatusText`, `engineText` and `sourceName`, the state and source rules over the host's words; `activeJobCount`, `isVideoQualityAllowed`, `MEDIA_MODES`, `VIDEO_QUALITIES`, `AUDIO_QUALITIES`; `transcriptViewState` gives `canCopy`, `canSaveAs`, `canOpenSource`, `fileTarget` and `canRerun`. Moved from an app. Additive.
- `./queue`: `allowedVideoQuality`, `isSignedIn`, `sourceRowLine`, `canRetryJob`, `retryJob`, `transcriptViewState`, `hasUrlScheme`, and `linkCount` from `usePasteBarController`: rules a host's own screens repeated. Additive.
- `useQueueController`: `transcribeSaved` (new `QueueClient.transcribeSavedMedia`) starts a transcription of a saved download, ignores a second call while one is being submitted, and replaces that download's failed attempts. The queue store owns the attempts, so Remove, Clear and retry-all work on them; `retryJob` and retry-all retry on the download. `useWorkspaceController` takes `transcribeSaved`; a finished download can be transcribed while it is still listed as a queue job, a finished attempt gets no row of its own, and a history reload keeps the pages that were loaded. `transcriptViewState` gives `canTranscribe`, false for saved images.
- `./delivery`: the delivery row rules without the screens, `plainAppName`, date ranges, day groups, export text and `useDeliveryHistory` for a host that draws its own history. Moved from an app. Additive.

- `./queue`: `useHistoryLibrary`, history paging and filter helpers, `buildDesktopSourceGroups`. Additive.
- `./queue`: the app supplies the words of `useWorkspaceController`, `sourceSubtitle`, `sourceRowLine`, `sourceSections` and `typeLabelForSource` (`WorkspaceLabels`), of `usePasteBarController` (`PasteBarLabels`) and of `useQueueController` (`QueueActionLabels`, now required, with `alreadyQueued`). `alreadyQueuedNotice` takes the app's sentence.
- `./queue`: `QueueView`, `QueueBoard`, `WorkbenchPreview` and `JobStatePreview` are removed. Only ScrapeRight had them and it draws its own; their logic stays as `useQueueBoardFilter`, `useWorkbenchPreview`, `useWorkbenchSelection` and `useJobSignIn`.
- **Breaking** `./queue`: no screens, styles or copy are left. Only ScrapeRight had them and it draws its own.
  - Removed: `JobCard`, `PasteBar`, `TranscriptFileActions`, `DropOverlay`, `SourcePlatformIcon`, `CategoryIcon`, `Detail`, `queue.css`, `badgeTone` and `BadgeTone`, `CATEGORY_ICON` and `categoryIcon`, `CATEGORY_TONE`, `SOCIAL_HEX` and `categoryToneClass`, `statusText`, `userFacingError`, `retryTitle`, `labelForKind`, `labelForSource`, `labelForJob`, `outputLabelForJob`, `mediaModeLabel`, `imageCountLabel`, `IMAGE_KIND_LABEL`, `playlistQueuedNotice` and `DEFAULT_HISTORY_LIBRARY_LABELS`. The main entry no longer exports the class strings of `ui.ts`.
  - The host supplies the words: `WorkspaceLabels` gains `images`, `image`, `pdf`, `source` and `status`; `PasteBarLabels` gains `playlistQueued`; `QueueActionLabels` gains `jobFinished`, `jobFailed` and `jobReady`; `HistoryLibraryLabels` and the format of `countLabel` are required.
  - Rules answer with a kind, not a word: `localFileType`, `audioHostForInput` (was `sourceLabelForInput`), `sourcePlatform` (an id), `sourceBadge` (was `sourceBadgeCode`) and `MEDIA_IMAGE_PDF_EXTENSIONS` (was `MEDIA_IMAGE_PDF_FILTERS`).
- `splitSlideText`: the slide texts of a carousel, for a host with its own markup. Additive.
- `splitQueryMatches` and `activeLineIndex`: the match splitting and playing-line rule of a transcript, for a host with its own markup. Additive.

- `./queue`: the queue's logic as headless hooks and functions, with the engine calls injected by the host: `useQueueController` (`QueueClient`), `useQueueStore`, `useQueueIntake`, `useQueueActions`, `usePasteBarController`, `useJobSignIn`, `useQueueBoardFilter`, `useWorkbenchSelection`, `useWorkbenchPreview`, `useWorkspaceController` and the workspace list rules (`workspaceSources`).
- `useEngineEvents`: option `fallbackWithoutSnapshot` (default off) treats a subscription without a snapshot as failed and reads the queue with `get_jobs`.
- `./queue`: the transcript reader's logic as `useTranscriptDetailController` (`TranscriptDetailClient`, `TranscriptDetailLabels`), with `transcriptExportOptions`, `transcriptSaveName`, `srtToVtt`, `isHttpUrl`, `formatDuration` and `formatDetailDate`.
Additive. Moved from HeardRight. (bogusyogi/heardright#349)

- `selectRecentDeliveries` and `recentDeliveryText`: the rows of a home page's recent strip and the text each shows.
- `useFileDropZone`: `onDropPath` receives a path dropped inside the zone; `onEnterZone` is now optional.
- `createFileTranscriptionPort` (`./tauri`): the `useFileTranscription` port built from command names.

## 0.2.6

- Add `deliveryLibrarySource` (`./tauri`): a `LibrarySource` over a delivery-history host (query mapping, change subscription, export and save path, retention, recovery status, diagnostics export, app icons). Command and event names are options.

## 0.2.5
Additive. Every new option and field is optional: a host that sets none renders and behaves as 0.2.3.

- `src/home/recent-rows.ts` (root): the logic of a home page's recent strip and file drop row, no markup. `compactTimeAgo(ms, labels?, now?)` (`CompactTimeAgoLabels`), `originMetaText(origin)`, `isDragPositionInside(el, position, scale?)` (`NativeDragPosition`), `useFileDropZone({ subscribe, onEnterZone })` (`DropZoneEvent`, `FileDropZone`: a ref, the pointer-over flag and the once-per-drag open call) and `useRecentRowActions({ copyText, copyFailedMessage, saveCorrection, onSaved?, ... })` (`RecentRowActions`: copy with a flash cleared on unmount, fix-a-transcript draft, original/polished toggle, one error text).
- `useFileTranscription`: options `permissionErrorMarker`, `permissionRecoveryApplies` and `removablePathPrefixes`, port method `openPermissionSettings?(removable)`, and result fields `permissionDenied` and `openPermissionSettings()`, for a host that offers a "open privacy settings" recovery. `saveDialogFilters(ext)` (`SaveDialogFilter`) builds the save dialog's file-type filter.

## 0.2.3

- Added (optional, defaults unchanged): `LibraryOrigin.iconTitle`, the hover title of the origin icon tile (default `label`), and `LibraryOrigin.processName`, the raw process name a source uses for its icon lookup when it differs from `filterKey`.

## 0.2.2

Added: options so a host can make the list look and read as its own. Every default is unchanged: the rendered markup, strings, export text and storage of a host that sets none of them are byte-identical to 0.2.1.

- `LibraryScreen` props: `components` (`LibraryComponents`: `PageShell` (`LibraryPageShellProps`: `maxWidth`, `header`, `children`; the screen hands it the toolbar as `header` and the list in a full-width block, and draws no frame of its own), `ErrorNotice` (`LibraryErrorNoticeProps`), `Button` (`LibraryButtonProps`: `variant`, `size`, `disabled`, `onClick`, `buttonRef`, `children`; used by the row fix bar, the confirm dialog, Load more and the recovery banner)), `classNames` (`LibraryClassNames`: `input`, the edited row's text field) and `originFilter` (`LibraryOriginFilter`: `sortBy` `"label"` (default) or `"value"`, and `optionLabel(value, origin)`).
- `LibraryLabels` (all optional): `readOnly` (`{ title, label(rowContext) }`), `expandTitle(expanded)`, `deleteAllHint`, `groupGlyph(label)`, `noMatch`, `deleteFailed(failed, total)` and `exportFields` (`LibraryExportFields`: `origin` and `text` line names, `originValue(origin)`). `formatRowsPlainText` takes the fields as an optional third argument.
- `LibraryRow.groupLabel`: names a row's group where the group's label does not (the glyph's tooltip).
- `useLibraryButton()`: the list's button for parts a host renders itself.
- `./host` entry: `configureLibraryHost`, `libraryAppName`, `libraryStorageKey` and friends on their own, without the list code.

## 0.2.1

- Added: `./tauri` entry with `tauriLibrarySource(options?)`, the `LibrarySource` over ScrapeRight's artifact library (`get_history_page` by cursor behind the list's offsets, `get_transcript` and `get_transcript_variant` for the reader, `delete_transcript`, `job://update` for changes; command names overridable), and `LIBRARY_SORT_VARIANTS`.

- Fix: the origin filter never matched. Its options were the rows' display labels (a friendly app name such as "Google Chrome"), and that label went to the source as `LibraryQuery.origin`, while a source such as HeardRight's delivery store matches its own raw key (the process name). `LibraryOrigin` gains `filterKey` (the source's key, default `label`): the filter sends `filterKey` and shows `label`. `LibraryToolbar`'s `appOptions` also takes `{ value, label }` options (`LibraryFilterOption`); bare strings behave as before.
- Docs: "no IPC" holds for the main entry (contract, list, reader) only; the `./queue` entry imports `@tauri-apps/api`, `@tauri-apps/plugin-dialog` and `@rightkit/tauri-shell` and calls ScrapeRight's commands by name. README, CHANGELOG wording and the entry comments say so.

## 0.2.0 (unpublished)

Shape review 2026-11-11 (`docs/audits/2026-11-11-shape-matrix/reports/family-content-ingest-mail.md`; design in `reports/dictation-library-ui-redraw-design.md`). Taken on the recommended option, pending the owner's confirmation.

The review judged this package the wrong shape: two apps' screens in two folders with no shared component, literal Tauri command names and one app's theme, licence and title bar. It is redrawn as one library contract with one list and one reader.

Added:
- `contract`: `LibrarySource` (the host's store: `query`, `copyText`, and optional `subscribe`, `remove`, `update`, `exportAll`, `saveText`, `retention`, `recovery`, `originIcon`, `detail`), `LibraryRow`, `LibraryOrigin`, `LibraryQuery`, `LibraryPageResult`, `LibraryVariant`, `LibraryGroup`, `LibraryDetail`. No IPC in the main entry (the `./queue` entry still imports Tauri; see 0.2.1).
- `host`: `configureLibraryHost({ appName, storagePrefix, storageKeys })`; storage keys are no longer `heardright.*` / `hr.*` literals.
- The list, from HeardRight's History page: `LibraryScreen` (filters, variants, retention, export, selection, edit, delete with confirmation, group visibility), `LibraryRows`, `LibraryRowView`, `LibraryToolbar`, `LibraryActionsLine`, `LibraryConfirmDialog`, `RecoveryBanner`, `OriginIcon`, `useLibraryQuery`, `useLibrarySelection`, `useGroupSelection`, list helpers (`format`). The generic half of `@rightkit/dictation-ui` 0.1.0's `pages/history/historyUtils` and `AppIcon` moved here.
- The reader, from ScrapeRight's Detail reader: `LibraryReader` over `source.detail(id)`, with the reader parts (`TranscriptBody`, `FindBar`, `CarouselLayout`, `ImageGrid`, `MediaPlayer`, `textForTab`) and find helpers on `LibraryDetail`.
- `./queue` entry for ScrapeRight's queue screens.

Removed (breaking):
- The dependency on `@rightkit/dictation-ui` (and on `@rightkit/license`, `@rightkit/app-update`, `@rightkit/settings-ui`, `@rightkit/theme`, `@tauri-apps/plugin-process`).
- ScrapeRight's app frame and its copies of owned code: `DesktopWorkspace`, `TitleBar`, `NavTabs` (use `@rightkit/react-shell`), `lib/theme` (`@rightkit/theme` and the app's theme), `lib/license` and `lib/updateAuth` (`@rightkit/license`, `@rightkit/app-update`), `views/settings/*` (`@rightkit/settings-ui` and the app), the QA mock `lib/ipc/qaMock` and `qaGate` (app QA code).
- ScrapeRight's library list `views/Library`, `LibraryList`, `LibraryToolbar` and `lib/historyPage`, `lib/desktopSources`: replaced by `LibraryScreen` over a `LibrarySource`.
- `appName` (`setHostAppName`, `hostAppVersion`): use `configureLibraryHost`.
- HeardRight's `Transcribe` page and `TranscribeModal` moved to `@rightkit/dictation-ui` (file transcription is dictation, not library).
- The `<path>` subpath exports: the entries are `.`, `./queue` and `./styles.css`.

Changed (breaking):
- `PasteBar` and `Detail` take `pro` (and `PasteBar` its starting `defaults`) as props instead of reading the removed licence and preference modules.
- "Export selected" writes `Origin:`/`Text:` lines (was `Target:`/`Transcript:`).
- `countWords` is one function (the reader's), shared by the queue preview.
- Stylesheets renamed: `queue/queue.css` (was `queue/components/ClaudeDesktop.css`), `reader/reader.css` (was `queue/views/ClaudeReader.css`).

Not changed here, recorded: the queue screens still call ScrapeRight's command names and stay on `./queue` until a queue UI package exists; the `claude-*` CSS class names are unchanged.

## 0.1.0

- First release. Library and queue UI for transcripts and downloads: queue board, job cards, library list, detail reader and history.
