# Changelog

## 0.9.4

- Changed: focus rings take react-shell's `--rk-focus-width` (1px, was 2px).

## 0.9.3

- Fix: `./path-lists-logic` (`useBlockedApps`) replaces React 19.2-only `useEffectEvent` with a ref-backed callback updated after commit, restoring React 18 compatibility within the declared `>=18 <21` peer range.
- Fix: `useBlockedApps` now merges completed `identify()` results against the latest working list instead of a drop-time snapshot, so out-of-order drops, picker additions, and removals during identification are never overwritten.

## Unreleased

- Additive: `WindowManagementState.displayOff`, the display sleep shortcut.

## 0.9.2

- Fixed: `useLauncherDraft` dropped text typed after Save when the saved copy came back. A draft with unsaved edits is now kept, also after a failed Save and when the saved lists change elsewhere; then `outsideChanged` is true, the next `save` returns false without writing, and `reload` takes the saved copy. A host should show `outsideChanged`. Not compiled.
- Rules moved from an app, additive, not compiled: `./rows-logic` `offeredWhenPublished`, `subSettingsShown` (now behind `windowManagementView().shown`), `onWindowsHost` and `numberBounds`; `./window-shortcuts-logic` `shortcutsReset`; `./account-logins-logic` `providerShortName`.

- `./headless` `HISTORY_RETENTIONS`, `dictationLanguageOptions` (no `yue`), `pushToTalkKeys` and the type `PushToTalkKey`. Moved from an app; additive. Not compiled.
- Rules moved from an app, additive, not compiled: `createProtectedSettings().needsOwner`; `./account-logins-logic` `ALL_MODELS_WINDOW` (now the default of `claudeColumns` and `claudeWindows`), `standardWindow` and `durationStep`; `./window-shortcuts-logic` `windowManagementView`.
- Rules moved from an app, additive, not compiled: `./rows-logic` `dependentChoice`, a choice's declared default and its disabling while the switch it depends on is off.
- Rules moved from an app, additive, not compiled: `useOwnerPinEntry().cancel`, which clears the typed PIN and leaves PIN setting before the host closes the card.
- `useUpdates().restart`: asks the client again for the restart that did not happen after an install, for a host's `onRestart`. Moved from an app. Additive, not compiled.
- `useSettingsPage` takes `entrySections`: a row `sectionFor` does not place opens the section whose `entries` list it, so a host no longer names the standard sections' rows itself. Additive. Written, not compiled.
- Rules moved from an app, additive, not compiled: `useHostLogView`, `correctionStart`, `useFactProfile().canAnswer`.
- Dictation page rules moved from an app, additive, not compiled: `DEFAULT_HISTORY_RETENTION`, `dictationLanguagePick`, `micAccessRow`, `useKeyRows().row`, `useDraftCommit` of any value with `commitValue`, `useHostRead` `onOpen`, `useScrollToAnchor`, `isCustomChord`.
- Rules moved from an app, additive, not compiled: `offersKeyReplace`, `publishedSwitch`, `publishedText`; `./nearby-share-logic` `chatSwitchOffered`, and `unverified`, `canForget` on `trustRowFacts`.
- Rules moved from an app, additive, not compiled: `./account-logins-logic` `cachedAt`, `canForget`, `accountActions`; `needsInputMonitoring`; `rowPresence`; `updatesView().restore`.
- Rules moved from an app, additive, not compiled: `./remote-approvals-logic` `decisionPin`, and `canDecide`, `canApprove`, `approve`, `lacksPin` from `useRemoteApprovals`; `notSavedText`; `useOwnerPinEntry` `ready` and `submit`; `useCapDraft` `shownText` and `canSave` (its words now take `noAmount` too).
- Added, moved from a host, not built or run: `formatFileSize`, the 1024-based size a media list shows (`formatBytes` stays 1000-based).
- `useModelUpdateTriggers` takes `onNavigateRequest`, run when a navigation request names the prompt's model, so a host no longer matches that request a second time. Additive. Written, not compiled.
- Fix: `licenseSection`: `onActivated` fired after "Verify purchase" on an active licence. It now follows an activation only; `useLicenseSection` takes `onActivated`.
- `useDeviceKeySync`: `keyElsewhere` after `createKey` is refused with `sync_key_elsewhere`, and `replaceKey`, from the optional `DeviceKeySyncClient.replaceKey`, for a key that is lost; the next status read drops the offer. Moved from an app (bogusyogi/prana#774). Additive, not compiled.
- Rules moved from an app, not compiled: `./remote-access-logic` `remoteSwitchBlocked`; `switchOn`; `requestPermission`; `SECURE_BOX_LIMITS` and `useSecureBox().managersBlocked`; `VOCABULARY_LIMITS`; `defaultDictationChords`, `polishSwitchBlocked`, `useLocalModelStep`; `chatSwitchOn`, `hookDeliveryMode`; `useDeviceKeySync().untold` with `revokeUntold`.
## 0.9.1

- Fix: `licenseSection`: a first licence read that fails no longer shows "Free", the plan panel or the purchase row. The status says the licence is unknown; the key row keeps the read's error.
- `licenseSection` `firstRead`: the body waits for the first view, shows a failed start's fixed text or the disabled-build notice, and `frame` wraps it. Moved from an app. Additive.
- `LicenseLabels.activeDetail` receives a third argument, `pro`. Additive.
- `ManualDownloadRow` and `UpdatesAdapter.manualDownload`: the row that offers a staged manual download. Moved from an app; needs `@rightkit/app-update` 0.4.13 for its update flow. Additive.
- `aboutSection`, `legalSection` and `licenseSection` return `StaticSettingsSection`: `render()` takes no settings context. Additive.

## 0.9.0
- `diagnosticsSection` takes `extra` (app rows after the body), and `apiKeys` takes `hideWhenEmpty`, which `standardSections` reads to leave the API keys section out while it has no slots. Both additive; unset, nothing changes. Written, not compiled. `licenseSection` takes `onActivated`.
- `licensePlanSlot`, `deviceSyncRows` and `useStoredPrefs`: which plan slot a licence state shows, the display rules of the sync, consent and Pro-resolution rows, and the hook over a `createStoredPrefs` store. The host passes its words and elements. Moved from an app; additive. Written, not compiled.
- Rules a host page had written itself: `useSpeechModels` `altActive` / `isLanguageActive`, `canAdd` on `useVocabulary` and `useKeyValueList`, `useProviderKeys` `canSave`, `useDeveloperTools` `showCaptures`, `onEnterKey` takes an Escape action; `./headless`: `transcriptCleanupFor`, `smartPolishAvailable`. Additive. Not compiled.
- Fix: `createPatchedSettings`: a slow answer from the host no longer puts older settings back on screen. Before, the next edit of a list, such as voice snippets, saved the older list and deleted an entry. A refused change puts back only its own key, to what the host last answered or a later load read, and a later load does not remove its message. A list a load could not replace is read again after the save is answered.
- Fix: `useSettingsController` / `createRevisionedSettings`: a refused change, such as a folder that is not allowed, no longer stays on the page as if it was saved. An edit made while a conflict is being read again stays on the page once saved.
- Fix: `useRemoteApprovals`: "wrong PIN" stays until the next decision or until its request leaves the list; reading the list again removed it at once. A failed read of the list is shown before it.
- `deviceOwnerProof` answers `pinOnly` without asking the host, an unreadable signature fails without being quoted, `windowState` gives `percent`, and `phaseProblem` and the `SecureSaved` type are new. Additive. Written, not compiled.
- `createProtectedSettings` (owner-only settings behind the platform check or a PIN), `recoverOwnerPin`, `quietSign` and `hasErrorCode`; `micSelectOptions` takes its two marker words as optional. Moved from an app; additive. Written, not compiled.
- The logic of a desktop host's settings pages, moved from an app: owner signing (`signOwnerChallenge`, `deviceOwnerProof`, `bindOwnerKey`), coded errors, shortcut rebinding, model lanes, the command catalogue, account freshness, nearby-sharing commands, launcher list edits, and the types and rules of the fact, review and key-sync pages. Additive. Written, not compiled.
- **Breaking**, fix: `useHistoryKey` asks before a shorter period deletes records: `confirmRetention`, `acceptRetention` and `cancelRetention`. `HistoryKeyClient.setRetention` takes `mayDelete` and resolves a `HistoryRetentionChange`.
- Fix: after a refused, cancelled or failed change `useHistoryKey` shows the period the host has stored, also after quick changes in a row.
- `mergeSections` throws when the standard sections repeat an id, as it already did for the app's sections. An app section that repeats a standard id still replaces it.
- `createStoredPrefs` gives `subscribe`: a mounted screen hears of preferences saved in the same window. Additive.
- `headsetReplacement`: the microphone used in place of a Bluetooth headset. Moved from an app. Additive.
- `useSettings`: after a switch of `backend`, a late write failure on the old one no longer replaces the new one's own error.
- `useSettingsController`: `bridgeOn`, true only when both Apple sync channels are on. Additive.
- `localModelCard`, `altModelCardStatus`, `replacementOffer` and `useSpeechModels` `cards` / `altCard` / `replacement`: the model cards' view state.
- `ModelUpdateStore.cancel`, `modelUpdatePercent`, `formatDownloadSize`, `useProviderKeyError`, `useDeveloperTools` `toggleRouteTest`.
- `DictationSettingsBlob`: the dictation settings blob's wire type. (bogusyogi/heardright#349)
- `./rows-logic`, `./permissions-logic`, `./account-logins-logic`, `./order-rows-logic`, `./window-shortcuts-logic`, `./service-rows-logic`, `./service-updates-logic`, `./pin-rows-logic`, `./path-lists-logic`, `./nearby-share-logic`, `./launcher-lists-logic`, `./secure-box-logic`, `./owner-pin-logic`, `./remote-approvals-logic`: the state, rules and calls behind those settings rows and cards. The host passes the client and keeps markup, classes and words. Moved from an app. Additive.
- `./headless`: `createPatchedSettings`, accelerator capture, `useMicrophoneAccess`, `useDownloadProgress`, `useKeyRows`, `useHistoryKey`, `useImportPreview` and `isMissingCommand`. Moved from an app. Additive.
- `./headless`: `useHostRead`, `useHostAction`, `useReviewQueue`, `useDeviceKeySync` and `useFactProfile`: the logic of a context engine's review, key sync and profile pages. The host supplies the client and the wording. Moved from an app. Additive.
- `modelStoreCommands`: its `status` and `ensure` over the shell's model store commands. Additive.
- `createModelStoreBackend`: the Models section over a shared model store, with the host's words. Additive (bogusyogi/rightkit#1471).
- `./headless`: `useDraftCommit`, a field draft that is saved on the host's commit. Additive.
- `errText` is exported from `./core`: the text of a rejection (`Error`, host error envelope or any value). Additive.
- `./headless`: `useHostSnapshot`, `createGuardedSend` (protected keys go through the host's owner check) and `useOwnerKey` (an owner-gated key upload with a PIN fallback). The host supplies the client. Additive.

- `useSettingsController` and `createRevisionedSettings`: the headless logic of a settings page (revisioned save queue and conflict reload, account, runtime, sync and bridge actions); command names and wording are options. Additive.
- `startLicenseBootstrap` and `useLicenseBootstrap`: the licence start-up sequence.
- Model store types, `createSharedReport`, status reducers, `createStoredPrefs`. Additive.
Additive; no export removed. Moved from HeardRight. (bogusyogi/heardright#349)

- `createCommandSettingsBackend`: a settings backend over a host's own load and patch commands, with a changed event and an appearance-name mapping.
- `useTypedSettings`: `useSettings` typed by the host's shape, with `get(key, fallback)` and `patch(key, value)`.
- `createProviderKeysPort` and `createVocabularyPort`: ports built from command names.
- `useProviderKeyPresence`, `createPairValidator`, `micPickerState`, `unavailableMicName` (the picker itself is the host's) and `PARAKEET_TDT_LANGUAGE_NAMES`.

## 0.8.2

- `readSyncPair`, `syncChipState`, `featureChipState` and `backdropDismissProps`. Moved from HeardRight; additive. (bogusyogi/heardright#349)

## 0.8.1

- Fix: the accent colour row is `.rk-accent-swatches`. As `.rk-swatches` it restyled the preset swatches of react-shell's `AppearanceMenu` once Settings had loaded, and they drew empty.

## 0.8.0
Additive props and a suite restyle; no export removed. Built and screenshotted in Chromium (light) through CodeRight's desktop app.

- `SettingsModal` `actions` (nodes in the header, before the close button) and `closeLabel` (default `"Close"`, the close button's accessible name).
- The close control is a round × button whose accessible name is still `"Close"` by default. It replaces the text button, so a caller that found it by role and name still finds it.
- Suite look, so settings stay a modal in every Right app, with each app passing its own `sections`. A blurred veil (`.rk-settings-modal__veil`), a 22px radius on the plane background, a 22px title, 34px nav rows with the selected row on the plane, sentence-case group headings, and 17px group cards. Rows animate in, except under reduced motion.

## 0.7.9
Additive; the default width is unchanged.

- `--rk-settings-section-max-width` (default `760px`) sets the width cap of a settings section, the search bar and the search results (`.rk-settings__section`, `.rk-settings__searchbar`, `.rk-settings__results`). An app that wants the content to fill the panel sets the token instead of overriding the section rule.

## 0.7.8
Additive; no existing export, signature or behaviour changes.

- `asRevisionConflict(e)` (`./core`, root entry): a native rejection as an `Error` for an app's `SettingsBackend`. A rejection whose `code` or message starts with `revision_conflict` becomes a `RevisionConflict` (the error the settings store retries on); any other `Error` is returned as is; any other value becomes an `Error` of its text.

## 0.7.7

- `SettingsPanel` and `SettingsModal` are generic over the revision type (`SettingsPanel<R>`, default `number`), so a `SettingsBackend<string>` can be passed. Existing callers compile unchanged.
- Add `useConfirmedAction` (`./headless`): confirm, run and report for one guarded action; the caller supplies the wording.

## 0.7.6
Additive. Logic lifted from an app's settings pages so the app keeps only copy, composition and configuration. New exports in `./core` and the root entry; all but `useSettingsPage` and its helpers are also in `./headless` (no DOM beyond a ref, `react` only).

- `settingsPaletteCommands(entries, options)` / `useSettingsPaletteCommands(entries, options)`: a host's searchable-setting table to command-palette entries (`setting:<id>`, hint `Page › Group`, choose = navigate then reveal; the id goes to `navigate` only for the settings page), then the host's `actions`. Filtered with `filterSettingEntries`. Types `PaletteSettingEntry`, `SettingsPaletteCommand` (structurally `Command` from `@rightkit/react-shell`), `SettingsPaletteOptions`.
- `settingsEntriesForSection(entries, section, scope, page?)` and `settingsSectionFor(entries, id, page?)`: the rows of one tab, in the shape `SettingsSection.entries` takes, and the tab that holds a row. Type `SectionedSettingEntry`.
- `useFeedbackForm({ submit, maxChars?, fallbackError? })` and `feedbackErrorText`: idle / sending / sent / error state of an inline feedback card (trim, no empty or double send, report id, reset). Types `FeedbackForm`, `FeedbackStatus`, `UseFeedbackFormOptions`.
- `useKeyPanelDisclosure({ hasKey, setEnabled, focusSelector? })`: open state of a provider-key panel under a feature row; switching the feature on with no key opens it and enables only after the save, managing keys never enables; scrolls the panel into view and focuses its field. Types `KeyPanelDisclosure`, `UseKeyPanelDisclosureOptions`.
- `useLaunchAtLogin({ read, write, active? })`: OS-held launch-at-login toggle, optimistic with revert and error text. Types `LaunchAtLogin`, `UseLaunchAtLoginOptions`.
- `useSettingsPage(options)`, `visibleTabSections(sections, ctx?)`, `settingPatcher`, `settingString`, `settingStringOrUndefined`, `settingFlag`, `settingNumber`, `settingOr`: active tab and search state, deep link (switch tab, reveal on the next frame), Escape clears search, the tab list the panel shows, and value readers for a section's render. Types `SettingsPageState`, `UseSettingsPageOptions`. Not in `./headless` (it imports the panel's `revealSetting`).
- `mapLegacyValue`, `flagKeyChoiceValue`, `writeFlagKeyChoice`, `withSelection`: a stored value mapped from its legacy spelling; a flag plus a key shown as one "off or key" choice, written key first then flag; a boolean selection map updated by one key. Types `FlagKeyChoice`, `WriteFlagKeyChoiceOptions`.
- `onEnterKey(action)`, `removalDialogProps(flow)`, `useFocusWhen(active)`: Enter-to-submit handler, the confirm dialog's cancel / backdrop / Escape wiring for `useRemovalFlow`, and a ref that takes focus when `active` turns true. Type `RemovalDialogProps`.
- `bridgeChannelLabels(bridge, labels, statuses?)` (in `device-sync`): the credential and Pro-resolution status word and tone. Type `BridgeChannelLabels`.
- `micSelectionLabel(selection, labels)` and `useResolvedMicLabel(selection, labels, onResolved)`: the line that names the microphone in use. Type `MicSelectionLabels`.
- `WHISPER_LANGUAGE_CODES`, `languageDisplayName(code, options?)`, `languageOptions(options?)`, `DEFAULT_LANGUAGE_NAME_OVERRIDES`: the whisper.cpp language table (same 100 codes as `rightkit-asr`) with display names and a sorted picker list.

## 0.7.4

Additive. Moved from `@rightkit/dictation-ui`, which is being removed. Both are in `./core` and the root entry.

- `createModelUpdateStore(options)`: a single-flight store for replacing a local model (`get`, `subscribe`, `use`, `open`, `dismiss`, `hide`, `start`). Every surface that shows the replacement (a prompt, a settings banner) reads one store and starts the download through it, so progress is identical everywhere and a second download never starts. The host passes `invoke`, `listen`, the backend id, the command and progress-event names and its error text; the store holds no product copy. States `closed`, `prompt`, `downloading`, `done`, `error`; phases `starting`, `downloading`, `verifying`, `preparing`. Types `ModelUpdateState`, `ModelUpdateStatus`, `ModelUpdatePhase`, `ModelUpdateStore`, `ModelUpdateStoreOptions`. Size text for the prompt is `formatBytes`.
- `prepPercent(elapsedSecs, assumedSecs)`: synthetic progress for a "preparing" step that reports none, from 1 to 99 until the engine is done. The assumed duration per model is the app's number.

## 0.7.3

Additive; `diagnosticsSection` renders as before without the new options.

- `DiagnosticsOptions.labels` (`DiagnosticsLabels`: collect, copy, copied, email, emailCopied, refresh, viewLog, hideLog, clear, noEntries), `off` (`{ when(ctx), message }`: the section shows only the message while it holds), `reportText` (a custom report text, for example plain text: one direct copy button, the email action copies it, `collectDiagnostics` is not called), `verbose` (`false` hides the Verbose row), `confirmClear` (`false` clears on the first click), `inline` (the ring log is always listed, with Refresh and no View/Hide), `newestFirst`. `DiagnosticsEmailSupport.buildSubject(report)` / `buildBody(report)` replace `subject` / `body` when set.

## 0.7.2

- Additive (#1572): the shell adapter reads `revisionText` when the host sends no numeric `revision` (a flat settings file) and sends `expectedRevision` back as that string; `createShellBackends<R>` / `ShellSettingsBackend<R>` / `ShellBackends<R>` take the revision type (default `number`, so a counter host is unchanged; use `createShellBackends<string>` for a flat file).

- Fixed (#1572): `useSettings(backend)` keeps one store per backend object in the window (`WeakMap` read with `useSyncExternalStore`): one load, one revision, one serial write queue and one backend subscription however many consumers there are, and a write by one consumer shows in all of them at once, with or without `backend.subscribe`. The hook's return shape is unchanged. `createPreferenceStore` runs on the same store core.
- Fixed (#1572): a failed write no longer puts back a value that was never stored. Each key still holding that write's value goes back to the last stored value (a key a later queued write has set again is left to it), and the document is read again once the queue drains.
- Fixed (#1572): the shell adapter opens one event listener and one host subscription per `createShellBackends` instance and calls `rightkit_settings_unsubscribe` only when its last handler leaves, so the first consumer to unmount no longer silences the window.
- Additive (#1572): `SettingsRevision` (`number | string`); `SettingsSnapshot` and `SettingsBackend` take it as a type parameter (default `number`), so a 64-bit hash revision can travel as a decimal string. The hooks only echo it.
- Additive (#1572): `SettingBinding<T>` (`read(ctx)`, `write(ctx, value)`); `AppearanceOptions.binding` for a host that stores the theme under another key or vocabulary, and `UpdatesOptions.autoInstallBinding` for the automatic-install toggle. Defaults are unchanged (`appearance.theme`, `updates.autoInstall`).

## 0.7.1 — unpublished staging

- Removed (Adrian, 2026-11-03: end-to-end tests only; a built harness page on a dev server is not end to end): the real-browser tests against a harness page, their harness, `vitest.config.ts` and the `test` and `pretest` scripts and the test-only devDependencies (`@rightkit/qa-chrome`, `vite`, `vitest`, `react-dom`, `@types/react-dom`). Nothing shipped changes.

Addresses open issues #394, #620, #730, #754, #988, #1065 and #1066 (source only; not compiled or tested in this pass).

- Additive (#988): `createPreferenceStore({ backend, onError })` and `usePreference(store, key)` in `/core`. Hydrated synchronous store: `boot()`, `get()`, `set()` and `patch()` over one serial queue with revision-conflict retry; `panelBackend` serves `SettingsPanel` from the same document and queue. Uses the existing `RevisionConflict`.
- Additive (#1065): `diagnosticsSection` takes `emailSupport { address, subject, body }` (copy, then mailto), `entries()` for an inline ring-log view, `logFiles { list, reveal? }` for a multi-file log tail preview, and `openExternal`.
- Additive (#1066): `licenseSection` takes `client` as an object, a promise or a factory; the key is trimmed; a loading row shows until the first read settles; `LicenseClientLike.onChange` subscribes to external changes; `plan` (a node or a function of `{ view, tier, pro, licensed }`) replaces `planSlot` when given; `labels.loading`.
- Additive (#620): `SettingsModal` (in the standard entry): dialog over `ModalShell` with a dirty banner, Save / Discard / Reload footer, a close guard that asks before discarding, a pending lock, search with Cmd/Ctrl-F, and `deepLinkHash` (`#settings=<id>`).
- Additive (#394): `SettingsPanel` and `SectionFrame` take `classNames` slots (root, nav, item, search, body, section, title, error); `updatesSection` and `legalSection` take a `render` slot.
- Additive (#754): `doctorSection` takes `probe` (one shared probe for all checks) and `notes`; `modelsSection` takes `isDisabled(model)` (a reason disables Download) and `actions(model)`; new `SelectControl` and `PathControl` primitives.
- Additive (#730): `SettingRow` takes `locked` and `lockedLabel` (Pro-gated row, controls disabled); `IndexProgressLine` primitive; installed models show their status while disabled.

## 0.7.0 — unpublished staging

BREAKING: the licence section and hooks move from `StoredLicense` to the `LicenseView` of `@rightkit/license` 0.3.

- BREAKING: peer `@rightkit/license` is `>=0.3.0 <0.4`. 0.2.x `StoredLicense` callers are no longer claimed.
- BREAKING: `licenseSection`, `useLicenseSection`, `LicenseOptions`, `UseLicenseSectionOptions`, `LicenseClientLike` and `onChange` take and return `LicenseView`. `entitlements.tier` and `entitlements.features` become `view.tier` and `view.features`.
- BREAKING: `LicenseClientLike.load` is removed; read the view with `status()`. `activate(key)` and `deactivate()` must resolve a `LicenseView`, and `refresh()` on the hook resolves the view (or null).
- BREAKING: `graceDays` is removed from `licenseSection` and `useLicenseSection`. Expiry and grace come from `view.lifecycle`, computed natively; the renderer no longer reads the local clock or calls `classifyLifecycle`.
- BREAKING: status and lifecycle text come from the package's fixed message codes (`licenseMessage`, `LICENSE_MESSAGES`). Server text is never rendered. `LicenseLabels.notActivated` is removed; `LicenseLabels.revoked` and `LicenseLabels.attention` are added.
- BREAKING: an error shows only the fixed text of a typed `LicenseClientError`, or the package's generic text for any other error. Raw error messages are no longer shown.
- Behaviour: `deactivate()` applies the view the client returns, so `onChange` receives that view (not `null`).
- Additive: "Verify purchase" (`labels.verify`, `ids.verify`) shows in `licenseSection` and `useLicenseSection.verify()` exposes the action when the client has `refresh()` and the view's lifecycle is `verification_required`, `migration_required`, `lifetime_provisional` or `clock_repair_required`. It calls `refresh()`, applies the returned `.view` like activate, disables while the call runs and shows only the fixed `LicenseClientError` text.
- Additive: `licenseSection` shows `Confirm by <date>` when `view.confirmationDueAt` is set and `Could not verify online since: <date>` when `view.staleSince` is set. Times are Unix milliseconds, shown as a short local date. `labels.confirmBy` and `labels.unverifiedSince` reword the prefixes.
- Behaviour: the Deactivate row shows while the stored revision is `active` (`view.revisionState`), so an expired or grace licence can still be removed.
- Tests use `LicenseView` fixtures (`src/__fixtures__/license-view.ts`, excluded from the build). The e2e harness routes the licence commands through the test host's rpc.
- BREAKING (`/shell-adapter`, PK04-6): the adapter targets the Tauri commands that `rightkit-tauri-shell` host services register, not engine methods. `createShellBackends` takes a `{ invoke, listen }` transport (`tauriTransport()` of `@rightkit/tauri-shell`) instead of an `engine` bridge. `EngineShell` is removed; `HostTransport` replaces it, `SettingsShell` is now its alias.
- BREAKING: `METHODS` now holds `rightkit_settings_{describe,get,patch,reset,subscribe,unsubscribe}` and `rightkit_secrets_{presence,set,clear}`. The `rightkit.settings.*`, `rightkit.secrets.*` and `rightkit.models.*` engine names are gone, and `EVENTS.settingsChanged` is `rightkit://settings-changed` (payload `{ keys, revision }`).
- BREAKING: `ShellBackends.models` and `EVENTS.modelsEntry` are removed. The host registers no models command, so the adapter has none; apps pass their own `ModelsBackend` to the Models section.
- Additive: `ShellBackends.settings` also has `describe()` and `reset(keys, expectedRevision?)`; `subscribe` attaches the listener, subscribes the invoking window, and its unsubscribe reverses both.
- Additive: `SecretsBackend.set(ref, value, intent?)` with `WriteIntent` (`"create"` refuses a stored key, `"replace"` overwrites; the shell adapter defaults to `"replace"`). There is no secret getter or export; `createMemorySecrets` honours `intent`.
- Additive: `SettingsSnapshot` has optional `schemaVersion` and `warning`. `errText` shows the `message` of a host error envelope instead of `[object Object]`.
- Tests: the adapter test and the e2e host use the registered command names; the e2e harness supplies its own models backend over the test host.
- Native qualification uses existing `crates/rightkit-tauri-shell/benches/budget_native.rs` settings/secrets IPC & registered ContentWebview refusal probes. Current Windows+Mac native execution receipts remain outstanding, so 0.7.0 stays unpublished staging.

## 0.6.1 (2026-10-19)

- Makes theme peer optional for React-only core consumers.
- `useSettings`: each effect run now cancels its own load, load failure and subscription callback, and a load that is no longer the newest (or that predates a completed write) is discarded, so a StrictMode replay, an out-of-order reply, or a load that settles after a completed write can no longer overwrite newer values, roll back the revision or show a stale error.

## 0.6.0 (2026-10-17)

- Updates section: show the new @rightkit/app-update `staged` status (downloaded, waiting for the install go-ahead).

## 0.5.0

Additive (Orthic-Labs/rightkit#285). The root and `/standard` entries export what they did.

- New entry `@rightkit/settings-ui/appearance` (`appearanceSection`, `AppearanceOptions`). It imports `@rightkit/react-shell` and `@rightkit/theme` but not `@rightkit/license`, `logs` or `app-update`, so an app without licensing uses `/core` plus `/appearance`. `appearanceSection` moved to `src/appearance.tsx`; `sections.tsx` re-exports it, so `/standard` and the root are unchanged.
- `@rightkit/license` is now an optional peer. Only the root and `/standard` entries import it (the licence section and licence hooks); `/core` and `/appearance` never do.

## 0.4.5

Additive (#174). Defaults equal 0.4.4: the default DOM and classes are unchanged.

- `SettingsPanel` `keepMounted`: sections the user has opened stay mounted, hidden, when another is selected, so their state survives switching. Kept sections sit in `<div class="rk-settings__kept">`.
- `SettingsPanel` `paint={false}`: adds `rk-settings--no-paint` (`color: inherit; background: none`), so the frame no longer paints `--rk-ink` and `--rk-plane`.
- `SettingsPanel` `nativePreSize`: adds `rk-settings--native-pre` (`font-size: medium` on `<pre>`, except `.rk-diag`), restoring the browser's monospace size that a length `--rk-settings-font-size` disables.

## 0.4.4

Additive. Defaults equal 0.4.3; the default DOM, classes and search results are unchanged, pinned by the existing snapshot tests and by `src/primitives-hooks.test.tsx`.

Added:
- `SettingRow`: `lead` (rendered before the text, in its own column, adds `rk-sr--lead`), `titleClassName`, `hintClassName`, `bareControl` (render the control without the `rk-sr__control` wrapper).
- `SettingsGroup`: `titleClassName`, `hintClassName` (the description), `rowsClassName` (the rows container).
- Custom properties, each defaulting to the 0.4.3 value: `--rk-sg-margin`, `--rk-sg-background`, `--rk-sg-border-radius`, `--rk-sg-shadow`, `--rk-sr-gap`, `--rk-sr-padding`, `--rk-sr-border`.
- `enabled` (default `true`) on `SettingsSearchProvider` and on `useSettingsRow`, `useSettingsItem`, `useSettingsHit`, `useSettingsGroup` and `useSettingsSection`. `false` makes the subtree inert: no registration, no store update, no subscriber render.
- `useSettingsGroup({ hideOnlyWhileSearching })` and `useSettingsSection({ hideOnlyWhileSearching })`, default `false`. `true` hides an empty group or section only while a query is active.
- A development-build console warning, once per page, for a row whose `label` is not a string and has no `searchText`.
- Type `SettingsGroupOptions` on the headless entry.

Changed:
- `SettingsPanel` skips search registration while search is off: no built-in field and no controlled `query`. Nothing it renders changes.

Headless check: the existing hooks already let a host render its own `<b>` for a row title and `<small>` for a hint (`mark()` adds no element), so no headless hook was added for that.

## 0.4.3

Headless follow-up from Pulse's port of its hub onto the headless hooks. Additive: the styled parts, every default and the 0.4.1 default markup (pinned by `src/default-markup-0.4.1.test.tsx`) are unchanged.

Added:
- `useSettingsGroup()` and `useSettingsSection()` return `hidden` (true while empty, for a host that keeps one fixed tree), `props` (`hidden`, `style: { display: "none" }` and `data-empty` while empty, spread on the host element) and `mark(text)` (highlights a title without a second hook).
- `useSettingsHit({ text, keywords? })` returns `{ matches, mark }` for a match that is neither a row nor an item. It counts in `count`, `results` (kind `"hit"`) and the status sentence, and toward the visible count of the group or section it sits in. `SettingsSearchKind` and `SettingsSearchResult["kind"]` gain `"hit"`.
- `SettingsSearchProvider` `wrapHighlight` (default `true`). `false` renders a function `highlight`'s output unwrapped, in a keyed fragment; `true` keeps the `display: contents` span, which is documented as the keyed wrapper for each piece.
- Types `SettingsHiddenProps`, `SettingsItemOptions`, `SettingsHitOptions`, `SettingsHitState`.

Docs: the README stable-tree example replaces the wrapper-swapping one, and states that swapping wrappers remounts children. The "Open section" example uses `Button` from `@rightkit/app-shell/react`.

## 0.4.2

Headless search for hosts that keep their own markup and classes, and four additive options on the styled parts. Requested by Pulse, whose settings markup is fixed by its locked UI and cannot adopt the styled search parts. Every addition is opt-in: the default DOM, classes, attributes and search results are byte-identical to 0.4.1, pinned by the existing snapshot tests (unedited) and by `src/default-markup-0.4.1.test.tsx`, which asserts literal HTML captured from 0.4.1.

Added:
- `@rightkit/settings-ui/headless` (new entry; imports only `react`, no stylesheet, no styled component): `SettingsSearchProvider`, `useSettingsSearch`, `useSettingsRow` (`{ matches, hidden, props, mark }`), `useSettingsItem` (the same, for content that is not a row), `useSettingsGroup` (`{ key, visibleRowCount, empty }`) with `SettingsGroupScope`, `useSettingsSection` (`{ key, visibleRowCount, empty }`) with `SettingsSectionScope` (`scopeKey`), `useSettingsSearchField` (`{ value, onChange, clear, active, count, status }`), `useSettingsSearchStatus`, `useSearchKeys`, `highlightText`, `parseSearchTerms`, `defaultAnnouncement`, and their types.
- `SettingsGroup`: `className` (added after `rk-sg`), `headingLevel` (default 3), and `hideWhenEmpty="unmount"`, which renders no section and no heading while the group is empty. The rows stay mounted, so a later match brings the group back. `hideWhenEmpty={true}` is unchanged (`display: none`).
- `SettingRow`: `className`, added after the row's own classes.
- `SettingsSearchSection`: `passthroughWhenInactive` (opt-in). With no search active it renders its children without its own section, heading or action. `className` already existed.
- `SettingsSectionScope`: optional `scopeKey`, so a section's count can be read with `useSettingsSection()`.

Changed:
- Internal: the search context, provider, hooks and keyboard logic moved from `search.tsx` to `search-core.tsx`, which has no markup or stylesheet. `search.tsx` re-exports it, so every existing import keeps working.
- `useSearchEntry` also reports `matches` (the entry's own text matches the query), which the headless row hook uses.

## 0.4.1

- Fix `useSettings`: a `load()` that finished while a write was pending (the mount-time load, or a reload) overwrote the optimistic value with the state from before the write. Such a load is now not applied; it is repeated once the writes have drained, so values stored elsewhere still arrive, including after a failed write.

## 0.4.0

Search that rows, groups and items take part in themselves, an all-sections results mode, a backend-free controlled panel, a lean `/core` entry, and keyboard options. Requested by Pulse (gap ledger #104). Every addition is optional: the default DOM, classes, attributes and search results are identical to 0.3.4, pinned by `src/default-output.test.tsx` (snapshots written before the change) next to the existing `default-markup` and `output` snapshots.

Added:
- `@rightkit/shell` is no longer a peer or a dev dependency (audit D01): no source, type or emitted file referenced it; the `shell-adapter` subpath still needs only a structurally compatible `engine`.
- Search context: `SettingsSearchProvider` (`query`, `filter`, `highlight`), `useSettingsSearch()` (`query`, `terms`, `active`, `results`, `count`, `register`, `highlight`), `SettingsItem` (arbitrary content searchable with supplied `text`, `description`, `keywords`), `SettingsSectionScope`, `SettingsSearchSection` (heading, "Open section" action, hides when empty), `HighlightedText`, `highlightText`, `parseSearchTerms`. `SettingRow`, `SettingsGroup` and `SettingsItem` register on mount and unregister on unmount, so conditional rows that are not rendered never appear and late rows appear without a `MutationObserver`.
- `SettingRow` `keywords` and `searchText`; `SettingsGroup` `hideWhenEmpty`, re-evaluated when registrations change.
- `SettingsPanel`: `searchMode` (`"navigate"` default, `"all-sections"`), `highlight`, `openSectionLabel`, `resultHeadingLevel`, `announceResults`, `formatAnnouncement`, `query`/`onQueryChange`, `activeSection`/`onActiveSectionChange`, `hideSearch`, `searchLabel`, `findShortcut`, `escapeClears` (`"always" | "when-search-focused" | "unless-in-input-or-dialog"`, IME composition respected). `useSearchKeys` exposes the keyboard options to hosts that own their field.
- `backend` is optional on `SettingsPanel`: without it the panel keeps an in-memory store and never shows "Loading settings…".
- Entries `@rightkit/settings-ui/core` (panel, primitives, search, backends, types; imports only `react`) and `@rightkit/settings-ui/standard` (standard sections and hooks). The root entry re-exports both, so every 0.3.x import keeps working.
- Classes in `settings.css` for the new markup only: `rk-settings__searchbar`, `__results`, `__result`, `__result-head`, `__result-title`, `__mark`, `__sr`.

Changed:
- `@rightkit/license`, `@rightkit/logs`, `@rightkit/theme` and `@rightkit/updates` are optional peers (`peerDependenciesMeta`). They are still needed by `/standard` and the root entry. The repository lists them as `workspace:*` devDependencies for the build and tests.
- `hideNav` no longer disables search by itself: with `hideNav`, `search={true}` renders the field above the content and a controlled `query` works with no field. To keep every existing app unchanged, `hideNav` with `search` unset still renders no field.
- `SectionFrame` wraps the section body in a context-only `SettingsSectionScope` (no DOM) so rows know their section.

Unchanged by design: in `"navigate"` mode no row is ever hidden and no live region is rendered unless `announceResults` is set; `Escape` and the find shortcut do nothing unless enabled.

## 0.3.4

Added:
- `hideSectionHeading` on `SettingsPanel` and on `SettingsSection`. When set, the section renders no `<h1 class="rk-settings__h1">`, and its article is labelled by the section `label`. The section value overrides the panel value. `SectionFrame` takes the same flag.
- `initial?: SettingsSnapshot` on `SettingsPanel` and `useSettings(backend, { initial })`. When the caller already holds the state, for example `createMemorySettings(...).snapshot()`, the first render is loaded and "Loading settings…" never appears. The background `load()` still runs.
- `--rk-settings-padding` (body padding, default `24px 32px 40px`; the narrow-screen default `18px 16px 32px` applies when unset) and `--rk-settings-font-size` (default `13.5px`). Both are read from `.rk-settings` and inherit from `:root`.

Changed:
- `SettingsSection` has a new optional `hideSectionHeading` field. Existing sections are unaffected.

## 0.3.3

Added:
- `@rightkit/settings-ui/shell-adapter` subpath: `createShellBackends`, `METHODS`, `EVENTS`, `EngineShell`, `SettingsShell` and `ShellBackends`. The module describes the engine structurally and imports nothing from `@rightkit/shell`.
- `src/blob-adapter` test and README example: an app-supplied `SettingsBackend` over a single blob.

Changed:
- The shell-backed adapter moved out of `backends.ts`. The root `@rightkit/settings-ui` entry still re-exports it, marked `@deprecated`, so existing imports keep working.
- `@rightkit/shell` is an optional peer (`peerDependenciesMeta`). No file in the package imports it at runtime or in its types.

## 0.3.2

- Republish with `dist/` present. 0.3.1 was published from an unbuilt tree and cannot be imported (exports point at ./dist/index.js); do not pin 0.3.1. `prepack` now builds.

## 0.3.1 — 2026-10-10

- Test-only: the real-browser e2e harness imports `@rightkit/qa-chrome` directly; the devDependency moves from the `@rightkit/qa` facade (`@rightkit/qa/chrome` re-exports it). No runtime change.

## 0.2.7 — 2026-10-08

- `useLicenseSection` returns `loaded`: false until the first read settles (or a read fails, or an action sets the licence), so apps can tell "not read yet" from Free without a flash.
- `useDoctor` accepts `probe: () => Promise<P>`: one shared in-flight call per run, whose report is passed to every check's `run(report)`; a rejection fails the checks that awaited it. The result exposes `report` (the latest settled probe). Without `probe`, behaviour is unchanged. Requested by ScrapeRight.

## 0.2.6 — 2026-10-07

- Test-only: the real-browser e2e harness launches Chrome for Testing through `@rightkit/qa/chrome` (`RIGHTKIT_CHROME_FOR_TESTING` overrides; skips with install instructions when missing, never regular Chrome) and closes gracefully (CDP `Browser.close`, SIGTERM, SIGKILL last) with its temp profile removed. No runtime change.

## 0.2.5 — 2026-10-07

- Model fit kinds `rental_only` and `api` (rightkit-models 0.2.0): labelled "Runs on a rented GPU" / "Runs through an API", and Download is disabled because there is no local backend.

## 0.2.4

Headless (behaviour-only) hooks for apps that keep their own markup. The built-in licence and doctor sections are now views over the same hooks; their rendered output is unchanged (pinned by snapshot tests).

### Added
- `useLicenseSection({ client, beforeDeactivate?, confirmDeactivate?, graceDays?, notAcceptedMessage?, onChange? })` returns `{ license, pro, tier, busy, activating, error, activate(key), deactivate(), requestDeactivate(), confirmPending, cancelDeactivate(), refresh() }`. `pro` is `isPro` from `@rightkit/license`. `deactivate()` always runs (`beforeDeactivate`, then `client.deactivate()`, then `onChange(null)`); `requestDeactivate()` is the confirmation-aware two-step call (first call sets `confirmPending`, which disarms after 4 s or on `cancelDeactivate()`; the second call deactivates; with `confirmDeactivate: false` the first call deactivates). A throwing `beforeDeactivate` aborts and sets `error`. Exports `UseLicenseSectionOptions` and `UseLicenseSectionResult`.
- `useDoctor(checks, { autoRun?, onResult? }?)` returns `{ status, summary: { passed, total, lastRun }, running, runAll(), runOne(id) }` with `DoctorStatus` per check id. A throw or rejection is a failed check; a stale run never overwrites a newer one or fires `onResult`. Exports `UseDoctorOptions`, `UseDoctorResult` and `DoctorStatus`.
- Tests: hook behaviour (`src/hooks.test.tsx`) and snapshots of the built-in licence and doctor markup (`src/output.test.tsx`).

### Changed
- `LicenseClientLike`, `DoctorCheck` and `DoctorResult` now live next to the hooks; the public exports are unchanged.
- The built-in Deactivate button now renders from the hook's `confirmPending` state instead of a private two-step button (same markup and 4 s timeout).

## 0.2.3

Update-stable seams for the licence panel and a new engine doctor section. All additive; default output is unchanged.

### Added
- Licence: `LicenseOptions.labels` (`LicenseLabels`) covers every visible string: section/status/active-status titles, free/not-activated/invalid/expired badges, trial/subscription/lifetime kind names, free/rejected/active/expired details (the last two are functions of `(kind, until)`), the Deactivate row (title, hint, button, confirm), the Activate row (title, hint, aria label, placeholder, button, in-flight `activating`, `notAccepted`), the purchase row and the search entries.
- Licence: `confirmDeactivate?: boolean` (default true; false deactivates on the first click; `beforeDeactivate` still runs and can abort).
- Licence: `LicenseOptions.ids` (`LicenseIds`): `section` (wraps plan slot and rows in `<div id>`), `licenseKey`, `form`, `activate`, `deactivate`, `status`. Nothing is rendered unless set, so apps can keep `#settings-pro` and `#settings-license-key`.
- `doctorSection(options)` (section id `doctor`, also `standardSections({ doctor })` and `StandardSectionId`): app-supplied `DoctorCheck { id, label, description?, run(): Promise<{ ok, detail?, fix? }> }`, run-all plus per-check re-run, status badges (not run / checking / ok / needs attention), summary, `autoRun`, `onResult`, `DoctorLabels` (all strings, optional `detailsLabel` to wrap the list in `<details>`), `DoctorIds` (`section`, `summary`, `runAll`, `list`, `check(id)`, `rerun(id)`) and `data-check-id` / `data-status` on each row. A throwing check is a failed check; a stale run never overwrites a newer one. Styles in `settings.css` (`.rk-doctor__*`).

## 0.2.2

Update-stable seams so apps keep their own nav, update, licence and About UI. All additive; defaults render as in 0.2.1.

### Added
- `SettingsPanel`: `navFooter` (bottom of the nav), `navHeading` (`ReactNode | false`; takes precedence over `title`, `false` omits the heading), `renderNavItem(section, { active })` (replaces the content of each nav button; the button, `data-section-id`, keyboard navigation and click handling stay) and `hideNav` (no nav; select with `activeId`; adds `rk-settings--no-nav`). Nav buttons now carry `data-active="true"` on the active item (alongside `aria-current="page"` and `.is-active`).
- Updates: `UpdatesClient = AutoUpdateClient | UpdatesAdapter`; function-style `UpdatesAdapter { check(); install(); status? }` (`status` seeds the display on mount, value or function). New exports `UpdatesControls` (the inner status/Install/Restart/Check controls, no Settings row, for embedding in another card; takes `client` or a shared `controller`) and `useUpdates(client)`.
- `UpdatesLabels`: `sectionLabel`, `searchCheck`, `checking`, `installing` (in-flight button text; unset keeps the normal label) and `statusBadge`. Defaults unchanged (`checkNow` "Check now", `installUpdate` "Install update"); set them to "Check for Updates" / "Install and restart" as needed.
- Licence: `LicenseOptions.client` is now the minimal `LicenseClientLike` (`activate`, `deactivate`, and `status()` or `load()`); `createLicenseClient()` still satisfies it. New `beforeDeactivate` hook, awaited before `client.deactivate()`; if it throws the deactivation is aborted and the error is shown.
- About: `card` (replaces the default card; `panels` still render) and `render({ card, panels, info })` (replaces the whole section body).
- Unit tests with jsdom + Testing Library (`src/slots.test.tsx`); devDependencies `jsdom`, `@testing-library/react`, `@testing-library/user-event`, `@testing-library/jest-dom`.

### Fixed
- A failed licence deactivation now shows its error in the Deactivate row (it was set but never rendered while the licence was active).

### Changed
- While an install runs, the update status is no longer replaced by "checking" (the Install button is disabled instead); the section shows the same controls otherwise.

## 0.2.1 — 2026-10-07

- `ModelEntry.removable` (false hides Remove) and `ModelEntry.shared` (shared Orthic store model: "Shared" badge, never removable).

## 0.2.0

### Fixed
- Updates: "Install updates automatically" is shown only when `UpdatesOptions.supportsAutoInstall` is true (default false). It was always shown, even when the update client never auto-installs. Apps whose client sets `shouldAutoInstall` must now pass `supportsAutoInstall: true`.

### Added
- `SettingsSection.badge` (nav pill) and `SettingsSection.heading` (page heading distinct from the nav label); `SectionFrame` export.
- Nav icons for all built-in sections (`sectionIcons`), including Appearance and Legal.
- `LicenseOptions.planSlot`: plan/upsell panel above the licence rows.
- `AboutOptions.panels`: full panels rendered outside the About card (`extra` stays in-card).
- `UpdatesOptions.labels`: override Updates strings.
- `standardSections`: `about` is optional; `include`, `omit` and `override` select/adjust built-ins by id.
- Unit tests (`src/seams.test.tsx`).

### Changed
- Nav label is wrapped in `.rk-settings__label`; CSS tokens use the `--rk-*` prefix.
