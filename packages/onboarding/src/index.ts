export { Onboarding, isLegalAccepted, isStepSettled, onboardingStateKey, restartOnboardingSetup } from "./Onboarding.js";
/** Parses the stored onboarding receipt, returning undefined for malformed input. Check freshness separately with isLegalAccepted. */
export { readAcceptance as readLegalAcceptance } from "./Onboarding.js";
export { licenseStep, modelsStep, permissionsStep, signInStep } from "./steps.js";
export type { LicenseStepCopy, LicenseStepOptions, ModelsStepOptions, ModelsStepView } from "./steps.js";
export { nextEntryProgress, trackModelInstall } from "./model-progress.js";
/** @deprecated Import from "@rightkit/onboarding/speech"; the root re-export is dropped at the next major (F08). */
export { createInvokeRecognitionCheckPort, useRecognitionCheck } from "./recognition-check.js";
/** @deprecated Import from "@rightkit/onboarding/speech"; the root re-export is dropped at the next major (F08). */
export type {
  InvokeRecognitionCheckPortOptions,
  RecognitionCheckController,
  RecognitionCheckPort,
  RecognitionCheckProgress,
  RecognitionCheckResult,
  RecognitionCheckStart,
  UseRecognitionCheckOptions,
} from "./recognition-check.js";
export { useTrialActivation } from "./trial-activation.js";
export type {
  TrialActivationMessages,
  TrialActivationPort,
  TrialPhase,
  UseTrialActivationOptions,
} from "./trial-activation.js";
export { licenseBackendFromView, licenseStateFromView, signInBackendFromOAuth } from "./adapters.js";
export type { LicenseViewBackendOptions, LicenseViewClient, LicenseViewLike, OAuthSignInPort } from "./adapters.js";
export { LEGAL_RECEIPT_COMMANDS, createLegalReceiptThen, createNativeLegalReceiptPort, legalReceiptPortThen, quitFromLegalGate, reopenLegalAcceptance, resetLegalAcceptance } from "./legal-receipt.js";
export type { LegalReceiptInvoke, NativeLegalReceiptPortOptions } from "./legal-receipt.js";
export { LegalReceiptBoundary } from "./legal-receipt-gate.js";
export type { LegalReceiptBoundaryProps } from "./legal-receipt-gate.js";
export type * from "./types.js";
export { useOnboardingPermissions, isWindowsMicStatus, windowsMicPermissionState } from "./permissions-flow.js";
export type {
  PermissionBusy,
  PermissionsCopy,
  PermissionsPort,
  UseOnboardingPermissionsArgs,
  WindowsMicStatus,
} from "./permissions-flow.js";
/** @deprecated Import from "@rightkit/onboarding/speech"; the root re-export is dropped at the next major (F08). */
export { useSetupRecording } from "./setup-recording.js";
/** @deprecated Import from "@rightkit/onboarding/speech"; the root re-export is dropped at the next major (F08). */
export type {
  MicCheckState,
  SetupRecordingCopy,
  SetupRecordingEvents,
  SetupRecordingPort,
  ShortcutKind,
  UseSetupRecordingArgs,
} from "./setup-recording.js";
export {
  PREVIEW_CHORD_NAMES,
  setupStatusKind,
  micCheckView,
  showsMicSetupStatus,
  setupDeviceStepReady,
  type SetupDeviceStep,
  previewChordKey,
  platformPreviewChordKey,
  setupControlsReady,
  setupHardwareReady,
  setupModelAdvancePatch,
  setupStepProgressLabel,
} from "./setup-flow.js";
export type { MicCheckLine, SetupStatusKind } from "./setup-flow.js";
export { firstRunGate, firstRunReadingFromSettings, useFirstRunGate } from "./first-run-gate.js";
export type { FirstRunGate, FirstRunLegalVariant, FirstRunReading } from "./first-run-gate.js";
export { finishSetup } from "./setup-finish.js";
export type { SetupFinishPort } from "./setup-finish.js";
export { approximateDownloadMegabytes, useApproximateDownloadMegabytes } from "./model-size.js";
export { useAccessibilityWatch } from "./accessibility-watch.js";
export type { AccessibilityWatchPort, UseAccessibilityWatchOptions } from "./accessibility-watch.js";
/** @deprecated Import from "@rightkit/onboarding/speech"; the root re-export is dropped at the next major (F08). */
export { clampMicLevel, micMeterActiveBars, micMeterBarHeight, useMicLevel } from "./mic-meter.js";
/** @deprecated Import from "@rightkit/onboarding/speech"; the root re-export is dropped at the next major (F08). */
export type { MicLevelSubscribe, MicMeterBarShape } from "./mic-meter.js";
/** @deprecated Import from "@rightkit/onboarding/speech"; the root re-export is dropped at the next major (F08). */
export { platformPttMatcher, resolvePttKey } from "./ptt.js";
/** @deprecated Import from "@rightkit/onboarding/speech"; the root re-export is dropped at the next major (F08). */
export type { PlatformPttMatchers, ResolvePttKeyConfig } from "./ptt.js";
export {
  activateInstalledModel,
  createModelAutoAdvance,
  createSingleModelBackend,
  modelEntryFromEvent,
  modelEntryFromStatus,
} from "./model-backend.js";
export type {
  InvokeModelsBackendOptions,
  ModelActivationOptions,
  ModelDownloadEvent,
  SingleModelConfig,
} from "./model-backend.js";
export {
  DEFAULT_LEGAL_SETTINGS_FIELDS,
  createReAcceptanceHandlers,
  createSettingsLegalReceiptPort,
  legalAcceptanceCurrentFromSettings,
} from "./legal-settings.js";
export type {
  LegalContract,
  LegalSettingsFields,
  LegalSettingsOptions,
  ReAcceptanceHandlersOptions,
  SettingsLegalReceiptPortOptions,
} from "./legal-settings.js";
export { useStepReady } from "./ready-sync.js";
export { createLegalContract, legalReceiptCurrent } from "./legal-contract.js";
export type { LegalDocumentLink, ManifestLegalContract } from "./legal-contract.js";
export { useLegalReceiptGate } from "./legal-gate.js";
export type {
  LegalReceiptGate,
  LegalReceiptGateState,
  LegalReceiptGateStatus,
  UseLegalReceiptGateOptions,
} from "./legal-gate.js";
export { isSetupComplete, readStartupGate, useStartupGate } from "./startupGate.js";
export type { StartupGatePhase, StartupGateSources, SetupRequirements } from "./startupGate.js";
export * from "./receipt-acceptance.js";
export { openSetupUnlessAccepted, rerunSetup, startupStillNeeded, useReopenableSetup } from "./reopen-setup.js";
export type { RerunSetupOptions, ReopenableSetupOptions } from "./reopen-setup.js";
export * from "./session-settings.js";
export * from "./setup-gate.js";
export { freshSetupProgress, loadSetupProgress, useFeatureSetup, writeSetupSetting, writeSetupSettings, STANDARD_FEATURE_NEEDS, withStandardNeeds, outstandingSetupCount } from "./feature-setup.js";
export type { SetupFeature, SetupPermission, SetupProgress, SetupSettingsHost, SetupValue, UseFeatureSetupOptions } from "./feature-setup.js";
export { completeHostSetup, rosterStatusLine, useHostLicenseStep, useHostRoster } from "./host-setup.js";
export type { HostProStatus, HostRoster, UseHostLicenseStepOptions } from "./host-setup.js";
