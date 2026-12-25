# Changelog

## 0.6.18
- A re-acceptance with legal as the only step completes setup (`onComplete`) instead of showing an empty "Step 0 of 0" screen.

## 0.6.17 (unpublished)
- `legalReceiptPortThen` is built on `createLegalReceiptThen`, so the follow-up rule exists once; `createLegalReceiptThen` now resolves with what `create` resolved. Tests for the order. Not run.
- `STANDARD_FEATURE_NEEDS` and `withStandardNeeds`: the permissions each standard feature needs. Moved from an app; additive. Written, not compiled.
- `outstandingSetupCount(missing, optional, startupOff)`: the number a setup review says still needs the user. Moved from a host app; additive. Written, not compiled.
- `STANDARD_FEATURE_NEEDS` and `withStandardNeeds`: the permissions each standard feature needs. Moved from an app; additive. Written, not compiled.
- `legalReceiptPortThen` is built on `createLegalReceiptThen`, so the follow-up rule exists once; `createLegalReceiptThen` now resolves with what `create` resolved. Tests for the order. Not run.
- `platformPreviewChordKey(key, platform, format)`: the shortcut preview's chip name, with the Windows names on iOS. Moved from a host app; additive. Written, not compiled.
- Moved from an app, additive, not compiled: `readStartupGate` takes `attempts`, `retryDelayMs` and `failedReadShows`, and `isSetupComplete` takes `requiredSteps`. Defaults behave as before.
- Written, not compiled. `OnboardingStep.finishRefusal`: the framework refuses to finish with that message until the step has reported ready. Additive.
- Written, not compiled. `useOnboardingPermissions` and `useSetupRecording` take `step` (`SetupDeviceStep`: `"hardware"` or `"controls"`) in place of the `onMicStep` and `onShortcutsStep` booleans, so a host no longer maps step ids. Additive.
- `rosterStatusLine`, moved from a host app. Additive. Not compiled.
- `licenseStep` takes `error`, a host licence failure shown under the step. Additive. Not compiled.
- Written, not compiled. `useLegalReceiptGate` takes `recheckWhen`.
- `LegalReceiptBoundary`: the first-run legal gate as a component (nothing while the receipt is read, `required` while it is not current, the children once it is). Additive. Written, not compiled.
- Moved from an app, not compiled: `openSetupUnlessAccepted`, `rerunSetup`, `useReopenableSetup`, `startupStillNeeded`; `./speech` `micMeterFree`.
- `useTrialActivation` returns `canRequestTrial` and `canActivateTrial`. Additive. Not compiled.
- Fix: setup progress that cannot be read is no longer replaced, the first run is decided only once the host answered, and a finished setup keeps no draft, so reopening it does not switch features back on. `loadSetupProgress` rejects on a failed read. Written, not compiled.
- `useFeatureSetup` with `writeSetupSetting(s)` and the stored setup progress; `./speech`: `useMicMeter`, and `useRecognitionCheck` takes `marginSeconds`, `describeError` and a port without `subscribe`, and returns `result` and `starting`. Moved from an app; additive. Written, not compiled.
- `useLegalReceiptGate`: a failed read after `accept` no longer closes the gate again. (bogusyogi/mailright#81)
- `micCheckView`, `showsMicSetupStatus`, `setupDeviceStepReady` and `firstRunReadingFromSettings`; `useTrialActivation` returns `keyEntryVisible`/`showKeyEntry`; `useRecognitionCheck` returns `secondsRemaining`. Moved from a host app; additive.
- `useHostLicenseStep`, `useHostRoster` and `completeHostSetup`: the licence choice, the model roster and completion of a host-drawn setup. Additive.

- `isSetupComplete`, `readStartupGate` and `useStartupGate`: what a startup shows from the stored progress and licensing; a failed read is its own phase. Additive.
- `useSetupGate`, `createSessionOnboardingSettings`, `legalReceiptAccepted`. Additive.
- `useFirstRunGate`/`firstRunGate`, `finishSetup`, `useApproximateDownloadMegabytes`/`approximateDownloadMegabytes`, `PREVIEW_CHORD_NAMES` and `setupStatusKind`. Moved from HeardRight; additive.
- `theme` and `rootRef` now also apply to the legal gate and to the loading and load-error roots, so an app that draws setup in one theme gets it from the first screen.

## 0.6.16

- Fix: `createLegalContract` hashes only the documents the user agrees to, like `materialAcceptanceDigest` in `@rightkit/legal`. It hashed the whole manifest file, so every release with new third-party notices asked for the agreement again. A receipt stored with the old digest is asked for once more. A native `LegalManifest` must use the same digest. (bogusyogi/mailright#70)

## 0.6.15

- `createLegalReceiptThen` and `quitFromLegalGate`. Moved from HeardRight; additive. (bogusyogi/heardright#349)

## 0.6.14

- Added `createLegalContract(text)`: the agreement from the exact text of a `@rightkit/legal` manifest file, with its acceptance version, the SHA-256 of the file, the document links, the declared document set and `isCurrent(receipt)`. Also `legalReceiptCurrent(receipt, contract)` for any `{ version, documentsHash }`. Additive.
- Added `useLegalReceiptGate({ port, contract, onError })`: `checking`, `required` or `accepted`, with the accepted date. A missing, historical or malformed receipt and a failed read all keep it closed. Additive.

## 0.6.13

- F08 (Adrian, 7 December 2026: "speech, push-to-talk and microphone modules move to @rightkit/onboarding/speech. The root re-exports them for one minor, then drops them at the next major."; bogusyogi/rightkit#2099): new subpath export `@rightkit/onboarding/speech` with the recognition check (`useRecognitionCheck`, `createInvokeRecognitionCheckPort`), setup recording (`useSetupRecording`, microphone check and shortcut capture), the microphone meter (`useMicLevel`, `clampMicLevel`, `micMeterActiveBars`, `micMeterBarHeight`) and push-to-talk matching (`platformPttMatcher`, `resolvePttKey`), with their types. The root still exports them, marked `@deprecated`; the next major drops them from the root. Consumers repoint: HeardRight and CodeRight (issues filed in their repositories).
- F09 (audit R2 W2-05, bogusyogi/rightkit#2099): a host's `isAccepted` check no longer replaces the receipt rules. `isLegalAccepted` first requires a recorded acceptance with a canonical UTC time, the required documents hash and the required version, then applies the host check, which can only refuse. A throwing host check is a refusal. Before, a custom check returned before those rules, so it could accept a stale or malformed receipt.

## 0.6.12

- Added `frame="eyebrow"`: one centred column with the "Step n of N" eyebrow above the title and Back and Continue in the footer, with no rail and no pager. Additive.
- Added `theme?: "light" | "dark"` and `rootRef?: Ref<HTMLElement>`. `theme` sets `data-theme` on the setup root only, so an app draws setup in one theme without forcing the global theme; the legal gate is unchanged. Additive.

## 0.6.11

- Added `bounded` on `Onboarding`: the setup surface is exactly the viewport tall, a step taller than the window scrolls inside its content area and the footer (Back, Continue) stays on screen. `layout="window"` only sets a minimum height, which pushes the footer below the window on a tall step. Additive; `.rk-onboarding--bounded`.
- Added `stateBadge(state)` on `modelsStep` options: the text of a model row's state badge, or `null` for no badge. Without it the badge shows the raw state, as before. Additive.
- Added `subscribe(onChange)` on `AccessibilityWatchPort`: a native trust-change event source. With it, `useAccessibilityWatch` re-checks on each event and no longer polls while access is absent (`pollMs` is then unused). Without it, behaviour is unchanged. Additive.

## 0.6.10

- `SettingsBackend` and `SettingsSnapshot` take a revision type parameter (default `number`) and positions that receive a revision accept `number | string`, so a backend with string revisions can drive onboarding. Code that does arithmetic on a received revision must narrow it first.

## 0.6.9
- Added `useAccessibilityWatch(port, { enabled, pollMs? })` with `AccessibilityWatchPort { status, activateShortcuts? }`: a hub-level granted flag re-checked on mount, focus and visibility change, polled only while access is absent, activating shortcuts once per grant. Additive.
- Added `useMicLevel(subscribe, { active?, readLevel? })`, `clampMicLevel`, `micMeterActiveBars` and `micMeterBarHeight` for a setup microphone meter; the bars are drawn by the host. Additive.
- Added `resolvePttKey` and `platformPttMatcher`, and optional `pttSettings` / `pttMatchers` arguments of `useSetupRecording` (used when `pttKey` / `isPttKeyEvent` are not passed). The controller also returns `pttKey`. Additive.
- Added `createSingleModelBackend`, `modelEntryFromStatus`, `modelEntryFromEvent`, `activateInstalledModel` and `createModelAutoAdvance` for a one-model download step and its install-select-advance-once rule. Additive.
- Added `legalAcceptanceCurrentFromSettings`, `createSettingsLegalReceiptPort`, `createReAcceptanceHandlers` and `DEFAULT_LEGAL_SETTINGS_FIELDS` for acceptance stored as flat settings fields and a standalone re-acceptance gate. Additive.
- Added `useStepReady(setReady, ready, ref?)`. Additive.

## 0.6.8

- Added options to `restartOnboardingSetup`: `existingProgress: { firstStep, resetStepProgress }` keeps the fields it does not reset, leaves absent progress absent and can go to a step without clearing its history, and `alongside` patches host settings (for example a separate flow draft) in the same revision-checked write. Without options it behaves as before: the first step, setup progress cleared, the legal acceptance kept.

## 0.6.6

- Added `useTrialActivation` for onboarding trial requests, activation & entitlement refresh with host-owned text.
- Added optional `onLegalAccepted`, awaited after a first acceptance or re-acceptance is saved. It receives the acceptance record and re-acceptance flag; callback failures are reported without undoing the saved acceptance.
- Added to `modelsStep` (moved from `@rightkit/dictation-ui`): (1) the model row's bar only moves forward. A subscribed entry that reports a lower `progress` keeps the last one; an entry in `verifying` with no `progress` holds the download's place or shows full once a download had started; an `error` entry resets it for the retry. Exported as `nextEntryProgress(last, entry)`. This is the default, not an option: a bar that jumps back to 0 is never wanted. (2) `onInstalledInSession(context, isActive)` with `installedDelayMs` (default 900): called once when a model goes from not installed to installed while the step is mounted. A model already installed when the step opens (relaunch, Back) never calls it. Exported rule: `trackModelInstall(sawNotInstalled, state)`. (3) `extras(view)`: app content under the model card; it gets `{ loaded, installed, models }`. Without `extras` the step's markup is unchanged.
- Added the recognition check ("read this passage, the engine must hear it"): `useRecognitionCheck({ port, active, setError, processingLabel? })` returns `{ phase, elapsed, minSeconds, targetSeconds, progress, readyToFinish, setupComplete, start, finish, cancel }` and cancels a running session when `active` turns false or the screen unmounts. `RecognitionCheckPort` is the native side (`start`, `stop`, `cancel`, `subscribe`); `createInvokeRecognitionCheckPort({ invoke, listen, commands: { start, stop, cancel }, progressEvent })` builds it over the app's own IPC. The passage, labels and command names stay in the app. Types `RecognitionCheckController`, `RecognitionCheckStart`, `RecognitionCheckResult`, `RecognitionCheckProgress`.

## 0.6.5

- Fixed: the rail frame's "Step n of N" eyebrow counts the steps the user sees. In gate mode the hidden Agreement stand-in was counted, so the first setup step read "Step 2 of 9" instead of "Step 1 of 8". Apps that drew their own label to hide the eyebrow can drop it.
- Added: `OnboardingStepContext.advance()` completes the step on screen and moves to the next one without the Continue press or the `onContinue` veto; it does nothing after the user left the step. A hand-built `OnboardingStepContext` must add it. Apps that wrote the frame's `currentStep` index through `setState` for an automatic advance can call it instead.
- Changed: `OnboardingStep.blockedHint` and `OnboardingStep.continueLabel` also accept `(context) => string | undefined`, so the text can follow the step's state (`undefined` shows no hint, or the default label). A string works as before.
- Removed: `importLegacyAcceptance`, its `LegacyAcceptanceImportOptions` type, and `LEGAL_RECEIPT_COMMANDS.import` (`rightkit_legal_receipt_import`). Both were added in 0.6.4 (unpublished). No Rust crate registers that command and no app calls the function. The native receipt (`crates/rightkit-tauri-shell/src/host/legal.rs`) imports a legacy receipt on its first read instead (`with_legacy_import`).

## 0.6.4 — unpublished staging

- Removed (Adrian, 2026-11-03: end-to-end tests only; a built harness page on a dev server is not end to end): the real-browser tests against a harness page, their harness, `vitest.config.ts` and the `test` and `pretest` scripts and the test-only devDependencies (`@rightkit/qa-chrome`, `vite`, `vitest`, `react-dom`, `@types/react-dom`). Nothing shipped changes.

Additive. Every default is unchanged; existing callers and exports keep their meaning.

Added:
- Issue #1017: `isStepSettled(state, stepId)` exported beside `isLegalAccepted`: true when the setup was set aside (`skipped`), or the step is in `completed` or `skippedSteps`. Reads the raw persisted value; missing or malformed input is false and never throws.
- Issue #861: `restartOnboardingSetup({ settings })` restarts the setup at its first step. Progress (completed and skipped steps, the set-aside flag) is cleared; the legal acceptance and the `legal` completion are kept, so the agreement is not asked again.
- Issue #1314: `density="compact"` (rail 188px, main 18px top, content 8px) and `trafficLightInset` (macOS: rail and titlebar strip start past the traffic lights; width from `--rk-lights-width`, top from `--rk-onboarding-lights-top`, default 40px).
- Issue #1223: `frame="card"` lays the setup out as one centred card with the app name on top and a dot pager, no step rail or eyebrow (the HeardRight v5 mock). Default `frame="rail"` is unchanged.
- Issue #1173: `LegalReceiptPort.read()` may return `{ record, current: false }` (`HistoricalLegalReceipt`). A historical receipt keeps the re-acceptance variant and the setup progress: the gate shows again and Agree takes the re-acceptance branch. `createNativeLegalReceiptPort.read` maps that native shape. Native side: needs `crates/rightkit-tauri-shell/src/host/legal.rs` to offer the historical record (today it returns none).
- Issue #1102: `importLegacyAcceptance({ invoke, storageKey, parse, storage, commands })`: one-time submission of a renderer-held legacy acceptance to the native `rightkit_legal_receipt_import` command (`LEGAL_RECEIPT_COMMANDS.import`); the legacy key is removed only after the native service confirms. Native command: needs `crates/rightkit-tauri-shell/src/host/legal.rs`.

## 0.6.3 — unpublished staging

Additive (PK10-1, PK10-2, PK10-3, PK10-5). Every default is unchanged; the change set has no breaking item, so under R5 (pre-1.0) it takes the next patch.

- `LegalReceiptPort.create(request)`: native receipt creation. The renderer declares `{ version, documentsHash, documents, eligibilityBasis, surface: "first_run" }` and no time; the native service stamps its own UTC time, stores the receipt and returns the record. A throw, a malformed record, or a record for another version, digest or eligibility keeps the gate closed; a retry after only the settings save failed reuses the created receipt (no second stamp). New props `receiptDocuments` (the declared set; default the gate's titles and URLs, never bodies) and the port methods `create` and `reset`.
- `LegalReceiptPort.write` is DEPRECATED and now optional: the renderer-built record (webview clock) is the legacy path, used only when the port has no `create`. A port with neither cannot accept (gate stays closed). Settings-only apps (no `legalReceipt`) are unchanged.
- `createNativeLegalReceiptPort({ invoke, commands? })` and `LEGAL_RECEIPT_COMMANDS` (`rightkit_legal_receipt_read|create|reset`, provisional until the `rightkit-tauri-shell` host service is published); host rejections become `Error`s.
- `reopenLegalAcceptance` (re-acceptance on demand; persisted `legalReopened`, honoured by `isLegalAccepted` even over a custom `isAccepted`) and `resetLegalAcceptance` (clears the receipt, then the settings copy).
- `licenseBackendFromView(client, options)` and `licenseStateFromView`: `LicenseBackend` over a native `LicenseView` client (structural; no import of `@rightkit/license`).
- `signIn` prop: built-in sign-in step after the licence step, and `ctx.signIn` is now actually provided to steps (it was typed but never set). `signInBackendFromOAuth(port, providers)` builds the backend over the app's `rightkit-oauth` commands. `signInStep` as an app step is unchanged.
- Permissions and models steps offer "Try again" when the list itself cannot load (offline); before, only an error message was shown with no way to retry.
- Exports `LicenseStepCopy` and `LicenseStepOptions`; README documents `layout`, the receipt paths, the adapters, and the `@rightkit/legal-ui` peer `>=0.4.1`.
- Tests: first run and relaunch at an incomplete step, re-acceptance on digest change, failed assent save (receipt and settings), permission cancel/deny/retry, offline model list and install failure, skip/back/finish, both layouts, native receipt, adapters.

Not built or run; verification is the root integration batch.

## 0.6.2 (2026-10-19)

- Adds `layout="contained"` to let a host size onboarding content; default `window` preserves viewport sizing.

## 0.6.1 (2026-10-19)

- Repairs onboarding continuation and persistence behavior.
- Changed: with no `requiredVersion` or `requiredDocumentsHash`, `isLegalAccepted` requires a recorded `legalAcceptance`; a bare legacy `legalAccepted: true` no longer passes the gate and is shown the re-acceptance screen once.

## 0.6.0 (2026-10-17)

Added (#619, CodeRight port; additive, defaults unchanged):
- `OnboardingStep.onContinue(ctx)`: runs before Continue/Finish advances. `false` or a throw keeps the step and shows the error; `void`/`true` advances.
- `onComplete(result)` now receives `{ completed, skipped, steps }`. `ctx.setResult(value)` stores a per-step value for `result.steps[id]`. Values live for this mount only.
- Per-step Skip: shown for `skippable` steps that are not the last and whose `canContinue` holds. It advances without marking the step complete; ids are kept in `PersistedOnboardingState.skippedSteps`.
- `OnboardingStep.continueLabel` for the primary button text. `labels` prop (`OnboardingLabels`: `skip`, `skipStep`, `back`, `continue`, `finish`, `loading`).
- `licenseStep(backend, { copy })` (`LicenseStepCopy`): `keyLabel`, `activateLabel`, `trialLabel`, `plansLabel`, `noLicenceDetail`. Defaults unchanged.
- An empty `title` hides the step heading.

Not built or run; verification is the root integration batch.

## 0.5.0

Additive (Orthic-Labs/rightkit#285). The default (`legalMode="gate"`) is unchanged.

- `legalMode`: `"gate"` (default), `"notice"` or `"none"`. `none` has no legal step at all; `notice` has no gate and no acceptance record, and a first "Notice" step lists the `legal` documents as links (free or open-source apps that still hold their notice). In both, the first app step is reachable and Back works from the second step on.
- `legal` is optional unless `legalMode` is `gate` (a gate without `legal` throws). New `appName` prop for the step rail when there is no `legal`. New type `LegalMode`.
- With no steps at all in `none` mode the component shows "Nothing to set up" and a Finish button.

## 0.4.0

- Add `signInStep(backend)` and the `SignInBackend` / `SignInProvider` types (Orthic-Labs/rightkit#279). Buttons call the app's shared `rightkit-oauth` command, which opens the user's DEFAULT browser (never an in-app webview); the copy says "Opens your browser". Additive. Not built or run locally.

## 0.3.3

Republish. 0.3.2 is on npm without the change below; a consumer on 0.3.2 cannot reach it.

- Fixed: `isLegalAccepted` compared only the version, so a legal text that changed without a version bump never re-prompted. New optional `requiredDocumentsHash` (prop on `Onboarding`, fourth argument of `isLegalAccepted`): when given, the stored acceptance must carry the same hash. `documentsHash` stays record-only. Not built or run locally.

## 0.3.2

- Republish with `dist/` present. 0.3.1 was published from an unbuilt tree and cannot be imported (exports point at ./dist/index.js); do not pin 0.3.1. `prepack` now builds.

## 0.3.1 — 2026-10-10

- Test-only: the real-browser e2e harness imports `@rightkit/qa-chrome` directly; the devDependency moves from the `@rightkit/qa` facade (`@rightkit/qa/chrome` re-exports it). No runtime change.

## 0.2.3 — 2026-10-07

- Test-only: the real-browser e2e harness launches Chrome for Testing through `@rightkit/qa/chrome` (`RIGHTKIT_CHROME_FOR_TESTING` overrides; skips with install instructions when missing, never regular Chrome) and closes gracefully (CDP `Browser.close`, SIGTERM, SIGKILL last) with its temp profile removed. No runtime change.

## 0.2.2

### Added
- `shouldAutoStart?(entry, models)`: the app picks which missing model auto-starts when the models step first opens (first `missing` entry returning true; no "something is installed" guard, the app decides). `autoStartDownload` behaves as before.
- `onModelsStepEnter?(ctx)`: full control, called once when the step opens and the list has loaded; `ctx` has `models`, `start(id)` and `refresh()`. Replaces `shouldAutoStart` and `autoStartDownload`; a throw is shown in the step. New types `ModelsStepEnterContext`, `ModelsAutoStart`; `ModelsStepOptions` gains the same options and `startGuard`.

### Fixed
- The auto-start guard now lives in `Onboarding`, not in the models step, so Back/Next (which remounts the step) and re-renders cannot start a download a second time.

## 0.2.1

### Added
- `legalReceipt?: LegalReceiptPort` (`read()` / `write(record)`, sync or async): the app supplies and reads its own acceptance receipt (e.g. ScrapeRight's four-field v1), mapped to and from `LegalAcceptanceRecord`. The receipt overrides the settings backend's acceptance on load (`null`, a throw or an incomplete record mean not accepted), `requiredVersion` / `isAccepted` evaluate against it, and `write` is awaited on agree before settings are patched (a failed write shows the gate's save-failure alert and records nothing). README has the 4-field mapping.
- `legalDragRegion` (default `false`).

### Fixed
- `dragRegion` no longer renders on the legal stage (loading and gate); the gate has no drag strip, as before 0.2.0. Set `legalDragRegion: true` to restore it there. `titlebar` content is unchanged. Setup steps are unaffected.

## 0.2.0

### Fixed
- Back on the first step after the agreement no longer navigates to the (empty) Agreement step; it is disabled, and the Agreement rail entry is not clickable once accepted.
- Continue/Finish now honour a per-step readiness contract and stay disabled until satisfied.
- The models step shows Pause only when the backend supplies `cancel` (`ModelsBackend.cancel` is now optional).
- Legal acceptance is stored as a full record (`legalAcceptance`: `version`, `documentsHash`, `acceptedAt` UTC ISO, `eligibilityBasis`). The legacy `legalAccepted`/`eligibilityBasis` fields are still written and read.

### Added
- `OnboardingStep.canContinue(context)`, `blockedHint`; `OnboardingStepContext.ready` / `setReady`.
- `requireModel` (models step needs an installed model), `autoStartDownload`, `modelsIntro`, `modelsStep(backend, { required, autoStartDownload, intro })`.
- `requiredVersion`, `isAccepted(state)`, `documentsHash`, `beforeLegalGate()`; the gate re-prompts with `variant: "re-acceptance"` when the stored version differs. A legacy boolean acceptance is only re-prompted when `requiredVersion` is set.
- `allowSkip` (default true), `titlebar` slot, opt-in `dragRegion` (`data-tauri-drag-region` strip; height via `--rk-onboarding-titlebar-h`).
- `isLegalAccepted()` export and types `LegalAcceptanceRecord`, `EligibilityBasis`, `ModelsStepOptions`.
- Unit tests (jsdom + Testing Library) in `src/Onboarding.test.tsx`.

### Notes
- The package never sized the window; there is no 960x560 behaviour to remove. Use `beforeLegalGate` for any window sizing.
- CSS tokens use the `--rk-*` names.
