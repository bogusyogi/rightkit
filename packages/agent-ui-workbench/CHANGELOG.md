# Changelog

## 0.2.1

- Depends on `@rightkit/agent-ui-core` 0.3. No other change.

## 0.2.0 (unpublished)
- **Security:** `sanitizeHref` is the shared `@rightkit/doc-render` filter. A link that names another host without a scheme is now refused. Relative references may carry `?` and `#`. Not compiled.
- **Breaking (unpublished):** `turnResultSections` takes `entries` and returns `changes` and a named reviewer; added `turnTestsReading`. Not compiled.
- Added `turnResultSections`, `submitStructuredAnswers`, `driverStripButtons`, `scheduleIdFixed`, `canRefreshTriggers` and `triggerIdLocked`, moved from the desktop app. **Breaking:** `useStructuredAnswers().answers` is replaced by `submit(onSubmit)`; `useDriverLifecycleStrip().showRetry` is replaced by `buttons`; `useWebhookTriggers` now requires `loading`. It also returns `canRefresh` and `idLocked`. Not compiled.
- Moved from the desktop app, not compiled: `toolResultKind`, `toolResultText`, `messageCopyText`, `sameGroupViewProps`, `useStepDisclosure`, `toolCallDisplay`, `editedFilesReviewHandler` and `textReferenceParts`.
- Added `useCompetingTaskSelection`, moved from the desktop app. Not compiled.
- `components/workbench/useCompetingResults` exports `hostCompetingResultsClient`, moved from the desktop app. Not compiled.
- Breaking: `components/workbench/useCopyState` moved to `@rightkit/agent-ui-core/hooks/useCopyState`; `useWebhookTriggers` takes `onDelete` and returns `requestDelete`, `cancelDelete`, `confirmDelete`; `useReviewRoom` uses the shared shell's room commands unless a transport is passed (`hostReviewRoomTransport`). Not compiled.
- Added `driverSurfaces`, `sessionBadgeValue`, `awaySummaryState`, `extractCommandExit` and `useSessionToolApproval`, moved from the desktop app; `useBlindCompare` returns `isWinner`, `useReferenceChip` returns `isTag` and `tagOpens`. Not compiled.
- Added `SpecsRuntimePanelProps`, `canBindSessionSpec`, `messageTargetText` and `canOpenRunArtifact`; `runtimeLabel` takes a host's own names. Moved from the desktop app. Not compiled.
- **Breaking:** `useTeamActions` takes `pendingName` and returns `canDelete` and `isRunning`. Not compiled.
- Added `referenceDisplayName`, `findCountLabel` and `dispatchKind`; `useBlindCompare` returns `canRun`. Not compiled.
- Added `transcriptChip`, `summarizeSteps`, `stepBucketQuantity`, `stepCallLabel`, `renderSegmentReference`, `taskStorePathOf`, `taskMetaFacts`, `taskShellFacts` and `goalVerificationState`, moved from the desktop app. The host passes the wording. Not compiled.
- Rules CodeRight's runtime and spec panels held are exported here: artifact row fallbacks, recipe, schedule, review-room, webhook and benchmark rules, status tones, percent and hash formatting, list limits, the lab-view picker entry and the file viewer's `notice`. Not compiled.
- After a failed save the file viewer's Save stayed disabled until another edit; it can be pressed again. Not compiled.
- Added foldTranscriptEvents, previewToolArguments with the tool output limits, referencePresentation, scoreTier and mopRateTier.
- Fixed: a benchmark runs only with 1 to 20 repeats; the file viewer saves only a ready, changed buffer and returns canSave and canRevert; useCopyState clears the opposite flag.
- **Breaking:** the screens an app draws itself are gone, with their class, look and label props and their subpaths; the hooks, rules and types behind them stay. Lines below that announce such props no longer apply.
- `TasksPaneProps` is exported from `components/workbench/taskState`.
- New subpaths `components/workbench/textReferences`, `components/workbench/clampText` and `components/runtime/runtimePaneTabs`.
- New subpaths `components/runtime/panels/formatPanelTime`, `components/workbench/stepDisclosure`, `components/workbench/transcriptDisplay` and `components/workbench/transcriptEvents`; new `planStepRows`, `looksLikeDiff` and `turnResultMeta`.
- `MarkdownArtifactView` takes an optional `look` object and `markdown` renderer; its default renderer now loads lazily.
- `RecipeScheduleDialog` takes an optional `look` object; defaults are the same as before.
- `ReferenceChip` uses `useReferenceChip`; it and `ReferenceChipStrip` take an optional `look` object; defaults are the same as before.
- `WorkspaceFileViewer` takes an optional `look` object; defaults are the same as before.
- `RuntimePane` takes the desktop app's view picker (lab views behind a toggle; Automations and Inbox are not offered) and optional `components` and `look` overrides; class defaults are the same as before.
- `TastePanel`, `MetricsPanel` and the shared panel parts take an optional `look` (`PanelLook`); defaults are the same as before.
- `SpecsRuntimePanel` and its `specs/` children take an optional `look` object (`specs/specsLook`); defaults are the same as before.

- New `components/workbench/ClampedText` (long text clamped to three lines with a show more button), from the desktop app.
- `MarkdownText` takes `look` and reads `C:\\` and `.\\` paths; new `LazyMarkdownText`. `RenderedMessageContent` takes `look`, loads Markdown lazily and splits fences with `transcriptParsing`.
- **Breaking:** requires `@rightkit/agent-ui-core` 0.2; its types are in the public API.
- Fixes: `useReviewRoom` returns `refresh`; plan steps separated by blank lines stay steps; diff counts keep changed lines starting `---`/`+++`; coverage totals no longer count partial rows as covered. Hosts name their own exploration tools with `setHostExploreTools`; the duplicate `recipeVerdictClass` in `runtimeUtils` is gone.
- `WorkbenchContentProps` takes the desktop app's contract: `onApproveRemember`, `onOpenRunDetails`, `isWorking`, declined question answers, and a runtime-tab type parameter.
- New `components/workbench/useTranscriptFollow`, `calendarDay.calendarDayLabel` and `runPlacement.placeLatestRun`; `useWorkspaceFileViewer` returns `statusLabel`.
- Add `components/workbench/useDriverLifecycleStrip`: what the driver strip says and does; the strip uses it and reads the host app name at render time.
- `DispatchBadge`, `ReasoningBlock`, `ImageGallery`, `ReferenceLink` and `MessagesRuntimePanel` take optional `classNames`.
- New entry points `components/runtime/recipeVerdictClass`, `components/runtime/MessagesRuntimePanel` and `components/workbench/references/ReferenceLink`.
- `components/runtime/RuntimeStat` takes optional `containerClassName` and `labelClassName`; its defaults are the same as before.
- `components/runtime/specs/SpecExecutionActions` takes an optional `actionClassName` for its action buttons; its default is the present class. New entry point for it.
- The benchmark, team, plan, announcer and bubble components use their shared hooks.
- Add `components/useBlindCompare` (moved from `@rightkit/agent-ui-components`); `ComparePanel` uses it.
- Add `components/runtime/recipeRules`, schedule row state and delete confirmation, webhook delivery rows, spec coverage totals, submit rules and evidence state; the panels use them.
- Add `components/workbench/calendarDay`: whole calendar days between two dates.
- Add `components/workbench/references/useReferenceChip`: chip keyboard and action handlers.
- Add `components/runtime/useLabViewPicker`: lab view visibility for a host tab picker.
- Add `components/runtime/useTeamActions`: team run drafts and delete confirmation.
- Add `components/runtime/observationCounts`: observations counted per span.
- Add `components/runtime/harnessRadar`: capability, change and validation derivations.
- Add `components/runtime/finetuningFraction`.
- Add `components/runtime/useBenchmarkForm`: benchmark form state, run rules and row summary.
- Add `components/runtime/specs/derivations`: spec selection and session binding, completion gate state, verdict counts and workflow rows.
- Add `components/workbench/useQuestionCardKeys`: submit shortcut, Escape to cancel, cancel on an empty question set and the platform modifier label.
- Add `components/workbench/useQuestionCardKeys`: submit shortcut, Escape to cancel, cancel on an empty question set and the platform modifier label.
- Add `components/workbench/useToolApproval` (approve or deny over a host resolver, closed requests) and `editedFileTotals` in `transcriptParsing`.
- Add `components/workbench/useCopyState`: clipboard write with timed copied and failed flags.
- Add `components/workbench/runPlacement`.
- Add `components/workbench/useResultSummary`.
- Add `components/workbench/useCompetingResults`.
- Add `components/workbench/sessionRules`.
- Add `components/workbench/useRunAnnouncement`.
- Add `components/workbench/taskState`.
- Add `components/workbench/useApprovalCardFocus`.
- Add `components/workbench/useQuestionSelections`.
- Add `components/workbench/usePlanDraft`.
- Add `components/workbench/transcriptParsing`.
- `components/runtime/runtimeUtils` is exported as a subpath.
- Add `useReviewRoom`: review room join, live refresh and speaking over a host transport.
- Add `useWebhookTriggers`, `scheduleDraft` and `specs/coverage`: webhook panel state, schedule draft rules and spec coverage rows.
- Add `useWorkspaceFileViewer`, `useMarkdownArtifact`, `useImageGallery`, `useDocumentPreview` and `referencePresentation`: the logic behind the file, Markdown and reference viewers.

- `RuntimePaneProps` takes the host's own tab union as an optional type parameter.
- `useConversationFind` closes on Escape through the shell's escape-owner stack, so only the topmost owner reacts.
- `renderInlineReference` takes the host's own link component as an optional third argument, and the reference registry, actions, store bootstrap and zoom viewer are exported as subpaths.
- `ApprovalKeyHandler` answers `y` and `n` only while focus is in an element marked `data-approval-card`, ignores repeat and composing keys, and denies on Escape through the escape-owner stack. `PermissionCard` carries the mark and takes focus when nothing else has it.
- Add `components/workbench/stepBuckets`: group a turn's tool calls by kind with failures, edited files and duration.
- Add `useDriverLifecycle`, the polling and state behind the driver lifecycle strip.
- Add `components/runtime/contextStatus`: the context status reply normaliser and `useContextStatus`.
- Add `components/workbench/structuredAnswers`: selection state and index-keyed answers for structured questions.
- Add `components/workbench/turnDerivations`: prompt cache usage and the message behind a transcript group.
- The runtime pane types and tab labels are exported as subpaths.

## 0.1.1

- The webhook trigger panel's secret placeholder is the `webhookSecretEnv` host option (default `RIGHTKIT_WEBHOOK_SECRET`). `TranscriptStream` takes an optional `hasHistory` (default false) that hides the empty state when history is shown above. The driver lifecycle strip polls with `setVisibleInterval`.
- `appName` re-exports `@rightkit/agent-ui-core/appName`; `invoke` and `listen` go through `@rightkit/agent-ui-core/host/tauriHost`.

## 0.1.0

- First release. Workbench and runtime panels for coding-agent UIs.
