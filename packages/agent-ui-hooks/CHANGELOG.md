# Changelog

## 0.2.1

- Depends on `@rightkit/agent-ui-core` 0.3. No other change.

## 0.2.0 (unpublished)
- `usePersistentTerminal` comes from `@rightkit/terminal-ui` (new dependency). Not compiled.
- Added `hunkDecisionBlocked`, moved from the desktop app. Not compiled.
- Added `drainDeeplinkQueue`, which `useAppEffects` reads queued links with, and tests for the queue. Not compiled.
- Added `useAwaySummaryDismissal`, moved from the desktop app. Not compiled.
- Added `useIncomingDeeplinks`: a session link opens that session on the session pane. Moved from the desktop app. Not compiled.
- Added `turnGroupState`, `isRunWorking`, `verdictLinksShown`; `useDaemonConnection` returns `saveUnsavedProviderKeys` and `retryConnection`; `useAppInteractionActions` treats an unset new-session driver as `native`. Moved from the desktop app. Not compiled.
- `useDictation` returns `status` (see `dictationStatus`) and `useConductorSelection` returns `driverSend`, moved from the desktop app. Not compiled.
- Added `workspaceStartupPhase` and `workspaceStartupNeedsUser`; `useDictation` returns `recording` and `working`. Not compiled.
- Added `deleteSessionAndQueue`, `openIncomingDeeplinks`, `railTasks` and `workspaceStartupTaskPhase`, moved from the desktop app. Not compiled.
- `hooks/useRuntimeAggregates` exports `DEFAULT_SPEC_CONSTITUTION_DRAFT`. Not compiled.
- A steered message left the queue while it waited for a mode pick, and was lost if the pick never answered and the app closed; it now stays queued until the pick is written, and is steered only if the run is still working. Not compiled.
- A prompt to Claude Code could run in the old mode when another was picked while it was starting; `useDriverConductor` now waits for the pick again just before the prompt, and does not send it if the pick failed. Not compiled.
- A queued message steered during a run could later go out in the old mode after a failed pick; it is now held with the rest of the queue. Not compiled.
- A team goal was stored although a failed mode pick kept it from starting; it now waits for the pick before storing it. Not compiled.
- A queued or just-typed message could run in the mode before the one on screen; it now waits for the pick, and is not sent if the pick fails. Not compiled.
- A failed mode pick could put one chat's mode on another, and picking the shown mode did nothing; only the chat that picked is restored, and every pick is written. Not compiled.
- After a failed save, Save stayed disabled until another edit; `useEditorBuffer` returns `saveFailed` so it can be tried again. Not compiled.

- Editing a sent or queued message keeps the unsent draft, its attachments and references: the message goes ahead of it instead of replacing it. Not compiled.
- `useDictation` stops at the ten minute recording limit and hands over the text. It stayed on "recording" while nothing more was recorded.
- One edit turned every CRLF of a memory file into LF; a file that is all CRLF now stays so. Not compiled.
- A save the server refused (403, 404, 413, 415) said nothing; `useEditorBuffer` now keeps the reason in `status` and `reason` until the next edit. Not compiled.
- A file that stopped being text under an open draft was set "ready"; it is now flagged. Not compiled.
- Sending a message rewrote the session's permission mode, turning Plan into Ask; only the mode picker writes it now. Not compiled.
- A refused browser open, navigate, reload, back or forward showed nothing; the error is now reported. Not compiled.
- `useAttachmentStaging` takes `imagesOnly`, and `onStatus` says which files were refused. Not compiled.
- A session that can no longer be saved ends the turn and says why; it stayed working for ever. Not compiled.
- An interim answer (after a steer, a Stop hook or a goal step) no longer ends the turn: working stops on `sessionTurnFinished`, so a queued message is not sent into a running turn. The transcript poll after a send is removed. Not compiled.
- `useAppInteractionActions` runs slash commands through the shared `runCommand`; behaviour is unchanged.
- Added useHunkDecisions, settleHunkDecision and hunkBodyRows for reviewing a diff hunk by hunk.
- New `engineState`, `preferClaudeUsage`, `toolResultCount`, `latestTurnTests`, `resultForGroup`, `isSessionEmpty`, `isLearningProposalLocked` and `newestAuditEntriesFirst`.
- Changed: a connection status that says the data is stale stays until the next status, as a starting one does.
- Text typed while a save runs is no longer lost in `useEditorBuffer` and `useMemoryFiles`: a save is done with the text it sent, and the rest stays a draft. A save that is refused because the file changed shows the file as it is now, so "re-read" no longer brings back the text that was opened. A file someone else changed right after the save is a conflict.
- `useWorkspaceFile` has `keepLocal`, and `refresh` no longer replaces text the user is typing (`isDirty`): a changed file is a conflict. Saves of one file run one after another, so a quick second save is not refused, and the answer to a save no longer lands in a file opened since.
- **Breaking:** the screens an app draws itself are gone, with their class, look and label props and their subpaths; the hooks, rules and types behind them stay. Lines below that announce such props no longer apply.
- New hooks `useWorkbenchDerivations` and `app/useDeeplinkQueue`; new `useWorktreeProject`.
- New hooks `useAttentionDensity`, `useEscapeClosesPanels` and `useOpenRightPanel`; `useDictation` exports `dictationQueueWhy`.
- **Breaking:** requires `@rightkit/agent-ui-core` 0.2; its types are in the public API. `isPlaceholderSessionTitle` moved to `@rightkit/agent-ui-core/lib/sessionTitle`.
- Storage keys, stream event names and session export names follow `setHostAppName()`; `ONBOARDING_MODEL_KEY`/`CONDUCTOR_MODEL_KEY` become `onboardingModelKey()`/`conductorModelKey()`, `HERMES_PATHS_MIME` becomes `WORKSPACE_PATHS_MIME`, `useDictation` takes `unavailableText`, and `useRecoverableFileOperations` (daemon routes gone) is removed.
- `hooks/useSessionRail` adds `useProcessStop` and `projectSessionRail` (goal line, checks, spend, change totals).
- New app-shell hooks under `hooks/app/`: `useSessionAttentionSync`, `useSessionUsageCounters`, `useTerminalPanelState`, `useAwaySummaryState`, `useSessionSpecBinding`, `useWorkspaceRoot`, `useProviderKeyMissing`, `restoreQueuedMessage`, `useConductorSelection`.
- New entry points `hooks/useSessionBranching`, `hooks/useAttentionNotifications`, `hooks/useConductorDiscovery` and `hooks/useDriverConductor`.
- New `hooks/useSessionRail`: running-process, agent-roster and delivery-push polling, done rows, elapsed time and engine host.
- Hooks and helpers follow CodeRight's current desktop; adds `useClaudeSessionUsage`, `useDictation`, `usePersistentTerminal` and `useTranscriptSteps`.
- `DiffView` shows one unified row list instead of Before and After columns.
- `useWorkspaceStartupProjection` no longer listens for startup events; `view.output` is always empty.
- `useSessionList` skips a search hit with neither title nor known session, and shows readable snippets.

## 0.1.1

- The history poll of the event stream and the driver status poll use `setVisibleInterval`: no tick while the window is hidden. Its `@tauri-apps/api` `invoke` and `listen` calls go through `@rightkit/agent-ui-core/host/tauriHost`.
- `useBrowserWorkspace` treats "session not found" from a background load as the empty state, not an error.
- The session export (`renderStructuredSessionMarkdown`, `renderTranscriptMarkdown`) titles an assistant turn with the `assistantExportLabel` host option (default "Assistant") and tolerates a message without `toolCalls`.
- `appName` re-exports `@rightkit/agent-ui-core/appName`, so `setHostAppName` and `setHostOptions` are shared with core.

## 0.1.0

- First release. React hooks for coding-agent UIs: sessions, composer, workspace files, approvals and runtime.
