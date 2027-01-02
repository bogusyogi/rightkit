# Changelog

## 0.3.0

- **Breaking:** removed `hooks/useTelegramRemote` and `components/settings/tabs/remote/telegramRules` and `channelRules`. Needs `@rightkit/agent-ui-core` 0.3.

## 0.2.0 (unpublished)
- `telegramRules` exports `telegramRemoteFacts`, and `useTelegramRemote` returns it as `facts`: what a remote status page shows of the three reads, with each tone. Moved from a host, not compiled.
- Moved from the desktop app, not compiled: `components/settings/tabs/draftEdits`, `childPolicyEditor`, `roleDraftEdits`, `rolePickerState`, `mcpInstallTarget`, `takeChosenFile`, `localModelVramFigures`, `claudeFolderIdentity` and `formatResourceLimits`; `resourceLimitsFormState` returns `canSave`; `useShortcutRecording` returns `notices`, `actionName` and `waiting`.
- `hooks/useDevicesPanel` exports `hostDevicesPanelClient`, moved from the desktop app. Not compiled.
- A Claude account name that reduces to nothing (`!!!`) enabled an add button that did nothing; `useClaudeAccounts` now returns `canAdd` and `ready` (in place of `pending`) and exports `canAddClaudeAccount`. New subpath `components/settings/tabs/permissions/permissionRulePending`. `useMemoryEditor` returns `askReRead`, `keepDraft` and `confirmReRead` in place of `setConfirmLeave`. Not compiled.
- Added rules moved from the desktop app: `registryHealthState` (new subpath `components/settings/marketplace/registryHealth`), `mcpRowState`, `canInstall` on `skillRowState`, `isScopeDisabled` on `useSkillMarketplaceSearch`, `toolsetDeleteKey`, `isToolsetDeleting`, `verdictOutcome`, `useSkillsView` (new subpath `components/settings/tabs/skills/useSkillsView`), `consentDomains`, `probeResultMessage` and `chatSmokeResultMessage`. The host passes the wording. Not compiled.
- **Breaking:** `useMcpDiscover` returns `rowState` and `selectedState` in place of `isServerInstalled` and `selectedInstalled`; `skillInvocationLabel` replaces `skillInvocation`. Not compiled.
- `telegramRules` exports `readinessOrWarn`: a missing or unknown verdict reads as `warn`. Not compiled.
- Rules CodeRight's settings tabs held are exported here: MCP approval, sign-in, target path and pending state; LSP paths and lists; driver kinds and repair command (the provider's login command); role order and fallback; budget fields; permission order; memory editor view and `canSave`; sandbox, network and local-model checks; remote, Telegram, device, skill, plugin and toolset rules. `useDriverDiscovery` returns `diagnostic`, `useLinkComputer` returns `canLink`, `pluginFacts` returns `hasMetadata` and `timeoutSeconds`. Not compiled.

- Added `providerCardFacts`: what a CLI provider card says and whether its button can be used, moved from the desktop app. Not compiled.
- New subpath `hooks/useTelegramRemote`: loads and refreshes the Telegram status, test and users, and names the reads that failed. Not compiled.
- A failed CLI sign-in said nothing; `useProvidersTab` now waits for `onLoginCliProvider` and shows its error. Not compiled.
- Breaking: `useSkillMarketplaceSearch` no longer takes `installedSlugs` nor returns `selectedIsInstalled`; use `skillRowState`.
- Added useBudgetFields (a cleared field goes back to the limit it had), executionBackendSummary, executionBackendActions, classifyShortcutConflicts, canQuarantineProposal, skillState, canSaveLspServers, serversAwaitingApproval and a plugin posture in pluginFacts.
- useShortcutRecording returns canConfirm and reports milder conflicts only when nothing blocks; useBrowserConsent returns canGrant; useLaunchAtLogin returns supported, registered and requiresApproval; proposalFacts returns canQuarantine and needs the proposal's status.
- **Breaking:** the screens an app draws itself are gone, with their class, look and label props and their subpaths; the hooks, rules and types behind them stay. Lines below that announce such props no longer apply.
- New subpath `components/settings/tabs/models/localModelVram`: `largestGpuMemoryMb` and `localModelVram`.
- `SkillMarketplaceProps` is exported from `components/settings/marketplace/skillInstall`.
- New subpaths for the durable permission rule key and the execution backend capabilities; new `isProposalPending`, `rolesArePerRole` and `followsPrimary`.
- New `roleSelectionForKey` in `hooks/roleModels`.
- New subpaths `components/settings/settingsConfigUnavailable` and `hooks/browserConsentStatus`; new `allowedChildProviderIds`.
- **Security, breaking:** `LspTab` requires `onAllow` and `onAllowDiscovered`. It shows the full program, arguments and file types of each server the project's `lsp.json` names, with an Allow button, one switch for the servers found on this computer, and the reason when `lsp.json` cannot be read (bogusyogi/coderight#567).
- `ExecutionBackendCard` and `McpDiscoverPanel` take `look`; `ExecutionBackendList` takes `cardLook` in place of `Card`; `ShortcutRecordingDialog` takes `captureClassName` and `waitingClassName` and keys repeated chords by position.
- **Breaking:** requires `@rightkit/agent-ui-core` 0.2; its types are in the public API. The storage key and change event for shortcut overrides are neutral by default: a host that saved shortcuts before calls `configureShortcutOverrides` with its old names.
- Fixed: the Apple sync switch, licence change callback, providers pane build and shortcut recorder element; install counts near a unit boundary; an MCP package no longer counts as installed because a longer package name contains it. The child provider policy component moved to `tabs/ChildProviderPolicyPanel`, apart from the `childProviderPolicy` rules.
- Added: optional class name props (and `Offline`, `Card` slots) on the backend list, resource limits, network profiles, remote status, permission rule, installed plugin, training run list and skill meta components, with entry points for them. Defaults keep the present look.
- Added: `hooks/useAppleSync.appleSyncFullyOn`.
- New entry point `components/settings/tabs/remote/channelRules`, used by the package remote channels pane too.
- New entry point `components/settings/marketplace/useMcpDiscover`; `skillInstall.skillRowState`; skill list, proposal, training total and draft review rules in `tabs/skills/skillViews`. Used by the package panes too.
- New entry point `hooks/useProvidersTab`, used by the package providers pane too. The pane no longer shows an account fingerprint line.
- New entry point `hooks/useDirectConnections`, used by the package providers pane too.
- Changed: the shortcut override storage key and change event are neutral by default. A host passes its own with `configureShortcutOverrides`.
- New entry point `hooks/useLicenseUpdates`, and `telegramRules.setClearTelegramToken`.
- New entry point `components/settings/tabs/skills/skillViews`: skill, proposal and training run derivations.
- New entry point `hooks/useReadinessSnapshot`, used by the package diagnostics pane too.
- Added: `hooks/useAnalyticsConsent`, used by the package consent card too.
- Added: `tabs/models/orderModels`, `tabs/plugins/pluginFacts` and `helpers.mcpApprovalTarget`.
- Added: `hooks/useApiKeyAccounts`, `hooks/useAppleSync`, `hooks/useLinkComputer`, `hooks/useMemoryEditor`, `tabs/childProviderPolicy` and `tabs/remote/telegramRules`, used by the package panes too.

- New entry point `components/settings/marketplace/useSkillMarketplaceSearch`: search delay, scope, result selection and install rules.
- New entry points `components/settings/tabs/execution/useExecutionDrafts`, `tools/toolsetDraft` and `lsp/lspServers`: execution draft state and the toolset and language server rules.
- New entry points `components/settings/keyboard/useShortcutRecording` and `useShortcutSettings`: the recorder and shortcut list state, for apps that render their own markup.
- Added: `hooks/useClaudeAccounts`, `hooks/useBrowserConsent`, `hooks/useLaunchAtLogin`, `hooks/useDevicesPanel` and `hooks/roleModels`. They hold the settings logic; the host keeps its markup and wording.
- Added: export `components/settings/tabs/execution/types`.
- Added: pure settings rules as their own modules (`keyboard/shortcutOverrides`, `keyboard/shortcutRecording`, `marketplace/mcpDiscover`, `marketplace/skillInstall`, `tabs/execution/drafts`, `tabs/models/smokeCandidate`), used by the package panes too.
- Added: `hooks/useDriverControls` (driver discovery and session driver actions), used by the package Conductors pane too.

## 0.1.1

- Appearance tab reads the palette list from `listPalettes()` and falls back to the `defaultPaletteLabel` host option (default "Default"). The sandbox tier panel names the `sandboxTierEnv` host option (default `RIGHTKIT_SANDBOX_TIER`). The root model picker lists only `direct` catalog groups.
- `appName` re-exports `@rightkit/agent-ui-core/appName`; `invoke` goes through `@rightkit/agent-ui-core/host/tauriHost`.

## 0.1.0

- First release. Settings panes for coding-agent UIs.
