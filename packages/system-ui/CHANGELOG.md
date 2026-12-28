# Changelog

## 0.4.0

- Additive. The phone access row and `setMode` carry `terminal`, the per-phone SSH terminal switch.

- Additive. Phone pairing page: `desktopRelay` per phone, `relayWorker` and `setRelayWorker`.

- Additive. The phone access row and `setMode` carry `desktop`, the per-phone remote desktop switch.
- Added: `./views/TakeOverCard` (`TakeOverCard`, `takeOverCardState`): the chat card that opens one session's desktop, "Take Over" only for a confirmed pause, with an explicit Resume.
- Added: `./chatCalls` (`useChatCalls`, `planSend`, `callGroups`, `applyCallUpdate`) and `./chatCallPicker` (`ChatCallPicker`, `ChatCallChip`, `ChatCallCard`, `opensCallPicker`): the `@` calls of a chat composer. Only a chip chosen in the picker plus the user's Send makes a call; the host passes every word.
- Added: `./views/UsageGlimpse` and `./usageGlimpse`: usage of the logins in use with a list of every saved login, over the snapshot the host already holds. No fetch or poll of its own; unknown is shown as unknown.
- Changed: `useChatState` no longer reads the inbox every 3 s. Message bodies are read only while the inbox is open: when it opens, when the `summary` generation changes, and every 30 s. Each read is single-flight. New optional `ChatClient` methods `summary`, `inboxPage` and `receipts`, and `inboxMore`, `loadMoreInbox` and `receiptUpdate` from the hook. A host without `summary` has no unread count while the inbox is closed.
- `useChatCalls().submit` answers `not_taken` for a call answered `refused` or `expired`: the chip stays and the host keeps the draft.

## 0.3.2

- Fixed: `useChatState` kept a message as a draft when the screen was left before the message was taken, so the same words were offered again and could be sent twice. The answer now clears the kept draft, and a screen opened meanwhile shows the message as still sending.

## 0.3.1
- `./duplicateReview` exports `Item`, the row type `useDuplicatesScreen` returns; without it the package did not type-check. Not compiled.
- `./guestsPage` `canStopAll`, also from `useGuests`. Moved from an app; additive. Not compiled.
- `./devicesPage` `activeDevices`, and `active` from `useDevicesPage`. Moved from an app; additive. Not compiled.
- `./storageScreen` `selectableVolume` and `rowShare`. Moved from an app; additive. Not compiled.
- `./needsYou` `needsShape`, `NeedsShape`, `unansweredFields`; `shape` and `fields` from `useNeedsCard`, `wide` from `useApprovalCard`. Moved from an app; additive. Not compiled.
- **Breaking**: `ApprovalAnswersHost.signer()` is replaced by `sign`, which `approvalAnswers` offers on macOS only (`platform` overrides the detected one). Not compiled.
- `./labels` `mergeSystemLabels`; `./devicesPage` `createPairingRequests`. Moved from an app; additive. Not compiled.
- `./needsYou` `answerChoices`, `fieldControl`, `FieldControl`, `checkedValue`, `isChecked`; `./phonePairingPage` `phoneModes`, and `chooseAdmin`, `keepAdmin` from `usePhonePairing`; `./alwaysOnState` `canStop`. Moved from an app; additive. Not compiled.
- `./overview` `connectedAccounts`, `shownNetwork`; `./browserLogins` `needsOwner`, `deviceLoginsSummary`; `./chatState` `linkReading`, `chatStatusReading`; `./healthReadings` `driveLine`, `drivePanelNotes`, `DriveLine`; `./duplicateReview` `movedSummary`, `reviewProblem`, and `moved`, `problem` from `useDuplicateReview`; `./guestsPage` `guestStanding`; `./standing` `canAdd`; `./memoryEngine` `countList`, `uptimeShown`. Moved from an app; additive. Not compiled.
- `./devicesPage` `linkUsable`, `deviceActions`, `canApprovePairing`, `canJoin` from `useDevicesPage`, `revoke` from `usePeerRunGrants`; `./monitorModel` `fanReadings`, `temperaturesByName`, `swapReading`, `processActions`, `currentCpu`, `currentNetwork`. Moved from an app; additive. Not compiled.
- `./cleanupScreen` `movedNote`, `restoredNote`, `MovedNoteWords`, `restoreControl`, `interruptedItems`, and `heading`, `partial`, `pageMore` from `useCleanupScreen`. Moved from an app; additive. Not compiled.
- `./storageScreen` `usedFraction`, `shareText`, `folderNotes`, `listedModified`, `openRowMenu`, `rowButtonHandlers`, and `selectRow`, `activateRow`, `rescanBlocked`, `networkNotice`, `scanNotes` from `useStorageScreen`; `./appsScreen` `updateControl`; `./levels` `clampFraction`; `upTo` takes any labels with `storage.upToLabel`. Moved from an app; additive. Not compiled.
- `./inbox` `inboxLive`, `openActions`, `doneActions` and `needsSignedApproval`, moved from an app. Not compiled.

## 0.3.0
- `./inbox` `useActiveInbox`; `./cleanupScreen` `runProblems` and `freeSpaceChange`; `./memoryEngine` `openConditions`; `./monitorModel` `batteryParts`; `./storageScreen` `tileLabel`; `JoinedHost` and optional wire fields on the device, pairing and guest types. Moved from an app; additive. Written, not compiled.
- `./needsYou` `approvalAnswers`, `useNeedsCount` and `NeedsWake`; `./askState` `useSingleAsk`; `./chartGeometry` `seriesSummary`, `sparkRuns` and `useTimeChart`; `./browserLogins` `listAnswer`; `DeviceRecord.role`. Moved from an app; additive. Written, not compiled.
- `./memoryEngine` (new): what a memory engine reports and how it reads. View state moved from an app into `activityTimeline`, `appsScreen`, `askState`, `chartGeometry`, `cleanupScreen`, `devicesPage`, `duplicateReview`, `healthReadings`, `inbox`, `levels`, `monitorModel`, `overview`, `processHistory`, `storageScreen`, `taskRecords`, `visible` and `visiblePoll`. Additive. Written, not compiled.
- Long-path forms (`\\?\C:\`, `\\?\UNC\server\share`) keep their drive or share breadcrumb and their kind colour. Not compiled.
- The error of a failed resume goes once the agent runs again. Not compiled.
- Undo on the Storage screen names what could not be put back, instead of closing as if everything had. Not compiled.
- Windows paths are split on both separators: Storage breadcrumbs are one per folder and end at the drive, and rows get the right kind colour. Not compiled.
- A failed action stays on screen: the read that follows no longer erases its error on the devices page, the inbox, the needs-you list, the browser sign-ins and the live page, and a failed Done no longer closes the view. Not compiled.
- `./askState`, `./sendState`, `./alwaysOnState`: `useAskConversation({ client, words })`, `useSendShare({ share, pickFiles, send, sendFailed })` and `useAlwaysOn({ client })`: the agent conversation, sending to a nearby device, and choosing the always-on computer, as state, polling and calls. The markup, classes and wording stay with the host. Additive.
- `./chatState`: `useChatState({ client, keptChatKey, keptDraftKey })`: the chats state (send, unread replies, link and unlink computers); the host passes the client and the storage keys for the kept chat and draft, and keeps the page, its words, classes and icons. Additive.
- `./taskRecords`: `useTaskRecords({ client, tasksLoadFailed })` and `useAgentRecords({ agentId, allAsksAgent, client, tasksLoadFailed })`: the task records and the agent page's records, as state and calls. The host passes the client and the failure words, and keeps the task records and agent page markup, classes and wording. Additive.
- `./chatState`: each chat has its own draft, kept under `<keptDraftKey>:<chat id>`; a late receipt clears only the text that was sent. A draft kept under the bare key moves to the selected chat. Written, not compiled.
- Breaking: `./views/*`, `./components/Chart` and `./styles.css` are removed. Screens, charts, styles and wording belong to the app; the package keeps their logic.
- Breaking: `SystemLabelsProvider` takes the full label set and `useSystemLabels` throws outside it; there is no default wording.
- `./needsYou`, `./inbox`, `./standing`, `./browserLogins`, `./devicesPage`, `./guestsPage`, `./phonePairingPage`, `./monitorModel`, `./storageScreen`, `./duplicatesScreen` and, from the root, the Apps and Cleanup hooks: the state, polling and calls of those pages. The host passes the client and keeps markup, classes and words. Additive.
- `./overview`: the headless parts of a home page: `useOverviewReadings(client)` (status every 3 s, drives every 30 s, the saved cleanup, app and update reports, a 40-point rolling series), `measuredDrives`, `fullestDrive`, `usedFraction`, `usageRows`, `worstByLevel`, `swapIsBusy`, `latestNetworkRate` and `splitUnit`. The page, its cards and its words stay with the host.
- `./levels`: `Level`, `levelFor` (warn and bad thresholds are arguments), `pressureLevel`, `maxLevel` and `levelRank`; the monitor logic uses the same `pressureLevel`.

- `./labels`: `SystemLabelsProvider` (`labels`, `locale`), `useSystemLabels` and `dateLocale`: the words the logic returns come from the host.
- The Activity, Apps, Cleanup, Drive Health, Duplicates, Storage and Chrome snapshot logic takes the newer host behaviour: timeline paging through `useActivityTimeline`, one duplicate review per host client, a Storage notice for a scan lost to the engine memory limit, `scanOn` and `duplicatesOn` switches, grouped network volumes, moved and trashed items dropped from the saved scan, a reviewed Cleanup confirmation that closes when its items change, 200 rows per Cleanup list, and an app update undo action.
- Breaking: `SystemClient` requires `dropScanItem(path)` (`tauriSystemClient()` implements it as `scan_drop`). `ago` and `reclaimableNote` take optional labels. The `ESTIMATE` and `trashFreesNothing` exports are gone (`storage.estimate`, `storage.trashFreesNothing`), `upTo` takes the labels first, and `isWarning` comes from `./healthReadings` only.
- `ScanStatus.interrupted`, `InterruptedScan`, `CleanupFinding.needs_admin` and the `"undo"` update state are typed.

## 0.2.3

- `AppUpdate.state` gains `"undo"`, the row `rightkit-app-manager` 0.2.6 reports for an automatic upgrade that can be put back.

## 0.2.2

- Added three presentation-neutral entries moved from Pulse's hub (`./chartGeometry`, `./healthReadings`, `./duplicateReview`): chart geometry and drive-health readings as pure functions, and a duplicate-review controller bound to the host client it was created with (retains pending operations across remounts, rejects stale Home replies, applies confirmed moves and requires a new scan after an uncertain move result). The product screens, copy and palette stay with the host.
- Added `./activityTimeline` and the `ActivityPage*` / `ActivityTotal` types: paged Activity over `rightkit-logs` 0.4.5 timeline snapshots, with stable occurrence identities, an exclusive matching cursor with explicit exhaustion, ordered merge and coordinated requests that ignore stale completions; a failed or expired refresh keeps the rows already loaded and an older page of a frozen snapshot reads with warnings. `SystemClient` gains the page call (`tauriSystemClient()` implements it).
- Added `./processHistory` (`recordProcessHistory(history, rows, now)`, `processHistoryKey`, `ProcessSample`, `ProcessHistory`, `HISTORY_SAMPLES`, `HISTORY_PROCESSES`): one history per process, keyed by pid and start time so a reused pid starts empty, members kept in order, 120 samples per process and 2,000 processes at most, and a disk rate that is dropped when there is no previous reading, the lifetime total went backwards, the member set changed, or the gap is over ten seconds. The chart rendering, labels and layout stay the host's. Moved from Pulse's `Monitor.tsx` (the same logic as the copy in `@rightkit/agent-ui-approvals`).
- Added `./visiblePoll` (`startVisiblePoll(read, ms, apply)`, `useVisiblePoll(read, ms, apply)`, `PollOutcome`): reads at once, on every tick of `visibleInterval` (skipped while the host's window is hidden, run once when it is shown again) and hands each outcome to `apply`; a reply after disposal and a reply older than one already applied are ignored. Replaces the per-probe `useEffect` + `visibleInterval` + `alive` pattern Settings repeated for the disk-index health (10 s), the Full Disk Access probe (3 s) and the Windows permissions list (3 s); the hook keeps the latest `read` and `apply` without restarting the poll.

## 0.2.1

- Added: `./tauri` entry with `tauriSystemHost({ appName, storagePrefix }, options?)` (the whole `SystemHost`), `tauriSystemClient()`, `tauriAppsClient()` and `tauriSystemSubscribe(options?)`: the 0.1.x commands and argument shapes, the `metrics_*`, `activity_lease`, `cleanup_history` and `initial_app` commands the views called directly, and the 9 events, with `listen` and `events` options. Dependency added: `@tauri-apps/api`, used by that entry only.

## 0.2.0 (unpublished)

Taken on the recommended option of the shape review, pending the owner's confirmation.

- BREAKING, transport injected: no `@tauri-apps/api` import and no command name is left in the package. `api` and
  `appsApi` are the host's `SystemClient` and `AppsClient` (typed interfaces), configured once with
  `configureSystemHost({ client, apps, subscribe, appName, storagePrefix })`; native events arrive through the
  typed `subscribe` (`SystemEventMap`). Cleanup's private second client over the same commands is gone (it uses
  `api.cleanup*`, with `cleanupHistory` added and its result types merged into the client's); metrics, the
  activity lease, `initial_app` and the window-visibility event go through the clients too.
- BREAKING, product strings host-supplied: "Pulse" in Cleanup, Activity, Storage, Drive health and Apps is
  `appName`; the `pulse.hub.*` local-storage keys are `storagePrefix` + the view's key.
- BREAKING, non-system modules out:
  - deleted (Pulse keeps its own copies in its hub; the owning packages are `@rightkit/agent-ui-*` for chat,
    `@rightkit/onboarding` for onboarding, `@rightkit/legal-ui` for legal): `views/Chat`, `chat.css`,
    `onboarding/*`, `lib/legal`, `lib/onboardingSettings`, `lib/rk` (logging and device clients created at
    import time), and the unused nearby-sharing client (`shareApi`; nearby sharing is `@rightkit/send-ui`'s);
  - moved to `@rightkit/agent-ui-approvals` (`src/remote`), the Pulse hub screens that are their only users:
    the device-link, remote-approval, remote-unlock, browser-login, secure-box and notch-setting clients and
    types, `views/LauncherSettings`, `views/NearbySettings`, `views/settingsKit`, `lib/qr`, `lib/chatKind`,
    `membrane.css`, `settings.css`.
- Dependencies removed: `@tauri-apps/api`, `@rightkit/legal-ui`, `@rightkit/logs`, `@rightkit/onboarding`,
  `@rightkit/tauri`, `@rightkit/tauri-shell`. Exports: `./host` added; `./lib/qr`, `./onboarding/gate`,
  `./views/LauncherSettings`, `./views/NearbySettings`, `./views/settingsKit`, `./views/membrane.css`,
  `./views/settings.css` removed.
- Monitor and Overview are not added: they sit in `@rightkit/agent-ui-approvals` (`src/remote`) with Pulse's other
  hub screens; the description no longer names them.

## 0.1.0

- First release. System monitor views (activity, storage, cleanup, duplicates, drive health, apps, chat) and chart helpers for desktop utility apps.
