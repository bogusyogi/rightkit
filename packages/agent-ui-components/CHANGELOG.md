# Changelog

## 0.3.0

- **Breaking:** the settings surface carries no Telegram or remote-channel state: `useTelegramState`, the `telegram` surface argument, `loadTelegramStatus`, the Telegram fields of the settings draft and the Telegram and channel props of `SettingsPaneProps` are removed. Needs `@rightkit/agent-ui-core` 0.3 and `@rightkit/agent-ui-settings` 0.3.

## 0.2.0 (unpublished)
- Security, not compiled: `buildConnectionLabel` called `http://localhost:80@evil.example` the local engine; it now reads the host with `new URL()` and says `unreadable address` when it cannot.
- Fixed, not compiled: the files tree did not follow focus when its element appeared after the first render, so Enter opened the previously active row instead of the focused one. Not compiled.
- Recovery view offers, conductor row state, menu picks, composer prompt choice, external conductor notice, compaction offer and disabled paste move from the desktop app. `modelMenuActions` returns `openModelSettings`. Not compiled.
- Rules moved from the desktop app: browser control gating, template row and export rules, review and attention action gating, delivery trust fallback, agent reply state, recovery form exits, sub-agent visibility and the conductor menu. **Breaking:** `useHarnessStatus` takes `providerId` and `providerIds` instead of `target`. Not compiled.
- Added `runMenuAction` to `useSessionDialogs`, `useOpenDiagnostics`, `useWorkspaceFileReveal`, `startSessionInWorkspace`, `isConductorModelSelected`, `dismissModelMenu` and `reportUndoRunFiles`. Moved from the desktop app. Not compiled.
- Moved from the desktop app, not compiled: `components/useTranscriptRows`, `components/codeLines`, `useFixedRows` and `windowsFixedRows`; `useEnvironmentsPanel` returns `canAct`, `canUse` and `toggleRunLogs`; `useBotsPane` returns its draft edits; the files tree hooks decide the context action, picker closing and which view to show, and export `filesRowElementId`.
- New `hooks/app/useAppSessionEvents` (which stores each session event reaches), `hooks/app/useSessionViewState` (edits are asked for by default), `useSettingsModal` in `hooks/useShellUiState` and `useConnectionRecovery` in `hooks/useRecoveryScreen`. Moved from the desktop app. Not compiled.
- `useDockSurfaces` returns `activeToolPanel`, `agentsPanelOpen`, `railShown` and `toggleMaximized`; `lib/shellLayout` adds `dockPresentation`, `headerToolsShown` and `maximizeToggled`; `EMPTY_PLUGIN_INSTALL_DRAFT` is exported; `useReviewPane` clears a pending undo on undo and on picking a file; `useBrowserPane` returns `cancelProfileShare` in place of the two confirm setters. Not compiled.
- Added `groupMatchCount`, `searchHitRow`, `sessionRowTags` and `modelOptionState`; `useAttentionPanel` returns `snoozeControl`. Moved from the desktop app. Not compiled.
- `SettingsNavItem` takes the host's icon type, `SettingsNavGroup` its group ids and `navItemForTab` its item list; `SkillsView` comes from `@rightkit/agent-ui-settings`. Not compiled.
- `formatAgentElapsed` takes `{ hours: false }` to keep counting in minutes; it and `formatAgentTokens` read a fraction as its whole part and a value that is not a positive number as zero. Not compiled.
- Added rules moved from the desktop app, among them `agentLiveness`, the connection profile and editor rules, `cappedRateLimit`, `environmentRuntimeState`, `fileTypeBadge`, `stepIssues` and `deliveryCommandSucceeded`; the activity, attention, bots, browser, harness, environments, search, review, run strip and recovery hooks now also return what may be done and what to show. Not compiled.
- Added `undoRunNotice`: the message and tone after an undo, moved from the desktop app. The host passes the wording. Not compiled.
- **Breaking:** `permissionRulePresets` is `PERMISSION_RULE_PRESETS`, with an `id` in place of each `label`; the host supplies the wording. Not compiled.
- Verdict actions, run-step toggle, template filing and picker state, diff line number and `canSubmit`, title-bar tool state and the Pro step rule are exported here. Not compiled.
- The shown permission mode stayed old after a plan approval, a slash command or a turn; it is now read again each time. Not compiled.
- After reading the away digest, everything watched since still counted as missed; the place follows the transcript again. Not compiled.
- A browser refusal from one chat stayed on screen in the next; switching chats now clears it. Not compiled.
- The file tree jumped to the active row on a folder click or file change, and Enter opened a row other than the focused one; it now scrolls only when the active row moves, and a clicked or focused row is active. Not compiled.
- The browser address, zoom, viewport and profile fields were overwritten while typing; they now change only when the value does. Not compiled.
- Review showed "no diff body available" after the agent used a tool; the open diff is now read again. Not compiled.
- A file edited again after Keep or Undo still showed kept or reverted; it now shows as unreviewed. Not compiled.
- A refused browser action showed nothing; the pane now shows why. Not compiled.
- Quiet hours such as "9:00-17:00" were silently dropped; one-digit hours are accepted and an unreadable window stops the save and is named. Not compiled.
- **Breaking:** `splitTrigger` is gone (it listed every bot trigger as cron); show the trigger's `schedule` and `expression`. Not compiled.
- Quick open listed only root names, folders included; it now lists files by path and, given `search`, finds nested ones through the daemon. Not compiled.
- Editing a saved connection unticked "Trust private network" and wiped headers and manual models; they are now kept. Not compiled.
- A dropped file that is not an image showed as attached and vanished on send; it is now refused with a message. Not compiled.
- The "while you were away" card was never offered; returning to a session that moved on now offers it. Not compiled.
- **Breaking:** changing session showed, and the next message applied, "Ask"; the mode is now read from the session, is `null` until read, and `setPermissionModeState` takes a state updater. Not compiled.
- A failed CLI sign-in said nothing; `onLoginCliProvider` now rejects with the reason. Not compiled.
- **Breaking:** `useSkillsRuntime` never saves over a skill that changed since it was read: the draft stays, `skillConflict` has the newer skill, and `keepSkillDraft` or `inspectSkill` settles it. `SettingsPaneProps` requires `skillConflict`, `onReReadSkill` and `onKeepSkillDraft`. Text typed while a save runs stays, and a late answer for one skill no longer lands in another.

- `useTelegramState` also returns `failures` and `reset`; `useSessionLifecycle` uses the shared `parseToolList`.
- New `useFixedRowWindow`, `fixedRowWindow` and `FIXED_ROW_THRESHOLD`; `useVirtualRows` takes a gap, a threshold and an outer scroll container.
- New `goalRunAction`, `conductorHasModels`, `ATTENTION_STATE_ORDER`, `SETTABLE_ATTENTION_STATES`, `withExecutionBackend`, `issueLine`, `issueKey`, `formatRevisionRequest`, `activeEnvironmentId` and `isScriptRunUnfinished`. `useComposerMenus` returns `toggleModelMenu` and `pressConductor`; `executionBackendSelection` returns `enabledBackends`; `attestationAge` defaults to one day.
- Changed: `useBotsPane` returns `startCreate`, `startEdit` and `canRun` in place of `setEditingExisting`. The `useAttentionPanel` policy setters take the typed text and hold it to its minimum.
- **Breaking:** the screens an app draws itself are gone, with their class, look and label props and their subpaths; the hooks, rules and types behind them stay. Lines below that announce such props no longer apply.
- New `applyEntryStage` in `components/review/useReviewPane` and `groupByScope` in `components/review/reviewDiffModel`. `./styles.css` is gone with the last component that needed it.
- New subpaths `lib/hostSkillMetadata` and `components/themes/ImportedThemeProvider`; `useSearchPanel` exports `searchStatusKind`, `contentHitCount` and `matchStart`.
- New subpaths `components/bots/botsTriggers`, `components/panels/kebabMenuItems` and `hooks/connectionEditorSubmit`.
- `WorkspaceQuickOpen` and `WorkspaceRecentMenu` load in plain Node: their import of `useFilePalettes` names its file extension.
- **Breaking:** `SettingsPaneProps` requires `onAllowLspServer` and `onAllowDiscoveredLsp`; `lspDraft` rows are `LspServerDraft` (bogusyogi/coderight#567).
- `ComposerIsland` and `buildComposerProps` take an optional `usageNote`, shown in the usage panel; `buildComposerProps` has its own entry point.
- `SettingsPaneProps` and `buildSettingsPaneProps` have their own entry points and serve the desktop app: MCP approve and login, the skill benchmark run and `onSelectPermissionMode` are supported; handlers and fields only one host has are optional; `runtimePaneProps` takes the host's runtime tab type; `SettingsTab` includes `shortcuts`.
- **Breaking:** `hooks/app/useAppSurfaces` (now an entry point), `buildSettingsSurface` and `buildSessionSurfaces` take the host's settings pane and composer builders. The surfaces wire sidebar archiving, forward `selectPermissionMode` and `usageNote`, and block model switching until a session exists.
- `AssistantMessage` has its own entry point and takes `textClassName` and `contentLook`.
- `BrowserPane` has its own entry point and takes `look` (class names, the empty-state words and an optional empty-state mark).
- `SkillsTab` has its own entry point and takes `look` (`skillsTabLook`: class names and an `Offline` slot), passed down to every skill panel. A skill proposal now has one "Run benchmark" button (`onRunBenchmark`, `onRunSkillProposalBenchmark`) in place of Pass and Fail.
- `lib/appSurfaceProps/shared` (header builders, connection label, `WorkbenchContentProps`), `buildSidebarProps` (takes `onArchive`) and `buildWorkbenchProps` are exported from their own entry points; the desktop app copies are removed.
- **Breaking:** requires `@rightkit/agent-ui-core` 0.2; its types are in the public API. `SkillEffectsText` is gone; use `skillEffectsText` in `@rightkit/agent-ui-settings`.
- QA scenarios, the `?qa=1` branches and the licence-gate QA bypass are gone; the opened-urls event, stored conductor model key, skill metadata key and template export name follow `setHostAppName()`; `AppBody` draws the current `AppShellHeader` and takes `onOpenPalette` and `banner`; `readReply` reads `90`, `90%` and `9/10`, and `activityFileChangeStats` counts changed lines that start with `--` or `++`; the memory pane and `RecoverableFileOperationToast` are removed (their daemon routes are gone).
- New `hooks/app/surfaces/sessionActions` (rename, archive, fork, delete and continue-on-account; archiving clears the selection only when the archived session is selected) and `lib/onboardingGate`.
- Desktop app contracts: `AppSurfaceInputs` takes runtime-tab and settings-tab type parameters and `usageNote`; `PermissionsSelectTabProps`, `SkillGovernanceRunPanelProps` and `SkillProposalRunActionsProps` carry select-mode and run-benchmark callbacks; `buildWorkbenchProps` forwards `onApproveRemember` and `isWorking`. `components/settings/types`, the settings tab prop contracts, `hooks/app/surfaces/types` and `lib/appSurfaceProps/buildSessionSurfaceProps` are exported.
- Added: optional class name props and an `Offline` slot on the skill list, skill detail and provenance review panels, with entry points for them. Defaults keep the present look.
- `components/run/runFacts` gains `sendBackText`.
- `useBrowserPane` exports `screenshotPointLocator`; `BrowserPane` uses it.
- `LastTurnUsageBreakdown` takes `classNames` and has its own entry point.
- `AccountModelPicker` takes `classNames` and has its own entry point.
- Composer rules now exported: `getMediaPreviewKind`, `formatAttachmentSize`, `routeComposerPaste`, `filterWorkspaces`, `commandTitle`, `skillSourceLabel`, `pickPopoverItem`, `agentOutcome`; `useActivityStack` returns `elapsedMinutes` and `contextUsage` returns `totalTokens`.
- New entry points `hooks/composer/useComposerSelection`, `useComposerMenus`, `useComposerPicking` and `useComposerSubmit`. `ComposerIsland` uses them and the shared attachment, template and elapsed-time code; only image files now join the byte attachments, every picked file still gets a reference.
- `ConnectionSwitcher`, `HarnessStatus` and `BackgroundTasksPanel` use the hooks of the same name instead of private copies.
- New: `components/useSessionListRows` (virtualised row placement and what a session row says). `components/sessionRowState` gains `hasPinTag`, `shortModel` and `selectRowOnKey`.
- New: `lib/shellLayout` and `hooks/app/useShellShortcuts`, `useSessionDialogs`, `useShellPanels`, `useWaitingFilter`, `useShellAccounts`, `useFrameState` (the desk shell's rules and state). `useDockSurfaces` gains `toggleRail` and `foldRail`.

- The skill list, governance, draft review and detail panels take more derivations from `@rightkit/agent-ui-settings`; `SkillEffectsText` is now `skillEffectsText` there.

- `BotsPane`, `BrowserPane` and `TemplatePicker` use their shared hooks; `useBlindCompare` now lives in `@rightkit/agent-ui-workbench` and is re-exported here.
- The skills panels and diagnostics readiness take their derivations from `@rightkit/agent-ui-settings`.

- `hooks/useHarnessStatus` gains `attestationAge`.
- New: `components/run/runFacts` (model, span, cost and reply parsing), `components/run/useRunStrip` and `components/run/useRunPanel`.
- New: `components/app/usageDerivations` (`contextUsage`, `rateLimitChoices`).
- New: `components/app/useLegalGate`, `components/app/useAccountNotices` and `components/app/composerIsland/useActivityStack`.
- `useAttentionPanel` now returns `actions` and `needsDecisionCount`.
- `useBotsPane` now owns run, enable, export, delete and import; `BotsPaneLabels` gains their wording.
- New: `components/useSidebarSessions` and `components/review/useEditedFiles`.
- New: `components/delivery/useDeliveryPanel` and `components/environments/useEnvironmentsPanel` (pane loading, gates and actions).
- New: `components/panels/useFilePalettes` (`useQuickOpen`, `useRecentFiles`), which the quick-open and recent-file panels use.
- New entry points `hooks/app/useCliAccountProfiles`, `hooks/composer/useElapsedSeconds`, `hooks/composer/useMenuNavigation` and `lib/composer/attachmentFiles`.
- New entry point `hooks/app/useDockSurfaces`.
- New entry point `hooks/useSkillsRuntime`. It also returns `runSelectedSkillProposalBenchmark`, which has the engine run the proposal benchmark.
- Add `components/review/undoRunFiles`.
- New: `useSearchPanel`, `useAttentionPanel` and `useSkillsPicker`, which the panels of the same names now use.
- New: `useBrowserPane` and `useBotsPane` (pane behaviour; failure and confirmation wording passed in).
- New: `useReviewPane` (review pane behaviour; author and revision-request wording passed in) and `filesPanelModel` (live tree, filtering and row windowing hooks), which `FilesPanel` now uses.
- New: `hooks/useBackgroundTasks` (agent run split, liveness, elapsed and token formatting).
- New: `components/review/useReviewDiff` (hunks, comment placement, search filter, comment editor state).
- New: `hooks/useProjectPicker` and `hooks/useConnectionSwitcher` (state and actions; the folder dialog and wording are passed in).
- New: `hooks/useRecoveryScreen` (retry, local restart and remote-form behaviour; the restart command is passed in).
- New: `hooks/useBlindCompare` (blind model comparison state; the run and judge calls are passed in).
- New: `hooks/useHarnessStatus` (attestation load and re-verify; the daemon calls are passed in).
- New: `hooks/useTemplatePicker` (prompt-template picker state, filtering, grouping, dismissal and group editing).
- New entry point `hooks/useTemplateLibrary`: the prompt template library with pins, groups and bundle import, and `downloadJson`.
- New entry point `hooks/useShellUiState`; `SettingsTab` gains `shortcuts`.
- New entry points `hooks/useOrchestrationSettings`, `hooks/usePluginsRuntime` and `hooks/useSkillsRuntime`. Settings save sends only changed model choices and reloads; skills gain `runSelectedSkillProposalBenchmark`; the plugin marketplace is skipped when the host declares no route for it.
- New app-shell hooks under `hooks/app/`: `useSettingsSurfaceLoaders`, `useToolsetSettingsState`.
- New entry points `state/mcpStore`, `state/permissionsStore` and `state/storeSelectors`. The MCP store takes CodeRight's approval and sign-in actions and reads server-mode status only when the host declares that route; the permissions store ignores a 404 from the rule list.
- New entry points: `components/app/composerBarHelpers`, `components/app/composerIsland/format`, `hooks/app/useAppAdminActions`, `hooks/app/useAppEffects`, `hooks/useComposerCompletions`.
- `useAppEffects` loads tasks when the engine becomes healthy, owns Escape through `useEscapeOwner` at the lowest priority, takes an optional `permissions` store, and no longer requires `loadPluginMarketplace` or `clearQueuedMessages`.
- `useComposerCompletions` keeps the active option until the trigger changes.
- New entry point `hooks/useSessionLifecycle`, now the CodeRight behaviour: the workspace comes from the first visible session, composer text is kept when a session is created from an empty state, `deleteSessionById` resolves true or false, and there is no preview-mode or "Session created" status.
- Subpath exports for the modules CodeRight now imports: the run-changes client, store and hooks, the run event and roster hooks, the review diff model, the session row state rules, and the thinking indicator, rich composer editor, title bar slot portal, context format, activity label and goal parser modules.
- The run-changes client takes CodeRight's newer behaviour: sub-agent proposals (`decideProposal`), snake_case request bodies and camelCased responses. The store tracks viewed files.
- `LongTranscriptViewport` keeps measured row sizes in state and takes an optional `rowGap` for the default density (unset keeps 8px, `gap-2`).
- New: `useVirtualRows` and `useProjectSessionRows` (virtual list measuring and project grouping rows; wording is passed in).
- New: `useRunEvents`, `useRunRoster`, `reviewDiffModel` and `sessionRowState` (wording is passed in as labels).

## 0.1.2

- `BackgroundTasksPanel` names the host app in the isolation badge (it printed the literal "${hostAppName()} gateway"). The attention panel's "history preserved" is the `attentionHistoryLabel` host option; the sidebar's "Session options" panel renders when `newSessionOptionsPanel` is on (defaults: "history preserved", off).
- Polls (browser pane, terminal processes and logs, orchestration settings) use `setVisibleInterval`. `useAppEffects` takes an optional `pendingQuestion` and exports `shouldInterruptOnEscape`: Escape does not interrupt a turn while a question is pending (unset keeps the old behaviour).
- `VirtualSessionList` and the shell header title use `sessionDisplayTitle`. The project picker records the open project as a recent one; the environments panel names kinds the runtime cannot run yet in one line; the transcript follows content growth while stuck to the bottom; the conductor selector shows the session's own model; the transcript reserves the minimap strip; the composer shows a model selected through a config route. `appName` re-exports `@rightkit/agent-ui-core/appName`.

## 0.1.1 (unpublished)

Shape review 2026-11-11 (`docs/audits/2026-11-11-shape-matrix/reports/dictation-library-ui-redraw-design.md`). Taken on the recommended option, pending the owner's confirmation.

- The voice conversation loop moved here from `@rightkit/dictation-ui` 0.1.0 (`src/voice`), its only user: `VoiceConversation` (`components/voice`), `useVoiceConversation` and `useMicRecorder` (`hooks/voice`), exported from the root. Its copy of the icon set is dropped; it uses `@rightkit/agent-ui-core`'s `Icon`.
- The dependency on `@rightkit/dictation-ui` is removed.

## 0.1.0

- First release. Coding-agent UI components: app frame, chat, composer, review, panels, delivery, remote and usage.
