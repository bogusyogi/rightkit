# Changelog

## 0.3.0

- **Breaking:** the Telegram and remote-channel client is removed: `getTelegramStatus`, `getTelegramTest`, `getTelegramUsers`, `getRemoteChannels`, `saveRemoteChannelProfile`, `fanoutRemoteChannelMessage`, `sendRemoteChannelOutbound`, `state/telegramStore`, `lib/remote/telegramUserName`, their types, the three Telegram fields of a settings save, `telegramTokenConfigured` and `telegramAllowedUsers` of `RemoteSettings`, and the `telegram_chat` delivery kind. The coding agent's server no longer serves messaging channels.
- The generated daemon client is that of the server its owner builds today: eight `/remote` channel, Telegram and binding operations are gone (516 operations).
- `readServedRoutes` takes `sourceOf` and `version` for a host that holds the server crates in folders of its own under package names of its own; every location is then written as `<name>-<version>/<file>`.
- Removed two tests that compared the generated client with this repository's copy of the server; the server's owner checks the client against the server it builds.

## 0.2.2

- Fixed: the generated daemon client is that of `rightkit-agent-server` 0.7.5 again. The CLI provider and delegation-policy operations name their schemas and have response types.
- Fixed: `daemonContract` reads the request and response schemas from the crates split from `rightkit-agent-server` too. It takes `crateDirs` for a host that knows their folders.

## 0.2.1

- The protocol event union recognizes the harness replay event `assistantStepRecorded`.
- Follow daemon request schemas into the crates that mount their routes. The route reader also checks the same source files in a RightKit workspace.

## 0.2.0
- `lib/utils` exports `dataUrl` and `imageSource`, the one data URL rule of the desktop composer and the browser client. Not compiled.
- `useNewSessionForm` returns `canCreate`, the rule exported as `canCreateSession`. Moved from a host, not compiled.
- Fixed by hand in the generated daemon client: a stray trailing comma in the operation list, and a failed request reports the body's `message` first, as the generator writes it. No test in this package compares the client with its generator; the host's does. Not run.
- The daemon client checks a host ran moved here as package tests: the helper-to-operation table and scanner (`scripts/daemon-contract/helper-routes*.mjs`), the Rust mirror checks and the source rules. Not run.
- **Breaking:** `./daemon-contract` no longer exports `readDaemonSource` (and `scripts/daemon-contract/daemon-source.mjs` is gone); `readDaemonBarrel` in `scripts/daemon-contract/helper-routes.mjs` reads the daemon barrel for the package tests and is not exported.
- Added `mainAppLoader` and `shownTurnUsage`, moved from the desktop app. Not compiled.
- Added `shortcutActionWords`, moved from the desktop app. Not compiled.
- New `hooks/useCrashRecovery` (`usePaneRecovery`, `useRootRecovery`), `hooks/usePluginPanels` and `closeOnlyWindowControls`. Moved from the desktop app. Not compiled.
- New `hooks/palette/usePaletteController`: what the command palette lists and runs. The host passes its own views and glyphs. Moved from the desktop app. Not compiled.
- Added `formatScore`, moved from the desktop app. Not compiled.
- The host command table has the `devices_*` commands and `orchestration_competing_results`, with their types in `lib/types/remote-core` and `lib/types/execution`. Not compiled.
- New `hooks/usePendingConfirm`, `hooks/useNewSessionForm`, `hooks/usePendingSwitch` and `lib/conductorRoster`; `hooks/useCopyState` moved here from `agent-ui-workbench` and takes how long "copied" shows. Also `processOutputLine`, `isRemovableAccount`, `verifyCliProviderHarness` and the composer store's `appendToDraft`. Moved from the desktop and web apps. Not compiled.
- Added `isUntrustedContent`, `isSessionTitleAccepted`, `engineApprovalWait`, `openWorktree`, `environmentChipLabel` and `hasStreamingText`, moved from the desktop app. Not compiled.
- Added `shortcutActionLabel`, `groupShortcutActions` and `cloudPlatformLabel`, moved from the desktop app. New subpath `lib/executionPending` holds the execution store's pending keys and reads them back. Not compiled.
- `lib/crashSubsystem` also exports `crashDetails` and `copyCrashDetails`: the text a crashed surface offers to copy. Not compiled.
- New `shellWindowActionQuietly` and `quietWindowControls` for the caption buttons a host draws; `formatShortcutForDisplay` takes the text between keys as a fourth argument. Not compiled.
- New `lib/daemon/routePrefixes`: `DAEMON_ROUTE_PREFIXES`, the first path segment of every declared engine route, for a dev server's proxy. Not compiled.
- Added `harnessIsolationLabel`: the host passes its wording, and a mode the rule does not know is shown as reported. Not compiled.
- Added rules moved from the desktop app: `harnessIsolationKind`, `visibleStatusBarItems`, `sessionActionBadgeValue`, `blockingReadinessRows`, `readinessRowFix`, `capitalizeFirst`, `accountSwitchTarget`, `worktreeEmptyState`, `worktreeName`, `hasCacheUsage`, `turnContextPercent`, `formatCostEstimate`, `transcriptGroupKey` and `usePaletteOpenState`. Not compiled.
- **Breaking:** the host must register its icon component with `setHostIcon` (from `components/Icon`) once at startup. `Icon` keeps `IconName` and draws with that component; the glyphs and the `@phosphor-icons/react` dependency are gone. Without a registration icons draw nothing and the console says so once.
- The composer's `clear()` also leaves prompt history, so the next arrow key no longer brings the old draft back. Not compiled.
- Added `keptDraft` (text added after an unsent composer draft) and `cacheShareTier`, moved from the desktop app. Not compiled.
- New `runSessionCommand`: `runCommand` with compaction and goals sent to the one session. Not compiled.
- `providerDraftSaveState` says when the onboarding key step can save. Not compiled.
- Fixed: with 12 or more matching commands no skill was listed. Matching skills keep up to a third of the list.
- Fixed: the composer counted its padding as text and never shrank, so a one-line message grew as it was typed and stayed tall after deleting.
- Fixed: a command or skill whose long description starts with or holds the typed words was not listed.
- Fixed: a goal action finishing after a switch of session no longer shows the other session's goal there, or blanks the goal shown.
- Fixed: `describeDriverRecovery` called every failed driver read through the agent runtime an unsupported version. It now goes by the daemon's `failureReason`, which `DriverBindingStatus` now declares.
- The answer did not appear while it was being written, and a stored event could be lost after a live one. Live events are now shown without moving the resume position. Not compiled.
- Approving a plan right after picking a mode such as Ask could switch the chat to accept-edits; `resolvePlan` now waits for the pick before approving, and if the pick fails sends nothing and leaves the plan pending. Not compiled.
- A steer, a slash command (`executeCommand`) or a sent browser annotation could run in the mode before the one just picked; `steerMessage`, `executeCommand` and `sendAnnotation` now wait for the pick and send nothing if it failed. Not compiled.
- A goal was stored although a failed mode pick kept it from starting; `createGoal` now waits for the pick before storing it. Not compiled.
- A message could go out before the mode just picked reached the daemon; `sendMessage`, `orchestrate` and `runCommand` now wait for it and send nothing if it failed. Not compiled.
- Approving a plan or running a slash command changed the mode unseen; `resolvePlan` and `runCommand` now ask views to read it again (`subscribePermissionModeReads`). Not compiled.
- One edit to a file with mixed line ends turned every CRLF into LF; lines the edit left alone now keep their own end. Not compiled.
- One edit turned every CRLF of a file into LF; `keepLineEndings` keeps an all-CRLF file so. Not compiled.
- Editing a saved connection lost its private-network trust, headers and models; profiles now carry them. Not compiled.
- A session showed "Ask first" whatever its mode; `permissionLabel(null)` is empty and `SessionRow` has `permissionMode`. Not compiled.
- **Breaking:** `saveSkill` and `updateMarketplaceSkill` take `expectedFingerprint`; `SkillReadResponse` and `SkillSaveResponse` have `fingerprint`.

- `SkillVersionRecord` has `previousContent`, the text a quarantine replaced.
- Added `runCommand` and `CommandActionHandlers` (run a slash command, carry out its action, and say what output to show), `parseToolList`, and an optional deadline on `executeCommand`.
- `useTelegramStore` keeps the reads that succeed when another fails, exposes `failures` per read and `reset()`, and drops answers overtaken by a newer load. Telegram and remote channel reads now fail after 30 seconds without an answer.
- New `usePaletteView`, `atLeastZero`, `SCHEDULE_DELIVERY_KINDS`, `toScheduleMode`, `scheduleIsDelivered` and `scheduleHasMaxRuntime`.
- **Breaking:** `markSaved` of the editor buffer store takes the text the save sent. Text typed while the save ran stays a draft on top of it, instead of being marked as saved. `clearExternalChange` takes over the version the user chose to replace, so the next save is no longer refused again.
- `useBootProbation` takes `onReinstallRequired`: an update that never started properly was only written to the log, so nobody was told to reinstall. The app shows the notice. Once a healthy start was reported, a reconnect does not report it again, which erased the record of an update installed since.
- **Breaking:** the General Sans and Tanker font files (Fontshare, ITF Free Font License) are removed. JetBrains Mono stays, now with its SIL OFL 1.1 text in `dist/assets/fonts/OFL-JetBrainsMono.txt`.
- **Breaking:** the screens an app draws itself are gone, with their class, look and label props and their subpaths; the hooks, rules and types behind them stay. Lines below that announce such props no longer apply.
- New subpath `components/commandPaletteItems`; new `isWaitingOnApproval`, `formatTurnCost`, `shownTokenCount`, `ringGeometry`, `quietProcessMs`, `projectBrandFor` and `toolListStatus`.
- New `withSessionTitle`, `pendingDeleteTarget` and `closeShellWindowQuietly`.
- New subpaths `lib/accounts/accountSignIn`, `lib/hostCall`, `lib/questionPreview`, `lib/remote/telegramUserName`, `lib/storedString` and `lib/worktrees/worktreeSession`; new `splitDeeplinkUrls`, `hasSessionUsage`, `noteApprovalEvent` and `noteSessionWorking`.
- A refused link code shows the reason the licence owner gave, not "Something went wrong.": `licenseErrorMessage` reads the cause inside a `TauriCommandError`.
- **Security, breaking:** `saveLspConfig` takes `{ servers, allowDiscovered }`, and each server says whether the user approved it. `useLspSettings` gains `allowLspServer` and `allowDiscoveredLsp`; Save approves only the rows the user added in the form, never a row read from `lsp.json`, and an `lsp.json` that changed since it was shown is shown again instead of being overwritten. New `lib/lspSettings` with these rules (bogusyogi/coderight#567).
- **Breaking:** `CliAccountProfile` is snake_case and `roleRoutes` is required. These names are gone: `isAuthenticatedCli`, `CliProvidersSnapshot`, `CliModelEntry`, `SpawnRuntimeKind`, `ResumeStrategy`; the marketplace calls `getMarketplacePlugins`, `syncMarketplaceCatalog`, `installPluginFromMarketplace`; `classifyConnectionError`, `getDesktopRecoveryConfig` and `ComposerAgentMode`. Analytics consent is off by default.
- Product names come from the host: wire labels, the deep-link scheme and the analytics key follow `setHostAppName()`, new `HostOptions` `dictationAppName` and `releaseStatusUrl` replace the fixed dictation app name and `RELEASE_STATUS_URL`, `ANALYTICS_STORAGE_KEY` becomes `analyticsStorageKey()`, `HEARDRIGHT_NEEDED_TEXT` and `VOICE_FAILURE_TEXT` are gone (use `voiceFailureText`), `lib/daemon/memright` is removed (its routes are gone), `host/commands` has the voice commands, the daemon client has 11 more routes, and path comparison ignores case for Windows paths only.
- New `lib/sessionLinks`: `sessionIdFromDeeplink` and `isEditableUserMessage`.
- `extensions/ExtensionRegistryProvider` and `extensions/extensionRegistry` are exported under their own subpaths.
- Changed: `lib/cliProviders`, `lib/daemon/cli-providers` and `lib/types/cliProviders` use the server's `/cli-providers` wire shapes. `CliAccountProfile` is snake_case, `CliDelegationPolicy` has `roleRoutes`, card snapshots drop `profile` and list model ids, and `CliProvidersSnapshot`, `DaemonCliAttestation`, `HarnessAttestation`, `CliModelEntry`, `SpawnRuntimeKind`, `isAuthenticatedCli`, `CliBindingStatus` and `ResumeStrategy` are gone.
- The agent-ui packages now run the shared accessibility, target-size and motion checks (`scripts/check-agent-ui.mjs`), including the `PaneErrorBoundary` alert rules.
- New `lib/theme/createPaletteTheme`: a host passes its own palettes and storage keys and gets the theme and palette stores; `state/themeStore` is built on it.
- `lib/bootProbation` and `lib/logs` are exported under their own subpaths.
- New `lib/runRoles` (run steps, phases and verdict; all wording through `RunWording`) and `lib/sessionGroups` (sessions by folder, forks nested under their parent).
- Each `lib/types/*` module is exported under its own subpath.
- New entry points `hooks/useWaitingSessionIds`, `hooks/useSetupPending` and `lib/worktrees/samePath`.
- Daemon client, types, stores and helpers resynced from the CodeRight desktop app, with new subpaths for the modules it added and a new dependency on `@rightkit/tauri`.
- The command palette lists sessions first and eight recent ones until a query is typed; it takes `labels` and `paletteWidth`.
- `WorkspaceTrustGate` is the compact prompt and takes optional `labels`. The host defines `--cr-column`.
- `Icon` draws suite glyphs, some of them Lucide shapes (ISC licence), and has new `IconName` values.
- Behaviour: analytics consent is off by default; the default pane sizes changed and old saved defaults are migrated.
- New exports: `firstRequestText`, `stripInterjectionEnvelope`.
- The daemon contract generator takes `hostGatedExtras`, `setDeclaredDaemonRoutes` takes the routes to leave undeclared, and the generated client source is exported as `./daemon-openapi-source` for drift checks.
- `@rightkit/agent-ui-core/daemon-contract`: the Node tools that generate the daemon OpenAPI client from `rightkit-agent-server`, scan its served routes and follow a host's daemon client barrels. The host passes its manifest, lockfile and option table paths.
- `ProtocolEvent` gains `hookError` (`hookEvent`, optional `hook` and `toolCallId`, `error`): a hook failed without blocking and the turn went on. Matches `rightkit-agent-engine-protocol` 0.4.2.
- `state/platform`: `releasePlatform()` answers `darwin` for a shell that reports `macos` too, so the Mac update notice is no longer lost.
- `state/updates`: `UpdateState` gains `restart-required`, for an installed update while the app still runs; `install` then restarts the app. The licence tab enables Install for it.

## 0.1.4

- New host option `importedThemeRetintsBrandRed` (default `true`, the previous output). When a host sets it to `false` with `setHostOptions({ importedThemeRetintsBrandRed: false })`, `applyImportedTheme` neither sets nor clears `--color-brand-red` and `--color-brand-red-2`; it retints only `--color-accent`, `--color-focus` and `--color-on-accent`.

## 0.1.3

Lets the host app replace more of its own frontend with this package. Every default is the previous behaviour; a host opts in.

- Host options, set once with `setHostOptions(partial)` (new, `appName`; `hostOption(key)` reads one). Defaults: `defaultPaletteLabel` "Default" (the default palette's label in `listPalettes()` and the Appearance tab fallback), `attentionHistoryLabel` "history preserved", `assistantExportLabel` "Assistant" (heading of an assistant turn in an exported session), `webhookSecretEnv` "RIGHTKIT_WEBHOOK_SECRET" (pre-filled secret binding of a new webhook trigger), `sandboxTierEnv` "RIGHTKIT_SANDBOX_TIER" (name shown in the sandbox tier panel), `newSessionOptionsPanel` false (the sidebar's "Session options" panel). Importable as `@rightkit/agent-ui-core/appName`; the hooks, components, workbench and settings packages re-export this module, so one call configures all of them (`setHostAppName` too). `agent-ui-approvals` and `agent-ui-web` keep their own copy.
- `listPalettes()` in `state/themeStore` returns `PALETTES` with the default palette labelled by `defaultPaletteLabel`; `PALETTES` itself is unchanged.
- `host/tauriHost` (new subpath, not in the root entry): `invoke`, `listen`, `UnlistenFn`, `getAppVersion`, `closeCurrentWindow`, `setBadgeCount`, `relaunchApp`. The package's own `@tauri-apps/api` and `@tauri-apps/plugin-process` imports go through it; no behaviour change.
- `lib/visibleInterval` (new): `setVisibleInterval(callback, ms)` returns a stop function; ticks are skipped while the window is hidden and one runs when it becomes visible.
- `lib/sessionTitle` (new): `sessionDisplayTitle(session)` shows the first message for a placeholder title ("CLI session", "New session", ...). `taskSwitcherTitle` uses it.
- `lib/daemon/transport` (new): `daemonFetch(config, input, init)` adds the bearer token and, only after `setDeclaredDaemonRoutes(operations)` (default: none), reports a request to a route the engine does not declare with `console.error`. The SSE, workspace, browser workspace, CLI provider, driver, delivery and permission clients now call it instead of `fetch`; default behaviour only differs by the token header on a request that had none.
- `InferenceAuthority` is `"direct" | "config"`; `SessionRow` gains optional `providerId`, `turnActive`, `preview`; `patchSession` accepts `providerId`.
- Incompatible-daemon check, off by default: `configureSupportedDaemonContract({ contractVersion: {min,max}, protocolVersion: {min,max}})` makes `getHealth` throw `IncompatibleDaemonError` (also exported with `isCompatibleDaemon`, `isIncompatibleDaemonError`, `getSupportedDaemonContract`) for a `/health` outside the range; the connection error projection classifies it `incompatible`. `HealthResponse` gains optional `version`, `contractVersion`, `protocolVersion`.
- The event stream loads a dormant session once (`postSessionsByIdResume`) when `/events` answers 404, then reconnects. Streamed transcript rows and the render cache key tolerate an assistant message without `toolCalls`.
- `qaBuild` and `config-host` document how a host maps its own QA and daemon-address environment names onto `__RIGHTKIT_QA__`, `VITE_RIGHTKIT_QA`, `VITE_RIGHTKIT_DAEMON_URL` and `VITE_RIGHTKIT_DAEMON_TOKEN` in its bundler `define`; no runtime flag.

## 0.1.2

- `state/proBridge` calls the shared `createProBridgeClient` of `@rightkit/license` instead of its own `invoke` calls. Same commands, arguments and best-effort behaviour; exports unchanged.

## 0.1.1 (unpublished)

- The legal store reads the receipt through `@rightkit/onboarding`'s `LegalReceiptPort`, whose `read()` may return a historical receipt (`{ record, current: false }`); that value is superseded, so the store keeps `null` and the gate asks again. Fixes the TS2322 type error that stopped the package from building.

## 0.1.0

- First release. Coding-agent UI core: daemon client, session and transcript types, stores and helpers.
